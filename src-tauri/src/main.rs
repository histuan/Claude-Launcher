#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod accounts;
mod api;
mod claude;
mod dwm;
mod store;
mod stubs;
mod updates;
mod window;

use tauri::Manager;

fn main() {
    let updates_state = updates::UpdatesState::from_args();
    let updated_flag = updates_state.updated;

    let result = tauri::Builder::default()
        // single-instance MUST be registered first, before reading config or markers.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.unminimize();
                let _ = win.show();
                let _ = win.set_focus();
            }
        }))
        .plugin(tauri_plugin_opener::init())
        .manage(updates_state)
        .manage(window::WindowState::new())
        .setup(move |app| {
            let data_dir = store::data_dir()?;
            let config_store = store::ConfigStore::load(data_dir)?;
            let version = app.package_info().version.to_string();
            updates::record_fresh_install_version(&config_store, &version, updated_flag);
            let accounts_state =
                accounts::AccountsState::new(&config_store.current(), config_store.photos_dir());

            app.manage(config_store);
            app.manage(accounts_state);

            if let Some(win) = app.get_webview_window("main") {
                dwm::style_titlebar(&win, true, (0x26, 0x26, 0x24), (0xF5, 0xF4, 0xEE));
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            accounts::get_state,
            accounts::set_greeting_name,
            accounts::rename_account,
            accounts::set_details,
            accounts::set_photo,
            accounts::open_account,
            accounts::running_accounts,
            updates::get_changelog_context,
            updates::whats_new_seen,
            window::cards_shown,
            window::open_repo,
            window::open_version_notes,
            stubs::close_account,
            stubs::start_sign_in,
            stubs::confirm_sign_in,
            stubs::cancel_sign_in,
            stubs::finish_sign_in,
            stubs::wait_longer_sign_in,
            stubs::remove_account,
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
        .run(tauri::generate_context!());

    if let Err(err) = result {
        eprintln!("Multi-Account Launcher failed to start: {err}");
        std::process::exit(1);
    }
}
