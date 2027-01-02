// Sign-in flow tests on temporary folders with simulated processes, clock, disk space and launches.
// Ports all non-folder tests from test/signInFlow.test.ts, 1.0.6 lessons 1-6, and F15 T2/T6/T7/T11/T15/T17.
// Never opens or closes real Claude Desktop and never touches real launcher folders.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::disk::Disk;
use super::flow::{DefaultWindows, FlowSystem, FlowTimings, SignInFlow};
use super::marker::{self, Marker, MarkerRead, Paths, State};
use super::{
    blocks_update, can_continue, ensure_poller_with, moved_by_1_0_x, on_window_ready_with,
    recover_at_startup_with, recover_pending, refuses, refuses_now, refuses_with_live,
    resume_continued_with, run_start_sign_in_with, set_aside_folders, sign_in_enabled, Action,
    LiveSignInSlot, RecoveryChoice, StartupOutcome, WindowGate, ACTIVE_LIVE_SIGN_IN,
    SIGN_IN_ENABLED,
};
use crate::accounts::{
    execute_close_account, execute_open_account, execute_remove_account, AccountsState, OpenOutcome,
};
use crate::api::{Account, ActionError, MarkerAccount, SignInStatus, SignInTarget, StartStep};
use crate::claude::lookup::ClaudeSource;
use crate::claude::profile::{DefaultProfile, STASH_SUFFIX};
use crate::claude::{ClaudeLookup, SelectedProcess};
use crate::log::TimingsLog;
use crate::store::{self, CachedClaude, ConfigStore};

static FLOW_SEQ: AtomicU64 = AtomicU64::new(0);

type OpenAgainFn = Arc<dyn Fn() + Send + Sync>;
type IsStaleFn = Arc<dyn Fn() -> bool + Send + Sync>;
type SleepHook = Arc<dyn Fn(Duration, Duration) + Send + Sync>;
type FocusHook = Arc<dyn Fn(OpenAgainFn, IsStaleFn) + Send + Sync>;
type LaunchHook = Box<dyn Fn() -> Result<(), String> + Send + Sync>;
type KillHook = Box<dyn Fn(Option<&[u32]>) -> Result<(), String> + Send + Sync>;
type GracefulHook = Box<dyn Fn(&[u32]) + Send + Sync>;
type ListPidsHook = Box<dyn Fn() -> Result<Vec<u32>, String> + Send + Sync>;
type InUseHook = Box<dyn Fn(bool, &[&str]) -> Result<bool, String> + Send + Sync>;
type StatusHook = Arc<dyn Fn(&SignInStatus) + Send + Sync>;
type NowHook = Arc<dyn Fn() + Send + Sync>;

struct TempRoot(PathBuf);

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct FakeState {
    pids: Vec<u32>,
    visible: bool,
    other_pids: Vec<u32>,
    inside_pids: Vec<u32>,
    kill_works: bool,
    graceful_works: bool,
    /// What Claude leaves running when it closes by itself.
    helpers: Vec<SelectedProcess>,
    launches: usize,
    calls: Vec<String>,
    sleeps: Vec<Duration>,
    statuses: Vec<SignInStatus>,
    logs: Vec<String>,
    clock: Duration,
    fail_list_pids: Option<String>,
    fail_list_pids_once: usize,
    fail_launch: bool,
    fail_save: bool,
    has_window_wait: bool,
    fail_spawn_window_wait: bool,
    sleep_hook: Option<SleepHook>,
    focus_hook: Option<FocusHook>,
    launch_hook: Option<LaunchHook>,
    kill_hook: Option<KillHook>,
    graceful_hook: Option<GracefulHook>,
    list_pids_hook: Option<ListPidsHook>,
    in_use_hook: Option<InUseHook>,
    status_hook: Option<StatusHook>,
    now_hook: Option<NowHook>,
}

impl Default for FakeState {
    fn default() -> Self {
        Self {
            pids: vec![11],
            visible: true,
            other_pids: vec![44],
            inside_pids: Vec::new(),
            kill_works: true,
            graceful_works: false,
            helpers: Vec::new(),
            launches: 0,
            calls: Vec::new(),
            sleeps: Vec::new(),
            statuses: Vec::new(),
            logs: Vec::new(),
            clock: Duration::ZERO,
            fail_list_pids: None,
            fail_list_pids_once: 0,
            fail_launch: false,
            fail_save: false,
            has_window_wait: false,
            fail_spawn_window_wait: false,
            sleep_hook: None,
            focus_hook: None,
            launch_hook: None,
            kill_hook: None,
            graceful_hook: None,
            list_pids_hook: None,
            in_use_hook: None,
            status_hook: None,
            now_hook: None,
        }
    }
}

struct FakeSys {
    _root_guard: Arc<TempRoot>,
    root: PathBuf,
    paths: Paths,
    slot: PathBuf,
    card: PathBuf,
    disk: Disk,
    config: ConfigStore,
    state: Arc<Mutex<FakeState>>,
    /// Keeps any test-spawned status notifications waitable.
    cv: Arc<Condvar>,
}

impl FakeSys {
    fn new(name: &str, opts: WorldOpts) -> Self {
        let seq = FLOW_SEQ.fetch_add(1, Ordering::Relaxed);
        let base = fs::canonicalize(std::env::temp_dir()).unwrap();
        let base = base.to_string_lossy().replacen(r"\\?\", "", 1);
        let root =
            PathBuf::from(base).join(format!("launcher-flow-{name}-{}-{seq}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let local = root.join("Local");
        let user = root.join("User");
        let slot = local.join("Claude-Data").join("claude_x");
        fs::create_dir_all(&user).unwrap();
        if !opts.no_default_profile {
            fs::create_dir_all(slot.join("Network")).unwrap();
            fs::write(slot.join("main.txt"), "MAIN").unwrap();
            fs::write(slot.join("Network").join("Cookies"), "main sessionKey").unwrap();
        } else {
            fs::create_dir_all(slot.parent().unwrap()).unwrap();
        }
        let card = user.join("ClaudeProfiles").join("work");
        let config = ConfigStore::load(root.join("Config")).unwrap();
        let mut disk = Disk::new();
        disk.retry_for = Duration::ZERO;
        *disk.faults.free_bytes.borrow_mut() = Some(Ok(opts.free_bytes));

        let st = FakeState {
            pids: if opts.main_running { vec![11] } else { vec![] },
            visible: opts.visible,
            kill_works: opts.kill_works,
            graceful_works: opts.graceful_works,
            ..FakeState::default()
        };

        Self {
            _root_guard: Arc::new(TempRoot(root.clone())),
            root,
            paths: Paths {
                local_appdata: local.to_string_lossy().into_owned(),
                user_profile: user.to_string_lossy().into_owned(),
            },
            slot,
            card,
            disk,
            config,
            state: Arc::new(Mutex::new(st)),
            cv: Arc::new(Condvar::new()),
        }
    }

    fn slot_str(&self) -> String {
        self.slot.to_string_lossy().into_owned()
    }

    fn stash(&self) -> PathBuf {
        PathBuf::from(self.paths.stash_for(&self.slot_str()))
    }

    fn stash_v1(&self) -> PathBuf {
        PathBuf::from(format!("{}{STASH_SUFFIX}", self.slot_str()))
    }

    fn account(&self, is_new: bool) -> MarkerAccount {
        MarkerAccount {
            id: "work".into(),
            label: "Work".into(),
            profile_dir: self.card.to_string_lossy().into_owned(),
            is_new,
            email: Some("johndoe@email.com".into()),
            real_name: None,
        }
    }

    fn cookie_file(&self) -> PathBuf {
        self.slot.join("Network").join("Cookies")
    }

    fn config_file(&self) -> PathBuf {
        self.slot.join("config.json")
    }

    fn blank_claude(&self) {
        fs::create_dir_all(self.slot.join("Network")).unwrap();
    }

    fn write_keys(&self) {
        fs::create_dir_all(&self.slot).unwrap();
        fs::write(
            self.config_file(),
            r#"{"locale":"en","oauth:tokenCacheV2":"encrypted"}"#,
        )
        .unwrap();
    }

    fn statuses(&self) -> Vec<SignInStatus> {
        self.state.lock().unwrap().statuses.clone()
    }

    fn last_status(&self) -> Option<SignInStatus> {
        self.state.lock().unwrap().statuses.last().cloned()
    }

    fn calls(&self) -> Vec<String> {
        self.state.lock().unwrap().calls.clone()
    }

    fn logs(&self) -> Vec<String> {
        self.state.lock().unwrap().logs.clone()
    }

    fn launches(&self) -> usize {
        self.state.lock().unwrap().launches
    }

    fn pids(&self) -> Vec<u32> {
        self.state.lock().unwrap().pids.clone()
    }

    fn sleeps(&self) -> Vec<Duration> {
        self.state.lock().unwrap().sleeps.clone()
    }

    fn checking_seconds(&self) -> Vec<u32> {
        self.statuses()
            .into_iter()
            .filter_map(|s| match s {
                SignInStatus::Checking { seconds_left } => Some(seconds_left),
                _ => None,
            })
            .collect()
    }

    fn phases(&self) -> Vec<String> {
        self.statuses()
            .into_iter()
            .map(|s| match s {
                SignInStatus::Starting {
                    step: StartStep::Closing,
                } => "starting:closing".into(),
                SignInStatus::Starting {
                    step: StartStep::Preparing,
                } => "starting:preparing".into(),
                SignInStatus::Starting {
                    step: StartStep::Opening,
                } => "starting:opening".into(),
                SignInStatus::Waiting => "waiting".into(),
                SignInStatus::Saving => "saving".into(),
                SignInStatus::Checking { .. } => "checking".into(),
                SignInStatus::NotFound => "notFound".into(),
                SignInStatus::Done { .. } => "done".into(),
                SignInStatus::NotSaved => "notSaved".into(),
                SignInStatus::Cancelled => "cancelled".into(),
                SignInStatus::Failed { .. } => "failed".into(),
            })
            .collect()
    }
}

impl FlowSystem for FakeSys {
    fn paths(&self) -> &Paths {
        &self.paths
    }

    fn disk(&self) -> &Disk {
        &self.disk
    }

    fn list_default_pids(&self) -> Result<Vec<u32>, String> {
        let hook = {
            let mut g = self.state.lock().unwrap();
            if g.fail_list_pids_once > 0 {
                g.fail_list_pids_once -= 1;
                return Err("transient process query failure".into());
            }
            if let Some(err) = g.fail_list_pids.clone() {
                return Err(err);
            }
            match g.list_pids_hook.take() {
                Some(h) => h,
                None => return Ok(g.pids.clone()),
            }
        };
        let res = hook();
        self.state.lock().unwrap().list_pids_hook = Some(hook);
        res
    }

    fn list_default_windows(&self) -> Result<DefaultWindows, String> {
        let pids = self.list_default_pids()?;
        let visible = self.state.lock().unwrap().visible;
        Ok(DefaultWindows { pids, visible })
    }

    fn close_gracefully(&self, pids: &[u32]) {
        let hook = {
            let mut g = self.state.lock().unwrap();
            let list = pids
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",");
            g.calls.push(format!("graceful:{list}"));
            if let Some(h) = g.graceful_hook.take() {
                Some(h)
            } else {
                if g.graceful_works {
                    g.pids.clear();
                }
                None
            }
        };
        if let Some(h) = hook {
            h(pids);
            self.state.lock().unwrap().graceful_hook = Some(h);
        }
    }

    fn helpers(&self, _pids: &[u32]) -> Vec<SelectedProcess> {
        self.state.lock().unwrap().helpers.clone()
    }

    fn end_helpers(&self, helpers: &[SelectedProcess]) -> usize {
        if !helpers.is_empty() {
            let mut g = self.state.lock().unwrap();
            g.calls.push(format!("helpers:{}", helpers.len()));
            // They hold the Main folder until they are ended.
            g.helpers.clear();
        }
        helpers.len()
    }

    fn kill_default(&self, only_main_pids: Option<&[u32]>) -> Result<(), String> {
        let hook = {
            let mut g = self.state.lock().unwrap();
            let targets = only_main_pids
                .map(|p| p.to_vec())
                .unwrap_or_else(|| g.pids.clone());
            let list = targets
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",");
            g.calls.push(format!("kill:{list}"));
            if let Some(h) = g.kill_hook.take() {
                Some(h)
            } else {
                if g.kill_works {
                    if let Some(allowed) = only_main_pids {
                        g.pids.retain(|pid| !allowed.contains(pid));
                    } else {
                        g.pids.clear();
                    }
                }
                None
            }
        };
        if let Some(h) = hook {
            let res = h(only_main_pids);
            self.state.lock().unwrap().kill_hook = Some(h);
            return res;
        }
        Ok(())
    }

    fn is_alive(&self, pid: u32) -> bool {
        let g = self.state.lock().unwrap();
        g.pids.contains(&pid) || g.other_pids.contains(&pid)
    }

    fn in_use(&self, main: bool, dirs: &[&str]) -> Result<bool, String> {
        let hook = {
            let mut g = self.state.lock().unwrap();
            if let Some(h) = g.in_use_hook.take() {
                Some(h)
            } else {
                if main && !g.pids.is_empty() {
                    return Ok(true);
                }
                return Ok(!g.inside_pids.is_empty());
            }
        };
        if let Some(h) = hook {
            let res = h(main, dirs);
            self.state.lock().unwrap().in_use_hook = Some(h);
            return res;
        }
        Ok(false)
    }

    fn launch_default(&self) -> Result<(), String> {
        let hook = {
            let mut g = self.state.lock().unwrap();
            if let Some(h) = g.launch_hook.take() {
                Some(h)
            } else if g.fail_launch {
                return Err("spawn failed".into());
            } else {
                g.launches += 1;
                g.pids = vec![22];
                None
            }
        };
        if let Some(h) = hook {
            let res = h();
            self.state.lock().unwrap().launch_hook = Some(h);
            return res;
        }
        Ok(())
    }

    fn has_window_wait(&self) -> bool {
        self.state.lock().unwrap().has_window_wait
    }

    fn spawn_window_wait(&self, task: Box<dyn FnOnce() + Send + 'static>) -> io::Result<()> {
        if self.state.lock().unwrap().fail_spawn_window_wait {
            return Err(io::Error::other("simulated thread spawn failure"));
        }
        std::thread::Builder::new()
            .name("sign-in-window-wait-test".to_string())
            .spawn(task)
            .map(|_| ())
    }

    fn focus_default(
        &self,
        open_again: Arc<dyn Fn() + Send + Sync>,
        is_stale: Arc<dyn Fn() -> bool + Send + Sync>,
    ) {
        let hook = self.state.lock().unwrap().focus_hook.clone();
        if let Some(h) = hook {
            h(open_again, is_stale);
        }
    }

    fn save_card(&self, account: &MarkerAccount) -> Result<(), String> {
        if self.state.lock().unwrap().fail_save {
            return Err("config write failed".into());
        }
        self.config
            .update(|c| store::after_sign_in(c, account))
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn on_status(&self, status: SignInStatus) {
        let hook = {
            let mut g = self.state.lock().unwrap();
            g.statuses.push(status.clone());
            self.cv.notify_all();
            g.status_hook.clone()
        };
        if let Some(h) = hook {
            h(&status);
        }
    }

    fn log(&self, line: String) {
        let mut g = self.state.lock().unwrap();
        g.logs.push(line);
        self.cv.notify_all();
    }

    fn sleep(&self, dur: Duration) {
        let (now, hook) = {
            let mut g = self.state.lock().unwrap();
            g.sleeps.push(dur);
            g.clock += dur;
            (g.clock, g.sleep_hook.clone())
        };
        if let Some(h) = hook {
            h(dur, now);
        }
    }

    fn now(&self) -> Duration {
        let (clock, hook) = {
            let g = self.state.lock().unwrap();
            (g.clock, g.now_hook.clone())
        };
        if let Some(h) = hook {
            h();
        }
        clock
    }
}

#[derive(Clone, Copy)]
struct WorldOpts {
    main_running: bool,
    visible: bool,
    no_default_profile: bool,
    kill_works: bool,
    graceful_works: bool,
    free_bytes: u64,
    timings: FlowTimings,
}

impl Default for WorldOpts {
    fn default() -> Self {
        Self {
            main_running: true,
            visible: true,
            no_default_profile: false,
            kill_works: true,
            graceful_works: false,
            free_bytes: 1_000_000_000_000,
            timings: FlowTimings {
                min_free_bytes: 0,
                check: Duration::ZERO,
                ..FlowTimings::default()
            },
        }
    }
}

fn make_flow(name: &str, opts: WorldOpts) -> Arc<SignInFlow<FakeSys>> {
    SignInFlow::new(FakeSys::new(name, opts), opts.timings)
}

fn sign_in_in_claude(flow: &Arc<SignInFlow<FakeSys>>, with_cookie: bool) {
    flow.sys.blank_claude();
    fs::write(flow.sys.cookie_file(), "startup").unwrap();
    fs::write(flow.sys.config_file(), r#"{"locale":"en"}"#).unwrap();
    flow.poll(); // blank profile: no account keys yet
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::Waiting));
    if with_cookie {
        fs::write(flow.sys.cookie_file(), "startup claude.ai sessionKey new").unwrap();
    }
    flow.sys.write_keys();
    flow.poll();
}

fn write_marker_file(flow: &SignInFlow<FakeSys>, marker: &Marker) {
    let file = flow.sys.paths.marker_file();
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, serde_json::to_string_pretty(marker).unwrap()).unwrap();
}

fn seed_existing_card(flow: &SignInFlow<FakeSys>, content: &str) {
    fs::create_dir_all(flow.sys.card.join("Network")).unwrap();
    fs::write(flow.sys.card.join("Network").join("Cookies"), content).unwrap();
}

#[cfg(target_os = "windows")]
fn junction(link: &Path, target: &Path) {
    let out = std::process::Command::new("cmd")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

#[cfg(target_os = "windows")]
fn disconnect(dir: &Path) -> PathBuf {
    let away = PathBuf::from(format!("{}-away", dir.display()));
    let gone = PathBuf::from(format!("{}-gone", dir.display()));
    fs::rename(dir, &away).unwrap();
    fs::create_dir(&gone).unwrap();
    junction(dir, &gone);
    fs::remove_dir(&gone).unwrap();
    away
}

#[cfg(target_os = "windows")]
fn reconnect(dir: &Path, away: &Path) {
    fs::remove_dir(dir).unwrap();
    fs::rename(away, dir).unwrap();
}

// ---------- Gate check for step 7A ----------

#[test]
fn sign_in_command_stays_disabled_in_step_7a() {
    const {
        assert!(
            !SIGN_IN_ENABLED,
            "sign-in stays disabled for users during step 7A (enabled in 7B)"
        );
    }
}

// ---------- Visibility and reopen of Main Claude ----------

#[test]
fn main_claude_running_hidden_is_closed_but_not_reopened_after_sign_in() {
    let flow = make_flow(
        "hidden",
        WorldOpts {
            visible: false,
            ..WorldOpts::default()
        },
    );
    let account = flow.sys.account(true);
    assert_eq!(flow.start(&flow.sys.slot_str(), account.clone()), Ok(()));
    assert!(!flow.sys.pids().contains(&11), "still closed for sign-in");
    sign_in_in_claude(&flow, true);
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::Done { account }));
    assert_eq!(flow.sys.launches(), 1, "only sign-in Claude was opened");
    assert!(flow
        .sys
        .logs()
        .iter()
        .any(|l| l.contains("start: main Claude: running hidden")));
}

#[test]
fn main_claude_with_visible_window_is_reopened_after_done_and_after_cancel() {
    for cancel in [false, true] {
        let flow = make_flow("visible-reopen", WorldOpts::default());
        let account = flow.sys.account(true);
        assert_eq!(flow.start(&flow.sys.slot_str(), account), Ok(()));
        if cancel {
            flow.cancel();
        } else {
            sign_in_in_claude(&flow, true);
        }
        assert_eq!(
            flow.sys.launches(),
            2,
            "reopened when visible (cancel={cancel})"
        );
    }
}

