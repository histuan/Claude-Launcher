// "Not signed in" and "Checking…" tracker for extra accounts (matches src/main/signedIn.ts).
// Cards never wait for a read: `cards()` answers immediately from the last known state (seeded from
// config). `check()` runs background reads for closed extra accounts, retries unreadable/locked DBs
// every ~1 s for up to ~10 s ("Checking…"), applies guard 2 (all-flip after a Claude update) and
// guard 3 (cookie + config.json account keys second vote), and cancels any in-flight work on `forget`
// so a removed account can never have its state written back.
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use crate::api::Account;
use crate::claude::cookies::{card_state, CardState, CookieCheck};

const DEFAULT_RETRY_MS: u64 = 1_000;
const DEFAULT_RETRY_FOR_MS: u64 = 10_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardChecks {
    pub signed_out: Vec<String>,
    pub checking: Vec<String>,
}

pub trait SignedInDeps: Send + Sync + 'static {
    fn session_cookie(&self, profile_dir: &str) -> CookieCheck;
    fn account_keys(&self, profile_dir: &str) -> Option<Vec<String>>;
    /// Claude itself says the session ended, whatever the cookie and the account keys look like.
    fn session_ended(&self, _profile_dir: &str) -> bool {
        false
    }
    fn claude_changed(&self) -> bool {
        false
    }
    fn check_failed(&self) -> bool {
        false
    }
    fn log(&self, _line: String) {}
    fn on_change(&self) {}
    fn save(&self, _id: &str, _signed_in: Option<bool>) {}
    fn retry_ms(&self) -> u64 {
        DEFAULT_RETRY_MS
    }
    fn retry_for_ms(&self) -> u64 {
        DEFAULT_RETRY_FOR_MS
    }
    /// Waits for `duration` between retry attempts, returning `false` early if cancelled.
    fn sleep(&self, duration: Duration, cancel_check: &dyn Fn() -> bool) -> bool {
        let step = Duration::from_millis(50);
        let mut remaining = duration;
        while !remaining.is_zero() {
            if cancel_check() {
                return false;
            }
            let chunk = remaining.min(step);
            thread::sleep(chunk);
            remaining = remaining.saturating_sub(chunk);
        }
        !cancel_check()
    }
}

struct TrackerInner {
    /// Last known state; absent or `Some(None)` = unknown.
    known: HashMap<String, Option<bool>>,
    /// Closed accounts already decided since they last ran.
    done: HashSet<String>,
    /// In-flight reads: id -> generation.
    active: HashMap<String, u64>,
    /// Closed accounts whose first copy failed and are being retried ("Checking…").
    retrying: HashSet<String>,
    /// Monotonic generation per account id; incremented by `forget()` to cancel in-flight workers.
    generation: HashMap<String, u64>,
    /// First round after a Claude update: pending flips `(id -> (gen, label))`.
    flips: Option<HashMap<String, (u64, String)>>,
    /// In that round: accounts that read as signed in (any one proves detection still works).
    read_in: HashSet<String>,
    /// Ids still running as part of the flip round.
    flip_pending: HashSet<String>,
    first_check: bool,
    /// Every signed-in card read as signed out right after a Claude update (shown in diagnostics).
    unsure: bool,
}

impl TrackerInner {
    fn new() -> Self {
        Self {
            known: HashMap::new(),
            done: HashSet::new(),
            active: HashMap::new(),
            retrying: HashSet::new(),
            generation: HashMap::new(),
            flips: None,
            read_in: HashSet::new(),
            flip_pending: HashSet::new(),
            first_check: true,
            unsure: false,
        }
    }

    fn current_gen(&self, id: &str) -> u64 {
        self.generation.get(id).copied().unwrap_or(0)
    }

    /// Saves a new state in memory; returns `(changed_for_cards, should_persist)`.
    fn remember_in_memory(&mut self, id: &str, signed_in: Option<bool>) -> (bool, bool) {
        let last = self.known.get(id).copied().flatten();
        let had_entry = self.known.contains_key(id);
        self.known.insert(id.to_string(), signed_in);
        let should_persist = !had_entry || last != signed_in;
        let card_changed = (last == Some(false)) != (signed_in == Some(false));
        (card_changed, should_persist)
    }
}

pub struct SignedInTracker<D: SignedInDeps> {
    deps: Arc<D>,
    inner: Arc<(Mutex<TrackerInner>, Condvar)>,
}

impl<D: SignedInDeps> SignedInTracker<D> {
    pub fn new(deps: D) -> Self {
        Self {
            deps: Arc::new(deps),
            inner: Arc::new((Mutex::new(TrackerInner::new()), Condvar::new())),
        }
    }

    /// Seeds last known states from the config (only where nothing was read yet).
    pub fn seed(&self, accounts: &[Account]) {
        let (lock, _) = &*self.inner;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        for a in accounts {
            if a.profile_dir.is_some() && a.signed_in.is_some() && !inner.known.contains_key(&a.id)
            {
                inner.known.insert(a.id.clone(), a.signed_in);
            }
        }
    }

