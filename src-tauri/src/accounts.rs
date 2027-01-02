// Account state, Windows display name lookup, running accounts, signed-in tracking, Main profile
// lookup, self-check, launch, close, remove and card editing commands.
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::antigravity;
use crate::api::{Account, ActionError, ActionResult, CardColor, LauncherState};
use crate::claude::cookies::{
    claude_version, now_unix_ms, profile_account_keys, profile_ever_signed_in, read_cookie_columns,
    read_session_cookie, remove_leftover_copies, session_ended, CookieCheck, SESSION_COOKIE,
};
use crate::claude::lookup::ClaudeSource;
use crate::claude::profile::{
    describe_profile_lookup, resolve_default_profile_live, validate_saved_default_profile,
    with_validated_main_profile,
};
use crate::claude::{self, ClaudeLookup, ProcessQueryError};
use crate::log::{self, TimingsLog};
use crate::self_check::{self, SelfCheckDeps};
use crate::settings::{AfterOpen, Provider, SettingsChange};
use crate::shortcuts;
use crate::sign_in::{self, Action};
use crate::signed_in::{CardChecks, SignedInDeps, SignedInTracker};
use crate::store::{self, ClaudeCheck, ConfigStore, LauncherConfig};
use crate::text;
use crate::window;

const SELF_CHECK_WAIT_TIMEOUT: Duration = Duration::from_secs(30);

struct WindowsNameState {
    value: Option<String>,
    /// True while `value` came from disk cache and has not been refreshed in this session yet.
    stale: bool,
}

struct MainProfileState {
    value: Option<String>,
    /// True when the startup value came from disk cache (after passing the LOCALAPPDATA guard).
    from_cache: bool,
}

struct SelfCheckRuntime {
    claude_changed: bool,
    last_check: Option<ClaudeCheck>,
    running: bool,
}

struct LiveSignedInDeps {
    app: Option<AppHandle>,
    self_check: Arc<(Mutex<SelfCheckRuntime>, Condvar)>,
    self_check_wait: Duration,
}

impl SignedInDeps for LiveSignedInDeps {
    fn session_cookie(&self, profile_dir: &str) -> CookieCheck {
        // An imported account nobody signed in yet: no folder to read, so nothing to try again. One that was signed in keeps
        // its state when the folder is gone.
        let saved_out = self
            .app
            .as_ref()
            .and_then(|app| app.try_state::<ConfigStore>())
            .is_some_and(|store| store.current().saved_signed_out(profile_dir));
        if saved_out && matches!(sign_in::exists(profile_dir), Ok(false)) {
            return CookieCheck::Missing;
        }
        read_session_cookie(Path::new(profile_dir), None, now_unix_ms(), SESSION_COOKIE)
    }

    fn account_keys(&self, profile_dir: &str) -> Option<Vec<String>> {
        profile_account_keys(Path::new(profile_dir))
    }

    fn session_ended(&self, profile_dir: &str) -> bool {
        // A new sign-in is ended by force: until the account is opened again, what Claude wrote can still be from its
        // sign-in screen.
        let opened = self
            .app
            .as_ref()
            .and_then(|app| app.try_state::<ConfigStore>())
            .is_some_and(|store| store.current().opened_since_sign_in(profile_dir));
        opened && session_ended(Path::new(profile_dir))
    }

    fn claude_changed(&self) -> bool {
        let (lock, _) = &*self.self_check;
        lock.lock()
            .unwrap_or_else(|e| e.into_inner())
            .claude_changed
    }

    fn check_failed(&self) -> bool {
        let (lock, cvar) = &*self.self_check;
        let deadline = Instant::now() + self.self_check_wait;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        while guard.running {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let (next, res) = cvar
                .wait_timeout(guard, remaining)
                .unwrap_or_else(|e| e.into_inner());
            guard = next;
            if res.timed_out() {
                break;
            }
        }
        // Still running after the wait: the result is not known, so no card may say "Not signed in".
        guard.running
            || guard
                .last_check
                .as_ref()
                .is_some_and(|c| !c.failed.is_empty())
    }

    fn log(&self, line: String) {
        if let Some(app) = &self.app {
            if let Some(log) = app.try_state::<TimingsLog>() {
                log.write(line);
            }
        }
    }

    fn on_change(&self) {
        if let Some(app) = &self.app {
            let _ = app.emit("launcher:cards-changed", ());
        }
    }

    fn save(&self, id: &str, signed_in: Option<bool>) {
        if let Some(app) = &self.app {
            if let Some(store) = app.try_state::<ConfigStore>() {
                // Existence check + write happen inside the same ConfigStore::update lock.
                if let Err(err) = store.update(|c| store::set_signed_in(c, id, signed_in)) {
                    eprintln!("Could not save the signed-in state: {err}");
                }
            }
        }
    }
}

pub struct AccountsState {
    started: Instant,
    photos: Mutex<HashMap<String, String>>,
    windows_name: Mutex<WindowsNameState>,
    main_profile: Mutex<MainProfileState>,
    self_check: Arc<(Mutex<SelfCheckRuntime>, Condvar)>,
    signed_in: SignedInTracker<LiveSignedInDeps>,
    cards_shown: AtomicBool,
    /// A process query already worked, so `last_running` is real (an empty list means nothing is open).
    running_known: AtomicBool,
    last_hidden: Mutex<Vec<String>>,
    last_running: Mutex<Vec<String>>,
    /// Shared lock preventing open, close, remove and sign-in start from running at the same time.
    action_busy: Arc<AtomicU8>,
    first_state_timing: OnceLock<(u128, u128)>,
    first_process_query: AtomicBool,
    process_query_failing: AtomicBool,
    /// Whether an unfinished sign-in keeps an action from touching this account's folder.
    sign_in_refuses: fn(Action, &Account) -> bool,
}

const ACTION_IDLE: u8 = 0;
const ACTION_ACCOUNT: u8 = 1;
const ACTION_SIGN_IN: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BusyHolder {
    Account,
    SignIn,
}

pub(crate) struct ActionGuard {
    flag: Arc<AtomicU8>,
    release: bool,
}

impl ActionGuard {
    fn try_acquire(flag: &Arc<AtomicU8>, holder: u8) -> Result<Self, BusyHolder> {
        match flag.compare_exchange(ACTION_IDLE, holder, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => Ok(Self {
                flag: Arc::clone(flag),
                release: true,
            }),
            Err(ACTION_SIGN_IN) => Err(BusyHolder::SignIn),
            Err(_) => Err(BusyHolder::Account),
        }
    }

    fn try_acquire_account(flag: &Arc<AtomicU8>) -> Result<Self, BusyHolder> {
        Self::try_acquire(flag, ACTION_ACCOUNT)
    }

    fn keep_locked(&mut self) {
        self.release = false;
    }
}

impl Drop for ActionGuard {
    fn drop(&mut self) {
        if self.release {
            self.flag.store(ACTION_IDLE, Ordering::SeqCst);
        }
    }
}

