use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};
use tauri::State;

use crate::core::ai::{models_ready, resolve_sidecar_with_models, Sidecar, MODEL_VERSION};
use crate::core::ai_models;
use crate::core::jobs::JobReporter;
use crate::core::{fileops, paths};
use crate::error::{AppError, AppResult};
use crate::AppState;

/// Conservative grouping defaults shared with the organizing workbench
/// (docs/13 §5): tight complete-linkage groups capped to a reviewable size.
pub const CLUSTER_MIN_SIMILARITY: f64 = 0.70;
pub const CLUSTER_MIN_SIZE: u32 = 2;
pub const CLUSTER_MAX_GROUP_SIZE: u32 = 12;

/// A live sidecar process plus the exact paths it was started with, so a
/// changed model directory (or sidecar location) restarts it instead of
/// silently reusing old sessions/models.
struct Spawned {
    sidecar: Sidecar,
    program: PathBuf,
    model_key: String,
    models: Option<PathBuf>,
}

static SIDECAR: OnceLock<Mutex<Option<Spawned>>> = OnceLock::new();

/// Kill the sidecar child process (called on app exit so it cannot keep
/// running — or write a reference file — after the app is gone).
pub fn shutdown_sidecar() {
    if let Some(cell) = SIDECAR.get() {
        if let Ok(mut guard) = cell.lock() {
            *guard = None;
        }
    }
}

struct AiEnv {
    data_dir: PathBuf,
    models_override: Option<PathBuf>,
    model_key: String,
    model: ActiveModel,
}

#[derive(Clone, Debug)]
pub(crate) struct ActiveModel {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub preprocess_version: String,
    pub embed_dim: usize,
    pub fingerprint: String,
    /// Tag stored in ai_runs / organize_items (legacy MODEL_VERSION for the
    /// default ArcFace while weights are unchanged; content fingerprint for
    /// imported models / changed weights).
    pub run_version: String,
    /// Namespace passed to the sidecar embedding cache.
    pub cache_ns: String,
    /// Key stored in reference npz + manifest plan.
    pub ref_key: String,
    pub ref_dir: PathBuf,
    pub builtin: bool,
    pub manifest: ai_models::ModelManifest,
    pub files: Vec<ai_models::ResolvedFile>,
    pub ready: bool,
}

impl ActiveModel {
    fn reference_path(&self) -> PathBuf {
        self.ref_dir.join("ai_reference.npz")
    }
    fn manifest_path(&self) -> PathBuf {
        self.ref_dir.join("ai_reference_manifest.json")
    }
    fn sidecar_spec(&self) -> Value {
        let embed = self.files.iter().find(|f| f.role == "embed");
        let detector = self.files.iter().find(|f| f.role == "detector");
        ai_models::sidecar_spec(
            &self.kind,
            &self.preprocess_version,
            self.embed_dim,
            embed
                .map(|f| f.abs_path.as_path())
                .unwrap_or_else(|| Path::new("")),
            detector.map(|f| f.abs_path.as_path()),
        )
    }
    fn short_fp(&self) -> String {
        self.fingerprint.chars().take(12).collect()
    }
}

const ACTIVE_MODEL_KEY: &str = "ai_model_active_id";
const PREVIOUS_MODEL_KEY: &str = "ai_model_previous_id";
const SWITCH_STATE_KEY: &str = "ai_model_switch";
const LEGACY_FP_KEY: &str = "ai_model_legacy_fp_arcface_default";

static REGISTRY_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static HASH_CACHE: OnceLock<Mutex<HashMap<PathBuf, (u64, i64, String)>>> = OnceLock::new();
static ACTIVE_SWITCHES: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
static ACTIVE_BUILDS: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

struct SetGuard {
    set: &'static OnceLock<Mutex<HashSet<PathBuf>>>,
    key: PathBuf,
}

impl Drop for SetGuard {
    fn drop(&mut self) {
        if let Some(m) = self.set.get() {
            if let Ok(mut g) = m.lock() {
                g.remove(&self.key);
            }
        }
    }
}

fn try_set_guard(set: &'static OnceLock<Mutex<HashSet<PathBuf>>>, key: &Path) -> Option<SetGuard> {
    let cell = set.get_or_init(|| Mutex::new(HashSet::new()));
    let mut g = cell.lock().ok()?;
    if !g.insert(key.to_path_buf()) {
        return None;
    }
    Some(SetGuard {
        set,
        key: key.to_path_buf(),
    })
}

fn is_set_busy(set: &'static OnceLock<Mutex<HashSet<PathBuf>>>, key: &Path) -> bool {
    set.get()
        .and_then(|cell| cell.lock().ok().map(|g| g.contains(key)))
        .unwrap_or(false)
}

fn ai_env(state: &AppState) -> Result<AiEnv, String> {
    let data_dir = state
        .thumb_dir
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| "数据目录不可用".to_string())?;
    let models_override = models_override(state);
    let model = active_model(state, &data_dir)?;
    let model_key = model.ref_key.clone();
    Ok(AiEnv {
        model_key,
        data_dir,
        models_override,
        model,
    })
}

fn env_for_model(data_dir: &Path, models_override: Option<PathBuf>, model: ActiveModel) -> AiEnv {
    let model_key = model.ref_key.clone();
    AiEnv {
        data_dir: data_dir.to_path_buf(),
        models_override,
        model_key,
        model,
    }
}

fn setting_get(state: &AppState, key: &str) -> Option<String> {
    state
        .readers
        .with(|conn| {
            Ok(conn
                .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                    r.get::<_, String>(0)
                })
                .optional()?)
        })
        .ok()
        .flatten()
}

fn setting_set(state: &AppState, key: &str, value: &str) -> Result<(), String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        rusqlite::params![key, value],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Write a settings row on a short-lived connection so model resolution never
/// needs to take the global writer mutex (which may already be held by some
/// callers reading reference state).
fn setting_set_detached(data_dir: &Path, key: &str, value: &str) -> Result<(), String> {
    let db_path = data_dir.join("app.db");
    if !db_path.exists() {
        return Ok(());
    }
    let conn = Connection::open(db_path).map_err(|e| e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_secs(5)).ok();
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        rusqlite::params![key, value],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn setting_set_tx(state: &AppState, pairs: &[(&str, &str)]) -> Result<(), String> {
    let mut conn = state.db.lock().map_err(|e| e.to_string())?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    for (key, value) in pairs {
        tx.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            rusqlite::params![key, value],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
}

fn models_override(state: &AppState) -> Option<PathBuf> {
    setting_get(state, "ai_models_dir")
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
}

fn registry_path(data_dir: &Path) -> PathBuf {
    data_dir.join("ai_models_registry.json")
}

fn load_registry(data_dir: &Path) -> Result<ai_models::RegistryFile, String> {
    let path = registry_path(data_dir);
    if !path.exists() {
        return Ok(ai_models::RegistryFile {
            schema_version: ai_models::SCHEMA_VERSION,
            models: Vec::new(),
        });
    }
    let raw = std::fs::read_to_string(&path).map_err(|e| format!("无法读取模型注册表：{e}"))?;
    serde_json::from_str(&raw).map_err(|e| format!("模型注册表格式损坏：{e}"))
}

fn save_registry(data_dir: &Path, reg: &ai_models::RegistryFile) -> Result<(), String> {
    let value = serde_json::to_value(reg).map_err(|e| e.to_string())?;
    ai_models::write_json_atomic(&registry_path(data_dir), &value)
        .map_err(|e| format!("保存模型注册表失败：{e}"))
}

fn cached_file_sha(path: &Path) -> Result<(String, u64), String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("无法读取模型文件：{e}"))?;
    if !meta.is_file() {
        return Err("模型路径不是普通文件".into());
    }
    let size = meta.len();
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
        .unwrap_or(0);
    let cell = HASH_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(cache) = cell.lock() {
        if let Some((s, m, sha)) = cache.get(path) {
            if *s == size && *m == mtime {
                return Ok((sha.clone(), size));
            }
        }
    }
    let sha = ai_models::sha256_file(path)?;
    if let Ok(mut cache) = cell.lock() {
        cache.insert(path.to_path_buf(), (size, mtime, sha.clone()));
    }
    Ok((sha, size))
}

fn builtin_models_dir(_state: &AppState, override_dir: Option<&PathBuf>) -> Option<PathBuf> {
    resolve_sidecar_with_models(override_dir.cloned())
        .and_then(|p| p.models)
        .or_else(|| override_dir.cloned().filter(|p| !p.as_os_str().is_empty()))
}

fn resolve_builtin_model(
    state: &AppState,
    data_dir: &Path,
    override_dir: Option<&PathBuf>,
    lenient: bool,
) -> Result<ActiveModel, String> {
    let dir = builtin_models_dir(state, override_dir);
    let specs = [
        ("embed", "insight_w600k_r50.onnx"),
        ("detector", "face_detect_best_s.onnx"),
    ];
    let mut files = Vec::new();
    let mut entries = Vec::new();
    let mut all_ready = true;
    for (role, name) in specs {
        let abs = dir
            .as_ref()
            .map(|d| d.join(name))
            .unwrap_or_else(|| PathBuf::from(name));
        let meta = if dir.is_some() {
            std::fs::metadata(&abs).ok().filter(|m| m.is_file())
        } else {
            None
        };
        if let Some(meta) = meta {
            match cached_file_sha(&abs) {
                Ok((sha, size)) => {
                    entries.push((role.to_string(), sha.clone(), size));
                    files.push(ai_models::ResolvedFile {
                        role: role.to_string(),
                        path: name.to_string(),
                        abs_path: abs,
                        exists: true,
                        size,
                        sha256: sha,
                    });
                }
                Err(_e) if lenient => {
                    all_ready = false;
                    files.push(ai_models::ResolvedFile {
                        role: role.to_string(),
                        path: name.to_string(),
                        abs_path: abs,
                        exists: false,
                        size: meta.len(),
                        sha256: String::new(),
                    });
                }
                Err(e) => return Err(e),
            }
        } else {
            all_ready = false;
            if !lenient {
                return Err("AI 组件未安装：缺少人脸模型文件".into());
            }
            files.push(ai_models::ResolvedFile {
                role: role.to_string(),
                path: name.to_string(),
                abs_path: abs,
                exists: false,
                size: 0,
                sha256: String::new(),
            });
        }
    }
    if !all_ready && !lenient {
        return Err("AI 组件未安装：缺少人脸模型文件".into());
    }
    let fingerprint = if entries.is_empty() {
        String::new()
    } else {
        ai_models::model_fingerprint(
            ai_models::ARC_FACE_KIND,
            ai_models::ARC_FACE_PREPROCESS,
            512,
            &entries,
        )
    };
    let stored_fp = setting_get(state, LEGACY_FP_KEY);
    let legacy_compatible = match stored_fp {
        Some(fp) => !fingerprint.is_empty() && fp == fingerprint,
        None => {
            if !fingerprint.is_empty() {
                let _ = setting_set_detached(data_dir, LEGACY_FP_KEY, &fingerprint);
            }
            !fingerprint.is_empty()
        }
    };
    let short: String = fingerprint.chars().take(16).collect();
    let (run_version, cache_ns, ref_key, ref_dir) = if fingerprint.is_empty() {
        // Model files missing: keep metadata/reference status calls usable and
        // keep the legacy key for compatibility; actual AI calls still fail
        // with the explicit "缺少人脸模型文件" error in with_sidecar_env.
        (
            MODEL_VERSION.to_string(),
            MODEL_VERSION.to_string(),
            format!("{MODEL_VERSION}-missing"),
            data_dir.to_path_buf(),
        )
    } else if legacy_compatible {
        let legacy_key = dir
            .as_ref()
            .map(|d| ai_models::legacy_model_key(d))
            .unwrap_or_else(|| format!("{MODEL_VERSION}-missing"));
        (
            MODEL_VERSION.to_string(),
            MODEL_VERSION.to_string(),
            legacy_key,
            data_dir.to_path_buf(),
        )
    } else {
        let run = format!("{MODEL_VERSION}#{short}");
        (
            run.clone(),
            run,
            format!("fp-{fingerprint}"),
            data_dir
                .join("ai_model_data")
                .join(format!("arcface-default-{short}")),
        )
    };
    let manifest = ai_models::ModelManifest {
        schema_version: ai_models::SCHEMA_VERSION,
        id: ai_models::DEFAULT_MODEL_ID.to_string(),
        name: "ArcFace 人脸识别（内置默认）".to_string(),
        kind: ai_models::ARC_FACE_KIND.to_string(),
        preprocess_version: ai_models::ARC_FACE_PREPROCESS.to_string(),
        embed_dim: 512,
        files: files
            .iter()
            .map(|f| ai_models::ModelFile {
                role: f.role.clone(),
                path: f.path.clone(),
                sha256: f.sha256.clone(),
                size: f.size,
            })
            .collect(),
        version: Some("w600k_r50 · 112 crop margin 0.20".into()),
        license: None,
        notes: Some("内置默认模型；兼容旧版 MODEL_VERSION/缓存与参照映射".into()),
        url: None,
    };
    Ok(ActiveModel {
        id: ai_models::DEFAULT_MODEL_ID.to_string(),
        name: manifest.name.clone(),
        kind: manifest.kind.clone(),
        preprocess_version: manifest.preprocess_version.clone(),
        embed_dim: manifest.embed_dim,
        fingerprint,
        run_version,
        cache_ns,
        ref_key,
        ref_dir,
        builtin: true,
        manifest,
        files,
        ready: all_ready,
    })
}

fn resolve_installed_model(
    data_dir: &Path,
    entry: &ai_models::InstalledModel,
    lenient: bool,
) -> Result<ActiveModel, String> {
    let m = &entry.manifest;
    ai_models::validate_kind_settings(&m.kind, &m.preprocess_version, m.embed_dim)?;
    let cast: Vec<(String, String, u64)> = m
        .files
        .iter()
        .map(|f| (f.role.clone(), f.sha256.clone(), f.size))
        .collect();
    let recomputed =
        ai_models::model_fingerprint(&m.kind, &m.preprocess_version, m.embed_dim, &cast);
    if recomputed != entry.fingerprint {
        return Err("模型注册表指纹与清单不一致，请重新导入该模型包".into());
    }
    let base = data_dir.join("ai_models").join("installed").join(&m.id);
    let mut files = Vec::new();
    let mut ready = true;
    for f in &m.files {
        let rel = ai_models::safe_rel_path(&f.path)?;
        let abs = base.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        let meta = std::fs::symlink_metadata(&abs).ok();
        let exists = meta
            .as_ref()
            .map(|x| x.is_file() && x.len() == f.size)
            .unwrap_or(false);
        if !exists {
            ready = false;
            if !lenient {
                return Err(format!(
                    "模型文件缺失或大小变化：{}，请重新导入模型包",
                    f.path
                ));
            }
        }
        files.push(ai_models::ResolvedFile {
            role: f.role.clone(),
            path: f.path.clone(),
            abs_path: abs,
            exists,
            size: meta.map(|x| x.len()).unwrap_or(f.size),
            sha256: f.sha256.clone(),
        });
    }
    let fp = entry.fingerprint.clone();
    let short: String = fp.chars().take(16).collect();
    let kind = m.kind.trim().to_ascii_lowercase();
    let ref_dir = data_dir
        .join("ai_model_data")
        .join(format!("{}-{short}", m.id));
    Ok(ActiveModel {
        id: m.id.clone(),
        name: m.name.clone(),
        kind,
        preprocess_version: m.preprocess_version.clone(),
        embed_dim: m.embed_dim,
        fingerprint: fp.clone(),
        run_version: fp.clone(),
        cache_ns: format!("m-{fp}"),
        ref_key: fp,
        ref_dir,
        builtin: false,
        manifest: m.clone(),
        files,
        ready,
    })
}

fn active_model(state: &AppState, data_dir: &Path) -> Result<ActiveModel, String> {
    let override_dir = models_override(state);
    let id = setting_get(state, ACTIVE_MODEL_KEY)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| ai_models::DEFAULT_MODEL_ID.to_string());
    if id == ai_models::DEFAULT_MODEL_ID {
        return resolve_builtin_model(state, data_dir, override_dir.as_ref(), true);
    }
    let reg = load_registry(data_dir)?;
    if let Some(entry) = reg.models.iter().find(|m| m.manifest.id == id) {
        return resolve_installed_model(data_dir, entry, false);
    }
    // Missing active model (e.g., manual registry cleanup): keep the app usable
    // by falling back to the built-in default without touching model data.
    resolve_builtin_model(state, data_dir, override_dir.as_ref(), true)
}

fn load_model_by_id(state: &AppState, id: &str) -> Result<(ActiveModel, Option<PathBuf>), String> {
    let data_dir = state
        .thumb_dir
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| "数据目录不可用".to_string())?;
    let override_dir = models_override(state);
    if id == ai_models::DEFAULT_MODEL_ID {
        let m = resolve_builtin_model(state, &data_dir, override_dir.as_ref(), false)?;
        return Ok((m, override_dir));
    }
    let reg = load_registry(&data_dir)?;
    let entry = reg
        .models
        .iter()
        .find(|m| m.manifest.id == id)
        .ok_or_else(|| format!("模型不存在：{id}"))?;
    Ok((
        resolve_installed_model(&data_dir, entry, false)?,
        override_dir,
    ))
}

