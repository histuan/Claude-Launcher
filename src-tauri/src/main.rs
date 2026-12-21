#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod commands;
mod dwm;
mod stubs;

use tauri::Manager;

fn main() {
    tauri::Builder::default()
        // single-instance MUST be registered first.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.unminimize();
                let _ = win.set_focus();
            }
        }))
        .plugin(tauri_plugin_opener::init())
        .manage(commands::AppState::new())
        .setup(|app| {
            if let Some(win) = app.get_webview_window("main") {
                dwm::style_titlebar(&win, true, (0x26, 0x26, 0x24), (0xF5, 0xF4, 0xEE));
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_state,
            commands::cards_shown,
            commands::get_changelog_context,
            commands::open_repo,
            commands::open_version_notes,
            stubs::set_greeting_name,
            stubs::rename_account,
            stubs::set_details,
            stubs::set_photo,
            stubs::open_account,
            stubs::close_account,
            stubs::start_sign_in,
            stubs::confirm_sign_in,
            stubs::cancel_sign_in,
            stubs::finish_sign_in,
            stubs::wait_longer_sign_in,
            stubs::remove_account,
            stubs::running_accounts,
            stubs::whats_new_seen,
            stubs::copy_diagnostics,
            stubs::update_later,
            stubs::update_show,
            stubs::update_install,
            stubs::update_open_notes,
            stubs::update_open_releases,
            stubs::memories_begin,
            stubs::memories_proceed,
            stubs::memories_open_claude,
            stubs::memories_use_parts,
            stubs::memories_replace_parts,
            stubs::memories_copy_part,
            stubs::memories_finish,
            stubs::memories_cancel,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
