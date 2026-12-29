use rusqlite::OptionalExtension;
use tauri::State;

use crate::AppState;

/// Read a setting value. Returns `null` when the key is absent.
#[tauri::command(async)]
pub fn get_setting(state: State<'_, AppState>, key: String) -> Result<Option<String>, String> {
    state
        .readers
        .with(|db| {
            Ok(db
                .query_row("SELECT value FROM settings WHERE key = ?1", [&key], |row| {
                    row.get::<_, String>(0)
                })
                .optional()?)
        })
        .map_err(|e| e.to_string())
}

/// Write a setting value (upsert).
#[tauri::command(async)]
pub fn set_setting(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    key: String,
    value: String,
) -> Result<(), String> {
    let db = state.db.lock().map_err(|e| e.to_string())?;
    db.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        rusqlite::params![key, value],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}