// ---------- Happy paths: Add account, Sign in again, no Main before, Cancel ----------

#[test]
fn success_moves_session_restores_main_saves_card_and_reopens_main() {
    let flow = make_flow("success", WorldOpts::default());
    let account = flow.sys.account(true);
    assert_eq!(flow.start(&flow.sys.slot_str(), account.clone()), Ok(()));
    assert!(!flow.sys.pids().contains(&11));
    assert!(flow.sys.paths.marker_file().exists());
    assert_eq!(
        fs::read_to_string(flow.sys.stash().join("main.txt")).unwrap(),
        "MAIN"
    );
    assert!(!flow.sys.slot.exists(), "stashed by rename");
    assert_eq!(flow.sys.launches(), 1);

    sign_in_in_claude(&flow, true);
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::Done { account }));
    assert!(
        fs::read_to_string(flow.sys.card.join("Network").join("Cookies"))
            .unwrap()
            .contains("sessionKey new")
    );
    assert_eq!(
        fs::read_to_string(flow.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
    assert!(!flow.sys.slot.join("config.json").exists());
    assert!(!flow.sys.stash().exists());
    assert!(!flow.sys.paths.marker_file().exists());
    assert_eq!(flow.sys.launches(), 2);
    assert!(!flow.is_active());
    assert!(flow
        .sys
        .config
        .current()
        .accounts
        .iter()
        .any(|a| a.id == "work" && a.signed_in == Some(true)));
}

#[test]
fn sign_in_again_replaces_existing_folder_and_does_not_reopen_closed_main() {
    let flow = make_flow(
        "existing",
        WorldOpts {
            main_running: false,
            ..WorldOpts::default()
        },
    );
    fs::create_dir_all(&flow.sys.card).unwrap();
    fs::write(flow.sys.card.join("old.txt"), "welcome screen").unwrap();
    let account = flow.sys.account(false);
    assert_eq!(flow.start(&flow.sys.slot_str(), account), Ok(()));
    sign_in_in_claude(&flow, true);
    assert!(matches!(
        flow.sys.last_status(),
        Some(SignInStatus::Done { .. })
    ));
    assert!(!flow.sys.card.join("old.txt").exists());
    assert!(flow.sys.card.join("config.json").exists());
    assert_eq!(
        fs::read_to_string(flow.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
    assert_eq!(flow.sys.launches(), 1);
}

#[test]
fn no_default_profile_before_succeeds_without_leaving_slot() {
    let flow = make_flow(
        "no-main",
        WorldOpts {
            no_default_profile: true,
            ..WorldOpts::default()
        },
    );
    let account = flow.sys.account(true);
    assert_eq!(flow.start(&flow.sys.slot_str(), account), Ok(()));
    sign_in_in_claude(&flow, true);
    assert!(matches!(
        flow.sys.last_status(),
        Some(SignInStatus::Done { .. })
    ));
    assert!(!flow.sys.slot.exists());
    assert!(flow.sys.card.join("config.json").exists());
}

#[test]
fn cancel_deletes_throwaway_renames_stash_back_and_leaves_no_card_folder() {
    let flow = make_flow("cancel", WorldOpts::default());
    let account = flow.sys.account(true);
    assert_eq!(flow.start(&flow.sys.slot_str(), account), Ok(()));
    fs::create_dir_all(&flow.sys.slot).unwrap();
    fs::write(flow.sys.slot.join("fresh.txt"), "x").unwrap();

    flow.cancel();
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::Cancelled));
    assert_eq!(
        fs::read_to_string(flow.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
    assert!(!flow.sys.slot.join("fresh.txt").exists());
    assert!(!flow.sys.stash().exists());
    assert!(!flow.sys.paths.marker_file().exists());
    assert!(!flow.sys.card.exists());
    assert_eq!(flow.sys.launches(), 2);
}

// ---------- "I've signed in" (confirm) countdown and races ----------

#[test]
fn confirm_with_session_already_saved_finishes_at_once_without_countdown() {
    let mut opts = WorldOpts::default();
    opts.timings.check = Duration::from_secs(15);
    let flow = make_flow("confirm-now", opts);
    let account = flow.sys.account(true);
    assert_eq!(flow.start(&flow.sys.slot_str(), account.clone()), Ok(()));
    flow.sys.blank_claude();
    fs::write(flow.sys.cookie_file(), "claude.ai sessionKey").unwrap();

    flow.confirm();
    assert!(flow.sys.checking_seconds().is_empty());
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::Done { account }));
}

#[test]
fn confirm_without_sign_in_counts_down_15_to_1_then_not_found_and_stays_read_only() {
    let mut opts = WorldOpts::default();
    opts.timings.check = Duration::from_secs(15);
    let flow = make_flow("confirm-countdown", opts);
    let account = flow.sys.account(true);
    assert_eq!(flow.start(&flow.sys.slot_str(), account), Ok(()));
    flow.sys.state.lock().unwrap().clock = Duration::ZERO;
    flow.sys.blank_claude();
    fs::write(flow.sys.slot.join("fresh.txt"), "blank Claude").unwrap();

    flow.confirm();
    assert_eq!(
        flow.sys.checking_seconds(),
        vec![15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1]
    );
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::NotFound));
    assert!(flow.is_active());
    assert_eq!(
        fs::read_to_string(flow.sys.slot.join("fresh.txt")).unwrap(),
        "blank Claude"
    );
    assert_eq!(
        fs::read_to_string(flow.sys.stash().join("main.txt")).unwrap(),
        "MAIN"
    );
    assert!(flow.sys.paths.marker_file().exists());
    assert!(!flow.sys.card.exists());
    assert_eq!(flow.sys.pids(), vec![22]);
    assert_eq!(flow.sys.launches(), 1);

    // Pressing again after signing in finishes.
    fs::write(flow.sys.cookie_file(), "claude.ai sessionKey").unwrap();
    flow.confirm();
    assert!(matches!(
        flow.sys.last_status(),
        Some(SignInStatus::Done { .. })
    ));
}

#[test]
fn confirm_finishes_mid_countdown_when_session_is_saved() {
    let mut opts = WorldOpts::default();
    opts.timings.check = Duration::from_secs(15);
    let flow = make_flow("confirm-mid", opts);
    let account = flow.sys.account(true);
    assert_eq!(flow.start(&flow.sys.slot_str(), account.clone()), Ok(()));
    flow.sys.blank_claude();
    let cookie = flow.sys.cookie_file();
    {
        let mut g = flow.sys.state.lock().unwrap();
        g.clock = Duration::ZERO;
        g.sleep_hook = Some(Arc::new(move |_dur, now| {
            if now == Duration::from_secs(4) {
                fs::write(&cookie, "claude.ai sessionKey").unwrap();
            }
        }));
    }

    flow.confirm();
    assert_eq!(flow.sys.checking_seconds(), vec![15, 14, 13, 12]);
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::Done { account }));
}

#[test]
fn confirm_cancelled_during_countdown_cancels_without_emitting_not_found() {
    let mut opts = WorldOpts::default();
    opts.timings.check = Duration::from_secs(15);
    let flow = make_flow("confirm-cancel", opts);
    let account = flow.sys.account(true);
    assert_eq!(flow.start(&flow.sys.slot_str(), account), Ok(()));
    flow.sys.blank_claude();

    let cancel_flow = Arc::clone(&flow);
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancelled_flag = Arc::clone(&cancelled);
    {
        let mut g = flow.sys.state.lock().unwrap();
        g.clock = Duration::ZERO;
        g.sleep_hook = Some(Arc::new(move |_dur, now| {
            if now == Duration::from_secs(2) && !cancelled_flag.swap(true, Ordering::SeqCst) {
                cancel_flow.cancel();
            }
        }));
    }

    flow.confirm();
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::Cancelled));
    assert!(!flow
        .sys
        .statuses()
        .iter()
        .any(|s| matches!(s, SignInStatus::NotFound)));
    assert_eq!(
        fs::read_to_string(flow.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
    assert!(!flow.sys.paths.marker_file().exists());
}

// F15 T6: Cancel while finishing is ignored; cancel_and_wait_for_close waits until finish settles.
#[test]
fn f15_t6_cancel_while_finishing_is_ignored_and_window_close_waits_for_finish() {
    let flow = make_flow("t6-saving", WorldOpts::default());
    let account = flow.sys.account(true);
    assert_eq!(flow.start(&flow.sys.slot_str(), account.clone()), Ok(()));
    flow.sys.blank_claude();
    fs::write(flow.sys.cookie_file(), "claude.ai sessionKey committed").unwrap();
    flow.sys.write_keys();

    let in_kill = Arc::new((Mutex::new(false), Condvar::new()));
    let release_kill = Arc::new((Mutex::new(false), Condvar::new()));
    let in_kill_c = Arc::clone(&in_kill);
    let release_c = Arc::clone(&release_kill);
    let state_ref = Arc::clone(&flow.sys.state);
    flow.sys.state.lock().unwrap().kill_hook = Some(Box::new(move |_| {
        {
            let (m, cv) = &*in_kill_c;
            *m.lock().unwrap() = true;
            cv.notify_all();
        }
        let (m, cv) = &*release_c;
        let mut g = m.lock().unwrap();
        while !*g {
            g = cv.wait(g).unwrap();
        }
        state_ref.lock().unwrap().pids.clear();
        Ok(())
    }));

    let f_poll = Arc::clone(&flow);
    let finishing = std::thread::spawn(move || f_poll.poll());

    // Wait until finish actually enters force-end (Saving phase).
    {
        let (m, cv) = &*in_kill;
        let mut g = m.lock().unwrap();
        while !*g {
            g = cv.wait(g).unwrap();
        }
    }
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::Saving));

    // Plain Cancel button during Saving returns immediately and does nothing.
    flow.cancel();
    assert!(flow.is_active());

    // Window-close settlement (T6) MUST block until finish settles.
    let close_done = Arc::new(AtomicBool::new(false));
    let close_done_c = Arc::clone(&close_done);
    let f_close = Arc::clone(&flow);
    let closing = std::thread::spawn(move || {
        f_close.cancel_and_wait_for_close();
        close_done_c.store(true, Ordering::SeqCst);
    });
    std::thread::sleep(Duration::from_millis(30));
    assert!(
        !close_done.load(Ordering::SeqCst),
        "window close must wait while finish is saving"
    );

    // Release finish; both finish and window close settle cleanly with Done and Main back in slot.
    {
        let (m, cv) = &*release_kill;
        *m.lock().unwrap() = true;
        cv.notify_all();
    }
    finishing.join().unwrap();
    closing.join().unwrap();
    assert!(close_done.load(Ordering::SeqCst));
    assert_eq!(
        fs::read_to_string(flow.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
    assert!(!flow.sys.card.join("main.txt").exists());
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::Done { account }));
    assert!(!flow
        .sys
        .statuses()
        .iter()
        .any(|s| matches!(s, SignInStatus::Cancelled)));
}

#[test]
fn confirm_never_shows_countdown_again_once_automatic_detection_starts_finishing() {
    let mut opts = WorldOpts::default();
    opts.timings.check = Duration::from_secs(15);
    let flow = make_flow("confirm-race", opts);
    let account = flow.sys.account(true);
    assert_eq!(flow.start(&flow.sys.slot_str(), account), Ok(()));
    flow.sys.blank_claude();
    fs::write(flow.sys.cookie_file(), "startup").unwrap();

    // When confirm sleeps once, automatic detection triggers and finishes.
    let f_poll = Arc::clone(&flow);
    let fired = Arc::new(AtomicBool::new(false));
    flow.sys.state.lock().unwrap().sleep_hook = Some(Arc::new(move |dur, _| {
        if dur == Duration::from_millis(500) && !fired.swap(true, Ordering::SeqCst) {
            fs::write(f_poll.sys.cookie_file(), "claude.ai sessionKey").unwrap();
            f_poll.sys.write_keys();
            f_poll.poll();
        }
    }));

    flow.confirm();
    let statuses = flow.sys.statuses();
    let saving_idx = statuses
        .iter()
        .position(|s| matches!(s, SignInStatus::Saving))
        .expect("saving reached");
    assert!(
        !statuses[saving_idx..]
            .iter()
            .any(|s| matches!(s, SignInStatus::Checking { .. } | SignInStatus::NotFound)),
        "no checking or notFound after saving: {statuses:?}"
    );
}

// ---------- Start prechecks & aborts (1.0.6 lessons 1, 2, 3) ----------