    /// What the cards show now; never waits for a read.
    pub fn cards(&self, accounts: &[Account], running_ids: &[String]) -> CardChecks {
        let (lock, _) = &*self.inner;
        let inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut signed_out = Vec::new();
        let mut checking = Vec::new();
        for a in accounts {
            if a.profile_dir.is_none() {
                continue;
            }
            if inner.known.get(&a.id).copied().flatten() == Some(false) {
                signed_out.push(a.id.clone());
            }
            if inner.retrying.contains(&a.id) && !running_ids.iter().any(|r| r == &a.id) {
                checking.push(a.id.clone());
            }
        }
        CardChecks {
            signed_out,
            checking,
        }
    }

    /// Extra accounts whose state is unknown (for diagnostics).
    pub fn unknown(&self, accounts: &[Account]) -> Vec<String> {
        let (lock, _) = &*self.inner;
        let inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        accounts
            .iter()
            .filter(|a| {
                a.profile_dir.is_some() && inner.known.get(&a.id).copied().flatten().is_none()
            })
            .map(|a| a.id.clone())
            .collect()
    }

    /// Whether every signed-in card flipped to signed out right after a Claude update.
    pub fn unsure(&self) -> bool {
        let (lock, _) = &*self.inner;
        lock.lock().unwrap_or_else(|e| e.into_inner()).unsure
    }

    /// Starts background reads for closed extra accounts not decided since they last ran.
    /// Never blocks waiting for disk/SQLite reads.
    pub fn check(&self, accounts: &[Account], running_ids: &[String]) {
        let (lock, cvar) = &*self.inner;
        let mut to_spawn: Vec<(String, String, u64, bool)> = Vec::new();
        let is_flip_round;
        {
            let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
            is_flip_round = inner.first_check && self.deps.claude_changed();
            inner.first_check = false;
            if is_flip_round {
                inner.flips = Some(HashMap::new());
                inner.read_in.clear();
                inner.flip_pending.clear();
            }
            for a in accounts {
                let Some(dir) = a.profile_dir.as_deref() else {
                    continue;
                };
                if running_ids.iter().any(|r| r == &a.id) {
                    inner.done.remove(&a.id);
                } else if !inner.active.contains_key(&a.id) && !inner.done.contains(&a.id) {
                    let gen = inner.current_gen(&a.id);
                    inner.active.insert(a.id.clone(), gen);
                    if is_flip_round {
                        inner.flip_pending.insert(a.id.clone());
                    }
                    to_spawn.push((a.id.clone(), dir.to_string(), gen, is_flip_round));
                }
            }
            if is_flip_round && to_spawn.is_empty() {
                inner.flips = None;
                cvar.notify_all();
            }
        }

        for (id, profile_dir, gen, part_of_flip) in to_spawn {
            let deps = Arc::clone(&self.deps);
            let shared = Arc::clone(&self.inner);
            let _ = thread::Builder::new()
                .name(format!("signed-in-{id}"))
                .spawn(move || {
                    run_account_worker(deps, shared, id, profile_dir, gen, part_of_flip);
                });
        }
    }

    /// Drops the remembered state and cancels any in-flight check (after remove or sign-in).
    /// Any delayed worker from an older generation is ignored and will never persist state.
    pub fn forget(&self, id: &str) {
        let (lock, cvar) = &*self.inner;
        let flip_finish;
        let was_retrying;
        {
            let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
            let next_gen = inner.current_gen(id).wrapping_add(1);
            inner.generation.insert(id.to_string(), next_gen);
            inner.known.remove(id);
            inner.done.remove(id);
            inner.active.remove(id);
            was_retrying = inner.retrying.remove(id);
            if let Some(flips) = inner.flips.as_mut() {
                flips.remove(id);
            }
            inner.read_in.remove(id);
            flip_finish = if inner.flip_pending.remove(id) && inner.flip_pending.is_empty() {
                finish_flip_round_locked(&mut inner)
            } else {
                None
            };
            cvar.notify_all();
        }
        apply_flip_actions(&self.deps, flip_finish, was_retrying);
    }

    /// Whether a read of `id` started since it last ran or was forgotten.
    #[cfg(test)]
    pub fn started(&self, id: &str) -> bool {
        let inner = self.inner.0.lock().unwrap_or_else(|e| e.into_inner());
        inner.active.contains_key(id) || inner.done.contains(id)
    }

    /// Blocks until `id`'s active read (if any), any first-round flip decision and every worker finish.
    #[cfg(test)]
    fn settled(&self, id: &str) {
        let (lock, cvar) = &*self.inner;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        while inner.active.contains_key(id) || inner.flips.is_some() {
            inner = cvar.wait(inner).unwrap_or_else(|e| e.into_inner());
        }
        drop(inner);
        // A worker saves and logs after its check counts as settled. It is over once it lets go of `deps`.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while Arc::strong_count(&self.deps) > 1 {
            assert!(std::time::Instant::now() < deadline, "a check never ended");
            thread::sleep(Duration::from_millis(1));
        }
    }
}

struct FlipAction {
    id: String,
    persist: Option<Option<bool>>,
    log_line: String,
}

