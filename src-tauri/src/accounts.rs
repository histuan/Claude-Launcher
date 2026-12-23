// Account state, Windows display name lookup, running accounts, launch and card editing commands.
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager, State};

use crate::api::{Account, ActionError, ActionResult, LauncherState};
use crate::claude::lookup::ClaudeSource;
use crate::claude::{self, ClaudeLookup, ClaudeProcess, ProcessQueryError};
use crate::log::TimingsLog;
use crate::store::{self, ConfigStore, LauncherConfig};

struct WindowsNameState {
    value: Option<String>,
    /// True while `value` came from disk cache and has not been refreshed in this session yet.
    stale: bool,
}

pub struct AccountsState {
    started: Instant,
    photos: Mutex<HashMap<String, String>>,
    windows_name: Mutex<WindowsNameState>,
    last_running: Mutex<Vec<String>>,
    opening: Arc<AtomicBool>,
    first_state_timing: OnceLock<(u128, u128)>,
    first_process_query: AtomicBool,
    process_query_failing: AtomicBool,
}

struct OpeningGuard {
    flag: Arc<AtomicBool>,
    release: bool,
}

impl OpeningGuard {
    fn try_acquire(flag: &Arc<AtomicBool>) -> Option<Self> {
        if flag.swap(true, Ordering::SeqCst) {
            None
        } else {
            Some(Self {
                flag: Arc::clone(flag),
                release: true,
            })
        }
    }

    fn keep_locked(&mut self) {
        self.release = false;
    }
}

impl Drop for OpeningGuard {
    fn drop(&mut self) {
        if self.release {
            self.flag.store(false, Ordering::SeqCst);
        }
    }
}

impl AccountsState {
    pub fn new(cfg: &LauncherConfig, photos_dir: &std::path::Path, started: Instant) -> Self {
        let photos = store::load_all_photos(photos_dir, &cfg.accounts);
        let cached = cfg.windows_name.clone();
        Self {
            started,
            photos: Mutex::new(photos),
            windows_name: Mutex::new(WindowsNameState {
                stale: cached.is_some(),
                value: cached,
            }),
            last_running: Mutex::new(Vec::new()),
            opening: Arc::new(AtomicBool::new(false)),
            first_state_timing: OnceLock::new(),
            first_process_query: AtomicBool::new(false),
            process_query_failing: AtomicBool::new(false),
        }
    }

