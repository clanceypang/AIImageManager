//! A scan may update only the separate local index. Never let a pending write
//! cross a root switch. Tauri owns the permit until the command returns.
use std::{
    path::Path,
    sync::{
        atomic::{AtomicIsize, Ordering},
        Arc,
    },
};
use tauri::ipc::{CommandArg, CommandItem, InvokeError};

pub const READ_ONLY: &str =
    "旧版管理目录或无法核实的路径只允许浏览。请复制照片至独立新目录后整理。";
pub fn legacy(path: &Path) -> bool {
    let Ok(root) = path.canonicalize() else {
        return true;
    };
    ["app.db", "ai_embeddings.sqlite", "ai_reference.npz"]
        .iter()
        .any(|file| root.join(file).exists())
        || root.ancestors().any(|dir| {
            [
                "_docs",
                "_回收站",
                "_导入",
                "_隔离区",
                "_恢复冲突",
                "_疑似重复",
                "_CharSorter", // Reserved marker name only. Never search for an old installation.
                "_staging",
            ]
            .iter()
            .any(|marker| match dir.join(marker).symlink_metadata() {
                Ok(_) => true,
                Err(e) => e.kind() != std::io::ErrorKind::NotFound,
            })
        })
}

pub struct Permit {
    gate: Arc<AtomicIsize>,
    scan: bool,
}
impl Drop for Permit {
    fn drop(&mut self) {
        self.gate
            .fetch_add(if self.scan { 1 } else { -1 }, Ordering::SeqCst);
    }
}
impl<'a, R: tauri::Runtime> CommandArg<'a, R> for Permit {
    fn from_command(item: CommandItem<'a, R>) -> Result<Self, InvokeError> {
        use tauri::Manager;
        let state = item.message.webview_ref().state::<crate::AppState>();
        let gate = state.jobs.library_access.clone();
        let scan = item.name == "scan_library";
        #[allow(deprecated)] // Support Rust 1.87.
        gate.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
            if scan {
                (n == 0).then_some(-1)
            } else {
                (n >= 0).then_some(n + 1)
            }
        })
        .map_err(|_| InvokeError::from("请等待当前操作结束后再切换或修改图库"))?;
        let permit = Self { gate, scan };
        if !scan {
            let blocked = state
                .readers
                .with(|conn| {
                    crate::core::fileops::active_root(conn)
                        .map(|root| root.is_some_and(|r| legacy(&r.path)))
                })
                .unwrap_or(true);
            if blocked {
                return Err(READ_ONLY.into());
            }
        }
        Ok(permit)
    }
}
