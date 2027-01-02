// Placeholder command implementations for features not yet ported (Step 9 of #83).
use crate::api::ActionError;

#[tauri::command]
pub fn update_later() {}

#[tauri::command]
pub fn update_show() -> Option<ActionError> {
    None
}

#[tauri::command]
pub fn update_install() -> Option<ActionError> {
    None
}

#[tauri::command]
pub fn update_open_notes() {}

#[tauri::command]
pub fn update_open_releases() {}