impl AccountsState {
    fn build(
        app: Option<AppHandle>,
        cfg: &LauncherConfig,
        photos_dir: &Path,
        started: Instant,
    ) -> Self {
        let photos = store::load_all_photos(photos_dir, cfg.all_accounts());
        let cached = cfg.windows_name.clone();
        let local_appdata = std::env::var("LOCALAPPDATA").ok();
        let validated_main = validate_saved_default_profile(
            cfg.default_profile.as_deref(),
            local_appdata.as_deref(),
        );
        let claude_changed = self_check::claude_changed_since(
            cfg.claude_app.as_ref(),
            cfg.claude_check.as_ref(),
            |p| Path::new(p).exists(),
        );
        let self_check = Arc::new((
            Mutex::new(SelfCheckRuntime {
                claude_changed,
                last_check: cfg.claude_check.clone(),
                running: false,
            }),
            Condvar::new(),
        ));
        let signed_in = SignedInTracker::new(LiveSignedInDeps {
            app,
            self_check: Arc::clone(&self_check),
            self_check_wait: SELF_CHECK_WAIT_TIMEOUT,
        });
        signed_in.seed(&cfg.accounts);

        Self {
            started,
            photos: Mutex::new(photos),
            windows_name: Mutex::new(WindowsNameState {
                stale: cached.is_some(),
                value: cached,
            }),
            main_profile: Mutex::new(MainProfileState {
                from_cache: validated_main.is_some(),
                value: validated_main,
            }),
            self_check,
            signed_in,
            cards_shown: AtomicBool::new(false),
            running_known: AtomicBool::new(false),
            last_hidden: Mutex::default(),
            last_running: Mutex::new(Vec::new()),
            action_busy: Arc::new(AtomicU8::new(ACTION_IDLE)),
            first_state_timing: OnceLock::new(),
            first_process_query: AtomicBool::new(false),
            process_query_failing: AtomicBool::new(false),
            sign_in_refuses: sign_in::refuses_now,
        }
    }

    pub fn with_app(
        app: AppHandle,
        cfg: &LauncherConfig,
        photos_dir: &Path,
        started: Instant,
    ) -> Self {
        Self::build(Some(app), cfg, photos_dir, started)
    }

    #[cfg(test)]
    pub fn new(cfg: &LauncherConfig, photos_dir: &Path, started: Instant) -> Self {
        Self {
            sign_in_refuses: |_, _| false,
            ..Self::build(None, cfg, photos_dir, started)
        }
    }

    pub fn card_checks(&self, accounts: &[Account], running_ids: &[String]) -> CardChecks {
        self.signed_in.cards(accounts, running_ids)
    }

    /// Reserves the shared action lock while starting a sign-in so open/close/remove cannot run
    /// concurrently (and refuses sign-in while an account action or exit lock is active).
    pub(crate) fn try_acquire_sign_in_action(&self) -> Option<ActionGuard> {
        ActionGuard::try_acquire(&self.action_busy, ACTION_SIGN_IN).ok()
    }

    pub fn unknown_accounts(&self, accounts: &[Account]) -> Vec<String> {
        self.signed_in.unknown(accounts)
    }

    pub fn detection_unsure(&self) -> bool {
        self.signed_in.unsure()
    }

    pub fn sign_in_available(&self) -> bool {
        self.main_profile
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .value
            .is_some()
    }

    pub fn main_profile(&self) -> Option<String> {
        self.main_profile
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .value
            .clone()
    }

    pub fn latest_claude_check(&self) -> Option<ClaudeCheck> {
        let (lock, _) = &*self.self_check;
        lock.lock()
            .unwrap_or_else(|e| e.into_inner())
            .last_check
            .clone()
    }

    fn set_main_profile(&self, next: Option<String>) -> (Option<String>, bool) {
        let mut guard = self.main_profile.lock().unwrap_or_else(|e| e.into_inner());
        let before = guard.value.clone();
        let was_cached = guard.from_cache;
        guard.value = next;
        guard.from_cache = false;
        (before, was_cached)
    }

    /// Starts card reads once the cards are shown and it is known which accounts are open. Skipped while an
    /// open, close or remove runs (a read must not touch a folder being deleted): the next poll starts them.
    fn check_signed_in_if_ready(&self, accounts: &[Account], running_ids: &[String]) {
        if self.cards_shown.load(Ordering::SeqCst)
            && self.running_known.load(Ordering::SeqCst)
            && self.action_busy.load(Ordering::SeqCst) == ACTION_IDLE
        {
            self.signed_in.check(accounts, running_ids);
        }
    }

    /// New cards that came with a state of their own: it shows before the first read.
    pub fn show_saved_states(&self, accounts: &[Account]) {
        self.signed_in.seed(accounts);
    }

    pub fn forget_signed_in(&self, id: &str) {
        self.signed_in.forget(id);
    }

    /// An account is being opened, closed, removed or signed in.
    pub fn is_action_busy(&self) -> bool {
        self.action_busy.load(Ordering::SeqCst) != ACTION_IDLE
    }

    /// Nothing of that begins while the answer is kept. None when something already did.
    pub fn hold_actions(&self) -> Option<impl Sized> {
        ActionGuard::try_acquire_account(&self.action_busy).ok()
    }

    /// A successful open keeps the actions locked, because the launcher is about to close. Not when it stays.
    pub fn allow_actions(&self) {
        self.action_busy.store(ACTION_IDLE, Ordering::SeqCst);
    }

    pub fn last_running(&self) -> Vec<String> {
        self.last_running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn forget_running(&self, id: &str) {
        let mut guard = self.last_running.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|running_id| running_id != id);
    }

    pub fn first_state_timing(&self) -> (u128, u128) {
        *self.first_state_timing.get().unwrap_or(&(0, 0))
    }

