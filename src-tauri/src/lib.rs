pub mod access;
pub mod commands;
pub mod core;
pub mod error;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use tauri::Manager;

/// Shared application state: a single writer connection + a small read pool
/// (WAL lets readers proceed while long writes/fileops run), background job
/// coordination, and the thumbnail cache directory.
#[derive(Clone)]
pub struct AppState {
    pub db: Arc<Mutex<rusqlite::Connection>>,
    pub readers: Arc<core::db::ReadPool>,
    pub thumb_dir: PathBuf,
    pub jobs: Arc<core::jobs::Jobs>,
}

// Protocol handlers are `'static` closures, so they cannot borrow the managed
// state. These globals are populated once during `setup` and read by the
// `thumb://` handler (which only needs the read pool).
static READERS: OnceLock<Arc<core::db::ReadPool>> = OnceLock::new();
static THUMB_DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn run() {
    // Ignore inherited browser profiles before creating the Windows runtime.
    std::env::remove_var("WEBVIEW2_USER_DATA_FOLDER");
    let context = tauri::generate_context!();
    let builder = tauri::Builder::default();
    let builder = builder.plugin(tauri_plugin_dialog::init());
    let app = builder
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        // Asynchronous protocol: the wry `WebResourceRequested` callback runs
        // on the UI thread, so decoding or even a blocking pool wait there
        // freezes the window. Hand every request to the dedicated thumbnail
        // worker pool and respond from the worker thread.
        .register_asynchronous_uri_scheme_protocol("thumb", |_ctx, request, responder| {
            let path = request.uri().path().trim_start_matches('/').to_string();
            let readers = READERS.get().cloned();
            let thumb_dir = THUMB_DIR.get().cloned();

            core::thumb::dispatch(move || {
                let response = match (core::thumb::parse_thumb_request(&path), readers, thumb_dir) {
                    (Some((hash, size)), Some(readers), Some(thumb_dir)) => {
                        // Cache hits never touch the DB; on a miss the source
                        // lookup borrows a read connection for one indexed
                        // query and releases it before any decoding starts.
                        let served = core::thumb::serve_thumb(&thumb_dir, &hash, size, || {
                            readers.with(|conn| {
                                core::thumb::lookup_active_source(conn, &hash).map_err(Into::into)
                            })
                        });
                        match served {
                            Ok(bytes) => jpeg_response(bytes),
                            Err(_) => not_found(),
                        }
                    }
                    _ => not_found(),
                };
                responder.respond(response);
            });
        })
        .setup(move |app| {
            let data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;

            let db_path = data_dir.join("app.db");
            let conn = core::db::init(&db_path)?;
            // Best-effort rollback of operations left incomplete by a crash.
            // Never block startup: unrecoverable entries are reported to
            // stderr and marked partial for inspection.
            let report = core::fileops::recover_all(&conn);
            for msg in &report.messages {
                eprintln!("[recover] {msg}");
            }
            let db = Arc::new(Mutex::new(conn));
            let readers = Arc::new(core::db::ReadPool::open(&db_path, 4)?);
            let _ = READERS.set(readers.clone());

            let jobs = Arc::new(core::jobs::Jobs::new());
            jobs.attach(app.handle().clone());

            let thumb_dir = data_dir.join("thumbs");
            std::fs::create_dir_all(&thumb_dir)?;
            THUMB_DIR
                .set(thumb_dir.clone())
                .expect("thumb dir global already set");
            // Spawn the thumbnail workers now so the first image request does
            // not pay thread-start latency.
            core::thumb::init_pool();

            let state = AppState {
                db,
                readers,
                thumb_dir,
                jobs,
            };
            let _ = commands::ai::recover_model_switch(&state);
            app.manage(state);
            Ok(())
        })
        .invoke_handler(invoke_handler::<tauri::Wry>())
        .build(context)
        .expect("error while building tauri application");
    app.run(|app_handle, event| {
        if let tauri::RunEvent::Exit = event {
            cleanup_on_exit(app_handle);
        }
    });
}

/// Process-exit cleanup: stop any AI sidecar child (so it cannot keep
/// running/writing a reference file after the app is gone) and fold the WAL
/// back into `app.db` so the main file is complete on disk after quitting.
fn cleanup_on_exit<R: tauri::Runtime>(app_handle: &tauri::AppHandle<R>) {
    commands::ai::shutdown_sidecar();
    if let Some(state) = app_handle.try_state::<AppState>() {
        if let Ok(conn) = state.db.lock() {
            let (busy, log_pages, ckpt_pages) = core::db::checkpoint_truncate(&conn);
            if busy != 0 {
                eprintln!(
                    "[exit] WAL checkpoint busy={busy} log={log_pages} checkpointed={ckpt_pages}"
                );
            }
        }
    }
}

