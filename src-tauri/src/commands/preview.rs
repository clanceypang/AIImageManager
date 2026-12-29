//! Detail preview IPC commands (docs/13 §3).
//!
//! Read-only commands used by `DetailPreview`: the fit-to-window overview and
//! on-demand original-pixel regions (full decode when within budget, bounded
//! scanline decoding for oversized PNG/JPEG). Asset ids are resolved against
//! the active library root so the frontend can never point the decoder at an
//! arbitrary path. Optional request tokens let the UI cancel abandoned
//! requests when flipping images quickly.

use std::path::Path;

use rusqlite::OptionalExtension;
use tauri::State;

use crate::core::preview::{self, PreviewOverviewDto, PreviewRegionDto};
use crate::AppState;

const ACTIVE_ROOT_SQL: &str =
    "COALESCE((SELECT id FROM roots WHERE enabled = 1 ORDER BY id ASC LIMIT 1), -1)";

/// Resolve an asset id to its file path within the active library (active
/// rows win; recycled rows remain previewable from their `_aim_public_trash` path).
fn asset_path(state: &AppState, asset_id: i64) -> Result<Option<String>, String> {
    state
        .readers
        .with(|conn| {
            let row = conn
                .query_row(
                    &format!(
                        "SELECT path FROM assets
                         WHERE id = ?1 AND status IN ('active', 'deleted')
                           AND root_id = {ACTIVE_ROOT_SQL}"
                    ),
                    [asset_id],
                    |r| r.get::<_, String>(0),
                )
                .optional()?;
            Ok(row)
        })
        .map_err(|e| e.to_string())
}

/// Fit-to-window overview of an asset. Always resolves to a structured DTO
/// (`ok` / `missing` / `corrupt` / `decode_failed` / `too_large` /
/// `cancelled`) so the UI can show the precise failure reason.
#[tauri::command]
pub async fn preview_overview(
    state: State<'_, AppState>,
    asset_id: i64,
    request_token: Option<String>,
) -> Result<PreviewOverviewDto, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let Some(path) = asset_path(&st, asset_id)? else {
            return Ok(preview::missing_overview(
                asset_id,
                "图片不存在或已被移出当前图库",
            ));
        };
        Ok(preview::overview_for_path_with(
            Path::new(&path),
            asset_id,
            request_token.as_deref(),
        ))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Original-pixel detail for the visible region of an asset. Coordinates are
/// in EXIF-oriented source pixels; the backend clamps them to the image and
/// caps the output at `REGION_MAX_EDGE` (reported via `scale`).
#[tauri::command]
pub async fn preview_region(
    state: State<'_, AppState>,
    asset_id: i64,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    request_token: Option<String>,
) -> Result<PreviewRegionDto, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let Some(path) = asset_path(&st, asset_id)? else {
            return Ok(preview::missing_region(
                asset_id,
                "图片不存在或已被移出当前图库",
            ));
        };
        Ok(preview::region_for_path_with(
            Path::new(&path),
            asset_id,
            x,
            y,
            width,
            height,
            request_token.as_deref(),
        ))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Cancel an in-flight (or queued) preview request by its token. The decode
/// loop observes the flag between rows/stripes and releases the decode gate.
#[tauri::command(async)]
pub fn preview_cancel(token: String) {
    preview::cancel_request(&token);
}
