//! Shared harness for IPC-level tests: mounts the real `invoke_handler` on
//! Tauri's `MockRuntime` and drives commands exactly like `src/lib/ipc.ts`
//! (same command names + camelCase argument keys) against a temporary library
//! and SQLite database. Never touches the user's app data or library.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use aiimage_lib::core::db::{self, ReadPool};
use aiimage_lib::core::jobs::Jobs;
use aiimage_lib::AppState;
use serde_json::{json, Value};
use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::test::{
    get_ipc_response, mock_builder, mock_context, noop_assets, MockRuntime, INVOKE_KEY,
};
use tauri::webview::InvokeRequest;
use tauri::{App, WebviewWindow, WebviewWindowBuilder};

pub struct Harness {
    _app: App<MockRuntime>,
    webview: WebviewWindow<MockRuntime>,
    pub dir: PathBuf,
    pub lib: PathBuf,
    pub thumb_dir: PathBuf,
}

pub fn make_image(path: &Path, w: u32, h: u32, color: [u8; 3]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("mkdir image parent");
    }
    let img = image::RgbImage::from_pixel(w, h, image::Rgb(color));
    img.save(path).expect("save test image");
}

/// Deterministic pseudo-random-ish colorful image so pHash values differ.
pub fn make_pattern(path: &Path, w: u32, h: u32, seed: u32) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("mkdir image parent");
    }
    let img = image::RgbImage::from_fn(w, h, |x, y| {
        let v = ((x * 13 + y * 7 + seed * 31 + (x ^ y) * 3) % 256) as u8;
        image::Rgb([v, v.wrapping_mul(3).wrapping_add(seed as u8), 255 - v])
    });
    img.save(path).expect("save pattern image");
}

impl Harness {
    pub fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("aiimage-ipc-{name}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).expect("mkdir harness dir");
        let lib = dir.join("library");
        fs::create_dir_all(&lib).expect("mkdir library");
        Self::open(&dir, &lib)
    }

    /// Re-open an existing harness directory (simulates an app restart with a
    /// fresh SQLite connection, read pool and mock app on the same data).
    pub fn open(dir: &Path, lib: &Path) -> Self {
        let dir = dir.to_path_buf();
        let lib = lib.to_path_buf();
        let db_path = dir.join("app.db");
        let conn = db::init(&db_path).expect("init db");
        let readers = Arc::new(ReadPool::open(&db_path, 4).expect("read pool"));
        let thumb_dir = dir.join("thumbs");
        fs::create_dir_all(&thumb_dir).expect("mkdir thumbs");
        let state = AppState {
            db: Arc::new(Mutex::new(conn)),
            readers,
            thumb_dir: thumb_dir.clone(),
            jobs: Arc::new(Jobs::new()),
        };
        let app = mock_builder()
            .manage(state)
            .invoke_handler(aiimage_lib::invoke_handler::<MockRuntime>())
            .build(mock_context(noop_assets()))
            .expect("build mock app");
        let webview = WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .expect("build mock webview");
        Self {
            _app: app,
            webview,
            dir,
            lib,
            thumb_dir,
        }
    }

    pub fn call(&self, cmd: &str, args: Value) -> Result<Value, Value> {
        let req = InvokeRequest {
            cmd: cmd.to_string(),
            callback: CallbackFn(0),
            error: CallbackFn(1),
            url: "http://tauri.localhost".parse().expect("url"),
            body: InvokeBody::Json(args),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.to_string(),
        };
        match get_ipc_response(&self.webview, req) {
            Ok(body) => Ok(body.deserialize::<Value>().unwrap_or(Value::Null)),
            Err(e) => Err(e),
        }
    }

    pub fn ok(&self, cmd: &str, args: Value) -> Value {
        match self.call(cmd, args) {
            Ok(v) => v,
            Err(e) => panic!("command {cmd} failed: {e}"),
        }
    }

    pub fn err(&self, cmd: &str, args: Value) -> String {
        match self.call(cmd, args) {
            Ok(v) => panic!("command {cmd} unexpectedly succeeded: {v}"),
            Err(e) => e.as_str().unwrap_or("").to_string(),
        }
    }

    pub fn root(&self) -> String {
        self.lib.to_string_lossy().to_string()
    }

    pub fn scan(&self) -> Value {
        self.ok("scan_library", json!({ "root": self.root() }))
    }

    pub fn assets(&self, mut args: Value) -> Value {
        let obj = args.as_object_mut().expect("assets args object");
        for key in [
            "folder",
            "tag",
            "search",
            "favorite",
            "collectionId",
            "minRating",
        ] {
            obj.entry(key).or_insert(Value::Null);
        }
        obj.entry("limit").or_insert(json!(200));
        obj.entry("offset").or_insert(json!(0));
        self.ok("assets_list", args)
    }

    pub fn asset(&self, folder: &str, filename: &str) -> Value {
        let list = self.assets(json!({ "folder": folder }));
        list["items"]
            .as_array()
            .expect("items")
            .iter()
            .find(|a| a["filename"] == json!(filename))
            .unwrap_or_else(|| panic!("asset {folder}/{filename} not found: {list}"))
            .clone()
    }

    pub fn asset_id(&self, folder: &str, filename: &str) -> i64 {
        self.asset(folder, filename)["id"]
            .as_i64()
            .expect("asset id")
    }

    /// Open a separate read connection to the harness DB for white-box checks.
    pub fn db(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.dir.join("app.db")).expect("open harness db")
    }

    pub fn cleanup(self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}
