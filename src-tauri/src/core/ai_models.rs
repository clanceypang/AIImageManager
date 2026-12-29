//! AI model identity, compatibility package validation and isolation helpers.
//!
//! A model's identity is derived from the *actual content* of its weights
//! (SHA-256) plus its adapter kind, preprocessing version and embedding
//! dimension. Directory names, file sizes and mtimes are never sufficient.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::core::ai::MODEL_VERSION;

pub const DEFAULT_MODEL_ID: &str = "arcface-default";
pub const SCHEMA_VERSION: u32 = 1;
pub const ARC_FACE_KIND: &str = "arcface";
pub const ARC_FACE_PREPROCESS: &str = "arcface-crop112-m020-v1";
pub const CCIP_KIND: &str = "ccip";
pub const CCIP_PREPROCESS: &str = "ccip-384-clip-v1";
pub const DINO_KIND: &str = "dinov2";
pub const DINO_PREPROCESS: &str = "dinov2-224-imagenet-v1";

pub const MAX_PACKAGE_FILES: usize = 64;
pub const MAX_FILE_BYTES: u64 = 1024 * 1024 * 1024;
pub const MAX_TOTAL_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

/* ----------------------------- SHA-256 -------------------------------- */

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total: u64,
}

impl Sha256 {
    pub fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total: 0,
        }
    }

    fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.total = self.total.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let need = 64 - self.buf_len;
            let take = need.min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                Self::compress(&mut self.state, &block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            Self::compress(&mut self.state, &block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    pub fn finalize(mut self) -> String {
        let bit_len = self.total.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            for b in &mut self.buf[self.buf_len..64] {
                *b = 0;
            }
            let block = self.buf;
            Self::compress(&mut self.state, &block);
            self.buf = [0u8; 64];
            self.buf_len = 0;
        }
        for b in &mut self.buf[self.buf_len..56] {
            *b = 0;
        }
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        Self::compress(&mut self.state, &block);
        let mut out = String::with_capacity(64);
        for word in self.state {
            out.push_str(&format!("{word:08x}"));
        }
        out
    }
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

pub fn sha256_bytes(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    h.finalize()
}

pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| format!("无法读取模型文件：{e}"))?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 1024 * 1024];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("读取模型文件失败：{e}"))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize())
}

/* --------------------------- model metadata ---------------------------- */

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ModelFile {
    pub role: String,
    pub path: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ModelManifest {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub kind: String,
    pub preprocess_version: String,
    pub embed_dim: usize,
    pub files: Vec<ModelFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct InstalledModel {
    pub manifest: ModelManifest,
    pub fingerprint: String,
    pub installed_at: i64,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct RegistryFile {
    #[serde(default = "default_schema")]
    pub schema_version: u32,
    #[serde(default)]
    pub models: Vec<InstalledModel>,
}

fn default_schema() -> u32 {
    SCHEMA_VERSION
}

#[derive(Clone, Debug)]
pub struct ValidatedFile {
    pub role: String,
    pub rel_path: String,
    pub abs_path: PathBuf,
    pub sha256: String,
    pub size: u64,
}

#[derive(Clone, Debug)]
pub struct ResolvedFile {
    pub role: String,
    pub path: String,
    pub abs_path: PathBuf,
    pub exists: bool,
    pub size: u64,
    pub sha256: String,
}

/// Adapter metadata (kind, preprocess version, embedding dimension, detector
/// requirement). Returns a human-readable Chinese reason when unsupported.
pub fn adapter_for(kind: &str) -> Option<(&'static str, usize, bool)> {
    match kind.trim().to_ascii_lowercase().as_str() {
        ARC_FACE_KIND => Some((ARC_FACE_PREPROCESS, 512, true)),
        CCIP_KIND => Some((CCIP_PREPROCESS, 768, false)),
        DINO_KIND => Some((DINO_PREPROCESS, 384, false)),
        _ => None,
    }
}

pub fn validate_kind_settings(kind: &str, preprocess: &str, dim: usize) -> Result<(), String> {
    let k = kind.trim().to_ascii_lowercase();
    let Some((expected_pre, expected_dim, _)) = adapter_for(&k) else {
        return Err(format!(
            "不支持的模型类型 kind：{kind}（仅支持 arcface/ccip/dinov2）"
        ));
    };
    if preprocess.trim() != expected_pre {
        return Err(format!(
            "不支持的预处理版本 preprocess_version：{preprocess}（{k} 需 {expected_pre}）"
        ));
    }
    if dim != expected_dim {
        return Err(format!(
            "embed_dim 与模型类型不符：{k} 需要 {expected_dim} 维，实际 {dim} 维"
        ));
    }
    Ok(())
}

/// Normalize and validate a relative path inside a package. Rejects absolute
/// paths, drive prefixes, `..` traversal, NULs and empty segments.
pub fn safe_rel_path(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("模型包文件路径为空".to_string());
    }
    if trimmed.contains('\0') {
        return Err("模型包文件路径包含非法字符".to_string());
    }
    let normalized = trimmed.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(format!("模型包路径不能是绝对路径：{raw}"));
    }
    if normalized.len() >= 2 && normalized.as_bytes()[1] == b':' {
        return Err(format!("模型包路径不能包含盘符：{raw}"));
    }
    let mut parts = Vec::new();
    for part in normalized.split('/') {
        match part {
            "" | "." => continue,
            ".." => return Err(format!("模型包路径不允许包含 ..：{raw}")),
            p => parts.push(p),
        }
    }
    if parts.is_empty() {
        return Err(format!("模型包路径无效：{raw}"));
    }
    let joined = parts.join("/");
    // Verify with std::path that the result has only normal components.
    let p = Path::new(&joined);
    if p.is_absolute() || p.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(format!("模型包路径不安全：{raw}"));
    }
    Ok(joined)
}

