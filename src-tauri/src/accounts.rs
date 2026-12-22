// Account state, Windows display name lookup and card editing commands.
use std::collections::HashMap;
use std::sync::Mutex;

use tauri::{AppHandle, Emitter, Manager, State};

use crate::api::LauncherState;
use crate::store::{self, ConfigStore, LauncherConfig};

struct WindowsNameState {
    value: Option<String>,
    /// True while `value` came from disk cache and has not been refreshed in this session yet.
    stale: bool,
}

pub struct AccountsState {
    photos: Mutex<HashMap<String, String>>,
    windows_name: Mutex<WindowsNameState>,
}

impl AccountsState {
    pub fn new(cfg: &LauncherConfig, photos_dir: &std::path::Path) -> Self {
        let photos = store::load_all_photos(photos_dir, &cfg.accounts);
        let cached = cfg.windows_name.clone();
        Self {
            photos: Mutex::new(photos),
            windows_name: Mutex::new(WindowsNameState {
                stale: cached.is_some(),
                value: cached,
            }),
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

    fn cached_windows_name(&self) -> Option<String> {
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
        let fresh = windows_display_name();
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

#[tauri::command(async)]
pub fn get_state(
    app: AppHandle,
    store: State<'_, ConfigStore>,
    accounts: State<'_, AccountsState>,
) -> LauncherState {
    let cfg = store.current();
    let _ = accounts.current_or_lookup_windows_name(&store);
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
        let accounts = AccountsState::new(&store.current(), store.photos_dir());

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
        let accounts = AccountsState::new(&store.current(), store.photos_dir());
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
}