/// Current run/history tag for the active model. Used by organize.rs so
/// organize_items/ai_runs produced under another model are never mixed in.
pub(crate) fn current_run_version(state: &AppState) -> Result<String, String> {
    let data_dir = state
        .thumb_dir
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| "数据目录不可用".to_string())?;
    Ok(active_model(state, &data_dir)?.run_version)
}

fn cache_path(env: &AiEnv) -> String {
    env.data_dir
        .join("ai_embeddings.sqlite")
        .to_string_lossy()
        .to_string()
}

fn manifest_path(env: &AiEnv) -> PathBuf {
    env.model.manifest_path()
}

fn reference_path(env: &AiEnv) -> PathBuf {
    env.model.reference_path()
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Embedding cache key sent to the sidecar: content-addressed so edits,
/// purges and rowid reuse can never return a stale embedding.
fn cache_key(content_hash: Option<&str>, id: i64) -> String {
    match content_hash.map(str::trim).filter(|h| !h.is_empty()) {
        Some(h) => h.to_string(),
        None => format!("id-{id}"),
    }
}

fn with_sidecar_env<T>(
    env: &AiEnv,
    f: impl FnOnce(&mut Sidecar) -> Result<T, String>,
) -> Result<T, String> {
    let paths = resolve_sidecar_with_models(env.models_override.clone())
        .ok_or_else(|| "AI 组件未安装：未找到 AI 边车或模型".to_string())?;
    if env.model.builtin {
        if let Some(models) = &paths.models {
            if !models_ready(models) {
                return Err("AI 组件未安装：缺少人脸模型文件".to_string());
            }
        } else {
            return Err("AI 组件未安装：缺少人脸模型文件".to_string());
        }
    }
    if !env.model.ready {
        return Err("当前模型文件不完整，请重新导入或切换回默认模型".to_string());
    }
    let cell = SIDECAR.get_or_init(|| Mutex::new(None));
    let mut guard = cell.lock().map_err(|e| e.to_string())?;
    let same = guard
        .as_ref()
        .map(|sp| {
            sp.program == paths.program
                && sp.models == paths.models
                && sp.model_key == env.model_key
        })
        .unwrap_or(false);
    if !same {
        // Settings changed (model directory) or sidecar died: drop the old
        // process and spawn with the freshly resolved paths.
        *guard = None;
    }
    if guard.is_none() {
        let sidecar = Sidecar::spawn(&paths).map_err(|e| e.to_string())?;
        *guard = Some(Spawned {
            sidecar,
            program: paths.program.clone(),
            model_key: env.model_key.clone(),
            models: paths.models.clone(),
        });
    }
    let spawned = guard.as_mut().expect("sidecar present");
    match f(&mut spawned.sidecar) {
        Ok(v) => Ok(v),
        Err(e) => {
            // Drop the sidecar on error so the next call respawns it.
            *guard = None;
            Err(e)
        }
    }
}

/// Resolved detector choice for automatic cover head framing (supplement S1).
/// `path: None` means the detector is unavailable and the caller degrades to
/// full `contain` without spawning the sidecar.
pub(crate) struct CoverDetectorChoice {
    pub key: String,
    pub path: Option<PathBuf>,
}

/// Resolve the local face detector reused for cover head framing. The cache
/// key carries the detector file SHA-256 (or a stable unavailable marker) so
/// changing model weights / switching models invalidates geometry caches.
pub(crate) fn cover_detector_info(state: &AppState) -> Result<CoverDetectorChoice, String> {
    let data_dir = state
        .thumb_dir
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| "数据目录不可用".to_string())?;
    let override_dir = models_override(state);
    let active = active_model(state, &data_dir)?;
    let usable = |m: &ActiveModel| -> Option<(String, PathBuf)> {
        if !m.ready {
            return None;
        }
        let det = m
            .files
            .iter()
            .find(|f| f.role == "detector" && f.exists && !f.sha256.is_empty())?;
        if !det.abs_path.is_file() {
            return None;
        }
        Some((det.sha256.clone(), det.abs_path.clone()))
    };
    if let Some((sha, path)) = usable(&active) {
        return Ok(CoverDetectorChoice {
            key: format!("cover-head-v1:det:{sha}"),
            path: Some(path),
        });
    }
    // Whole-image active models (CCIP / DINOv2) have no detector file; reuse
    // the built-in local detector when installed, without touching model
    // management state or the active embedding model.
    if !active.builtin {
        if let Ok(builtin) = resolve_builtin_model(state, &data_dir, override_dir.as_ref(), true) {
            if let Some((sha, path)) = usable(&builtin) {
                return Ok(CoverDetectorChoice {
                    key: format!("cover-head-v1:det:{sha}"),
                    path: Some(path),
                });
            }
        }
    }
    let fp = if active.fingerprint.is_empty() {
        "none"
    } else {
        active.fingerprint.as_str()
    };
    Ok(CoverDetectorChoice {
        key: format!("cover-head-v1:unavailable:{}:{fp}", active.id),
        path: None,
    })
}

/// Run the sidecar `cover_head_box` command with the detector path resolved
/// by the backend (never a frontend-supplied path).
pub(crate) fn sidecar_cover_head_box(
    state: &AppState,
    path: &str,
    detector_path: &str,
) -> Result<Value, String> {
    let data_dir = state
        .thumb_dir
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| "数据目录不可用".to_string())?;
    let model = active_model(state, &data_dir)?;
    let env = env_for_model(&data_dir, models_override(state), model);
    with_sidecar_env(&env, |sc| {
        sc.request(
            "cover_head_box",
            json!({ "path": path, "detector_path": detector_path }),
            Duration::from_secs(8),
        )
        .map_err(|e| e.to_string())
    })
}

#[derive(serde::Serialize)]
pub struct AiModelFileStatus {
    pub role: String,
    pub label: String,
    pub filename: String,
    pub exists: bool,
    pub size: u64,
}

#[derive(serde::Serialize)]
pub struct AiStatus {
    pub available: bool,
    pub python: Option<String>,
    pub models: Option<String>,
    pub reason: Option<String>,
    pub model_version: String,
    pub model_files: Vec<AiModelFileStatus>,
    pub active_model_id: Option<String>,
    pub active_model_name: Option<String>,
    pub active_model_kind: Option<String>,
    pub active_model_fingerprint: Option<String>,
    pub active_model_dim: Option<usize>,
}

fn inspect_model_files(models: Option<&std::path::Path>) -> Vec<AiModelFileStatus> {
    [
        ("detect", "人脸检测模型", "face_detect_best_s.onnx"),
        ("embed", "人脸识别模型", "insight_w600k_r50.onnx"),
    ]
    .into_iter()
    .map(|(role, label, filename)| {
        let meta = models.and_then(|dir| std::fs::metadata(dir.join(filename)).ok());
        AiModelFileStatus {
            role: role.to_string(),
            label: label.to_string(),
            filename: filename.to_string(),
            exists: meta.as_ref().is_some_and(|m| m.is_file()),
            size: meta.map(|m| m.len()).unwrap_or(0),
        }
    })
    .collect()
}

fn runtime_prerequisite() -> Option<&'static str> {
    #[cfg(windows)]
    {
        let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_default())
            .join("System32");
        if [
            "msvcp140.dll",
            "msvcp140_1.dll",
            "vcomp140.dll",
            "vcruntime140.dll",
            "vcruntime140_1.dll",
        ]
        .iter()
        .any(|dll| !system.join(dll).is_file())
        {
            return Some("请从微软手动安装 Visual C++ v14 x64 运行库后重启：https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist");
        }
    }
    None
}

/// Report whether the AI component (sidecar + models) is available.
#[tauri::command(async)]
pub fn ai_status(state: State<'_, AppState>) -> AiStatus {
    let override_dir = models_override(&state);
    let active = ai_env(&state).ok().map(|e| e.model);
    match resolve_sidecar_with_models(override_dir) {
        Some(paths) => {
            let prerequisite = runtime_prerequisite();
            let models_ok = active.as_ref().map(|m| m.ready).unwrap_or(false);
            let model_files = inspect_model_files(paths.models.as_deref());
            let model_version = active
                .as_ref()
                .map(|m| m.run_version.clone())
                .unwrap_or_else(|| MODEL_VERSION.to_string());
            AiStatus {
                available: models_ok && prerequisite.is_none(),
                python: Some(paths.program.to_string_lossy().to_string()),
                models: paths
                    .models
                    .as_ref()
                    .map(|m| m.to_string_lossy().to_string()),
                reason: if let Some(message) = prerequisite {
                    Some(message.to_owned())
                } else if models_ok {
                    None
                } else {
                    Some("未找到可用的 AI 模型文件".to_string())
                },
                model_version,
                model_files,
                active_model_id: active.as_ref().map(|m| m.id.clone()),
                active_model_name: active.as_ref().map(|m| m.name.clone()),
                active_model_kind: active.as_ref().map(|m| m.kind.clone()),
                active_model_fingerprint: active
                    .as_ref()
                    .filter(|m| !m.fingerprint.is_empty())
                    .map(|m| m.fingerprint.clone()),
                active_model_dim: active.as_ref().map(|m| m.embed_dim),
            }
        }
        None => AiStatus {
            available: false,
            python: None,
            models: None,
            reason: Some("未找到 AI 边车（sidecar）".to_string()),
            model_version: MODEL_VERSION.to_string(),
            model_files: inspect_model_files(None),
            active_model_id: active.as_ref().map(|m| m.id.clone()),
            active_model_name: active.as_ref().map(|m| m.name.clone()),
            active_model_kind: active.as_ref().map(|m| m.kind.clone()),
            active_model_fingerprint: active
                .as_ref()
                .filter(|m| !m.fingerprint.is_empty())
                .map(|m| m.fingerprint.clone()),
            active_model_dim: active.as_ref().map(|m| m.embed_dim),
        },
    }
}

/* ---------------- data queries ---------------- */

const ACTIVE_ROOT_SQL: &str =
    "COALESCE((SELECT id FROM roots WHERE enabled = 1 ORDER BY id ASC LIMIT 1), -1)";

/// Digest of the classified training set: asset ids + folders + content
/// hashes. Any membership move/addition/deletion or content change alters
/// the digest, so a reference built from a different labeling is detected as
/// stale (the old name-list-only signature missed all of these).
fn classified_signature(conn: &Connection) -> AppResult<String> {
    let mut stmt = conn.prepare(&format!(
        "SELECT id, folder, COALESCE(content_hash, '') FROM assets
         WHERE status = 'active' AND folder <> '未命名' AND substr(folder, 1, 1) <> '_'
           AND root_id = {ACTIVE_ROOT_SQL}
         ORDER BY id"
    ))?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"classified-v2\n");
    let mut count = 0usize;
    for row in rows {
        let (id, folder, hash) = row?;
        hasher.update(id.to_string().as_bytes());
        hasher.update(b"\0");
        hasher.update(folder.as_bytes());
        hasher.update(b"\0");
        hasher.update(hash.as_bytes());
        hasher.update(b"\n");
        count += 1;
    }
    hasher.update(format!("n={count}").as_bytes());
    Ok(hasher.finalize().to_hex().to_string())
}

/// Classified items for the reference library / calibration. The physical
/// folder is the single source of truth for a label: accepted AI feedback is
/// applied by moving the file into the chosen folder (`ops_assign`), so a
/// later gallery move/rename/merge is always reflected and stale feedback
/// rows can never override the current folder.
fn classified_items(state: &AppState, sampled: bool) -> Result<(i64, Vec<Value>), String> {
    let (root, items, _) = classified_items_with_total(state, sampled, None)?;
    Ok((root, items))
}

const REFERENCE_LIMIT: usize = 24;

fn classified_items_with_total(
    state: &AppState,
    sampled: bool,
    mut covers: Option<&mut HashMap<String, String>>,
) -> Result<(i64, Vec<Value>, BTreeMap<String, usize>), String> {
    state
        .readers
        .with(|conn| {
            // Bind the root and the rows to a single SQLite read snapshot.
            let tx = conn.unchecked_transaction()?;
            let root = fileops::active_root_id(&tx).unwrap_or(-1);
            // Same active-root and folder checks as the character wall. Read
            // pinned covers once and use the existing ordered scan for fallback.
            if let Some(map) = covers.as_deref_mut() {
                let mut pinned = tx.prepare(
                    "SELECT c.name, a.content_hash FROM characters c
                     JOIN assets a ON a.id = c.cover_asset_id AND a.root_id = c.root_id
                     WHERE c.root_id = ?1 AND a.folder = c.name AND a.status = 'active'
                       AND a.content_hash IS NOT NULL AND a.content_hash <> ''",
                )?;
                let mut rows = pinned.query([root])?;
                while let Some(row) = rows.next()? {
                    map.insert(row.get(0)?, row.get(1)?);
                }
            }
            let mut stmt = tx.prepare(
                "SELECT a.id, a.path, a.folder, a.content_hash, a.size, a.mtime
             FROM assets a WHERE a.status = 'active' AND a.folder NOT IN ('', '未命名')
               AND substr(a.folder, 1, 1) <> '_' AND a.root_id = ?1
             ORDER BY a.folder, a.filename, a.id",
            )?;
            let mut rows = stmt.query([root])?;
            let mut items = Vec::new();
            let mut group = Vec::new();
            let mut folder = String::new();
            let mut counts = BTreeMap::new();
            while let Some(row) = rows.next()? {
                let name: String = row.get(2)?;
                if name != folder {
                    if !group.is_empty() {
                        counts.insert(folder, group.len());
                    }
                    drain_group(&mut group, &mut items, sampled);
                    folder = name;
                }
                let id: i64 = row.get(0)?;
                let path: String = row.get(1)?;
                let hash: Option<String> = row.get(3)?;
                let key = match hash.filter(|h| !h.is_empty()) {
                    Some(h) => {
                        if let Some(map) = covers.as_deref_mut() {
                            if !map.contains_key(&folder) {
                                map.insert(folder.clone(), h.clone());
                            }
                        }
                        h
                    }
                    None => format!(
                        "id-{root}-{id}-{}-{}",
                        row.get::<_, i64>(4)?,
                        row.get::<_, i64>(5)?
                    ),
                };
                group.push(json!({"id":id, "char":folder,"path":path,"key":key}));
            }
            if !group.is_empty() {
                counts.insert(folder, group.len());
            }
            drain_group(&mut group, &mut items, sampled);
            Ok((root, items, counts))
        })
        .map_err(|e| e.to_string())
}

fn drain_group(group: &mut Vec<Value>, items: &mut Vec<Value>, sampled: bool) {
    if sampled && group.len() > REFERENCE_LIMIT {
        // Match the original sidecar's evenly spaced filename order.
        let step = group.len() as f64 / REFERENCE_LIMIT as f64;
        for i in 0..REFERENCE_LIMIT {
            items.push(group[(i as f64 * step) as usize].take());
        }
        group.clear();
    } else {
        items.append(group);
    }
}

fn mtime_nanos_of(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

fn db_mtime_matches(stored: i64, nanos: i64) -> bool {
    stored == nanos || (stored > 0 && stored < 1_000_000_000_000 && stored == nanos / 1_000_000_000)
}

/// Load active assets by id (scoped to the active library): sidecar items
/// (`id`, `path`, `key`) plus a lightweight snapshot map. Each file's current
/// metadata is checked against the indexed row so a same-path content swap
/// without a rescan cannot inherit an old embedding/candidate.
fn query_items(state: &AppState, ids: &[i64]) -> Result<(Vec<Value>, Value), String> {
    query_items_scoped(state, ids, false)
}

fn query_items_scoped(
    state: &AppState,
    ids: &[i64],
    only_unnamed: bool,
) -> Result<(Vec<Value>, Value), String> {
    state
        .readers
        .with(|conn| {
            let folder_clause = if only_unnamed {
                " AND folder = '未命名'"
            } else {
                ""
            };
            let mut stmt = conn.prepare(&format!(
                "SELECT id, path, filename, folder, content_hash, size, mtime
                 FROM assets WHERE id = ?1 AND status = 'active' AND root_id = {ACTIVE_ROOT_SQL}{folder_clause}"
            ))?;
            let mut items = Vec::new();
            let mut assets = serde_json::Map::new();
            for id in ids {
                if let Ok(row) = stmt.query_row([id], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, i64>(6)?,
                    ))
                }) {
                    let (id, path, filename, folder, content_hash, size, mtime) = row;
                    let meta = std::fs::metadata(&path).map_err(|_| {
                        AppError::Other(format!(
                            "图片文件缺失，请重新扫描后再试：{filename}"
                        ))
                    })?;
                    if meta.len() as i64 != size || !db_mtime_matches(mtime, mtime_nanos_of(&meta))
                    {
                        return Err(AppError::Other(format!(
                            "图片内容已变化（{filename}），请重新扫描后再试"
                        )));
                    }
                    items.push(json!({
                        "id": id,
                        "path": path,
                        "key": cache_key(content_hash.as_deref(), id),
                    }));
                    assets.insert(
                        id.to_string(),
                        json!({ "filename": filename, "folder": folder, "content_hash": content_hash }),
                    );
                }
            }
            Ok((items, Value::Object(assets)))
        })
        .map_err(|e| e.to_string())
}