pub fn model_id_safe(id: &str) -> bool {
    let id = id.trim();
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && id != "."
        && id != ".."
}

/// Stable content fingerprint: SHA-256 over adapter identity + every weight's
/// role/content hash/size (sorted, so manifest ordering/paths don't matter).
pub fn model_fingerprint(
    kind: &str,
    preprocess_version: &str,
    embed_dim: usize,
    files: &[(String, String, u64)],
) -> String {
    let mut entries: Vec<(String, String, u64)> = files
        .iter()
        .map(|(role, sha, size)| {
            (
                role.trim().to_ascii_lowercase(),
                sha.to_ascii_lowercase(),
                *size,
            )
        })
        .collect();
    entries.sort();
    let mut h = Sha256::new();
    h.update(b"aiimage-model-fingerprint-v1\n");
    h.update(kind.trim().to_ascii_lowercase().as_bytes());
    h.update(b"\n");
    h.update(preprocess_version.trim().as_bytes());
    h.update(b"\n");
    h.update(embed_dim.to_string().as_bytes());
    h.update(b"\n");
    for (role, sha, size) in entries {
        h.update(role.as_bytes());
        h.update(b"\0");
        h.update(sha.as_bytes());
        h.update(b"\0");
        h.update(size.to_string().as_bytes());
        h.update(b"\n");
    }
    h.finalize()
}

