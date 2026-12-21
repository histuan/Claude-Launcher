// Placeholder command implementations for Step 1 of #83.
// Each command returns a neutral value matching src/core/api.ts and shrinks as later steps port real logic.
use tauri::AppHandle;

use crate::api::{sample_state, ActionError, ActionResult, LauncherState, SignInTarget};

fn ok_result(app: &AppHandle) -> ActionResult {
    ActionResult {
        state: sample_state(app.package_info().version.to_string()),
        error: None,
    }
}

#[tauri::command]
pub fn set_greeting_name(app: AppHandle, name: Option<String>) -> LauncherState {
    let _ = name;
    sample_state(app.package_info().version.to_string())
}

#[tauri::command]
pub fn rename_account(app: AppHandle, id: String, label: String) -> LauncherState {
    let _ = (id, label);
    sample_state(app.package_info().version.to_string())
}

#[tauri::command]
pub fn set_details(app: AppHandle, id: String, email: String, real_name: String) -> LauncherState {
    let _ = (id, email, real_name);
    sample_state(app.package_info().version.to_string())
}

#[tauri::command]
pub fn set_photo(app: AppHandle, id: String, data_url: Option<String>) -> LauncherState {
    let _ = (id, data_url);
    sample_state(app.package_info().version.to_string())
}

#[tauri::command]
pub fn open_account(app: AppHandle, id: String) -> ActionResult {
    let _ = id;
    ok_result(&app)
}

#[tauri::command]
pub fn close_account(app: AppHandle, id: String) -> ActionResult {
    let _ = id;
    ok_result(&app)
}

#[tauri::command]
pub fn start_sign_in(app: AppHandle, target: SignInTarget) -> ActionResult {
    let _ = target;
    ok_result(&app)
}

#[tauri::command]
pub fn confirm_sign_in() {}

#[tauri::command]
pub fn cancel_sign_in() {}

#[tauri::command]
pub fn finish_sign_in() {}

#[tauri::command]
pub fn wait_longer_sign_in() {}

#[tauri::command]
pub fn remove_account(app: AppHandle, id: String, close_first: bool) -> ActionResult {
    let _ = (id, close_first);
    ok_result(&app)
}

#[tauri::command]
pub fn running_accounts() -> Vec<String> {
    Vec::new()
}

#[tauri::command]
pub fn whats_new_seen() {}

#[tauri::command]
pub fn copy_diagnostics() -> bool {
    false
}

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
