//! Asset query layer shared by `assets_list`, `collections_assets` and count
//! queries. One WHERE builder, one filtered count, stable ordering.
//!
//! Search:
//! - 3+ chars: FTS5 trigram index on filename/folder, OR tag LIKE, OR
//!   character metadata LIKE;
//! - fewer chars: escaped LIKE over filename/folder/tags/character metadata.

use rusqlite::{Connection, OptionalExtension, ToSql};

use crate::error::{AppError, AppResult};

#[derive(Debug, Clone, serde::Serialize)]
pub struct AssetDto {
    pub id: i64,
    pub rel_path: String,
    pub path: String,
    pub folder: String,
    pub filename: String,
    pub ext: String,
    pub size: i64,
    pub mtime: i64,
    pub width: i64,
    pub height: i64,
    pub content_hash: Option<String>,
    pub rating: i64,
    pub favorite: i64,
    pub kept: i64,
    pub keep_content_changed: bool,
}

/// Map a row from the standard asset SELECT order to `AssetDto`.
/// Columns: id, rel_path, path, folder, filename, ext, size, mtime, width,
/// height, content_hash, rating, favorite, kept, keep_content_changed.
pub fn map_asset_row(r: &rusqlite::Row) -> rusqlite::Result<AssetDto> {
    Ok(AssetDto {
        id: r.get(0)?,
        rel_path: r.get(1)?,
        // Preview IPC resolves the true path from the session DB. Never
        // expose the absolute installation location in the demo WebView.
        path: r.get(2)?,
        folder: r.get(3)?,
        filename: r.get(4)?,
        ext: r.get(5)?,
        size: r.get(6)?,
        mtime: r.get(7)?,
        width: r.get(8)?,
        height: r.get(9)?,
        content_hash: r.get(10)?,
        rating: r.get(11)?,
        favorite: r.get(12)?,
        kept: r.get(13)?,
        keep_content_changed: r.get::<_, i64>(14)? != 0,
    })
}

#[derive(Debug, Clone)]
pub struct AssetQuery {
    pub folder: Option<String>,
    pub tag: Option<String>,
    pub search: Option<String>,
    pub favorite: Option<bool>,
    pub kept: Option<bool>,
    /// Apply the saved rules of this smart collection (ANDed with other filters).
    pub collection_id: Option<i64>,
    pub min_rating: Option<i64>,
    pub limit: i64,
    pub offset: i64,
}

impl Default for AssetQuery {
    fn default() -> Self {
        Self {
            folder: None,
            tag: None,
            search: None,
            favorite: None,
            kept: None,
            collection_id: None,
            min_rating: None,
            limit: 200,
            offset: 0,
        }
    }
}

#[derive(Debug, Default, serde::Deserialize)]
struct CollectionRules {
    #[serde(default)]
    folder: Option<String>,
    #[serde(default)]
    tag: Option<String>,
    #[serde(default)]
    min_rating: Option<i64>,
    #[serde(default)]
    favorite: Option<bool>,
    #[serde(default)]
    search: Option<String>,
}

