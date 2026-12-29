use std::collections::HashSet;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension};

use crate::core::paths::{normalize_rel, UNNAMED_FOLDER};
use crate::error::AppResult;

/// Active library root id for scoping character metadata. Falls back to 1 when
/// no root is enabled yet (fresh DB / legacy single-root tests).
pub fn scope_root_id(conn: &Connection) -> i64 {
    conn.query_row(
        "SELECT id FROM roots WHERE enabled = 1 ORDER BY id ASC LIMIT 1",
        [],
        |r| r.get(0),
    )
    .optional()
    .ok()
    .flatten()
    .unwrap_or(1)
}

/// Extract the sequence number from `<prefix>_<digits>.<ext>` (or no ext).
pub fn parse_seq(filename: &str) -> Option<i64> {
    let stem = filename
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(filename);
    let tail = stem.rsplit('_').next()?;
    if tail.is_empty() || !tail.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    tail.parse::<i64>().ok().filter(|n| *n > 0)
}

pub fn normalize_ext(ext: &str) -> String {
    ext.trim().trim_start_matches('.').to_ascii_lowercase()
}

pub fn build_filename(person: &str, seq: i64, ext: &str) -> String {
    let ext = normalize_ext(ext);
    if ext.is_empty() {
        format!("{person}_{seq:03}")
    } else {
        format!("{person}_{seq:03}.{ext}")
    }
}

/// Ensure a `characters` row exists for the active library (does not touch
/// `next_seq` of existing rows).
pub fn ensure_character(conn: &Connection, person: &str) -> AppResult<()> {
    conn.execute(
        "INSERT INTO characters (root_id, name, next_seq, created_at, updated_at)
         VALUES (?1, ?2, 1, strftime('%s', 'now'), strftime('%s', 'now'))
         ON CONFLICT(root_id, name) DO NOTHING",
        rusqlite::params![scope_root_id(conn), person],
    )?;
    Ok(())
}

/// Largest sequence number currently indexed for `person` in the active library.
pub fn max_seq_in_folder(conn: &Connection, person: &str) -> AppResult<i64> {
    let root = scope_root_id(conn);
    let mut stmt =
        conn.prepare("SELECT filename FROM assets WHERE folder = ?1 AND root_id = ?2")?;
    let rows = stmt.query_map(rusqlite::params![person, root], |r| r.get::<_, String>(0))?;
    let mut max = 0i64;
    for row in rows {
        if let Some(seq) = parse_seq(&row?) {
            max = max.max(seq);
        }
    }
    Ok(max)
}

/// Raise `next_seq` to at least `max(existing seq) + 1` and return it.
pub fn correct_next_seq(conn: &Connection, person: &str) -> AppResult<i64> {
    ensure_character(conn, person)?;
    let root = scope_root_id(conn);
    let max_seq = max_seq_in_folder(conn, person)?;
    conn.execute(
        "UPDATE characters
         SET next_seq = MAX(next_seq, ?1), updated_at = strftime('%s', 'now')
         WHERE root_id = ?2 AND name = ?3",
        rusqlite::params![max_seq + 1, root, person],
    )?;
    current_next_seq(conn, person)
}

pub fn current_next_seq(conn: &Connection, person: &str) -> AppResult<i64> {
    let root = scope_root_id(conn);
    let seq: Option<i64> = conn
        .query_row(
            "SELECT next_seq FROM characters WHERE root_id = ?1 AND name = ?2",
            rusqlite::params![root, person],
            |r| r.get(0),
        )
        .optional()?;
    Ok(seq.unwrap_or(1))
}

/// Make sure future allocations start after `last_used_seq`.
pub fn bump_next_seq(conn: &Connection, person: &str, last_used_seq: i64) -> AppResult<()> {
    ensure_character(conn, person)?;
    let root = scope_root_id(conn);
    conn.execute(
        "UPDATE characters
         SET next_seq = MAX(next_seq, ?1), updated_at = strftime('%s', 'now')
         WHERE root_id = ?2 AND name = ?3",
        rusqlite::params![last_used_seq + 1, root, person],
    )?;
    Ok(())
}

