// Placeholder command implementations for features not yet ported (Steps 8 and 9 of #83).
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

#[tauri::command]
pub fn memories_begin(source_id: String, target_id: String) -> Option<ActionError> {
    let _ = (source_id, target_id);
    None
}

#[tauri::command]
pub fn memories_proceed() {}

#[tauri::command]
pub fn memories_open_claude() -> Option<ActionError> {
    None
}

#[tauri::command]
pub fn memories_use_parts(parts: Vec<String>) {
    let _ = parts;
}

#[tauri::command]
pub fn memories_replace_parts(parts: Vec<String>) {
    let _ = parts;
}

#[tauri::command]
pub fn memories_copy_part(index: usize) {
    let _ = index;
}

#[tauri::command]
pub fn memories_finish() {}

#[tauri::command]
pub fn memories_cancel() {}
