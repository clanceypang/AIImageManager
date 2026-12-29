//! Person-name validation, relative-path normalization and root containment.
//!
//! Every code path that turns user/external input into a path segment or a
//! `rel_path` must go through this module. Rules (see docs/06 §2.3 D2):
//! - top-level entries starting with `_` are reserved (trash, staging, v1
//!   special folders) and are never characters;
//! - `未命名` is system-owned;
//! - names may not contain separators, control chars or Windows-illegal chars,
//!   may not be `.`/`..`, may not end with a dot or space, may not be a Windows
//!   reserved device name, and are limited to 100 chars.

use std::path::{Component, Path, PathBuf};

use crate::error::{AppError, AppResult};

pub const RESERVED_PREFIX: char = '_';
pub const UNNAMED_FOLDER: &str = "未命名";
pub const TRASH_DIR: &str = "_aim_public_trash";
pub const IMPORT_DIR: &str = "_aim_public_import";
pub const RECOVERY_CONFLICT_DIR: &str = "_aim_public_recovery";

const MAX_NAME_LEN: usize = 100;

const WINDOWS_RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// True for reserved top-level names (`_aim_public_trash`, `_aim_public_import`, `_疑似重复`, ...).
pub fn is_reserved_name(name: &str) -> bool {
    name.starts_with(RESERVED_PREFIX)
}

pub fn is_unnamed(name: &str) -> bool {
    name == UNNAMED_FOLDER
}

/// Validate a character / person folder name supplied by the user.
/// Returns the trimmed name on success.
pub fn validate_person_name(raw: &str) -> AppResult<String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(AppError::Other("人物名称不能为空".into()));
    }
    if name == "." || name == ".." {
        return Err(AppError::Other("人物名称不可用".into()));
    }
    if name.chars().count() > MAX_NAME_LEN {
        return Err(AppError::Other(format!(
            "人物名称过长（最多 {MAX_NAME_LEN} 个字符）"
        )));
    }
    if is_reserved_name(name) {
        return Err(AppError::Other(
            "以 _ 开头的名称是保留目录，不能用作人物名称".into(),
        ));
    }
    if is_unnamed(name) {
        return Err(AppError::Other("该名称不可用".into()));
    }
    if name.chars().any(|c| {
        c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
    }) {
        return Err(AppError::Other(
            "人物名称不能包含路径分隔符或 \\ / : * ? \" < > | 等字符".into(),
        ));
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Err(AppError::Other("人物名称不能以点或空格结尾".into()));
    }
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    if WINDOWS_RESERVED.contains(&stem.as_str()) {
        return Err(AppError::Other(format!("“{name}” 是 Windows 保留名称")));
    }
    Ok(name.to_string())
}

/// Validate a name that may also be the system `未命名` bucket (metadata,
/// cover selection). Everything else follows [`validate_person_name`].
pub fn validate_character_target(raw: &str) -> AppResult<String> {
    let name = raw.trim();
    if is_unnamed(name) {
        return Ok(UNNAMED_FOLDER.to_string());
    }
    validate_person_name(name)
}

/// Normalize a relative path to `/` separators with no empty segments.
/// `a\\b/c.jpg` -> `a/b/c.jpg`.
pub fn normalize_rel(raw: &str) -> String {
    let normalized = raw.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for part in normalized.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            parts.pop();
            continue;
        }
        parts.push(part);
    }
    parts.join("/")
}

/// Relative path of `path` under `root`, normalized to `/`.
pub fn rel_from_root(root: &Path, path: &Path) -> AppResult<String> {
    let rel = path
        .strip_prefix(root)
        .map_err(|_| AppError::Other("路径不在图库根目录内".into()))?;
    Ok(normalize_rel(&rel.to_string_lossy()))
}

/// Normalize an absolute path string for case-insensitive comparison on
/// Windows (forward slashes, lowercase, no `\\?\` verbatim prefix, no
/// trailing slash).
pub fn path_key(raw: &str) -> String {
    let mut s = raw.replace('\\', "/").to_ascii_lowercase();
    if let Some(rest) = s.strip_prefix("//?/") {
        s = rest.to_string();
    }
    while s.len() > 1 && s.ends_with('/') {
        s.pop();
    }
    s
}