#[test]
fn abort_default_claude_does_not_close_stops_within_10s_and_touches_nothing() {
    let flow = make_flow(
        "no-close",
        WorldOpts {
            kill_works: false,
            ..WorldOpts::default()
        },
    );
    let account = flow.sys.account(true);
    assert_eq!(
        flow.start(&flow.sys.slot_str(), account),
        Err(ActionError::DefaultRunning)
    );
    let waited: Duration = flow.sys.sleeps().into_iter().sum();
    assert!(waited <= Duration::from_secs(10), "waited {waited:?}");
    assert_eq!(flow.sys.phases(), vec!["starting:closing"]);
    assert_eq!(
        fs::read_to_string(flow.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
    assert!(!flow.sys.stash().exists());
    assert!(!flow.sys.paths.marker_file().exists());
    assert_eq!(flow.sys.launches(), 0);
}

#[test]
fn abort_program_inside_profile_folder_reopens_main_and_moves_nothing() {
    let flow = make_flow("in-use", WorldOpts::default());
    flow.sys.state.lock().unwrap().inside_pids = vec![33];
    let account = flow.sys.account(true);
    assert_eq!(
        flow.start(&flow.sys.slot_str(), account),
        Err(ActionError::ProfileInUse)
    );
    assert_eq!(
        fs::read_to_string(flow.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
    assert!(!flow.sys.stash().exists());
    assert!(!flow.sys.paths.marker_file().exists());
    assert_eq!(flow.sys.launches(), 1, "Main Claude reopened (lesson 3)");
}

// 1.0.6 lesson 1: low disk space, invalid slot, target outside ClaudeProfiles, or existing stash
// are ALL rejected BEFORE closing Main Claude.
#[test]
fn lesson_1_prechecks_fail_before_closing_main_claude() {
    // Low disk space (< 500 MiB)
    let mut opts = WorldOpts::default();
    opts.timings.min_free_bytes = 500 * 1024 * 1024;
    opts.free_bytes = 100 * 1024 * 1024;
    let low_disk = make_flow("low-disk", opts);
    assert_eq!(
        low_disk.start(&low_disk.sys.slot_str(), low_disk.sys.account(true)),
        Err(ActionError::Disk)
    );
    assert_eq!(low_disk.sys.pids(), vec![11], "Main not closed");
    assert!(low_disk.sys.calls().is_empty());

    // Invalid slot
    let bad_slot = make_flow("bad-slot", WorldOpts::default());
    let odd = bad_slot
        .sys
        .slot
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("Other");
    assert_eq!(
        bad_slot.start(&odd.to_string_lossy(), bad_slot.sys.account(true)),
        Err(ActionError::Folder)
    );
    assert_eq!(bad_slot.sys.pids(), vec![11]);
    assert!(bad_slot.sys.calls().is_empty());

    // Target outside ClaudeProfiles
    let bad_target = make_flow("bad-target", WorldOpts::default());
    let mut bad = bad_target.sys.account(true);
    bad.profile_dir = bad_target
        .sys
        .root
        .join("Documents")
        .join("work")
        .to_string_lossy()
        .into_owned();
    assert_eq!(
        bad_target.start(&bad_target.sys.slot_str(), bad),
        Err(ActionError::Folder)
    );
    assert_eq!(bad_target.sys.pids(), vec![11]);
    assert!(bad_target.sys.calls().is_empty());

    // Pending marker alone (no stash folder yet) -> Pending before closing Main Claude
    let pending_marker = make_flow("pending-marker-only", WorldOpts::default());
    let s1 = Marker::new(
        &pending_marker.sys.paths,
        &pending_marker.sys.slot_str(),
        true,
        pending_marker.sys.account(true),
        false,
        1,
    )
    .unwrap();
    write_marker_file(&pending_marker, &s1);
    assert_eq!(
        pending_marker.start(
            &pending_marker.sys.slot_str(),
            pending_marker.sys.account(true)
        ),
        Err(ActionError::Pending)
    );
    assert_eq!(pending_marker.sys.pids(), vec![11], "Main not closed");
    assert!(pending_marker.sys.calls().is_empty());

    // Existing stash (here, another Main profile in main-profile/, or 1.0.5 place)
    for place in ["here", "other", "v1"] {
        let flow = make_flow(&format!("stash-{place}"), WorldOpts::default());
        let stash = match place {
            "here" => flow.sys.stash(),
            "v1" => flow.sys.stash_v1(),
            _ => flow.sys.stash().parent().unwrap().join("Claude"),
        };
        fs::create_dir_all(&stash).unwrap();
        fs::write(stash.join("older-main.txt"), "OLD").unwrap();
        assert_eq!(
            flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
            Err(ActionError::Pending),
            "{place}"
        );
        assert_eq!(
            fs::read_to_string(stash.join("older-main.txt")).unwrap(),
            "OLD"
        );
        assert_eq!(flow.sys.pids(), vec![11], "Main not closed ({place})");
        assert!(flow.sys.calls().is_empty());
    }
}

// 1.0.6 lesson 2: a loose file in main-profile/ (like desktop.ini) is not a set-aside Main profile,
// EXCEPT a loose file at the exact stash path MUST refuse start with Folder BEFORE closing Claude.
#[test]
fn lesson_2_loose_file_at_stash_path_stops_start_before_closing_claude() {
    // desktop.ini in main-profile/ does NOT count as a set-aside folder and does NOT block start.
    let ok_flow = make_flow("desktop-ini", WorldOpts::default());
    fs::create_dir_all(ok_flow.sys.paths.stash_root()).unwrap();
    fs::write(
        Path::new(&ok_flow.sys.paths.stash_root()).join("desktop.ini"),
        "",
    )
    .unwrap();
    assert!(set_aside_folders(&ok_flow.sys.paths).unwrap().is_empty());
    assert_eq!(
        ok_flow.start(&ok_flow.sys.slot_str(), ok_flow.sys.account(true)),
        Ok(())
    );
    ok_flow.cancel();

    // Loose file with the exact stash name MUST fail with Folder BEFORE closing Claude.
    let blocked = make_flow("loose-stash-file", WorldOpts::default());
    fs::create_dir_all(blocked.sys.paths.stash_root()).unwrap();
    fs::write(blocked.sys.stash(), "a loose file").unwrap();
    assert_eq!(
        blocked.start(&blocked.sys.slot_str(), blocked.sys.account(true)),
        Err(ActionError::Folder)
    );
    assert!(!blocked.sys.paths.marker_file().exists());
    assert_eq!(blocked.sys.pids(), vec![11], "Main not closed");
    assert!(blocked.sys.calls().is_empty());
    assert_eq!(
        fs::read_to_string(blocked.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
}

#[cfg(target_os = "windows")]
#[test]
fn lesson_1_unreachable_stash_place_fails_with_folder_before_closing_claude() {
    let flow = make_flow("unreachable-stash", WorldOpts::default());
    fs::create_dir_all(flow.sys.paths.stash_root()).unwrap();
    let root = PathBuf::from(flow.sys.paths.stash_root());
    let away = disconnect(&root);
    assert_eq!(
        flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
        Err(ActionError::Folder)
    );
    assert!(!flow.sys.paths.marker_file().exists());
    assert_eq!(flow.sys.pids(), vec![11], "Main not closed");
    assert!(flow.sys.calls().is_empty());
    reconnect(&root, &away);
}

// 1.0.6 lesson 3: any failure AFTER closing Main (slot drive gone, marker write fails, stash rename fails)
// reopens Main Claude when it had a visible window (and leaves it closed if it was hidden/not running).
#[test]
fn lesson_3_failure_after_closing_main_reopens_main_only_when_it_had_a_window() {
    for (kind, place) in [("write", "login-pending"), ("move", "claude_x")] {
        for visible in [true, false] {
            let flow = make_flow(
                &format!("fail-after-{kind}-{visible}"),
                WorldOpts {
                    visible,
                    ..WorldOpts::default()
                },
            );
            *flow.sys.disk.faults.fail.borrow_mut() = Some((kind, place.into(), 5));
            assert_eq!(
                flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
                Err(ActionError::Folder)
            );
            assert_eq!(
                fs::read_to_string(flow.sys.slot.join("main.txt")).unwrap(),
                "MAIN"
            );
            assert!(!flow.sys.stash().exists());
            assert_eq!(
                flow.sys.launches(),
                usize::from(visible),
                "{kind} visible={visible}"
            );
        }
    }
}

#[cfg(target_os = "windows")]
#[test]
fn lesson_3_slot_drive_disappears_while_claude_closes_reopens_main_and_writes_no_marker() {
    let flow = make_flow("slot-disconnect", WorldOpts::default());
    let claude_data = flow.sys.slot.parent().unwrap().to_path_buf();
    let away_holder = Arc::new(Mutex::new(None::<PathBuf>));
    let away_c = Arc::clone(&away_holder);
    let cd_c = claude_data.clone();
    let st_c = Arc::clone(&flow.sys.state);
    flow.sys.state.lock().unwrap().kill_hook = Some(Box::new(move |_| {
        st_c.lock().unwrap().pids.clear();
        *away_c.lock().unwrap() = Some(disconnect(&cd_c));
        Ok(())
    }));

    assert_eq!(
        flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
        Err(ActionError::Folder)
    );
    assert!(
        !flow.sys.paths.marker_file().exists(),
        "no marker claims there was no Main profile"
    );
    assert_eq!(flow.sys.launches(), 1, "Main Claude reopened");
    let away = away_holder.lock().unwrap().take().unwrap();
    reconnect(&claude_data, &away);
    assert_eq!(
        fs::read_to_string(flow.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
}

#[test]
fn launch_failure_after_stash_restores_main_and_returns_launch_failed() {
    let flow = make_flow("launch-fail", WorldOpts::default());
    flow.sys.state.lock().unwrap().fail_launch = true;
    assert_eq!(
        flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
        Err(ActionError::LaunchFailed)
    );
    assert_eq!(
        fs::read_to_string(flow.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
    assert!(!flow.sys.stash().exists());
    assert!(!flow.sys.paths.marker_file().exists());
    assert!(!flow.is_active());
}

// ---------- Start steps, graceful close, reopened Claude, timings log ----------

#[test]
fn start_emits_steps_in_order_and_respects_graceful_vs_forced_close() {
    let graceful = make_flow(
        "graceful",
        WorldOpts {
            graceful_works: true,
            ..WorldOpts::default()
        },
    );
    assert_eq!(
        graceful.start(&graceful.sys.slot_str(), graceful.sys.account(true)),
        Ok(())
    );
    assert_eq!(
        graceful.sys.phases(),
        vec![
            "starting:closing",
            "starting:preparing",
            "starting:opening",
            "waiting",
        ]
    );
    assert_eq!(graceful.sys.calls(), vec!["graceful:11"]);

    let forced = make_flow("forced", WorldOpts::default());
    assert_eq!(
        forced.start(&forced.sys.slot_str(), forced.sys.account(true)),
        Ok(())
    );
    assert_eq!(forced.sys.calls(), vec!["graceful:11", "kill:11"]);
    let exit_polls = forced
        .sys
        .sleeps()
        .into_iter()
        .filter(|d| *d == Duration::from_millis(250))
        .count();
    assert_eq!(exit_polls, 4, "exit polled every 250 ms for 1 s");
    assert_eq!(forced.sys.state.lock().unwrap().other_pids, vec![44]);
}

/// An extension server that outlives Claude keeps a file of the Main profile open, and Windows then refuses to move it.
#[test]
fn what_claude_leaves_running_is_ended_before_the_main_profile_moves() {
    let helper = SelectedProcess {
        pid: 21,
        parent_pid: 11,
        created_at: 1,
        image_name: "node.exe".into(),
        exe: None,
        command_line: None,
        is_main: false,
    };
    for graceful_works in [true, false] {
        let flow = make_flow(
            "helpers",
            WorldOpts {
                graceful_works,
                ..WorldOpts::default()
            },
        );
        flow.sys.state.lock().unwrap().helpers = vec![helper.clone()];
        let state = Arc::clone(&flow.sys.state);
        flow.sys.state.lock().unwrap().in_use_hook = Some(Box::new(move |_, _| {
            let g = state.lock().unwrap();
            assert!(g.helpers.is_empty(), "checked and moved only after them");
            Ok(false)
        }));
        assert_eq!(
            flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
            Ok(())
        );
        assert_eq!(flow.sys.calls().last().unwrap(), "helpers:1");

        // The same at the end, before the signed-in folder moves to its card.
        flow.sys.state.lock().unwrap().helpers = vec![helper.clone()];
        flow.sys.blank_claude();
        fs::write(flow.sys.cookie_file(), "claude.ai sessionKey new").unwrap();
        flow.sys.write_keys();
        flow.poll();
        assert!(matches!(
            flow.sys.last_status(),
            Some(SignInStatus::Done { .. })
        ));
        assert!(flow.sys.state.lock().unwrap().helpers.is_empty());
    }

    // Claude opened again meanwhile: nothing more is ended, the new one may be using them.
    let flow = make_flow("helpers-reopened", WorldOpts::default());
    flow.sys.state.lock().unwrap().helpers = vec![helper];
    let state = Arc::clone(&flow.sys.state);
    flow.sys.state.lock().unwrap().graceful_hook = Some(Box::new(move |_| {
        state.lock().unwrap().pids = vec![99];
    }));
    assert_eq!(
        flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
        Err(ActionError::Reopened)
    );
    assert_eq!(flow.sys.calls(), vec!["graceful:11"]);
}

#[test]
fn claude_reopened_while_closing_stops_at_once_with_reopened_and_never_kills_new_pid() {
    // Case 1: reopened right after force-end
    let flow = make_flow("reopened-after-kill", WorldOpts::default());
    let st_c = Arc::clone(&flow.sys.state);
    flow.sys.state.lock().unwrap().kill_hook = Some(Box::new(move |_| {
        st_c.lock().unwrap().pids = vec![99];
        Ok(())
    }));
    assert_eq!(
        flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
        Err(ActionError::Reopened)
    );
    assert_eq!(flow.sys.calls(), vec!["graceful:11", "kill:11"]);
    assert_eq!(flow.sys.pids(), vec![99], "reopened Claude kept alive");
    assert_eq!(
        flow.sys
            .sleeps()
            .into_iter()
            .filter(|d| *d == Duration::from_millis(500))
            .count(),
        0
    );
    assert_eq!(flow.sys.phases(), vec!["starting:closing"]);
    assert!(!flow.sys.stash().exists());
    assert!(!flow.sys.paths.marker_file().exists());
    assert_eq!(
        fs::read_to_string(flow.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
    assert_eq!(flow.sys.launches(), 0);

    // Case 2: reopened during graceful close request -> never force-ended
    let flow2 = make_flow("reopened-graceful", WorldOpts::default());
    let st_c2 = Arc::clone(&flow2.sys.state);
    flow2.sys.state.lock().unwrap().graceful_hook = Some(Box::new(move |_| {
        st_c2.lock().unwrap().pids = vec![99];
    }));
    assert_eq!(
        flow2.start(&flow2.sys.slot_str(), flow2.sys.account(true)),
        Err(ActionError::Reopened)
    );
    assert_eq!(flow2.sys.calls(), vec!["graceful:11"]);
    assert!(!flow2.sys.stash().exists());
}

#[test]
fn timings_are_logged_per_step_without_any_config_or_cookie_values() {
    let flow = make_flow(
        "timings",
        WorldOpts {
            graceful_works: true,
            ..WorldOpts::default()
        },
    );
    assert_eq!(
        flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
        Ok(())
    );
    sign_in_in_claude(&flow, true);
    let logs = flow.sys.logs();
    for expected in [
        "start: close main Claude: graceful",
        "start: prepare a clean profile",
        "start: open the sign-in window",
        "start: total",
        "finish: close the sign-in Claude: forced",
        "finish: total",
    ] {
        assert!(
            logs.iter().any(|l| l.starts_with(expected)),
            "missing log line starting with {expected:?}\nlogs:\n{}",
            logs.join("\n")
        );
    }
    assert!(
        !logs
            .iter()
            .any(|l| l.contains("encrypted") || l.contains("sessionKey new")),
        "log must never contain config or cookie values: {logs:?}"
    );
}

// ---------- Cookie write wait, cap, Wait longer, Cancel ----------

fn finish_with_commit(
    name: &str,
    commit_at: Option<usize>,
    file: &str,
) -> Arc<SignInFlow<FakeSys>> {
    let flow = make_flow(name, WorldOpts::default());
    let account = flow.sys.account(true);
    assert_eq!(flow.start(&flow.sys.slot_str(), account), Ok(()));
    flow.sys.state.lock().unwrap().calls.clear();
    flow.sys.blank_claude();
    fs::write(flow.sys.cookie_file(), "startup").unwrap();
    flow.sys.write_keys();

    let target_file = flow.sys.slot.join("Network").join(file);
    let polls = Arc::new(AtomicU64::new(0));
    {
        let mut g = flow.sys.state.lock().unwrap();
        g.sleeps.clear();
        g.sleep_hook = Some(Arc::new(move |dur, _| {
            if dur == Duration::from_millis(500) {
                let n = polls.fetch_add(1, Ordering::SeqCst) + 1;
                if commit_at == Some(n as usize) {
                    fs::write(&target_file, "claude.ai sessionKey committed").unwrap();
                }
            }
        }));
    }
    flow.poll();
    flow
}

#[test]
fn finish_waits_for_cookies_journal_or_wal_write_then_1s_then_force_ends() {
    let flow = finish_with_commit("commit-cookies", Some(3), "Cookies");
    let sleeps = flow.sys.sleeps();
    assert_eq!(
        sleeps
            .iter()
            .filter(|d| **d == Duration::from_millis(500))
            .count(),
        3
    );
    assert_eq!(sleeps.get(3), Some(&Duration::from_secs(1)));
    assert_eq!(flow.sys.calls(), vec!["kill:22"]);
    assert!(matches!(
        flow.sys.last_status(),
        Some(SignInStatus::Done { .. })
    ));
    assert!(
        fs::read_to_string(flow.sys.card.join("Network").join("Cookies"))
            .unwrap()
            .contains("sessionKey committed")
    );
    assert!(flow
        .sys
        .logs()
        .iter()
        .any(|l| l.starts_with("finish: wait for the cookie write: written:")));
    assert!(!flow
        .sys
        .logs()
        .iter()
        .any(|l| l.contains("committed") || l.contains("encrypted")));

    for companion in ["Cookies-journal", "Cookies-wal"] {
        let f = finish_with_commit(&format!("commit-{companion}"), Some(2), companion);
        assert_eq!(
            f.sys
                .sleeps()
                .iter()
                .filter(|d| **d == Duration::from_millis(500))
                .count(),
            2,
            "{companion}"
        );
        assert!(
            matches!(f.sys.last_status(), Some(SignInStatus::Done { .. })),
            "{companion}"
        );
    }
}

#[test]
fn finish_caps_at_45s_not_saved_then_wait_longer_or_cancel_works() {
    // Cap at 90 polls (45 s) -> NotSaved, nothing moved, poll & confirm ignored
    let flow = finish_with_commit("cap-cancel", None, "Cookies");
    assert_eq!(
        flow.sys
            .sleeps()
            .iter()
            .filter(|d| **d == Duration::from_millis(500))
            .count(),
        90
    );
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::NotSaved));
    assert!(flow.sys.calls().is_empty());
    assert!(flow.is_active());
    assert!(!flow.sys.card.exists());
    assert_eq!(
        fs::read_to_string(flow.sys.stash().join("main.txt")).unwrap(),
        "MAIN"
    );
    assert!(flow
        .sys
        .logs()
        .iter()
        .any(|l| l.starts_with("finish: wait for the cookie write: cap:")));
    flow.poll();
    flow.confirm();
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::NotSaved));

    // Cancel after NotSaved restores Main
    flow.cancel();
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::Cancelled));
    assert_eq!(
        fs::read_to_string(flow.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
    assert!(!flow.sys.stash().exists());
    assert!(!flow.is_active());

    // Wait longer: commit on poll 120 (30 polls into second wait) finishes sign-in
    let flow2 = finish_with_commit("cap-wait-longer", Some(120), "Cookies");
    assert_eq!(flow2.sys.last_status(), Some(SignInStatus::NotSaved));
    flow2.wait_longer();
    assert_eq!(
        flow2
            .sys
            .sleeps()
            .iter()
            .filter(|d| **d == Duration::from_millis(500))
            .count(),
        120
    );
    assert_eq!(flow2.sys.calls(), vec!["kill:22"]);
    assert!(matches!(
        flow2.sys.last_status(),
        Some(SignInStatus::Done { .. })
    ));
    assert_eq!(
        fs::read_to_string(flow2.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
}

// ---------- Detection: 3.x & 4.x layouts, baseline when window opens, finishByHand ----------

#[test]
fn detection_handles_both_3x_and_4x_key_layouts_and_ignores_missing_keys() {
    let cases = [
        (
            "3x",
            r#"{"locale":"en","oauth:tokenCache":"secret-value","oauth:tokenCacheV2":"secret-value"}"#,
            "oauth:tokenCache",
        ),
        (
            "4x",
            r#"{"locale":"en","windowSizeWasSignedIn":true,"lastKnownAccountUuid":"secret-value"}"#,
            "lastKnownAccountUuid",
        ),
    ];
    for (tag, json, trigger) in cases {
        for use_confirm in [false, true] {
            let flow = make_flow(&format!("layout-{tag}-{use_confirm}"), WorldOpts::default());
            let account = flow.sys.account(true);
            assert_eq!(flow.start(&flow.sys.slot_str(), account.clone()), Ok(()));
            flow.sys.blank_claude();
            fs::write(flow.sys.cookie_file(), "startup").unwrap();
            fs::write(
                flow.sys.config_file(),
                r#"{"locale":"en","windowSizeWasSignedIn":false}"#,
            )
            .unwrap();
            flow.poll();
            assert_eq!(flow.sys.last_status(), Some(SignInStatus::Waiting));

            let cookie = flow.sys.cookie_file();
            flow.sys.state.lock().unwrap().sleep_hook = Some(Arc::new(move |dur, _| {
                if dur == Duration::from_millis(500) {
                    fs::write(&cookie, "claude.ai sessionKey committed").unwrap();
                }
            }));
            fs::write(flow.sys.config_file(), json).unwrap();
            if use_confirm {
                flow.confirm();
                assert!(flow.sys.checking_seconds().is_empty());
            } else {
                flow.poll();
            }
            assert_eq!(
                flow.sys.last_status(),
                Some(SignInStatus::Done { account }),
                "{tag} confirm={use_confirm}"
            );
            assert!(
                flow.sys
                    .logs()
                    .iter()
                    .any(|l| l == &format!("detect: new account key: {trigger}")),
                "{tag}: {:?}",
                flow.sys.logs()
            );
            assert!(
                !flow.sys.logs().iter().any(|l| l.contains("secret-value")),
                "never log config values"
            );
        }
    }
}

#[test]
fn baseline_is_captured_when_sign_in_window_shows_and_ignores_startup_keys() {
    let flow = make_flow("baseline-window", WorldOpts::default());
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let gate_c = Arc::clone(&gate);
    {
        let mut g = flow.sys.state.lock().unwrap();
        g.has_window_wait = true;
        g.focus_hook = Some(Arc::new(move |_, _| {
            let (m, cv) = &*gate_c;
            let mut open = m.lock().unwrap();
            while !*open {
                open = cv.wait(open).unwrap();
            }
        }));
    }
    let account = flow.sys.account(true);
    assert_eq!(flow.start(&flow.sys.slot_str(), account.clone()), Ok(()));
    flow.sys.state.lock().unwrap().calls.clear();

    // Blank Claude writes an account-like key BEFORE its window shows.
    flow.sys.blank_claude();
    fs::write(flow.sys.cookie_file(), "claude.ai sessionKey").unwrap();
    fs::write(
        flow.sys.config_file(),
        r#"{"locale":"en","lastKnownAccountUuid":null}"#,
    )
    .unwrap();
    flow.poll();
    assert!(
        flow.sys.calls().is_empty(),
        "no detection before window shows"
    );

    // Release window wait -> baseline captured with lastKnownAccountUuid.
    {
        let (m, cv) = &*gate;
        *m.lock().unwrap() = true;
        cv.notify_all();
    }
    {
        let mut g = flow.sys.state.lock().unwrap();
        while !g
            .logs
            .iter()
            .any(|l| l.starts_with("start: account keys when the window opened:"))
        {
            g = flow.sys.cv.wait(g).unwrap();
        }
    }
    flow.poll();
    flow.poll();
    assert!(flow.sys.calls().is_empty());
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::Waiting));
    assert!(flow
        .sys
        .logs()
        .iter()
        .any(|l| l == "start: account keys when the window opened: lastKnownAccountUuid"));

    // New key appearing after window opened triggers finish.
    fs::write(
        flow.sys.config_file(),
        r#"{"locale":"en","lastKnownAccountUuid":"x","selectedAccount":"y"}"#,
    )
    .unwrap();
    flow.poll();
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::Done { account }));
    assert!(flow
        .sys
        .logs()
        .iter()
        .any(|l| l == "detect: new account key: selectedAccount"));
}

#[test]
fn finish_by_hand_after_not_found_finishes_on_cookie_write_and_blocks_without_write() {
    // With cookie write since window opened (even when key & cookie names changed)
    let flow = make_flow("by-hand-ok", WorldOpts::default());
    let account = flow.sys.account(true);
    assert_eq!(flow.start(&flow.sys.slot_str(), account.clone()), Ok(()));
    flow.sys.blank_claude();
    fs::write(flow.sys.config_file(), r#"{"locale":"en","auth:v3":"x"}"#).unwrap();
    fs::write(flow.sys.cookie_file(), "claude.ai renamedSession").unwrap();
    flow.confirm();
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::NotFound));
    flow.finish_by_hand();
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::Done { account }));
    assert!(
        fs::read_to_string(flow.sys.card.join("Network").join("Cookies"))
            .unwrap()
            .contains("renamedSession")
    );
    assert!(flow
        .sys
        .logs()
        .iter()
        .any(|l| l == "finish: by hand (I'm signed in)"));

    // Nothing written since window opened -> NotSaved, nothing moved
    let mut opts = WorldOpts::default();
    opts.timings.cookie_wait = Duration::from_secs(1);
    let flow2 = make_flow("by-hand-none", opts);
    assert_eq!(
        flow2.start(&flow2.sys.slot_str(), flow2.sys.account(true)),
        Ok(())
    );
    flow2.finish_by_hand();
    assert_eq!(flow2.sys.last_status(), Some(SignInStatus::NotSaved));
    assert!(!flow2.sys.card.exists());
    assert_eq!(
        fs::read_to_string(flow2.sys.stash().join("main.txt")).unwrap(),
        "MAIN"
    );
}

// ---------- F15 T17 & T11: Sign in again without session keeps card folder & recalibrates cookie_base ----------

#[test]
fn f15_t17_and_t11_sign_in_again_without_session_keeps_card_and_wait_longer_waits_for_new_write() {
    let mut opts = WorldOpts::default();
    opts.timings.cookie_wait = Duration::from_secs(2);
    let flow = make_flow("t11-t17", opts);
    seed_existing_card(&flow, "claude.ai sessionKey old");
    let account = flow.sys.account(false);
    assert_eq!(flow.start(&flow.sys.slot_str(), account.clone()), Ok(()));

    flow.sys.blank_claude();
    // A cookie write happened, but NO sessionKey (person did not sign in).
    fs::write(flow.sys.cookie_file(), "claude.ai otherCookie").unwrap();
    flow.confirm();
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::NotFound));
    flow.sys.state.lock().unwrap().calls.clear();

    // T17: finish_by_hand sees no sessionKey after closing -> keeps old card folder, reopens Claude, emits NotSaved.
    flow.finish_by_hand();
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::NotSaved));
    assert_eq!(
        fs::read_to_string(flow.sys.card.join("Network").join("Cookies")).unwrap(),
        "claude.ai sessionKey old",
        "old card session must stay untouched (T17)"
    );
    assert!(!PathBuf::from(format!("{}.launcher-old", flow.sys.card.display())).exists());
    assert_eq!(flow.sys.launches(), 2, "sign-in Claude reopened");
    assert_eq!(
        fs::read_to_string(flow.sys.stash().join("main.txt")).unwrap(),
        "MAIN"
    );
    let kills_before_wait_longer = flow
        .sys
        .calls()
        .iter()
        .filter(|c| c.starts_with("kill:"))
        .count();
    assert_eq!(kills_before_wait_longer, 1);

    // T11: pressing Wait longer BEFORE any new cookie write MUST NOT force-end Claude again!
    flow.wait_longer();
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::NotSaved));
    let kills_after_wait_longer = flow
        .sys
        .calls()
        .iter()
        .filter(|c| c.starts_with("kill:"))
        .count();
    assert_eq!(
        kills_after_wait_longer, kills_before_wait_longer,
        "T11: Wait longer must not force-end Claude until a cookie write happens after the reopen"
    );

    // Once a real sign-in cookie IS written after the reopen, Wait longer finishes cleanly.
    let cookie = flow.sys.cookie_file();
    flow.sys.state.lock().unwrap().sleep_hook = Some(Arc::new(move |dur, _| {
        if dur == Duration::from_millis(500) {
            fs::write(&cookie, "claude.ai sessionKey after reopen").unwrap();
        }
    }));
    flow.wait_longer();
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::Done { account }));
    assert_eq!(
        fs::read_to_string(flow.sys.card.join("Network").join("Cookies")).unwrap(),
        "claude.ai sessionKey after reopen"
    );
    assert_eq!(
        fs::read_to_string(flow.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
}

// ---------- F15 T7: transient process query failure during finish retries; persistent failure keeps marker ----------

#[test]
fn f15_t7_transient_process_query_error_during_finish_retries_and_preserves_session() {
    let flow = make_flow("t7-retry", WorldOpts::default());
    let account = flow.sys.account(true);
    assert_eq!(flow.start(&flow.sys.slot_str(), account.clone()), Ok(()));
    flow.sys.blank_claude();
    fs::write(flow.sys.cookie_file(), "claude.ai sessionKey new").unwrap();
    flow.sys.write_keys();

    // First process query during finish fails once, next call succeeds.
    flow.sys.state.lock().unwrap().fail_list_pids_once = 1;
    flow.poll();

    assert_eq!(
        flow.sys.last_status(),
        Some(SignInStatus::Done { account }),
        "single query error during finish must retry, never discard session"
    );
    assert_eq!(
        fs::read_to_string(flow.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
    assert!(!flow.sys.paths.marker_file().exists());
    assert!(flow
        .sys
        .logs()
        .iter()
        .any(|l| l.contains("process query failed, retrying")));
}

#[test]
fn persistent_process_query_error_during_finish_or_cancel_keeps_marker_and_stash() {
    for how in ["finish", "cancel", "close"] {
        let flow = make_flow(&format!("query-fail-{how}"), WorldOpts::default());
        assert_eq!(
            flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
            Ok(())
        );
        flow.sys.blank_claude();
        fs::write(flow.sys.cookie_file(), "claude.ai sessionKey new").unwrap();
        flow.sys.write_keys();
        flow.sys.state.lock().unwrap().fail_list_pids = Some("Win32 snapshot error".into());

        match how {
            "finish" => flow.poll(),
            "cancel" => flow.cancel(),
            // The window goes with the launcher: the caller says it instead.
            _ => assert!(matches!(
                flow.cancel_and_wait_for_close(),
                Some(SignInStatus::Failed {
                    stash_path: Some(_)
                })
            )),
        }
        assert_eq!(
            flow.sys.last_status(),
            Some(SignInStatus::Failed {
                stash_path: Some(flow.sys.stash().to_string_lossy().into_owned()),
            })
        );
        assert_eq!(
            fs::read_to_string(flow.sys.stash().join("main.txt")).unwrap(),
            "MAIN"
        );
        assert!(flow.sys.paths.marker_file().exists());
        assert!(!flow.is_active());
    }
}

// ---------- F15 T2: Cancel during start waits for start to settle ----------

#[test]
fn f15_t2_cancel_during_start_waits_until_start_settles_then_restores_main() {
    let flow = make_flow("t2-cancel-start", WorldOpts::default());
    let in_hook = Arc::new((Mutex::new(false), Condvar::new()));
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let in_hook_c = Arc::clone(&in_hook);
    let release_c = Arc::clone(&release);
    flow.sys.state.lock().unwrap().in_use_hook = Some(Box::new(move |_, _| {
        {
            let (m, cv) = &*in_hook_c;
            *m.lock().unwrap() = true;
            cv.notify_all();
        }
        let (m, cv) = &*release_c;
        let mut g = m.lock().unwrap();
        while !*g {
            g = cv.wait(g).unwrap();
        }
        Ok(false)
    }));

    let f_start = Arc::clone(&flow);
    let slot = flow.sys.slot_str();
    let account = flow.sys.account(true);
    let started = std::thread::spawn(move || f_start.start(&slot, account));

    {
        let (m, cv) = &*in_hook;
        let mut g = m.lock().unwrap();
        while !*g {
            g = cv.wait(g).unwrap();
        }
    }
    assert!(
        flow.is_active(),
        "active from the first step so window close is held"
    );

    let cancelled = Arc::new(AtomicBool::new(false));
    let cancelled_c = Arc::clone(&cancelled);
    let f_cancel = Arc::clone(&flow);
    let cancelling = std::thread::spawn(move || {
        f_cancel.cancel();
        cancelled_c.store(true, Ordering::SeqCst);
    });
    std::thread::sleep(Duration::from_millis(30));
    assert!(
        !cancelled.load(Ordering::SeqCst),
        "cancel must wait while start is still running"
    );

    {
        let (m, cv) = &*release;
        *m.lock().unwrap() = true;
        cv.notify_all();
    }
    assert_eq!(started.join().unwrap(), Ok(()));
    cancelling.join().unwrap();
    assert!(cancelled.load(Ordering::SeqCst));
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::Cancelled));
    assert_eq!(
        fs::read_to_string(flow.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
    assert!(!flow.sys.stash().exists());
    assert!(!flow.sys.paths.marker_file().exists());
}

// ---------- 1.0.6 lesson 4: second launch (open_again) guards ----------

#[test]
fn lesson_4_second_launch_waits_for_in_flight_and_never_fires_when_closing_or_superseded() {
    // Part A: in-flight second launch holds up cancel, its PID is also closed, and late calls do nothing.
    let flow = make_flow(
        "lesson4-cancel",
        WorldOpts {
            main_running: false,
            ..WorldOpts::default()
        },
    );
    let saved_again: Arc<Mutex<Option<OpenAgainFn>>> = Arc::new(Mutex::new(None));
    let saved_c = Arc::clone(&saved_again);
    let got_again = Arc::new((Mutex::new(false), Condvar::new()));
    let got_c = Arc::clone(&got_again);
    {
        let mut g = flow.sys.state.lock().unwrap();
        g.has_window_wait = true;
        g.focus_hook = Some(Arc::new(move |again, _| {
            *saved_c.lock().unwrap() = Some(again);
            let (m, cv) = &*got_c;
            *m.lock().unwrap() = true;
            cv.notify_all();
        }));
    }
    assert_eq!(
        flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
        Ok(())
    );
    let open_again = {
        let (m, cv) = &*got_again;
        let mut g = m.lock().unwrap();
        while !*g {
            g = cv.wait(g).unwrap();
        }
        saved_again.lock().unwrap().clone().unwrap()
    };

    // Normal relaunch works while waiting.
    open_again();
    assert_eq!(flow.sys.launches(), 2);

    // Pause the next second launch so cancel() collides with it.
    let in_launch = Arc::new((Mutex::new(false), Condvar::new()));
    let release_launch = Arc::new((Mutex::new(false), Condvar::new()));
    let in_l = Arc::clone(&in_launch);
    let rel_l = Arc::clone(&release_launch);
    let st_l = Arc::clone(&flow.sys.state);
    flow.sys.state.lock().unwrap().launch_hook = Some(Box::new(move || {
        {
            let (m, cv) = &*in_l;
            *m.lock().unwrap() = true;
            cv.notify_all();
        }
        let (m, cv) = &*rel_l;
        let mut g = m.lock().unwrap();
        while !*g {
            g = cv.wait(g).unwrap();
        }
        let mut sg = st_l.lock().unwrap();
        sg.launches += 1;
        sg.pids = vec![33];
        Ok(())
    }));

    let again_c = Arc::clone(&open_again);
    let t_again = std::thread::spawn(move || again_c());
    {
        let (m, cv) = &*in_launch;
        let mut g = m.lock().unwrap();
        while !*g {
            g = cv.wait(g).unwrap();
        }
    }

    let f_cancel = Arc::clone(&flow);
    let t_cancel = std::thread::spawn(move || f_cancel.cancel());
    std::thread::sleep(Duration::from_millis(30));
    assert!(
        flow.sys.stash().exists(),
        "Main profile must not move back while second launch is still in flight"
    );

    {
        let (m, cv) = &*release_launch;
        *m.lock().unwrap() = true;
        cv.notify_all();
    }
    t_again.join().unwrap();
    t_cancel.join().unwrap();
    assert!(
        flow.sys.calls().iter().any(|c| c == "kill:33"),
        "newly relaunched Claude (33) must be closed too: {:?}",
        flow.sys.calls()
    );
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::Cancelled));
    assert_eq!(
        fs::read_to_string(flow.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );

    // Late second launch after sign-in ended must NOT open Main Claude.
    flow.sys.state.lock().unwrap().launch_hook = None;
    let before = flow.sys.launches();
    open_again();
    assert_eq!(flow.sys.launches(), before);

    // Part B: after NotSaved reopens Claude, only the latest window wait may relaunch and it must
    // NOT see itself as stale when focus_default begins (BusyGuard was released before begin_window_wait).
    let flow2 = make_flow("lesson4-superseded", WorldOpts::default());
    seed_existing_card(&flow2, "claude.ai sessionKey old");
    let waits: Arc<Mutex<Vec<(OpenAgainFn, IsStaleFn, bool)>>> = Arc::new(Mutex::new(Vec::new()));
    let waits_c = Arc::clone(&waits);
    let wait_cv = Arc::new(Condvar::new());
    let wait_cv_c = Arc::clone(&wait_cv);
    {
        let mut g = flow2.sys.state.lock().unwrap();
        g.has_window_wait = true;
        g.focus_hook = Some(Arc::new(move |again, stale| {
            let stale_at_entry = stale();
            waits_c.lock().unwrap().push((again, stale, stale_at_entry));
            wait_cv_c.notify_all();
        }));
    }
    assert_eq!(
        flow2.start(&flow2.sys.slot_str(), flow2.sys.account(false)),
        Ok(())
    );
    // Wait until the first window wait has captured baseline + window_cookies before writing cookies.
    {
        let mut g = flow2.sys.state.lock().unwrap();
        while !g
            .logs
            .iter()
            .any(|l| l.starts_with("start: account keys when the window opened:"))
        {
            g = flow2.sys.cv.wait(g).unwrap();
        }
    }
    flow2.sys.blank_claude();
    fs::write(flow2.sys.cookie_file(), "claude.ai otherCookie").unwrap();
    flow2.finish_by_hand();
    assert_eq!(flow2.sys.last_status(), Some(SignInStatus::NotSaved));
    let ((first_wait, first_stale, _), (second_wait, second_stale, second_stale_at_entry)) = {
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut g = waits.lock().unwrap();
        while g.len() < 2 {
            let rem = deadline.saturating_duration_since(Instant::now());
            assert!(
                !rem.is_zero(),
                "timed out waiting for second window wait after NotSaved (got {} wait(s))",
                g.len()
            );
            let (ng, _) = wait_cv.wait_timeout(g, rem).unwrap();
            g = ng;
        }
        (
            (Arc::clone(&g[0].0), Arc::clone(&g[0].1), g[0].2),
            (Arc::clone(&g[1].0), Arc::clone(&g[1].1), g[1].2),
        )
    };
    assert!(
        first_stale(),
        "older window wait must be stale after NotSaved starts a newer one"
    );
    assert!(
        !second_stale_at_entry,
        "second window wait must NOT see itself as stale when spawned after NotSaved"
    );
    assert!(
        !second_stale(),
        "newest window wait must stay active (!is_stale()) while waiting in NotSaved"
    );
    let launches_before = flow2.sys.launches();
    first_wait();
    assert_eq!(
        flow2.sys.launches(),
        launches_before,
        "older window wait must not relaunch"
    );
    second_wait();
    assert_eq!(
        flow2.sys.launches(),
        launches_before + 1,
        "newest window wait relaunches"
    );
    flow2.cancel();
    assert!(
        second_stale(),
        "newest window wait becomes stale once the sign-in is cancelled"
    );
}

// ---------- Main-profile protection during active finish & Continue recovery ----------

#[test]
fn main_profile_returned_to_slot_during_sign_in_stops_finish_without_closing_or_moving() {
    let flow = make_flow(
        "main-back-in-slot",
        WorldOpts {
            main_running: false,
            ..WorldOpts::default()
        },
    );
    assert_eq!(
        flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
        Ok(())
    );
    fs::rename(flow.sys.stash(), &flow.sys.slot).unwrap();
    flow.sys.write_keys();
    flow.poll();

    assert_eq!(
        fs::read_to_string(flow.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
    assert!(!flow.sys.card.exists());
    assert!(
        flow.sys.calls().is_empty(),
        "Claude running on Main profile must not be ended"
    );
    assert_eq!(
        flow.sys.last_status(),
        Some(SignInStatus::Failed { stash_path: None })
    );
    assert!(!flow.is_active());
    assert!(!flow.sys.paths.marker_file().exists());
}

#[test]
fn continue_on_startup_works_with_proven_stash_and_relaunches_if_no_window() {
    let flow1 = make_flow(
        "continue-ok",
        WorldOpts {
            main_running: false,
            ..WorldOpts::default()
        },
    );
    let account = flow1.sys.account(true);
    assert_eq!(flow1.start(&flow1.sys.slot_str(), account.clone()), Ok(()));
    let MarkerRead::Valid(marker) = marker::read(&flow1.sys.paths) else {
        panic!("expected valid marker");
    };
    assert!(can_continue(&marker));

    // Fresh flow instance simulating launcher restart with sign-in Claude dead.
    let again_slot: Arc<Mutex<Option<OpenAgainFn>>> = Arc::new(Mutex::new(None));
    let again_c = Arc::clone(&again_slot);
    let ready = Arc::new((Mutex::new(false), Condvar::new()));
    let ready_c = Arc::clone(&ready);
    let mut disk2 = Disk::new();
    disk2.retry_for = Duration::ZERO;
    let st2 = FakeState {
        pids: vec![],
        has_window_wait: true,
        focus_hook: Some(Arc::new(move |again, _| {
            *again_slot.lock().unwrap() = Some(again);
            let (m, cv) = &*ready;
            *m.lock().unwrap() = true;
            cv.notify_all();
        })),
        ..FakeState::default()
    };
    let sys2 = FakeSys {
        _root_guard: Arc::clone(&flow1.sys._root_guard),
        root: flow1.sys.root.clone(),
        paths: flow1.sys.paths.clone(),
        slot: flow1.sys.slot.clone(),
        card: flow1.sys.card.clone(),
        disk: disk2,
        config: ConfigStore::load(flow1.sys.root.join("Config")).unwrap(),
        state: Arc::new(Mutex::new(st2)),
        cv: Arc::new(Condvar::new()),
    };
    let flow2 = SignInFlow::new(sys2, WorldOpts::default().timings);
    let status = flow2.recover(marker, RecoveryChoice::Continue);
    assert_eq!(status, SignInStatus::Waiting);
    assert_eq!(flow2.sys.launches(), 1, "sign-in Claude reopened");
    assert_eq!(flow2.current_status(), Some(SignInStatus::Waiting));

    // Relaunch hook from Continue works too (1.0.6).
    {
        let (m, cv) = &*ready_c;
        let mut g = m.lock().unwrap();
        while !*g {
            g = cv.wait(g).unwrap();
        }
    }
    let open_again = again_c.lock().unwrap().clone().unwrap();
    open_again();
    assert_eq!(flow2.sys.launches(), 2);

    sign_in_in_claude(&flow2, true);
    assert_eq!(
        flow2.sys.last_status(),
        Some(SignInStatus::Done { account })
    );
    assert_eq!(
        fs::read_to_string(flow2.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
}

#[test]
fn continue_is_refused_without_a_proven_real_stash_and_falls_back_to_restore() {
    // Case 1: S1 (marker with stashed=true, NO stash on disk -> slot holds Main!)
    let s1 = make_flow(
        "continue-s1",
        WorldOpts {
            main_running: false,
            ..WorldOpts::default()
        },
    );
    let marker_s1 = Marker::new(
        &s1.sys.paths,
        &s1.sys.slot_str(),
        true,
        s1.sys.account(true),
        false,
        1,
    )
    .unwrap();
    write_marker_file(&s1, &marker_s1);
    assert!(!can_continue(&marker_s1));
    assert_eq!(
        s1.recover(marker_s1, RecoveryChoice::Continue),
        SignInStatus::Cancelled
    );
    s1.sys.write_keys();
    s1.poll();
    assert_eq!(
        fs::read_to_string(s1.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
    assert!(!s1.sys.card.exists());
    assert_eq!(s1.sys.launches(), 0);
    assert!(!s1.is_active());
    assert!(!s1.sys.paths.marker_file().exists());

    // Case 2: stashed=false (no Main before -> slot may now hold a new Main profile!)
    let no_stash = make_flow(
        "continue-no-stash",
        WorldOpts {
            main_running: false,
            ..WorldOpts::default()
        },
    );
    let marker_no_stash = Marker::new(
        &no_stash.sys.paths,
        &no_stash.sys.slot_str(),
        false,
        no_stash.sys.account(true),
        false,
        1,
    )
    .unwrap();
    write_marker_file(&no_stash, &marker_no_stash);
    assert!(!can_continue(&marker_no_stash));
    // Even recover_pending tells the prompt can_continue = false and ignores Continue if returned!
    let saw_can_continue = Arc::new(AtomicBool::new(true));
    let saw_c = Arc::clone(&saw_can_continue);
    let programs = super::test_world::FakePrograms {
        close: std::cell::RefCell::new(Ok(true)),
        in_use: std::cell::RefCell::new(Ok(false)),
        main_running: std::cell::Cell::new(false),
        closed: std::cell::Cell::new(0),
    };
    let ops = super::SignIn {
        paths: &no_stash.sys.paths,
        disk: &no_stash.sys.disk,
        programs: &programs,
        save_card: &|_| Ok(()),
        log: &|_| {},
    };
    let out = recover_pending(&ops, &|_, allow| {
        saw_c.store(allow, Ordering::SeqCst);
        RecoveryChoice::Continue
    });
    assert!(!saw_can_continue.load(Ordering::SeqCst));
    assert_eq!(out, StartupOutcome::Done { reopen_main: false });
    assert_eq!(
        fs::read_to_string(no_stash.sys.slot.join("main.txt")).unwrap(),
        "MAIN",
        "possible new Main profile untouched"
    );
    assert!(!no_stash.sys.card.exists());
}

// Lesson 5: 1.0.5 (.launcher-stash) and 1.0.6 (main-profile) version-1 markers recover with Restore and Adopted.
// Continue is refused and restores: a version-1 marker cannot hold `moving`, so a crash there could not be undone.
#[test]
fn lesson_5_version_1_markers_from_1_0_5_and_1_0_6_restore_or_adopt_but_never_continue() {
    for place in ["1.0.5", "1.0.6"] {
        for how in ["restore", "continue", "adopted"] {
            let flow = make_flow(
                &format!("v1-{place}-{how}"),
                WorldOpts {
                    main_running: false,
                    ..WorldOpts::default()
                },
            );
            let stash = if place == "1.0.5" {
                flow.sys.stash_v1()
            } else {
                flow.sys.stash()
            };
            fs::create_dir_all(stash.parent().unwrap()).unwrap();
            fs::rename(&flow.sys.slot, &stash).unwrap();
            let account = flow.sys.account(true);
            if how == "adopted" {
                fs::create_dir_all(flow.sys.card.join("Network")).unwrap();
                fs::write(flow.sys.card.join("Network").join("Cookies"), "sessionKey").unwrap();
            }
            let marker = Marker {
                version: 1,
                state: if how == "adopted" {
                    State::Adopted
                } else {
                    State::SigningIn
                },
                slot: flow.sys.slot_str(),
                stash: stash.to_string_lossy().into_owned(),
                stashed: true,
                main_was_running: false,
                account: account.clone(),
                started_at: 1,
            };
            write_marker_file(&flow, &marker);
            let MarkerRead::Valid(read_back) = marker::read(&flow.sys.paths) else {
                panic!("v1 marker ({place}, {how}) must be valid");
            };
            assert!(!can_continue(&read_back), "{place} {how}");
            let choice = if how == "continue" {
                RecoveryChoice::Continue
            } else {
                RecoveryChoice::Restore
            };
            flow.recover(read_back, choice);
            assert!(!flow.is_active(), "{place} {how}");
            let expected_done = how == "adopted";
            assert_eq!(
                matches!(flow.sys.last_status(), Some(SignInStatus::Done { .. })),
                expected_done,
                "{place} {how}"
            );
            assert_eq!(
                fs::read_to_string(flow.sys.slot.join("main.txt")).unwrap(),
                "MAIN",
                "{place} {how}"
            );
            assert!(!stash.exists(), "{place} {how}");
            assert!(!flow.sys.paths.marker_file().exists(), "{place} {how}");
        }
    }
}

// F15 T13: process query failure during startup recovery leaves flow inactive, keeps marker, no later tick moves anything.
#[test]
fn f15_t13_process_query_failure_during_recovery_keeps_marker_and_flow_inactive() {
    for choice in [RecoveryChoice::Restore, RecoveryChoice::Continue] {
        let flow = make_flow(&format!("t13-{choice:?}"), WorldOpts::default());
        assert_eq!(
            flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
            Ok(())
        );
        let MarkerRead::Valid(marker) = marker::read(&flow.sys.paths) else {
            panic!("marker expected");
        };
        // Simulate restart with a fresh flow whose process query fails.
        let mut disk2 = Disk::new();
        disk2.retry_for = Duration::ZERO;
        let sys2 = FakeSys {
            _root_guard: Arc::clone(&flow.sys._root_guard),
            root: flow.sys.root.clone(),
            paths: flow.sys.paths.clone(),
            slot: flow.sys.slot.clone(),
            card: flow.sys.card.clone(),
            disk: disk2,
            config: ConfigStore::load(flow.sys.root.join("Config")).unwrap(),
            state: Arc::new(Mutex::new(FakeState {
                fail_list_pids: Some("snapshot failed".into()),
                ..FakeState::default()
            })),
            cv: Arc::new(Condvar::new()),
        };
        let flow2 = SignInFlow::new(sys2, WorldOpts::default().timings);
        let status = flow2.recover(marker, choice);
        assert!(!flow2.is_active(), "{choice:?}");
        assert_eq!(
            status,
            SignInStatus::Failed {
                stash_path: Some(flow2.sys.stash().to_string_lossy().into_owned()),
            }
        );
        // Query recovers; a subsequent poll must do NOTHING.
        flow2.sys.state.lock().unwrap().fail_list_pids = None;
        flow2.sys.write_keys();
        flow2.poll();
        assert_eq!(
            fs::read_to_string(flow2.sys.stash().join("main.txt")).unwrap(),
            "MAIN"
        );
        assert!(!flow2.sys.card.exists());
        assert!(flow2.sys.paths.marker_file().exists());
    }
}

// F15 T15: failed sign-in with Main still stashed refuses Main open/close, card open/remove, and updates.
#[test]
fn f15_t15_failed_sign_in_with_main_stashed_refuses_main_actions_and_updates() {
    let flow = make_flow("t15-failed-guard", WorldOpts::default());
    assert_eq!(
        flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
        Ok(())
    );
    flow.sys.state.lock().unwrap().fail_list_pids = Some("query timeout".into());
    flow.cancel();
    assert!(!flow.is_active(), "flow inactive after failure");
    assert!(matches!(
        flow.sys.last_status(),
        Some(SignInStatus::Failed {
            stash_path: Some(_)
        })
    ));

    let main = Account {
        id: "main".into(),
        label: None,
        email: None,
        real_name: None,
        photo: None,
        profile_dir: None,
        signed_in: None,
        color: None,
    };
    let card = Account {
        id: "work".into(),
        label: Some("Work".into()),
        email: None,
        real_name: None,
        photo: None,
        profile_dir: Some(flow.sys.card.to_string_lossy().into_owned()),
        signed_in: None,
        color: None,
    };
    assert!(refuses(&flow.sys.paths, Action::Open, &main));
    assert!(refuses(&flow.sys.paths, Action::Close, &main));
    assert!(refuses(&flow.sys.paths, Action::Open, &card));
    assert!(refuses(&flow.sys.paths, Action::Remove, &card));
    assert!(blocks_update(&flow.sys.paths, flow.is_active()));

    // Once recovery succeeds, Main actions and updates are allowed again.
    flow.sys.state.lock().unwrap().fail_list_pids = None;
    let MarkerRead::Valid(marker) = marker::read(&flow.sys.paths) else {
        panic!("marker expected");
    };
    assert_eq!(
        flow.recover(marker, RecoveryChoice::Restore),
        SignInStatus::Cancelled
    );
    assert!(!refuses(&flow.sys.paths, Action::Open, &main));
    assert!(!refuses(&flow.sys.paths, Action::Close, &main));
    assert!(!blocks_update(&flow.sys.paths, flow.is_active()));

    // Marker alone without stash (e.g. Adopted waiting to save card, or unreadable) also blocks updates,
    // as does an in-memory active flow before the marker is written.
    assert!(blocks_update(&flow.sys.paths, true));
    let s1 = Marker::new(
        &flow.sys.paths,
        &flow.sys.slot_str(),
        true,
        flow.sys.account(true),
        false,
        1,
    )
    .unwrap();
    write_marker_file(&flow, &s1);
    assert!(blocks_update(&flow.sys.paths, false));
    fs::write(flow.sys.paths.marker_file(), "not-json").unwrap();
    assert!(blocks_update(&flow.sys.paths, false));
}

#[cfg(target_os = "windows")]
#[test]
fn disconnected_stash_on_cancel_keeps_marker_and_recovers_once_reconnected() {
    let flow = make_flow("cancel-disconnect", WorldOpts::default());
    assert_eq!(
        flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
        Ok(())
    );
    let stash_root = PathBuf::from(flow.sys.paths.stash_root());
    let away = disconnect(&stash_root);

    flow.cancel();
    assert_eq!(
        flow.sys.last_status(),
        Some(SignInStatus::Failed {
            stash_path: Some(flow.sys.stash().to_string_lossy().into_owned()),
        })
    );
    assert!(flow.sys.paths.marker_file().exists());
    assert!(set_aside_folders(&flow.sys.paths).is_err());

    reconnect(&stash_root, &away);
    let MarkerRead::Valid(marker) = marker::read(&flow.sys.paths) else {
        panic!("marker expected");
    };
    assert_eq!(
        flow.recover(marker, RecoveryChoice::Restore),
        SignInStatus::Cancelled
    );
    assert_eq!(
        fs::read_to_string(flow.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
}

#[test]
fn keys_never_present_never_closes_or_moves_and_baseline_keys_at_launch_do_not_trigger() {
    // 10 polls without account keys -> nothing closed or moved.
    let flow = make_flow("no-keys", WorldOpts::default());
    assert_eq!(
        flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
        Ok(())
    );
    flow.sys.state.lock().unwrap().calls.clear();
    flow.sys.blank_claude();
    fs::write(flow.sys.config_file(), r#"{"locale":"en"}"#).unwrap();
    for _ in 0..10 {
        flow.poll();
    }
    assert!(flow.sys.calls().is_empty());
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::Waiting));
    assert!(flow.is_active());
    assert!(!flow.sys.card.exists());

    // Keys already written during launch (sync baseline) do not count as a sign-in.
    let flow2 = make_flow("launch-keys-baseline", WorldOpts::default());
    let slot2 = flow2.sys.slot.clone();
    let st2 = Arc::clone(&flow2.sys.state);
    flow2.sys.state.lock().unwrap().launch_hook = Some(Box::new(move || {
        let mut g = st2.lock().unwrap();
        g.launches += 1;
        g.pids = vec![22];
        drop(g);
        fs::create_dir_all(slot2.join("Network")).unwrap();
        fs::write(
            slot2.join("config.json"),
            r#"{"locale":"en","lastKnownAccountUuid":null}"#,
        )
        .unwrap();
        Ok(())
    }));
    let account = flow2.sys.account(true);
    assert_eq!(flow2.start(&flow2.sys.slot_str(), account.clone()), Ok(()));
    flow2.sys.state.lock().unwrap().calls.clear();
    for _ in 0..3 {
        flow2.poll();
    }
    flow2.confirm();
    assert!(flow2.sys.calls().is_empty());
    assert_eq!(flow2.sys.last_status(), Some(SignInStatus::NotFound));
    assert!(!flow2.sys.card.exists());

    // A key not in the starting baseline finishes the sign-in.
    fs::write(flow2.sys.cookie_file(), "claude.ai sessionKey").unwrap();
    fs::write(
        flow2.sys.config_file(),
        r#"{"locale":"en","lastKnownAccountUuid":"x","oauth:tokenCacheV2":"y"}"#,
    )
    .unwrap();
    flow2.poll();
    assert_eq!(
        flow2.sys.last_status(),
        Some(SignInStatus::Done { account })
    );
    assert!(flow2
        .sys
        .logs()
        .iter()
        .any(|l| l == "detect: new account key: oauth:tokenCacheV2"));
}

#[test]
fn finish_waits_for_in_flight_second_launch_before_closing_claude() {
    let flow = make_flow(
        "lesson4-finish-waits",
        WorldOpts {
            main_running: false,
            ..WorldOpts::default()
        },
    );
    let saved_again: Arc<Mutex<Option<OpenAgainFn>>> = Arc::new(Mutex::new(None));
    let saved_c = Arc::clone(&saved_again);
    let got_again = Arc::new((Mutex::new(false), Condvar::new()));
    let got_c = Arc::clone(&got_again);
    {
        let mut g = flow.sys.state.lock().unwrap();
        g.has_window_wait = true;
        g.focus_hook = Some(Arc::new(move |again, _| {
            *saved_c.lock().unwrap() = Some(again);
            let (m, cv) = &*got_c;
            *m.lock().unwrap() = true;
            cv.notify_all();
        }));
    }
    let account = flow.sys.account(true);
    assert_eq!(flow.start(&flow.sys.slot_str(), account.clone()), Ok(()));
    let open_again = {
        let (m, cv) = &*got_again;
        let mut g = m.lock().unwrap();
        while !*g {
            g = cv.wait(g).unwrap();
        }
        saved_again.lock().unwrap().clone().unwrap()
    };
    // Wait until baseline_set is true so poll() will enter finish.
    {
        let mut g = flow.sys.state.lock().unwrap();
        while !g
            .logs
            .iter()
            .any(|l| l.starts_with("start: account keys when the window opened:"))
        {
            g = flow.sys.cv.wait(g).unwrap();
        }
    }

    let in_launch = Arc::new((Mutex::new(false), Condvar::new()));
    let release_launch = Arc::new((Mutex::new(false), Condvar::new()));
    let in_l = Arc::clone(&in_launch);
    let rel_l = Arc::clone(&release_launch);
    let st_l = Arc::clone(&flow.sys.state);
    flow.sys.state.lock().unwrap().launch_hook = Some(Box::new(move || {
        {
            let (m, cv) = &*in_l;
            *m.lock().unwrap() = true;
            cv.notify_all();
        }
        let (m, cv) = &*rel_l;
        let mut g = m.lock().unwrap();
        while !*g {
            g = cv.wait(g).unwrap();
        }
        let mut sg = st_l.lock().unwrap();
        sg.launches += 1;
        sg.pids = vec![55];
        Ok(())
    }));

    let t_again = std::thread::spawn(move || open_again());
    {
        let (m, cv) = &*in_launch;
        let mut g = m.lock().unwrap();
        while !*g {
            g = cv.wait(g).unwrap();
        }
    }

    flow.sys.blank_claude();
    fs::write(flow.sys.cookie_file(), "claude.ai sessionKey").unwrap();
    flow.sys.write_keys();
    let f_poll = Arc::clone(&flow);
    let t_poll = std::thread::spawn(move || f_poll.poll());
    std::thread::sleep(Duration::from_millis(30));
    assert!(
        flow.sys.stash().exists() && !flow.sys.card.exists(),
        "finish must wait for in-flight second launch before moving folders"
    );

    {
        let (m, cv) = &*release_launch;
        *m.lock().unwrap() = true;
        cv.notify_all();
    }
    t_again.join().unwrap();
    t_poll.join().unwrap();
    assert!(
        flow.sys.calls().iter().any(|c| c == "kill:55"),
        "relaunched Claude (55) closed by finish: {:?}",
        flow.sys.calls()
    );
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::Done { account }));
    assert_eq!(
        fs::read_to_string(flow.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
}

#[cfg(target_os = "windows")]
#[test]
fn continue_is_refused_when_stash_is_a_link_and_when_launch_fails_it_restores_main() {
    // Stash is a junction, not a real dir -> can_continue is false.
    let linked = make_flow(
        "continue-link",
        WorldOpts {
            main_running: false,
            ..WorldOpts::default()
        },
    );
    let inside_local = Path::new(&linked.sys.paths.local_appdata).join("Elsewhere");
    fs::create_dir(&inside_local).unwrap();
    fs::create_dir_all(linked.sys.paths.stash_root()).unwrap();
    junction(&linked.sys.stash(), &inside_local);
    let marker = Marker::new(
        &linked.sys.paths,
        &linked.sys.slot_str(),
        true,
        linked.sys.account(true),
        false,
        1,
    )
    .unwrap();
    assert!(
        !can_continue(&marker),
        "a link at stash must never pass can_continue"
    );
    fs::remove_dir(linked.sys.stash()).unwrap();

    // Continue when sign-in Claude launch fails -> restores Main cleanly instead of staying active.
    let fail_reopen = make_flow(
        "continue-launch-fail",
        WorldOpts {
            main_running: false,
            ..WorldOpts::default()
        },
    );
    assert_eq!(
        fail_reopen.start(&fail_reopen.sys.slot_str(), fail_reopen.sys.account(true)),
        Ok(())
    );
    let MarkerRead::Valid(marker2) = marker::read(&fail_reopen.sys.paths) else {
        panic!("marker expected");
    };
    let mut disk2 = Disk::new();
    disk2.retry_for = Duration::ZERO;
    let sys2 = FakeSys {
        _root_guard: Arc::clone(&fail_reopen.sys._root_guard),
        root: fail_reopen.sys.root.clone(),
        paths: fail_reopen.sys.paths.clone(),
        slot: fail_reopen.sys.slot.clone(),
        card: fail_reopen.sys.card.clone(),
        disk: disk2,
        config: ConfigStore::load(fail_reopen.sys.root.join("Config")).unwrap(),
        state: Arc::new(Mutex::new(FakeState {
            pids: vec![],
            fail_launch: true,
            ..FakeState::default()
        })),
        cv: Arc::new(Condvar::new()),
    };
    let flow2 = SignInFlow::new(sys2, WorldOpts::default().timings);
    let status = flow2.recover(marker2, RecoveryChoice::Continue);
    assert_eq!(status, SignInStatus::Cancelled);
    assert!(!flow2.is_active());
    assert_eq!(
        fs::read_to_string(flow2.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
    assert!(!flow2.sys.paths.marker_file().exists());
}

#[test]
fn f15_t6_window_close_after_finish_hits_not_saved_still_cancels_and_restores_main() {
    let mut opts = WorldOpts::default();
    opts.timings.cookie_wait = Duration::from_secs(1);
    let flow = make_flow("t6-notsaved-close", opts);
    assert_eq!(
        flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
        Ok(())
    );
    flow.sys.blank_claude();
    fs::write(flow.sys.cookie_file(), "startup").unwrap();
    flow.sys.write_keys();

    let in_wait = Arc::new((Mutex::new(false), Condvar::new()));
    let release_wait = Arc::new((Mutex::new(false), Condvar::new()));
    let in_w = Arc::clone(&in_wait);
    let rel_w = Arc::clone(&release_wait);
    let paused = Arc::new(AtomicBool::new(false));
    flow.sys.state.lock().unwrap().sleep_hook = Some(Arc::new(move |dur, _| {
        if dur == Duration::from_millis(500) && !paused.swap(true, Ordering::SeqCst) {
            {
                let (m, cv) = &*in_w;
                *m.lock().unwrap() = true;
                cv.notify_all();
            }
            let (m, cv) = &*rel_w;
            let mut g = m.lock().unwrap();
            while !*g {
                g = cv.wait(g).unwrap();
            }
        }
    }));

    let f_poll = Arc::clone(&flow);
    let t_poll = std::thread::spawn(move || f_poll.poll());
    {
        let (m, cv) = &*in_wait;
        let mut g = m.lock().unwrap();
        while !*g {
            g = cv.wait(g).unwrap();
        }
    }

    let f_close = Arc::clone(&flow);
    let t_close = std::thread::spawn(move || f_close.cancel_and_wait_for_close());
    std::thread::sleep(Duration::from_millis(30));

    {
        let (m, cv) = &*release_wait;
        *m.lock().unwrap() = true;
        cv.notify_all();
    }
    t_poll.join().unwrap();
    t_close.join().unwrap();

    // Finish hit NotSaved, then cancel_and_wait_for_close looped and cancelled cleanly!
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::Cancelled));
    assert!(!flow.is_active());
    assert_eq!(
        fs::read_to_string(flow.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
    assert!(!flow.sys.stash().exists());
    assert!(!flow.sys.paths.marker_file().exists());
}

// ---------- Hostile review fixes (concurrency, guards, parity, error paths) ----------

fn fake_claude_lookup() -> ClaudeLookup {
    ClaudeLookup::Found {
        app: CachedClaude {
            exe: r"C:\Temp\WindowsApps\Claude_9.9.9.0_x64__teste\app\Claude.exe".to_string(),
            family: Some("Claude_teste".to_string()),
        },
        source: ClaudeSource::Cache,
    }
}

fn fake_profile_found(slot: Option<String>) -> DefaultProfile {
    DefaultProfile::for_test(slot, Vec::new())
}

fn make_account_record(id: &str, profile_dir: Option<String>) -> Account {
    Account {
        id: id.into(),
        label: if id == "main" {
            None
        } else {
            Some(id.to_string())
        },
        email: None,
        real_name: None,
        photo: None,
        profile_dir,
        signed_in: None,
        color: None,
    }
}

// Alto 1: RAII start reservation shared with accounts.action_busy (Pending in both directions)
// and refuses_now blocking Open/Close/Remove for Main AND the target card while active.
#[test]
fn alto_1_start_sign_in_mutual_exclusion_with_concurrent_start_and_account_actions() {
    let flow = make_flow(
        "alto1-mutex",
        WorldOpts {
            main_running: false,
            ..WorldOpts::default()
        },
    );
    seed_existing_card(&flow, "claude.ai sessionKey old");
    let work_acc_init =
        make_account_record("work", Some(flow.sys.card.to_string_lossy().into_owned()));
    flow.sys
        .config
        .update(|c| {
            let mut next = c.clone();
            next.accounts.push(work_acc_init.clone());
            next
        })
        .unwrap();
    let accounts = Arc::new(AccountsState::new(
        &flow.sys.config.current(),
        flow.sys.config.photos_dir(),
        Instant::now(),
    ));
    let live_slot = Arc::new(LiveSignInSlot::new());
    let log = Arc::new(TimingsLog::new(flow.sys.root.join("timings.log")));

    // Part A: pause Thread 1 inside slow `find_claude` BEFORE `flow.start()`.
    let in_lookup = Arc::new(Barrier::new(2));
    let release_lookup = Arc::new(Barrier::new(2));
    let b_in = Arc::clone(&in_lookup);
    let b_rel = Arc::clone(&release_lookup);
    let f1 = Arc::clone(&flow);
    let acc1 = Arc::clone(&accounts);
    let slot1 = Arc::clone(&live_slot);
    let log1 = Arc::clone(&log);
    let started_poller = Arc::new(AtomicUsize::new(0));
    let sp1 = Arc::clone(&started_poller);
    let t1 = std::thread::spawn(move || {
        let store = ConfigStore::load(f1.sys.root.join("Config")).unwrap();
        let slot_path = f1.sys.slot_str();
        run_start_sign_in_with(
            true,
            &store,
            &acc1,
            Some(&f1),
            &slot1,
            &log1,
            SignInTarget::Existing {
                account_id: "work".into(),
            },
            move || {
                b_in.wait();
                b_rel.wait();
                fake_claude_lookup()
            },
            move |_, _, _| fake_profile_found(Some(slot_path)),
            |_, _| Ok(false),
            |_| {},
            move || {
                sp1.fetch_add(1, Ordering::SeqCst);
            },
        )
    });

    in_lookup.wait();

    // While Thread 1 is in slow lookup:
    // 1. A second start_sign_in is immediately refused with Pending without running lookups.
    let second_lookups = AtomicUsize::new(0);
    let second_err = run_start_sign_in_with(
        true,
        &flow.sys.config,
        &accounts,
        Some(&flow),
        &live_slot,
        &log,
        SignInTarget::Existing {
            account_id: "work".into(),
        },
        || {
            second_lookups.fetch_add(1, Ordering::SeqCst);
            fake_claude_lookup()
        },
        |_, _, _| panic!("second start_sign_in must not resolve profile"),
        |_, _| panic!("second start_sign_in must not query processes"),
        |_| panic!("second start_sign_in must not reach start"),
        || panic!("second start_sign_in must not start poller"),
    );
    assert_eq!(second_err, Some(ActionError::Pending));
    assert_eq!(second_lookups.load(Ordering::SeqCst), 0);

    // 2. open_account (which would exit the launcher!), close_account and remove_account
    // are ALL immediately refused with Pending without launching, closing or deleting.
    let cfg = flow.sys.config.current();
    let open_main = execute_open_account(
        &accounts,
        &cfg,
        "main",
        || panic!("open_account must not run during sign-in start"),
        |_| panic!("must not create dir"),
        |_, _| panic!("must not launch Claude"),
        |_| panic!("must not focus"),
    );
    assert_eq!(
        open_main,
        OpenOutcome {
            error: Some(ActionError::Pending),
            should_exit: false,
        }
    );
    let open_work = execute_open_account(
        &accounts,
        &cfg,
        "work",
        || panic!("open_account on target must not run during sign-in start"),
        |_| panic!("must not create dir"),
        |_, _| panic!("must not launch Claude"),
        |_| panic!("must not focus"),
    );
    assert_eq!(
        open_work,
        OpenOutcome {
            error: Some(ActionError::Pending),
            should_exit: false,
        }
    );
    let close_work = execute_close_account(&accounts, &cfg, "work", None, |_, _| {
        panic!("close_account must not run during sign-in start")
    });
    assert_eq!(close_work, Some(ActionError::Pending));
    let remove_work = execute_remove_account(
        &flow.sys.config,
        &accounts,
        "work",
        true,
        None,
        |_, _| panic!("remove_account must not run during sign-in start"),
        |_, _| panic!("must not close"),
        |_| panic!("must not delete"),
    );
    assert_eq!(remove_work, Some(ActionError::Pending));

    // 3. refuses_with_live already blocks Open/Close/Remove on Main AND target card before any marker exists!
    let main_acc = make_account_record("main", None);
    let work_acc = make_account_record("work", Some(flow.sys.card.to_string_lossy().into_owned()));
    let home_acc = make_account_record(
        "home",
        Some(
            flow.sys
                .card
                .with_file_name("home")
                .to_string_lossy()
                .into_owned(),
        ),
    );
    for action in [Action::Open, Action::Close, Action::Remove] {
        assert!(
            refuses_with_live(&live_slot, Some(&flow.sys.paths), action, &main_acc),
            "Main must be refused for {action:?} during active sign-in"
        );
        assert!(
            refuses_with_live(&live_slot, Some(&flow.sys.paths), action, &work_acc),
            "Target card must be refused for {action:?} during active sign-in"
        );
        assert!(
            !refuses_with_live(&live_slot, Some(&flow.sys.paths), action, &home_acc),
            "Unrelated card is not refused by in-memory sign-in slot for {action:?}"
        );
    }

    release_lookup.wait();
    assert_eq!(t1.join().unwrap(), None);
    assert_eq!(started_poller.load(Ordering::SeqCst), 1);

    // After start succeeds, live_slot stays active until cancel/finish clears it.
    for action in [Action::Open, Action::Close, Action::Remove] {
        assert!(refuses_with_live(
            &live_slot,
            Some(&flow.sys.paths),
            action,
            &main_acc
        ));
        assert!(refuses_with_live(
            &live_slot,
            Some(&flow.sys.paths),
            action,
            &work_acc
        ));
    }
    flow.cancel();
    live_slot.clear();

    // Part B: early failure in run_start_sign_in_with drops RAII guards cleanly.
    let fail_err = run_start_sign_in_with(
        true,
        &flow.sys.config,
        &accounts,
        Some(&flow),
        &live_slot,
        &log,
        SignInTarget::Existing {
            account_id: "work".into(),
        },
        || ClaudeLookup::NotInstalled,
        |_, _, _| panic!("must stop on NotInstalled"),
        |_, _| Ok(false),
        |_| {},
        || {},
    );
    assert_eq!(fail_err, Some(ActionError::NotInstalled));
    assert!(
        !live_slot.is_active(),
        "RAII guard must release live_slot on early error"
    );

    // Part C: while an account action (open/close/remove) holds action_busy (and after open keeps
    // it locked for exit), start_sign_in MUST return Pending without running any lookup.
    let in_close = Arc::new(Barrier::new(2));
    let rel_close = Arc::new(Barrier::new(2));
    let b_in_c = Arc::clone(&in_close);
    let b_rel_c = Arc::clone(&rel_close);
    let acc2 = Arc::clone(&accounts);
    let cfg2 = flow.sys.config.current();
    let t_close = std::thread::spawn(move || {
        execute_close_account(&acc2, &cfg2, "work", None, move |_, _| {
            b_in_c.wait();
            b_rel_c.wait();
            Ok(true)
        })
    });
    in_close.wait();

    let blocked_by_close = run_start_sign_in_with(
        true,
        &flow.sys.config,
        &accounts,
        Some(&flow),
        &live_slot,
        &log,
        SignInTarget::Existing {
            account_id: "work".into(),
        },
        || panic!("start_sign_in must not run lookups while close_account is active"),
        |_, _, _| panic!("must not resolve profile"),
        |_, _| Ok(false),
        |_| {},
        || {},
    );
    assert_eq!(blocked_by_close, Some(ActionError::Pending));
    assert!(!live_slot.is_active());

    rel_close.wait();
    assert_eq!(t_close.join().unwrap(), None);

    // After open_account succeeds (should_exit: true -> keep_locked), start_sign_in is also refused.
    let open_ok = execute_open_account(
        &accounts,
        &cfg,
        "work",
        fake_claude_lookup,
        |_| Ok(()),
        |_, _| Ok(Some(777)),
        |_| true,
    );
    assert_eq!(
        open_ok,
        OpenOutcome {
            error: None,
            should_exit: true,
        }
    );
    let blocked_by_exit = run_start_sign_in_with(
        true,
        &flow.sys.config,
        &accounts,
        Some(&flow),
        &live_slot,
        &log,
        SignInTarget::Existing {
            account_id: "work".into(),
        },
        || panic!("start_sign_in must not start while launcher is exiting after open_account"),
        |_, _, _| panic!("must not resolve profile"),
        |_, _| Ok(false),
        |_| {},
        || {},
    );
    assert_eq!(blocked_by_exit, Some(ActionError::Pending));
}

#[test]
fn alto_1_refuses_now_blocks_main_and_target_card_when_live_sign_in_is_active() {
    let main_acc = make_account_record("main", None);
    let work_acc = make_account_record("work", Some(r"C:\Users\John\ClaudeProfiles\work".into()));
    let _guard = ACTIVE_LIVE_SIGN_IN
        .try_reserve(Some("work".to_string()))
        .expect("no other test holds ACTIVE_LIVE_SIGN_IN");
    for action in [Action::Open, Action::Close, Action::Remove] {
        assert!(
            refuses_now(action, &main_acc),
            "refuses_now must refuse Main for {action:?}"
        );
        assert!(
            refuses_now(action, &work_acc),
            "refuses_now must refuse target card for {action:?}"
        );
    }
}

// Alto 2: BusyGuard / CheckingGuard release BEFORE emitting NotSaved, NotFound and final statuses;
// and start() refuses while g.busy is true.
#[test]
fn alto_2_guards_release_before_not_found_not_saved_and_final_statuses() {
    // Case A: on NotFound, immediate finish_by_hand() is NOT dropped by g.checking.
    let mut opts = WorldOpts::default();
    opts.timings.check = Duration::from_millis(20);
    opts.timings.poll = Duration::from_millis(10);
    let flow = make_flow("alto2-notfound", opts);
    let account = flow.sys.account(true);
    assert_eq!(flow.start(&flow.sys.slot_str(), account.clone()), Ok(()));
    flow.sys.blank_claude();
    fs::write(flow.sys.cookie_file(), "startup").unwrap();

    let triggered = Arc::new(AtomicBool::new(false));
    let trig_c = Arc::clone(&triggered);
    let f_cb = Arc::clone(&flow);
    let cookie = flow.sys.cookie_file();
    flow.sys.state.lock().unwrap().status_hook = Some(Arc::new(move |status| {
        if *status == SignInStatus::NotFound && !trig_c.swap(true, Ordering::SeqCst) {
            fs::write(&cookie, "claude.ai sessionKey immediate").unwrap();
            f_cb.finish_by_hand();
        }
    }));
    flow.confirm();
    assert!(triggered.load(Ordering::SeqCst));
    assert_eq!(
        flow.sys.last_status(),
        Some(SignInStatus::Done { account }),
        "finish_by_hand called immediately on NotFound must not be ignored by CheckingGuard"
    );

    // Case B: on NotSaved (cookie-write cap), immediate wait_longer() is NOT dropped by g.busy.
    let mut opts2 = WorldOpts::default();
    opts2.timings.cookie_wait = Duration::from_millis(10);
    opts2.timings.cookie_poll = Duration::from_millis(5);
    let flow2 = make_flow("alto2-notsaved-cap", opts2);
    let account2 = flow2.sys.account(true);
    assert_eq!(flow2.start(&flow2.sys.slot_str(), account2.clone()), Ok(()));
    flow2.sys.blank_claude();
    fs::write(flow2.sys.cookie_file(), "startup").unwrap();
    flow2.sys.write_keys();

    let triggered2 = Arc::new(AtomicBool::new(false));
    let trig2_c = Arc::clone(&triggered2);
    let f2_cb = Arc::clone(&flow2);
    let cookie2 = flow2.sys.cookie_file();
    flow2.sys.state.lock().unwrap().status_hook = Some(Arc::new(move |status| {
        if *status == SignInStatus::NotSaved && !trig2_c.swap(true, Ordering::SeqCst) {
            fs::write(&cookie2, "claude.ai sessionKey after cap").unwrap();
            f2_cb.wait_longer();
        }
    }));
    flow2.poll();
    assert!(triggered2.load(Ordering::SeqCst));
    assert_eq!(
        flow2.sys.last_status(),
        Some(SignInStatus::Done { account: account2 }),
        "wait_longer called immediately on NotSaved must not be ignored by BusyGuard"
    );

    // Case C: on NotSaved (Sign in again not signed in), immediate cancel() is NOT dropped by g.busy.
    let flow3 = make_flow("alto2-notsaved-reopen", WorldOpts::default());
    seed_existing_card(&flow3, "claude.ai sessionKey old");
    assert_eq!(
        flow3.start(&flow3.sys.slot_str(), flow3.sys.account(false)),
        Ok(())
    );
    flow3.sys.blank_claude();
    fs::write(flow3.sys.cookie_file(), "claude.ai otherCookie").unwrap();
    flow3.confirm();
    assert_eq!(flow3.sys.last_status(), Some(SignInStatus::NotFound));

    let triggered3 = Arc::new(AtomicBool::new(false));
    let trig3_c = Arc::clone(&triggered3);
    let f3_cb = Arc::clone(&flow3);
    flow3.sys.state.lock().unwrap().status_hook = Some(Arc::new(move |status| {
        if *status == SignInStatus::NotSaved && !trig3_c.swap(true, Ordering::SeqCst) {
            f3_cb.cancel();
        }
    }));
    // Cookies were written since the window opened, so this closes Claude, finds no session and opens it again.
    flow3.finish_by_hand();
    assert!(triggered3.load(Ordering::SeqCst));
    assert_went_through_sign_in_again_reopen(&flow3);
    assert_eq!(
        flow3.sys.last_status(),
        Some(SignInStatus::Cancelled),
        "cancel called immediately on Sign-in-again NotSaved must not be ignored by BusyGuard"
    );

    // Case D: on final status Cancelled, immediate start() succeeds (g.busy already false).
    let flow4 = make_flow(
        "alto2-final-restart",
        WorldOpts {
            main_running: false,
            ..WorldOpts::default()
        },
    );
    assert_eq!(
        flow4.start(&flow4.sys.slot_str(), flow4.sys.account(true)),
        Ok(())
    );
    let restart_res: Arc<Mutex<Option<Result<(), ActionError>>>> = Arc::new(Mutex::new(None));
    let rr_c = Arc::clone(&restart_res);
    let f4_cb = Arc::clone(&flow4);
    let slot4 = flow4.sys.slot_str();
    let acc4 = flow4.sys.account(true);
    flow4.sys.state.lock().unwrap().status_hook = Some(Arc::new(move |status| {
        if *status == SignInStatus::Cancelled {
            let mut slot_res = rr_c.lock().unwrap();
            if slot_res.is_none() {
                *slot_res = Some(f4_cb.start(&slot4, acc4.clone()));
            }
        }
    }));
    flow4.cancel();
    assert_eq!(
        *restart_res.lock().unwrap(),
        Some(Ok(())),
        "start() called immediately on Cancelled must not be rejected by BusyGuard"
    );
    flow4.sys.state.lock().unwrap().status_hook = None;
    flow4.cancel();
}

/// The branch that closes the sign-in Claude, finds no session in it and opens it again (not the 45 s cap).
fn assert_went_through_sign_in_again_reopen(flow: &SignInFlow<FakeSys>) {
    assert!(
        flow.sys
            .logs()
            .iter()
            .any(|l| l.contains("the new profile is not signed in")),
        "{:?}",
        flow.sys.logs()
    );
    assert!(flow.sys.launches() >= 2, "sign-in Claude opened again");
}

#[test]
fn alto_2_start_refuses_when_busy_is_true_after_marker_cleared() {
    let flow = make_flow("alto2-start-busy", WorldOpts::default());
    assert_eq!(
        flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
        Ok(())
    );

    // Pause during `reopen_main_if_needed` inside `stop_session`: at this point `g.marker` is
    // already `None` and `g.starting` is `false`, ONLY `g.busy` is still `true`.
    let in_reopen = Arc::new(Barrier::new(2));
    let rel_reopen = Arc::new(Barrier::new(2));
    let b_in = Arc::clone(&in_reopen);
    let b_rel = Arc::clone(&rel_reopen);
    flow.sys.state.lock().unwrap().launch_hook = Some(Box::new(move || {
        b_in.wait();
        b_rel.wait();
        Ok(())
    }));

    let f_cancel = Arc::clone(&flow);
    let t_cancel = std::thread::spawn(move || f_cancel.cancel());
    in_reopen.wait();

    assert_eq!(
        flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
        Err(ActionError::Pending),
        "start() must refuse while g.busy is true"
    );

    rel_reopen.wait();
    t_cancel.join().unwrap();
    flow.sys.state.lock().unwrap().launch_hook = None;
    assert_eq!(
        flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
        Ok(())
    );
    flow.cancel();
}

// Alto 3: confirm() stops on g.not_saved (never kills reopened Claude), finish_session refuses
// not_saved outside wait_longer, and Checking/NotFound never emit after Saving/NotSaved/Cancelled.
#[test]
fn alto_3_confirm_stops_on_not_saved_without_killing_reopened_claude() {
    let mut opts = WorldOpts::default();
    opts.timings.check = Duration::from_secs(5);
    opts.timings.poll = Duration::from_millis(50);
    let flow = make_flow("alto3-confirm-notsaved", opts);
    seed_existing_card(&flow, "claude.ai sessionKey old");
    assert_eq!(
        flow.start(&flow.sys.slot_str(), flow.sys.account(false)),
        Ok(())
    );
    flow.sys.blank_claude();
    fs::write(flow.sys.cookie_file(), "startup").unwrap();

    // Pause confirm() in its sleep loop (before any account key exists).
    let in_confirm_sleep = Arc::new(Barrier::new(2));
    let rel_confirm_sleep = Arc::new(Barrier::new(2));
    let b_in = Arc::clone(&in_confirm_sleep);
    let b_rel = Arc::clone(&rel_confirm_sleep);
    let paused = Arc::new(AtomicBool::new(false));
    let cookie = flow.sys.cookie_file();
    flow.sys.state.lock().unwrap().sleep_hook = Some(Arc::new(move |dur, _| {
        if dur == Duration::from_millis(50) && !paused.swap(true, Ordering::SeqCst) {
            b_in.wait();
            b_rel.wait();
        }
        // Claude writes its cookies while finish_session waits for them, but there is no session in them.
        if dur == Duration::from_millis(500) {
            fs::write(&cookie, "claude.ai otherCookie").unwrap();
        }
    }));

    let f_confirm = Arc::clone(&flow);
    let t_confirm = std::thread::spawn(move || f_confirm.confirm());
    in_confirm_sleep.wait();

    // While confirm() is sleeping, keys appear and poll() runs finish_session -> Sign-in-again NotSaved
    // (reopening Claude with g.not_saved = true, g.busy = false, and keys STILL in config.json!).
    flow.sys.write_keys();
    flow.poll();
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::NotSaved));
    assert_went_through_sign_in_again_reopen(&flow);
    let kills_before_resume = flow
        .sys
        .calls()
        .iter()
        .filter(|c| c.starts_with("kill:"))
        .count();
    let phases_at_not_saved = flow.sys.phases().len();

    // Resume confirm(): it MUST NOT kill the reopened sign-in Claude and MUST NOT emit Checking/NotFound.
    rel_confirm_sleep.wait();
    t_confirm.join().unwrap();

    let kills_after_resume = flow
        .sys
        .calls()
        .iter()
        .filter(|c| c.starts_with("kill:"))
        .count();
    assert_eq!(
        kills_after_resume, kills_before_resume,
        "confirm() must not kill the reopened Claude when g.not_saved is true (F15 T11)"
    );
    assert_eq!(
        flow.sys.phases().len(),
        phases_at_not_saved,
        "confirm() must emit nothing after NotSaved: {:?}",
        flow.sys.phases()
    );
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::NotSaved));

    // poll(), finish_by_hand() and direct finish_session(Auto) must all refuse while not_saved is
    // true (only wait_longer resumes — zero extra kills and zero extra Saving emissions).
    flow.poll();
    flow.finish_by_hand();
    flow.test_finish_auto_current();
    assert_eq!(
        flow.sys
            .calls()
            .iter()
            .filter(|c| c.starts_with("kill:"))
            .count(),
        kills_before_resume
    );
    assert_eq!(
        flow.sys.phases().len(),
        phases_at_not_saved,
        "finish_session must refuse when not_saved is true (no Saving emitted): {:?}",
        flow.sys.phases()
    );
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::NotSaved));
    flow.cancel();

    // Also prove confirm()'s loop itself checks `g.not_saved` even when no account keys are on disk
    // (keep check = 60 s so the fake clock is still well before deadline after poll()'s cookie wait).
    let mut opts_nk = WorldOpts::default();
    opts_nk.timings.check = Duration::from_secs(60);
    opts_nk.timings.poll = Duration::from_millis(50);
    let flow_nk = make_flow("alto3-confirm-notsaved-nokeys", opts_nk);
    seed_existing_card(&flow_nk, "claude.ai sessionKey old");
    assert_eq!(
        flow_nk.start(&flow_nk.sys.slot_str(), flow_nk.sys.account(false)),
        Ok(())
    );
    flow_nk.sys.blank_claude();
    fs::write(flow_nk.sys.cookie_file(), "startup").unwrap();

    let in_s = Arc::new(Barrier::new(2));
    let rel_s = Arc::new(Barrier::new(2));
    let b_in2 = Arc::clone(&in_s);
    let b_rel2 = Arc::clone(&rel_s);
    let paused2 = Arc::new(AtomicBool::new(false));
    let cookie_nk = flow_nk.sys.cookie_file();
    flow_nk.sys.state.lock().unwrap().sleep_hook = Some(Arc::new(move |dur, _| {
        if dur == Duration::from_millis(50) && !paused2.swap(true, Ordering::SeqCst) {
            b_in2.wait();
            b_rel2.wait();
        }
        if dur == Duration::from_millis(500) {
            fs::write(&cookie_nk, "claude.ai otherCookie").unwrap();
        }
    }));
    let f_c2 = Arc::clone(&flow_nk);
    let t_c2 = std::thread::spawn(move || f_c2.confirm());
    in_s.wait();

    flow_nk.sys.write_keys();
    flow_nk.poll();
    assert_eq!(flow_nk.sys.last_status(), Some(SignInStatus::NotSaved));
    assert_went_through_sign_in_again_reopen(&flow_nk);
    // Remove config.json so confirm() takes the countdown/NotFound branch if it ignores g.not_saved.
    let _ = fs::remove_file(flow_nk.sys.config_file());
    let phases_before = flow_nk.sys.phases().len();
    rel_s.wait();
    t_c2.join().unwrap();
    assert_eq!(
        flow_nk.sys.phases().len(),
        phases_before,
        "confirm() must exit immediately on g.not_saved without emitting Checking/NotFound: {:?}",
        flow_nk.sys.phases()
    );
    flow_nk.cancel();
}

#[test]
fn alto_3_confirm_never_emits_checking_or_not_found_after_saving_or_cancelled() {
    // Subcase 1: Cancelled during confirm() -> no Checking or NotFound emitted after Cancelled.
    let mut opts = WorldOpts::default();
    opts.timings.check = Duration::from_millis(50);
    opts.timings.poll = Duration::from_millis(50);
    let flow = make_flow("alto3-cancel-order", opts);
    assert_eq!(
        flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
        Ok(())
    );
    flow.sys.blank_claude();

    let in_sleep = Arc::new(Barrier::new(2));
    let rel_sleep = Arc::new(Barrier::new(2));
    let b_in = Arc::clone(&in_sleep);
    let b_rel = Arc::clone(&rel_sleep);
    let paused = Arc::new(AtomicBool::new(false));
    flow.sys.state.lock().unwrap().sleep_hook = Some(Arc::new(move |dur, _| {
        if dur == Duration::from_millis(50) && !paused.swap(true, Ordering::SeqCst) {
            b_in.wait();
            b_rel.wait();
        }
    }));

    let f_confirm = Arc::clone(&flow);
    let t_confirm = std::thread::spawn(move || f_confirm.confirm());
    in_sleep.wait();

    flow.cancel();
    rel_sleep.wait();
    t_confirm.join().unwrap();

    let phases = flow.sys.phases();
    let cancel_idx = phases
        .iter()
        .position(|p| p == "cancelled")
        .expect("cancelled emitted");
    assert_eq!(
        &phases[cancel_idx + 1..],
        &[] as &[String],
        "no Checking/NotFound may emit after Cancelled: {phases:?}"
    );

    // Subcase 2: Saving starts during confirm() -> no Checking/NotFound emitted after Saving.
    let mut opts2 = WorldOpts::default();
    opts2.timings.check = Duration::from_millis(50);
    opts2.timings.poll = Duration::from_millis(50);
    opts2.timings.cookie_wait = Duration::from_millis(20);
    opts2.timings.cookie_poll = Duration::from_millis(10);
    let flow2 = make_flow("alto3-saving-order", opts2);
    assert_eq!(
        flow2.start(&flow2.sys.slot_str(), flow2.sys.account(true)),
        Ok(())
    );
    flow2.sys.blank_claude();
    fs::write(flow2.sys.cookie_file(), "startup").unwrap();

    let in_sleep2 = Arc::new(Barrier::new(2));
    let rel_sleep2 = Arc::new(Barrier::new(2));
    let b_in2 = Arc::clone(&in_sleep2);
    let b_rel2 = Arc::clone(&rel_sleep2);
    let paused2 = Arc::new(AtomicBool::new(false));
    flow2.sys.state.lock().unwrap().sleep_hook = Some(Arc::new(move |dur, _| {
        if dur == Duration::from_millis(50) && !paused2.swap(true, Ordering::SeqCst) {
            b_in2.wait();
            b_rel2.wait();
        }
    }));

    let f_confirm2 = Arc::clone(&flow2);
    let t_confirm2 = std::thread::spawn(move || f_confirm2.confirm());
    in_sleep2.wait();

    flow2.sys.write_keys();
    flow2.poll();
    rel_sleep2.wait();
    t_confirm2.join().unwrap();

    let phases2 = flow2.sys.phases();
    let saving_idx = phases2
        .iter()
        .position(|p| p == "saving")
        .expect("saving emitted");
    assert!(
        !phases2[saving_idx + 1..]
            .iter()
            .any(|p| p == "checking" || p == "notFound"),
        "no Checking/NotFound may emit after Saving: {phases2:?}"
    );

    // Subcase 3: Cancel happens right after the final disk read, immediately before NotFound
    // emission (`check == 0` -> 2nd `now()` call breaks straight into the NotFound check).
    let mut opts3 = WorldOpts::default();
    opts3.timings.check = Duration::ZERO;
    opts3.timings.poll = Duration::from_millis(10);
    let flow3 = make_flow("alto3-notfound-after-cancel", opts3);
    assert_eq!(
        flow3.start(&flow3.sys.slot_str(), flow3.sys.account(true)),
        Ok(())
    );
    flow3.sys.blank_claude();
    let now_calls = Arc::new(AtomicUsize::new(0));
    let nc = Arc::clone(&now_calls);
    let f3_c = Arc::clone(&flow3);
    flow3.sys.state.lock().unwrap().now_hook = Some(Arc::new(move || {
        // Call 1 computes `deadline`; Call 2 runs right after disk read before `break` -> NotFound.
        if nc.fetch_add(1, Ordering::SeqCst) == 1 {
            f3_c.cancel();
        }
    }));
    flow3.confirm();
    let phases3 = flow3.sys.phases();
    let cancel_idx3 = phases3
        .iter()
        .position(|p| p == "cancelled")
        .expect("cancelled emitted");
    assert_eq!(
        &phases3[cancel_idx3 + 1..],
        &[] as &[String],
        "NotFound must never emit after Cancelled: {phases3:?}"
    );
}

// Alto 4: Continue at startup does NOT start the poller or emit live events before cards_shown
// (`on_window_ready`).
#[test]
fn alto_4_startup_continue_waits_for_window_ready_before_polling_and_emitting() {
    let flow1 = make_flow(
        "alto4-continue-defer",
        WorldOpts {
            main_running: false,
            ..WorldOpts::default()
        },
    );
    let account = flow1.sys.account(true);
    assert_eq!(flow1.start(&flow1.sys.slot_str(), account.clone()), Ok(()));
    let MarkerRead::Valid(marker) = marker::read(&flow1.sys.paths) else {
        panic!("marker expected");
    };
    // User already signed in before restarting the launcher!
    flow1.sys.blank_claude();
    fs::write(flow1.sys.cookie_file(), "claude.ai sessionKey ready").unwrap();
    flow1.sys.write_keys();

    let window_gate = Arc::new(WindowGate::default());
    let emitted_after_ready: Arc<Mutex<Vec<SignInStatus>>> = Arc::new(Mutex::new(Vec::new()));
    let emitted_c = Arc::clone(&emitted_after_ready);
    let gate_c = Arc::clone(&window_gate);
    let emitted_cv = Arc::new(Condvar::new());
    let emitted_cv_c = Arc::clone(&emitted_cv);

    let mut disk2 = Disk::new();
    disk2.retry_for = Duration::ZERO;
    let sys2 = FakeSys {
        _root_guard: Arc::clone(&flow1.sys._root_guard),
        root: flow1.sys.root.clone(),
        paths: flow1.sys.paths.clone(),
        slot: flow1.sys.slot.clone(),
        card: flow1.sys.card.clone(),
        disk: disk2,
        config: ConfigStore::load(flow1.sys.root.join("Config")).unwrap(),
        state: Arc::new(Mutex::new(FakeState {
            pids: vec![22],
            status_hook: Some(Arc::new(move |status| {
                // Mirrors LiveFlowSystem::on_status.
                gate_c.deliver(status.clone(), |s| {
                    emitted_c.lock().unwrap().push(s.clone());
                    emitted_cv_c.notify_all();
                });
            })),
            ..FakeState::default()
        })),
        cv: Arc::new(Condvar::new()),
    };
    let flow2 = SignInFlow::new(sys2, WorldOpts::default().timings);
    let live_slot = LiveSignInSlot::new();
    let poller_running = Arc::new(AtomicBool::new(false));
    let poller_spawns = Arc::new(AtomicUsize::new(0));

    let ps1 = Arc::clone(&poller_spawns);
    let pr1 = Arc::clone(&poller_running);
    let f2_a = Arc::clone(&flow2);
    let notice = resume_continued_with(&flow2, &live_slot, &window_gate, marker, move || {
        ps1.fetch_add(1, Ordering::SeqCst);
        ensure_poller_with(&f2_a, &pr1, Duration::from_millis(10), |task| {
            std::thread::spawn(task);
            Ok(())
        });
    });
    assert!(notice.is_none());
    assert!(flow2.is_active());
    assert!(live_slot.is_active());
    assert_eq!(flow2.current_status(), Some(SignInStatus::Waiting));
    assert_eq!(
        poller_spawns.load(Ordering::SeqCst),
        0,
        "poller must NOT start before cards_shown (on_window_ready)"
    );
    assert!(!poller_running.load(Ordering::SeqCst));
    assert!(
        emitted_after_ready.lock().unwrap().is_empty(),
        "nothing must emit before cards_shown"
    );

    // Wait briefly: without cards_shown, sign-in stays Waiting and Done is NOT lost into the void.
    std::thread::sleep(Duration::from_millis(40));
    assert!(flow2.is_active());
    assert!(emitted_after_ready.lock().unwrap().is_empty());

    // Now cards_shown fires -> on_window_ready starts the poller and delivers Saving + Done!
    let ps2 = Arc::clone(&poller_spawns);
    let pr2 = Arc::clone(&poller_running);
    let f2_b = Arc::clone(&flow2);
    on_window_ready_with(
        &flow2,
        &window_gate,
        |status| panic!("the window already read Waiting when it loaded: {status:?}"),
        move || {
            ps2.fetch_add(1, Ordering::SeqCst);
            ensure_poller_with(&f2_b, &pr2, Duration::from_millis(10), |task| {
                std::thread::spawn(task);
                Ok(())
            });
        },
    );
    assert_eq!(poller_spawns.load(Ordering::SeqCst), 1);

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut g = emitted_after_ready.lock().unwrap();
    while !g.iter().any(|s| matches!(s, SignInStatus::Done { .. })) {
        let rem = deadline.saturating_duration_since(Instant::now());
        assert!(
            !rem.is_zero(),
            "timed out waiting for Done after cards_shown"
        );
        let (ng, _) = emitted_cv.wait_timeout(g, rem).unwrap();
        g = ng;
    }
    assert!(g.contains(&SignInStatus::Saving));
    assert!(g.contains(&SignInStatus::Done { account }));
    drop(g);

    // Wait for poller thread to exit cleanly.
    let exit_deadline = Instant::now() + Duration::from_secs(2);
    while poller_running.load(Ordering::SeqCst) && Instant::now() < exit_deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!poller_running.load(Ordering::SeqCst));
    assert_eq!(
        fs::read_to_string(flow2.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
}

// Cancel (or any other button) on a window shown before `cards_shown`: its outcome waits for the interface.
#[test]
fn a_status_from_before_the_window_listens_is_delivered_once_it_does() {
    let flow = make_flow("gate-replay", WorldOpts::default());
    let gate = Arc::new(WindowGate::default());
    let seen: Arc<Mutex<Vec<SignInStatus>>> = Arc::new(Mutex::new(Vec::new()));
    let (gate_c, seen_c) = (Arc::clone(&gate), Arc::clone(&seen));
    flow.sys.state.lock().unwrap().status_hook = Some(Arc::new(move |status| {
        gate_c.deliver(status.clone(), |s| seen_c.lock().unwrap().push(s.clone()));
    }));
    assert_eq!(
        flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
        Ok(())
    );
    flow.cancel();
    assert!(seen.lock().unwrap().is_empty());

    let push = |s: &SignInStatus| seen.lock().unwrap().push(s.clone());
    on_window_ready_with(&flow, &gate, push, || panic!("nothing left to watch"));
    assert_eq!(*seen.lock().unwrap(), vec![SignInStatus::Cancelled]);
    // Only once, also when the page loads again.
    on_window_ready_with(&flow, &gate, push, || panic!("nothing left to watch"));
    assert_eq!(seen.lock().unwrap().len(), 1);
}

// F15 T2: closing the launcher while a start still looks Claude up waits for it, and nothing is touched.
#[test]
fn f15_t2_window_close_during_the_lookups_stops_the_start_before_it_touches_anything() {
    let flow = make_flow("close-during-lookup", WorldOpts::default());
    let accounts = AccountsState::new(
        &flow.sys.config.current(),
        flow.sys.config.photos_dir(),
        Instant::now(),
    );
    let live_slot = LiveSignInSlot::new();
    let log = TimingsLog::new(flow.sys.root.join("timings.log"));
    let (closed_tx, closed_rx) = std::sync::mpsc::channel();

    let error = run_start_sign_in_with(
        true,
        &flow.sys.config,
        &accounts,
        Some(&flow),
        &live_slot,
        &log,
        SignInTarget::New {
            label: "Work".into(),
            email: "johndoe@email.com".into(),
            real_name: String::new(),
        },
        || {
            let f_close = Arc::clone(&flow);
            let tx = closed_tx.clone();
            std::thread::spawn(move || {
                f_close.cancel_and_wait_for_close();
                tx.send(()).unwrap();
            });
            assert!(
                closed_rx.recv_timeout(Duration::from_millis(100)).is_err(),
                "closing must wait for the start that is still looking Claude up"
            );
            fake_claude_lookup()
        },
        |_, _, _| fake_profile_found(Some(flow.sys.slot_str())),
        |_, _| Ok(false),
        |_| {},
        || panic!("the sign-in must not start"),
    );
    assert_eq!(error, Some(ActionError::Pending));
    closed_rx.recv_timeout(Duration::from_secs(5)).unwrap();

    assert!(!flow.is_active());
    assert!(!live_slot.is_active());
    assert!(flow.sys.calls().is_empty(), "{:?}", flow.sys.calls());
    assert!(!flow.sys.paths.marker_file().exists());
    assert_eq!(
        fs::read_to_string(flow.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
    // The launcher is going away: a click that arrives now starts nothing either.
    assert_eq!(
        flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
        Err(ActionError::Pending)
    );
}

#[test]
fn closing_the_launcher_while_claude_closes_moves_nothing_and_opens_claude_again() {
    let flow = make_flow("close-during-close", WorldOpts::default());
    let (closed_tx, closed_rx) = std::sync::mpsc::channel();
    let closed_rx = Arc::new(Mutex::new(closed_rx));
    let closer = Arc::downgrade(&flow);
    let still_waiting = Arc::clone(&closed_rx);
    flow.sys.state.lock().unwrap().in_use_hook = Some(Box::new(move |_, _| {
        let waiting = closer.upgrade().unwrap();
        let tx = closed_tx.clone();
        std::thread::spawn(move || {
            waiting.cancel_and_wait_for_close();
            tx.send(()).unwrap();
        });
        let early = still_waiting
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_millis(500)); // enough for that thread to begin on a busy PC
        assert!(early.is_err(), "closing waits for the start");
        Ok(false)
    }));
    assert_eq!(
        flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
        Err(ActionError::Pending)
    );
    closed_rx
        .lock()
        .unwrap()
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    assert!(!flow.sys.paths.marker_file().exists());
    assert_eq!(flow.sys.phases(), vec!["starting:closing"]);
    assert_eq!(
        fs::read_to_string(flow.sys.slot.join("main.txt")).unwrap(),
        "MAIN"
    );
    assert_eq!(flow.sys.launches(), 1, "the main Claude comes back");
}

// 1.0.6 lesson 4: the wait for the first window stays over after NotSaved, or it would open a second Claude.
#[test]
fn lesson_4_an_old_window_wait_does_not_come_back_after_not_saved() {
    let flow = make_flow("old-window-wait", WorldOpts::default());
    let hooks: Arc<Mutex<Option<(OpenAgainFn, IsStaleFn)>>> = Arc::new(Mutex::new(None));
    let hooks_c = Arc::clone(&hooks);
    {
        let mut g = flow.sys.state.lock().unwrap();
        g.has_window_wait = true;
        g.focus_hook = Some(Arc::new(move |again, stale| {
            *hooks_c.lock().unwrap() = Some((again, stale));
        }));
    }
    assert_eq!(
        flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
        Ok(())
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while !flow.sys.logs().iter().any(|l| l.contains("account keys")) {
        assert!(Instant::now() < deadline, "no baseline");
        std::thread::sleep(Duration::from_millis(5));
    }
    let (open_again, is_stale) = hooks.lock().unwrap().clone().unwrap();
    assert!(!is_stale());

    flow.sys.blank_claude();
    fs::write(flow.sys.cookie_file(), "startup").unwrap();
    flow.sys.write_keys();
    flow.poll();
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::NotSaved));
    assert!(is_stale(), "the first window wait must stay over");
    let launches = flow.sys.launches();
    open_again();
    assert_eq!(flow.sys.launches(), launches);
    flow.cancel();
}

#[cfg(target_os = "windows")]
#[test]
fn a_link_in_the_main_folders_place_stops_the_start_before_claude_is_closed() {
    let flow = make_flow("slot-link", WorldOpts::default());
    let real = flow.sys.slot.with_file_name("Claude-elsewhere");
    fs::rename(&flow.sys.slot, &real).unwrap();
    junction(&flow.sys.slot, &real);
    assert_eq!(
        flow.start(&flow.sys.slot_str(), flow.sys.account(true)),
        Err(ActionError::Folder)
    );
    assert!(flow.sys.calls().is_empty(), "{:?}", flow.sys.calls());
    assert!(real.join("main.txt").exists());
}

// Médio 5: poll, confirm, finish_by_hand and wait_longer all return early while g.starting is true.
#[test]
fn medio_5_poll_confirm_finish_by_hand_and_wait_longer_ignore_while_starting() {
    let flow = make_flow(
        "medio5-starting",
        WorldOpts {
            main_running: false,
            ..WorldOpts::default()
        },
    );
    let in_launch = Arc::new(Barrier::new(2));
    let rel_launch = Arc::new(Barrier::new(2));
    let b_in = Arc::clone(&in_launch);
    let b_rel = Arc::clone(&rel_launch);
    let st_c = Arc::clone(&flow.sys.state);
    flow.sys.state.lock().unwrap().launch_hook = Some(Box::new(move || {
        // At this point inside start(): g.starting == true AND g.marker == Some(marker)!
        b_in.wait();
        b_rel.wait();
        let mut g = st_c.lock().unwrap();
        g.launches += 1;
        g.pids = vec![22];
        Ok(())
    }));

    let f_start = Arc::clone(&flow);
    let slot_s = flow.sys.slot_str();
    let acc = flow.sys.account(true);
    let t_start = std::thread::spawn(move || f_start.start(&slot_s, acc));
    in_launch.wait();

    // Put keys + cookie on disk so any unguarded method would try to finish!
    flow.sys.blank_claude();
    fs::write(flow.sys.cookie_file(), "claude.ai sessionKey premature").unwrap();
    flow.sys.write_keys();

    flow.poll();
    let f_c = Arc::clone(&flow);
    let confirm_done = Arc::new((Mutex::new(false), Condvar::new()));
    let cd_c = Arc::clone(&confirm_done);
    let t_confirm = std::thread::spawn(move || {
        f_c.confirm();
        let (m, cv) = &*cd_c;
        *m.lock().unwrap() = true;
        cv.notify_all();
    });
    {
        let (m, cv) = &*confirm_done;
        let (g, _) = cv
            .wait_timeout_while(m.lock().unwrap(), Duration::from_millis(300), |done| !*done)
            .unwrap();
        assert!(
            *g,
            "confirm() must return immediately while g.starting is true instead of waiting"
        );
    }
    t_confirm.join().unwrap();
    flow.finish_by_hand();
    flow.wait_longer();

    assert!(
        flow.sys.calls().is_empty(),
        "no method may close Claude while g.starting is true: {:?}",
        flow.sys.calls()
    );
    assert!(
        !flow.sys.card.exists(),
        "no method may adopt/move session while g.starting is true"
    );
    assert!(
        !flow
            .sys
            .phases()
            .iter()
            .any(|p| matches!(p.as_str(), "checking" | "notFound" | "saving" | "done")),
        "no detection/finish status while g.starting is true: {:?}",
        flow.sys.phases()
    );

    rel_launch.wait();
    assert_eq!(t_start.join().unwrap(), Ok(()));
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::Waiting));
    flow.cancel();
}

// Médio 6: 1.0.6 parity — recover_at_startup reopens Main after Restore/Adopted when main_was_running;
// run_start_sign_in writes sign-in-check.log.
#[test]
fn medio_6_startup_recovery_reopens_main_only_on_clean_restore_or_adopted_when_main_was_running() {
    use super::test_world::{profile, World};

    for (case_name, state, main_was_running, close_ok, expect_reopen) in [
        ("restore-main-running", State::SigningIn, true, true, true),
        ("restore-main-closed", State::SigningIn, false, true, false),
        ("adopted-main-running", State::Adopted, true, true, true),
        ("adopted-main-closed", State::Adopted, false, true, false),
        ("failed-main-running", State::SigningIn, true, false, false),
    ] {
        let world = World::new(&format!("m6-{case_name}"));
        let mut marker = world.marker(true, true);
        marker.main_was_running = main_was_running;
        world.save_marker(&marker, state);
        fs::create_dir_all(Path::new(&marker.stash).parent().unwrap()).unwrap();
        fs::rename(&world.slot, &marker.stash).unwrap();
        if state == State::Adopted {
            profile(&world.card, "NEW");
        } else {
            profile(&world.slot, "NEW");
        }
        *world.programs.close.borrow_mut() = Ok(close_ok);

        let reopened = AtomicUsize::new(0);
        let notified = AtomicUsize::new(0);
        world.flow(|ops| {
            recover_at_startup_with(
                ops,
                true,
                |_, _, _| false, // Restore
                || {
                    reopened.fetch_add(1, Ordering::SeqCst);
                },
                |_| panic!("must not continue"),
                |_| {
                    notified.fetch_add(1, Ordering::SeqCst);
                },
            );
        });
        assert_eq!(
            reopened.load(Ordering::SeqCst),
            usize::from(expect_reopen),
            "{case_name}"
        );
        assert_eq!(
            notified.load(Ordering::SeqCst),
            usize::from(!close_ok),
            "{case_name}"
        );
    }

    // No marker at all -> never reopens Main.
    let clean = World::new("m6-no-marker");
    let reopened = AtomicUsize::new(0);
    clean.flow(|ops| {
        recover_at_startup_with(
            ops,
            true,
            |_, _, _| false,
            || {
                reopened.fetch_add(1, Ordering::SeqCst);
            },
            |_| panic!("must not continue"),
            |_| panic!("no notice expected"),
        );
    });
    assert_eq!(reopened.load(Ordering::SeqCst), 0);
}

#[test]
fn medio_6_run_start_sign_in_writes_sign_in_check_log() {
    let flow = make_flow(
        "medio6-check-log",
        WorldOpts {
            main_running: false,
            ..WorldOpts::default()
        },
    );
    let accounts = AccountsState::new(
        &flow.sys.config.current(),
        flow.sys.config.photos_dir(),
        Instant::now(),
    );
    let live_slot = LiveSignInSlot::new();
    let log = TimingsLog::new(flow.sys.root.join("timings.log"));
    let log_path = PathBuf::from(flow.sys.config.sign_in_log_path());
    assert!(!log_path.exists());

    // 1. No default profile found -> still writes sign-in-check.log explaining what was checked.
    let err = run_start_sign_in_with(
        true,
        &flow.sys.config,
        &accounts,
        Some(&flow),
        &live_slot,
        &log,
        SignInTarget::New {
            label: "Work".into(),
            email: "johndoe@email.com".into(),
            real_name: "".into(),
        },
        fake_claude_lookup,
        |_, _, _| DefaultProfile::for_test(None, vec!["no cookies found".into()]),
        |_, _| Ok(false),
        |_| {},
        || {},
    );
    assert_eq!(err, Some(ActionError::NoProfile));
    let text_missing = fs::read_to_string(&log_path).expect("sign-in-check.log must be written");
    assert!(
        text_missing.contains("no cookies found"),
        "log must include lookup details: {text_missing}"
    );

    // 2. Profile found -> overwrites sign-in-check.log with the resolved slot.
    let slot_s = flow.sys.slot_str();
    let slot_c = slot_s.clone();
    let ok = run_start_sign_in_with(
        true,
        &flow.sys.config,
        &accounts,
        Some(&flow),
        &live_slot,
        &log,
        SignInTarget::New {
            label: "Work".into(),
            email: "johndoe@email.com".into(),
            real_name: "".into(),
        },
        fake_claude_lookup,
        move |_, _, _| fake_profile_found(Some(slot_c)),
        |_, _| Ok(false),
        |_| {},
        || {},
    );
    assert_eq!(ok, None);
    let text_found = fs::read_to_string(&log_path).expect("sign-in-check.log must exist");
    assert!(
        text_found.contains(&slot_s),
        "log must include resolved slot: {text_found}"
    );
    flow.cancel();
    live_slot.clear();
}

// Médio 8: thread spawn failures fall back safely (window-wait captures baseline; poller resets flag).
#[test]
fn medio_8_thread_spawn_failures_capture_baseline_and_reset_poller_running() {
    // Part A: window-wait thread spawn fails -> baseline is still captured synchronously so
    // poll() and confirm() keep working and never hang on !baseline_set.
    let mut opts = WorldOpts::default();
    opts.timings.check = Duration::from_millis(20);
    opts.timings.poll = Duration::from_millis(10);
    let flow = make_flow("medio8-winwait-err", opts);
    let slot_c = flow.sys.slot.clone();
    let st_c = Arc::clone(&flow.sys.state);
    {
        let mut g = flow.sys.state.lock().unwrap();
        g.has_window_wait = true;
        g.fail_spawn_window_wait = true;
        g.launch_hook = Some(Box::new(move || {
            let mut sg = st_c.lock().unwrap();
            sg.launches += 1;
            sg.pids = vec![22];
            drop(sg);
            fs::create_dir_all(slot_c.join("Network")).unwrap();
            fs::write(
                slot_c.join("config.json"),
                r#"{"locale":"en","lastKnownAccountUuid":null}"#,
            )
            .unwrap();
            Ok(())
        }));
    }
    let account = flow.sys.account(true);
    assert_eq!(flow.start(&flow.sys.slot_str(), account.clone()), Ok(()));
    assert!(flow
        .sys
        .logs()
        .iter()
        .any(|l| l.contains("could not watch the sign-in window")));
    assert!(flow
        .sys
        .logs()
        .iter()
        .any(|l| l.contains("account keys when the window opened: lastKnownAccountUuid")));

    // Baseline captured: startup key alone does not finish, confirm() returns NotFound (no hang!).
    flow.poll();
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::Waiting));
    flow.confirm();
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::NotFound));

    // A new key finishes cleanly.
    fs::write(flow.sys.cookie_file(), "claude.ai sessionKey ok").unwrap();
    fs::write(
        flow.sys.config_file(),
        r#"{"locale":"en","lastKnownAccountUuid":"a","oauth:tokenCacheV2":"b"}"#,
    )
    .unwrap();
    flow.poll();
    assert_eq!(flow.sys.last_status(), Some(SignInStatus::Done { account }));

    // Part B: poller spawn failure resets poller_running so a retry can spawn the poller.
    let flow2 = make_flow(
        "medio8-poller-err",
        WorldOpts {
            main_running: false,
            ..WorldOpts::default()
        },
    );
    assert_eq!(
        flow2.start(&flow2.sys.slot_str(), flow2.sys.account(true)),
        Ok(())
    );
    let poller_running = Arc::new(AtomicBool::new(false));
    ensure_poller_with(&flow2, &poller_running, Duration::from_millis(10), |_| {
        Err(io::Error::other("simulated OS thread limit"))
    });
    assert!(
        !poller_running.load(Ordering::SeqCst),
        "poller_running must reset to false on spawn Err"
    );
    let spawned = Arc::new(AtomicBool::new(false));
    let sp_c = Arc::clone(&spawned);
    ensure_poller_with(&flow2, &poller_running, Duration::from_millis(10), |_| {
        sp_c.store(true, Ordering::SeqCst);
        Ok(())
    });
    assert!(
        spawned.load(Ordering::SeqCst),
        "subsequent ensure_poller must be able to spawn after previous Err"
    );
    flow2.cancel();
}

