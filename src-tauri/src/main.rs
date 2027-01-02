#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod accounts;
mod antigravity;
mod api;
mod at_login;
mod backup;
mod claude;
mod clipboard;
mod diagnostics;
mod dwm;
mod log;
mod memories;
mod open_request;
mod self_check;
mod self_update;
mod settings;
mod shortcuts;
mod sign_in;
mod signed_in;
mod store;
mod text;
mod updates;
mod window;

use std::time::Instant;

use tauri::{Manager, RunEvent};

fn startup_error_reason(err: &tauri::Error) -> String {
    match err {
        tauri::Error::Setup(inner) => inner.to_string(),
        other => other.to_string(),
    }
}

fn init_app(app: &mut tauri::App, started: Instant, updated_flag: bool) -> Result<(), String> {
    let data_dir = store::data_dir().map_err(|e| e.to_string())?;
    let config_store = store::ConfigStore::load(data_dir).map_err(|e| e.to_string())?;
    let timings_log = log::TimingsLog::new(config_store.data_dir().join("sign-in-timings.log"));
    app.state::<window::WindowState>().record_config_loaded();
    text::speak_portuguese(config_store.current().settings.language.is_portuguese());

    app.manage(config_store);
    app.manage(timings_log);

    let sign_in_manager = sign_in::SignInManager::new(app.handle().clone());
    // Before the window and before anything reads the Main profile: it may be set aside.
    let notice = sign_in::recover_at_startup(
        &sign_in_manager,
        &app.state::<store::ConfigStore>(),
        &app.state::<log::TimingsLog>(),
    );

    antigravity::adopt_folders(&app.state::<store::ConfigStore>());

    let version = app.package_info().version.to_string();
    updates::record_fresh_install_version(
        &app.state::<store::ConfigStore>(),
        &version,
        updated_flag,
    );
    let accounts_state = accounts::AccountsState::with_app(
        app.handle().clone(),
        &app.state::<store::ConfigStore>().current(),
        app.state::<store::ConfigStore>().photos_dir(),
        started,
    );

    if sign_in_manager.is_active() {
        // The person chose to go on with a sign-in: it is followed in the window.
        open_request::want_window(app.handle());
    }
    app.manage(accounts_state);
    app.manage(sign_in_manager);
    app.manage(updates::self_update(app.handle()));

    let id = open_request::from_args(std::env::args());
    open_request::start(app.handle(), id, notice).map_err(|e| e.to_string())
}

/// The last thing the launcher does, also when the update installer is about to end it.
pub(crate) fn before_exit(app: &tauri::AppHandle) {
    app.state::<memories::MemoryTransfer>().forget_on_exit();
    claude::cookies::stop_new_copies();
    if let Some(timings) = app.try_state::<log::TimingsLog>() {
        timings.flush();
    }
    claude::cookies::remove_leftover_copies(&std::env::temp_dir(), true);
}

fn fail_startup(reason: &str) -> ! {
    eprintln!("Multi-Account Launcher failed to start: {reason}");
    window::show_startup_error_box(reason);
    std::process::exit(1);
}

fn main() {
    let started = Instant::now();
    text::speak_portuguese(settings::Language::default().is_portuguese()); // until the settings are read
    let context = tauri::generate_context!();
    shortcuts::name_process(&context.config().identifier);
    let updates_state = updates::UpdatesState::from_args();
    let updated_flag = updates_state.updated;

    let built = tauri::Builder::default()
        // single-instance MUST be registered first, before reading config or markers.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            open_request::second_launch(app, args);
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(updates_state)
        .manage(window::WindowState::new(started))
        .manage(memories::MemoryTransfer::default())
        .manage(open_request::OpenRequests::default())
        .manage(shortcuts::JumpList::default())
        .setup(move |app| {
            // Tauri panics if setup() returns Err inside the Windows Ready handler; handle startup
            // failures here so the user always sees a native error dialog and gets exit code 1.
            if let Err(reason) = init_app(app, started, updated_flag) {
                app.cleanup_before_exit();
                fail_startup(&reason);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            accounts::get_state,
            accounts::set_greeting_name,
            accounts::set_settings,
            accounts::add_antigravity_account,
            accounts::copy_email,
            at_login::get_at_login,
            at_login::set_at_login,
            backup::export_cards,
            backup::import_cards,
            accounts::rename_account,
            accounts::set_card_color,
            accounts::hidden_accounts,
            accounts::move_card,
            accounts::set_details,
            accounts::set_photo,
            accounts::open_account,
            open_request::take_open_request,
            shortcuts::create_shortcut,
            accounts::close_account,
            accounts::remove_account,
            accounts::running_accounts,
            diagnostics::get_diagnostics_context,
            diagnostics::write_diagnostics_clipboard,
            updates::get_changelog_context,
            updates::whats_new_seen,
            window::set_title_bar,
            window::cards_shown,
            window::open_repo,
            window::open_log_folder,
            window::open_bug_form,
            window::open_version_notes,
            sign_in::start_sign_in,
            sign_in::confirm_sign_in,
            sign_in::cancel_sign_in,
            sign_in::finish_sign_in,
            sign_in::wait_longer_sign_in,
            updates::update_later,
            updates::update_show,
            updates::update_install,
            updates::update_open_notes,
            updates::update_open_releases,
            memories::memories_begin,
            memories::memories_proceed,
            memories::memories_open_claude,
            memories::memories_exported,
            memories::memories_use_parts,
            memories::memories_replace_parts,
            memories::memories_copy_part,
            memories::memories_finish,
            memories::memories_cancel,
        ])
        .build(context);

    match built {
        Ok(app) => {
            app.run(|app_handle, event| {
                if let RunEvent::ExitRequested { code, api, .. } = &event {
                    let stays = sign_in::settle_before_leaving(app_handle, code.unwrap_or(0))
                        || match code {
                            Some(0) => open_request::keep_running(app_handle),
                            // The last window closed.
                            None => open_request::quits_soon_with_work(app_handle),
                            Some(_) => false,
                        };
                    if stays {
                        api.prevent_exit();
                    }
                }
                if matches!(event, RunEvent::Exit) {
                    before_exit(app_handle);
                }
            });
        }
        Err(err) => {
            let reason = startup_error_reason(&err);
            fail_startup(&reason);
        }
    }
}
