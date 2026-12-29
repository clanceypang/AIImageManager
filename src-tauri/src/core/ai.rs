use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::error::{AppError, AppResult};

/// Embedding cache key / manifest version: bump when the model or
/// preprocessing changes. v2: crop margin 0.20 (was 0.35) + content-hash
/// keyed embedding cache.
pub const MODEL_VERSION: &str = "w600k_r50-f32-v2";

/// Stable error codes emitted by the Python sidecar for image read/decode
/// failures. These are distinct from a successful read with no face (which
/// the sidecar reports as `status: "no_face"` / `face: false` without an
/// `error` object).
pub const ERR_IMAGE_DECODE: &str = "IMAGE_DECODE_ERROR";
pub const ERR_IMAGE_TOO_LARGE: &str = "IMAGE_TOO_LARGE";
pub const ERR_IMAGE_MISSING: &str = "IMAGE_MISSING";

/// Translate a sidecar error payload into a user-facing message that keeps
/// image read/decode failures distinct from generic AI failures.
pub fn format_sidecar_error(code: Option<&str>, message: &str) -> String {
    match code {
        Some(ERR_IMAGE_MISSING) => format!("图片文件不存在或无法打开：{message}"),
        Some(ERR_IMAGE_TOO_LARGE) => format!("图片尺寸过大，超出安全解码上限：{message}"),
        Some(ERR_IMAGE_DECODE) => format!("图片读取或解码失败：{message}"),
        _ => message.to_string(),
    }
}

/// Classify a user-facing message produced by [`format_sidecar_error`] back
/// into its stable sidecar error code (for callers that only have the
/// command's `String` error).
pub fn sidecar_error_code(message: &str) -> Option<&'static str> {
    if message.starts_with("图片读取或解码失败：") {
        Some(ERR_IMAGE_DECODE)
    } else if message.starts_with("图片尺寸过大，超出安全解码上限：") {
        Some(ERR_IMAGE_TOO_LARGE)
    } else if message.starts_with("图片文件不存在或无法打开：") {
        Some(ERR_IMAGE_MISSING)
    } else {
        None
    }
}

/// Where to find the AI sidecar (dev venv layout or a packaged exe).
#[derive(Debug, Clone)]
pub struct SidecarPaths {
    pub program: PathBuf,
    pub args: Vec<PathBuf>,
    pub models: Option<PathBuf>,
}

#[cfg(windows)]
fn no_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}
#[cfg(not(windows))]
fn no_window(_cmd: &mut Command) {}

/// Release builds load only the explicitly installed public runtime.
pub fn resolve_sidecar() -> Option<SidecarPaths> {
    resolve_sidecar_with_models(None)
}
pub fn resolve_sidecar_with_models(override_dir: Option<PathBuf>) -> Option<SidecarPaths> {
    let mut models = override_dir.filter(|p| p.is_absolute());
    let mut roots = Vec::new();
    if cfg!(debug_assertions) {
        models = models.or_else(|| std::env::var_os("AIMP_MODELS").map(PathBuf::from));
        if let Some(dir) = std::env::var_os("AIMP_SIDECAR") {
            roots.push(PathBuf::from(dir));
        }
    }
    let runtime = std::env::current_exe()
        .ok()?
        .parent()?
        .join("ai_public_runtime");
    roots.push(runtime.clone());
    for root in roots {
        if root == runtime {
            let program = root.join("ai_public_runtime.exe");
            if program.is_file() {
                return Some(SidecarPaths {
                    program,
                    args: vec![],
                    models,
                });
            }
            continue;
        }
        let python = root.join(".venv/Scripts/python.exe");
        let script = root.join("ai_sidecar/main.py");
        if python.exists() && script.exists() {
            return Some(SidecarPaths {
                program: python,
                args: vec![script],
                models,
            });
        }
        // PyInstaller onedir built by sidecar/build-sidecar.sh.
        let packed_dist = root.join("dist/ai_sidecar/ai_sidecar.exe");
        if packed_dist.exists() {
            return Some(SidecarPaths {
                program: packed_dist,
                args: Vec::new(),
                models,
            });
        }
        let packed = root.join("ai_sidecar.exe");
        if packed.exists() {
            return Some(SidecarPaths {
                program: packed,
                args: Vec::new(),
                models,
            });
        }
    }
    None
}