    pub fn last_running(&self) -> Vec<String> {
        self.last_running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn first_state_timing(&self) -> (u128, u128) {
        *self.first_state_timing.get().unwrap_or(&(0, 0))
    }

    /// Resolves currently running account ids. On query failure, keeps and returns the last good list.
    fn resolve_running<F>(
        &self,
        accounts: &[Account],
        log: Option<&TimingsLog>,
        query: F,
    ) -> Vec<String>
    where
        F: FnOnce() -> Result<Vec<ClaudeProcess>, ProcessQueryError>,
    {
        match query() {
            Ok(procs) => {
                self.process_query_failing.store(false, Ordering::SeqCst);
                let ids = claude::running_account_ids(accounts, &procs);
                let mut guard = self.last_running.lock().unwrap_or_else(|e| e.into_inner());
                *guard = ids.clone();
                ids
            }
            Err(err) => {
                eprintln!("Process query failed: {err}");
                // The window asks every few seconds: log only the first failure in a row, or a lasting one
                // would push every other line out of the 64 KB log.
                let already_failing = self.process_query_failing.swap(true, Ordering::SeqCst);
                if let (false, Some(timings)) = (already_failing, log) {
                    timings.write(format!("process query failed: {err}"));
                }
                self.last_running
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone()
            }
        }
    }

    fn current_or_lookup_windows_name(&self, store: &ConfigStore) -> String {
        {
            let guard = self.windows_name.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(name) = guard.value.as_ref() {
                return name.clone();
            }
        }
        let fresh = windows_display_name();
        let mut guard = self.windows_name.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.value.as_ref() {
            return existing.clone();
        }
        guard.value = Some(fresh.clone());
        guard.stale = false;
        drop(guard);
        if let Err(err) = store.update(|c| store::set_windows_name(c, Some(&fresh))) {
            eprintln!("Could not save the Windows display name: {err}");
        }
        fresh
    }

    pub fn cached_windows_name(&self) -> Option<String> {
        self.windows_name
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .value
            .clone()
    }

    fn take_stale_windows_name(&self) -> Option<String> {
        let mut guard = self.windows_name.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.stale {
            return None;
        }
        guard.stale = false;
        guard.value.clone()
    }

    fn set_refreshed_windows_name(&self, name: String) {
        let mut guard = self.windows_name.lock().unwrap_or_else(|e| e.into_inner());
        guard.value = Some(name);
        guard.stale = false;
    }

    fn photo_map_for(&self, cfg: &LauncherConfig) -> HashMap<String, String> {
        let guard = self.photos.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = HashMap::new();
        for account in &cfg.accounts {
            if account.photo.is_some() {
                if let Some(url) = guard.get(&account.id) {
                    out.insert(account.id.clone(), url.clone());
                }
            }
        }
        out
    }
}

/// First word of the Windows display name without leading/trailing punctuation; falls back to USERNAME.
/// Matches src/core/name.ts (`cleanDisplayName`).
pub fn clean_display_name(full_name: Option<&str>, username: Option<&str>) -> String {
    if let Some(text) = full_name {
        for word in text.split_whitespace() {
            let clean = word.trim_matches(|c: char| !c.is_alphanumeric());
            if !clean.is_empty() {
                return clean.to_string();
            }
        }
    }
    username.unwrap_or("").trim().to_string()
}

/// Reads the local user's full name via Win32 `NetUserGetInfo` (level 2), without spawning PowerShell.
#[cfg(target_os = "windows")]
pub fn windows_full_name_for(username: &str) -> Option<String> {
    use std::ptr;
    use windows_sys::Win32::NetworkManagement::NetManagement::{
        NERR_Success, NetApiBufferFree, NetUserGetInfo, USER_INFO_2,
    };

    if username.trim().is_empty() {
        return None;
    }
    let wide_user: Vec<u16> = username.encode_utf16().chain(std::iter::once(0)).collect();
    let mut buf: *mut u8 = ptr::null_mut();

    // SAFETY: `wide_user` is null-terminated UTF-16; on NERR_Success `buf` points to a USER_INFO_2
    // allocated by NetUserGetInfo and freed via NetApiBufferFree before returning.
    unsafe {
        let status = NetUserGetInfo(ptr::null(), wide_user.as_ptr(), 2, &mut buf);
        if status != NERR_Success || buf.is_null() {
            if !buf.is_null() {
                NetApiBufferFree(buf as *const _);
            }
            return None;
        }
        let info = &*(buf as *const USER_INFO_2);
        let full = if info.usri2_full_name.is_null() {
            None
        } else {
            let mut len = 0usize;
            while *info.usri2_full_name.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(info.usri2_full_name, len);
            Some(String::from_utf16_lossy(slice))
        };
        NetApiBufferFree(buf as *const _);
        full
    }
}

#[cfg(not(target_os = "windows"))]
pub fn windows_full_name_for(_username: &str) -> Option<String> {
    None
}

pub fn windows_display_name() -> String {
    let username = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .ok();
    let full_name = username.as_deref().and_then(windows_full_name_for);
    clean_display_name(full_name.as_deref(), username.as_deref())
}

pub fn build_state(
    app: &AppHandle,
    store: &ConfigStore,
    accounts: &AccountsState,
    cfg: &LauncherConfig,
) -> LauncherState {
    let default_name = accounts
        .cached_windows_name()
        .unwrap_or_else(|| accounts.current_or_lookup_windows_name(store));
    LauncherState {
        default_name,
        greeting_name: cfg.greeting_name.clone(),
        accounts: cfg.accounts.clone(),
        photos: accounts.photo_map_for(cfg),
        // Still placeholders in Step 3a (real Claude tracking lands in Steps 3b and 5).
        signed_out: Vec::new(),
        checking: Vec::new(),
        sign_in_available: true,
        simulated: false,
        sign_in_log: store.sign_in_log_path(),
        timings_log: store.timings_log_path(),
        sign_in: None,
        version: app.package_info().version.to_string(),
    }
}

/// Refreshes a disk-cached Windows display name in the background after the first cards are shown.
pub fn refresh_windows_name_in_background(app: AppHandle) {
    let before = {
        let accounts = app.state::<AccountsState>();
        accounts.take_stale_windows_name()
    };
    let Some(before) = before else { return };

    tauri::async_runtime::spawn_blocking(move || {
        let t0 = Instant::now();
        let fresh = windows_display_name();
        let elapsed = t0.elapsed().as_millis();
        if let Some(log) = app.try_state::<TimingsLog>() {
            log.write(format!(
                "startup: background refresh of the cached Windows name: {elapsed} ms"
            ));
        }
        if fresh == before {
            return;
        }
        let store = app.state::<ConfigStore>();
        let accounts = app.state::<AccountsState>();
        accounts.set_refreshed_windows_name(fresh.clone());
        if let Err(err) = store.update(|c| store::set_windows_name(c, Some(&fresh))) {
            eprintln!("Could not save refreshed Windows display name: {err}");
        }
        let _ = app.emit("launcher:cards-changed", ());
    });
}

fn apply_set_photo(
    store: &ConfigStore,
    accounts: &AccountsState,
    id: &str,
    data_url: Option<String>,
) -> Result<LauncherConfig, String> {
    let current = store.current();
    if !current.accounts.iter().any(|a| a.id == id) {
        return Ok(current);
    }

    match data_url {
        None => {
            let next = store
                .update(|c| store::set_photo(c, id, None))
                .map_err(|e| e.to_string())?;
            accounts
                .photos
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(id);
            if let Err(err) = store::delete_photo(store.photos_dir(), id) {
                eprintln!("Could not delete the photo for {id}: {err}");
            }
            Ok(next)
        }
        Some(url) => {
            let saved = store::save_photo(store.photos_dir(), id, &url)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "Not a valid photo".to_string())?;
            let next = store
                .update(|c| store::set_photo(c, id, Some(&saved)))
                .map_err(|e| e.to_string())?;
            accounts
                .photos
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(id.to_string(), url);
            Ok(next)
        }
    }
}

