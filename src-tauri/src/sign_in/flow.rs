// Sign-in state machine (docs/WINDOWS.md §4, ported from src/main/signInFlow.ts on main).
// Orchestrates closing Main Claude, setting the Main profile aside via `SignIn`, launching a
// clean sign-in Claude with `launch_until_window`, detecting sign-in (account keys + cookie write),
// manual confirm/finish/wait-longer, cancel, and startup recovery (Restore / Continue).
//
// Invariants enforced here on top of `SignIn`:
// - All pre-close checks (marker, leftovers, free disk space, stash slot free even of loose files,
//   card drive reachable, same volume) run BEFORE closing Main Claude.
// - Any failure after closing Main Claude (in_use, unreadable slot, marker write, stash rename)
//   reopens Main Claude if it had a visible window.
// - A newly-appeared Main Claude PID during start-close stops immediately with `Reopened` without
//   ending the reopened Claude or stashing anything.
// - The second launch (`open_again`) never fires once the sign-in is closing/finishing or superseded;
//   both `finish` and `cancel` wait for any in-flight `open_again` before closing Claude or moving folders.
// - Without a proven stash (`slot_is_throwaway`), `finish` never closes Claude or moves the slot.
// - Startup `Continue` is accepted ONLY when the Main profile is proven set aside as a real folder.
// - `Cancel` during `start` waits for `start` to settle (F15 T2); `Cancel` while finishing is ignored
//   and `cancel_and_wait_for_close` waits until finishing settles (F15 T6).
// - Transient process query errors during `finish` retry before failing safely with marker kept (F15 T7).
// - Sign in again's not-signed-in guard resets `cookie_base` before reopening Claude so `Wait longer`
//   never force-ends again until a new cookie write occurs after the reopen (F15 T11, T17).
use std::collections::VecDeque;
use std::io;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::ThreadId;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::api::{ActionError, MarkerAccount, SignInStatus, StartStep};
use crate::claude::cookies::{
    cookie_db_stats, profile_account_keys, profile_ever_signed_in, profile_new_account_key,
};
use crate::claude::profile::STASH_SUFFIX;
use crate::claude::SelectedProcess;

use super::disk::{exists, real_dir_exists, Disk};
use super::marker::{self, Marker, MarkerRead, Paths};
use super::{can_continue, set_aside_folders, Programs, RecoveryChoice, SignIn};

pub const DEFAULT_MIN_FREE_BYTES: u64 = 500 * 1024 * 1024;
pub const DEFAULT_GRACEFUL: Duration = Duration::from_secs(1);
pub const DEFAULT_EXIT_POLL: Duration = Duration::from_millis(250);
pub const DEFAULT_CLOSE_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_POLL: Duration = Duration::from_millis(500);
pub const DEFAULT_COOKIE_WAIT: Duration = Duration::from_secs(45);
pub const DEFAULT_COOKIE_POLL: Duration = Duration::from_millis(500);
pub const DEFAULT_COOKIE_SETTLE: Duration = Duration::from_secs(1);
pub const DEFAULT_CHECK: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy)]
pub struct FlowTimings {
    pub min_free_bytes: u64,
    pub graceful: Duration,
    pub exit_poll: Duration,
    pub close_timeout: Duration,
    pub poll: Duration,
    pub cookie_wait: Duration,
    pub cookie_poll: Duration,
    pub cookie_settle: Duration,
    pub check: Duration,
}

impl Default for FlowTimings {
    fn default() -> Self {
        Self {
            min_free_bytes: DEFAULT_MIN_FREE_BYTES,
            graceful: DEFAULT_GRACEFUL,
            exit_poll: DEFAULT_EXIT_POLL,
            close_timeout: DEFAULT_CLOSE_TIMEOUT,
            poll: DEFAULT_POLL,
            cookie_wait: DEFAULT_COOKIE_WAIT,
            cookie_poll: DEFAULT_COOKIE_POLL,
            cookie_settle: DEFAULT_COOKIE_SETTLE,
            check: DEFAULT_CHECK,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultWindows {
    pub pids: Vec<u32>,
    pub visible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CloseResult {
    NotRunning,
    Graceful,
    Forced,
    Reopened,
    StillRunning,
}

impl CloseResult {
    fn log_label(self) -> &'static str {
        match self {
            Self::NotRunning => "not running",
            Self::Graceful => "graceful",
            Self::Forced => "forced",
            Self::Reopened => "reopened",
            Self::StillRunning => "still running",
        }
    }
}

struct CloseOpts {
    initial_pids: Option<Vec<u32>>,
    graceful: Duration,
    stop_on_new: bool,
    retry_query_errors: bool,
}

/// System hooks injected into `SignInFlow` (real Win32/Tauri in production, fakes in tests).
pub trait FlowSystem: Send + Sync + 'static {
    fn paths(&self) -> &Paths;
    fn disk(&self) -> &Disk;
    fn list_default_pids(&self) -> Result<Vec<u32>, String>;
    fn list_default_windows(&self) -> Result<DefaultWindows, String>;
    fn close_gracefully(&self, pids: &[u32]);
    /// What these Claude processes started, which may outlive them. Read while they still run.
    fn helpers(&self, pids: &[u32]) -> Vec<SelectedProcess>;
    /// Ends what a Claude that closed left running. Returns how many had to be ended.
    fn end_helpers(&self, helpers: &[SelectedProcess]) -> usize;
    /// Force-ends default-profile processes. When `only_main_pids` is `Some`, only those main PIDs
    /// and their verified descendants may be ended (never a newly-reopened Main Claude).
    fn kill_default(&self, only_main_pids: Option<&[u32]>) -> Result<(), String>;
    fn is_alive(&self, pid: u32) -> bool;
    fn in_use(&self, main: bool, dirs: &[&str]) -> Result<bool, String>;
    fn launch_default(&self) -> Result<(), String>;
    /// When false, the baseline is captured synchronously right after launch without spawning a
    /// background window-wait thread.
    fn has_window_wait(&self) -> bool {
        true
    }
    /// Spawns the background window-wait thread. Overridable in tests to simulate spawn failures.
    fn spawn_window_wait(&self, task: Box<dyn FnOnce() + Send + 'static>) -> io::Result<()> {
        std::thread::Builder::new()
            .name("sign-in-window-wait".to_string())
            .spawn(task)
            .map(|_| ())
    }
    fn focus_default(
        &self,
        open_again: Arc<dyn Fn() + Send + Sync>,
        is_stale: Arc<dyn Fn() -> bool + Send + Sync>,
    );
    fn save_card(&self, account: &MarkerAccount) -> Result<(), String>;
    fn on_status(&self, status: SignInStatus);
    fn log(&self, line: String);
    fn sleep(&self, dur: Duration);
    fn now(&self) -> Duration;
    fn started_at_unix_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }
}

#[derive(Default)]
struct FlowState {
    starting: bool,
    /// The launcher is closing: no sign-in may begin any more.
    closing: bool,
    marker: Option<Marker>,
    session_id: u64,
    busy: bool,
    checking: bool,
    not_saved: bool,
    cookie_base: Option<String>,
    window_cookies: Option<String>,
    baseline: Vec<String>,
    baseline_set: bool,
    window_wait: u64,
    opening_again: bool,
    current_status: Option<SignInStatus>,
    last_outcome: Option<SignInStatus>,
    /// FIFO queue serializing state transitions with `sys.on_status` delivery so stale statuses
    /// (e.g. `Checking` / `NotFound`) can never be emitted after `Saving` / `NotSaved` / `Cancelled`.
    pending_statuses: VecDeque<(u64, SignInStatus)>,
    status_seq: u64,
    drained_seq: u64,
    draining_thread: Option<ThreadId>,
}

impl FlowState {
    /// Something still runs, or the page was not told everything yet.
    fn is_unsettled(&self) -> bool {
        self.starting
            || self.busy
            || self.draining_thread.is_some()
            || !self.pending_statuses.is_empty()
    }