/// One sidecar process speaking JSONL over stdio.
pub struct Sidecar {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<String>,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    next_id: u64,
}

impl Sidecar {
    pub fn spawn(paths: &SidecarPaths) -> AppResult<Self> {
        let mut cmd = Command::new(&paths.program);
        cmd.args(&paths.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd.env_remove("AIMP_MODELS");
        if let Some(models) = &paths.models {
            cmd.env("AIMP_MODELS", models);
        }
        // Force UTF-8 on the child's stdio regardless of the Windows code page.
        cmd.env("PYTHONIOENCODING", "utf-8:replace")
            .env("PYTHONUTF8", "1")
            // Read-only sidecar sources must not gain __pycache__ writes.
            .env("PYTHONDONTWRITEBYTECODE", "1");
        no_window(&mut cmd);

        let mut child = cmd.spawn().map_err(AppError::Io)?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| AppError::Other("无法打开 AI 边车 stdin".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AppError::Other("无法打开 AI 边车 stdout".into()))?;
        let stderr = child.stderr.take();

        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                match line {
                    Ok(l) => {
                        if tx.send(l).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });

        // Keep the last stderr lines so crashes/model loading errors surface
        // in the IPC error message instead of being discarded.
        let stderr_tail: Arc<Mutex<VecDeque<String>>> = Arc::new(Mutex::new(VecDeque::new()));
        if let Some(stderr) = stderr {
            let tail = stderr_tail.clone();
            std::thread::spawn(move || {
                // Read raw bytes and decode lossily: a non-UTF-8 byte from a
                // localized child traceback must not kill the drain thread.
                let mut reader = BufReader::new(stderr);
                let mut buf: Vec<u8> = Vec::new();
                loop {
                    buf.clear();
                    match reader.read_until(b'\n', &mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let line = String::from_utf8_lossy(&buf)
                                .trim_end_matches(['\r', '\n'])
                                .to_string();
                            if line.is_empty() {
                                continue;
                            }
                            if let Ok(mut guard) = tail.lock() {
                                if guard.len() >= 30 {
                                    guard.pop_front();
                                }
                                guard.push_back(line);
                            }
                        }
                    }
                }
            });
        }

        Ok(Self {
            child,
            stdin,
            rx,
            stderr_tail,
            next_id: 1,
        })
    }

    /// Send a request and wait for its matching response (no progress /
    /// cancellation). Errors include captured stderr lines when the process
    /// exits unexpectedly.
    pub fn request(&mut self, cmd: &str, payload: Value, timeout: Duration) -> AppResult<Value> {
        self.request_with(cmd, payload, timeout, None, None)
    }

    /// Streaming request: handles `event: "progress"` lines via `progress`,
    /// checks `cancel` every ~120 ms, and distinguishes timeouts, process
    /// exit (with stderr tail) and business errors.
    pub fn request_with(
        &mut self,
        cmd: &str,
        payload: Value,
        timeout: Duration,
        mut progress: Option<&mut dyn FnMut(u64, u64)>,
        cancel: Option<&dyn Fn() -> bool>,
    ) -> AppResult<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let req = json!({ "id": id, "cmd": cmd, "payload": payload });
        writeln!(self.stdin, "{req}").map_err(AppError::Io)?;
        self.stdin.flush().map_err(AppError::Io)?;