/// True when `path_key` is `root_key` itself or lives underneath it.
pub fn path_under(root_key: &str, path_key: &str) -> bool {
    if root_key.is_empty() || path_key.is_empty() {
        return false;
    }
    path_key == root_key
        || (path_key.starts_with(root_key) && path_key[root_key.len()..].starts_with('/'))
}

/// Compare two stored path strings (Windows: case-insensitive, separator
/// agnostic, verbatim prefix agnostic).
pub fn same_path(a: &str, b: &str) -> bool {
    path_key(a) == path_key(b)
}

/// Compute the relative path of an absolute path against a root path string
/// using the normalized comparison rules. Returns `None` when outside.
pub fn rel_under(root: &str, path: &str) -> Option<String> {
    let rk = path_key(root);
    let pk = path_key(path);
    if !path_under(&rk, &pk) || pk == rk {
        return None;
    }
    // `path_key` only removes a leading `\\?\` (both sides), changes `\`→`/`
    // 1:1 and ASCII-lowercases, so the byte offset of the prefix is stable.
    let stripped_path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let norm_p = stripped_path.replace('\\', "/");
    let rest = norm_p.get(rk.len()..)?;
    let rest = rest.trim_start_matches('/');
    if rest.is_empty() {
        None
    } else {
        Some(normalize_rel(rest))
    }
}

/// Lexically normalize a path (resolving `.` and `..` components).
fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(_) | Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(s) => out.push(s),
        }
    }
    out
}

/// Verify that `target` stays inside `root` after lexical normalization.
/// Use before any file-system write that is built from external strings.
pub fn ensure_inside_root(root: &Path, target: &Path) -> AppResult<()> {
    let r = lexical_normalize(root);
    let t = lexical_normalize(target);
    if t.starts_with(&r) && t != r {
        Ok(())
    } else {
        Err(AppError::Other(format!(
            "路径越出图库根目录：{}",
            target.display()
        )))
    }
}

/// Join a validated person name and filename under `root` and verify the
/// result stays inside the root.
pub fn person_path(root: &Path, person: &str, filename: &str) -> AppResult<PathBuf> {
    let target = root.join(person).join(filename);
    ensure_inside_root(root, &target)?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_names() {
        assert_eq!(validate_person_name("  美杜莎  ").unwrap(), "美杜莎");
        assert_eq!(validate_person_name("云韵").unwrap(), "云韵");
        assert!(validate_person_name("").is_err());
        assert!(validate_person_name("   ").is_err());
        assert!(validate_person_name("..").is_err());
        assert!(validate_person_name("a/b").is_err());
        assert!(validate_person_name("a\\b").is_err());
        assert!(validate_person_name("C:x").is_err());
        assert!(validate_person_name("bad?name").is_err());
        assert!(validate_person_name("_隔离区").is_err());
        assert!(validate_person_name("未命名").is_err());
        assert!(validate_person_name("CON").is_err());
        assert!(validate_person_name("aux.txt").is_err());
        assert!(validate_person_name("trail.").is_err());
        assert_eq!(validate_person_name("trail ").unwrap(), "trail");
    }

    #[test]
    fn normalizes_rel_paths() {
        assert_eq!(normalize_rel(r"a\b\c.jpg"), "a/b/c.jpg");
        assert_eq!(normalize_rel("/a//b/./c.jpg"), "a/b/c.jpg");
        assert_eq!(normalize_rel("a/b/../c.jpg"), "a/c.jpg");
        assert_eq!(normalize_rel("single.jpg"), "single.jpg");
    }

    #[test]
    fn containment_check() {
        let root = Path::new(r"C:\lib");
        assert!(ensure_inside_root(root, Path::new(r"C:\lib\人物\a.jpg")).is_ok());
        assert!(ensure_inside_root(root, Path::new(r"C:\lib\..\evil\a.jpg")).is_err());
        assert!(ensure_inside_root(root, Path::new(r"D:\lib\人物\a.jpg")).is_err());
        assert!(ensure_inside_root(root, Path::new(r"C:\lib")).is_err());
    }
}