fn finish_flip_round_locked(inner: &mut TrackerInner) -> Option<(Vec<FlipAction>, bool)> {
    let flips = inner.flips.take()?;
    if flips.is_empty() {
        return None;
    }
    let unsure = inner.read_in.is_empty();
    inner.unsure = unsure;
    let mut actions = Vec::new();
    let mut any_card_changed = false;
    let mut entries: Vec<(String, (u64, String))> = flips.into_iter().collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    for (id, (gen, label)) in entries {
        if inner.current_gen(&id) != gen {
            continue;
        }
        let target = if unsure { None } else { Some(false) };
        let (card_changed, should_persist) = inner.remember_in_memory(&id, target);
        any_card_changed |= card_changed;
        let suffix = if unsure {
            " -> unknown (every signed-in card flipped after a Claude update)"
        } else {
            ""
        };
        actions.push(FlipAction {
            id: id.clone(),
            persist: should_persist.then_some(target),
            log_line: format!("card check {id}: {label}{suffix}"),
        });
    }
    Some((actions, any_card_changed))
}

fn apply_flip_actions<D: SignedInDeps>(
    deps: &Arc<D>,
    result: Option<(Vec<FlipAction>, bool)>,
    extra_redraw: bool,
) {
    let mut redraw = extra_redraw;
    if let Some((actions, flip_changed)) = result {
        for act in actions {
            if let Some(val) = act.persist {
                deps.save(&act.id, val);
            }
            deps.log(act.log_line);
        }
        redraw |= flip_changed;
    }
    if redraw {
        deps.on_change();
    }
}