const REF_LOG_MAX_BYTES: u64 = 768 * 1024;
const REF_DECODE_EXAMPLE_LIMIT: usize = 20;

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct RefDecodeFailure {
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub reason: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct RefManifest {
    // Optional display metadata. An unreadable detail must never invalidate a reference.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    person_counts: Value,
    model_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model_kind: Option<String>,
    signature: String,
    #[serde(default)]
    plan: Option<SamplePlan>,
    #[serde(default)]
    file_hash: Option<String>,
    chars: usize,
    images: usize,
    skipped: usize,
    created_at: i64,
    #[serde(default)]
    decode_failed_count: usize,
    #[serde(default)]
    decode_failed_examples: Vec<RefDecodeFailure>,
}

fn decode_code_label(code: &str) -> &'static str {
    match code {
        "IMAGE_TOO_LARGE" => "超尺寸/超体积",
        "IMAGE_MISSING" => "文件缺失",
        "IMAGE_DECODE_ERROR" => "读取/解码损坏",
        _ => "读取失败",
    }
}

fn sanitize_failure_reason(raw: &str, full_path: Option<&str>, filename: &str) -> String {
    let mut text = raw.trim().to_string();
    if let Some(p) = full_path.filter(|s| !s.is_empty()) {
        if !filename.is_empty() {
            text = text.replace(p, filename);
        }
    }
    if text.chars().count() > 180 {
        let mut s: String = text.chars().take(177).collect();
        s.push_str("...");
        s
    } else {
        text
    }
}

fn parse_decode_failures(
    items: &[Value],
    stats: &Value,
) -> (Vec<RefDecodeFailure>, HashMap<String, usize>) {
    let mut by_id: HashMap<i64, (&str, &str)> = HashMap::new();
    for it in items {
        if let Some(id) = it.get("id").and_then(Value::as_i64) {
            let path = it.get("path").and_then(Value::as_str).unwrap_or_default();
            let ch = it.get("char").and_then(Value::as_str).unwrap_or_default();
            by_id.insert(id, (path, ch));
        }
    }
    let mut failures = Vec::new();
    let mut failed_by_char: HashMap<String, usize> = HashMap::new();
    let Some(arr) = stats.get("decode_failed").and_then(Value::as_array) else {
        return (failures, failed_by_char);
    };
    for raw in arr {
        let id = raw.get("id").and_then(Value::as_i64);
        let code = raw
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or("IMAGE_DECODE_ERROR")
            .to_string();
        let meta = id.and_then(|i| by_id.get(&i).copied());
        let full_path = meta.map(|(p, _)| p);
        let filename = full_path
            .and_then(|p| std::path::Path::new(p).file_name())
            .and_then(|n| n.to_str())
            .map(str::to_string)
            .or_else(|| id.map(|i| format!("#{i}")))
            .unwrap_or_else(|| "未知文件".to_string());
        let char_name = raw
            .get("char")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .or_else(|| meta.map(|(_, c)| c))
            .unwrap_or_default();
        if !char_name.is_empty() {
            *failed_by_char.entry(char_name.to_string()).or_insert(0) += 1;
        }
        let reason_raw = raw
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("图片读取或解码失败");
        let reason = sanitize_failure_reason(reason_raw, full_path, &filename);
        failures.push(RefDecodeFailure {
            id,
            filename,
            code,
            reason,
        });
    }
    (failures, failed_by_char)
}

fn summarize_decode_failures(failures: &[RefDecodeFailure]) -> String {
    if failures.is_empty() {
        return String::new();
    }
    let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    for f in failures {
        *counts.entry(decode_code_label(&f.code)).or_insert(0) += 1;
    }
    let cats: Vec<String> = counts
        .into_iter()
        .map(|(label, n)| format!("{label} {n} 张"))
        .collect();
    let sample = &failures[0];
    format!(
        "共 {} 张样本读取失败（{}）；首条：{}（{}：{}）",
        failures.len(),
        cats.join("、"),
        sample.filename,
        decode_code_label(&sample.code),
        sample.reason
    )
}

#[derive(Debug, PartialEq, Eq)]
enum ReferenceToleranceDecision {
    Publish,
    Block(String),
}

fn evaluate_reference_tolerance(
    items: &[Value],
    stats: &Value,
    failures: &[RefDecodeFailure],
    failed_by_char: &HashMap<String, usize>,
    old: Option<&RefManifest>,
) -> ReferenceToleranceDecision {
    let images = stats.get("images").and_then(Value::as_u64).unwrap_or(0) as usize;
    let total_planned = items.len();
    let failed_count = failures.len();
    if images == 0 {
        if failed_count > 0 {
            return ReferenceToleranceDecision::Block(format!(
                "参照库构建失败：未检测到可用人脸，且{}。已保留原有参照库，请排查原图后再试",
                summarize_decode_failures(failures)
            ));
        }
        return ReferenceToleranceDecision::Block(
            "参照库构建结果为空：没有检测到可用人脸".to_string(),
        );
    }
    if failed_count == 0 {
        return ReferenceToleranceDecision::Publish;
    }
    let summary = summarize_decode_failures(failures);
    // Hard-block widespread decode failures to avoid silently publishing a degraded reference.
    if failed_count > 50
        || (failed_count > 2 && failed_count * 10 > total_planned)
        || (total_planned > 0 && failed_count * 2 >= total_planned)
    {
        return ReferenceToleranceDecision::Block(format!(
            "大面积样本读取失败（{failed_count}/{total_planned} 张），未替换原有参照库。{summary}。请检查原图后重试"
        ));
    }
    // Hard-block if any character loses all usable samples because of decode failures.
    let no_face_ids: HashSet<i64> = stats
        .get("no_face")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default();
    let mut planned_by_char: HashMap<&str, usize> = HashMap::new();
    let mut no_face_by_char: HashMap<&str, usize> = HashMap::new();
    for it in items {
        let ch = it.get("char").and_then(Value::as_str).unwrap_or_default();
        *planned_by_char.entry(ch).or_insert(0) += 1;
        if let Some(id) = it.get("id").and_then(Value::as_i64) {
            if no_face_ids.contains(&id) {
                *no_face_by_char.entry(ch).or_insert(0) += 1;
            }
        }
    }
    let mut depleted_chars = 0usize;
    for (ch, &f_cnt) in failed_by_char {
        if f_cnt == 0 {
            continue;
        }
        let planned_c = planned_by_char.get(ch.as_str()).copied().unwrap_or(0);
        let no_face_c = no_face_by_char.get(ch.as_str()).copied().unwrap_or(0);
        let valid_c = planned_c.saturating_sub(f_cnt + no_face_c);
        if valid_c == 0 {
            let had_prev_char = old
                .and_then(|m| m.plan.as_ref())
                .map(|p| p.people.contains_key(ch))
                .unwrap_or(true);
            if f_cnt >= planned_c || had_prev_char {
                depleted_chars += 1;
            }
        }
    }
    if depleted_chars > 0 {
        return ReferenceToleranceDecision::Block(format!(
            "有 {depleted_chars} 位人物的全部抽样样本无法提取有效特征，未替换原有参照库。{summary}。请检查原图后重试"
        ));
    }
    ReferenceToleranceDecision::Publish
}

/// Best-effort append of one privacy-safe JSONL diagnostic record to
/// `<data_dir>/ai_reference.log`, rotating to `.1` at `REF_LOG_MAX_BYTES`
/// so total disk usage stays strictly under ~1.5 MiB.
fn append_reference_log(data_dir: &std::path::Path, entry: &Value) {
    use std::io::Write;
    let path = data_dir.join("ai_reference.log");
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() >= REF_LOG_MAX_BYTES {
            let backup = data_dir.join("ai_reference.log.1");
            let _ = std::fs::remove_file(&backup);
            let _ = std::fs::rename(&path, &backup);
        }
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        if let Ok(line) = serde_json::to_string(entry) {
            let _ = writeln!(file, "{line}");
        }
    }
}

fn failure_code_counts(failures: &[RefDecodeFailure]) -> BTreeMap<String, usize> {
    let mut map = BTreeMap::new();
    for f in failures {
        *map.entry(f.code.clone()).or_insert(0) += 1;
    }
    map
}

fn read_manifest(env: &AiEnv) -> Option<RefManifest> {
    let raw = std::fs::read_to_string(manifest_path(env)).ok()?;
    serde_json::from_str(&raw).ok()
}