fn log_claude_lookup(log: &TimingsLog, found: &ClaudeLookup, elapsed_ms: u128) {
    if matches!(
        found,
        ClaudeLookup::Found {
            source: ClaudeSource::Cache,
            ..
        }
    ) {
        return;
    }
    let how = match found {
        ClaudeLookup::Found {
            source: ClaudeSource::Lookup,
            ..
        } => "lookup".to_string(),
        ClaudeLookup::Found {
            source: ClaudeSource::OldInstall,
            ..
        } => "oldInstall".to_string(),
        ClaudeLookup::Found {
            source: ClaudeSource::Cache,
            ..
        } => unreachable!(),
        ClaudeLookup::NotInstalled => "not installed".to_string(),
        ClaudeLookup::Failed { reason } => format!("failed ({reason})"),
    };
    log.write(format!("find Claude.exe: {how}: {elapsed_ms} ms"));
}

/// Finds Claude.exe (cached when still on disk, else Appx lookup) and logs any non-cached lookup.
pub fn find_claude_logged(store: &ConfigStore, log: &TimingsLog) -> ClaudeLookup {
    let cfg = store.current();
    let t0 = Instant::now();
    let found = claude::find_claude_live(cfg.claude_app.as_ref(), |app| {
        store
            .update(|c| store::set_claude_app(c, app.clone()))
            .map(|_| ())
            .map_err(|e| e.to_string())
    });
    log_claude_lookup(log, &found, t0.elapsed().as_millis());
    found
}

