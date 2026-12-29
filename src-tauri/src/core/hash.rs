use std::io::Read;
use std::path::Path;

use crate::error::AppResult;

/// Compute the BLAKE3 content hash of a file (hex string). Used as the
/// thumbnail cache key and the exact-duplicate identity (see §7.3 / §8.2).
pub fn content_hash(path: &Path) -> AppResult<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}