    fn reset_active(&mut self) {
        self.marker = None;
        self.session_id = self.session_id.wrapping_add(1);
        self.checking = false;
        self.not_saved = false;
        self.cookie_base = None;
        self.window_cookies = None;
        self.baseline.clear();
        self.baseline_set = true;
        self.window_wait = self.window_wait.wrapping_add(1);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FinishOrigin {
    Auto,
    Confirm,
    Hand,
    WaitLonger,
}

pub struct SignInFlow<S: FlowSystem> {
    pub sys: S,
    pub timings: FlowTimings,
    state: Mutex<FlowState>,
    cv: Condvar,
}

fn is_final_status(status: &SignInStatus) -> bool {
    matches!(
        status,
        SignInStatus::Done { .. } | SignInStatus::Cancelled | SignInStatus::Failed { .. }
    )
}

fn div_ceil_duration(total: Duration, step: Duration) -> usize {
    let step_ns = step.as_nanos().max(1);
    total.as_nanos().div_ceil(step_ns) as usize
}

/// Holds the start of a sign-in from before the slow lookups until it settles.
pub(super) struct StartingGuard<'a, S: FlowSystem> {
    flow: &'a SignInFlow<S>,
    armed: bool,
}

impl<'a, S: FlowSystem> StartingGuard<'a, S> {
    fn new(flow: &'a SignInFlow<S>) -> Self {
        Self { flow, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl<S: FlowSystem> Drop for StartingGuard<'_, S> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut g = self.flow.lock();
        g.starting = false;
        if g.marker.is_none() {
            g.current_status = None;
        }
        self.flow.cv.notify_all();
    }
}

struct BusyGuard<'a, S: FlowSystem> {
    flow: &'a SignInFlow<S>,
    armed: bool,
}

impl<'a, S: FlowSystem> BusyGuard<'a, S> {
    fn new(flow: &'a SignInFlow<S>) -> Self {
        Self { flow, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl<S: FlowSystem> Drop for BusyGuard<'_, S> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut g = self.flow.lock();
        g.busy = false;
        self.flow.cv.notify_all();
    }
}

struct CheckingGuard<'a, S: FlowSystem> {
    flow: &'a SignInFlow<S>,
    session_id: u64,
    armed: bool,
}

impl<'a, S: FlowSystem> CheckingGuard<'a, S> {
    fn new(flow: &'a SignInFlow<S>, session_id: u64) -> Self {
        Self {
            flow,
            session_id,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl<S: FlowSystem> Drop for CheckingGuard<'_, S> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut g = self.flow.lock();
        if g.session_id == self.session_id {
            g.checking = false;
            self.flow.cv.notify_all();
        }
    }
}

struct OpeningAgainGuard<S: FlowSystem> {
    flow: Arc<SignInFlow<S>>,
}

impl<S: FlowSystem> Drop for OpeningAgainGuard<S> {
    fn drop(&mut self) {
        let mut g = self.flow.lock();
        g.opening_again = false;
        self.flow.cv.notify_all();
    }
}

struct FlowPrograms<'a, S: FlowSystem> {
    flow: &'a SignInFlow<S>,
    graceful_on_close: bool,
}

impl<S: FlowSystem> Programs for FlowPrograms<'_, S> {
    fn close_main(&self) -> Result<bool, String> {
        let graceful = if self.graceful_on_close {
            self.flow.timings.graceful
        } else {
            Duration::ZERO
        };
        match self.flow.close_default(CloseOpts {
            initial_pids: None,
            graceful,
            stop_on_new: false,
            retry_query_errors: false,
        })? {
            CloseResult::NotRunning | CloseResult::Graceful | CloseResult::Forced => Ok(true),
            CloseResult::Reopened | CloseResult::StillRunning => Ok(false),
        }
    }