#[tauri::command(async)]
pub fn get_state(
    app: AppHandle,
    store: State<'_, ConfigStore>,
    accounts: State<'_, AccountsState>,
) -> LauncherState {
    let cfg = store.current();
    let name_t0 = Instant::now();
    let _ = accounts.current_or_lookup_windows_name(&store);
    let name_ms = name_t0.elapsed().as_millis();
    let _ = accounts
        .first_state_timing
        .set((accounts.started.elapsed().as_millis(), name_ms));
    build_state(&app, &store, &accounts, &cfg)
}

#[tauri::command(async)]
pub fn set_greeting_name(
    app: AppHandle,
    store: State<'_, ConfigStore>,
    accounts: State<'_, AccountsState>,
    name: Option<String>,
) -> Result<LauncherState, String> {
    let cfg = store
        .update(|c| store::set_greeting_name(c, name.as_deref()))
        .map_err(|e| e.to_string())?;
    Ok(build_state(&app, &store, &accounts, &cfg))
}

#[tauri::command(async)]
pub fn rename_account(
    app: AppHandle,
    store: State<'_, ConfigStore>,
    accounts: State<'_, AccountsState>,
    id: String,
    label: String,
) -> Result<LauncherState, String> {
    let cfg = store
        .update(|c| store::rename_account(c, &id, &label))
        .map_err(|e| e.to_string())?;
    Ok(build_state(&app, &store, &accounts, &cfg))
}

