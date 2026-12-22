// Placeholder command implementations for features not yet ported (Steps 3b through 9 of #83).
// Commands returning ActionResult return the real current state instead of sample placeholders.
use tauri::{AppHandle, State};

use crate::accounts::{self, AccountsState};
use crate::api::{ActionError, ActionResult, SignInTarget};
use crate::store::ConfigStore;

fn ok_result(app: &AppHandle, store: &ConfigStore, accounts: &AccountsState) -> ActionResult {
    let cfg = store.current();
    ActionResult {
        state: accounts::build_state(app, store, accounts, &cfg),
        error: None,
    }
}

#[tauri::command(async)]
pub fn open_account(
    app: AppHandle,
    store: State<'_, ConfigStore>,
    accounts: State<'_, AccountsState>,
    id: String,
) -> ActionResult {
    let _ = id;
    ok_result(&app, &store, &accounts)
}

#[tauri::command(async)]
pub fn close_account(
    app: AppHandle,
    store: State<'_, ConfigStore>,
    accounts: State<'_, AccountsState>,
    id: String,
) -> ActionResult {
    let _ = id;
    ok_result(&app, &store, &accounts)
}

#[tauri::command(async)]
pub fn start_sign_in(
    app: AppHandle,
    store: State<'_, ConfigStore>,
    accounts: State<'_, AccountsState>,
    target: SignInTarget,
) -> ActionResult {
    let _ = target;
    ok_result(&app, &store, &accounts)
}

#[tauri::command]
pub fn confirm_sign_in() {}

#[tauri::command]
pub fn cancel_sign_in() {}

#[tauri::command]
pub fn finish_sign_in() {}

#[tauri::command]
pub fn wait_longer_sign_in() {}

#[tauri::command(async)]
pub fn remove_account(
    app: AppHandle,
    store: State<'_, ConfigStore>,
    accounts: State<'_, AccountsState>,
    id: String,
    close_first: bool,
) -> ActionResult {
    let _ = (id, close_first);
    ok_result(&app, &store, &accounts)
}

#[tauri::command]
pub fn running_accounts() -> Vec<String> {
    Vec::new()
}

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