fn write_manifest(env: &AiEnv, manifest: &RefManifest) -> Result<(), String> {
    let target = manifest_path(env);
    let parent = target
        .parent()
        .ok_or_else(|| "参照清单路径无父目录".to_string())?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let tmp = parent.join(format!(
        "ai_reference_manifest.json.tmp-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::write(
        &tmp,
        serde_json::to_vec_pretty(manifest).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    if let Err(err) = std::fs::rename(&tmp, &target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err.to_string());
    }
    Ok(())
}

// The same ordered sample defines status, freshness and the build payload.
// Keep v2 manifests usable until the next actual change.
#[derive(serde::Serialize, serde::Deserialize, PartialEq, Eq, Debug)]
struct SamplePlan {
    root_id: i64,
    model_key: String,
    people: BTreeMap<String, String>,
}

impl SamplePlan {
    fn signature(&self) -> String {
        blake3::hash(&serde_json::to_vec(self).expect("serializable plan"))
            .to_hex()
            .to_string()
    }
}

fn sample_plan(items: &[Value], root_id: i64, model_key: String) -> SamplePlan {
    let mut people = BTreeMap::new();
    for group in items.chunk_by(|a, b| a["char"] == b["char"]) {
        let name = group[0]["char"].as_str().unwrap_or_default();
        let mut hash = blake3::Hasher::new();
        for sample in group {
            hash.update(sample["key"].as_str().unwrap_or_default().as_bytes());
            hash.update(&[0]);
        }
        people.insert(name.to_owned(), hash.finalize().to_hex().to_string());
    }
    SamplePlan {
        root_id,
        model_key,
        people,
    }
}

fn reference_inputs(
    state: &AppState,
    env: &AiEnv,
    covers: Option<&mut HashMap<String, String>>,
) -> Result<(SamplePlan, Vec<Value>, BTreeMap<String, usize>), String> {
    let (root, samples, classified_images) = classified_items_with_total(state, true, covers)?;
    let plan = sample_plan(&samples, root, env.model_key.clone());
    Ok((plan, samples, classified_images))
}

fn file_hash(path: &std::path::Path) -> Result<String, String> {
    let mut h = blake3::Hasher::new();
    h.update_reader(std::fs::File::open(path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    Ok(h.finalize().to_hex().to_string())
}

#[derive(serde::Serialize)]
pub struct ReferenceStatusInfo {
    pub state: String,
    pub message: Option<String>,
    pub usable: bool,
    action: String,
    total: usize,
    affected: usize,
    examples: Vec<String>,
    images: usize,
    chars: usize,
    skipped: usize,
    created_at: i64,
    planned_images: usize,
    classified_images: usize,
    manifest_model_version: Option<String>,
    current_model_version: String,
    reference_file_exists: bool,
    reference_file_size: u64,
    reference_format: String,
    decode_failed_count: usize,
    decode_failed_examples: Vec<RefDecodeFailure>,
    model_id: String,
    model_name: String,
    model_kind: String,
    model_fingerprint: String,
    model_embed_dim: usize,
    model_preprocess_version: String,
}

fn inspect_reference(
    state: &AppState,
    env: &AiEnv,
    plan: &SamplePlan,
    planned_images: usize,
    classified_images: usize,
    old: Option<&RefManifest>,
) -> ReferenceStatusInfo {
    let path = reference_path(env);
    let file_meta = std::fs::metadata(&path).ok().filter(|m| m.is_file());
    let mut info = ReferenceStatusInfo {
        state: "missing".into(),
        message: Some("参照库尚未构建".into()),
        usable: false,
        action: "build".into(),
        total: plan.people.len(),
        affected: plan.people.len(),
        examples: vec![],
        images: 0,
        chars: 0,
        skipped: 0,
        created_at: 0,
        planned_images,
        classified_images,
        manifest_model_version: None,
        current_model_version: env.model.run_version.clone(),
        reference_file_exists: file_meta.is_some(),
        reference_file_size: file_meta.as_ref().map(|m| m.len()).unwrap_or(0),
        reference_format: "none".into(),
        decode_failed_count: 0,
        decode_failed_examples: vec![],
        model_id: env.model.id.clone(),
        model_name: env.model.name.clone(),
        model_kind: env.model.kind.clone(),
        model_fingerprint: env.model.fingerprint.clone(),
        model_embed_dim: env.model.embed_dim,
        model_preprocess_version: env.model.preprocess_version.clone(),
    };
    if !info.reference_file_exists {
        return info;
    }
    info.action = "rebuild".into();
    let Some(old) = old else {
        info.message = Some("参照库版本清单缺失或无法读取".into());
        return info;
    };
    info.state = "stale".into();
    info.images = old.images;
    info.chars = old.chars;
    info.skipped = old.skipped;
    info.created_at = old.created_at;
    info.manifest_model_version = Some(old.model_version.clone());
    info.reference_format = if old.plan.is_some() {
        "incremental"
    } else {
        "legacy"
    }
    .into();
    info.decode_failed_count = old.decode_failed_count;
    info.decode_failed_examples = old.decode_failed_examples.clone();
    if old.model_version != env.model.run_version
        || old
            .model_fingerprint
            .as_deref()
            .is_some_and(|fp| fp != env.model.fingerprint)
        || old
            .plan
            .as_ref()
            .is_some_and(|p| p.model_key != plan.model_key)
    {
        info.message = Some("参照库模型版本或模型文件已变化".into());
        return info;
    }
    if let Some(prev) = &old.plan {
        if prev.root_id != plan.root_id {
            info.message = Some("参照库属于其他图库".into());
            return info;
        }
        if old.file_hash.is_none()
            || old.file_hash != file_hash(&path).ok()
            || prev.signature() != old.signature
        {
            info.message = Some("参照库文件与版本清单不一致".into());
            return info;
        }
        let added = plan
            .people
            .keys()
            .filter(|k| !prev.people.contains_key(*k))
            .count();
        let removed = prev
            .people
            .keys()
            .filter(|k| !plan.people.contains_key(*k))
            .count();
        let changed: Vec<_> = plan
            .people
            .iter()
            .filter(|(k, v)| prev.people.get(*k) != Some(*v))
            .map(|(k, _)| k)
            .chain(prev.people.keys().filter(|k| !plan.people.contains_key(*k)))
            .collect();
        if !changed.is_empty() {
            info.affected = changed.len();
            info.examples = changed.into_iter().take(5).cloned().collect();
            info.action = "update".into();
            info.usable = true;
            info.message = Some(format!(
                "参照库已过期，新增 {added} 人，移除 {removed} 人，样本改变 {} 人",
                info.affected - added - removed
            ));
            return info;
        }
    } else if state.readers.with(classified_signature).ok().as_ref() != Some(&old.signature) {
        info.usable = true;
        info.message = Some("旧版参照库已过期，首次更新需核对全部人物样本".into());
        return info;
    }
    info.state = "ready".into();
    info.action = "none".into();
    info.usable = true;
    info.affected = 0;
    info.message = None;
    info
}

fn ensure_reference_usable(state: &AppState, env: &AiEnv) -> Result<ReferenceStatusInfo, String> {
    let (plan, samples, classified_images) = reference_inputs(state, env, None)?;
    let info = inspect_reference(
        state,
        env,
        &plan,
        samples.len(),
        classified_images.values().sum(),
        read_manifest(env).as_ref(),
    );
    if !info.usable {
        let reason = info
            .message
            .clone()
            .unwrap_or_else(|| "参照库不可用".to_string());
        let verb = if info.state == "missing" {
            "构建"
        } else {
            "重新构建"
        };
        return Err(format!("{reason}，请到「人物参照」{verb}"));
    }
    Ok(info)
}

pub(crate) fn reference_usable(state: &AppState) -> Result<bool, String> {
    Ok(reference_status(state)?.usable)
}

#[derive(Default, serde::Deserialize, serde::Serialize)]
struct BuildCount {
    used: usize,
    skipped: Option<usize>,
    failed: Option<usize>,
}

type BuildCounts = BTreeMap<String, BuildCount>;

// Each sampled asset produces exactly one feature, one no-face ID, or one failure.
// Count asset rows, never distinct content hashes or a truncated failure preview.
fn build_counts(
    items: &[Value],
    stats: &Value,
    failures: &[RefDecodeFailure],
) -> Option<BuildCounts> {
    let mut failed = HashSet::new();
    for f in failures {
        if !failed.insert(f.id?) {
            return None;
        }
    }
    let mut no_face = HashSet::new();
    for id in stats.get("no_face")?.as_array()? {
        if !no_face.insert(id.as_i64()?) {
            return None;
        }
    }
    let mut counts = BuildCounts::new();
    for item in items {
        let id = item["id"].as_i64()?;
        let count = counts
            .entry(item["char"].as_str()?.to_owned())
            .or_insert(BuildCount {
                used: 0,
                skipped: Some(0),
                failed: Some(0),
            });
        if failed.remove(&id) {
            *count.failed.as_mut()? += 1;
            *count.skipped.as_mut()? += 1;
        } else if no_face.remove(&id) {
            *count.skipped.as_mut()? += 1;
        } else {
            count.used += 1;
        }
    }
    (failed.is_empty() && no_face.is_empty()).then_some(counts)
}

#[derive(serde::Deserialize)]
struct ArchiveCounts {
    used: BTreeMap<String, usize>,
    no_face: usize,
}

// Earlier v3 manifests store hashes only. NPZ labels retain one row per used
// image, but no-face keys have no labels. Never assign a global skip to a person.
fn archive_counts(env: &AiEnv, old: &RefManifest) -> Option<BuildCounts> {
    let path = reference_path(env);
    let raw = with_sidecar_env(env, |s| {
        s.request(
            "reference_counts",
            json!({"ref": path, "ref_model": env.model_key}),
            Duration::from_secs(30),
        )
        .map_err(|e| e.to_string())
    })
    .ok()?;
    let archive: ArchiveCounts = serde_json::from_value(raw).ok()?;
    let prev = old.plan.as_ref()?;
    if file_hash(&path).ok() != old.file_hash
        || archive.no_face.checked_add(old.decode_failed_count)? != old.skipped
        || archive
            .used
            .keys()
            .any(|name| !prev.people.contains_key(name))
    {
        return None;
    }
    let mut counts = BuildCounts::new();
    for name in prev.people.keys() {
        let used = archive.used.get(name).copied().unwrap_or_default();
        let failed = if old.decode_failed_count == 0 {
            Some(0)
        } else {
            None
        };
        counts.insert(
            name.clone(),
            BuildCount {
                used,
                skipped: None,
                failed,
            },
        );
    }
    Some(counts)
}

fn checked_counts(
    env: &AiEnv,
    old: &RefManifest,
    current: &SamplePlan,
    library: &BTreeMap<String, usize>,
) -> Option<BuildCounts> {
    let prev = old.plan.as_ref()?;
    let archived = old.person_counts.is_null();
    let mut counts: BuildCounts = if archived {
        archive_counts(env, old)?
    } else {
        serde_json::from_value(old.person_counts.clone()).ok()?
    };
    if !counts.keys().eq(prev.people.keys()) {
        return None;
    }
    let (mut images, mut chars, mut skipped, mut failed) = (0, 0, 0, 0);
    for (name, count) in &mut counts {
        if count.used > REFERENCE_LIMIT {
            return None;
        }
        let same = current.people.get(name) == prev.people.get(name);
        if same {
            let planned = (*library.get(name)?).min(REFERENCE_LIMIT);
            let n = planned.checked_sub(count.used)?;
            if archived {
                count.skipped = Some(n);
                if old.skipped == old.decode_failed_count {
                    count.failed = Some(n);
                }
            } else if count.skipped != Some(n) {
                return None;
            }
        }
        if !archived {
            let n = count.skipped?;
            if n > REFERENCE_LIMIT - count.used || count.failed? > n || n + count.used == 0 {
                return None;
            }
            failed += count.failed?;
        }
        images += count.used;
        chars += usize::from(count.used > 0);
        skipped += count.skipped.unwrap_or_default();
    }
    if images != old.images
        || chars != old.chars
        || skipped > old.skipped
        || ((!archived || prev == current) && skipped != old.skipped)
        || (!archived && failed != old.decode_failed_count)
    {
        return None;
    }
    Some(counts)
}

#[derive(serde::Serialize)]
struct ReferencePerson {
    name: String,
    cover_hash: Option<String>,
    library: usize,
    // None means we cannot tell if the person was in a verified build.
    same_sample: Option<bool>,
    snapshot: Option<BuildCount>,
}

#[derive(serde::Serialize)]
pub struct ReferencePanelStatus {
    #[serde(flatten)]
    status: ReferenceStatusInfo,
    sample_limit: usize,
    people: Vec<ReferencePerson>,
    details_available: bool,
}

#[tauri::command(async)]
pub fn ai_reference_status(
    state: State<'_, AppState>,
    include_people: Option<bool>,
) -> Result<ReferencePanelStatus, String> {
    let env = ai_env(&state)?;
    let show = include_people.unwrap_or(false);
    let mut covers = HashMap::new();
    let (plan, samples, library) = reference_inputs(&state, &env, show.then_some(&mut covers))?;
    let old = read_manifest(&env);
    let mut status = inspect_reference(
        &state,
        &env,
        &plan,
        samples.len(),
        library.values().sum(),
        old.as_ref(),
    );
    if include_people == Some(false) || !status.usable {
        status.examples.clear();
        status.decode_failed_examples.clear();
    }
    let verified = old
        .as_ref()
        .filter(|m| show && status.usable && m.plan.is_some());
    let mut counts = verified.and_then(|m| checked_counts(&env, m, &plan, &library));
    let details_available = counts.is_some();
    let previous = verified.and_then(|m| m.plan.as_ref());
    let mut people = Vec::new();
    if show {
        for (name, n) in library {
            let snapshot = counts.as_mut().and_then(|map| map.remove(&name));
            let same_sample = previous.map(|p| p.people.get(&name) == plan.people.get(&name));
            people.push(ReferencePerson {
                cover_hash: covers.remove(&name),
                name,
                library: n,
                same_sample,
                snapshot,
            });
        }
        if let Some(rest) = counts {
            people.extend(rest.into_iter().map(|(name, snapshot)| ReferencePerson {
                cover_hash: None,
                name,
                library: 0,
                same_sample: Some(false),
                snapshot: Some(snapshot),
            }));
        }
    }
    Ok(ReferencePanelStatus {
        status,
        people,
        sample_limit: REFERENCE_LIMIT,
        details_available,
    })
}

pub(crate) fn reference_status(state: &AppState) -> Result<ReferenceStatusInfo, String> {
    let env = ai_env(state)?;
    let (plan, samples, classified_images) = reference_inputs(state, &env, None)?;
    Ok(inspect_reference(
        state,
        &env,
        &plan,
        samples.len(),
        classified_images.values().sum(),
        read_manifest(&env).as_ref(),
    ))
}

fn save_ai_run(
    state: &AppState,
    kind: &str,
    mut params: Value,
    result: &Value,
    root_id: i64,
    ref_sig: Option<String>,
) -> Result<(), String> {
    let env = ai_env(state)?;
    let run_version = env.model.run_version.clone();
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    // Never write a result produced for another library into this one.
    if fileops::active_root_id(&conn) != Some(root_id) {
        return Err("图库已切换，本次 AI 结果已丢弃".into());
    }
    if let Value::Object(map) = &mut params {
        map.insert("root_id".into(), json!(root_id));
        map.insert("model_version".into(), json!(run_version));
        map.insert("model_fingerprint".into(), json!(env.model.fingerprint));
        map.insert("model_id".into(), json!(env.model.id));
        map.insert("model_kind".into(), json!(env.model.kind));
        if let Some(sig) = ref_sig {
            map.insert("ref_sig".into(), json!(sig));
        }
    }
    conn.execute(
        "INSERT INTO ai_runs (kind, params_json, result_json, created_at, root_id, model_version)
         VALUES (?1, ?2, ?3, strftime('%s', 'now'), ?4, ?5)",
        rusqlite::params![
            kind,
            params.to_string(),
            result.to_string(),
            root_id,
            run_version
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn active_root_for_ai(state: &AppState) -> Result<i64, String> {
    state
        .readers
        .with(|conn| {
            fileops::active_root_id(conn)
                .ok_or_else(|| crate::error::AppError::Other("当前没有激活的图库".into()))
        })
        .map_err(|e| e.to_string())
}

/* ---------------- commands ---------------- */

/// Build the per-character reference library from the indexed assets.
#[tauri::command]
pub async fn ai_build_reference(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
) -> Result<Value, String> {
    let st = state.inner().clone();
    let result = tauri::async_runtime::spawn_blocking(move || ai_build_reference_sync(&st))
        .await
        .map_err(|e| e.to_string())?;
    result
}

fn ai_build_reference_sync(state: &AppState) -> Result<Value, String> {
    let reporter = JobReporter::spawn(&state.jobs, "ai-reference");
    let result = (|| -> Result<Value, String> {
        let env = ai_env(state)?;
        if is_set_busy(&ACTIVE_SWITCHES, &env.data_dir) {
            return Err("模型切换或后台重建进行中，请稍后再更新参照库".into());
        }
        let Some(_guard) = try_set_guard(&ACTIVE_BUILDS, &env.data_dir) else {
            return Err("参照库构建或模型切换正在进行中，请稍候".into());
        };
        build_reference_for_env(state, &env, &reporter, None)
    })();
    if let Err(e) = &result {
        if !e.contains("请稍候") && !e.contains("请稍后再") {
            reporter.finish_err(e);
        }
    }
    result
}

fn build_reference_for_env(
    state: &AppState,
    env: &AiEnv,
    reporter: &JobReporter,
    mut on_progress: Option<&mut dyn FnMut(u64, u64)>,
) -> Result<Value, String> {
    let started = std::time::Instant::now();
    let log_dir = Some(env.data_dir.clone());
    let mut log_action = String::from("build");
    let mut log_planned = 0usize;
    let mut log_codes: BTreeMap<String, usize> = BTreeMap::new();
    let mut log_failed_count = 0usize;
    let result = (|| -> Result<Value, String> {
        let (plan, items, classified_images) = reference_inputs(state, env, None)?;
        log_planned = items.len();
        if items.is_empty() {
            return Err("图库中还没有已归类的人物图片".to_string());
        }
        let old = read_manifest(env);
        let info = inspect_reference(
            state,
            env,
            &plan,
            items.len(),
            classified_images.values().sum(),
            old.as_ref(),
        );
        log_action = info.action.clone();
        if info.state == "ready" {
            return Ok(json!({
                "chars": info.chars,
                "images": info.images,
                "skipped": info.skipped,
                "reused": info.images,
                "unchanged": true,
                "decode_failed_count": info.decode_failed_count,
                "decode_failed_examples": info.decode_failed_examples,
                "model_id": env.model.id,
                "model_kind": env.model.kind,
                "model_fingerprint": env.model.fingerprint,
            }));
        }
        let signature = plan.signature();
        let target = reference_path(env);
        let reuse = (info.action == "update" && target.exists()).then_some(&target);
        let model_changed = old.as_ref().is_some_and(|m| {
            m.model_version != env.model.run_version
                || m.model_fingerprint
                    .as_deref()
                    .is_some_and(|fp| fp != env.model.fingerprint)
                || m.plan
                    .as_ref()
                    .is_some_and(|p| p.model_key != plan.model_key)
        });
        let out = env
            .data_dir
            .join(format!("reference-{}.npz", uuid::Uuid::new_v4()));
        let mut progress = |done: u64, total: u64| {
            reporter.progress("embed", done, total, Some("构建参照库…"));
            if let Some(cb) = on_progress.as_deref_mut() {
                cb(done, total);
            }
        };
        let cancel = || reporter.cancelled();
        let stats = with_sidecar_env(env, |s| {
            s.request_with(
                "build_reference",
                json!({
                    "items": items,
                    "out": out.to_string_lossy().to_string(),
                    "reuse": reuse,
                    "ref_model": env.model_key,
                    "bypass_cache": model_changed,
                    "cache_path": cache_path(env),
                    "model_version": env.model.cache_ns,
                    "model": env.model.sidecar_spec(),
                }),
                Duration::from_secs(3600),
                Some(&mut progress),
                Some(&cancel),
            )
            .map_err(|e| e.to_string())
        })?;
        let chars = stats.get("chars").and_then(Value::as_u64).unwrap_or(0) as usize;
        let images = stats.get("images").and_then(Value::as_u64).unwrap_or(0) as usize;
        let skipped = stats.get("skipped").and_then(Value::as_u64).unwrap_or(0) as usize;
        let (failures, failed_by_char) = parse_decode_failures(&items, &stats);
        log_failed_count = failures.len();
        log_codes = failure_code_counts(&failures);
        let decode_failed_examples: Vec<RefDecodeFailure> = failures
            .iter()
            .take(REF_DECODE_EXAMPLE_LIMIT)
            .cloned()
            .collect();
        let tolerance =
            evaluate_reference_tolerance(&items, &stats, &failures, &failed_by_char, old.as_ref());
        let publish = (|| -> Result<(), String> {
            if let ReferenceToleranceDecision::Block(msg) = tolerance {
                return Err(msg);
            }
            if reporter.cancelled() {
                return Err("已取消".into());
            }
            if reference_inputs(state, env, None)?.0 != plan {
                return Err("构建期间人物样本或模型发生变化，请重新更新".into());
            }
            let digest = file_hash(&out)?;
            let manifest = RefManifest {
                person_counts: json!(build_counts(&items, &stats, &failures)),
                model_version: env.model.run_version.clone(),
                model_fingerprint: Some(env.model.fingerprint.clone()),
                model_id: Some(env.model.id.clone()),
                model_kind: Some(env.model.kind.clone()),
                signature,
                plan: Some(plan),
                file_hash: Some(digest.clone()),
                chars,
                images,
                skipped,
                created_at: now_secs(),
                decode_failed_count: failures.len(),
                decode_failed_examples: decode_failed_examples.clone(),
            };
            let parent = target
                .parent()
                .ok_or_else(|| "参照路径无父目录".to_string())?;
            std::fs::create_dir_all(parent).map_err(|e| format!("创建参照目录失败：{e}"))?;
            let backup = parent.join(format!("ai_reference.npz.bak-{}", uuid::Uuid::new_v4()));
            let had_previous = target.is_file();
            let prev_manifest_raw = std::fs::read(manifest_path(env)).ok();
            if had_previous {
                std::fs::copy(&target, &backup).map_err(|e| format!("备份旧参照失败：{e}"))?;
            }
            let publish_result = (|| -> Result<(), String> {
                std::fs::rename(&out, &target).map_err(|e| format!("发布参照文件失败：{e}"))?;
                write_manifest(env, &manifest)?;
                let digest_now = file_hash(&target)?;
                let saved =
                    read_manifest(env).ok_or_else(|| "参照清单写入后无法读取".to_string())?;
                if digest_now != digest
                    || saved.signature != manifest.signature
                    || saved.model_version != manifest.model_version
                    || saved.model_fingerprint != manifest.model_fingerprint
                {
                    return Err("参照发布后校验失败，已回滚旧参照".to_string());
                }
                Ok(())
            })();
            if let Err(err) = publish_result {
                let _ = std::fs::remove_file(&target);
                if had_previous {
                    let _ = std::fs::rename(&backup, &target);
                } else {
                    let _ = std::fs::remove_file(&backup);
                }
                match &prev_manifest_raw {
                    Some(raw) => {
                        let _ = std::fs::write(manifest_path(env), raw);
                    }
                    None => {
                        let _ = std::fs::remove_file(manifest_path(env));
                    }
                }
                return Err(err);
            }
            if had_previous {
                let _ = std::fs::remove_file(&backup);
            }
            Ok(())
        })();
        let _ = std::fs::remove_file(&out);
        publish?;
        let warning = if !failures.is_empty() {
            Some(format!(
                "已容错跳过 {} 张无法读取样本并完成更新（{}）",
                failures.len(),
                summarize_decode_failures(&failures)
            ))
        } else {
            None
        };
        Ok(json!({
            "chars": chars,
            "images": images,
            "skipped": skipped,
            "reused": stats["reused"],
            "decode_failed_count": failures.len(),
            "decode_failed_examples": decode_failed_examples,
            "warning": warning,
            "model_id": env.model.id,
            "model_kind": env.model.kind,
            "model_fingerprint": env.model.fingerprint,
            "model_embed_dim": env.model.embed_dim,
        }))
    })();
    if let Some(dir) = &log_dir {
        let elapsed_ms = started.elapsed().as_millis() as u64;
        let record = match &result {
            Ok(v) => {
                let outcome = if v.get("unchanged").and_then(Value::as_bool) == Some(true) {
                    "unchanged"
                } else if log_failed_count > 0 {
                    "ok_with_warnings"
                } else {
                    "ok"
                };
                json!({
                    "ts": now_secs(),
                    "outcome": outcome,
                    "action": log_action,
                    "planned": log_planned,
                    "chars": v["chars"],
                    "images": v["images"],
                    "skipped": v["skipped"],
                    "reused": v["reused"],
                    "decode_failed_count": log_failed_count,
                    "decode_failed_codes": log_codes,
                    "elapsed_ms": elapsed_ms,
                    "model_id": env.model.id,
                    "model_fingerprint": env.model.fingerprint,
                })
            }
            Err(e) => {
                let outcome = if e.contains("已取消") {
                    "cancelled"
                } else {
                    "error"
                };
                json!({
                    "ts": now_secs(),
                    "outcome": outcome,
                    "action": log_action,
                    "planned": log_planned,
                    "decode_failed_count": log_failed_count,
                    "decode_failed_codes": log_codes,
                    "elapsed_ms": elapsed_ms,
                    "error": e,
                    "model_id": env.model.id,
                    "model_fingerprint": env.model.fingerprint,
                })
            }
        };
        append_reference_log(dir, &record);
    }
    match &result {
        Ok(v) => {
            let df = v
                .get("decode_failed_count")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let msg = if df > 0 {
                format!(
                    "参照库已构建：{} 人物 / {} 张特征（跳过 {}，容错跳过 {} 张读取失败）",
                    v["chars"], v["images"], v["skipped"], df
                )
            } else {
                format!(
                    "参照库已构建：{} 人物 / {} 张特征（跳过 {}）",
                    v["chars"], v["images"], v["skipped"]
                )
            };
            reporter.finish_ok(Some(&msg));
        }
        Err(e) if e.contains("已取消") => reporter.finish_cancelled(),
        Err(e) => reporter.finish_err(e),
    }
    result
}

/// Identify the given active assets against the reference library.
#[tauri::command]
pub async fn ai_identify(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    asset_ids: Vec<i64>,
    top_k: Option<u32>,
    series_id: Option<String>,
) -> Result<Value, String> {
    let st = state.inner().clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        ai_identify_sync(&st, asset_ids, top_k, series_id)
    })
    .await
    .map_err(|e| e.to_string())?;
    result
}

fn ai_identify_sync(
    state: &AppState,
    asset_ids: Vec<i64>,
    top_k: Option<u32>,
    series_id: Option<String>,
) -> Result<Value, String> {
    if asset_ids.is_empty() {
        return Ok(json!({ "results": [], "assets": {} }));
    }
    let reporter = JobReporter::spawn(&state.jobs, "ai-identify");
    let result = (|| -> Result<Value, String> {
        let env = ai_env(state)?;
        let root_id = active_root_for_ai(state)?;
        ensure_reference_usable(state, &env)?;
        let ref_sig = read_manifest(&env).map(|m| m.signature);
        let fb_max = max_feedback_id(state)?;
        let (items, assets) = query_items(state, &asset_ids)?;
        if items.is_empty() {
            return Err("所选图片均已不在库中".to_string());
        }
        let reference = reference_path(&env);
        let top_k = top_k.unwrap_or(5);
        let mut progress = |done: u64, total: u64| {
            reporter.progress("identify", done, total, Some("识图中…"));
        };
        let cancel = || reporter.cancelled();
        let data = with_sidecar_env(&env, |s| {
            s.request_with(
                "identify",
                json!({
                    "items": items,
                    "ref": reference.to_string_lossy().to_string(),
                    "top_k": top_k,
                    "cache_path": cache_path(&env),
                    "model_version": env.model.cache_ns,
                    "model": env.model.sidecar_spec(),
                }),
                Duration::from_secs(1800),
                Some(&mut progress),
                Some(&cancel),
            )
            .map_err(|e| e.to_string())
        })?;
        let results = data.get("results").cloned().unwrap_or(json!([]));
        let out = json!({ "results": results, "assets": assets });

        save_ai_run(
            state,
            "identify",
            json!({ "series_id": series_id, "top_k": top_k, "requested": asset_ids.len(), "fb_max": fb_max }),
            &out,
            root_id,
            ref_sig,
        )?;
        Ok(out)
    })();
    match &result {
        Ok(_) => reporter.finish_ok(Some("识图完成")),
        Err(e) if e.contains("已取消") => reporter.finish_cancelled(),
        Err(e) => reporter.finish_err(e),
    }
    result
}

/// Shared identify helper for the backlog organizing workbench: runs the
/// same validated query + reference freshness + sidecar call without writing
/// an `ai_runs` row (organizing stores per-item results against the round
/// manifest content hashes instead).
pub fn identify_internal(
    state: &AppState,
    asset_ids: &[i64],
    top_k: u32,
    progress: Option<&mut dyn FnMut(u64, u64)>,
    cancel: Option<&dyn Fn() -> bool>,
) -> Result<Value, String> {
    let env = ai_env(state)?;
    ensure_reference_usable(state, &env)?;
    let (items, assets) = query_items(state, asset_ids)?;
    if items.is_empty() {
        return Ok(json!({ "results": [], "assets": assets }));
    }
    let reference = reference_path(&env);
    let data = with_sidecar_env(&env, |s| {
        s.request_with(
            "identify",
            json!({
                "items": items,
                "ref": reference.to_string_lossy().to_string(),
                "top_k": top_k,
                "cache_path": cache_path(&env),
                "model_version": env.model.cache_ns,
                "model": env.model.sidecar_spec(),
            }),
            Duration::from_secs(1800),
            progress,
            cancel,
        )
        .map_err(|e| e.to_string())
    })?;
    let out = json!({
        "results": data.get("results").cloned().unwrap_or(json!([])),
        "assets": assets,
    });

    Ok(out)
}

/// Shared conservative-clustering helper (docs/13 §5) used by both the
/// on-demand `ai_cluster` command (mode = "conservative") and the organizing
/// workbench's automatic grouping after an identify batch. It validates the
/// active assets through `query_items`, asks the sidecar for the conservative
/// complete-linkage groups and returns the sidecar data plus the content
/// snapshot (`assets`) used to validate the saved run later.
pub fn cluster_conservative_internal(
    state: &AppState,
    asset_ids: &[i64],
    min_size: u32,
    min_similarity: f64,
    max_group_size: u32,
    incremental: Option<Value>,
    progress: Option<&mut dyn FnMut(u64, u64)>,
    cancel: Option<&dyn Fn() -> bool>,
) -> Result<Value, String> {
    let env = ai_env(state)?;
    let (items, assets) = query_items_scoped(state, asset_ids, true)?;
    if items.is_empty() || (items.len() < 2 && incremental.is_none()) {
        // Nothing to compare; still return a complete snapshot so the caller
        // can mark these assets as processed (zero faces / no groups count).
        let ids: Vec<i64> = items
            .iter()
            .filter_map(|it| it.get("id").and_then(Value::as_i64))
            .collect();
        let out = json!({
            "mode": "conservative",
            "threshold": min_similarity,
            "min_size": min_size,
            "max_group_size": max_group_size,
            "groups": [],
            "doubtful": ids,
            "no_face": [],
            "invalid": [],
            "decode_failed": [],
            "assets": assets,
        });

        return Ok(out);
    }
    let mut payload = json!({
        "items": items,
        "min_cluster_size": min_size,
        "min_size": min_size,
        "max_group_size": max_group_size,
        "mode": "conservative",
        "min_similarity": min_similarity,
        "cache_path": cache_path(&env),
        "model_version": env.model.cache_ns,
        "model": env.model.sidecar_spec(),
    });
    if let Some(inc) = incremental {
        payload["incremental"] = inc;
    }
    let data = with_sidecar_env(&env, |s| {
        s.request_with(
            "cluster",
            payload,
            Duration::from_secs(1800),
            progress,
            cancel,
        )
        .map_err(|e| e.to_string())
    })?;
    let mut out = data;
    if !out.get("groups").map(Value::is_array).unwrap_or(false) {
        out["groups"] = json!([]);
    }
    for key in ["doubtful", "no_face", "decode_failed"] {
        if !out.get(key).map(Value::is_array).unwrap_or(false) {
            out[key] = json!([]);
        }
    }
    out["assets"] = assets;
    out["mode"] = json!("conservative");
    if out.get("threshold").is_none() {
        out["threshold"] = json!(min_similarity);
    }
    if out.get("min_size").is_none() {
        out["min_size"] = json!(min_size);
    }
    if out.get("max_group_size").is_none() {
        out["max_group_size"] = json!(max_group_size);
    }

    Ok(out)
}

/// Cluster the given active assets by face embedding (HDBSCAN).
#[tauri::command]
pub async fn ai_cluster(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    asset_ids: Vec<i64>,
    min_cluster_size: Option<u32>,
    mode: Option<String>,
    min_similarity: Option<f64>,
) -> Result<Value, String> {
    let st = state.inner().clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        ai_cluster_sync(&st, asset_ids, min_cluster_size, mode, min_similarity)
    })
    .await
    .map_err(|e| e.to_string())?;
    result
}

fn ai_cluster_sync(
    state: &AppState,
    asset_ids: Vec<i64>,
    min_cluster_size: Option<u32>,
    mode: Option<String>,
    min_similarity: Option<f64>,
) -> Result<Value, String> {
    let conservative = mode
        .as_deref()
        .map(|m| m.trim().eq_ignore_ascii_case("conservative"))
        .unwrap_or(false);
    if conservative {
        let reporter = JobReporter::spawn(&state.jobs, "ai-cluster");
        let result = (|| -> Result<Value, String> {
            let root_id = active_root_for_ai(state)?;
            let fb_max = max_feedback_id(state)?;
            let min_size = min_cluster_size.unwrap_or(2).max(2);
            let threshold = min_similarity
                .filter(|v| v.is_finite() && *v > 0.0 && *v <= 1.0)
                .unwrap_or(0.70);
            let mut progress = |done: u64, total: u64| {
                reporter.progress("embed", done, total, Some("分组计算中…"));
            };
            let cancel = || reporter.cancelled();
            let out = cluster_conservative_internal(
                state,
                &asset_ids,
                min_size,
                threshold,
                CLUSTER_MAX_GROUP_SIZE,
                None,
                Some(&mut progress),
                Some(&cancel),
            )?;

            let params = json!({
                "min_cluster_size": min_size,
                "min_size": min_size,
                "max_group_size": CLUSTER_MAX_GROUP_SIZE,
                "mode": "conservative",
                "min_similarity": threshold,
                "requested": asset_ids.len(),
                "fb_max": fb_max,
            });
            save_ai_run(state, "cluster", params, &out, root_id, None)?;
            Ok(out)
        })();
        match &result {
            Ok(_) => reporter.finish_ok(Some("分组完成")),
            Err(e) if e.contains("已取消") => reporter.finish_cancelled(),
            Err(e) => reporter.finish_err(e),
        }
        return result;
    }
    if asset_ids.len() < 2 {
        return Ok(json!({ "groups": [], "assets": {} }));
    }
    let reporter = JobReporter::spawn(&state.jobs, "ai-cluster");
    let result = (|| -> Result<Value, String> {
        let env = ai_env(state)?;
        let root_id = active_root_for_ai(state)?;
        let fb_max = max_feedback_id(state)?;
        let (items, assets) = query_items_scoped(state, &asset_ids, true)?;
        if items.len() < 2 {
            return Ok(json!({ "groups": [], "assets": assets }));
        }
        let min_cluster_size = min_cluster_size.unwrap_or(2);
        let mut progress = |done: u64, total: u64| {
            reporter.progress("embed", done, total, Some("分组计算中…"));
        };
        let cancel = || reporter.cancelled();
        let data = with_sidecar_env(&env, |s| {
            s.request_with(
                "cluster",
                json!({
                    "items": items,
                    "min_cluster_size": min_cluster_size,
                    "cache_path": cache_path(&env),
                    "model_version": env.model.cache_ns,
                    "model": env.model.sidecar_spec(),
                }),
                Duration::from_secs(1800),
                Some(&mut progress),
                Some(&cancel),
            )
            .map_err(|e| e.to_string())
        })?;
        let groups = data.get("groups").cloned().unwrap_or(json!([]));
        let out = json!({
            "groups": groups,
            "assets": assets,
            "no_face": data.get("no_face").cloned().unwrap_or(json!([])),
            "decode_failed": data.get("decode_failed").cloned().unwrap_or(json!([])),
            "doubtful": data.get("doubtful").cloned().unwrap_or(json!([])),
        });

        save_ai_run(
            state,
            "cluster",
            json!({ "min_cluster_size": min_cluster_size, "requested": asset_ids.len(), "fb_max": fb_max }),
            &out,
            root_id,
            None,
        )?;
        Ok(out)
    })();
    match &result {
        Ok(_) => reporter.finish_ok(Some("分组完成")),
        Err(e) if e.contains("已取消") => reporter.finish_cancelled(),
        Err(e) => reporter.finish_err(e),
    }
    result
}

/// Leave-one-out evaluation: Top-1/Top-3, per-character thresholds and a
/// coverage-precision curve.
#[tauri::command]
pub async fn ai_calibrate(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    max_per_char: Option<u32>,
) -> Result<Value, String> {
    let st = state.inner().clone();
    let result = tauri::async_runtime::spawn_blocking(move || ai_calibrate_sync(&st, max_per_char))
        .await
        .map_err(|e| e.to_string())?;
    result
}

fn ai_calibrate_sync(state: &AppState, max_per_char: Option<u32>) -> Result<Value, String> {
    let reporter = JobReporter::spawn(&state.jobs, "ai-calibrate");
    let result = (|| -> Result<Value, String> {
        let env = ai_env(state)?;
        let root_id = active_root_for_ai(state)?;
        let (_, items) = classified_items(state, false)?;
        if items.is_empty() {
            return Err("没有可评测的已归类图片".to_string());
        }
        let max_per_char = max_per_char.unwrap_or(24);
        let mut progress = |done: u64, total: u64| {
            reporter.progress("embed", done, total, Some("校准评测中…"));
        };
        let cancel = || reporter.cancelled();
        let mut data = with_sidecar_env(&env, |s| {
            s.request_with(
                "calibrate",
                json!({
                    "items": items,
                    "max_per_char": max_per_char,
                    "cache_path": cache_path(&env),
                    "model_version": env.model.cache_ns,
                    "model": env.model.sidecar_spec(),
                }),
                Duration::from_secs(1800),
                Some(&mut progress),
                Some(&cancel),
            )
            .map_err(|e| e.to_string())
        })?;
        if let Value::Object(map) = &mut data {
            map.insert("model_id".into(), json!(env.model.id));
            map.insert("model_name".into(), json!(env.model.name));
            map.insert("model_kind".into(), json!(env.model.kind));
            map.insert("model_fingerprint".into(), json!(env.model.fingerprint));
            map.insert("model_embed_dim".into(), json!(env.model.embed_dim));
        }

        save_ai_run(
            state,
            "calibrate",
            json!({ "max_per_char": max_per_char }),
            &data,
            root_id,
            None,
        )?;
        Ok(data)
    })();
    match &result {
        Ok(_) => reporter.finish_ok(Some("校准完成")),
        Err(e) if e.contains("已取消") => reporter.finish_cancelled(),
        Err(e) => reporter.finish_err(e),
    }
    result
}

fn max_feedback_id(state: &AppState) -> Result<i64, String> {
    let root = active_root_for_ai(state)?;
    state
        .readers
        .with(|conn| {
            Ok(conn.query_row(
                "SELECT COALESCE(MAX(id), 0) FROM ai_feedback WHERE root_id = ?1",
                [root],
                |r| r.get(0),
            )?)
        })
        .map_err(|e| e.to_string())
}

struct ActiveAiRow {
    filename: String,
    folder: String,
    content_hash: Option<String>,
    path: String,
}

fn snap_json(row: &ActiveAiRow) -> Value {
    json!({
        "filename": row.filename,
        "folder": row.folder,
        "content_hash": row.content_hash,
    })
}

/// Latest persisted results for identify / cluster / calibrate, scoped and
/// reconciled against current state:
/// - runs belonging to another library and runs produced by a different
///   model/reference version are not restored;
/// - assets no longer active/missing, moved to another folder, whose content
///   hash changed (same id/path replaced), or already handled by feedback
///   recorded after the run are dropped;
/// - candidates pointing at removed characters are filtered; cluster groups
///   with fewer than two remaining items disappear.
#[tauri::command(async)]
pub fn ai_latest_runs(state: State<'_, AppState>) -> Result<Value, String> {
    let env = ai_env(&state)?;
    let current_ref_sig = read_manifest(&env).map(|m| m.signature);
    state
        .readers
        .with(|conn| {
            let Some(root_id) = fileops::active_root_id(conn) else {
                return Ok(json!({ "identify": null, "cluster": null, "calibrate": null }));
            };
            let root_path = fileops::active_root(conn)
                .ok()
                .flatten()
                .map(|r| r.path)
                .unwrap_or_default();
            let mut active: HashMap<i64, ActiveAiRow> = HashMap::new();
            {
                let mut stmt = conn.prepare(&format!(
                    "SELECT id, filename, folder, content_hash, path FROM assets
                     WHERE status = 'active' AND root_id = {ACTIVE_ROOT_SQL}"
                ))?;
                let rows = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        ActiveAiRow {
                            filename: r.get(1)?,
                            folder: r.get(2)?,
                            content_hash: r.get(3)?,
                            path: r.get(4)?,
                        },
                    ))
                })?;
                for row in rows {
                    let (id, row) = row?;
                    active.insert(id, row);
                }
            }
            let chars: HashSet<String> = {
                let mut out: HashSet<String> = active
                    .values()
                    .map(|a| a.folder.clone())
                    .filter(|n| n != "未命名" && !n.starts_with('_'))
                    .collect();
                let mut stmt = conn.prepare("SELECT name FROM characters WHERE root_id = ?1")?;
                let rows = stmt.query_map([root_id], |r| r.get::<_, String>(0))?;
                for name in rows.flatten() {
                    if name != "未命名"
                        && !name.starts_with('_')
                        && !root_path.as_os_str().is_empty()
                        && root_path.join(&name).exists()
                    {
                        out.insert(name);
                    }
                }
                out
            };
            let feedback_max: HashMap<i64, i64> = {
                let mut stmt = conn.prepare(
                    "SELECT asset_id, MAX(id) FROM ai_feedback
                     WHERE asset_id IS NOT NULL AND root_id = ?1 GROUP BY asset_id",
                )?;
                let rows = stmt.query_map([root_id], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
                })?;
                rows.filter_map(|r| r.ok()).collect()
            };
            let latest = |kind: &str| -> rusqlite::Result<Option<(Value, Value, Option<i64>)>> {
                // Keep legacy rows whose model_version column is NULL, but skip
                // rows belonging to another model so switching A -> B -> A
                // restores A's history without mixing B's results.
                let mut stmt = conn.prepare(
                    "SELECT result_json, params_json, root_id FROM ai_runs
                     WHERE kind = ?1 AND (root_id = ?2 OR root_id IS NULL)
                       AND (model_version = ?3 OR model_version IS NULL)
                     ORDER BY id DESC LIMIT 500",
                )?;
                let rows = stmt.query_map(
                    rusqlite::params![kind, root_id, env.model.run_version],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, Option<i64>>(2)?,
                        ))
                    },
                )?;
                for row in rows.flatten() {
                    let (r, p, rid) = row;
                    let params: Value = serde_json::from_str(&p).unwrap_or(Value::Null);
                    if let Some(mv) = params.get("model_version").and_then(Value::as_str) {
                        if mv != env.model.run_version {
                            continue;
                        }
                    }
                    if let Some(fp) = params.get("model_fingerprint").and_then(Value::as_str) {
                        if fp != env.model.fingerprint {
                            continue;
                        }
                    }
                    if let (Some(result), Some(params_val)) = (
                        serde_json::from_str::<Value>(&r).ok(),
                        serde_json::from_str::<Value>(&p).ok(),
                    ) {
                        return Ok(Some((result, params_val, rid)));
                    }
                }
                Ok(None)
            };
            let run_applicable = |params: &Value, rid: Option<i64>| -> bool {
                // Legacy rows without a recorded root may still be validated by
                // their content snapshots below; a run recorded for another
                // root is never restored here.
                if let Some(r) = rid {
                    if r != root_id {
                        return false;
                    }
                }
                if let Some(mv) = params.get("model_version").and_then(Value::as_str) {
                    if mv != env.model.run_version {
                        return false;
                    }
                }
                if let Some(fp) = params.get("model_fingerprint").and_then(Value::as_str) {
                    if fp != env.model.fingerprint {
                        return false;
                    }
                }
                if let Some(sig) = params.get("ref_sig").and_then(Value::as_str) {
                    match &current_ref_sig {
                        Some(cur) if cur == sig => {}
                        _ => return false,
                    }
                }
                true
            };
            let keeper = |id: i64,
                          old_assets: Option<&serde_json::Map<String, Value>>,
                          run_fb_max: i64|
             -> Option<Value> {
                let cur = active.get(&id)?;
                if !std::path::Path::new(&cur.path).exists() {
                    return None;
                }
                if let Some(old) = old_assets {
                    let snap = old.get(&id.to_string())?;
                    if let Some(snap_folder) = snap.get("folder").and_then(Value::as_str) {
                        if snap_folder != cur.folder {
                            return None;
                        }
                    }
                    // Same id + path but replaced content must not inherit old
                    // candidates/groups: compare the recorded content hash.
                    let old_hash = snap.get("content_hash").and_then(Value::as_str);
                    let cur_hash = cur.content_hash.as_deref();
                    if old_hash != cur_hash {
                        return None;
                    }
                }
                if feedback_max.get(&id).copied().unwrap_or(0) > run_fb_max {
                    return None;
                }
                Some(snap_json(cur))
            };

            let identify = match latest("identify")? {
                Some((result, params, rid)) if run_applicable(&params, rid) => {
                    // A user run consists of several IPC chunks. Restore the entire
                    // run, retaining per-chunk feedback and content validation.
                    let mut chunks = Vec::new();
                    if let Some(series) = params["series_id"].as_str().filter(|v| !v.is_empty()) {
                        let mut stmt = conn.prepare(
                            "SELECT result_json, params_json FROM ai_runs
                             WHERE kind='identify' AND root_id=?1 AND json_valid(params_json)
                             AND json_extract(params_json,'$.series_id')=?2 ORDER BY id",
                        )?;
                        let mut rows = stmt.query(rusqlite::params![root_id, series])?;
                        while let Some(row) = rows.next()? {
                            if let (Ok(data), Ok(p)) = (
                                serde_json::from_str::<Value>(&row.get::<_, String>(0)?),
                                serde_json::from_str::<Value>(&row.get::<_, String>(1)?),
                            ) {
                                if run_applicable(&p, Some(root_id)) {
                                    chunks.push((data, p));
                                }
                            }
                        }
                    } else {
                        chunks.push((result, params));
                    }
                    let mut results = Vec::new();
                    let mut assets = serde_json::Map::new();
                    for (result, params) in chunks {
                        let run_fb_max = params.get("fb_max").and_then(Value::as_i64).unwrap_or(0);
                        let old_assets = result.get("assets").and_then(Value::as_object);
                        for item in result
                            .get("results")
                            .and_then(Value::as_array)
                            .cloned()
                            .unwrap_or_default()
                        {
                            let Some(id) = item.get("id").and_then(Value::as_i64) else {
                                continue;
                            };
                            let Some(snap) = keeper(id, old_assets, run_fb_max) else {
                                continue;
                            };
                            let mut item = item;
                            if let Some(cands) = item.get("candidates").and_then(Value::as_array) {
                                let filtered: Vec<Value> = cands
                                    .iter()
                                    .filter(|c| {
                                        c.get("char")
                                            .and_then(Value::as_str)
                                            .map(|ch| chars.contains(ch))
                                            .unwrap_or(false)
                                    })
                                    .cloned()
                                    .collect();
                                item["candidates"] = Value::Array(filtered);
                            }
                            results.push(item);
                            assets.insert(id.to_string(), snap);
                        }
                    }
                    Some(json!({ "results": results, "assets": assets }))
                }
                _ => None,
            };

            let cluster = match latest("cluster")? {
                Some((result, params, rid)) if run_applicable(&params, rid) => {
                    let run_fb_max = params.get("fb_max").and_then(Value::as_i64).unwrap_or(0);
                    let old_assets = result.get("assets").and_then(Value::as_object);
                    // Similar-face grouping is strictly locked to unnamed photos (`folder = '未命名'`).
                    let cluster_keeper = |id: i64| -> Option<Value> {
                        if active.get(&id)?.folder != "未命名" {
                            return None;
                        }
                        keeper(id, old_assets, run_fb_max)
                    };
                    let mut groups = Vec::new();
                    let mut assets = serde_json::Map::new();
                    for group in result
                        .get("groups")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default()
                    {
                        let items: Vec<i64> = group
                            .get("items")
                            .and_then(Value::as_array)
                            .map(|a| a.iter().filter_map(Value::as_i64).collect())
                            .unwrap_or_default();
                        let mut kept = Vec::new();
                        for id in items {
                            if let Some(snap) = cluster_keeper(id) {
                                kept.push(id);
                                assets.insert(id.to_string(), snap);
                            }
                        }
                        if kept.len() >= 2 {
                            let mut g = json!({ "items": kept, "size": kept.len() });
                            if let Some(sim) = group.get("similarity") {
                                g["similarity"] = sim.clone();
                            }
                            groups.push(g);
                        }
                    }
                    let mut out = json!({ "groups": groups, "assets": assets });
                    if let Some(m) = result.get("mode") {
                        out["mode"] = m.clone();
                    } else if let Some(m) = params.get("mode") {
                        out["mode"] = m.clone();
                    }
                    if let Some(t) = result
                        .get("threshold")
                        .or_else(|| params.get("min_similarity"))
                    {
                        out["threshold"] = t.clone();
                    }
                    let value_id = |v: &Value| -> Option<i64> {
                        v.as_i64().or_else(|| v.get("id").and_then(Value::as_i64))
                    };
                    if let Some(d) = result.get("doubtful").and_then(Value::as_array) {
                        let mut kept = Vec::new();
                        for v in d {
                            let Some(id) = value_id(v) else {
                                continue;
                            };
                            if let Some(snap) = cluster_keeper(id) {
                                kept.push(v.clone());
                                assets.insert(id.to_string(), snap);
                            }
                        }
                        out["doubtful"] = json!(kept);
                    }
                    if let Some(nf) = result.get("no_face").and_then(Value::as_array) {
                        let mut kept = Vec::new();
                        for v in nf {
                            let Some(id) = value_id(v) else {
                                continue;
                            };
                            if let Some(snap) = cluster_keeper(id) {
                                kept.push(v.clone());
                                assets.insert(id.to_string(), snap);
                            }
                        }
                        out["no_face"] = json!(kept);
                    }
                    if let Some(df) = result.get("decode_failed").and_then(Value::as_array) {
                        let mut kept = Vec::new();
                        for v in df {
                            let Some(id) = value_id(v) else {
                                continue;
                            };
                            if let Some(snap) = cluster_keeper(id) {
                                kept.push(v.clone());
                                assets.insert(id.to_string(), snap);
                            }
                        }
                        out["decode_failed"] = json!(kept);
                    }
                    out["assets"] = Value::Object(assets);
                    Some(out)
                }
                _ => None,
            };

            let calibrate = match latest("calibrate")? {
                Some((result, params, rid)) if run_applicable(&params, rid) => Some(result),
                _ => None,
            };

            Ok(json!({
                "identify": identify,
                "cluster": cluster,
                "calibrate": calibrate,
            }))
        })
        .map_err(|e| e.to_string())
}