#[tauri::command(async)]
pub fn set_details(
    app: AppHandle,
    store: State<'_, ConfigStore>,
    accounts: State<'_, AccountsState>,
    id: String,
    email: String,
    real_name: String,
) -> Result<LauncherState, String> {
    let cfg = store
        .update(|c| store::set_details(c, &id, &email, &real_name))
        .map_err(|e| e.to_string())?;
    Ok(build_state(&app, &store, &accounts, &cfg))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OpenOutcome {
    error: Option<ActionError>,
    should_exit: bool,
}

/// Core open-account flow with injectable system hooks for deterministic unit testing.
fn execute_open_account<FFind, FDir, FLaunch, FFront>(
    accounts_state: &AccountsState,
    cfg: &LauncherConfig,
    id: &str,
    find_claude: FFind,
    create_dir: FDir,
    launch_and_wait: FLaunch,
    bring_to_front: FFront,
) -> OpenOutcome
where
    FFind: FnOnce() -> ClaudeLookup,
    FDir: FnOnce(&str) -> std::io::Result<()>,
    FLaunch: FnOnce(&str, Option<&str>) -> std::io::Result<Option<u32>>,
    FFront: FnOnce(u32) -> bool,
{
    let Some(mut guard) = OpeningGuard::try_acquire(&accounts_state.opening) else {
        return OpenOutcome {
            error: None,
            should_exit: false,
        };
    };

    let Some(account) = cfg.accounts.iter().find(|a| a.id == id) else {
        return OpenOutcome {
            error: None,
            should_exit: false,
        };
    };

    let lookup = find_claude();
    let exe = match lookup {
        ClaudeLookup::Found { app, .. } => app.exe,
        other => {
            return OpenOutcome {
                error: claude::lookup_error(&other),
                should_exit: false,
            };
        }
    };

    if let Some(dir) = account.profile_dir.as_deref() {
        if let Err(err) = create_dir(dir) {
            eprintln!("Could not prepare profile folder: {err}");
            return OpenOutcome {
                error: Some(ActionError::LaunchFailed),
                should_exit: false,
            };
        }
    }

    let pid = match launch_and_wait(&exe, account.profile_dir.as_deref()) {
        Ok(Some(pid)) => pid,
        Ok(None) => {
            return OpenOutcome {
                error: Some(ActionError::NoWindow),
                should_exit: false,
            };
        }
        Err(err) => {
            eprintln!("Could not open Claude: {err}");
            return OpenOutcome {
                error: Some(ActionError::LaunchFailed),
                should_exit: false,
            };
        }
    };

    let _ = bring_to_front(pid);
    guard.keep_locked();
    OpenOutcome {
        error: None,
        should_exit: true,
    }
}

#[tauri::command(async)]
pub fn running_accounts(
    store: State<'_, ConfigStore>,
    accounts: State<'_, AccountsState>,
    log: State<'_, TimingsLog>,
) -> Vec<String> {
    let cfg = store.current();
    let known_exe = cfg.claude_app.as_ref().map(|c| c.exe.as_str());
    let t0 = Instant::now();
    let ids = accounts.resolve_running(&cfg.accounts, Some(&log), || {
        claude::query_claude_processes(known_exe)
    });
    if !accounts.first_process_query.swap(true, Ordering::SeqCst) {
        log.write(format!(
            "startup: process query: {} ms",
            t0.elapsed().as_millis()
        ));
    }
    ids
}

#[tauri::command(async)]
pub fn open_account(
    app: AppHandle,
    store: State<'_, ConfigStore>,
    accounts: State<'_, AccountsState>,
    log: State<'_, TimingsLog>,
    id: String,
) -> ActionResult {
    let cfg = store.current();
    let outcome = execute_open_account(
        &accounts,
        &cfg,
        &id,
        || find_claude_logged(&store, &log),
        |dir| {
            let user_profile = std::env::var("USERPROFILE").map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::NotFound, "USERPROFILE is not set")
            })?;
            claude::create_profile_dir(dir, &user_profile)
        },
        claude::launch_and_wait_for_window,
        claude::bring_to_front,
    );

    if outcome.should_exit {
        // Close the launcher only after the IPC response has reached the renderer.
        let app_to_exit = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            app_to_exit.exit(0);
        });
    }

    let latest = store.current();
    ActionResult {
        state: build_state(&app, &store, &accounts, &latest),
        error: outcome.error,
    }
}