fn is_symlink(meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

/// Validate a manifest + all listed files under `base` (read-only). Any
/// problem returns a clear Chinese reason; nothing is written.
pub fn validate_manifest(
    manifest: &ModelManifest,
    base: &Path,
) -> Result<Vec<ValidatedFile>, String> {
    if manifest.schema_version != SCHEMA_VERSION {
        return Err(format!(
            "不支持的模型包 schema_version：{}（仅支持 {}）",
            manifest.schema_version, SCHEMA_VERSION
        ));
    }
    if !model_id_safe(&manifest.id) {
        return Err("模型包 id 无效（仅允许字母/数字/-/_/.，最长 64，且不得为保留名）".into());
    }
    if manifest.id == DEFAULT_MODEL_ID || manifest.id == "arcface" {
        return Err(format!("模型包 id 不能占用内置保留名：{}", manifest.id));
    }
    if manifest.name.trim().is_empty() {
        return Err("模型包缺少名称 name".into());
    }
    if manifest.name.chars().count() > 120 {
        return Err("模型包名称过长（最多 120 字）".into());
    }
    validate_kind_settings(
        &manifest.kind,
        &manifest.preprocess_version,
        manifest.embed_dim,
    )?;
    let kind = manifest.kind.trim().to_ascii_lowercase();
    let (_, _, needs_detector) =
        adapter_for(&kind).ok_or_else(|| "模型类型不受支持".to_string())?;
    if manifest.files.is_empty() {
        return Err("模型包 files 列表为空".into());
    }
    if manifest.files.len() > MAX_PACKAGE_FILES {
        return Err(format!(
            "模型包文件数量超出上限（最多 {MAX_PACKAGE_FILES} 个）"
        ));
    }
    let mut embed_count = 0usize;
    let mut detector_count = 0usize;
    let mut seen_paths = std::collections::HashSet::new();
    let mut validated = Vec::new();
    let mut total_bytes = 0u64;
    for file in &manifest.files {
        let role = file.role.trim().to_ascii_lowercase();
        if !matches!(role.as_str(), "embed" | "detector" | "aux") {
            return Err(format!("模型包文件角色 role 不受支持：{}", file.role));
        }
        let rel = safe_rel_path(&file.path)?;
        if !seen_paths.insert(rel.to_ascii_lowercase()) {
            return Err(format!("模型包文件路径重复：{rel}"));
        }
        let sha = file.sha256.trim().to_ascii_lowercase();
        if sha.len() != 64 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(format!("模型包文件 sha256 格式无效：{rel}"));
        }
        if file.size == 0 {
            return Err(format!("模型包文件大小无效：{rel}"));
        }
        if file.size > MAX_FILE_BYTES {
            return Err(format!("模型包文件过大（超过 1 GB）：{rel}"));
        }
        total_bytes = total_bytes
            .checked_add(file.size)
            .ok_or_else(|| "模型包总体积溢出".to_string())?;
        if total_bytes > MAX_TOTAL_BYTES {
            return Err("模型包总体积超出上限（2 GB）".into());
        }
        // Check every path component is not a symlink and stays under base.
        let mut cur = base.to_path_buf();
        for part in rel.split('/') {
            cur.push(part);
            let meta =
                std::fs::symlink_metadata(&cur).map_err(|_| format!("模型包缺少文件：{rel}"))?;
            if is_symlink(&meta) {
                return Err(format!("模型包禁止符号链接：{rel}"));
            }
        }
        let meta = std::fs::symlink_metadata(&cur).map_err(|_| format!("模型包缺少文件：{rel}"))?;
        if !meta.is_file() {
            return Err(format!("模型包条目不是普通文件：{rel}"));
        }
        if meta.len() != file.size {
            return Err(format!(
                "模型包文件大小不符：{rel}（清单 {} B，实际 {} B）",
                file.size,
                meta.len()
            ));
        }
        let actual = sha256_file(&cur).map_err(|e| format!("模型文件 {rel} 校验失败：{e}"))?;
        if actual != sha {
            return Err(format!(
                "模型包文件 SHA-256 不符：{rel}（清单 {}，实际 {}）",
                &sha[..12.min(sha.len())],
                &actual[..12]
            ));
        }
        match role.as_str() {
            "embed" => embed_count += 1,
            "detector" => detector_count += 1,
            _ => {}
        }
        validated.push(ValidatedFile {
            role,
            rel_path: rel,
            abs_path: cur,
            sha256: actual,
            size: meta.len(),
        });
    }
    if embed_count != 1 {
        return Err(format!(
            "模型包必须且只能包含 1 个 embed 角色权重（实际 {embed_count} 个）"
        ));
    }
    if needs_detector && detector_count != 1 {
        return Err(format!(
            "{kind} 模型包必须且只能包含 1 个 detector 角色权重（实际 {detector_count} 个）"
        ));
    }
    if !needs_detector && detector_count > 1 {
        return Err("模型包 detector 权重数量过多".into());
    }
    Ok(validated)
}

/// Legacy reference/cache key derived from directory path + size + mtime
/// (the exact formula used before content fingerprints). Kept only as a
/// compatibility mapping for the built-in default ArcFace model so existing
/// references/caches keep working when the weights are unchanged.
pub fn legacy_model_key(models_dir: &Path) -> String {
    let mut key = blake3::Hasher::new();
    key.update(models_dir.to_string_lossy().as_bytes());
    for name in ["face_detect_best_s.onnx", "insight_w600k_r50.onnx"] {
        if let Ok(meta) = models_dir.join(name).metadata() {
            key.update(&meta.len().to_le_bytes());
            let nanos = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
                .unwrap_or(0);
            key.update(&nanos.to_le_bytes());
        }
    }
    format!("{}-{}", MODEL_VERSION, key.finalize().to_hex())
}

pub fn write_json_atomic(target: &Path, value: &Value) -> Result<(), String> {
    let parent = target
        .parent()
        .ok_or_else(|| "目标路径缺少父目录".to_string())?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let tmp = parent.join(format!(
        "{}.tmp-{}",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file"),
        uuid::Uuid::new_v4()
    ));
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    {
        let mut f = File::create(&tmp).map_err(|e| e.to_string())?;
        f.write_all(&bytes).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
    }
    if let Err(err) = std::fs::rename(&tmp, target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("写入清单失败：{err}"));
    }
    Ok(())
}