/// Record a user decision on an AI suggestion (accept / correct / reject).
/// Valid actions only; the target character must be a valid person name and
/// the asset must still be active in the current library.
#[tauri::command(async)]
pub fn ai_feedback_add(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    asset_id: i64,
    suggested: Option<String>,
    accepted: Option<String>,
    action: String,
    score: Option<f64>,
) -> Result<(), String> {
    if !matches!(action.as_str(), "accepted" | "corrected" | "rejected") {
        return Err("未知的反馈类型".into());
    }
    let accepted = accepted
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if action == "rejected" {
        if accepted.is_some() {
            return Err("拒绝反馈不应携带目标人物".into());
        }
    } else {
        let Some(a) = accepted.as_deref() else {
            return Err("接受/纠正反馈必须指定目标人物".into());
        };
        paths::validate_person_name(a).map_err(|e| e.to_string())?;
    }
    let suggested = suggested
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let suggestion_key = suggested.as_ref().map(|s| format!("char:{s}"));
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    let root = fileops::active_root_id(&conn).ok_or_else(|| "当前没有激活的图库".to_string())?;
    let row: Option<(i64, String, Option<String>)> = conn
        .query_row(
            "SELECT root_id, status, content_hash FROM assets WHERE id = ?1",
            [asset_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let Some((asset_root, status, content_hash)) = row else {
        return Err("图片不存在或不在库中".into());
    };
    if asset_root != root || status != "active" {
        return Err("图片不存在或不在库中".into());
    }
    conn.execute(
        "INSERT INTO ai_feedback
            (asset_id, suggested_char, accepted_char, action, score, created_at,
             root_id, content_hash, suggestion_key)
         VALUES (?1, ?2, ?3, ?4, ?5, strftime('%s', 'now'), ?6, ?7, ?8)",
        rusqlite::params![
            asset_id,
            suggested,
            accepted,
            action,
            score,
            root,
            content_hash,
            suggestion_key
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[derive(serde::Serialize, Clone)]
pub struct RejectedPair {
    pub asset_id: i64,
    pub suggested: Option<String>,
    pub content_hash: Option<String>,
    pub suggestion_key: Option<String>,
}

#[derive(serde::Serialize)]
pub struct FeedbackStats {
    pub total: i64,
    pub accepted: i64,
    pub corrected: i64,
    pub rejected: i64,
    #[serde(default)]
    pub rejected_pairs: Vec<RejectedPair>,
}

#[tauri::command(async)]
pub fn ai_feedback_stats(state: State<'_, AppState>) -> Result<FeedbackStats, String> {
    state
        .readers
        .with(|conn| {
            let mut stats = FeedbackStats {
                total: 0,
                accepted: 0,
                corrected: 0,
                rejected: 0,
                rejected_pairs: Vec::new(),
            };
            let Some(root) = fileops::active_root_id(conn) else {
                return Ok(stats);
            };
            let mut stmt = conn.prepare(
                "SELECT action, COUNT(*) FROM ai_feedback WHERE root_id = ?1 GROUP BY action",
            )?;
            let rows = stmt.query_map([root], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })?;
            for row in rows {
                let (action, n) = row?;
                stats.total += n;
                match action.as_str() {
                    "accepted" => stats.accepted = n,
                    "corrected" => stats.corrected = n,
                    "rejected" => stats.rejected = n,
                    _ => {}
                }
            }
            let mut stmt = conn.prepare(
                "SELECT asset_id, suggested_char, content_hash, suggestion_key
                 FROM ai_feedback WHERE root_id = ?1 AND action = 'rejected'
                   AND asset_id IS NOT NULL ORDER BY id LIMIT 20000",
            )?;
            let rows = stmt.query_map([root], |r| {
                Ok(RejectedPair {
                    asset_id: r.get(0)?,
                    suggested: r.get(1)?,
                    content_hash: r.get(2)?,
                    suggestion_key: r.get(3)?,
                })
            })?;
            stats.rejected_pairs = rows.filter_map(|r| r.ok()).collect();
            Ok(stats)
        })
        .map_err(|e| e.to_string())
}

/* ----------------------- model management (⑦) ----------------------- */

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default)]
struct SwitchState {
    #[serde(default)]
    state: String,
    #[serde(default)]
    phase: String,
    #[serde(default)]
    target_id: Option<String>,
    #[serde(default)]
    target_name: Option<String>,
    #[serde(default)]
    from_id: Option<String>,
    #[serde(default)]
    from_name: Option<String>,
    #[serde(default)]
    done: u64,
    #[serde(default)]
    total: u64,
    #[serde(default)]
    percent: f64,
    #[serde(default)]
    started_at: i64,
    #[serde(default)]
    finished_at: i64,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    reference_state: Option<String>,
    #[serde(default)]
    model_fingerprint: Option<String>,
    #[serde(default)]
    kind: Option<String>,
}

fn read_switch_state(state: &AppState) -> Option<SwitchState> {
    setting_get(state, SWITCH_STATE_KEY).and_then(|raw| serde_json::from_str(&raw).ok())
}

fn write_switch_state(state: &AppState, sw: &SwitchState) -> Result<(), String> {
    let raw = serde_json::to_string(sw).map_err(|e| e.to_string())?;
    setting_set(state, SWITCH_STATE_KEY, &raw)
}

fn switch_in_progress(sw: &SwitchState) -> bool {
    matches!(sw.state.as_str(), "preparing" | "rebuilding")
}

fn cleanup_temp_files(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let path = entry.path();
        if entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
            let temp = (name.starts_with("reference-") && name.ends_with(".npz"))
                || name.contains(".tmp-")
                || name.starts_with("ai_reference.npz.bak-")
                || name.starts_with("ai_reference_manifest.json.bak-");
            if temp {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

fn cleanup_staging(data_dir: &Path) {
    let models_dir = data_dir.join("ai_models");
    if let Ok(entries) = std::fs::read_dir(&models_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with(".staging-") {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    let ref_root = data_dir.join("ai_model_data");
    if let Ok(entries) = std::fs::read_dir(&ref_root) {
        for entry in entries.flatten() {
            if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                cleanup_temp_files(&entry.path());
            }
        }
    }
    cleanup_temp_files(data_dir);
}

/// Startup / idle recovery: an in-progress switch left by a crashed process
/// is marked interrupted (active model stays unchanged); temp files from
/// atomic publication are removed. Running in-process switches are skipped.
pub(crate) fn recover_model_switch(state: &AppState) -> Result<(), String> {
    let data_dir = state
        .thumb_dir
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| "数据目录不可用".to_string())?;
    if !is_set_busy(&ACTIVE_SWITCHES, &data_dir) {
        if let Some(mut sw) = read_switch_state(state) {
            if switch_in_progress(&sw) {
                sw.state = "failed".into();
                sw.phase = "interrupted".into();
                sw.error = Some("上次模型切换/重建被中断，已保留原激活模型，可重试".into());
                sw.finished_at = now_secs();
                let _ = write_switch_state(state, &sw);
            }
        }
        cleanup_staging(&data_dir);
    }
    Ok(())
}

fn verify_model_integrity(model: &ActiveModel) -> Result<(), String> {
    let mut entries = Vec::new();
    for f in &model.files {
        let meta = std::fs::symlink_metadata(&f.abs_path)
            .map_err(|_| format!("模型文件缺失：{}", f.path))?;
        if !meta.is_file() || meta.file_type().is_symlink() {
            return Err(format!("模型文件无效：{}", f.path));
        }
        if meta.len() != f.size {
            return Err(format!("模型文件大小不符：{}", f.path));
        }
        let sha = ai_models::sha256_file(&f.abs_path)?;
        if sha != f.sha256 {
            return Err(format!("模型文件 SHA-256 不符：{}（文件已被改动）", f.path));
        }
        entries.push((f.role.clone(), sha, meta.len()));
    }
    let recomputed = ai_models::model_fingerprint(
        &model.kind,
        &model.preprocess_version,
        model.embed_dim,
        &entries,
    );
    if recomputed != model.fingerprint {
        return Err("模型指纹校验失败：权重内容与清单不一致".into());
    }
    Ok(())
}

fn reference_summary_for_env(state: &AppState, env: &AiEnv) -> Result<Value, String> {
    let (plan, samples, classified_images) = reference_inputs(state, env, None)?;
    let info = inspect_reference(
        state,
        env,
        &plan,
        samples.len(),
        classified_images.values().sum(),
        read_manifest(env).as_ref(),
    );
    Ok(json!({
        "state": info.state,
        "usable": info.usable,
        "message": info.message,
        "action": info.action,
        "images": info.images,
        "chars": info.chars,
        "planned_images": info.planned_images,
        "classified_images": info.classified_images,
        "created_at": info.created_at,
        "manifest_model_version": info.manifest_model_version,
        "current_model_version": info.current_model_version,
        "decode_failed_count": info.decode_failed_count,
    }))
}

fn model_view_json(
    state: &AppState,
    data_dir: &Path,
    override_dir: Option<&PathBuf>,
    model: &ActiveModel,
    active_id: &str,
    installed_at: Option<i64>,
) -> Value {
    let reference = if model.ready {
        let env = env_for_model(data_dir, override_dir.cloned(), model.clone());
        reference_summary_for_env(state, &env).unwrap_or_else(|e| {
            json!({
                "state": "unknown",
                "usable": false,
                "message": e,
                "images": 0,
                "chars": 0,
                "created_at": 0,
            })
        })
    } else {
        json!({
            "state": "missing",
            "usable": false,
            "message": "模型文件未就绪",
            "images": 0,
            "chars": 0,
            "created_at": 0,
        })
    };
    let files: Vec<Value> = model
        .files
        .iter()
        .map(|f| {
            json!({
                "role": f.role,
                "path": f.path,
                "exists": f.exists,
                "size": f.size,
                "sha256": f.sha256,
            })
        })
        .collect();
    let total_size: u64 = model.files.iter().map(|f| f.size).sum();
    json!({
        "id": model.id,
        "name": model.name,
        "kind": model.kind,
        "preprocess_version": model.preprocess_version,
        "embed_dim": model.embed_dim,
        "fingerprint": model.fingerprint,
        "fingerprint_short": model.short_fp(),
        "builtin": model.builtin,
        "source": if model.builtin { "builtin" } else { "imported" },
        "installed_at": installed_at,
        "ready": model.ready,
        "active": model.id == active_id,
        "total_size": total_size,
        "version": model.manifest.version,
        "license": model.manifest.license,
        "notes": model.manifest.notes,
        "url": model.manifest.url,
        "files": files,
        "reference": reference,
    })
}

#[tauri::command(async)]
pub fn ai_models_list(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
) -> Result<Value, String> {
    let _ = recover_model_switch(&state);
    let data_dir = state
        .thumb_dir
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| "数据目录不可用".to_string())?;
    let override_dir = models_override(&state);
    let active_id = setting_get(&state, ACTIVE_MODEL_KEY)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| ai_models::DEFAULT_MODEL_ID.to_string());
    let previous_id = setting_get(&state, PREVIOUS_MODEL_KEY).filter(|s| !s.trim().is_empty());
    let mut views = Vec::new();
    let builtin = resolve_builtin_model(&state, &data_dir, override_dir.as_ref(), true)?;
    views.push(model_view_json(
        &state,
        &data_dir,
        override_dir.as_ref(),
        &builtin,
        &active_id,
        None,
    ));
    let reg = load_registry(&data_dir)?;
    for entry in &reg.models {
        match resolve_installed_model(&data_dir, entry, true) {
            Ok(m) => {
                views.push(model_view_json(
                    &state,
                    &data_dir,
                    override_dir.as_ref(),
                    &m,
                    &active_id,
                    Some(entry.installed_at),
                ));
            }
            Err(e) => {
                let m = &entry.manifest;
                views.push(json!({
                    "id": m.id,
                    "name": m.name,
                    "kind": m.kind,
                    "preprocess_version": m.preprocess_version,
                    "embed_dim": m.embed_dim,
                    "fingerprint": entry.fingerprint,
                    "fingerprint_short": entry.fingerprint.chars().take(12).collect::<String>(),
                    "builtin": false,
                    "source": "imported",
                    "installed_at": entry.installed_at,
                    "ready": false,
                    "active": m.id == active_id,
                    "total_size": m.files.iter().map(|f| f.size).sum::<u64>(),
                    "version": m.version,
                    "license": m.license,
                    "notes": m.notes,
                    "url": m.url,
                    "files": [],
                    "reference": { "state": "missing", "usable": false, "message": e, "images": 0, "chars": 0, "created_at": 0 },
                    "error": e,
                }));
            }
        }
    }
    let previous = previous_id.as_ref().and_then(|pid| {
        views
            .iter()
            .find(|v| v.get("id").and_then(Value::as_str) == Some(pid.as_str()))
            .cloned()
    });
    Ok(json!({
        "models": views,
        "active_id": active_id,
        "previous_id": previous_id,
        "previous": previous,
        "switch": read_switch_state(&state),
        "supported_kinds": ["arcface", "ccip", "dinov2"],
        "supported_preprocess": [ai_models::ARC_FACE_PREPROCESS, ai_models::CCIP_PREPROCESS, ai_models::DINO_PREPROCESS],
    }))
}

#[tauri::command(async)]
pub fn ai_model_switch_status(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
) -> Result<Value, String> {
    let _ = recover_model_switch(&state);
    let data_dir = state
        .thumb_dir
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| "数据目录不可用".to_string())?;
    let active_id = setting_get(&state, ACTIVE_MODEL_KEY)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| ai_models::DEFAULT_MODEL_ID.to_string());
    let previous_id = setting_get(&state, PREVIOUS_MODEL_KEY).filter(|s| !s.trim().is_empty());
    let switch = read_switch_state(&state);
    // Guard-based: while the background thread still owns the switch guard
    // (including the brief moment after settings say "succeeded"), a new
    // switch would be rejected, so report in_progress until the guard drops.
    let in_progress = is_set_busy(&ACTIVE_SWITCHES, &data_dir);
    Ok(json!({
        "active_id": active_id,
        "previous_id": previous_id,
        "switch": switch,
        "in_progress": in_progress,
        "building": is_set_busy(&ACTIVE_BUILDS, &data_dir),
    }))
}