#[tauri::command(async)]
pub fn set_photo(
    app: AppHandle,
    store: State<'_, ConfigStore>,
    accounts: State<'_, AccountsState>,
    id: String,
    data_url: Option<String>,
) -> Result<LauncherState, String> {
    let cfg = apply_set_photo(&store, &accounts, &id, data_url)?;
    Ok(build_state(&app, &store, &accounts, &cfg))
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD as BASE64;
    use base64::Engine as _;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(prefix: &str) -> PathBuf {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "launcher-acc-{prefix}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn png_data_url(side: u32) -> String {
        let mut buf = vec![0u8; 33];
        buf[0..8].copy_from_slice(&[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
        buf[8..12].copy_from_slice(&13u32.to_be_bytes());
        buf[12..16].copy_from_slice(b"IHDR");
        buf[16..20].copy_from_slice(&side.to_be_bytes());
        buf[20..24].copy_from_slice(&side.to_be_bytes());
        format!("data:image/png;base64,{}", BASE64.encode(buf))
    }

    #[test]
    fn clean_display_name_matches_ts_rules() {
        assert_eq!(clean_display_name(Some("alexr ."), Some("alex")), "alexr");
        assert_eq!(
            clean_display_name(Some("Alex Rivera"), Some("alex")),
            "Alex"
        );
        assert_eq!(
            clean_display_name(Some(r#"  "Alex," Rivera "#), Some("alex")),
            "Alex"
        );
        assert_eq!(clean_display_name(Some(". Alex"), Some("alex")), "Alex");
        assert_eq!(
            clean_display_name(Some("Jean-Luc Picard"), Some("x")),
            "Jean-Luc"
        );
        assert_eq!(clean_display_name(Some("O'Brien"), Some("x")), "O'Brien");
        assert_eq!(clean_display_name(Some("Élodie"), Some("x")), "Élodie");
        assert_eq!(clean_display_name(Some(""), Some("alex")), "alex");
        assert_eq!(clean_display_name(Some(" . "), Some("alex")), "alex");
        assert_eq!(clean_display_name(None, Some(" alex ")), "alex");
        assert_eq!(clean_display_name(None, None), "");
    }

    #[test]
    fn set_photo_rejects_path_traversal_id_even_if_present_in_config() {
        let dir = temp_dir("photo-traversal");
        let cfg_json = serde_json::json!({
            "version": 1,
            "accounts": [
                { "id": "main", "label": null, "profileDir": null },
                { "id": "../escape", "label": "Bad", "profileDir": "C:\\Users\\John\\ClaudeProfiles\\bad" }
            ]
        });
        fs::write(dir.join("config.json"), cfg_json.to_string()).expect("write config");
        let store = ConfigStore::load(dir.clone()).expect("load");
        let accounts = AccountsState::new(&store.current(), store.photos_dir(), Instant::now());

        let result = apply_set_photo(&store, &accounts, "../escape", Some(png_data_url(128)));
        assert!(result.is_err(), "set_photo must reject ids containing ..");
        assert!(!dir.join("escape.png").exists());
        assert!(!store.photos_dir().join("../escape.png").exists());
        assert_eq!(store.current().accounts[1].photo, None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_photo_saves_and_removes_and_preserves_memory_on_config_error() {
        let dir = temp_dir("photo-flow");
        let store = ConfigStore::load(dir.clone()).expect("load");
        let accounts = AccountsState::new(&store.current(), store.photos_dir(), Instant::now());
        let data = png_data_url(256);

        let saved = apply_set_photo(&store, &accounts, "main", Some(data.clone())).expect("save");
        assert_eq!(saved.accounts[0].photo.as_deref(), Some("main.png"));
        assert_eq!(
            accounts
                .photo_map_for(&saved)
                .get("main")
                .map(String::as_str),
            Some(data.as_str())
        );
        assert!(store.photos_dir().join("main.png").exists());

        // Block config write: removing photo must fail and keep previous in-memory photo.
        fs::create_dir(dir.join("config.json.tmp")).expect("block tmp");
        assert!(apply_set_photo(&store, &accounts, "main", None).is_err());
        assert_eq!(
            store.current().accounts[0].photo.as_deref(),
            Some("main.png")
        );
        assert!(accounts
            .photo_map_for(&store.current())
            .contains_key("main"));
        fs::remove_dir(dir.join("config.json.tmp")).expect("unblock tmp");

        let cleared = apply_set_photo(&store, &accounts, "main", None).expect("clear");
        assert_eq!(cleared.accounts[0].photo, None);
        assert!(accounts.photo_map_for(&cleared).is_empty());
        assert!(!store.photos_dir().join("main.png").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_running_keeps_last_good_list_on_query_error() {
        let dir = temp_dir("running-fallback");
        let cfg_json = serde_json::json!({
            "version": 1,
            "accounts": [
                { "id": "main", "label": null, "profileDir": null },
                { "id": "work", "label": "Work", "profileDir": "C:\\Users\\John\\ClaudeProfiles\\work" }
            ]
        });
        fs::write(dir.join("config.json"), cfg_json.to_string()).expect("write config");
        let store = ConfigStore::load(dir.clone()).expect("load");
        let cfg = store.current();
        let accounts = AccountsState::new(&cfg, store.photos_dir(), Instant::now());

        let first = accounts.resolve_running(&cfg.accounts, None, || {
            Ok(vec![ClaudeProcess {
                pid: 42,
                profile_dir: Some(r"C:\Users\John\ClaudeProfiles\work".to_string()),
                has_window: None,
            }])
        });
        assert_eq!(first, vec!["work"]);

        // Query error keeps the last good list instead of inventing closed accounts.
        let during_err = accounts.resolve_running(&cfg.accounts, None, || {
            Err(ProcessQueryError::UnreadableCommandLine { pid: 42 })
        });
        assert_eq!(during_err, vec!["work"]);

        // A later clean empty result clears the running state.
        let closed = accounts.resolve_running(&cfg.accounts, None, || Ok(Vec::new()));
        assert!(closed.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_account_reports_lookup_launch_and_window_errors_and_prevents_double_open() {
        use crate::claude::lookup::ClaudeSource;
        use crate::store::CachedClaude;
        use std::sync::atomic::AtomicUsize;
        use std::sync::Barrier;

        let dir = temp_dir("open-flow");
        let cfg_json = serde_json::json!({
            "version": 1,
            "accounts": [
                { "id": "main", "label": null, "profileDir": null },
                { "id": "work", "label": "Work", "profileDir": "C:\\Users\\John\\ClaudeProfiles\\work" }
            ]
        });
        fs::write(dir.join("config.json"), cfg_json.to_string()).expect("write config");
        let store = ConfigStore::load(dir.clone()).expect("load");
        let cfg = store.current();
        let accounts = Arc::new(AccountsState::new(&cfg, store.photos_dir(), Instant::now()));

        let found_exe = || ClaudeLookup::Found {
            app: CachedClaude {
                exe: r"C:\Temp\WindowsApps\Claude_9.9.9.0_x64__teste\app\Claude.exe".to_string(),
                family: None,
            },
            source: ClaudeSource::Cache,
        };

        // Lookup errors keep launcher open and release the opening lock.
        let not_installed = execute_open_account(
            &accounts,
            &cfg,
            "work",
            || ClaudeLookup::NotInstalled,
            |_| Ok(()),
            |_, _| Ok(Some(1)),
            |_| true,
        );
        assert_eq!(
            not_installed,
            OpenOutcome {
                error: Some(ActionError::NotInstalled),
                should_exit: false,
            }
        );

        let lookup_failed = execute_open_account(
            &accounts,
            &cfg,
            "work",
            || ClaudeLookup::Failed {
                reason: "timeout".to_string(),
            },
            |_| Ok(()),
            |_, _| Ok(Some(1)),
            |_| true,
        );
        assert_eq!(
            lookup_failed,
            OpenOutcome {
                error: Some(ActionError::LookupFailed),
                should_exit: false,
            }
        );

        // No window -> NoWindow, launcher stays open.
        let no_win = execute_open_account(
            &accounts,
            &cfg,
            "work",
            found_exe,
            |_| Ok(()),
            |_, _| Ok(None),
            |_| true,
        );
        assert_eq!(
            no_win,
            OpenOutcome {
                error: Some(ActionError::NoWindow),
                should_exit: false,
            }
        );

        // Spawn error -> LaunchFailed, launcher stays open.
        let spawn_err = execute_open_account(
            &accounts,
            &cfg,
            "work",
            found_exe,
            |_| Ok(()),
            |_, _| Err(std::io::Error::new(std::io::ErrorKind::NotFound, "missing")),
            |_| true,
        );
        assert_eq!(
            spawn_err,
            OpenOutcome {
                error: Some(ActionError::LaunchFailed),
                should_exit: false,
            }
        );

        // Concurrent double-click launches only once and focuses the resolved PID.
        let launches = Arc::new(AtomicUsize::new(0));
        let focused = Arc::new(AtomicUsize::new(0));
        let started = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));

        let acc1 = Arc::clone(&accounts);
        let cfg1 = cfg.clone();
        let l1 = Arc::clone(&launches);
        let f1 = Arc::clone(&focused);
        let b_start = Arc::clone(&started);
        let b_rel = Arc::clone(&release);
        let t1 = std::thread::spawn(move || {
            execute_open_account(
                &acc1,
                &cfg1,
                "work",
                found_exe,
                |_| Ok(()),
                |_, _| {
                    l1.fetch_add(1, Ordering::SeqCst);
                    b_start.wait();
                    b_rel.wait();
                    Ok(Some(777))
                },
                |pid| {
                    f1.store(pid as usize, Ordering::SeqCst);
                    true
                },
            )
        });

        started.wait();
        let second_click = execute_open_account(
            &accounts,
            &cfg,
            "work",
            found_exe,
            |_| Ok(()),
            |_, _| {
                launches.fetch_add(1, Ordering::SeqCst);
                Ok(Some(888))
            },
            |_| true,
        );
        release.wait();

        let first_click = t1.join().unwrap();
        assert_eq!(
            first_click,
            OpenOutcome {
                error: None,
                should_exit: true,
            }
        );
        assert_eq!(
            second_click,
            OpenOutcome {
                error: None,
                should_exit: false,
            }
        );
        assert_eq!(launches.load(Ordering::SeqCst), 1);
        assert_eq!(focused.load(Ordering::SeqCst), 777);

        // After success, the lock stays held while the launcher exits so a late click cannot launch again.
        let late_click = execute_open_account(
            &accounts,
            &cfg,
            "work",
            found_exe,
            |_| Ok(()),
            |_, _| {
                launches.fetch_add(1, Ordering::SeqCst);
                Ok(Some(999))
            },
            |_| true,
        );
        assert!(!late_click.should_exit);
        assert_eq!(launches.load(Ordering::SeqCst), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lasting_process_query_failure_is_logged_once_until_it_works_again() {
        let dir = temp_dir("query-fail-log");
        let store = ConfigStore::load(dir.clone()).expect("load");
        let cfg = store.current();
        let accounts = AccountsState::new(&cfg, store.photos_dir(), Instant::now());
        let log = TimingsLog::new(dir.join("sign-in-timings.log"));
        let fail = || Err(ProcessQueryError::UnreadableCommandLine { pid: 42 });

        for _ in 0..5 {
            accounts.resolve_running(&cfg.accounts, Some(&log), fail);
        }
        assert_eq!(log.read_text().lines().count(), 1);

        accounts.resolve_running(&cfg.accounts, Some(&log), || Ok(Vec::new()));
        accounts.resolve_running(&cfg.accounts, Some(&log), fail);
        assert_eq!(log.read_text().lines().count(), 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn claude_lookup_logging_skips_cache_hits_and_logs_non_cache_outcomes() {
        use crate::store::CachedClaude;

        let dir = temp_dir("lookup-log");
        let log = TimingsLog::new(dir.join("sign-in-timings.log"));
        let app = CachedClaude {
            exe: r"C:\Temp\WindowsApps\Claude_9.9.9.0_x64__teste\app\Claude.exe".to_string(),
            family: None,
        };

        log_claude_lookup(
            &log,
            &ClaudeLookup::Found {
                app: app.clone(),
                source: ClaudeSource::Cache,
            },
            1,
        );
        log_claude_lookup(
            &log,
            &ClaudeLookup::Found {
                app,
                source: ClaudeSource::Lookup,
            },
            420,
        );
        log_claude_lookup(&log, &ClaudeLookup::NotInstalled, 310);
        log_claude_lookup(
            &log,
            &ClaudeLookup::Failed {
                reason: "timeout".to_string(),
            },
            15_000,
        );

        let content = log.read_text();
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 3, "cache hit must not be logged: {content}");
        assert!(lines[0].ends_with("  find Claude.exe: lookup: 420 ms"));
        assert!(lines[1].ends_with("  find Claude.exe: not installed: 310 ms"));
        assert!(lines[2].ends_with("  find Claude.exe: failed (timeout): 15000 ms"));

        let _ = fs::remove_dir_all(&dir);
    }
}