/// The full command handler list, generic over the runtime so integration
/// tests can mount the exact same IPC surface on `tauri::test::MockRuntime`.
pub fn invoke_handler<R: tauri::Runtime>(
) -> impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        commands::version::get_version,
        commands::settings::get_setting,
        commands::settings::set_setting,
        commands::library::scan_library,
        commands::library::assets_list,
        commands::library::folders_list,
        commands::library::assets_set_rating,
        commands::library::assets_set_rating_many,
        commands::library::assets_set_favorite_many,
        commands::library::assets_toggle_favorite,
        commands::library::reveal_in_explorer,
        commands::library::reveal_asset,
        commands::keeps::keeps_confirm,
        commands::keeps::keeps_revoke,
        commands::keeps::keeps_summary,
        commands::screening_drafts::screening_draft_save,
        commands::screening_drafts::screening_draft_load,
        commands::screening_drafts::screening_draft_clear,
        commands::screening_drafts::screening_drafts_summary,
        commands::tags::tags_list,
        commands::tags::asset_tags_get,
        commands::tags::asset_tags_set,
        commands::ops::ops_assign,
        commands::ops::ops_undo,
        commands::ops::ops_redo,
        commands::ops::ops_undo_latest,
        commands::ops::ops_redo_latest,
        commands::ops::ops_op_items,
        commands::ops::ops_list,
        commands::ops::chars_list,
        commands::dups::dups_detect,
        commands::dups::dups_list,
        commands::dups::dups_set_keeper,
        commands::dups::dups_set_ignored,
        commands::dups::dups_process,
        commands::ai::ai_status,
        commands::ai::ai_build_reference,
        commands::ai::ai_reference_status,
        system_text_scale,
        commands::ai::ai_identify,
        commands::ai::ai_cluster,
        commands::ai::ai_calibrate,
        commands::ai::ai_feedback_add,
        commands::ai::ai_feedback_stats,
        commands::ai::ai_latest_runs,
        commands::ai::ai_models_list,
        commands::ai::ai_model_import,
        commands::ai::ai_model_delete,
        commands::ai::ai_model_switch,
        commands::ai::ai_model_switch_status,
        commands::ai::ai_model_evaluate,
        commands::cover_head::cover_head_box,
        commands::import::import_preview,
        commands::import::import_run,
        commands::import::import_undo,
        commands::collections::collections_list,
        commands::collections::collections_create,
        commands::collections::collections_create_manual,
        commands::collections::collections_rename_manual,
        commands::collections::collections_delete,
        commands::collections::collections_manual_add_assets,
        commands::collections::collections_manual_remove_assets,
        commands::collections::collections_for_asset,
        commands::collections::collections_assets,
        commands::characters::characters_list,
        commands::characters::characters_detail,
        commands::characters::characters_update,
        commands::characters::characters_create,
        commands::characters::characters_delete,
        commands::characters::characters_set_cover,
        commands::characters::characters_rename,
        commands::characters::characters_merge,
        commands::characters::characters_undo,
        commands::trash::trash_assets,
        commands::trash::trash_list,
        commands::trash::trash_preview_overview,
        commands::trash::trash_preview_region,
        commands::trash::trash_restore,
        commands::trash::trash_purge,
        commands::trash::trash_empty,
        commands::organize::organize_start,
        commands::organize::organize_state,
        commands::organize::organize_list,
        commands::organize::organize_review,
        commands::organize::organize_groups,
        commands::organize::organize_defer,
        commands::organize::organize_undefer,
        commands::organize::organize_reject,
        commands::organize::organize_exclude,
        commands::organize::organize_group_create,
        commands::organize::organize_group_add,
        commands::organize::organize_group_unlock,
        commands::organize::organize_group_update,
        commands::organize::organize_group_suggestions,
        commands::organize::organize_group_archive,
        commands::organize::organize_confirm,
        commands::organize::organize_retry_conflict,
        commands::organize::organize_retry_feedback,
        commands::organize::organize_run_ai,
        commands::organize::organize_retry_docs,
        commands::organize::organize_restore_docs,
        commands::preview::preview_overview,
        commands::preview::preview_region,
        commands::preview::preview_cancel,
        commands::system::system_info,
        commands::system::cache_clear,
        commands::system::db_backup,
        commands::system::job_cancel,
        commands::system::setup_state,
    ]
}

fn not_found() -> tauri::http::Response<Vec<u8>> {
    use tauri::http::{Response, StatusCode};
    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .body(Vec::new())
        .expect("build response")
}

/// Thumbnails are content-hash keyed and never change for a given URL, so the
/// WebView may cache them forever (keeps remounts / view switches instant).
fn jpeg_response(bytes: Vec<u8>) -> tauri::http::Response<Vec<u8>> {
    use tauri::http::{header, Response};
    Response::builder()
        .header(header::CONTENT_TYPE, "image/jpeg")
        .header(header::CACHE_CONTROL, "public, max-age=31536000, immutable")
        .body(bytes)
        .expect("build response")
}

/// Read Windows Accessibility → Text size without changing any settings.
#[tauri::command(async)]
fn system_text_scale() -> u32 {
    #[cfg(windows)]
    {
        #[link(name = "advapi32")]
        extern "system" {
            fn RegGetValueW(
                key: isize,
                sub: *const u16,
                name: *const u16,
                flags: u32,
                ty: *mut u32,
                data: *mut u32,
                size: *mut u32,
            ) -> i32;
        }
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
        let mut value = 100;
        let mut size = 4;
        // HKCU, RRF_RT_REG_DWORD. Both UTF-16 strings live through the call.
        let status = unsafe {
            RegGetValueW(
                0x80000001u32 as i32 as isize,
                wide(r"Software\Microsoft\Accessibility").as_ptr(),
                wide("TextScaleFactor").as_ptr(),
                0x10,
                std::ptr::null_mut(),
                &mut value,
                &mut size,
            )
        };
        if status == 0 {
            return value.clamp(100, 225);
        }
    }
    100
}