    fn in_use(&self, main: bool, dirs: &[&str]) -> Result<bool, String> {
        self.flow.sys.in_use(main, dirs)
    }
}

impl<S: FlowSystem> SignInFlow<S> {
    pub fn new(sys: S, timings: FlowTimings) -> Arc<Self> {
        Arc::new(Self {
            sys,
            timings,
            state: Mutex::new(FlowState {
                baseline_set: true,
                ..FlowState::default()
            }),
            cv: Condvar::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, FlowState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// True from the very first step of `start()` until the sign-in settles (`Done`, `Cancelled`, `Failed`).
    pub fn is_active(&self) -> bool {
        let g = self.lock();
        g.starting || g.busy || g.marker.is_some()
    }

    pub fn current_status(&self) -> Option<SignInStatus> {
        self.lock().current_status.clone()
    }

    pub fn last_outcome(&self) -> Option<SignInStatus> {
        self.lock().last_outcome.clone()
    }

    fn folder_ops<T>(&self, graceful_on_close: bool, run: impl FnOnce(&SignIn) -> T) -> T {
        let programs = FlowPrograms {
            flow: self,
            graceful_on_close,
        };
        let save = |account: &MarkerAccount| self.sys.save_card(account);
        let log = |line: String| self.sys.log(line);
        run(&SignIn {
            paths: self.sys.paths(),
            disk: self.sys.disk(),
            programs: &programs,
            save_card: &save,
            log: &log,
        })
    }

    fn enqueue_status_locked(g: &mut FlowState, status: SignInStatus) -> u64 {
        if is_final_status(&status) {
            g.current_status = None;
            g.last_outcome = Some(status.clone());
        } else {
            g.current_status = Some(status.clone());
        }
        g.status_seq += 1;
        let seq = g.status_seq;
        g.pending_statuses.push_back((seq, status));
        seq
    }

    fn drain_statuses_up_to(&self, target_seq: u64) {
        let me = std::thread::current().id();
        let mut drained_any = false;
        loop {
            let next = {
                let mut g = self.lock();
                if g.draining_thread == Some(me) {
                    // Re-entrant call from inside `sys.on_status` on the same thread:
                    // the outer frame drains all newly enqueued statuses right after returning.
                    return;
                }
                if g.draining_thread.is_some() {
                    if g.drained_seq >= target_seq {
                        return;
                    }
                    drop(self.cv.wait(g).unwrap_or_else(|e| e.into_inner()));
                    continue;
                }
                if g.pending_statuses.is_empty() && (drained_any || g.drained_seq >= target_seq) {
                    return;
                }
                let Some((seq, status)) = g.pending_statuses.pop_front() else {
                    return;
                };
                g.draining_thread = Some(me);
                (seq, status)
            };
            drained_any = true;
            struct DrainGuard<'a, S: FlowSystem> {
                flow: &'a SignInFlow<S>,
                seq: u64,
            }
            impl<S: FlowSystem> Drop for DrainGuard<'_, S> {
                fn drop(&mut self) {
                    let mut g = self.flow.lock();
                    if self.seq > g.drained_seq {
                        g.drained_seq = self.seq;
                    }
                    g.draining_thread = None;
                    self.flow.cv.notify_all();
                }
            }
            let guard = DrainGuard {
                flow: self,
                seq: next.0,
            };
            self.sys.on_status(next.1);
            drop(guard);
        }
    }

    fn emit_status(&self, status: SignInStatus) {
        let seq = {
            let mut g = self.lock();
            Self::enqueue_status_locked(&mut g, status)
        };
        self.drain_statuses_up_to(seq);
    }

    fn emit_status_if(&self, check: impl FnOnce(&FlowState) -> bool, status: SignInStatus) -> bool {
        let seq = {
            let mut g = self.lock();
            if !check(&g) {
                return false;
            }
            Self::enqueue_status_locked(&mut g, status)
        };
        self.drain_statuses_up_to(seq);
        true
    }

    fn step(&self, step: StartStep) {
        self.emit_status(SignInStatus::Starting { step });
    }

    fn log_since(&self, what: &str, since: Duration) {
        let elapsed = self.sys.now().saturating_sub(since).as_millis();
        self.sys.log(format!("{what}: {elapsed} ms"));
    }

    fn reopen_main_if_needed(&self, main_was_running: bool) {
        if main_was_running {
            let _ = self.sys.launch_default();
        }
    }

    // ---------- Start (steps 1-4) ----------

    /// Taken before the slow lookups, so closing the launcher waits for a start that is still looking
    /// Claude up (F15 T2). `None` while another sign-in is active or the launcher is closing.
    pub(super) fn reserve_start(&self) -> Option<StartingGuard<'_, S>> {
        let mut g = self.lock();
        if g.closing || g.starting || g.busy || g.marker.is_some() {
            return None;
        }
        g.starting = true;
        g.last_outcome = None;
        Some(StartingGuard::new(self))
    }

    #[cfg(test)]
    pub fn start(self: &Arc<Self>, slot: &str, account: MarkerAccount) -> Result<(), ActionError> {
        let reserved = self.reserve_start().ok_or(ActionError::Pending)?;
        self.start_reserved(reserved, slot, account)
    }