// Médio 9: abort_main_in_slot deletes nothing and keeps marker if stash reappeared, and only moves
// `.launcher-old` when the card folder is free.
#[test]
fn medio_9_abort_main_in_slot_protects_reappeared_stash_and_checks_card_free_for_old_folder() {
    use super::test_world::{profile, World};

    // Case 1: stash reappeared -> must NOT delete slot or stash, fails and keeps marker.
    let world = World::new("m9-stash-back").with_card();
    let marker = world.marker(false, true);
    world.save_marker(&marker, State::Moving);
    fs::create_dir_all(Path::new(&marker.stash).parent().unwrap()).unwrap();
    profile(Path::new(&marker.stash), "STASH");
    fs::rename(&world.card, world.beside_card(".launcher-old")).unwrap();

    let status = world.flow(|ops| ops.abort_main_in_slot(marker.clone()));
    assert_eq!(
        status,
        SignInStatus::Failed {
            stash_path: Some(marker.stash.clone()),
        }
    );
    assert!(
        world.paths.marker_file().exists(),
        "marker must stay when stash reappeared"
    );
    assert_eq!(
        super::test_world::owner(&world.slot).as_deref(),
        Some("MAIN"),
        "slot must NEVER be deleted by abort_main_in_slot"
    );
    assert_eq!(
        super::test_world::owner(Path::new(&marker.stash)).as_deref(),
        Some("STASH"),
        "reappeared stash must NEVER be deleted by abort_main_in_slot"
    );
    assert_eq!(
        super::test_world::owner(&world.beside_card(".launcher-old")).as_deref(),
        Some("OLD"),
        ".launcher-old must stay untouched on failure"
    );

    // Case 2: stash is gone, `.launcher-old` exists, card folder is in use -> refuses and keeps marker.
    let world2 = World::new("m9-old-busy").with_card();
    let marker2 = world2.marker(false, true);
    world2.save_marker(&marker2, State::Moving);
    fs::rename(&world2.card, world2.beside_card(".launcher-old")).unwrap();
    *world2.programs.in_use.borrow_mut() = Ok(true);

    let status_busy = world2.flow(|ops| ops.abort_main_in_slot(marker2.clone()));
    assert_eq!(status_busy, SignInStatus::Failed { stash_path: None });
    assert!(
        world2.paths.marker_file().exists(),
        "marker stays while .launcher-old folder is busy"
    );
    assert!(!world2.card.exists());
    assert!(world2.beside_card(".launcher-old").exists());

    // Case 3: card folder becomes free (even with Main Claude running on its own slot!) -> restores `.launcher-old`.
    *world2.programs.in_use.borrow_mut() = Ok(false);
    world2.programs.main_running.set(true);
    let status_free = world2.flow(|ops| ops.abort_main_in_slot(marker2));
    assert_eq!(status_free, SignInStatus::Failed { stash_path: None });
    assert!(!world2.paths.marker_file().exists());
    assert_eq!(
        super::test_world::owner(&world2.card).as_deref(),
        Some("OLD")
    );
    assert_eq!(
        super::test_world::owner(&world2.slot).as_deref(),
        Some("MAIN")
    );
}