fn import_model_package(state: &AppState, source: &str) -> Result<Value, String> {
    let src = PathBuf::from(source.trim());
    if source.trim().is_empty() {
        return Err("请输入本地模型包目录或 zip 路径".into());
    }
    let meta = std::fs::symlink_metadata(&src)
        .map_err(|_| format!("模型包路径不存在：{}", source.trim()))?;
    if meta.file_type().is_symlink() {
        return Err("模型包路径不能是符号链接".into());
    }
    let data_dir = state
        .thumb_dir
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| "数据目录不可用".to_string())?;
    std::fs::create_dir_all(data_dir.join("ai_models"))
        .map_err(|e| format!("无法创建模型仓库目录：{e}"))?;

    let mut zip_staging: Option<PathBuf> = None;
    let base: PathBuf = if meta.is_dir() {
        src.clone()
    } else {
        let staging = data_dir
            .join("ai_models")
            .join(format!(".staging-zip-{}", uuid::Uuid::new_v4()));
        let active_env = ai_env(state)?;
        let out_s = staging.to_string_lossy().to_string();
        let extracted = with_sidecar_env(&active_env, |s| {
            s.request(
                "extract_model_package",
                json!({
                    "zip": src.to_string_lossy().to_string(),
                    "out": out_s,
                }),
                Duration::from_secs(300),
            )
            .map_err(|e| e.to_string())
        });
        if let Err(e) = extracted {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(format!("模型包解压失败：{e}"));
        }
        zip_staging = Some(staging.clone());
        staging
    };
    let cleanup_zip = |zip_staging: &Option<PathBuf>| {
        if let Some(p) = zip_staging {
            let _ = std::fs::remove_dir_all(p);
        }
    };
    let manifest_file = base.join("model-package.json");
    let manifest_meta = match std::fs::symlink_metadata(&manifest_file) {
        Ok(m) => m,
        Err(_) => {
            cleanup_zip(&zip_staging);
            return Err("模型包缺少 model-package.json 清单文件".into());
        }
    };
    if manifest_meta.file_type().is_symlink() || !manifest_meta.is_file() {
        cleanup_zip(&zip_staging);
        return Err("模型包清单 model-package.json 必须是普通文件".into());
    }
    if manifest_meta.len() > ai_models::MAX_MANIFEST_BYTES {
        cleanup_zip(&zip_staging);
        return Err("模型包清单 model-package.json 过大".into());
    }
    let raw = match std::fs::read_to_string(&manifest_file) {
        Ok(r) => r,
        Err(e) => {
            cleanup_zip(&zip_staging);
            return Err(format!("无法读取模型包清单：{e}"));
        }
    };
    let manifest: ai_models::ModelManifest = match serde_json::from_str(&raw) {
        Ok(m) => m,
        Err(e) => {
            cleanup_zip(&zip_staging);
            return Err(format!("模型包清单格式错误：{e}"));
        }
    };
    let validated = match ai_models::validate_manifest(&manifest, &base) {
        Ok(v) => v,
        Err(e) => {
            cleanup_zip(&zip_staging);
            return Err(e);
        }
    };
    let entries: Vec<(String, String, u64)> = validated
        .iter()
        .map(|f| (f.role.clone(), f.sha256.clone(), f.size))
        .collect();
    let fingerprint = ai_models::model_fingerprint(
        &manifest.kind,
        &manifest.preprocess_version,
        manifest.embed_dim,
        &entries,
    );
    {
        let cell = REGISTRY_LOCK.get_or_init(|| Mutex::new(()));
        let _guard = cell.lock().map_err(|e| e.to_string())?;
        let reg = match load_registry(&data_dir) {
            Ok(r) => r,
            Err(e) => {
                cleanup_zip(&zip_staging);
                return Err(e);
            }
        };
        if let Some(existing) = reg.models.iter().find(|m| m.manifest.id == manifest.id) {
            cleanup_zip(&zip_staging);
            if existing.fingerprint == fingerprint {
                return Err(format!("模型包已导入（同 id 且权重一致）：{}", manifest.id));
            }
            return Err(format!(
                "已存在同 id 的模型：{}（请修改模型包 id 或删除旧模型后再导入）",
                manifest.id
            ));
        }
    }
    // ONNX load + adapter shape pre-check through the sidecar.
    let embed = validated
        .iter()
        .find(|f| f.role == "embed")
        .ok_or_else(|| "模型包缺少 embed 权重".to_string())?;
    let detector = validated.iter().find(|f| f.role == "detector");
    let spec = ai_models::sidecar_spec(
        &manifest.kind,
        &manifest.preprocess_version,
        manifest.embed_dim,
        &embed.abs_path,
        detector.map(|d| d.abs_path.as_path()),
    );
    let inspect = (|| -> Result<Value, String> {
        let active_env = ai_env(state)?;
        with_sidecar_env(&active_env, |s| {
            s.request(
                "inspect_model",
                json!({ "model": spec }),
                Duration::from_secs(180),
            )
            .map_err(|e| e.to_string())
        })
    })();
    if let Err(e) = inspect {
        cleanup_zip(&zip_staging);
        return Err(format!("模型 ONNX 校验失败：{e}"));
    }
    // Copy into the managed store atomically via a staging directory.
    let install_stage = data_dir
        .join("ai_models")
        .join(format!(".staging-install-{}", uuid::Uuid::new_v4()));
    let final_dir = data_dir
        .join("ai_models")
        .join("installed")
        .join(&manifest.id);
    let copy_result = (|| -> Result<(), String> {
        std::fs::create_dir_all(&install_stage)
            .map_err(|e| format!("创建模型暂存目录失败：{e}"))?;
        for f in &validated {
            let dst = install_stage.join(f.rel_path.replace('/', std::path::MAIN_SEPARATOR_STR));
            if let Some(parent) = dst.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("创建模型目录失败：{e}"))?;
            }
            std::fs::copy(&f.abs_path, &dst).map_err(|e| format!("复制模型文件失败：{e}"))?;
        }
        let manifest_value = serde_json::to_value(&manifest).map_err(|e| e.to_string())?;
        ai_models::write_json_atomic(&install_stage.join("model-package.json"), &manifest_value)?;
        if final_dir.exists() {
            return Err(format!("模型仓库中已存在目录：{}", manifest.id));
        }
        if let Some(parent) = final_dir.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建模型仓库失败：{e}"))?;
        }
        std::fs::rename(&install_stage, &final_dir).map_err(|e| format!("安装模型失败：{e}"))?;
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&install_stage);
    cleanup_zip(&zip_staging);
    if let Err(e) = copy_result {
        return Err(e);
    }
    let mut installed_ok = false;
    let reg_result = (|| -> Result<(), String> {
        let cell = REGISTRY_LOCK.get_or_init(|| Mutex::new(()));
        let _guard = cell.lock().map_err(|e| e.to_string())?;
        let mut reg = load_registry(&data_dir)?;
        if reg.models.iter().any(|m| m.manifest.id == manifest.id) {
            return Err("同 id 模型在导入期间已被添加".into());
        }
        reg.schema_version = ai_models::SCHEMA_VERSION;
        reg.models.push(ai_models::InstalledModel {
            manifest: manifest.clone(),
            fingerprint: fingerprint.clone(),
            installed_at: now_secs(),
        });
        save_registry(&data_dir, &reg)?;
        installed_ok = true;
        Ok(())
    })();
    if let Err(e) = reg_result {
        let _ = std::fs::remove_dir_all(&final_dir);
        return Err(e);
    }
    if !installed_ok {
        let _ = std::fs::remove_dir_all(&final_dir);
        return Err("保存模型注册表失败".into());
    }
    let override_dir = models_override(state);
    let active_id = setting_get(state, ACTIVE_MODEL_KEY)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| ai_models::DEFAULT_MODEL_ID.to_string());
    let reg = load_registry(&data_dir)?;
    let entry = reg
        .models
        .iter()
        .find(|m| m.manifest.id == manifest.id)
        .ok_or_else(|| "刚导入的模型未出现在注册表".to_string())?;
    let model = resolve_installed_model(&data_dir, entry, false)?;
    Ok(model_view_json(
        state,
        &data_dir,
        override_dir.as_ref(),
        &model,
        &active_id,
        Some(entry.installed_at),
    ))
}