pub fn escape_like(q: &str) -> String {
    q.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn fts_phrase(q: &str) -> String {
    format!("\"{}\"", q.replace('"', "\"\""))
}

struct Where {
    conditions: Vec<String>,
    params: Vec<Box<dyn ToSql>>,
}

impl Where {
    fn new() -> Self {
        Self {
            conditions: vec![
                "a.status = 'active'".to_string(),
                // Library isolation: only the active root's rows are visible.
                // Other roots' rows stay active on disk/DB and reappear when
                // that root becomes active again (never hidden via status).
                "a.root_id = COALESCE((SELECT id FROM roots WHERE enabled = 1 ORDER BY id ASC LIMIT 1), -1)"
                    .to_string(),
            ],
            params: Vec::new(),
        }
    }

    fn push(&mut self, condition: &str, params: Vec<Box<dyn ToSql>>) {
        self.conditions.push(condition.to_string());
        self.params.extend(params);
    }

    fn push_rule(
        &mut self,
        folder: Option<&str>,
        tag: Option<&str>,
        min_rating: Option<i64>,
        favorite: Option<bool>,
        search: Option<&str>,
    ) {
        if let Some(f) = folder.map(str::trim).filter(|s| !s.is_empty()) {
            self.push("a.folder = ?", vec![Box::new(f.to_string())]);
        }
        if let Some(t) = tag.map(str::trim).filter(|s| !s.is_empty()) {
            self.push(
                "a.id IN (SELECT at.asset_id FROM asset_tags at JOIN tags tg ON tg.id = at.tag_id WHERE tg.name = ?)",
                vec![Box::new(t.to_string())],
            );
        }
        if let Some(r) = min_rating.filter(|r| *r > 0) {
            self.push("a.rating >= ?", vec![Box::new(r)]);
        }
        if favorite == Some(true) {
            self.conditions.push("a.favorite = 1".to_string());
        }
        if let Some(s) = search {
            self.push_search(s);
        }
    }

    fn push_search(&mut self, raw: &str) {
        let q = raw.trim();
        if q.is_empty() {
            return;
        }
        if q.chars().count() >= 3 {
            let like = format!("%{}%", escape_like(q));
            self.push(
                "(a.id IN (SELECT rowid FROM assets_fts WHERE assets_fts MATCH ?) \
                  OR a.id IN (SELECT at.asset_id FROM asset_tags at JOIN tags tg ON tg.id = at.tag_id \
                              WHERE tg.name LIKE ? ESCAPE '\\') \
                  OR a.folder IN (SELECT name FROM characters \
                                  WHERE root_id = a.root_id \
                                    AND (source LIKE ? ESCAPE '\\' OR author LIKE ? ESCAPE '\\' \
                                     OR display_name LIKE ? ESCAPE '\\' OR note LIKE ? ESCAPE '\\')))",
                vec![
                    Box::new(fts_phrase(q)),
                    Box::new(like.clone()),
                    Box::new(like.clone()),
                    Box::new(like.clone()),
                    Box::new(like.clone()),
                    Box::new(like),
                ],
            );
        } else {
            let like = format!("%{}%", escape_like(q));
            self.push(
                "(a.filename LIKE ? ESCAPE '\\' OR a.folder LIKE ? ESCAPE '\\' \
                  OR a.id IN (SELECT at.asset_id FROM asset_tags at JOIN tags tg ON tg.id = at.tag_id \
                              WHERE tg.name LIKE ? ESCAPE '\\') \
                  OR a.folder IN (SELECT name FROM characters \
                                  WHERE root_id = a.root_id \
                                    AND (source LIKE ? ESCAPE '\\' OR author LIKE ? ESCAPE '\\' \
                                     OR display_name LIKE ? ESCAPE '\\' OR note LIKE ? ESCAPE '\\')))",
                vec![
                    Box::new(like.clone()),
                    Box::new(like.clone()),
                    Box::new(like.clone()),
                    Box::new(like.clone()),
                    Box::new(like.clone()),
                    Box::new(like.clone()),
                    Box::new(like),
                ],
            );
        }
    }
}

/// Run a filtered, paginated asset query. `total` is the filtered count before
/// LIMIT/OFFSET. Results are ordered by folder, filename, id (stable).
pub fn query_assets(conn: &Connection, q: &AssetQuery) -> AppResult<(Vec<AssetDto>, i64)> {
    let mut w = Where::new();

    if let Some(folder) = q.folder.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        w.push("a.folder = ?", vec![Box::new(folder.to_string())]);
    }
    if let Some(tag) = q.tag.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        w.push(
            "a.id IN (SELECT at.asset_id FROM asset_tags at JOIN tags tg ON tg.id = at.tag_id WHERE tg.name = ?)",
            vec![Box::new(tag.to_string())],
        );
    }
    if let Some(true) = q.favorite {
        w.conditions.push("a.favorite = 1".to_string());
    }
    match q.kept {
        Some(true) => w.conditions.push(
            "EXISTS (SELECT 1 FROM asset_keeps k WHERE k.root_id = a.root_id AND k.asset_id = a.id AND k.status = 'active')"
                .to_string(),
        ),
        Some(false) => w.conditions.push(
            "NOT EXISTS (SELECT 1 FROM asset_keeps k WHERE k.root_id = a.root_id AND k.asset_id = a.id AND k.status = 'active')"
                .to_string(),
        ),
        None => {}
    }
    if let Some(r) = q.min_rating.filter(|r| *r > 0) {
        w.push("a.rating >= ?", vec![Box::new(r)]);
    }

    if let Some(cid) = q.collection_id {
        let col: Option<(String, Option<String>)> = conn
            .query_row(
                "SELECT kind, rules_json FROM collections WHERE id = ?1",
                [cid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((kind, rules_json)) = col else {
            return Ok((Vec::new(), 0));
        };
        if kind == "manual" {
            w.push(
                "EXISTS (SELECT 1 FROM collection_assets ca WHERE ca.collection_id = ? AND ca.asset_id = a.id)",
                vec![Box::new(cid)],
            );
        } else {
            let rules: CollectionRules = rules_json
                .as_deref()
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or_default();
            w.push_rule(
                rules.folder.as_deref(),
                rules.tag.as_deref(),
                rules.min_rating,
                rules.favorite,
                rules.search.as_deref(),
            );
        }
    }

    if let Some(s) = q.search.as_deref() {
        w.push_search(s);
    }

    let where_sql = w.conditions.join(" AND ");
    let count_sql = format!("SELECT COUNT(*) FROM assets a WHERE {where_sql}");
    let total: i64 = {
        let refs: Vec<&dyn ToSql> = w.params.iter().map(|p| p.as_ref()).collect();
        conn.query_row(&count_sql, refs.as_slice(), |r| r.get(0))?
    };

    let limit = q.limit.clamp(1, 1000);
    let offset = q.offset.max(0);
    let mut params = w.params;
    params.push(Box::new(limit));
    params.push(Box::new(offset));
    let sql = format!(
        "SELECT a.id, a.rel_path, a.path, a.folder, a.filename, a.ext, a.size, a.mtime, \
                a.width, a.height, a.content_hash, a.rating, a.favorite, \
                CASE WHEN k.asset_id IS NOT NULL THEN 1 ELSE 0 END AS kept, \
                CASE WHEN k.asset_id IS NOT NULL AND k.content_hash IS NOT NULL \
                          AND k.content_hash <> '' \
                          AND COALESCE(a.content_hash, '') <> k.content_hash \
                     THEN 1 ELSE 0 END AS keep_content_changed \
         FROM assets a \
         LEFT JOIN asset_keeps k \
                ON k.root_id = a.root_id AND k.asset_id = a.id AND k.status = 'active' \
         WHERE {where_sql} \
         ORDER BY a.folder ASC, a.filename ASC, a.id ASC LIMIT ? OFFSET ?"
    );
    let refs: Vec<&dyn ToSql> = params.iter().map(|p| p.as_ref()).collect();
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| AppError::Other(e.to_string()))?;
    let items = stmt
        .query_map(refs.as_slice(), map_asset_row)
        .map_err(|e| AppError::Other(e.to_string()))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok((items, total))
}