// Médio 10: prove run_start_sign_in and recover_at_startup refuse when SIGN_IN_ENABLED is false.
#[test]
fn medio_10_disabled_switch_refuses_run_start_sign_in_and_recover_at_startup() {
    use super::test_world::{profile, World};

    assert!(!sign_in_enabled());

    // 1. run_start_sign_in with sign_in_enabled() returns NoProfile before touching lookups or locks.
    let flow = make_flow(
        "medio10-switch-start",
        WorldOpts {
            main_running: false,
            ..WorldOpts::default()
        },
    );
    let accounts = AccountsState::new(
        &flow.sys.config.current(),
        flow.sys.config.photos_dir(),
        Instant::now(),
    );
    let live_slot = LiveSignInSlot::new();
    let log = TimingsLog::new(flow.sys.root.join("timings.log"));
    let err = run_start_sign_in_with(
        sign_in_enabled(),
        &flow.sys.config,
        &accounts,
        Some(&flow),
        &live_slot,
        &log,
        SignInTarget::New {
            label: "Work".into(),
            email: "johndoe@email.com".into(),
            real_name: "".into(),
        },
        || panic!("find_claude must not run when SIGN_IN_ENABLED is false"),
        |_, _, _| panic!("resolve_profile must not run when SIGN_IN_ENABLED is false"),
        |_, _| panic!("is_card_running must not run when SIGN_IN_ENABLED is false"),
        |_| panic!("must not reach flow.start when SIGN_IN_ENABLED is false"),
        || panic!("must not start poller when SIGN_IN_ENABLED is false"),
    );
    assert_eq!(err, Some(ActionError::NoProfile));
    assert!(!live_slot.is_active());
    assert!(!flow.is_active());

    // 2. recover_at_startup with sign_in_enabled() refuses Continue even when stash is proven real
    // and the ask callback tries to return true.
    let world = World::new("medio10-switch-recover");
    let marker = world.marker(true, true);
    world.save_marker(&marker, State::SigningIn);
    fs::create_dir_all(Path::new(&marker.stash).parent().unwrap()).unwrap();
    fs::rename(&world.slot, &marker.stash).unwrap();
    profile(&world.slot, "NEW");
    assert!(can_continue(&marker), "precondition: marker is continuable");

    let offered_continue = AtomicBool::new(true);
    let saw_restore_only_text = AtomicBool::new(false);
    let resumed = AtomicUsize::new(0);
    world.flow(|ops| {
        recover_at_startup_with(
            ops,
            sign_in_enabled(),
            |_, body, offer| {
                offered_continue.store(offer, Ordering::SeqCst);
                saw_restore_only_text.store(
                    body.contains("Press OK to restore it now."),
                    Ordering::SeqCst,
                );
                true // even if dialog tried to return Continue, disabled switch forces Restore!
            },
            || {},
            |_| {
                resumed.fetch_add(1, Ordering::SeqCst);
                None
            },
            |n| panic!("unexpected failure notice: {n:?}"),
        );
    });
    assert!(
        !offered_continue.load(Ordering::SeqCst),
        "Continue must not be offered when SIGN_IN_ENABLED is false"
    );
    assert!(saw_restore_only_text.load(Ordering::SeqCst));
    assert_eq!(resumed.load(Ordering::SeqCst), 0);
    assert_eq!(
        super::test_world::owner(&world.slot).as_deref(),
        Some("MAIN"),
        "Main profile must be restored instead of continued"
    );
    assert!(!world.paths.marker_file().exists());
}