    /// Resolves currently running account ids. On query failure, keeps and returns the last good list.
    fn resolve_running<F>(&self, log: Option<&TimingsLog>, query: F) -> Vec<String>
    where
        F: FnOnce() -> Result<Vec<String>, ProcessQueryError>,
    {
        match query() {
            Ok(ids) => {
                self.process_query_failing.store(false, Ordering::SeqCst);
                let mut guard = self.last_running.lock().unwrap_or_else(|e| e.into_inner());
                *guard = ids.clone();
                self.running_known.store(true, Ordering::SeqCst);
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
        for account in cfg.all_accounts() {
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
    let running = accounts.last_running();
    let checks = accounts.card_checks(&cfg.accounts, &running);
    shortcuts::refresh_jump_list(app, cfg);
    let antigravity = (cfg.antigravity.len() > 1 || antigravity::find().is_some())
        .then(|| cfg.antigravity.clone());
    let mut settings = cfg.settings.clone();
    if antigravity.is_none() {
        settings.provider = Provider::Claude; // there is no other side to show
    }
    LauncherState {
        default_name,
        greeting_name: cfg.greeting_name.clone(),
        accounts: cfg.accounts.clone(),
        antigravity,
        photos: accounts.photo_map_for(cfg),
        signed_out: checks.signed_out,
        checking: checks.checking,
        sign_in_available: accounts.sign_in_available(),
        simulated: false,
        sign_in_log: store.sign_in_log_path(),
        timings_log: store.timings_log_path(),
        sign_in: app
            .try_state::<sign_in::SignInManager>()
            .and_then(|s| s.current_status()),
        version: app.package_info().version.to_string(),
        language: text::page_language(),
        settings,
    }
}

struct SelfCheckRunningGuard {
    shared: Arc<(Mutex<SelfCheckRuntime>, Condvar)>,
}

impl Drop for SelfCheckRunningGuard {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.shared;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard.running = false;
        cvar.notify_all();
    }
}

struct LiveSelfCheckDeps {
    exe: Option<String>,
    main_profile: Option<String>,
    local_appdata: Option<String>,
    accounts: Vec<Account>,
    running: Vec<String>,
}

impl SelfCheckDeps for LiveSelfCheckDeps {
    fn exe(&mut self) -> Result<bool, String> {
        Ok(self.exe.as_deref().is_some_and(|p| Path::new(p).exists()))
    }

    fn main_profile(&mut self) -> Result<Option<String>, String> {
        Ok(self.main_profile.clone())
    }

    fn process_query(&mut self) -> Result<(), String> {
        claude::query_claude_processes(self.exe.as_deref())
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn account_keys(&mut self, profile_dir: &str) -> Result<Vec<String>, String> {
        with_validated_main_profile(profile_dir, self.local_appdata.as_deref(), |p| {
            profile_account_keys(p).unwrap_or_default()
        })
        .map_err(|e| e.to_string())
    }

    fn ever_signed_in(&mut self, profile_dir: &str) -> Result<bool, String> {
        with_validated_main_profile(profile_dir, self.local_appdata.as_deref(), |p| {
            profile_ever_signed_in(p)
        })
        .map_err(|e| e.to_string())
    }

    fn cookie_columns(&mut self) -> Result<Option<Vec<String>>, String> {
        let main_running = self
            .accounts
            .iter()
            .any(|a| store::is_main(a) && self.running.iter().any(|r| r == &a.id));

        if !main_running {
            if let Some(ref main_dir) = self.main_profile {
                if let Ok(Some(cols)) =
                    with_validated_main_profile(main_dir, self.local_appdata.as_deref(), |p| {
                        read_cookie_columns(p, None)
                    })
                {
                    return Ok(Some(cols));
                }
            }
        }

        for acc in &self.accounts {
            if store::is_main(acc) || self.running.iter().any(|r| r == &acc.id) {
                continue;
            }
            if let Some(dir) = acc.profile_dir.as_deref() {
                if let Some(cols) = read_cookie_columns(Path::new(dir), None) {
                    return Ok(Some(cols));
                }
            }
        }
        Ok(None)
    }
}

/// Runs all post-first-paint background tasks (never blocks the window thread):
/// initial process query, card signed-in checks, Windows display name refresh,
/// Main profile lookup/refresh (+ sign-in-check.log) and self-check.
pub fn on_cards_shown(app: AppHandle) {
    let finish_guard = {
        let accounts = app.state::<AccountsState>();
        let (lock, _) = &*accounts.self_check;
        lock.lock().unwrap_or_else(|e| e.into_inner()).running = true;
        accounts.cards_shown.store(true, Ordering::SeqCst);
        SelfCheckRunningGuard {
            shared: Arc::clone(&accounts.self_check),
        }
    };

    refresh_windows_name_in_background(app.clone());

    let _ = std::thread::Builder::new()
        .name("cards-shown-bg".to_string())
        .spawn(move || {
            let _finish_guard = finish_guard;
            remove_leftover_copies(&std::env::temp_dir(), false);

            let store = app.state::<ConfigStore>();
            let accounts = app.state::<AccountsState>();
            let log = app.state::<TimingsLog>();

            // 1. Initial process query (so running accounts are skipped by cookie checks).
            let cfg = store.current();
            let proc_t0 = Instant::now();
            let running = accounts.resolve_running(Some(&log), || Ok(query_running(&cfg)?.0));
            if !accounts.first_process_query.swap(true, Ordering::SeqCst) {
                log.write(format!(
                    "startup: process query: {} ms",
                    proc_t0.elapsed().as_millis()
                ));
            }

            // 2. Start card cookie checks in the background (any "Not signed in" waits for self-check).
            accounts.check_signed_in_if_ready(&cfg.accounts, &running);

            // With a sign-in unfinished, the Main folder may hold a throwaway profile: learn nothing from it.
            if cfg
                .accounts
                .iter()
                .any(|a| store::is_main(a) && (accounts.sign_in_refuses)(Action::Open, a))
            {
                log.write("startup: main profile not read: a sign-in is not finished");
                return;
            }

            // 3. Look up / refresh Main profile (always guarded inside %LOCALAPPDATA%).
            let claude_lookup = find_claude_logged(&store, &log);
            let (exe, family) = match claude_lookup {
                ClaudeLookup::Found { app: found_app, .. } => {
                    (Some(found_app.exe), found_app.family)
                }
                _ => (None, None),
            };
            let local_appdata = std::env::var("LOCALAPPDATA").ok();
            let prof_t0 = Instant::now();
            let found_profile = resolve_default_profile_live(
                family.as_deref(),
                exe.as_deref(),
                local_appdata.as_deref(),
            );
            let report =
                describe_profile_lookup(&found_profile, &log::format_utc_iso(SystemTime::now()));
            if found_profile.slot.is_none() {
                eprintln!("{report}");
            }
            if let Err(err) = fs::write(store.sign_in_log_path(), report) {
                eprintln!("Could not write {}: {err}", store.sign_in_log_path());
            }

            let (before_slot, was_cached) = accounts.set_main_profile(found_profile.slot.clone());
            if was_cached {
                log.write(format!(
                    "startup: background refresh of the cached main profile: {} ms",
                    prof_t0.elapsed().as_millis()
                ));
            }
            if store.current().default_profile != found_profile.slot {
                if let Err(err) =
                    store.update(|c| store::set_default_profile(c, found_profile.slot.as_deref()))
                {
                    eprintln!("Could not save the main profile path: {err}");
                }
            }
            if before_slot.is_some() != found_profile.slot.is_some() {
                let _ = app.emit("launcher:cards-changed", ());
            }

            // 4. Self-check when Claude version changed (or never checked / last check failed).
            let version = exe.as_deref().and_then(claude_version);
            let saved_check = store.current().claude_check;
            if self_check::should_self_check(saved_check.as_ref(), version.as_deref()) {
                let sc_t0 = Instant::now();
                let latest_cfg = store.current();
                let mut sc_deps = LiveSelfCheckDeps {
                    exe: exe.clone(),
                    main_profile: found_profile.slot.clone(),
                    local_appdata,
                    accounts: latest_cfg.accounts,
                    running: accounts.last_running(),
                };
                let previous_failed = saved_check
                    .as_ref()
                    .map(|c| c.failed.as_slice())
                    .unwrap_or(&[]);
                let failed = self_check::run_self_check(&mut sc_deps, previous_failed);
                let result_check = ClaudeCheck {
                    version: version.clone(),
                    failed: failed.clone(),
                };
                {
                    let (lock, _) = &*accounts.self_check;
                    lock.lock().unwrap_or_else(|e| e.into_inner()).last_check =
                        Some(result_check.clone());
                }
                let ver_text = version.as_deref().unwrap_or("unknown");
                let status_text = if failed.is_empty() {
                    "ok".to_string()
                } else {
                    format!("failed: {}", failed.join(", "))
                };
                log.write(format!(
                    "self-check after Claude {ver_text}: {status_text}: {} ms",
                    sc_t0.elapsed().as_millis()
                ));
                if let Err(err) = store.update(|c| store::set_claude_check(c, result_check)) {
                    eprintln!("Could not save the self-check: {err}");
                }
                if self_check::should_notify(saved_check.as_ref(), &failed) {
                    window::show_self_check_notice_async();
                }
            }
        });
}

/// Refreshes a disk-cached Windows display name in the background after the first cards are shown.
fn refresh_windows_name_in_background(app: AppHandle) {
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

pub fn apply_set_photo(
    store: &ConfigStore,
    accounts: &AccountsState,
    id: &str,
    data_url: Option<String>,
) -> Result<LauncherConfig, String> {
    let current = store.current();
    if current.find(id).is_none() {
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
pub fn set_settings(
    app: AppHandle,
    store: State<'_, ConfigStore>,
    accounts: State<'_, AccountsState>,
    change: SettingsChange,
) -> Result<LauncherState, String> {
    let cfg = store
        .update(|c| {
            let mut next = c.clone();
            next.settings = c.settings.with(&change);
            next
        })
        .map_err(|e| e.to_string())?;
    text::speak_portuguese(cfg.settings.language.is_portuguese());
    Ok(build_state(&app, &store, &accounts, &cfg))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Added {
    state: LauncherState,
    id: String,
}

/// A card for another Google account. The sign-in happens in Antigravity, the first time the card is opened.
#[tauri::command(async)]
pub fn add_antigravity_account(
    app: AppHandle,
    store: State<'_, ConfigStore>,
    accounts: State<'_, AccountsState>,
    label: String,
    email: String,
    real_name: String,
) -> Result<Added, String> {
    let details = store::check_details(&email, &real_name).map_err(|e| format!("{e:?}"))?;
    let home = user_profile().map_err(|e| e.to_string())?;
    let root = claude::win32_join(&home, antigravity::PROFILES_FOLDER);
    let mut added = None;
    let cfg = store
        .update(|c| {
            let taken = |dir: &str| Path::new(dir).exists();
            match store::add_antigravity(c, &label, details.clone(), &root, taken) {
                Some((next, id)) => {
                    added = Some(id);
                    next
                }
                None => c.clone(),
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(Added {
        id: added.ok_or("An account needs a name")?,
        state: build_state(&app, &store, &accounts, &cfg),
    })
}

/// Puts the account's e-mail on the clipboard, for the sign-in screen.
#[tauri::command(async)]
pub fn copy_email(store: State<'_, ConfigStore>, id: String) -> bool {
    store
        .current()
        .find(&id)
        .and_then(|a| a.email.as_deref())
        .is_some_and(|email| crate::clipboard::write_text(email).is_ok())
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
pub fn set_card_color(
    app: AppHandle,
    store: State<'_, ConfigStore>,
    accounts: State<'_, AccountsState>,
    id: String,
    color: Option<CardColor>,
) -> Result<LauncherState, String> {
    let cfg = store
        .update(|c| store::set_color(c, &id, color))
        .map_err(|e| e.to_string())?;
    Ok(build_state(&app, &store, &accounts, &cfg))
}

#[tauri::command(async)]
pub fn move_card(
    app: AppHandle,
    store: State<'_, ConfigStore>,
    accounts: State<'_, AccountsState>,
    id: String,
    to: usize,
) -> Result<LauncherState, String> {
    let cfg = store
        .update(|c| store::move_account(c, &id, to))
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

/// Where in Claude to open an account. The page sends the name, never an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OpenAt {
    Chat,
    Code,
    Cowork,
    Usage,
    Memory,
}

impl OpenAt {
    fn link(self) -> &'static str {
        match self {
            Self::Chat => "claude://claude.ai/new",
            Self::Code => "claude://code/new",
            Self::Cowork => "claude://cowork/new",
            Self::Usage => "claude://claude.ai/settings/usage",
            Self::Memory => "claude://claude.ai/customize/memory",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OpenOutcome {
    pub(crate) error: Option<ActionError>,
    pub(crate) should_exit: bool,
}

/// The sign-in flow only knows Claude: its Main account and Antigravity's first one both have no folder of their own.
fn sign_in_refuses(
    accounts: &AccountsState,
    cfg: &LauncherConfig,
    action: Action,
    account: &Account,
) -> bool {
    !cfg.is_antigravity(&account.id) && (accounts.sign_in_refuses)(action, account)
}

/// Core open-account flow with injectable system hooks for deterministic unit testing.
pub(crate) fn execute_open_account<FFind, FDir, FLaunch, FFront>(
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
    let mut guard = match ActionGuard::try_acquire_account(&accounts_state.action_busy) {
        Ok(guard) => guard,
        Err(BusyHolder::SignIn) => {
            return OpenOutcome {
                error: Some(ActionError::Pending),
                should_exit: false,
            };
        }
        Err(BusyHolder::Account) => {
            return OpenOutcome {
                error: None,
                should_exit: false,
            };
        }
    };

    let Some(account) = cfg.find(id) else {
        return OpenOutcome {
            error: None,
            should_exit: false,
        };
    };

    if sign_in_refuses(accounts_state, cfg, Action::Open, account) {
        return OpenOutcome {
            error: Some(ActionError::Pending),
            should_exit: false,
        };
    }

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
            eprintln!("Could not open the account: {err}");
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

/// Ids of the accounts that are open, in both apps, and of the ones among them with no window on the screen.
fn query_running(cfg: &LauncherConfig) -> Result<(Vec<String>, Vec<String>), ProcessQueryError> {
    let known_exe = cfg.claude_app.as_ref().map(|c| c.exe.as_str());
    let processes = claude::query_claude_windows(known_exe)?;
    let mut ids = claude::running_account_ids(&cfg.accounts, &processes);
    let mut hidden = claude::hidden_account_ids(&cfg.accounts, &processes);
    if let Some(exe) = antigravity::find() {
        let (open, without_window) = antigravity::running_ids(&exe, &cfg.antigravity)?;
        ids.extend(open);
        hidden.extend(without_window);
    }
    Ok((ids, hidden))
}

/// The ones with no window, as `running_accounts` last saw them: the page asks right after it.
#[tauri::command]
pub fn hidden_accounts(accounts: State<'_, AccountsState>) -> Vec<String> {
    accounts
        .last_hidden
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

#[tauri::command(async)]
pub fn running_accounts(
    store: State<'_, ConfigStore>,
    accounts: State<'_, AccountsState>,
    log: State<'_, TimingsLog>,
) -> Vec<String> {
    let cfg = store.current();
    let t0 = Instant::now();
    let ids = accounts.resolve_running(Some(&log), || {
        let (ids, hidden) = query_running(&cfg)?;
        *accounts
            .last_hidden
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = hidden;
        Ok(ids)
    });
    if !accounts.first_process_query.swap(true, Ordering::SeqCst) {
        log.write(format!(
            "startup: process query: {} ms",
            t0.elapsed().as_millis()
        ));
    }
    accounts.check_signed_in_if_ready(&cfg.accounts, &ids);
    ids
}

fn user_profile() -> std::io::Result<String> {
    std::env::var("USERPROFILE")
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::NotFound, "USERPROFILE is not set"))
}

fn find_antigravity() -> ClaudeLookup {
    match antigravity::find() {
        Some(exe) => ClaudeLookup::Found {
            app: store::CachedClaude { exe, family: None },
            source: ClaudeSource::Cache,
        },
        None => ClaudeLookup::NotInstalled,
    }
}

fn run_open_account(app: &AppHandle, id: &str, at: Option<OpenAt>) -> OpenOutcome {
    let outcome = open_in_its_app(app, id, at);
    // Not when the click was ignored because another account was opening: that is no error either.
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok();
    if let Some(now) = now.filter(|_| outcome.should_exit) {
        let now = u64::try_from(now.as_millis()).unwrap_or(0);
        // Only for the "2 hours ago" of the card: the account is open either way.
        let _ = app
            .state::<ConfigStore>()
            .update(|c| store::set_last_opened(c, id, now));
    }
    outcome
}

fn open_in_its_app(app: &AppHandle, id: &str, at: Option<OpenAt>) -> OpenOutcome {
    let store = app.state::<ConfigStore>();
    let accounts = app.state::<AccountsState>();
    let cfg = store.current();
    if cfg.is_antigravity(id) {
        return execute_open_account(
            &accounts,
            &cfg,
            id,
            find_antigravity,
            |dir| antigravity::create_profile_dir(dir, &user_profile()?),
            antigravity::launch_and_wait_for_window,
            claude::bring_to_front,
        );
    }
    execute_open_account(
        &accounts,
        &cfg,
        id,
        || find_claude_logged(&store, &app.state::<TimingsLog>()),
        |dir| claude::create_profile_dir(dir, &user_profile()?),
        |exe, dir| claude::launch_and_wait_for_window(exe, dir, at.map(OpenAt::link)),
        claude::bring_to_front,
    )
}

/// Its Claude would open on a sign-in screen that never finishes: the page asks first (docs/WINDOWS.md §4).
pub fn asks_first(app: &AppHandle, id: &str) -> bool {
    let cfg = app.state::<ConfigStore>().current();
    let signed_out = cfg
        .accounts
        .iter()
        .any(|a| a.id == id && a.signed_in == Some(false));
    signed_out
        && app.state::<AccountsState>().sign_in_available()
        && !query_running(&cfg).is_ok_and(|(ids, _)| ids.iter().any(|r| r == id))
}

/// Opens the account's Claude and leaves the launcher open, so the next one must work too.
pub fn open_and_stay(app: &AppHandle, id: &str, at: Option<OpenAt>) -> Option<ActionError> {
    if app.state::<ConfigStore>().current().find(id).is_none() {
        return Some(ActionError::Gone);
    }
    let outcome = run_open_account(app, id, at);
    if outcome.should_exit {
        app.state::<AccountsState>().allow_actions();
    }
    outcome.error
}

#[tauri::command(async)]
pub fn open_account(
    app: AppHandle,
    store: State<'_, ConfigStore>,
    accounts: State<'_, AccountsState>,
    id: String,
    at: Option<OpenAt>,
) -> ActionResult {
    let outcome = run_open_account(&app, &id, at);

    // Read now: the person may have changed it while Claude was opening.
    let latest = store.current();
    // Nothing opened: nothing closes, and `may_close` would already count on it.
    if outcome.should_exit {
        if latest.settings.after_open == AfterOpen::Stay || !crate::open_request::may_close(&app) {
            accounts.allow_actions();
        } else {
            // Close the launcher only after the IPC response has reached the renderer.
            let app_to_exit = app.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                app_to_exit.exit(0);
            });
        }
    }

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

fn safe_log_id(id: &str) -> String {
    let clean: String = id
        .chars()
        .take(40)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if clean.is_empty() {
        "unknown".to_string()
    } else {
        clean
    }
}

fn log_account_action(
    log: Option<&TimingsLog>,
    action: &str,
    id: &str,
    outcome: &str,
    started: Instant,
) {
    if let Some(timings) = log {
        timings.write(format!(
            "{action} {}: {outcome}: {} ms",
            safe_log_id(id),
            started.elapsed().as_millis()
        ));
    }
}

/// Core close-account flow with injectable process closer and shared action lock.
pub(crate) fn execute_close_account<FClose>(
    accounts_state: &AccountsState,
    cfg: &LauncherConfig,
    id: &str,
    log: Option<&TimingsLog>,
    close_profile: FClose,
) -> Option<ActionError>
where
    FClose: FnOnce(Option<&str>, Option<&str>) -> Result<bool, ProcessQueryError>,
{
    let t0 = Instant::now();
    let _guard = match ActionGuard::try_acquire_account(&accounts_state.action_busy) {
        Ok(guard) => guard,
        Err(BusyHolder::SignIn) => {
            log_account_action(log, "close account", id, "pending", t0);
            return Some(ActionError::Pending);
        }
        Err(BusyHolder::Account) => {
            log_account_action(log, "close account", id, "busy", t0);
            return None;
        }
    };

    let Some(account) = cfg.find(id) else {
        log_account_action(log, "close account", id, "unknown", t0);
        return None;
    };

    if sign_in_refuses(accounts_state, cfg, Action::Close, account) {
        log_account_action(log, "close account", id, "pending", t0);
        return Some(ActionError::Pending);
    }

    let known_exe = cfg.claude_app.as_ref().map(|c| c.exe.as_str());
    match close_profile(account.profile_dir.as_deref(), known_exe) {
        Ok(true) => {
            accounts_state.forget_running(id);
            log_account_action(log, "close account", id, "ok", t0);
            None
        }
        Ok(false) => {
            log_account_action(log, "close account", id, "closeFailed", t0);
            Some(ActionError::CloseFailed)
        }
        Err(err) => {
            eprintln!("Could not close account {}: {err}", safe_log_id(id));
            log_account_action(log, "close account", id, "closeFailed", t0);
            Some(ActionError::CloseFailed)
        }
    }
}

/// Core remove-account flow with shared action lock, strict pre-delete re-check, folder delete,
/// photo cleanup and card removal (order matches Electron's `removeProfile` + `removeExisting`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_remove_account<FRunning, FClose, FDelete>(
    store: &ConfigStore,
    accounts_state: &AccountsState,
    id: &str,
    close_first: bool,
    log: Option<&TimingsLog>,
    mut is_running: FRunning,
    close_profile: FClose,
    delete_dir: FDelete,
) -> Option<ActionError>
where
    FRunning: FnMut(&str, Option<&str>) -> Result<bool, ProcessQueryError>,
    FClose: FnOnce(&str, Option<&str>) -> Result<bool, ProcessQueryError>,
    FDelete: FnOnce(&str) -> std::io::Result<()>,
{
    let t0 = Instant::now();
    let _guard = match ActionGuard::try_acquire_account(&accounts_state.action_busy) {
        Ok(guard) => guard,
        Err(BusyHolder::SignIn) => {
            log_account_action(log, "remove account", id, "pending", t0);
            return Some(ActionError::Pending);
        }
        Err(BusyHolder::Account) => {
            log_account_action(log, "remove account", id, "busy", t0);
            return None;
        }
    };

    let cfg = store.current();
    let Some(account) = cfg.find(id) else {
        log_account_action(log, "remove account", id, "ignored", t0);
        return None;
    };
    if store::is_main(account) {
        log_account_action(log, "remove account", id, "ignored", t0);
        return None;
    }
    let Some(dir) = account.profile_dir.as_deref() else {
        log_account_action(log, "remove account", id, "ignored", t0);
        return None;
    };

    if sign_in_refuses(accounts_state, &cfg, Action::Remove, account) {
        log_account_action(log, "remove account", id, "pending", t0);
        return Some(ActionError::Pending);
    }

    let known_exe = cfg.claude_app.as_ref().map(|c| c.exe.as_str());

    // Step 1: check running state (strict).
    match is_running(dir, known_exe) {
        Ok(true) => {
            if !close_first {
                log_account_action(log, "remove account", id, "running", t0);
                return Some(ActionError::Running);
            }
            match close_profile(dir, known_exe) {
                Ok(true) => {
                    accounts_state.forget_running(id);
                }
                Ok(false) => {
                    log_account_action(log, "remove account", id, "closeFailed", t0);
                    return Some(ActionError::CloseFailed);
                }
                Err(err) => {
                    eprintln!(
                        "Could not close account {} before removal: {err}",
                        safe_log_id(id)
                    );
                    log_account_action(log, "remove account", id, "closeFailed", t0);
                    return Some(ActionError::CloseFailed);
                }
            }
        }
        Ok(false) => {}
        Err(err) => {
            eprintln!(
                "Could not check processes for account {}: {err}",
                safe_log_id(id)
            );
            log_account_action(log, "remove account", id, "closeFailed", t0);
            return Some(ActionError::CloseFailed);
        }
    }

    // Step 2: confirm once more right before deleting that the profile is closed.
    match is_running(dir, known_exe) {
        Ok(false) => {}
        Ok(true) => {
            let (err, label) = if close_first {
                (ActionError::CloseFailed, "closeFailed")
            } else {
                (ActionError::Running, "running")
            };
            log_account_action(log, "remove account", id, label, t0);
            return Some(err);
        }
        Err(err) => {
            eprintln!(
                "Could not confirm account {} is closed before removal: {err}",
                safe_log_id(id)
            );
            log_account_action(log, "remove account", id, "closeFailed", t0);
            return Some(ActionError::CloseFailed);
        }
    }

    // Cancel any in-flight cookie read before deleting the folder so it cannot hold a lock or
    // write back state after the account is gone.
    accounts_state.forget_signed_in(id);

    // Step 3: delete the profile folder (fails with `folder` while keeping photo and card intact).
    if let Err(err) = delete_dir(dir) {
        eprintln!(
            "Could not delete the profile folder for {}: {err}",
            safe_log_id(id)
        );
        // The card stays: show its last saved state again until the next read.
        accounts_state.signed_in.seed(&store.current().accounts);
        log_account_action(log, "remove account", id, "folder", t0);
        return Some(ActionError::Folder);
    }

    // Step 4: delete photo (best effort) and remove card from config.
    accounts_state
        .photos
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(id);
    if let Err(err) = store::delete_photo(store.photos_dir(), id) {
        eprintln!("Could not delete the photo for {}: {err}", safe_log_id(id));
    }

    if let Err(err) = store.update(|c| store::remove_account(c, id)) {
        eprintln!(
            "Could not save config after removing {}: {err}",
            safe_log_id(id)
        );
        log_account_action(log, "remove account", id, "folder", t0);
        return Some(ActionError::Folder);
    }

    accounts_state.forget_running(id);
    log_account_action(log, "remove account", id, "ok", t0);
    None
}

#[tauri::command]
pub async fn close_account(app: AppHandle, id: String) -> ActionResult {
    let app_task = app.clone();
    match tauri::async_runtime::spawn_blocking(move || {
        let store = app_task.state::<ConfigStore>();
        let accounts = app_task.state::<AccountsState>();
        let log = app_task.state::<TimingsLog>();
        let cfg = store.current();
        let in_antigravity = cfg.is_antigravity(&id);
        let error = execute_close_account(&accounts, &cfg, &id, Some(&log), |dir, known| {
            if in_antigravity {
                // Nothing of an app that is not there can be open.
                return antigravity::find().map_or(Ok(true), |exe| antigravity::close(&exe, dir));
            }
            claude::close_profile(dir, known)
        });
        let latest = store.current();
        ActionResult {
            state: build_state(&app_task, &store, &accounts, &latest),
            error,
        }
    })
    .await
    {
        Ok(res) => res,
        Err(err) => {
            eprintln!("close_account worker failed: {err}");
            let store = app.state::<ConfigStore>();
            let accounts = app.state::<AccountsState>();
            let latest = store.current();
            ActionResult {
                state: build_state(&app, &store, &accounts, &latest),
                error: Some(ActionError::CloseFailed),
            }
        }
    }
}

#[tauri::command]
pub async fn remove_account(app: AppHandle, id: String, close_first: bool) -> ActionResult {
    let app_task = app.clone();
    match tauri::async_runtime::spawn_blocking(move || {
        let store = app_task.state::<ConfigStore>();
        let accounts = app_task.state::<AccountsState>();
        let log = app_task.state::<TimingsLog>();
        let in_antigravity = store.current().is_antigravity(&id);
        let exe = in_antigravity.then(antigravity::find).flatten();
        let error = execute_remove_account(
            &store,
            &accounts,
            &id,
            close_first,
            Some(&log),
            |dir, known| match &exe {
                Some(exe) => antigravity::is_running(exe, Some(dir)),
                None if in_antigravity => Ok(false),
                None => claude::is_profile_running_strict(Some(dir), known),
            },
            |dir, known| match &exe {
                Some(exe) => antigravity::close(exe, Some(dir)),
                None if in_antigravity => Ok(true),
                None => claude::close_profile(Some(dir), known),
            },
            |dir| {
                if in_antigravity {
                    antigravity::delete_profile_dir(dir, &user_profile()?)
                } else {
                    claude::delete_profile_dir(dir, &user_profile()?)
                }
            },
        );
        let latest = store.current();
        ActionResult {
            state: build_state(&app_task, &store, &accounts, &latest),
            error,
        }
    })
    .await
    {
        Ok(res) => res,
        Err(err) => {
            eprintln!("remove_account worker failed: {err}");
            let store = app.state::<ConfigStore>();
            let accounts = app.state::<AccountsState>();
            let latest = store.current();
            ActionResult {
                state: build_state(&app, &store, &accounts, &latest),
                error: Some(ActionError::CloseFailed),
            }
        }
    }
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

        let first = accounts.resolve_running(None, || Ok(vec!["work".to_string()]));
        assert_eq!(first, vec!["work"]);

        // Query error keeps the last good list instead of inventing closed accounts.
        let during_err = accounts.resolve_running(None, || {
            Err(ProcessQueryError::UnreadableCommandLine { pid: 42 })
        });
        assert_eq!(during_err, vec!["work"]);

        // A later clean empty result clears the running state.
        let closed = accounts.resolve_running(None, || Ok(Vec::new()));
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
            accounts.resolve_running(Some(&log), fail);
        }
        assert_eq!(log.read_text().lines().count(), 1);

        accounts.resolve_running(Some(&log), || Ok(Vec::new()));
        accounts.resolve_running(Some(&log), fail);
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

    #[test]
    fn close_account_closes_exact_profile_logs_id_outcome_time_only_and_handles_failures() {
        let dir = temp_dir("close-flow");
        let work_dir = r"C:\Users\SecretName\ClaudeProfiles\work";
        let cfg_json = serde_json::json!({
            "version": 1,
            "accounts": [
                { "id": "main", "label": "Secret Main", "profileDir": null },
                { "id": "work", "label": "Secret Work Label", "email": "secret@example.com", "profileDir": work_dir }
            ]
        });
        fs::write(dir.join("config.json"), cfg_json.to_string()).expect("write config");
        let store = ConfigStore::load(dir.clone()).expect("load");
        let cfg = store.current();
        let accounts = AccountsState::new(&cfg, store.photos_dir(), Instant::now());
        let log = TimingsLog::new(dir.join("sign-in-timings.log"));

        // Close extra account: passes Some(work_dir)
        let mut seen_dir: Option<Option<String>> = None;
        let err = execute_close_account(&accounts, &cfg, "work", Some(&log), |p, _| {
            seen_dir = Some(p.map(str::to_string));
            Ok(true)
        });
        assert_eq!(err, None);
        assert_eq!(seen_dir, Some(Some(work_dir.to_string())));

        // Close Main: passes None
        let mut seen_main: Option<Option<String>> = None;
        let err_main = execute_close_account(&accounts, &cfg, "main", Some(&log), |p, _| {
            seen_main = Some(p.map(str::to_string));
            Ok(true)
        });
        assert_eq!(err_main, None);
        assert_eq!(seen_main, Some(None));

        // Survivor -> CloseFailed
        let stuck = execute_close_account(&accounts, &cfg, "work", Some(&log), |_, _| Ok(false));
        assert_eq!(stuck, Some(ActionError::CloseFailed));

        // Unreadable process error -> CloseFailed
        let unreadable = execute_close_account(&accounts, &cfg, "work", Some(&log), |_, _| {
            Err(ProcessQueryError::UnreadableProcess { pid: 55 })
        });
        assert_eq!(unreadable, Some(ActionError::CloseFailed));

        let text = log.read_text();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines.len(),
            4,
            "expected 1 log line per close action: {text}"
        );
        assert!(lines[0].contains("  close account work: ok: ") && lines[0].ends_with(" ms"));
        assert!(lines[1].contains("  close account main: ok: ") && lines[1].ends_with(" ms"));
        assert!(lines[2].contains("  close account work: closeFailed: "));
        assert!(lines[3].contains("  close account work: closeFailed: "));
        for forbidden in [
            "Secret Work Label",
            "Secret Main",
            "SecretName",
            "secret@example.com",
            "ClaudeProfiles",
        ] {
            assert!(
                !text.contains(forbidden),
                "log must never contain {forbidden}: {text}"
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    fn state_with_signed_out_work(dir: &Path) -> (ConfigStore, AccountsState) {
        let cfg_json = serde_json::json!({
            "version": 1,
            "accounts": [
                { "id": "main", "label": null, "profileDir": null },
                { "id": "work", "label": "Work", "signedIn": false,
                  "profileDir": dir.join("ClaudeProfiles").join("work").to_string_lossy() }
            ]
        });
        fs::write(dir.join("config.json"), cfg_json.to_string()).expect("write config");
        let store = ConfigStore::load(dir.to_path_buf()).expect("load");
        let accounts = AccountsState::new(&store.current(), store.photos_dir(), Instant::now());
        accounts.cards_shown.store(true, Ordering::SeqCst);
        (store, accounts)
    }

    #[test]
    fn card_reads_wait_for_a_process_query_that_worked() {
        let dir = temp_dir("reads-wait-query");
        let (store, accounts) = state_with_signed_out_work(&dir);
        let cfg = store.current();

        // The list is empty because the query failed, not because nothing is open.
        let ids = accounts.resolve_running(None, || {
            Err(ProcessQueryError::UnreadableCommandLine { pid: 42 })
        });
        accounts.check_signed_in_if_ready(&cfg.accounts, &ids);
        assert!(!accounts.signed_in.started("work"));

        let ids = accounts.resolve_running(None, || Ok(Vec::new()));
        accounts.check_signed_in_if_ready(&cfg.accounts, &ids);
        assert!(accounts.signed_in.started("work"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_remove_starts_no_read_during_the_delete_and_keeps_the_card_state() {
        let dir = temp_dir("remove-no-read");
        let (store, accounts) = state_with_signed_out_work(&dir);
        let cfg = store.current();
        accounts.resolve_running(None, || Ok(Vec::new()));

        let mut started_during_delete = true;
        let err = execute_remove_account(
            &store,
            &accounts,
            "work",
            false,
            None,
            |_, _| Ok(false),
            |_, _| Ok(true),
            |_| {
                accounts.check_signed_in_if_ready(&cfg.accounts, &[]); // the window's poll
                started_during_delete = accounts.signed_in.started("work");
                Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
            },
        );
        assert_eq!(err, Some(ActionError::Folder));
        assert!(!started_during_delete);
        assert_eq!(
            accounts.card_checks(&cfg.accounts, &[]).signed_out,
            vec!["work"]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unfinished_self_check_counts_as_failed_after_the_wait() {
        let shared = Arc::new((
            Mutex::new(SelfCheckRuntime {
                claude_changed: false,
                last_check: None,
                running: true,
            }),
            Condvar::new(),
        ));
        let deps = LiveSignedInDeps {
            app: None,
            self_check: Arc::clone(&shared),
            self_check_wait: Duration::from_millis(20),
        };
        assert!(deps.check_failed());
        shared.0.lock().expect("lock").running = false;
        assert!(!deps.check_failed());
    }

    #[test]
    fn remove_account_enforces_order_recheck_main_guard_and_log_privacy() {
        let dir = temp_dir("remove-flow");
        let work_dir = r"C:\Users\SecretName\ClaudeProfiles\work";
        let home_dir = r"C:\Users\SecretName\ClaudeProfiles\home";
        let cfg_json = serde_json::json!({
            "version": 1,
            "accounts": [
                { "id": "main", "label": null, "profileDir": null },
                { "id": "work", "label": "Secret Work", "email": "secret@example.com", "profileDir": work_dir },
                { "id": "home", "label": "Secret Home", "profileDir": home_dir }
            ]
        });
        fs::write(dir.join("config.json"), cfg_json.to_string()).expect("write config");
        let store = ConfigStore::load(dir.clone()).expect("load");
        let accounts = AccountsState::new(&store.current(), store.photos_dir(), Instant::now());
        let log = TimingsLog::new(dir.join("sign-in-timings.log"));
        apply_set_photo(&store, &accounts, "work", Some(png_data_url(128)))
            .expect("save work photo");
        assert!(store.photos_dir().join("work.png").exists());

        // Main is never removed.
        let touched = std::cell::Cell::new(false);
        assert_eq!(
            execute_remove_account(
                &store,
                &accounts,
                "main",
                true,
                Some(&log),
                |_, _| {
                    touched.set(true);
                    Ok(false)
                },
                |_, _| {
                    touched.set(true);
                    Ok(true)
                },
                |_| {
                    touched.set(true);
                    Ok(())
                }
            ),
            None
        );
        assert!(!touched.get());
        assert_eq!(store.current().accounts.len(), 3);

        // Running without closeFirst -> Running; folder, photo and card stay.
        let mut deleted = false;
        let running_err = execute_remove_account(
            &store,
            &accounts,
            "work",
            false,
            Some(&log),
            |_, _| Ok(true),
            |_, _| Ok(true),
            |_| {
                deleted = true;
                Ok(())
            },
        );
        assert_eq!(running_err, Some(ActionError::Running));
        assert!(!deleted);
        assert!(store.photos_dir().join("work.png").exists());
        assert_eq!(store.current().accounts.len(), 3);

        // Process query error (unreadable claude.exe) -> CloseFailed; folder stays.
        let query_err = execute_remove_account(
            &store,
            &accounts,
            "work",
            false,
            Some(&log),
            |_, _| Err(ProcessQueryError::UnreadableProcess { pid: 99 }),
            |_, _| Ok(true),
            |_| {
                deleted = true;
                Ok(())
            },
        );
        assert_eq!(query_err, Some(ActionError::CloseFailed));
        assert!(!deleted);

        // Reopened right before delete (second is_running call returns true) -> refused, folder stays!
        let mut checks = 0usize;
        let reopened_err = execute_remove_account(
            &store,
            &accounts,
            "work",
            true,
            Some(&log),
            |_, _| {
                checks += 1;
                Ok(true) // both initial check and pre-delete re-check see it running
            },
            |_, _| Ok(true),
            |_| {
                deleted = true;
                Ok(())
            },
        );
        assert_eq!(
            checks, 2,
            "must re-check running state right before deleting"
        );
        assert_eq!(reopened_err, Some(ActionError::CloseFailed));
        assert!(!deleted);

        // Folder delete fails -> Folder error, photo and card stay intact!
        let folder_err = execute_remove_account(
            &store,
            &accounts,
            "work",
            false,
            Some(&log),
            |_, _| Ok(false),
            |_, _| Ok(true),
            |_| {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "locked",
                ))
            },
        );
        assert_eq!(folder_err, Some(ActionError::Folder));
        assert!(store.photos_dir().join("work.png").exists());
        assert!(accounts
            .photo_map_for(&store.current())
            .contains_key("work"));
        assert_eq!(store.current().accounts.len(), 3);

        // Close and remove succeeds: closes -> re-checks -> deletes folder -> deletes photo -> removes card.
        let steps = std::cell::RefCell::new(Vec::<&'static str>::new());
        let running_now = std::cell::Cell::new(true);
        let ok = execute_remove_account(
            &store,
            &accounts,
            "work",
            true,
            Some(&log),
            |d, _| {
                assert_eq!(d, work_dir);
                steps.borrow_mut().push("check");
                Ok(running_now.get())
            },
            |d, _| {
                assert_eq!(d, work_dir);
                steps.borrow_mut().push("close");
                running_now.set(false);
                Ok(true)
            },
            |d| {
                assert_eq!(d, work_dir);
                steps.borrow_mut().push("delete");
                Ok(())
            },
        );
        assert_eq!(ok, None);
        assert_eq!(*steps.borrow(), vec!["check", "close", "check", "delete"]);
        assert!(!store.photos_dir().join("work.png").exists());
        assert!(!accounts
            .photo_map_for(&store.current())
            .contains_key("work"));
        let remaining: Vec<String> = store.current().accounts.into_iter().map(|a| a.id).collect();
        assert_eq!(remaining, vec!["main", "home"]);

        let text = log.read_text();
        assert!(text.contains("  remove account work: running: "));
        assert!(text.contains("  remove account work: folder: "));
        assert!(text.contains("  remove account work: ok: "));
        for forbidden in [
            "Secret Work",
            "SecretName",
            "secret@example.com",
            "ClaudeProfiles",
        ] {
            assert!(
                !text.contains(forbidden),
                "log must never contain {forbidden}: {text}"
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn shared_action_lock_prevents_concurrent_open_close_and_remove() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::Barrier;

        let dir = temp_dir("shared-lock");
        let work_dir = r"C:\Users\John\ClaudeProfiles\work";
        let cfg_json = serde_json::json!({
            "version": 1,
            "accounts": [
                { "id": "main", "label": null, "profileDir": null },
                { "id": "work", "label": "Work", "profileDir": work_dir }
            ]
        });
        fs::write(dir.join("config.json"), cfg_json.to_string()).expect("write config");
        let store = Arc::new(ConfigStore::load(dir.clone()).expect("load"));
        let cfg = store.current();
        let accounts = Arc::new(AccountsState::new(&cfg, store.photos_dir(), Instant::now()));

        // While close_account is in flight, open_account and remove_account cannot run.
        let started = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let acc1 = Arc::clone(&accounts);
        let cfg1 = cfg.clone();
        let b_start = Arc::clone(&started);
        let b_rel = Arc::clone(&release);
        let t_close = std::thread::spawn(move || {
            execute_close_account(&acc1, &cfg1, "work", None, |_, _| {
                b_start.wait();
                b_rel.wait();
                Ok(true)
            })
        });

        started.wait();
        let open_calls = AtomicUsize::new(0);
        let remove_calls = AtomicUsize::new(0);
        let open_during_close = execute_open_account(
            &accounts,
            &cfg,
            "work",
            || {
                open_calls.fetch_add(1, Ordering::SeqCst);
                ClaudeLookup::NotInstalled
            },
            |_| Ok(()),
            |_, _| Ok(Some(1)),
            |_| true,
        );
        let remove_during_close = execute_remove_account(
            &store,
            &accounts,
            "work",
            true,
            None,
            |_, _| {
                remove_calls.fetch_add(1, Ordering::SeqCst);
                Ok(false)
            },
            |_, _| Ok(true),
            |_| {
                remove_calls.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        );
        release.wait();

        assert_eq!(t_close.join().unwrap(), None);
        assert_eq!(open_during_close.error, None);
        assert!(!open_during_close.should_exit);
        assert_eq!(remove_during_close, None);
        assert_eq!(open_calls.load(Ordering::SeqCst), 0);
        assert_eq!(remove_calls.load(Ordering::SeqCst), 0);

        // Lock is released once close finishes: a follow-up remove now runs normally.
        let after_close = execute_remove_account(
            &store,
            &accounts,
            "work",
            false,
            None,
            |_, _| {
                remove_calls.fetch_add(1, Ordering::SeqCst);
                Ok(true)
            },
            |_, _| Ok(true),
            |_| Ok(()),
        );
        assert_eq!(after_close, Some(ActionError::Running));
        assert_eq!(remove_calls.load(Ordering::SeqCst), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unfinished_sign_in_refuses_open_close_and_remove_before_they_touch_anything() {
        let dir = temp_dir("sign-in-pending");
        let cfg_json = serde_json::json!({
            "version": 1,
            "accounts": [
                { "id": "main", "label": null, "profileDir": null },
                { "id": "work", "label": "Work", "profileDir": r"C:\Users\John\ClaudeProfiles\work" }
            ]
        });
        fs::write(dir.join("config.json"), cfg_json.to_string()).expect("write config");
        let store = ConfigStore::load(dir.clone()).expect("load");
        let cfg = store.current();
        let mut accounts = AccountsState::new(&cfg, store.photos_dir(), Instant::now());
        accounts.sign_in_refuses = |action, account| match action {
            Action::Open | Action::Close => store::is_main(account),
            Action::Remove => account.id == "work",
        };

        let opened = execute_open_account(
            &accounts,
            &cfg,
            "main",
            || panic!("looked for Claude"),
            |_| panic!("created a folder"),
            |_, _| panic!("opened Claude"),
            |_| panic!("showed a window"),
        );
        assert_eq!(opened.error, Some(ActionError::Pending));
        assert!(!opened.should_exit);
        let closed = execute_close_account(&accounts, &cfg, "main", None, |_, _| {
            panic!("closed Claude")
        });
        assert_eq!(closed, Some(ActionError::Pending));
        let removed = execute_remove_account(
            &store,
            &accounts,
            "work",
            true,
            None,
            |_, _| panic!("looked at the processes"),
            |_, _| panic!("closed Claude"),
            |_| panic!("deleted the folder"),
        );
        assert_eq!(removed, Some(ActionError::Pending));
        assert_eq!(store.current().accounts.len(), 2);

        let other = execute_close_account(&accounts, &cfg, "work", None, |_, _| Ok(true));
        assert_eq!(other, None);
        // Antigravity's first account has no folder of its own either, and is not the Main of that sign-in.
        let first = cfg.antigravity[0].id.as_str();
        let other = execute_close_account(&accounts, &cfg, first, None, |_, _| Ok(true));
        assert_eq!(other, None);
        let _ = fs::remove_dir_all(&dir);
    }
}
