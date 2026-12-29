/// Return the application version (from Cargo).
#[tauri::command(async)]
pub fn get_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}