    pub(super) fn start_reserved(
        self: &Arc<Self>,
        mut starting_guard: StartingGuard<'_, S>,
        slot: &str,
        account: MarkerAccount,
    ) -> Result<(), ActionError> {
        // The person closed the launcher during the lookups: nothing was touched yet, so nothing starts.
        if self.lock().closing {
            return Err(ActionError::Pending);
        }
        let t0 = self.sys.now();

        // 1. Validate paths and pre-check everything BEFORE closing Main Claude (1.0.6 lessons 1 & 2).
        let candidate = self.precheck_before_close(slot, &account)?;

        // Closed during the checks: still nothing touched.
        if self.lock().closing {
            return Err(ActionError::Pending);
        }

        // 2. Close Main Claude (graceful request, then force-end only initial default PIDs).
        self.step(StartStep::Closing);
        let found = match self.sys.list_default_windows() {
            Ok(found) => found,
            Err(err) => {
                self.sys
                    .log(format!("start: could not check running Claude: {err}"));
                return Err(ActionError::DefaultRunning);
            }
        };
        let main_was_running = !found.pids.is_empty() && found.visible;
        let main_desc = if found.pids.is_empty() {
            "not running"
        } else if found.visible {
            "running with a window"
        } else {
            "running hidden"
        };
        self.log_since(&format!("start: main Claude: {main_desc}"), t0);

        let closed = match self.close_default(CloseOpts {
            initial_pids: Some(found.pids),
            graceful: self.timings.graceful,
            stop_on_new: true,
            retry_query_errors: false,
        }) {
            Ok(res) => res,
            Err(err) => {
                self.sys
                    .log(format!("start: close main Claude: error ({err})"));
                return Err(ActionError::DefaultRunning);
            }
        };
        self.log_since(
            &format!("start: close main Claude: {}", closed.log_label()),
            t0,
        );
        match closed {
            CloseResult::Reopened => return Err(ActionError::Reopened),
            CloseResult::StillRunning => return Err(ActionError::DefaultRunning),
            CloseResult::NotRunning | CloseResult::Graceful | CloseResult::Forced => {}
        }

        // Something else still runs from the profile folder (e.g. Claude Code CLI): do not touch
        // anything, and give the person their Main Claude back (1.0.6 lesson 3).
        match self
            .sys
            .in_use(false, &[&candidate.slot, &candidate.account.profile_dir])
        {
            Ok(true) => {
                self.reopen_main_if_needed(main_was_running);
                return Err(ActionError::ProfileInUse);
            }
            Ok(false) => {}
            Err(err) => {
                self.sys
                    .log(format!("start: could not check programs in folder: {err}"));
                self.reopen_main_if_needed(main_was_running);
                return Err(ActionError::Folder);
            }
        }

        // Closed while Claude was closing, which takes seconds: the last moment with nothing to put back.
        if self.lock().closing {
            self.reopen_main_if_needed(main_was_running);
            return Err(ActionError::Pending);
        }

        // 3. Prepare clean profile: write marker and rename Main profile to stash.
        self.step(StartStep::Preparing);
        let t1 = self.sys.now();
        let started_at = self.sys.started_at_unix_ms();
        let marker = match self.folder_ops(true, |ops| {
            ops.set_aside_main(slot, account, main_was_running, started_at)
        }) {
            Ok(marker) => marker,
            Err(err) => {
                // Nothing moved: reopen Main Claude if it had a visible window (1.0.6 lesson 3).
                self.reopen_main_if_needed(main_was_running);
                return Err(err);
            }
        };

        let session_id = {
            let mut g = self.lock();
            g.session_id = g.session_id.wrapping_add(1);
            g.marker = Some(marker.clone());
            g.baseline.clear();
            g.baseline_set = false;
            g.window_cookies = None;
            g.cookie_base = None;
            g.not_saved = false;
            g.session_id
        };
        self.log_since(
            &format!(
                "start: prepare a clean profile (stashed: {})",
                marker.stashed
            ),
            t1,
        );

        // 4. Open clean default Claude for sign-in.
        self.step(StartStep::Opening);
        let t2 = self.sys.now();
        if let Err(err) = self.sys.launch_default() {
            self.sys
                .log(format!("start: could not open the default Claude: {err}"));
            self.stop_session(session_id);
            return Err(ActionError::LaunchFailed);
        }
        self.log_since("start: open the sign-in window", t2);

        // 5. Release `starting`, capture baseline once the sign-in window shows, and emit Waiting.
        let seq = {
            let mut g = self.lock();
            g.starting = false;
            starting_guard.disarm();
            self.cv.notify_all();
            Self::enqueue_status_locked(&mut g, SignInStatus::Waiting)
        };
        self.begin_window_wait(session_id, marker, true);
        self.log_since("start: total", t0);
        self.drain_statuses_up_to(seq);
        Ok(())
    }

    /// Runs every read-only check before Main Claude is closed (1.0.6 lessons 1 & 2).
    fn precheck_before_close(
        &self,
        slot: &str,
        account: &MarkerAccount,
    ) -> Result<Marker, ActionError> {
        let folder = |msg: String| {
            self.sys.log(format!("sign-in: could not start: {msg}"));
            ActionError::Folder
        };
        let io_folder = |err: std::io::Error| folder(err.to_string());
        let paths = self.sys.paths();
        let disk = self.sys.disk();

        // Validate slot and account paths (must be valid Main slot inside LOCALAPPDATA and card inside ClaudeProfiles).
        let candidate =
            Marker::new(paths, slot, false, account.clone(), false, 0).map_err(folder)?;

        // A link or a loose file in the Main folder's place could not be set aside.
        real_dir_exists(&candidate.slot).map_err(io_folder)?;
        // Pending marker or set-aside Main folder -> Pending without closing Claude.
        if marker::read(paths) != MarkerRead::Missing
            || exists(&format!("{}{STASH_SUFFIX}", candidate.slot)).map_err(io_folder)?
            || !set_aside_folders(paths).map_err(io_folder)?.is_empty()
        {
            return Err(ActionError::Pending);
        }
        // Even a loose file at the exact stash path (skipped by `set_aside_folders`) must stop start -> Folder.
        if exists(&candidate.stash).map_err(io_folder)? {
            return Err(folder(
                "the Main profile's waiting place is already taken".to_string(),
            ));
        }
        // Check card drive reachability (and that a new card's folder is not already taken).
        if exists(&candidate.account.profile_dir).map_err(io_folder)? && candidate.account.is_new {
            return Err(folder("the new card's folder already exists".to_string()));
        }
        // Main profile must move by rename on the same drive.
        if !disk
            .same_volume(&candidate.slot, &candidate.stash)
            .map_err(io_folder)?
        {
            return Err(folder("the Main profile is on another drive".to_string()));
        }
        // Check free disk space on the slot's drive before closing Claude.
        let free = disk.free_bytes(&candidate.slot).map_err(io_folder)?;
        if free < self.timings.min_free_bytes {
            return Err(ActionError::Disk);
        }
        Ok(candidate)
    }

