// What's new, lastSeenVersion, and the live side of the self-update (the steps are in self_update.rs).
use std::future::Future;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::json;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_opener::OpenerExt;
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::accounts::AccountsState;
use crate::api::{ActionError, ChangelogContext};
use crate::claude::cookies;
use crate::log::TimingsLog;
use crate::memories::MemoryTransfer;
use crate::self_update::{Failed, SelfUpdate, UpdateStatus, UpdateSystem};
use crate::sign_in::{self, SignInManager};
use crate::store::{self, ConfigStore};
use crate::window::{release_page_url, RELEASES_URL};

const CHANGELOG_MD: &str = include_str!("../../CHANGELOG.md");

pub struct UpdatesState {
    pub updated: bool,
}

impl UpdatesState {
    pub fn from_args() -> Self {
        Self {
            updated: std::env::args().any(|arg| arg == "--updated"),
        }
    }
}

/// On a fresh install (no lastSeenVersion and not started with --updated), records the current
/// version so What's new does not open on the very first run (matches src/main/main.ts start()).
pub fn record_fresh_install_version(store: &ConfigStore, version: &str, updated: bool) {
    if store.current().last_seen_version.is_none() && !updated {
        if let Err(err) = store.update(|c| store::set_last_seen_version(c, Some(version))) {
            eprintln!("Could not save the last seen version: {err}");
        }
    }
}

#[tauri::command(async)]
pub fn get_changelog_context(
    app: AppHandle,
    store: State<'_, ConfigStore>,
    updates: State<'_, UpdatesState>,
) -> ChangelogContext {
    ChangelogContext {
        text: CHANGELOG_MD,
        version: app.package_info().version.to_string(),
        last_seen_version: store.current().last_seen_version,
        updated: updates.updated,
        simulated: false,
    }
}

#[tauri::command(async)]
pub fn whats_new_seen(app: AppHandle, store: State<'_, ConfigStore>) -> Result<(), String> {
    let version = app.package_info().version.to_string();
    store
        .update(|c| store::set_last_seen_version(c, Some(&version)))
        .map_err(|e| e.to_string())?;
    Ok(())
}

// ---------- Self-update ----------

pub struct LiveUpdates {
    app: AppHandle,
    found: Mutex<Option<Update>>,
    installer: Mutex<Vec<u8>>,
}

pub type Updates = SelfUpdate<LiveUpdates>;

pub fn self_update(app: &AppHandle) -> Updates {
    SelfUpdate::new(
        LiveUpdates {
            app: app.clone(),
            found: Mutex::new(None),
            installer: Mutex::new(Vec::new()),
        },
        app.package_info().version.to_string(),
        app.state::<ConfigStore>().current().known_update,
    )
}

/// Only the installed launcher updates itself, never a build run from its folder (its uninstaller is not beside it),
/// and only when the build carries the key that signs the releases.
fn can_update(exe: &Path, updater_config: Option<&serde_json::Value>) -> bool {
    let key = updater_config.and_then(|c| c["pubkey"].as_str());
    key.is_some_and(|k| !k.is_empty()) && exe.with_file_name("uninstall.exe").is_file()
}

/// Only the test builds of installer.yml, whose server is on the same PC.
fn allows_http(updater_config: Option<&serde_json::Value>) -> bool {
    updater_config.is_some_and(|c| c["dangerousInsecureTransportProtocol"] == true)
}

/// Called once the cards are on screen: the page is listening and the check competes with nothing.
pub fn start_check(app: &AppHandle) {
    let exe = std::env::current_exe().unwrap_or_default();
    if !can_update(&exe, app.config().plugins.0.get("updater")) {
        return;
    }
    let app = app.clone();
    let _ = std::thread::Builder::new()
        .name("update-check".to_string())
        .spawn(move || app.state::<Updates>().start());
}

/// The page that knew about the version on offer is gone.
pub fn tell_again(app: &AppHandle) {
    let updates = app.state::<Updates>();
    if let Some(version) = updates.offered() {
        let deferred = updates.is_deferred();
        let _ = app.emit(
            "launcher:update",
            json!({ "phase": "available", "version": version, "deferred": deferred }),
        );
    }
}

/// The reason goes to stderr only: it can carry addresses and folders.
fn run<T>(
    what: &str,
    task: impl Future<Output = tauri_plugin_updater::Result<T>>,
) -> Result<T, Failed> {
    tauri::async_runtime::block_on(task).map_err(|err| {
        eprintln!("update: {what} failed: {err}");
        Failed
    })
}

fn percent(received: u64, total: Option<u64>) -> u8 {
    total
        .filter(|t| *t > 0)
        .map_or(0, |t| (received.saturating_mul(100) / t).min(100) as u8)
}

impl LiveUpdates {
    /// A sign-in or the memory assistant is in progress, or an old sign-in still has something to put back.
    fn unsettled(&self) -> bool {
        self.busy()
            || sign_in::marker::Paths::from_env()
                .is_none_or(|paths| sign_in::blocks_update(&paths, false))
    }
}

impl UpdateSystem for LiveUpdates {
    fn check(&self) -> Result<Option<String>, Failed> {
        let app = self.app.clone();
        let https_only = !allows_http(app.config().plugins.0.get("updater"));
        let found = run("check", async {
            self.app
                .updater_builder()
                // No limit on the whole download, which may be slow; only on silence.
                .configure_client(move |client| {
                    client
                        .https_only(https_only)
                        .connect_timeout(Duration::from_secs(15))
                        .read_timeout(Duration::from_secs(30))
                })
                // Our own restart arguments: by default the new version gets this launch's, `--open` included.
                .restart_after_install(false)
                .installer_args(["/R", "/ARGS", "--updated"])
                // Not Tauri's own clean-up, which hides the window and lets go of the single instance: when Windows
                // refuses to open the installer, the launcher goes on and says so.
                .on_before_exit(move || crate::before_exit(&app))
                .build()?
                .check()
                .await
        })?;
        let version = found.as_ref().map(|u| u.version.clone());
        *self.found.lock().unwrap_or_else(|e| e.into_inner()) = found;
        Ok(version)
    }