#[tauri::command(async)]
pub fn ai_model_import(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    path: String,
) -> Result<Value, String> {
    import_model_package(&state, &path)
}

#[tauri::command(async)]
pub fn ai_model_delete(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    model_id: String,
) -> Result<Value, String> {
    if model_id == ai_models::DEFAULT_MODEL_ID {
        return Err("内置默认模型不可删除".into());
    }
    let _ = recover_model_switch(&state);
    let data_dir = state
        .thumb_dir
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| "数据目录不可用".to_string())?;
    let active_id = setting_get(&state, ACTIVE_MODEL_KEY)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| ai_models::DEFAULT_MODEL_ID.to_string());
    if model_id == active_id {
        return Err("当前使用中的模型不可删除，请先切换到其他模型".into());
    }
    if let Some(sw) = read_switch_state(&state) {
        if switch_in_progress(&sw) && sw.target_id.as_deref() == Some(model_id.as_str()) {
            return Err("该模型正在后台重建，暂不可删除".into());
        }
    }
    let cell = REGISTRY_LOCK.get_or_init(|| Mutex::new(()));
    let _guard = cell.lock().map_err(|e| e.to_string())?;
    let mut reg = load_registry(&data_dir)?;
    let Some(pos) = reg.models.iter().position(|m| m.manifest.id == model_id) else {
        return Err(format!("模型不存在：{model_id}"));
    };
    let fp = reg.models[pos].fingerprint.clone();
    reg.models.remove(pos);
    save_registry(&data_dir, &reg)?;
    let final_dir = data_dir.join("ai_models").join("installed").join(&model_id);
    let _ = std::fs::remove_dir_all(&final_dir);
    let short: String = fp.chars().take(16).collect();
    let ref_dir = data_dir
        .join("ai_model_data")
        .join(format!("{model_id}-{short}"));
    let _ = std::fs::remove_dir_all(&ref_dir);
    // Best-effort cleanup of this model's embedding cache rows.
    let cache_file = data_dir.join("ai_embeddings.sqlite");
    if cache_file.exists() {
        if let Ok(conn) = Connection::open(&cache_file) {
            let _ = conn.busy_timeout(Duration::from_secs(2));
            let ns = format!("m-{fp}");
            let _ = conn.execute("DELETE FROM embed_cache WHERE model_version = ?1", [&ns]);
        }
    }
    Ok(json!({ "removed": true, "id": model_id }))
}

