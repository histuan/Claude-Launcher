// Temporary folders and stand-ins for the sign-in tests. Nothing here starts, closes or looks for a real program.
use std::cell::{Cell, RefCell};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::disk::Disk;
use super::marker::{Marker, Paths, State};
use super::{recover_pending, Notice, Programs, RecoveryChoice, SignIn, StartupOutcome};
use crate::api::{Account, MarkerAccount, SignInStatus};
use crate::store::{self, ConfigStore};

static SEQ: AtomicU64 = AtomicU64::new(0);

/// Thread-safe interior mutability for `Disk::faults` so `Disk` stays `Send + Sync` in test builds.
#[derive(Default)]
pub struct SyncCell<T>(Mutex<T>);

impl<T: Copy> SyncCell<T> {
    pub fn get(&self) -> T {
        *self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set(&self, val: T) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = val;
    }

    pub fn replace(&self, val: T) -> T {
        std::mem::replace(&mut *self.0.lock().unwrap_or_else(|e| e.into_inner()), val)
    }
}

#[derive(Default)]
pub struct SyncRef<T>(Mutex<T>);

impl<T> SyncRef<T> {
    pub fn borrow(&self) -> MutexGuard<'_, T> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn borrow_mut(&self) -> MutexGuard<'_, T> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// What the test makes go wrong on the disk.
#[derive(Default)]
pub struct Faults {
    /// Changes still allowed before the launcher "dies": every later change fails, as if the process were gone.
    pub allowed: SyncCell<Option<usize>>,
    pub died: SyncCell<bool>,
    /// Windows error for every change of this kind whose path contains this text.
    pub fail: SyncRef<Option<(&'static str, String, i32)>>,
    pub profiles_on_other_drive: SyncCell<bool>,
    pub main_on_other_drive: SyncCell<bool>,
    pub free_bytes: SyncRef<Option<Result<u64, i32>>>,
}

impl Faults {
    pub fn check(&self, what: &str, path: &Path) -> io::Result<()> {
        if let Some(left) = self.allowed.get() {
            if left == 0 {
                self.died.set(true);
                return Err(io::Error::other("the launcher was closed here"));
            }
            self.allowed.set(Some(left - 1));
        }
        match &*self.fail.borrow() {
            Some((kind, text, code)) if *kind == what && path.to_string_lossy().contains(text) => {
                Err(io::Error::from_raw_os_error(*code))
            }
            _ => Ok(()),
        }
    }

    pub fn same_volume(&self, a: &str, b: &str) -> Option<bool> {
        let in_profiles = |p: &str| p.contains("ClaudeProfiles");
        let in_launcher = |p: &str| p.contains("main-profile");
        if in_profiles(a) != in_profiles(b) && self.profiles_on_other_drive.get() {
            return Some(false);
        }
        if in_launcher(a) != in_launcher(b) && self.main_on_other_drive.get() {
            return Some(false);
        }
        None
    }
}

pub struct FakePrograms {
    pub close: RefCell<Result<bool, String>>,
    pub in_use: RefCell<Result<bool, String>>,
    pub main_running: Cell<bool>,
    pub closed: Cell<usize>,
}

impl Programs for FakePrograms {
    fn close_main(&self) -> Result<bool, String> {
        self.closed.set(self.closed.get() + 1);
        self.close.borrow().clone()
    }