fn run_account_worker<D: SignedInDeps>(
    deps: Arc<D>,
    shared: Arc<(Mutex<TrackerInner>, Condvar)>,
    id: String,
    profile_dir: String,
    gen: u64,
    part_of_flip: bool,
) {
    let (lock, cvar) = &*shared;
    let retry_ms = deps.retry_ms().max(1);
    let retry_for_ms = deps.retry_for_ms();
    let max_retries = ((retry_for_ms + retry_ms / 2) / retry_ms) as usize;

    let is_cancelled = || {
        let inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner.current_gen(&id) != gen
    };

    let mut card_changed = false;
    let mut persist_value: Option<Option<bool>> = None;
    let mut log_line: Option<String> = None;

    for attempt in 0usize.. {
        if is_cancelled() {
            break;
        }
        let cookie = deps.session_cookie(&profile_dir);
        if is_cancelled() {
            break;
        }
        if let Some(signal) = cookie.signal() {
            let keys = if matches!(cookie, CookieCheck::Found) {
                Some(Vec::new())
            } else {
                deps.account_keys(&profile_dir)
            };
            if is_cancelled() {
                break;
            }
            let mut next = card_state(signal, keys.as_deref());
            let mut label = signal.log_label().to_string();
            if next == CardState::Unknown {
                let reason = if keys.is_none() {
                    "unreadable"
                } else {
                    "present"
                };
                label.push_str(&format!(", account keys {reason} -> unknown"));
            }
            if next != CardState::SignedOut && deps.session_ended(&profile_dir) {
                next = CardState::SignedOut;
                label.push_str(", session ended inside Claude");
            }
            if next == CardState::SignedOut && deps.check_failed() {
                next = CardState::Unknown;
                label.push_str(" -> unknown (the last self-check failed)");
            }
            if is_cancelled() {
                break;
            }

            let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
            if inner.current_gen(&id) != gen {
                break;
            }
            let already_signed_out = inner.known.get(&id).copied().flatten() == Some(false);
            if next == CardState::SignedOut && inner.flips.is_some() && !already_signed_out {
                if let Some(flips) = inner.flips.as_mut() {
                    flips.insert(id.clone(), (gen, label));
                }
                inner.done.insert(id.clone());
                break;
            }
            if next == CardState::SignedIn && inner.flips.is_some() {
                inner.read_in.insert(id.clone());
            }
            let target = next.as_saved_bool();
            let (changed, should_persist) = inner.remember_in_memory(&id, target);
            inner.done.insert(id.clone());
            card_changed = changed;
            if should_persist {
                persist_value = Some(target);
            }
            log_line = Some(format!("card check {id}: {label}"));
            break;
        }

        let reason = match cookie {
            CookieCheck::Unreadable(r) => r,
            _ => unreachable!(),
        };

        if attempt >= max_retries {
            let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
            if inner.current_gen(&id) != gen {
                break;
            }
            let kept = match inner.known.get(&id).copied().flatten() {
                None => "unknown",
                Some(true) => "signed in",
                Some(false) => "not signed in",
            };
            inner.done.insert(id.clone());
            let secs = (retry_for_ms + 500) / 1000;
            log_line = Some(format!(
                "card check {id}: cookie DB unreadable ({reason}) for ~{secs} s -> kept: {kept}"
            ));
            break;
        }

        let started_retrying = {
            let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
            if inner.current_gen(&id) != gen {
                break;
            }
            inner.retrying.insert(id.clone())
        };
        if started_retrying {
            deps.on_change();
        }

        if !deps.sleep(Duration::from_millis(retry_ms), &is_cancelled) {
            break;
        }
    }

    // Commit side effects (only if still the active generation) and clean up active/retrying/flip round.
    let (still_valid, was_retrying, flip_finish) = {
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        let valid = inner.current_gen(&id) == gen;
        if inner.active.get(&id).copied() == Some(gen) {
            inner.active.remove(&id);
        }
        let stopped_retrying = if valid {
            inner.retrying.remove(&id)
        } else {
            false
        };
        let flip =
            if part_of_flip && inner.flip_pending.remove(&id) && inner.flip_pending.is_empty() {
                finish_flip_round_locked(&mut inner)
            } else {
                None
            };
        cvar.notify_all();
        (valid, stopped_retrying, flip)
    };

    if still_valid {
        if let Some(val) = persist_value {
            deps.save(&id, val);
        }
        if let Some(line) = log_line {
            deps.log(line);
        }
    }

    apply_flip_actions(
        &deps,
        flip_finish,
        still_valid && (was_retrying || card_changed),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    fn account(id: &str, signed_in: Option<bool>) -> Account {
        Account {
            id: id.to_string(),
            label: Some(id.to_string()),
            email: None,
            real_name: None,
            photo: None,
            profile_dir: Some(format!(r"C:\Users\u\ClaudeProfiles\{id}")),
            signed_in,
            color: None,
            last_opened: None,
        }
    }

    fn main_account() -> Account {
        Account {
            id: "main".to_string(),
            label: None,
            email: None,
            real_name: None,
            photo: None,
            profile_dir: None,
            signed_in: None,
            color: None,
            last_opened: None,
        }
    }

    fn busy() -> CookieCheck {
        CookieCheck::Unreadable("copy failed (EBUSY)".to_string())
    }

    /// Manual barrier gate used by tests to pause/release cookie reads, self-check or retry sleeps
    /// deterministically without relying on wall-clock sleeps.
    struct Gate {
        pair: Mutex<(usize, usize)>, // (waiting, tickets)
        cvar: Condvar,
    }

    impl Gate {
        fn new() -> Self {
            Self {
                pair: Mutex::new((0, 0)),
                cvar: Condvar::new(),
            }
        }

        fn wait_ticket(&self, cancel: Option<&dyn Fn() -> bool>) -> bool {
            let mut state = self.pair.lock().unwrap();
            state.0 += 1;
            self.cvar.notify_all();
            while state.1 == 0 {
                if let Some(check) = cancel {
                    if check() {
                        state.0 -= 1;
                        self.cvar.notify_all();
                        return false;
                    }
                }
                let (next, _) = self
                    .cvar
                    .wait_timeout(state, Duration::from_millis(10))
                    .unwrap();
                state = next;
            }
            state.0 -= 1;
            state.1 -= 1;
            self.cvar.notify_all();
            true
        }

        fn wait_for_waiters(&self, n: usize) {
            let mut state = self.pair.lock().unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while state.0 < n {
                assert!(
                    std::time::Instant::now() < deadline,
                    "timed out waiting for {n} waiters (currently {})",
                    state.0
                );
                let (next, _) = self
                    .cvar
                    .wait_timeout(state, Duration::from_millis(10))
                    .unwrap();
                state = next;
            }
        }

        fn release_one(&self) {
            let mut state = self.pair.lock().unwrap();
            state.1 += 1;
            self.cvar.notify_all();
        }

        fn release_all(&self, count: usize) {
            let mut state = self.pair.lock().unwrap();
            state.1 += count;
            self.cvar.notify_all();
        }
    }

    type CookieFn = Arc<dyn Fn(&str) -> CookieCheck + Send + Sync>;
    type KeysFn = Arc<dyn Fn(&str) -> Option<Vec<String>> + Send + Sync>;
    type CheckFailedFn = Arc<dyn Fn() -> bool + Send + Sync>;

    struct TestDeps {
        cookie_fn: Mutex<CookieFn>,
        keys_fn: Mutex<KeysFn>,
        /// The account whose session ended inside Claude.
        ended: Mutex<Option<String>>,
        claude_changed: AtomicBool,
        check_failed_fn: Mutex<CheckFailedFn>,
        lines: Mutex<Vec<String>>,
        reads: Mutex<Vec<String>>,
        saved: Mutex<Vec<String>>,
        changes: AtomicUsize,
        sleep_gate: Option<Arc<Gate>>,
        retry_ms: u64,
        retry_for_ms: u64,
    }

    impl TestDeps {
        fn new(cookie_fn: impl Fn(&str) -> CookieCheck + Send + Sync + 'static) -> Self {
            Self {
                cookie_fn: Mutex::new(Arc::new(cookie_fn)),
                keys_fn: Mutex::new(Arc::new(|_| Some(Vec::new()))),
                ended: Mutex::new(None),
                claude_changed: AtomicBool::new(false),
                check_failed_fn: Mutex::new(Arc::new(|| false)),
                lines: Mutex::new(Vec::new()),
                reads: Mutex::new(Vec::new()),
                saved: Mutex::new(Vec::new()),
                changes: AtomicUsize::new(0),
                sleep_gate: Some(Arc::new(Gate::new())),
                retry_ms: 1000,
                retry_for_ms: 10_000,
            }
        }

        fn lines(&self) -> Vec<String> {
            self.lines.lock().unwrap().clone()
        }

        fn reads(&self) -> Vec<String> {
            self.reads.lock().unwrap().clone()
        }

        fn saved_sorted(&self) -> Vec<String> {
            let mut v = self.saved.lock().unwrap().clone();
            v.sort();
            v
        }

        fn changes(&self) -> usize {
            self.changes.load(Ordering::SeqCst)
        }
    }

    struct SharedDeps(Arc<TestDeps>);

    impl SignedInDeps for SharedDeps {
        fn session_cookie(&self, profile_dir: &str) -> CookieCheck {
            let id = profile_dir
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or(profile_dir);
            self.0.reads.lock().unwrap().push(id.to_string());
            let f = Arc::clone(&self.0.cookie_fn.lock().unwrap());
            f(id)
        }

        fn account_keys(&self, profile_dir: &str) -> Option<Vec<String>> {
            let f = Arc::clone(&self.0.keys_fn.lock().unwrap());
            f(profile_dir)
        }

        fn session_ended(&self, profile_dir: &str) -> bool {
            let ended = self.0.ended.lock().unwrap();
            ended.as_deref().is_some_and(|id| profile_dir.ends_with(id))
        }

        fn claude_changed(&self) -> bool {
            self.0.claude_changed.load(Ordering::SeqCst)
        }

        fn check_failed(&self) -> bool {
            let f = Arc::clone(&self.0.check_failed_fn.lock().unwrap());
            f()
        }

        fn log(&self, line: String) {
            self.0.lines.lock().unwrap().push(line);
        }

        fn on_change(&self) {
            self.0.changes.fetch_add(1, Ordering::SeqCst);
        }

        fn save(&self, id: &str, signed_in: Option<bool>) {
            let val = match signed_in {
                Some(true) => "true",
                Some(false) => "false",
                None => "null",
            };
            self.0.saved.lock().unwrap().push(format!("{id}={val}"));
        }

        fn retry_ms(&self) -> u64 {
            self.0.retry_ms
        }

        fn retry_for_ms(&self) -> u64 {
            self.0.retry_for_ms
        }

        fn sleep(&self, _duration: Duration, cancel_check: &dyn Fn() -> bool) -> bool {
            match &self.0.sleep_gate {
                Some(gate) => gate.wait_ticket(Some(cancel_check)),
                None => !cancel_check(),
            }
        }
    }

    fn check_all(t: &SignedInTracker<SharedDeps>, accounts: &[Account], running: &[String]) {
        t.check(accounts, running);
        for a in accounts {
            t.settled(&a.id);
        }
    }

    // 1. startup: last known state shows at once, before any read finishes
    #[test]
    fn startup_last_known_state_shows_immediately_before_reads_finish() {
        let gate = Arc::new(Gate::new());
        let gate_bg = Arc::clone(&gate);
        let deps = Arc::new(TestDeps::new(move |_| {
            gate_bg.wait_ticket(None);
            CookieCheck::Found
        }));
        let t = SignedInTracker::new(SharedDeps(Arc::clone(&deps)));
        let accounts = vec![
            main_account(),
            account("work", Some(false)),
            account("new", None),
        ];
        t.seed(&accounts);
        assert_eq!(
            t.cards(&accounts, &[]),
            CardChecks {
                signed_out: vec!["work".to_string()],
                checking: vec![],
            }
        );
        t.check(&accounts, &[]);
        gate.wait_for_waiters(2);
        assert_eq!(
            t.cards(&accounts, &[]),
            CardChecks {
                signed_out: vec!["work".to_string()],
                checking: vec![],
            }
        );
        gate.release_all(2);
        t.settled("work");
        t.settled("new");
        assert_eq!(
            t.cards(&accounts, &[]),
            CardChecks {
                signed_out: vec![],
                checking: vec![],
            }
        );
        assert_eq!(deps.saved_sorted(), vec!["new=true", "work=true"]);
        assert_eq!(deps.changes(), 1);
    }

    // 2. closed accounts: readable at once -> decided, no Checking, one log line each, read once
    #[test]
    fn closed_accounts_readable_at_once_decided_once() {
        let deps = Arc::new(TestDeps::new(|id| match id {
            "work" => CookieCheck::Found,
            "gone" => CookieCheck::Missing,
            "old" => CookieCheck::Expired,
            "blank" => CookieCheck::Empty,
            _ => unreachable!(),
        }));
        let t = SignedInTracker::new(SharedDeps(Arc::clone(&deps)));
        let accounts = vec![
            main_account(),
            account("work", None),
            account("gone", None),
            account("old", None),
            account("blank", None),
        ];
        check_all(&t, &accounts, &[]);
        assert_eq!(
            t.cards(&accounts, &[]),
            CardChecks {
                signed_out: vec!["gone".to_string(), "old".to_string(), "blank".to_string()],
                checking: vec![],
            }
        );
        let mut lines = deps.lines();
        lines.sort();
        assert_eq!(
            lines,
            vec![
                "card check blank: cookie empty",
                "card check gone: cookie not found",
                "card check old: cookie expired",
                "card check work: cookie found",
            ]
        );
        check_all(&t, &accounts, &[]);
        assert_eq!(deps.lines().len(), 4);
        assert_eq!(deps.saved_sorted().len(), 4);
    }

    // 3. same state as config: nothing saved, no redraw
    #[test]
    fn same_state_as_config_saves_nothing_and_triggers_no_redraw() {
        let deps = Arc::new(TestDeps::new(|_| CookieCheck::Missing));
        let t = SignedInTracker::new(SharedDeps(Arc::clone(&deps)));
        let accounts = vec![account("work", Some(false))];
        t.seed(&accounts);
        check_all(&t, &accounts, &[]);
        assert!(deps.saved_sorted().is_empty());
        assert_eq!(deps.changes(), 0);
    }

    // 4. (a) unreadable keeps last known state and shows Checking
    #[test]
    fn unreadable_keeps_last_known_state_and_shows_checking() {
        let state = Arc::new(Mutex::new(CookieCheck::Missing));
        let state_bg = Arc::clone(&state);
        let deps = Arc::new(TestDeps::new(move |_| state_bg.lock().unwrap().clone()));
        let gate = Arc::clone(deps.sleep_gate.as_ref().unwrap());
        let t = SignedInTracker::new(SharedDeps(Arc::clone(&deps)));
        let accounts = vec![account("work", None)];

        check_all(&t, &accounts, &[]);
        t.check(&accounts, &["work".to_string()]);
        *state.lock().unwrap() = busy();
        t.check(&accounts, &[]);
        gate.wait_for_waiters(1);
        assert_eq!(
            t.cards(&accounts, &[]),
            CardChecks {
                signed_out: vec!["work".to_string()],
                checking: vec!["work".to_string()],
            }
        );
        *state.lock().unwrap() = CookieCheck::Found;
        gate.release_one();
        t.settled("work");
        assert_eq!(
            t.cards(&accounts, &[]),
            CardChecks {
                signed_out: vec![],
                checking: vec![],
            }
        );
    }

    // 5. (a) no known state and unreadable -> no Not signed in, only Checking
    #[test]
    fn unknown_and_unreadable_shows_only_checking() {
        let deps = Arc::new(TestDeps::new(|_| busy()));
        let gate = Arc::clone(deps.sleep_gate.as_ref().unwrap());
        let t = SignedInTracker::new(SharedDeps(Arc::clone(&deps)));
        let accounts = vec![account("work", None)];
        t.check(&accounts, &[]);
        gate.wait_for_waiters(1);
        assert_eq!(
            t.cards(&accounts, &[]),
            CardChecks {
                signed_out: vec![],
                checking: vec!["work".to_string()],
            }
        );
        t.forget("work");
    }

    // 6. (b) after Close this account: retries every ~1 s until readable, then updates
    #[test]
    fn after_close_retries_until_readable_without_spawning_second_loop() {
        let seq = Arc::new(Mutex::new(VecDeque::from([
            CookieCheck::Found,
            busy(),
            busy(),
            busy(),
            CookieCheck::Missing,
        ])));
        let seq_bg = Arc::clone(&seq);
        let deps = Arc::new(TestDeps::new(move |_| {
            seq_bg
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(CookieCheck::Missing)
        }));
        let gate = Arc::clone(deps.sleep_gate.as_ref().unwrap());
        let t = SignedInTracker::new(SharedDeps(Arc::clone(&deps)));
        let accounts = vec![account("work", None)];

        check_all(&t, &accounts, &[]);
        let before_changes = deps.changes();
        deps.reads.lock().unwrap().clear();

        // Running: never read.
        t.check(&accounts, &["work".to_string()]);
        assert_eq!(
            t.cards(&accounts, &["work".to_string()]),
            CardChecks {
                signed_out: vec![],
                checking: vec![],
            }
        );
        assert!(deps.reads().is_empty());

        // Closed: locked for 3 reads, readable on 4th.
        t.check(&accounts, &[]);
        gate.wait_for_waiters(1);
        assert_eq!(
            t.cards(&accounts, &[]),
            CardChecks {
                signed_out: vec![],
                checking: vec!["work".to_string()],
            }
        );
        assert_eq!(deps.changes(), before_changes + 1);

        gate.release_one();
        gate.wait_for_waiters(1);
        gate.release_one();
        gate.wait_for_waiters(1);
        // Repeated check while retrying must not start a second loop.
        t.check(&accounts, &[]);
        assert_eq!(
            t.cards(&accounts, &[]),
            CardChecks {
                signed_out: vec![],
                checking: vec!["work".to_string()],
            }
        );
        gate.release_one();
        t.settled("work");

        assert_eq!(deps.reads().len(), 4);
        assert_eq!(deps.changes(), before_changes + 2);
        assert_eq!(
            t.cards(&accounts, &[]),
            CardChecks {
                signed_out: vec!["work".to_string()],
                checking: vec![],
            }
        );
        assert_eq!(
            deps.lines(),
            vec![
                "card check work: cookie found",
                "card check work: cookie not found",
            ]
        );
    }

    // 7. (b) still locked after ~10 s: gives up, keeps last state, logs it
    #[test]
    fn still_locked_after_10s_gives_up_keeps_last_state_and_logs() {
        let mut raw = TestDeps::new(|_| busy());
        raw.sleep_gate = None; // run all 10 retries immediately
        let deps = Arc::new(raw);
        let t = SignedInTracker::new(SharedDeps(Arc::clone(&deps)));
        let accounts = vec![account("work", None)];
        check_all(&t, &accounts, &[]);

        assert_eq!(deps.reads().len(), 11);
        assert_eq!(
            t.cards(&accounts, &[]),
            CardChecks {
                signed_out: vec![],
                checking: vec![],
            }
        );
        assert_eq!(
            deps.lines(),
            vec![
                "card check work: cookie DB unreadable (copy failed (EBUSY)) for ~10 s -> kept: unknown"
            ]
        );
        assert_eq!(deps.changes(), 2);
    }

    // 8. forget: next check reads the profile again
    #[test]
    fn forget_causes_next_check_to_read_again() {
        let state = Arc::new(Mutex::new(CookieCheck::Found));
        let state_bg = Arc::clone(&state);
        let deps = Arc::new(TestDeps::new(move |_| state_bg.lock().unwrap().clone()));
        let t = SignedInTracker::new(SharedDeps(Arc::clone(&deps)));
        let accounts = vec![account("work", None)];

        check_all(&t, &accounts, &[]);
        assert!(t.cards(&accounts, &[]).signed_out.is_empty());
        *state.lock().unwrap() = CookieCheck::Missing;
        t.forget("work");
        check_all(&t, &accounts, &[]);
        assert_eq!(t.cards(&accounts, &[]).signed_out, vec!["work"]);
    }

    // 9. guard 3: no cookie + account keys present/unreadable -> unknown, saved as null
    #[test]
    fn guard_3_account_keys_disagreement_or_unreadable_gives_unknown() {
        let deps = Arc::new(TestDeps::new(|_| CookieCheck::Missing));
        *deps.keys_fn.lock().unwrap() = Arc::new(|dir| {
            if dir.ends_with("kept") {
                Some(vec!["oauth:tokenCache".to_string()])
            } else if dir.ends_with("locked") {
                None
            } else {
                Some(Vec::new())
            }
        });
        let t = SignedInTracker::new(SharedDeps(Arc::clone(&deps)));
        let accounts = vec![
            main_account(),
            account("kept", Some(true)),
            account("locked", Some(true)),
            account("gone", Some(true)),
        ];
        t.seed(&accounts);
        check_all(&t, &accounts, &[]);
        assert_eq!(t.cards(&accounts, &[]).signed_out, vec!["gone"]);
        assert_eq!(t.unknown(&accounts), vec!["kept", "locked"]);
        assert_eq!(
            deps.saved_sorted(),
            vec!["gone=false", "kept=null", "locked=null"]
        );
        let lines = deps.lines();
        assert!(lines.contains(
            &"card check kept: cookie not found, account keys present -> unknown".to_string()
        ));
        assert!(lines.contains(
            &"card check locked: cookie not found, account keys unreadable -> unknown".to_string()
        ));
    }

    #[test]
    fn a_session_that_ended_inside_claude_shows_even_with_the_cookie_and_the_keys_there() {
        for cookie in [CookieCheck::Found, CookieCheck::Missing] {
            let deps = Arc::new(TestDeps::new(move |_| cookie.clone()));
            *deps.keys_fn.lock().unwrap() =
                Arc::new(|_| Some(vec!["lastKnownAccountUuid".to_string()]));
            *deps.ended.lock().unwrap() = Some("ended".to_string());
            let t = SignedInTracker::new(SharedDeps(Arc::clone(&deps)));
            let accounts = vec![account("ended", Some(true)), account("other", Some(true))];
            t.seed(&accounts);
            check_all(&t, &accounts, &[]);
            assert_eq!(t.cards(&accounts, &[]).signed_out, vec!["ended"]);
            assert!(deps
                .lines()
                .iter()
                .any(|l| l.ends_with(", session ended inside Claude")));
        }
    }

    // 10. guard 2, round 1 after Claude update: all signed-in flip -> all unknown & unsure=true
    #[test]
    fn guard_2_round_1_all_flip_after_claude_update_marks_all_unknown() {
        let deps = Arc::new(TestDeps::new(|_| CookieCheck::Missing));
        deps.claude_changed.store(true, Ordering::SeqCst);
        let t = SignedInTracker::new(SharedDeps(Arc::clone(&deps)));
        let accounts = vec![
            main_account(),
            account("work", Some(true)),
            account("home", Some(true)),
            account("never", None),
        ];
        t.seed(&accounts);
        check_all(&t, &accounts, &[]);
        assert!(t.cards(&accounts, &[]).signed_out.is_empty());
        assert_eq!(t.unknown(&accounts), vec!["work", "home", "never"]);
        assert!(t.unsure());
        assert_eq!(
            deps.saved_sorted(),
            vec!["home=null", "never=null", "work=null"]
        );
        assert!(deps.lines().iter().any(|l| {
            l == "card check work: cookie not found -> unknown (every signed-in card flipped after a Claude update)"
        }));
    }

    // 11. guard 2: one card of several flipping stays Not signed in
    #[test]
    fn guard_2_single_card_flip_after_claude_update_stays_signed_out() {
        let deps = Arc::new(TestDeps::new(|id| {
            if id == "work" {
                CookieCheck::Missing
            } else {
                CookieCheck::Found
            }
        }));
        deps.claude_changed.store(true, Ordering::SeqCst);
        let t = SignedInTracker::new(SharedDeps(Arc::clone(&deps)));
        let accounts = vec![
            main_account(),
            account("work", Some(true)),
            account("home", Some(true)),
        ];
        t.seed(&accounts);
        check_all(&t, &accounts, &[]);
        assert_eq!(t.cards(&accounts, &[]).signed_out, vec!["work"]);
        assert!(!t.unsure());
    }

    // 12. guard 2: without a Claude change a flip applies at once
    #[test]
    fn guard_2_without_claude_change_flips_apply_immediately() {
        let deps = Arc::new(TestDeps::new(|_| CookieCheck::Missing));
        let t = SignedInTracker::new(SharedDeps(Arc::clone(&deps)));
        let accounts = vec![
            main_account(),
            account("work", Some(true)),
            account("home", Some(true)),
        ];
        t.seed(&accounts);
        check_all(&t, &accounts, &[]);
        assert_eq!(t.cards(&accounts, &[]).signed_out, vec!["work", "home"]);
    }

    // 13. round 2 with both signals broken: failed self-check keeps cards unknown
    #[test]
    fn round_2_failed_self_check_suppresses_signed_out_label() {
        let accounts = vec![main_account(), account("work", None), account("home", None)];
        for failed in [true, false] {
            let deps = Arc::new(TestDeps::new(|_| CookieCheck::Missing));
            *deps.check_failed_fn.lock().unwrap() = Arc::new(move || failed);
            let t = SignedInTracker::new(SharedDeps(Arc::clone(&deps)));
            t.seed(&accounts);
            check_all(&t, &accounts, &[]);
            if failed {
                assert!(t.cards(&accounts, &[]).signed_out.is_empty());
                assert_eq!(t.unknown(&accounts), vec!["work", "home"]);
                assert!(deps.lines().contains(
                    &"card check work: cookie not found -> unknown (the last self-check failed)"
                        .to_string()
                ));
            } else {
                assert_eq!(t.cards(&accounts, &[]).signed_out, vec!["work", "home"]);
            }
        }
    }

    // 14. guard 2: card already remembered as not signed in is decided at once in round 1
    #[test]
    fn guard_2_already_signed_out_card_is_decided_immediately_in_round_1() {
        let deps = Arc::new(TestDeps::new(|_| CookieCheck::Missing));
        deps.claude_changed.store(true, Ordering::SeqCst);
        let t = SignedInTracker::new(SharedDeps(Arc::clone(&deps)));
        let accounts = vec![
            main_account(),
            account("gone", Some(false)),
            account("work", Some(true)),
        ];
        t.seed(&accounts);
        check_all(&t, &accounts, &[]);
        assert_eq!(t.cards(&accounts, &[]).signed_out, vec!["gone"]);
        assert_eq!(deps.saved_sorted(), vec!["work=null"]);
    }

    // 15. signed-out decision waits for an in-progress self-check, then follows its result
    #[test]
    fn signed_out_decision_waits_for_running_self_check() {
        for failed in [true, false] {
            let sc_gate = Arc::new(Gate::new());
            let sc_gate_bg = Arc::clone(&sc_gate);
            let deps = Arc::new(TestDeps::new(|_| CookieCheck::Missing));
            *deps.check_failed_fn.lock().unwrap() = Arc::new(move || {
                sc_gate_bg.wait_ticket(None);
                failed
            });
            let t = SignedInTracker::new(SharedDeps(Arc::clone(&deps)));
            let accounts = vec![main_account(), account("work", None)];
            t.seed(&accounts);
            t.check(&accounts, &[]);
            sc_gate.wait_for_waiters(1);
            assert!(
                deps.saved_sorted().is_empty(),
                "must not decide while self-check is running"
            );
            sc_gate.release_one();
            t.settled("work");
            assert_eq!(
                deps.saved_sorted(),
                vec![if failed { "work=null" } else { "work=false" }]
            );
        }
    }

    // 16. forget during in-flight slow cookie read cancels and NEVER writes state for removed card
    #[test]
    fn forget_during_in_flight_read_cancels_and_never_saves_removed_account() {
        let read_gate = Arc::new(Gate::new());
        let read_gate_bg = Arc::clone(&read_gate);
        let deps = Arc::new(TestDeps::new(move |_| {
            read_gate_bg.wait_ticket(None);
            CookieCheck::Missing
        }));
        let t = SignedInTracker::new(SharedDeps(Arc::clone(&deps)));
        let accounts = vec![main_account(), account("work", Some(true))];
        t.seed(&accounts);
        t.check(&accounts, &[]);
        read_gate.wait_for_waiters(1);

        // Account removed while cookie read is still in flight.
        t.forget("work");
        read_gate.release_one();
        // Give the cancelled worker a brief moment to finish unwinding.
        thread::sleep(Duration::from_millis(50));

        assert!(
            deps.saved_sorted().is_empty(),
            "delayed read for a removed account must NEVER call save"
        );
        assert!(
            deps.lines().is_empty(),
            "cancelled worker must not log a decision for a removed account"
        );
    }

    // 17. forget during retry loop wakes up immediately, clears Checking and never saves
    #[test]
    fn forget_during_retry_cancels_checking_immediately() {
        let deps = Arc::new(TestDeps::new(|_| busy()));
        let gate = Arc::clone(deps.sleep_gate.as_ref().unwrap());
        let t = SignedInTracker::new(SharedDeps(Arc::clone(&deps)));
        let accounts = vec![account("work", Some(true))];
        t.seed(&accounts);
        t.check(&accounts, &[]);
        gate.wait_for_waiters(1);
        assert_eq!(t.cards(&accounts, &[]).checking, vec!["work"]);

        t.forget("work");
        assert!(t.cards(&accounts, &[]).checking.is_empty());
        assert!(deps.saved_sorted().is_empty());
    }
}