/// After a scan of the active root: create `characters` rows for every real
/// folder and bring `next_seq` past the largest existing sequence. Reserved
/// `_` folders and `未命名` are skipped.
pub fn sync_characters_from_scan(conn: &Connection) -> AppResult<usize> {
    let root = scope_root_id(conn);
    let folders: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT folder FROM assets
             WHERE status = 'active' AND root_id = ?1 AND folder <> ?2
               AND substr(folder, 1, 1) <> '_'",
        )?;
        let rows = stmt.query_map(rusqlite::params![root, UNNAMED_FOLDER], |r| {
            r.get::<_, String>(0)
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    // Preserve character metadata across a case-only folder rename
    // (`美杜莎` -> `MEIDUSHA`): carry the old row over to the new casing.
    let known: Vec<String> = {
        let mut stmt = conn.prepare("SELECT name FROM characters WHERE root_id = ?1")?;
        let rows = stmt.query_map([root], |r| r.get::<_, String>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for folder in &folders {
        if known.iter().any(|n| n == folder) {
            continue;
        }
        if let Some(old) = known
            .iter()
            .find(|n| n.to_lowercase() == folder.to_lowercase() && *n != folder)
        {
            conn.execute(
                "UPDATE characters SET name = ?1, updated_at = strftime('%s', 'now')
                 WHERE root_id = ?2 AND name = ?3",
                rusqlite::params![folder, root, old],
            )?;
        }
    }
    for folder in &folders {
        correct_next_seq(conn, folder)?;
    }
    Ok(folders.len())
}

/// Characters for assign / import / AI dropdowns of the active library:
/// active folders only, excluding reserved `_` folders and `未命名`.
pub fn list_char_counts(conn: &Connection) -> AppResult<Vec<(String, i64)>> {
    Ok(list_char_options(conn)?
        .into_iter()
        .map(|(name, count, _)| (name, count))
        .collect())
}

pub fn list_char_options(conn: &Connection) -> AppResult<Vec<(String, i64, Option<String>)>> {
    let root = scope_root_id(conn);
    let mut stmt = conn.prepare(
        "SELECT name, c, cover FROM (
            SELECT folder AS name, COUNT(*) AS c,
                COALESCE(
                    (SELECT x.content_hash FROM characters ch JOIN assets x ON x.id = ch.cover_asset_id
                     WHERE ch.root_id = ?2 AND ch.name = a.folder AND x.root_id = ?2
                       AND x.status = 'active' AND x.folder = a.folder),
                    (SELECT x.content_hash FROM assets x WHERE x.folder = a.folder
                     AND x.status = 'active' AND x.root_id = ?2 AND x.content_hash IS NOT NULL
                     ORDER BY x.filename LIMIT 1)
                ) AS cover FROM assets a
            WHERE status = 'active' AND folder <> ?1 AND substr(folder, 1, 1) <> '_'
              AND root_id = ?2
            GROUP BY folder
            UNION ALL
            SELECT name, 0 AS c, NULL FROM characters
            WHERE root_id = ?2 AND name <> ?1 AND substr(name, 1, 1) <> '_'
              AND NOT EXISTS (
                  SELECT 1 FROM assets a WHERE a.folder = characters.name AND a.status = 'active'
                    AND a.root_id = ?2
              )
         ) ORDER BY c DESC, name ASC",
    )?;
    let rows = stmt.query_map(rusqlite::params![UNNAMED_FOLDER, root], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get(2)?))
    })?;
    let rows: Vec<(String, i64, Option<String>)> = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    // Hide zero-image rows whose folder no longer exists (character deleted
    // to the recycle bin); keep rows without a configured root untouched.
    let root_path: Option<std::path::PathBuf> = conn
        .query_row(
            "SELECT path FROM roots WHERE enabled = 1 ORDER BY id ASC LIMIT 1",
            [],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .map(std::path::PathBuf::from);
    Ok(match root_path {
        Some(root) => rows
            .into_iter()
            .filter(|(name, count, _)| *count > 0 || root.join(name).exists())
            .collect(),
        None => rows,
    })
}

/// Collision-free filename allocator for one target person folder.
/// Checks, in order: names already allocated in this batch, files on disk,
/// and row uniqueness in the database.
pub struct NameAllocator<'a> {
    conn: &'a Connection,
    root: &'a Path,
    person: &'a str,
    used: HashSet<String>,
}

impl<'a> NameAllocator<'a> {
    pub fn new(conn: &'a Connection, root: &'a Path, person: &'a str) -> Self {
        Self {
            conn,
            root,
            person,
            used: HashSet::new(),
        }
    }

    fn is_taken(&self, filename: &str) -> bool {
        let lower = filename.to_ascii_lowercase();
        if self.used.contains(&lower) {
            return true;
        }
        if self.root.join(self.person).join(filename).exists() {
            return true;
        }
        let rel = format!("{}/{}", self.person, normalize_rel(filename));
        let exists: i64 = self
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM assets WHERE rel_path = ?1)",
                [&rel],
                |r| r.get(0),
            )
            .unwrap_or(0);
        exists > 0
    }

    /// Allocate the next free `<person>_<seq>.<ext>` starting at `start_seq`.
    /// Returns `(seq, filename)`.
    pub fn allocate(&mut self, ext: &str, start_seq: i64) -> (i64, String) {
        let mut seq = start_seq.max(1);
        loop {
            let filename = build_filename(self.person, seq, ext);
            if !self.is_taken(&filename) {
                self.used.insert(filename.to_ascii_lowercase());
                return (seq, filename);
            }
            seq += 1;
        }
    }

    /// Mark a filename as used without allocating (e.g. skipped items).
    pub fn reserve(&mut self, filename: &str) {
        self.used.insert(filename.to_ascii_lowercase());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sequence_numbers() {
        assert_eq!(parse_seq("美杜莎_001.jpg"), Some(1));
        assert_eq!(parse_seq("IMG_0001.jpg"), Some(1));
        assert_eq!(parse_seq("a_12.png"), Some(12));
        assert_eq!(parse_seq("no_seq.jpg"), None);
        assert_eq!(parse_seq("a_001_b.jpg"), None);
        assert_eq!(parse_seq("a_0.jpg"), None);
    }

    #[test]
    fn builds_filenames() {
        assert_eq!(build_filename("云韵", 2, "jpg"), "云韵_002.jpg");
        assert_eq!(build_filename("云韵", 12, ".PNG"), "云韵_012.png");
        assert_eq!(build_filename("云韵", 3, ""), "云韵_003");
    }
}