    fn begin_window_wait(self: &Arc<Self>, session_id: u64, marker: Marker, take_baseline: bool) {
        let wait_id = {
            let mut g = self.lock();
            if g.session_id != session_id || g.marker.is_none() || g.busy {
                return;
            }
            g.window_wait = g.window_wait.wrapping_add(1);
            g.window_wait
        };

        if !self.sys.has_window_wait() {
            if take_baseline {
                self.capture_baseline(session_id, &marker.slot);
            }
            return;
        }

        let flow = Arc::clone(self);
        let slot = marker.slot.clone();
        let open_again: Arc<dyn Fn() + Send + Sync> = {
            let flow = Arc::clone(self);
            Arc::new(move || {
                // Only the latest window wait of an active, non-busy session may relaunch Claude (1.0.6 lesson 4).
                {
                    let mut g = flow.lock();
                    if g.session_id != session_id
                        || g.marker.is_none()
                        || g.busy
                        || g.window_wait != wait_id
                    {
                        return;
                    }
                    g.opening_again = true;
                }
                let _guard = OpeningAgainGuard {
                    flow: Arc::clone(&flow),
                };
                flow.sys
                    .log("no sign-in window yet: Claude opened again".to_string());
                let _ = flow.sys.launch_default();
            })
        };
        let is_stale: Arc<dyn Fn() -> bool + Send + Sync> = {
            let flow = Arc::clone(self);
            Arc::new(move || {
                let g = flow.lock();
                g.session_id != session_id
                    || g.marker.is_none()
                    || g.busy
                    || g.window_wait != wait_id
            })
        };

        let spawn_slot = slot.clone();
        if let Err(err) = self.sys.spawn_window_wait(Box::new(move || {
            flow.sys.focus_default(open_again, is_stale);
            if take_baseline {
                flow.capture_baseline(session_id, &spawn_slot);
            }
        })) {
            self.sys
                .log(format!("start: could not watch the sign-in window: {err}"));
            if take_baseline {
                self.capture_baseline(session_id, &slot);
            }
        }
    }

    fn capture_baseline(&self, session_id: u64, slot: &str) {
        let keys = profile_account_keys(Path::new(slot)).unwrap_or_default();
        let cookies = cookie_db_stats(Path::new(slot));
        let updated = {
            let mut g = self.lock();
            if g.session_id != session_id || g.marker.is_none() {
                false
            } else {
                g.baseline = keys.clone();
                g.window_cookies = Some(cookies);
                g.baseline_set = true;
                self.cv.notify_all();
                true
            }
        };
        if updated {
            let shown = if keys.is_empty() {
                "none".to_string()
            } else {
                keys.join(", ")
            };
            self.sys.log(format!(
                "start: account keys when the window opened: {shown}"
            ));
        }
    }

    // ---------- Detection (step 5) ----------

    /// One automatic detection tick (~1 s): finishes when a new account key name appears in config.json.
    pub fn poll(self: &Arc<Self>) {
        let (session_id, slot, baseline) = {
            let g = self.lock();
            if g.starting || g.busy || g.not_saved || !g.baseline_set {
                return;
            }
            let Some(marker) = g.marker.as_ref() else {
                return;
            };
            (g.session_id, marker.slot.clone(), g.baseline.clone())
        };
        if self.detect_new_account_key(&slot, &baseline) {
            self.finish_session(session_id, FinishOrigin::Auto, None);
        }
    }

    /// "I've signed in" button: read-only check for up to ~15 s with a countdown, then `NotFound`.
    pub fn confirm(self: &Arc<Self>) {
        let (session_id, slot) = {
            let mut g = self.lock();
            if g.starting || g.busy || g.checking || g.not_saved {
                return;
            }
            let Some(slot) = g.marker.as_ref().map(|m| m.slot.clone()) else {
                return;
            };
            g.checking = true;
            (g.session_id, slot)
        };
        let mut checking_guard = CheckingGuard::new(self, session_id);

        // Wait until the initial window baseline is ready (wakes immediately on cancel/finish/notSaved).
        {
            let mut g = self.lock();
            while !g.baseline_set
                && g.session_id == session_id
                && g.marker.is_some()
                && !g.busy
                && !g.not_saved
            {
                g = self.cv.wait(g).unwrap_or_else(|e| e.into_inner());
            }
            if g.session_id != session_id || g.marker.is_none() || g.busy || g.not_saved {
                return;
            }
        }

        let deadline = self.sys.now() + self.timings.check;
        let mut shown: Option<u32> = None;
        loop {
            let baseline = {
                let g = self.lock();
                if g.session_id != session_id || g.marker.is_none() || g.busy || g.not_saved {
                    return;
                }
                g.baseline.clone()
            };
            if self.detect_new_account_key(&slot, &baseline)
                || profile_ever_signed_in(Path::new(&slot))
            {
                self.finish_session(session_id, FinishOrigin::Confirm, Some(&mut checking_guard));
                return;
            }
            let now = self.sys.now();
            if now >= deadline {
                break;
            }
            let left = deadline.saturating_sub(now).as_millis().div_ceil(1000) as u32;
            if left == 0 {
                break;
            }
            if shown != Some(left) {
                let emitted = self.emit_status_if(
                    |g| g.session_id == session_id && g.marker.is_some() && !g.busy && !g.not_saved,
                    SignInStatus::Checking { seconds_left: left },
                );
                if !emitted {
                    return;
                }
                shown = Some(left);
            } else {
                let g = self.lock();
                if g.session_id != session_id || g.marker.is_none() || g.busy || g.not_saved {
                    return;
                }
            }
            self.sys.sleep(self.timings.poll);
        }

        // Release `checking` BEFORE emitting `NotFound` so an immediate click works, and serialize
        // the check + enqueue so `NotFound` can never fire after `Saving`, `NotSaved` or `Cancelled`.
        let seq = {
            let mut g = self.lock();
            if g.session_id == session_id {
                g.checking = false;
                checking_guard.disarm();
                self.cv.notify_all();
            }
            if g.session_id == session_id && g.marker.is_some() && !g.busy && !g.not_saved {
                Some(Self::enqueue_status_locked(&mut g, SignInStatus::NotFound))
            } else {
                None
            }
        };
        if let Some(seq) = seq {
            self.drain_statuses_up_to(seq);
        }
    }

    /// "I'm signed in" after `NotFound`: finishes without the key/cookie-name signal (cookie write still required).
    pub fn finish_by_hand(self: &Arc<Self>) {
        let session_id = {
            let g = self.lock();
            if g.starting || g.marker.is_none() || g.busy || g.checking || g.not_saved {
                return;
            }
            g.session_id
        };
        self.finish_session(session_id, FinishOrigin::Hand, None);
    }