// Detail: moved_by_1_0_x read error must NEVER allow Continue.
#[cfg(target_os = "windows")]
#[test]
fn detail_moved_by_1_0_x_read_error_refuses_continue() {
    let flow = make_flow(
        "detail-10x-err",
        WorldOpts {
            main_running: false,
            ..WorldOpts::default()
        },
    );
    // Version-1 SigningIn marker with stash in launcher's stash_root (real dir, reachable) and
    // reachable card, while slot's parent (`Claude-Data`) is disconnected so `exists(&marker.slot)`
    // inside `moved_by_1_0_x` returns Err!
    fs::create_dir_all(flow.sys.paths.stash_root()).unwrap();
    fs::rename(&flow.sys.slot, flow.sys.stash()).unwrap();
    let mut marker = Marker::new(
        &flow.sys.paths,
        &flow.sys.slot_str(),
        true,
        flow.sys.account(true),
        false,
        1,
    )
    .unwrap();
    marker.version = 1;
    write_marker_file(&flow, &marker);

    let claude_data = flow.sys.slot.parent().unwrap().to_path_buf();
    let away = disconnect(&claude_data);

    assert!(
        moved_by_1_0_x(&marker).is_err(),
        "precondition: moved_by_1_0_x must error when slot's drive is disconnected"
    );
    assert!(
        !can_continue(&marker),
        "can_continue must return false when moved_by_1_0_x returns Err"
    );

    let programs = super::test_world::FakePrograms {
        close: std::cell::RefCell::new(Ok(true)),
        in_use: std::cell::RefCell::new(Ok(false)),
        main_running: std::cell::Cell::new(false),
        closed: std::cell::Cell::new(0),
    };
    let ops = super::SignIn {
        paths: &flow.sys.paths,
        disk: &flow.sys.disk,
        programs: &programs,
        save_card: &|_| Ok(()),
        log: &|_| {},
    };
    let asked = AtomicUsize::new(0);
    let outcome = recover_pending(&ops, &|_, _| {
        asked.fetch_add(1, Ordering::SeqCst);
        RecoveryChoice::Continue
    });
    assert!(
        !matches!(outcome, StartupOutcome::Continue(_)),
        "recover_pending must never return Continue when moved_by_1_0_x errors"
    );
    assert_eq!(asked.load(Ordering::SeqCst), 0);

    reconnect(&claude_data, &away);
}