    fn in_use(&self, main: bool, _dirs: &[&str]) -> Result<bool, String> {
        if main && self.main_running.get() {
            return Ok(true);
        }
        self.in_use.borrow().clone()
    }
}

pub struct World {
    pub root: PathBuf,
    pub paths: Paths,
    pub slot: PathBuf,
    pub card: PathBuf,
    pub disk: Disk,
    pub programs: FakePrograms,
    pub config: ConfigStore,
    pub fail_save: Cell<bool>,
    pub asked: Cell<usize>,
    pub log: RefCell<Vec<String>>,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

pub fn profile(dir: &Path, owner: &str) {
    fs::create_dir_all(dir.join("Network")).unwrap();
    fs::write(dir.join("owner.txt"), owner).unwrap();
    fs::write(dir.join("Network").join("Cookies"), owner).unwrap();
}

/// Whose profile this is, only if it is whole.
pub fn owner(dir: &Path) -> Option<String> {
    let a = fs::read_to_string(dir.join("owner.txt")).ok()?;
    let b = fs::read_to_string(dir.join("Network").join("Cookies")).ok()?;
    (a == b).then_some(a)
}

impl World {
    /// The Main profile in its folder and only the Main card.
    pub fn new(name: &str) -> Self {
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let base = fs::canonicalize(std::env::temp_dir()).unwrap();
        let base = base.to_string_lossy().replacen(r"\\?\", "", 1);
        let root =
            PathBuf::from(base).join(format!("launcher-si-{name}-{}-{seq}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let local = root.join("Local");
        let user = root.join("User");
        let slot = local.join("Claude-Data").join("claude_x");
        fs::create_dir_all(&user).unwrap();
        profile(&slot, "MAIN");
        let mut disk = Disk::new();
        disk.retry_for = Duration::ZERO;
        Self {
            paths: Paths {
                local_appdata: local.to_string_lossy().into_owned(),
                user_profile: user.to_string_lossy().into_owned(),
            },
            card: user.join("ClaudeProfiles").join("work"),
            config: ConfigStore::load(root.join("Config")).unwrap(),
            root,
            slot,
            disk,
            programs: FakePrograms {
                close: RefCell::new(Ok(true)),
                in_use: RefCell::new(Ok(false)),
                main_running: Cell::new(false),
                closed: Cell::new(0),
            },
            fail_save: Cell::new(false),
            asked: Cell::new(0),
            log: RefCell::new(Vec::new()),
        }
    }

    /// Adds the "work" card with a saved session.
    pub fn with_card(self) -> Self {
        profile(&self.card, "OLD");
        let dir = self.card.to_string_lossy().into_owned();
        self.config
            .update(|c| {
                let mut next = c.clone();
                next.accounts.push(Account {
                    id: "work".into(),
                    label: Some("Work".into()),
                    email: None,
                    real_name: None,
                    photo: None,
                    profile_dir: Some(dir),
                    signed_in: Some(false),
                    color: None,
                    last_opened: None,
                });
                next
            })
            .unwrap();
        self
    }

    pub fn account(&self, is_new: bool) -> MarkerAccount {
        MarkerAccount {
            id: "work".into(),
            label: "Work".into(),
            profile_dir: self.card.to_string_lossy().into_owned(),
            is_new,
            email: None,
            real_name: None,
        }
    }

    pub fn slot_text(&self) -> String {
        self.slot.to_string_lossy().into_owned()
    }

    pub fn stash(&self) -> PathBuf {
        PathBuf::from(self.paths.stash_for(&self.slot_text()))
    }

    pub fn stash_v1(&self) -> PathBuf {
        PathBuf::from(format!("{}.launcher-stash", self.slot_text()))
    }

    pub fn beside_card(&self, suffix: &str) -> PathBuf {
        PathBuf::from(format!("{}{suffix}", self.card.to_string_lossy()))
    }

    pub fn marker(&self, is_new: bool, stashed: bool) -> Marker {
        let account = self.account(is_new);
        Marker::new(&self.paths, &self.slot_text(), stashed, account, true, 1).unwrap()
    }

    /// Starts now: folders made before this call are older than the sign-in.
    pub fn marker_v1(&self, is_new: bool, stashed: bool) -> Marker {
        std::thread::sleep(Duration::from_millis(20));
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        Marker {
            version: 1,
            started_at: now.as_millis() as u64,
            stash: self.stash_v1().to_string_lossy().into_owned(),
            ..self.marker(is_new, stashed)
        }
    }

    pub fn save_marker(&self, marker: &Marker, state: State) {
        let marker = Marker {
            state,
            ..marker.clone()
        };
        let file = self.paths.marker_file();
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, serde_json::to_string(&marker).unwrap()).unwrap();
    }

    pub fn flow<T>(&self, run: impl FnOnce(&SignIn) -> T) -> T {
        run(&SignIn {
            paths: &self.paths,
            disk: &self.disk,
            programs: &self.programs,
            save_card: &|account| {
                if self.fail_save.get() {
                    return Err("config could not be saved".into());
                }
                self.config
                    .update(|c| store::after_sign_in(c, account))
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            },
            log: &|line| self.log.borrow_mut().push(line),
        })
    }

    /// Set aside, a session signed in to the slot, then to the card. None: it stopped before a session existed.
    pub fn sign_in(&self, is_new: bool) -> Option<SignInStatus> {
        self.flow(|f| {
            let marker = f
                .set_aside_main(&self.slot_text(), self.account(is_new), true, 1)
                .ok()?;
            profile(&self.slot, "NEW");
            Some(f.adopt(marker))
        })
    }

    pub fn startup(&self) -> Option<Notice> {
        self.flow(|f| {
            match recover_pending(f, &|_, _| {
                self.asked.set(self.asked.get() + 1);
                RecoveryChoice::Restore
            }) {
                StartupOutcome::Done { .. } | StartupOutcome::Continue(_) => None,
                StartupOutcome::Notice(notice) => Some(notice),
            }
        })
    }

    /// Every whole or partial profile under the temporary folder that belongs to `who`.
    pub fn copies_of(&self, who: &str) -> Vec<PathBuf> {
        fn walk(dir: &Path, who: &str, found: &mut Vec<PathBuf>) {
            for entry in fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if entry.file_type().unwrap().is_dir() {
                    walk(&path, who, found);
                } else if entry.file_name() == "owner.txt"
                    && fs::read_to_string(&path).unwrap() == who
                {
                    found.push(dir.to_path_buf());
                }
            }
        }
        let mut found = Vec::new();
        walk(&self.root, who, &mut found);
        found
    }

    pub fn profiles(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.card.parent().unwrap())
            .map(|dir| {
                dir.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    /// The card's saved state, read again from the disk. None: there is no card.
    pub fn saved_card(&self) -> Option<Option<bool>> {
        let config = ConfigStore::load(self.root.join("Config")).unwrap();
        let cards: Vec<_> = config
            .current()
            .accounts
            .into_iter()
            .filter(|a| a.id == "work")
            .collect();
        assert!(cards.len() <= 1, "the card was added twice");
        cards.first().map(|a| a.signed_in)
    }

    #[cfg(target_os = "windows")]
    pub fn junction(link: &Path, target: &Path) {
        let out = std::process::Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }
}