    /// "Wait longer" after `NotSaved`: another ~45 s wait for the cookie write using the saved `cookie_base`.
    pub fn wait_longer(self: &Arc<Self>) {
        let session_id = {
            let g = self.lock();
            if g.starting || g.marker.is_none() || g.busy || !g.not_saved {
                return;
            }
            g.session_id
        };
        self.finish_session(session_id, FinishOrigin::WaitLonger, None);
    }

    #[cfg(test)]
    pub(super) fn test_finish_auto_current(self: &Arc<Self>) {
        let session_id = self.lock().session_id;
        self.finish_session(session_id, FinishOrigin::Auto, None);
    }

    // ---------- Finish (steps 6-7) ----------

    fn finish_session(
        self: &Arc<Self>,
        session_id: u64,
        origin: FinishOrigin,
        checking_guard: Option<&mut CheckingGuard<'_, S>>,
    ) {
        let (marker, mut cookie_base) = {
            let mut g = self.lock();
            if g.closing || g.starting || g.session_id != session_id || g.marker.is_none() || g.busy
            {
                return;
            }
            match origin {
                FinishOrigin::WaitLonger => {
                    if !g.not_saved {
                        return;
                    }
                    g.not_saved = false;
                }
                FinishOrigin::Hand => {
                    if g.checking || g.not_saved {
                        return;
                    }
                    if g.cookie_base.is_none() {
                        g.cookie_base = g.window_cookies.clone();
                    }
                }
                FinishOrigin::Auto | FinishOrigin::Confirm => {
                    if g.not_saved {
                        return;
                    }
                }
            }
            if let Some(cg) = checking_guard {
                g.checking = false;
                cg.disarm();
            }
            g.busy = true;
            // No earlier window wait may open Claude again once `busy` is released (1.0.6 lesson 4).
            g.window_wait = g.window_wait.wrapping_add(1);
            self.cv.notify_all();
            // Wait for any in-flight second launch before closing Claude or touching folders (1.0.6 lesson 4).
            while g.opening_again {
                g = self.cv.wait(g).unwrap_or_else(|e| e.into_inner());
            }
            let Some(marker) = g.marker.clone() else {
                g.busy = false;
                self.cv.notify_all();
                return;
            };
            (marker, g.cookie_base.clone())
        };
        let mut busy_guard = BusyGuard::new(self);
        if matches!(origin, FinishOrigin::Hand) {
            self.sys.log("finish: by hand (I'm signed in)".to_string());
        }

        // Before Claude is ended or anything moves: without a proven stash, the slot holds the Main profile (F15 I1/I2).
        match self.slot_is_throwaway(&marker) {
            Ok(true) => {}
            Ok(false) => {
                self.sys.log(
                    "finish: the slot holds the main profile (no stash); nothing is moved"
                        .to_string(),
                );
                let outcome = self.folder_ops(true, |ops| ops.abort_main_in_slot(marker.clone()));
                {
                    let mut g = self.lock();
                    g.reset_active();
                }
                self.cv.notify_all();
                if matches!(outcome, SignInStatus::Failed { stash_path: None })
                    && marker::read(self.sys.paths()) == MarkerRead::Missing
                {
                    self.reopen_main_if_needed(marker.main_was_running);
                }
                let seq = {
                    let mut g = self.lock();
                    g.busy = false;
                    busy_guard.disarm();
                    self.cv.notify_all();
                    Self::enqueue_status_locked(&mut g, outcome)
                };
                self.drain_statuses_up_to(seq);
                return;
            }
            Err(err) => {
                self.sys.log(format!(
                    "finish: could not check the set-aside folder: {err}"
                ));
                self.fail_session_releasing(&marker, Some(&mut busy_guard));
                return;
            }
        }

        self.emit_status(SignInStatus::Saving);
        let t0 = self.sys.now();

        let written = self.wait_for_cookie_write(session_id, &marker.slot, &mut cookie_base);
        self.log_since(
            &format!(
                "finish: wait for the cookie write: {}",
                if written { "written" } else { "cap" }
            ),
            t0,
        );
        if !written {
            let seq = {
                let mut g = self.lock();
                g.not_saved = true;
                g.cookie_base = cookie_base;
                g.busy = false;
                busy_guard.disarm();
                self.cv.notify_all();
                Self::enqueue_status_locked(&mut g, SignInStatus::NotSaved)
            };
            self.drain_statuses_up_to(seq);
            return;
        }

        self.sys.sleep(self.timings.cookie_settle);

        // Force-end the sign-in Claude (no close request: Claude keeps running on close request).
        // Retries transient process query errors so a finished session is not lost (F15 T7).
        let closed = match self.close_default(CloseOpts {
            initial_pids: None,
            graceful: Duration::ZERO,
            stop_on_new: false,
            retry_query_errors: true,
        }) {
            Ok(res) => res,
            Err(err) => {
                self.sys
                    .log(format!("finish: close the sign-in Claude: error ({err})"));
                self.fail_session_releasing(&marker, Some(&mut busy_guard));
                return;
            }
        };
        self.log_since(
            &format!("finish: close the sign-in Claude: {}", closed.log_label()),
            t0,
        );
        if matches!(closed, CloseResult::StillRunning | CloseResult::Reopened) {
            self.fail_session_releasing(&marker, Some(&mut busy_guard));
            return;
        }

        // Sign in again: never replace an existing card's folder unless the new profile reads as signed in (F15 I3, T17).
        if !marker.account.is_new && !profile_ever_signed_in(Path::new(&marker.slot)) {
            self.log_since(
                "finish: the new profile is not signed in; the card's folder is kept",
                t0,
            );
            // F15 T11: recalibrate cookie_base before reopening so Wait longer waits for a new write.
            let fresh_base = cookie_db_stats(Path::new(&marker.slot));
            let _ = self.sys.launch_default();
            // Release `busy` BEFORE `begin_window_wait` (so the new window wait is not immediately
            // stale) and BEFORE emitting `NotSaved` (so an immediate click on Wait longer / Cancel works).
            let seq = {
                let mut g = self.lock();
                g.cookie_base = Some(fresh_base);
                g.not_saved = true;
                g.busy = false;
                busy_guard.disarm();
                self.cv.notify_all();
                Self::enqueue_status_locked(&mut g, SignInStatus::NotSaved)
            };
            self.begin_window_wait(session_id, marker, false);
            self.drain_statuses_up_to(seq);
            return;
        }

        // Hand off the folder swap, Main restore, card save and marker cleanup to Step 6's `SignIn::adopt`.
        let outcome = self.folder_ops(false, |ops| ops.adopt(marker.clone()));
        {
            let mut g = self.lock();
            g.reset_active();
        }
        self.cv.notify_all();

        match &outcome {
            SignInStatus::Done { .. } => {
                self.log_since("finish: move the session to the account folder", t0);
                self.reopen_main_if_needed(marker.main_was_running);
                self.log_since("finish: total (main profile restored)", t0);
            }
            SignInStatus::Failed { .. } => {
                // Only reopen Main if the undo cleanly restored Main and deleted the marker.
                if marker::read(self.sys.paths()) == MarkerRead::Missing {
                    self.reopen_main_if_needed(marker.main_was_running);
                }
            }
            _ => {}
        }
        let seq = {
            let mut g = self.lock();
            g.busy = false;
            busy_guard.disarm();
            self.cv.notify_all();
            Self::enqueue_status_locked(&mut g, outcome)
        };
        self.drain_statuses_up_to(seq);
    }