    fn download(&self, progress: &mut dyn FnMut(u8)) -> Result<usize, Failed> {
        let found = self.found.lock().unwrap_or_else(|e| e.into_inner());
        let update = found.as_ref().ok_or(Failed)?;
        let mut received = 0;
        let bytes = run(
            "download",
            update.download(
                |chunk, total| {
                    received += chunk as u64;
                    progress(percent(received, total));
                },
                || {},
            ),
        )?;
        let size = bytes.len();
        *self.installer.lock().unwrap_or_else(|e| e.into_inner()) = bytes;
        Ok(size)
    }

    fn install(&self) {
        // Until the launcher ends: a folder being deleted would stay half there. What began before this is seen here.
        let accounts = self.app.state::<AccountsState>();
        let Some(_held) = accounts.hold_actions().filter(|_| !self.unsettled()) else {
            return;
        };
        let found = self.found.lock().unwrap_or_else(|e| e.into_inner());
        let installer =
            std::mem::take(&mut *self.installer.lock().unwrap_or_else(|e| e.into_inner()));
        if let Some(Err(err)) = found.as_ref().map(|u| u.install(installer)) {
            eprintln!("update: install failed: {err}");
        }
        // Still here: `before_exit` ran for nothing.
        cookies::allow_new_copies();
    }

    fn pause_before_install(&self) {
        std::thread::sleep(Duration::from_millis(2_500));
    }

    fn busy(&self) -> bool {
        self.app.state::<SignInManager>().is_active()
            || self.app.state::<MemoryTransfer>().is_active()
    }

    fn install_blocked(&self) -> bool {
        self.app.state::<AccountsState>().is_action_busy() || self.unsettled()
    }

    fn wait(&self) {
        std::thread::sleep(Duration::from_secs(5));
    }

    fn remember(&self, version: Option<&str>) -> Result<(), String> {
        self.app
            .state::<ConfigStore>()
            .update(|c| store::set_known_update(c, version))
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn send(&self, status: &UpdateStatus) {
        let _ = self.app.emit("launcher:update", status);
    }

    fn log(&self, line: String) {
        self.app.state::<TimingsLog>().write(line);
    }
}

#[tauri::command(async)]
pub fn update_later(updates: State<'_, Updates>) {
    updates.later();
}

#[tauri::command(async)]
pub fn update_show(updates: State<'_, Updates>) -> Option<ActionError> {
    updates.reopen()
}

#[tauri::command]
pub async fn update_install(app: AppHandle) -> Result<Option<ActionError>, String> {
    tauri::async_runtime::spawn_blocking(move || app.state::<Updates>().install())
        .await
        .map_err(|e| e.to_string())?
}

fn open_page(app: &AppHandle, url: &str) -> Result<(), String> {
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn update_open_notes(app: AppHandle, updates: State<'_, Updates>) -> Result<(), String> {
    let version = updates.offered().unwrap_or_default();
    open_page(&app, &release_page_url(RELEASES_URL, &version))
}

#[tauri::command]
pub fn update_open_releases(app: AppHandle) -> Result<(), String> {
    open_page(&app, RELEASES_URL)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(prefix: &str) -> PathBuf {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "launcher-upd-{prefix}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn only_the_installed_launcher_with_a_key_updates_itself() {
        let dir = temp_dir("installed");
        let exe = dir.join("multi-account-launcher.exe");
        let with_key = serde_json::json!({ "pubkey": "abc", "endpoints": [] });
        let no_key = serde_json::json!({ "pubkey": "", "endpoints": [] });
        assert!(!can_update(&exe, Some(&with_key)));
        fs::write(dir.join("uninstall.exe"), "").expect("write");
        assert!(can_update(&exe, Some(&with_key)));
        assert!(!can_update(&exe, Some(&no_key)));
        assert!(!can_update(&exe, None));
        assert!(!allows_http(Some(&with_key)) && !allows_http(None));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn download_percent_survives_a_server_that_gives_no_size() {
        assert_eq!(percent(50, Some(200)), 25);
        assert_eq!(percent(300, Some(200)), 100);
        assert_eq!(percent(300, None), 0);
        assert_eq!(percent(300, Some(0)), 0);
    }

    #[test]
    fn embedded_changelog_contains_current_releases() {
        assert!(CHANGELOG_MD.contains("## [1.0.5]"));
        assert!(CHANGELOG_MD.contains("## [0.1.0]"));
    }

    #[test]
    fn fresh_install_records_current_version_unless_updated_flag_is_set() {
        let dir1 = temp_dir("fresh");
        let store1 = ConfigStore::load(dir1.clone()).expect("load");
        assert_eq!(store1.current().last_seen_version, None);
        record_fresh_install_version(&store1, "1.0.5", false);
        assert_eq!(store1.current().last_seen_version.as_deref(), Some("1.0.5"));
        let _ = fs::remove_dir_all(&dir1);

        let dir2 = temp_dir("updated");
        let store2 = ConfigStore::load(dir2.clone()).expect("load");
        record_fresh_install_version(&store2, "1.0.5", true);
        assert_eq!(store2.current().last_seen_version, None);
        let _ = fs::remove_dir_all(&dir2);
    }
}