#[tauri::command(async)]
pub fn ai_model_switch(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    model_id: String,
) -> Result<Value, String> {
    let st = state.inner().clone();
    let _ = recover_model_switch(&st);
    let data_dir = st
        .thumb_dir
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| "数据目录不可用".to_string())?;
    let active_id = setting_get(&st, ACTIVE_MODEL_KEY)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| ai_models::DEFAULT_MODEL_ID.to_string());
    if model_id == active_id {
        return Err("该模型已是当前使用模型".into());
    }
    if is_set_busy(&ACTIVE_BUILDS, &data_dir) {
        return Err("参照库正在构建，请稍后再切换模型".into());
    }
    if is_set_busy(&ACTIVE_SWITCHES, &data_dir) {
        return Err("已有模型切换/重建进行中，请等待完成".into());
    }
    let (target, override_dir) = load_model_by_id(&st, &model_id)?;
    if !target.ready {
        return Err("目标模型文件未就绪，无法切换".into());
    }
    verify_model_integrity(&target)?;
    let from = load_model_by_id(&st, &active_id).ok().map(|(m, _)| m);
    let Some(guard) = try_set_guard(&ACTIVE_SWITCHES, &data_dir) else {
        return Err("已有模型切换/重建进行中，请等待完成".into());
    };
    let sw = SwitchState {
        state: "preparing".into(),
        phase: "校验模型".into(),
        target_id: Some(target.id.clone()),
        target_name: Some(target.name.clone()),
        from_id: Some(active_id.clone()),
        from_name: from.as_ref().map(|m| m.name.clone()),
        done: 0,
        total: 0,
        percent: 0.0,
        started_at: now_secs(),
        finished_at: 0,
        error: None,
        reference_state: None,
        model_fingerprint: Some(target.fingerprint.clone()),
        kind: Some(target.kind.clone()),
    };
    if let Err(e) = write_switch_state(&st, &sw) {
        drop(guard);
        return Err(e);
    }
    let st2 = st.clone();
    let target_id = target.id.clone();
    let from_id = active_id.clone();
    let override_for_thread = override_dir.clone();
    std::thread::spawn(move || {
        let _guard = guard;
        run_model_switch(&st2, &target_id, &from_id, override_for_thread.as_ref());
    });
    Ok(json!({
        "accepted": true,
        "target_id": target.id,
        "from_id": active_id,
    }))
}

fn finish_switch_failed(state: &AppState, error: String) {
    let mut sw = read_switch_state(state).unwrap_or_default();
    sw.state = "failed".into();
    sw.phase = "failed".into();
    sw.error = Some(error);
    sw.finished_at = now_secs();
    let _ = write_switch_state(state, &sw);
}

fn update_switch_progress(state: &AppState, done: u64, total: u64) {
    let Some(mut sw) = read_switch_state(state) else {
        return;
    };
    if !switch_in_progress(&sw) {
        return;
    }
    sw.state = "rebuilding".into();
    sw.phase = "重建参照".into();
    sw.done = done;
    sw.total = total;
    sw.percent = if total > 0 {
        ((done as f64 / total as f64) * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };
    let _ = write_switch_state(state, &sw);
}

fn run_model_switch(
    state: &AppState,
    target_id: &str,
    from_id: &str,
    override_dir: Option<&PathBuf>,
) {
    let data_dir = match state.thumb_dir.parent().map(PathBuf::from) {
        Some(d) => d,
        None => {
            finish_switch_failed(state, "数据目录不可用".into());
            return;
        }
    };
    let (target, override_resolved) = match load_model_by_id(state, target_id) {
        Ok((m, ov)) => (m, ov.or_else(|| override_dir.cloned())),
        Err(e) => {
            finish_switch_failed(state, e);
            return;
        }
    };
    let env = env_for_model(&data_dir, override_resolved, target.clone());
    // 1) Ensure the model actually loads in the sidecar adapter.
    let inspect = with_sidecar_env(&env, |s| {
        s.request(
            "inspect_model",
            json!({ "model": env.model.sidecar_spec() }),
            Duration::from_secs(180),
        )
        .map_err(|e| e.to_string())
    });
    if let Err(e) = inspect {
        finish_switch_failed(state, format!("模型加载校验失败：{e}"));
        return;
    }
    // 2) Rebuild (or reuse) the target model's reference library when the
    // active library has classified samples. No library/no samples: allow the
    // switch and mark the target reference missing.
    let items_info = reference_inputs(state, &env, None);
    let rebuild = match items_info {
        Ok((_, items, _)) if !items.is_empty() => {
            if let Some(mut sw) = read_switch_state(state) {
                sw.state = "rebuilding".into();
                sw.phase = "重建参照".into();
                sw.total = items.len() as u64;
                sw.done = 0;
                sw.percent = 0.0;
                let _ = write_switch_state(state, &sw);
            }
            let reporter = JobReporter::spawn(&state.jobs, "ai-model-switch");
            let mut progress = |done: u64, total: u64| {
                update_switch_progress(state, done, total);
            };
            let result = build_reference_for_env(state, &env, &reporter, Some(&mut progress));
            match result {
                Ok(v) => {
                    let manifest_ok = read_manifest(&env).is_some()
                        && env.model.reference_path().is_file()
                        && v.get("images").and_then(Value::as_u64).unwrap_or(0) > 0;
                    if !manifest_ok {
                        Err("参照发布校验失败：未找到有效的参照清单或特征文件".to_string())
                    } else {
                        Ok("ready")
                    }
                }
                Err(e) => Err(e),
            }
        }
        Ok(_) => Ok("missing"),
        Err(e) => Err(e),
    };
    let reference_state = match rebuild {
        Ok(s) => s,
        Err(e) => {
            finish_switch_failed(state, format!("参照库重建失败：{e}"));
            return;
        }
    };
    // 3) Atomic activation: previous -> active pointer flip in one transaction.
    let current_active = setting_get(state, ACTIVE_MODEL_KEY)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| ai_models::DEFAULT_MODEL_ID.to_string());
    if current_active != from_id {
        finish_switch_failed(state, "激活期间当前模型已变化，已中止切换".into());
        return;
    }
    if let Err(e) = setting_set_tx(
        state,
        &[(ACTIVE_MODEL_KEY, target_id), (PREVIOUS_MODEL_KEY, from_id)],
    ) {
        finish_switch_failed(state, format!("激活模型失败：{e}"));
        return;
    }
    let mut sw = read_switch_state(state).unwrap_or_default();
    sw.state = "succeeded".into();
    sw.phase = "完成".into();
    sw.target_id = Some(target.id.clone());
    sw.target_name = Some(target.name.clone());
    sw.from_id = Some(from_id.to_string());
    sw.finished_at = now_secs();
    sw.error = None;
    sw.reference_state = Some(reference_state.to_string());
    sw.model_fingerprint = Some(target.fingerprint.clone());
    sw.kind = Some(target.kind.clone());
    if reference_state == "ready" {
        sw.percent = 100.0;
    }
    let _ = write_switch_state(state, &sw);
}

/// Read-only accuracy evaluation against the current library's classified
/// samples for any installed model (does not switch the active model, does not
/// move files, and does not auto-apply thresholds).
#[tauri::command(async)]
pub fn ai_model_evaluate(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    model_id: Option<String>,
) -> Result<Value, String> {
    let st = state.inner().clone();
    let result = (|| -> Result<Value, String> {
        let data_dir = st
            .thumb_dir
            .parent()
            .map(PathBuf::from)
            .ok_or_else(|| "数据目录不可用".to_string())?;
        let active_id = setting_get(&st, ACTIVE_MODEL_KEY)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| ai_models::DEFAULT_MODEL_ID.to_string());
        let id = model_id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(active_id);
        let (model, override_dir) = load_model_by_id(&st, &id)?;
        let env = env_for_model(&data_dir, override_dir, model.clone());
        let (_, items) = classified_items(&st, false)?;
        if items.is_empty() {
            return Err("没有可评测的已归类图片".into());
        }
        let reporter = JobReporter::spawn(&st.jobs, "ai-calibrate");
        let mut progress = |done: u64, total: u64| {
            reporter.progress("embed", done, total, Some("模型评估中…"));
        };
        let cancel = || reporter.cancelled();
        let mut data = with_sidecar_env(&env, |s| {
            s.request_with(
                "calibrate",
                json!({
                    "items": items,
                    "max_per_char": 24,
                    "cache_path": cache_path(&env),
                    "model_version": env.model.cache_ns,
                    "model": env.model.sidecar_spec(),
                }),
                Duration::from_secs(1800),
                Some(&mut progress),
                Some(&cancel),
            )
            .map_err(|e| e.to_string())
        })?;
        if let Value::Object(map) = &mut data {
            map.insert("model_id".into(), json!(model.id));
            map.insert("model_name".into(), json!(model.name));
            map.insert("model_kind".into(), json!(model.kind));
            map.insert("model_fingerprint".into(), json!(model.fingerprint));
            map.insert("model_embed_dim".into(), json!(model.embed_dim));
            map.insert("read_only".into(), json!(true));
            map.insert(
                "sample_source".into(),
                json!("当前图库已归类人物文件夹（每人最多 24 张，留一评测）"),
            );
            map.insert("auto_apply".into(), json!(false));
        }
        reporter.finish_ok(Some("模型评估完成"));

        Ok(data)
    })();
    result
}

#[cfg(test)]
mod sample_tests {
    use super::*;

    fn sample_items(items: Vec<Value>, root: i64, model: String) -> (SamplePlan, Vec<Value>) {
        let mut selected = Vec::new();
        for group in items.chunk_by(|a, b| a["char"] == b["char"]) {
            drain_group(&mut group.to_vec(), &mut selected, true);
        }
        (sample_plan(&selected, root, model), selected)
    }

    #[test]
    fn deterministic_append_can_retain_all_or_only_half_of_the_previous_sample() {
        let sample = |n: usize| {
            let ordered = (0..n)
                .map(|i| json!({"char":"A","key":format!("{i:03}.png")}))
                .collect();
            sample_items(ordered, 1, "v1".into())
        };
        let first = sample(48);
        assert_eq!(first, sample(48));
        assert_eq!(first, sample(49));
        let updated = sample(50);
        assert_ne!(first.0, updated.0);
        assert_eq!(updated.1.len(), 24);
        assert_eq!(
            updated
                .1
                .iter()
                .filter(|item| first.1.contains(item))
                .count(),
            12
        );
        assert_eq!(updated.1[23]["key"], "047.png");
    }

    #[test]
    fn same_sample_is_stable_and_membership_and_model_changes_are_detected() {
        let mut items: Vec<_> = (0..48)
            .map(|i| json!({"char":"A","key":i.to_string()}))
            .collect();
        items.push(json!({"char":"B","key":"48"}));
        let (plan, sample) = sample_items(items.clone(), 1, "v1".into());
        assert_eq!(sample.len(), 25);
        assert_eq!(sample[23]["key"], "46");
        assert_eq!(sample[24]["char"], "B");
        items[47]["key"] = json!("outside");
        assert_eq!(plan, sample_items(items.clone(), 1, "v1".into()).0);
        assert_ne!(plan, sample_items(items.clone(), 2, "v1".into()).0);
        assert_ne!(plan, sample_items(items.clone(), 1, "v2".into()).0);
        items[46]["key"] = json!("different");
        let changed = sample_items(items.clone(), 1, "v1".into()).0;
        assert_ne!(plan.people["A"], changed.people["A"]);
        assert_eq!(plan.people["B"], changed.people["B"]);
        items[48]["char"] = json!("C");
        assert_ne!(changed, sample_items(items, 1, "v1".into()).0);
    }

    #[test]
    fn reference_tolerance_allows_isolated_failure_and_blocks_widespread_or_depleted_char() {
        let items: Vec<Value> = (1..=10)
            .map(|i| {
                json!({
                    "id": i,
                    "char": if i <= 5 { "Alpha" } else { "Beta" },
                    "path": format!("C:/fake/lib/p{i}.jpg"),
                    "key": format!("k{i}"),
                })
            })
            .collect();

        // 1) Isolated 1/10 failure where Alpha still has 4 valid samples -> Publish
        let stats_one = json!({
            "images": 9,
            "no_face": [],
            "decode_failed": [{"id": 1, "code": "IMAGE_TOO_LARGE", "reason": "图片尺寸过大：C:/fake/lib/p1.jpg"}]
        });
        let (f1, by_c1) = parse_decode_failures(&items, &stats_one);
        assert_eq!(f1.len(), 1);
        assert_eq!(f1[0].filename, "p1.jpg");
        assert!(!f1[0].reason.contains("C:/fake/lib/"));
        assert_eq!(
            evaluate_reference_tolerance(&items, &stats_one, &f1, &by_c1, None),
            ReferenceToleranceDecision::Publish
        );

        // 2) Widespread 3/10 (30% > 10% and >2) -> Block
        let stats_wide = json!({
            "images": 7,
            "no_face": [],
            "decode_failed": [
                {"id": 1, "code": "IMAGE_DECODE_ERROR", "reason": "corrupt"},
                {"id": 2, "code": "IMAGE_DECODE_ERROR", "reason": "corrupt"},
                {"id": 6, "code": "IMAGE_MISSING", "reason": "missing"}
            ]
        });
        let (f2, by_c2) = parse_decode_failures(&items, &stats_wide);
        match evaluate_reference_tolerance(&items, &stats_wide, &f2, &by_c2, None) {
            ReferenceToleranceDecision::Block(msg) => {
                assert!(msg.contains("3/10"), "{msg}");
                assert!(msg.contains("读取/解码损坏 2 张"), "{msg}");
                assert!(msg.contains("文件缺失 1 张"), "{msg}");
            }
            other => panic!("expected Block, got {other:?}"),
        }

        // 3) Single character loses all usable samples (Gamma has 2 samples, both fail) -> Block
        let mut items_with_gamma = items.clone();
        items_with_gamma
            .push(json!({"id": 11, "char": "Gamma", "path": "C:/fake/g1.jpg", "key": "k11"}));
        items_with_gamma
            .push(json!({"id": 12, "char": "Gamma", "path": "C:/fake/g2.jpg", "key": "k12"}));
        let stats_depleted = json!({
            "images": 10,
            "no_face": [],
            "decode_failed": [
                {"id": 11, "code": "IMAGE_DECODE_ERROR", "reason": "bad1"},
                {"id": 12, "code": "IMAGE_DECODE_ERROR", "reason": "bad2"}
            ]
        });
        let (f3, by_c3) = parse_decode_failures(&items_with_gamma, &stats_depleted);
        match evaluate_reference_tolerance(&items_with_gamma, &stats_depleted, &f3, &by_c3, None) {
            ReferenceToleranceDecision::Block(msg) => {
                assert!(msg.contains("1 位人物的全部抽样样本"), "{msg}");
            }
            other => panic!("expected Block, got {other:?}"),
        }

        // 4) Zero valid faces -> Block
        let stats_empty = json!({
            "images": 0,
            "no_face": [],
            "decode_failed": [{"id": 1, "code": "IMAGE_DECODE_ERROR", "reason": "bad"}]
        });
        let (f4, by_c4) = parse_decode_failures(&items, &stats_empty);
        assert!(matches!(
            evaluate_reference_tolerance(&items, &stats_empty, &f4, &by_c4, None),
            ReferenceToleranceDecision::Block(_)
        ));
    }

    #[test]
    fn reference_log_rotates_within_size_bound() {
        let dir = std::env::temp_dir().join(format!("aiimage-reflog-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let big = "x".repeat(400_000);
        for i in 0..4 {
            append_reference_log(&dir, &json!({"i": i, "pad": big}));
        }
        let main_sz = std::fs::metadata(dir.join("ai_reference.log"))
            .map(|m| m.len())
            .unwrap_or(0);
        let bak_sz = std::fs::metadata(dir.join("ai_reference.log.1"))
            .map(|m| m.len())
            .unwrap_or(0);
        assert!(main_sz > 0);
        assert!(bak_sz >= REF_LOG_MAX_BYTES);
        assert!(main_sz + bak_sz < 2 * 1024 * 1024);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn model_files_inspection_reports_exists_and_size() {
        let dir = std::env::temp_dir().join(format!("aiimage-models-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("face_detect_best_s.onnx"), vec![1u8; 1234]).unwrap();
        let files = inspect_model_files(Some(&dir));
        assert_eq!(files.len(), 2);
        assert!(files[0].exists && files[0].size == 1234);
        assert!(!files[1].exists && files[1].size == 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