    // ---------- Cancel & window-close settlement (F15 T2, T6) ----------

    /// Cancels an active sign-in. Waits for any `start()` in flight (F15 T2); ignored while `finish()` runs.
    pub fn cancel(self: &Arc<Self>) {
        let session_id = {
            let mut g = self.lock();
            while g.starting {
                g = self.cv.wait(g).unwrap_or_else(|e| e.into_inner());
            }
            if g.marker.is_none() || g.busy {
                return;
            }
            g.session_id
        };
        self.stop_session(session_id);
    }

    /// Used when closing the launcher window during a sign-in (F15 T2 & T6): waits for any `start()`
    /// or `finish()` in flight to settle, cancels if the sign-in is still active (e.g. waiting or
    /// `notSaved`), and returns only once nothing is in flight, every status was delivered and no
    /// active session remains. From the first moment, no other sign-in can begin.
    /// Returns the failure, if it ended in one: the window that shows it is about to go.
    pub fn cancel_and_wait_for_close(self: &Arc<Self>) -> Option<SignInStatus> {
        loop {
            let action = {
                let mut g = self.lock();
                g.closing = true;
                while g.is_unsettled() {
                    g = self.cv.wait(g).unwrap_or_else(|e| e.into_inner());
                }
                g.marker.as_ref().map(|_| g.session_id)
            };
            match action {
                Some(session_id) => self.stop_session(session_id),
                None => {
                    return self
                        .last_outcome()
                        .filter(|s| matches!(s, SignInStatus::Failed { .. }))
                }
            }
        }
    }

    /// The launcher is closing: from now on no sign-in begins. True when one is active, or just failed and nobody was
    /// told yet, and has to be settled first.
    pub fn begin_closing(&self) -> bool {
        let mut g = self.lock();
        g.closing = true;
        g.marker.is_some() || g.is_unsettled()
    }

    /// The launcher goes on after all.
    pub fn stay_open(&self) {
        self.lock().closing = false;
    }

    fn stop_session(&self, session_id: u64) {
        let marker = {
            let mut g = self.lock();
            if g.session_id != session_id || g.marker.is_none() || g.busy {
                return;
            }
            g.busy = true;
            g.window_wait = g.window_wait.wrapping_add(1);
            self.cv.notify_all();
            // Wait for any in-flight second launch before closing Claude or moving folders (1.0.6 lesson 4).
            while g.opening_again {
                g = self.cv.wait(g).unwrap_or_else(|e| e.into_inner());
            }
            let Some(marker) = g.marker.clone() else {
                g.busy = false;
                self.cv.notify_all();
                return;
            };
            marker
        };
        let mut busy_guard = BusyGuard::new(self);

        match self.close_default(CloseOpts {
            initial_pids: None,
            graceful: self.timings.graceful,
            stop_on_new: false,
            retry_query_errors: false,
        }) {
            Ok(CloseResult::NotRunning | CloseResult::Graceful | CloseResult::Forced) => {}
            Ok(CloseResult::StillRunning | CloseResult::Reopened) => {
                self.fail_session_releasing(&marker, Some(&mut busy_guard));
                return;
            }
            Err(err) => {
                self.sys
                    .log(format!("sign-in: could not close Claude on cancel: {err}"));
                self.fail_session_releasing(&marker, Some(&mut busy_guard));
                return;
            }
        }

        let outcome = self.folder_ops(true, |ops| ops.cancel_session(marker.clone()));
        {
            let mut g = self.lock();
            g.reset_active();
        }
        self.cv.notify_all();
        if matches!(outcome, SignInStatus::Cancelled) {
            self.reopen_main_if_needed(marker.main_was_running);
        }
        let seq = {
            let mut g = self.lock();
            g.busy = false;
            busy_guard.disarm();
            self.cv.notify_all();
            Self::enqueue_status_locked(&mut g, outcome)
        };
        self.drain_statuses_up_to(seq);
    }

    // ---------- Startup recovery (Restore / Continue) ----------

    /// Recovers a validated marker on startup.
    /// `Continue` is accepted ONLY when `can_continue(&marker)` is true (Main profile proven set aside
    /// as a real folder); otherwise it always restores. Any process query error ends inactive with the
    /// marker kept (F15 T13).
    pub fn recover(self: &Arc<Self>, marker: Marker, choice: RecoveryChoice) -> SignInStatus {
        if choice == RecoveryChoice::Continue && can_continue(&marker) {
            let running = match self.sys.list_default_pids() {
                Ok(pids) => !pids.is_empty(),
                Err(err) => {
                    self.sys
                        .log(format!("recovery: could not check running Claude: {err}"));
                    return self.fail_session(&marker);
                }
            };
            let session_id = {
                let mut g = self.lock();
                g.session_id = g.session_id.wrapping_add(1);
                g.marker = Some(marker.clone());
                g.baseline.clear();
                g.baseline_set = true;
                g.window_cookies = None;
                g.cookie_base = None;
                g.not_saved = false;
                g.session_id
            };
            if !running {
                if let Err(err) = self.sys.launch_default() {
                    self.sys
                        .log(format!("recovery: could not reopen sign-in Claude: {err}"));
                    self.stop_session(session_id);
                    return self.last_outcome().unwrap_or(SignInStatus::Cancelled);
                }
            }
            self.begin_window_wait(session_id, marker, false);
            self.emit_status(SignInStatus::Waiting);
            return SignInStatus::Waiting;
        }

        let outcome = self.folder_ops(true, |ops| ops.recover(marker.clone()));
        if matches!(outcome, SignInStatus::Done { .. } | SignInStatus::Cancelled) {
            self.reopen_main_if_needed(marker.main_was_running);
        }
        self.emit_status(outcome.clone());
        outcome
    }