        let start = Instant::now();
        loop {
            if let Some(c) = cancel {
                if c() {
                    return Err(AppError::Other("已取消".into()));
                }
            }
            let elapsed = start.elapsed();
            if elapsed >= timeout {
                return Err(AppError::Other("AI 边车响应超时".into()));
            }
            let slice = Duration::from_millis(120).min(timeout - elapsed);
            match self.rx.recv_timeout(slice) {
                Ok(line) => {
                    let Ok(v) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    if v.get("id").and_then(Value::as_i64) != Some(id as i64) {
                        continue;
                    }
                    if v.get("event").and_then(Value::as_str) == Some("progress") {
                        if let Some(cb) = progress.as_deref_mut() {
                            let done = v.get("done").and_then(Value::as_u64).unwrap_or(0);
                            let total = v.get("total").and_then(Value::as_u64).unwrap_or(0);
                            cb(done, total);
                        }
                        continue;
                    }
                    if v.get("ok").and_then(Value::as_bool) == Some(true) {
                        return Ok(v.get("data").cloned().unwrap_or(Value::Null));
                    }
                    let code = v.pointer("/error/code").and_then(Value::as_str);
                    let raw_msg = v
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("AI 处理失败");
                    return Err(AppError::Other(format_sidecar_error(code, raw_msg)));
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    // Let the stderr reader catch the traceback / loader error.
                    std::thread::sleep(Duration::from_millis(80));
                    let tail = self
                        .stderr_tail
                        .lock()
                        .map(|t| t.iter().cloned().collect::<Vec<_>>().join(" | "))
                        .unwrap_or_default();
                    let code = self.child.try_wait().ok().flatten().and_then(|s| s.code());
                    let mut msg = String::from("AI 边车进程已退出");
                    if let Some(c) = code {
                        msg.push_str(&format!("（退出码 {c}）"));
                    }
                    if !tail.is_empty() {
                        msg.push_str(&format!("：{tail}"));
                    }
                    return Err(AppError::Other(msg));
                }
            }
        }
    }

    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Last few stderr lines (diagnostics).
    pub fn stderr_tail(&self) -> Vec<String> {
        self.stderr_tail
            .lock()
            .map(|t| t.iter().cloned().collect())
            .unwrap_or_default()
    }
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        // On Windows the venv `python.exe` is a launcher that spawns the real
        // interpreter; killing only the launcher can leave the worker behind.
        // `taskkill /T` terminates the whole process tree, then reap.
        #[cfg(windows)]
        {
            let pid = self.child.id().to_string();
            let mut cmd = Command::new("taskkill");
            cmd.args(["/F", "/T", "/PID", &pid])
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            no_window(&mut cmd);
            let _ = cmd.status();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Human-readable models directory (for status reporting).
pub fn models_dir() -> Option<PathBuf> {
    resolve_sidecar().and_then(|p| p.models)
}

/// Check that a path's model files exist.
pub fn models_ready(models: &Path) -> bool {
    models.join("face_detect_best_s.onnx").exists()
        && models.join("insight_w600k_r50.onnx").exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidecar_error_messages_distinguish_image_failures() {
        let decode = format_sidecar_error(Some(ERR_IMAGE_DECODE), "boom");
        assert!(decode.starts_with("图片读取或解码失败："));
        assert_eq!(sidecar_error_code(&decode), Some(ERR_IMAGE_DECODE));

        let too_large = format_sidecar_error(Some(ERR_IMAGE_TOO_LARGE), "huge");
        assert!(too_large.starts_with("图片尺寸过大，超出安全解码上限："));
        assert_eq!(sidecar_error_code(&too_large), Some(ERR_IMAGE_TOO_LARGE));

        let missing = format_sidecar_error(Some(ERR_IMAGE_MISSING), "gone");
        assert!(missing.starts_with("图片文件不存在或无法打开："));
        assert_eq!(sidecar_error_code(&missing), Some(ERR_IMAGE_MISSING));

        let generic = format_sidecar_error(Some("AI_ERROR"), "模型错误");
        assert_eq!(generic, "模型错误");
        assert_eq!(sidecar_error_code(&generic), None);

        let legacy = format_sidecar_error(None, "旧错误");
        assert_eq!(legacy, "旧错误");
        assert_eq!(sidecar_error_code(&legacy), None);
    }
}