pub fn sidecar_spec(
    kind: &str,
    preprocess_version: &str,
    embed_dim: usize,
    embed_path: &Path,
    detector_path: Option<&Path>,
) -> Value {
    let mut v = json!({
        "kind": kind,
        "preprocess_version": preprocess_version,
        "embed_dim": embed_dim,
        "embed_path": embed_path.to_string_lossy().to_string(),
    });
    if let Some(d) = detector_path {
        v["detector_path"] = json!(d.to_string_lossy().to_string());
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_known_vectors() {
        assert_eq!(
            sha256_bytes(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_bytes(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_bytes(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // Long input crossing multiple blocks and final padding edge.
        let big = vec![b'a'; 1_000_000];
        assert_eq!(
            sha256_bytes(&big),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn fingerprint_depends_on_weight_content_and_preprocess() {
        let a = model_fingerprint(
            "ccip",
            CCIP_PREPROCESS,
            768,
            &[("embed".into(), sha256_bytes(b"w1"), 2)],
        );
        let b = model_fingerprint(
            "ccip",
            CCIP_PREPROCESS,
            768,
            &[("embed".into(), sha256_bytes(b"w2"), 2)],
        );
        assert_ne!(a, b);
        let p = model_fingerprint(
            "ccip",
            "ccip-384-clip-v2",
            768,
            &[("embed".into(), sha256_bytes(b"w1"), 2)],
        );
        assert_ne!(a, p);
        let d = model_fingerprint(
            "ccip",
            CCIP_PREPROCESS,
            512,
            &[("embed".into(), sha256_bytes(b"w1"), 2)],
        );
        assert_ne!(a, d);
        // Order/path insensitive; detector content included.
        let with_det = model_fingerprint(
            "arcface",
            ARC_FACE_PREPROCESS,
            512,
            &[
                ("detector".into(), sha256_bytes(b"det"), 3),
                ("embed".into(), sha256_bytes(b"emb"), 3),
            ],
        );
        let same = model_fingerprint(
            "arcface",
            ARC_FACE_PREPROCESS,
            512,
            &[
                ("embed".into(), sha256_bytes(b"emb"), 3),
                ("detector".into(), sha256_bytes(b"det"), 3),
            ],
        );
        assert_eq!(with_det, same);
        let changed_det = model_fingerprint(
            "arcface",
            ARC_FACE_PREPROCESS,
            512,
            &[
                ("embed".into(), sha256_bytes(b"emb"), 3),
                ("detector".into(), sha256_bytes(b"det2"), 3),
            ],
        );
        assert_ne!(with_det, changed_det);
    }

    #[test]
    fn kind_preprocess_dimension_validation() {
        assert!(validate_kind_settings("arcface", ARC_FACE_PREPROCESS, 512).is_ok());
        assert!(validate_kind_settings("ccip", CCIP_PREPROCESS, 768).is_ok());
        assert!(validate_kind_settings("dinov2", DINO_PREPROCESS, 384).is_ok());
        assert!(validate_kind_settings("unknown", CCIP_PREPROCESS, 768).is_err());
        assert!(validate_kind_settings("ccip", "wrong", 768).is_err());
        assert!(validate_kind_settings("ccip", CCIP_PREPROCESS, 512).is_err());
    }

    #[test]
    fn safe_rel_path_rejects_traversal_and_absolute_paths() {
        assert_eq!(
            safe_rel_path("weights/model.onnx").unwrap(),
            "weights/model.onnx"
        );
        assert_eq!(
            safe_rel_path("weights\\model.onnx").unwrap(),
            "weights/model.onnx"
        );
        for bad in [
            "../escape.onnx",
            "a/../../b.onnx",
            "/abs/model.onnx",
            "C:/model.onnx",
            "C:\\model.onnx",
            "\\\\server\\share\\model.onnx",
            "",
            "a\0b",
        ] {
            assert!(safe_rel_path(bad).is_err(), "should reject {bad:?}");
        }
    }

    #[test]
    fn manifest_validation_rejects_missing_hash_mismatch_and_unknown_kind() {
        let dir = std::env::temp_dir().join(format!("aiimage-pkgtest-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("w.onnx"), b"weights").unwrap();
        let sha = sha256_bytes(b"weights");
        let mut manifest = ModelManifest {
            schema_version: 1,
            id: "test-ccip".into(),
            name: "Test".into(),
            kind: "ccip".into(),
            preprocess_version: CCIP_PREPROCESS.into(),
            embed_dim: 768,
            files: vec![ModelFile {
                role: "embed".into(),
                path: "w.onnx".into(),
                sha256: sha.clone(),
                size: 7,
            }],
            version: None,
            license: None,
            notes: None,
            url: None,
        };
        assert!(validate_manifest(&manifest, &dir).is_ok());
        manifest.files[0].sha256 = sha256_bytes(b"other");
        assert!(validate_manifest(&manifest, &dir).is_err());
        manifest.files[0].sha256 = sha.clone();
        manifest.files[0].path = "../w.onnx".into();
        assert!(validate_manifest(&manifest, &dir).is_err());
        manifest.files[0].path = "w.onnx".into();
        manifest.kind = "unknown".into();
        assert!(validate_manifest(&manifest, &dir).is_err());
        manifest.kind = "ccip".into();
        manifest.embed_dim = 512;
        assert!(validate_manifest(&manifest, &dir).is_err());
        manifest.embed_dim = 768;
        manifest.files[0].size = 8;
        assert!(validate_manifest(&manifest, &dir).is_err());
        manifest.files[0].size = 7;
        manifest.schema_version = 99;
        assert!(validate_manifest(&manifest, &dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