    // ---------- Helpers ----------

    /// True when the slot is known to hold the throwaway profile (never the Main profile).
    fn slot_is_throwaway(&self, marker: &Marker) -> std::io::Result<bool> {
        if !marker.stashed {
            return Ok(true);
        }
        real_dir_exists(&marker.stash)
    }

    fn detect_new_account_key(&self, slot: &str, baseline: &[String]) -> bool {
        if let Some(key) = profile_new_account_key(Path::new(slot), baseline) {
            self.sys.log(format!("detect: new account key: {key}"));
            true
        } else {
            false
        }
    }

    fn wait_for_cookie_write(
        &self,
        session_id: u64,
        slot: &str,
        cookie_base: &mut Option<String>,
    ) -> bool {
        if profile_ever_signed_in(Path::new(slot)) {
            return true;
        }
        let base = cookie_base
            .get_or_insert_with(|| cookie_db_stats(Path::new(slot)))
            .clone();
        {
            let mut g = self.lock();
            if g.session_id == session_id && g.cookie_base.is_none() {
                g.cookie_base = Some(base.clone());
            }
        }
        let poll = self.timings.cookie_poll.max(Duration::from_millis(1));
        let tries = div_ceil_duration(self.timings.cookie_wait, poll);
        for _ in 0..tries {
            self.sys.sleep(poll);
            if cookie_db_stats(Path::new(slot)) != base {
                return true;
            }
        }
        false
    }

    fn list_default_pids_with_retry(&self, retry: bool) -> Result<Vec<u32>, String> {
        let poll = self.timings.poll.max(Duration::from_millis(1));
        let max_attempts = if retry {
            div_ceil_duration(self.timings.close_timeout, poll).max(1)
        } else {
            1
        };
        for attempt in 0..max_attempts {
            match self.sys.list_default_pids() {
                Ok(pids) => return Ok(pids),
                Err(err) if retry && attempt + 1 < max_attempts => {
                    self.sys
                        .log(format!("finish: process query failed, retrying: {err}"));
                    self.sys.sleep(poll);
                }
                Err(err) => return Err(err),
            }
        }
        unreachable!()
    }

    fn close_default(&self, opts: CloseOpts) -> Result<CloseResult, String> {
        let pids = match opts.initial_pids {
            Some(pids) => pids,
            None => self.list_default_pids_with_retry(opts.retry_query_errors)?,
        };
        if pids.is_empty() {
            return Ok(CloseResult::NotRunning);
        }
        let is_reopened =
            |now: &[u32]| -> bool { opts.stop_on_new && now.iter().any(|pid| !pids.contains(pid)) };

        let helpers = self.sys.helpers(&pids);
        if !opts.graceful.is_zero() {
            self.sys.close_gracefully(&pids);
            let exit_poll = self.timings.exit_poll.max(Duration::from_millis(1));
            let tries = div_ceil_duration(opts.graceful, exit_poll);
            for _ in 0..tries {
                if !pids.iter().any(|&pid| self.sys.is_alive(pid)) {
                    break;
                }
                self.sys.sleep(exit_poll);
            }
        }

        let poll = self.timings.poll.max(Duration::from_millis(1));
        let remaining = self.timings.close_timeout.saturating_sub(opts.graceful);
        let force_tries = div_ceil_duration(remaining, poll);
        let mut killed = false;
        for i in 0..=force_tries {
            let left = match self.sys.list_default_pids() {
                Ok(left) => left,
                Err(err) if opts.retry_query_errors && i < force_tries => {
                    self.sys
                        .log(format!("finish: process query failed, retrying: {err}"));
                    self.sys.sleep(poll);
                    continue;
                }
                Err(err) => return Err(err),
            };
            if is_reopened(&left) {
                return Ok(CloseResult::Reopened);
            }
            if left.is_empty() {
                let ended = self.sys.end_helpers(&helpers);
                if ended > 0 {
                    self.sys
                        .log(format!("close: {ended} programs Claude left running ended"));
                }
                return Ok(if killed {
                    CloseResult::Forced
                } else {
                    CloseResult::Graceful
                });
            }
            if killed {
                if i < force_tries {
                    self.sys.sleep(poll);
                }
            } else {
                let only_mains = opts.stop_on_new.then_some(left.as_slice());
                match self.sys.kill_default(only_mains) {
                    Ok(()) => {
                        killed = true;
                    }
                    Err(err) if opts.retry_query_errors && i < force_tries => {
                        self.sys
                            .log(format!("finish: kill query failed, retrying: {err}"));
                        self.sys.sleep(poll);
                    }
                    Err(err) => return Err(err),
                }
            }
        }
        Ok(CloseResult::StillRunning)
    }

    fn fail_session(&self, marker: &Marker) -> SignInStatus {
        self.fail_session_releasing(marker, None)
    }

    fn fail_session_releasing(
        &self,
        marker: &Marker,
        busy_guard: Option<&mut BusyGuard<'_, S>>,
    ) -> SignInStatus {
        let set_aside = marker.stashed && !matches!(exists(&marker.stash), Ok(false));
        let status = SignInStatus::Failed {
            stash_path: set_aside.then(|| marker.stash.clone()),
        };
        let seq = {
            let mut g = self.lock();
            g.reset_active();
            if let Some(bg) = busy_guard {
                g.busy = false;
                bg.disarm();
            }
            self.cv.notify_all();
            Self::enqueue_status_locked(&mut g, status.clone())
        };
        self.drain_statuses_up_to(seq);
        status
    }
}
