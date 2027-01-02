// Sign-in by snapshot (docs/WINDOWS.md §4): folder operations, startup recovery, the live flow
// state machine (`flow.rs`) and Tauri commands.
//
// Above everything else: the Main profile is never deleted and there is always exactly one copy of it. It only ever
// moves by rename, and the folder in its place is deleted only while the Main profile is known to be set aside.
mod disk;
pub mod flow;
#[cfg(test)]
mod flow_tests;
pub mod marker;
#[cfg(test)]
mod recovery_tests;
#[cfg(test)]
mod test_world;

use std::fs;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Emitter, Manager};

use crate::accounts::{self, AccountsState};
use crate::api::{Account, ActionError, ActionResult, MarkerAccount, SignInStatus, SignInTarget};
use crate::claude;
use crate::claude::cookies::claude_version;
use crate::claude::profile::{
    describe_profile_lookup, resolve_default_profile_live, validate_main_path, DefaultProfile,
    MainProfileGuardError, STASH_SUFFIX,
};
use crate::claude::{ClaudeLookup, ProcessQueryError};
use crate::log::{self, TimingsLog};
use crate::store::{self, ConfigStore};
use crate::text;
use crate::updates::Updates;
use crate::window;

pub use disk::exists;
use disk::{real_dir_exists, Disk};
use flow::{DefaultWindows, FlowSystem, FlowTimings, SignInFlow};
use marker::{Marker, MarkerRead, Paths, State};

#[derive(Debug, Clone, PartialEq, Eq)]
struct ActiveLiveSignIn {
    target_card_id: Option<String>,
}

/// Tracks a sign-in that is starting or active in memory (even before the marker hits disk).
/// Refuses Open, Close and Remove on Main and on the target card while held.
pub(super) struct LiveSignInSlot {
    inner: Mutex<Option<ActiveLiveSignIn>>,
}

pub(super) struct LiveSignInGuard<'a> {
    slot: &'a LiveSignInSlot,
    committed: bool,
}

impl LiveSignInSlot {
    pub(super) const fn new() -> Self {
        Self {
            inner: Mutex::new(None),
        }
    }

    pub(super) fn try_reserve(
        &self,
        target_card_id: Option<String>,
    ) -> Option<LiveSignInGuard<'_>> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.is_some() {
            return None;
        }
        *g = Some(ActiveLiveSignIn { target_card_id });
        Some(LiveSignInGuard {
            slot: self,
            committed: false,
        })
    }

    pub(super) fn is_active(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    pub(super) fn clear(&self) {
        *self.inner.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub(super) fn refuses(&self, account: &Account) -> bool {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some(live) = g.as_ref() else {
            return false;
        };
        store::is_main(account)
            || live
                .target_card_id
                .as_deref()
                .is_some_and(|id| id == account.id)
    }
}

impl LiveSignInGuard<'_> {
    pub(super) fn set_target_card(&self, card_id: String) {
        let mut g = self.slot.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(live) = g.as_mut() {
            live.target_card_id = Some(card_id);
        }
    }

    pub(super) fn commit(mut self) {
        self.committed = true;
    }
}

impl Drop for LiveSignInGuard<'_> {
    fn drop(&mut self) {
        if !self.committed {
            self.slot.clear();
        }
    }
}

/// Set while the live Tauri app has a sign-in starting or active in memory (even before the marker
/// hits disk). Never touched by unit tests calling `refuses(&paths, ...)` directly.
static ACTIVE_LIVE_SIGN_IN: LiveSignInSlot = LiveSignInSlot::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryChoice {
    Restore,
    Continue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartupOutcome {
    /// Nothing left to show or resume (`reopen_main` is true when a marker with `main_was_running`
    /// was cleanly restored or adopted, matching 1.0.6).
    Done { reopen_main: bool },
    /// Show this warning notice to the person.
    Notice(Notice),
    /// Resume this verified signing-in marker (Main profile is proven set aside as a real folder).
    Continue(Marker),
}

/// The card's previous session waits here until the new one is in place.
const OLD_SUFFIX: &str = ".launcher-old";
/// A copy coming from another drive has this name until it is complete.
const NEW_SUFFIX: &str = ".launcher-new";

/// What a sign-in needs to know about running programs. An error means "could not tell", which counts as running.
pub trait Programs {
    /// Ends the Claude that uses the Main folder. `false`: it is still running.
    fn close_main(&self) -> Result<bool, String>;
    /// `main`: also the Claude of the Main folder, whose process does not say which folder it uses.
    fn in_use(&self, main: bool, dirs: &[&str]) -> Result<bool, String>;
}

struct LivePrograms {
    known_exe: Option<String>,
}

impl Programs for LivePrograms {
    fn close_main(&self) -> Result<bool, String> {
        claude::close_profile(None, self.known_exe.as_deref()).map_err(|e| e.to_string())
    }

    fn in_use(&self, main: bool, dirs: &[&str]) -> Result<bool, String> {
        let exe = self.known_exe.as_deref();
        let main_running =
            main && claude::is_profile_running_strict(None, exe).map_err(|e| e.to_string())?;
        Ok(main_running || claude::is_folder_in_use(dirs, exe).map_err(|e| e.to_string())?)
    }
}

pub struct SignIn<'a> {
    pub paths: &'a Paths,
    pub disk: &'a Disk,
    pub programs: &'a dyn Programs,
    /// Saves the signed-in card in the config. May run twice for the same card.
    pub save_card: &'a dyn Fn(&MarkerAccount) -> Result<(), String>,
    pub log: &'a dyn Fn(String),
}

impl SignIn<'_> {
    // ---------- Start ----------

    /// Saves the marker and sets the Main profile aside. The Main Claude must be closed already. On an error nothing
    /// was moved.
    pub fn set_aside_main(
        &self,
        slot: &str,
        account: MarkerAccount,
        main_was_running: bool,
        started_at: u64,
    ) -> Result<Marker, ActionError> {
        let folder = |err: String| {
            (self.log)(format!("sign-in: could not start: {err}"));
            ActionError::Folder
        };
        let io_folder = |err: io::Error| folder(err.to_string());

        let stashed = real_dir_exists(slot).map_err(io_folder)?;
        let marker = Marker::new(
            self.paths,
            slot,
            stashed,
            account,
            main_was_running,
            started_at,
        )
        .map_err(folder)?;
        let card = &marker.account.profile_dir;

        // Something from another sign-in is still there: never write over it.
        if marker::read(self.paths) != MarkerRead::Missing
            || exists(&format!("{slot}{STASH_SUFFIX}")).map_err(io_folder)?
            || !set_aside_folders(self.paths).map_err(io_folder)?.is_empty()
        {
            return Err(ActionError::Pending);
        }
        // Even a loose file at the stash path (skipped by `set_aside_folders`) must stop start:
        // after a crash, recovery could mistake it for a set-aside Main profile (1.0.6 lesson 2).
        if exists(&marker.stash).map_err(io_folder)? {
            return Err(folder(
                "the Main profile's waiting place is already taken".to_string(),
            ));
        }
        // Also asked for a card that is signed in again: its drive may be disconnected.
        if exists(card).map_err(io_folder)? && marker.account.is_new {
            return Err(folder("the new card's folder already exists".to_string()));
        }
        if !self
            .disk
            .same_volume(slot, &marker.stash)
            .map_err(io_folder)?
        {
            return Err(folder("the Main profile is on another drive".to_string()));
        }
        if self.programs.in_use(true, &[slot, card]).map_err(folder)? {
            return Err(ActionError::ProfileInUse);
        }

        // Its existence means something during the move (see `place_session`): none may be left from before.
        self.disk
            .remove_tree(&self.paths.discard())
            .and_then(|()| self.disk.create_dir(&self.paths.stash_root()))
            .map_err(io_folder)?;
        let moved = self.write_marker(&marker).and_then(|()| {
            if marker.stashed {
                self.disk.move_dir(&marker.slot, &marker.stash)
            } else {
                Ok(())
            }
        });
        if let Err(err) = moved {
            // Nothing moved. If the marker cannot be deleted either, the next start does it.
            let _ = self.delete_marker();
            return Err(io_folder(err));
        }
        Ok(marker)
    }

    // ---------- The new session ----------

    /// Moves the signed-in session from the Main folder to its card, brings the Main profile back and saves the card.
    /// The sign-in Claude must be closed and its session saved to disk already.
    pub fn adopt(&self, marker: Marker) -> SignInStatus {
        let result = self.try_adopt(marker.clone());
        self.settled(&marker, result)
    }

    /// Undoes an active sign-in (Cancel or failed launch). The sign-in Claude must be closed already.
    pub(super) fn cancel_session(&self, mut marker: Marker) -> SignInStatus {
        let result = (|| {
            let card = marker.account.profile_dir.clone();
            let mut touched = old_folders(&card)?;
            let main_touched = real_dir_exists(&marker.stash)?;
            if main_touched {
                touched.extend([marker.slot.clone(), marker.stash.clone()]);
            }
            let touched_refs: Vec<_> = touched.iter().map(String::as_str).collect();
            self.require_free(main_touched, &touched_refs)?;
            self.undo(&mut marker)?;
            Ok(SignInStatus::Cancelled)
        })();
        self.settled(&marker, result)
    }

    /// Called when `finish` finds that the Main profile is already back in its slot (no stash):
    /// never closes Claude or deletes the slot. If the stash reappeared (or cannot be checked),
    /// fails without deleting anything and keeps the marker; only moves `.launcher-old` when the
    /// card folder is free.
    pub(super) fn abort_main_in_slot(&self, mut marker: Marker) -> SignInStatus {
        let result = (|| {
            if real_dir_exists(&marker.stash)? || exists(&marker.stash)? {
                return Err(io::Error::other(
                    "the set-aside Main profile is still present",
                ));
            }
            if marker.stashed && !exists(&marker.slot)? {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "the Main profile is not in its folder and not where it was set aside",
                ));
            }
            let card = marker.account.profile_dir.clone();
            let olds = old_folders(&card)?;
            let partial = format!("{card}{NEW_SUFFIX}");
            let mut card_touched = Vec::new();
            if exists(&partial)? {
                card_touched.push(partial.clone());
            }
            let restore_old = !marker.account.is_new && !exists(&card)? && !olds.is_empty();
            if restore_old {
                card_touched.push(card.clone());
                card_touched.extend(olds.iter().cloned());
            }
            let touched_refs: Vec<_> = card_touched.iter().map(String::as_str).collect();
            self.require_free(false, &touched_refs)?;

            if marker.state != State::SigningIn {
                self.set_state(&mut marker, State::SigningIn)?;
            }
            self.disk.remove_tree(&partial)?;
            if restore_old {
                if let Some(old) = olds.last() {
                    self.disk.move_dir(old, &card)?;
                }
            }
            self.disk.remove_empty_dir(&self.paths.stash_root());
            self.remove_discard();
            self.delete_marker()?;
            Ok(SignInStatus::Failed { stash_path: None })
        })();
        self.settled(&marker, result)
    }

    fn try_adopt(&self, mut marker: Marker) -> io::Result<SignInStatus> {
        let card = marker.account.profile_dir.clone();
        self.require_free(true, &[&marker.slot, &card])?;
        let card_there = exists(&card)?;
        // Without the set-aside folder, the one in the slot is the Main profile itself.
        if !self.session_in_slot(&marker)? || (marker.account.is_new && card_there) {
            self.undo(&mut marker)?;
            return Ok(SignInStatus::Failed { stash_path: None });
        }

        let ready = (|| {
            if card_there {
                self.disk.move_dir(&card, &next_old_folder(&card)?)?;
            }
            self.set_state(&mut marker, State::Moving)
        })();
        if let Err(err) = ready {
            (self.log)(format!("sign-in: could not prepare the card: {err}"));
            self.undo(&mut marker)?;
            return Ok(SignInStatus::Failed { stash_path: None });
        }
        self.finish(marker)
    }

    /// From `Moving` or `Adopted` to the end. Every step can run again after an interruption.
    fn finish(&self, mut marker: Marker) -> io::Result<SignInStatus> {
        let card = marker.account.profile_dir.clone();
        if marker.state == State::Moving {
            if !exists(&card)? {
                if let Err(err) = self.place_session(&marker) {
                    (self.log)(format!("sign-in: could not move the session: {err}"));
                    self.undo(&mut marker)?;
                    return Ok(SignInStatus::Failed { stash_path: None });
                }
            }
            self.set_state(&mut marker, State::Adopted)?;
        }

        self.restore_main(&marker)?;
        self.disk.step("save card", Path::new(&card))?;
        (self.save_card)(&marker.account).map_err(io::Error::other)?;
        for old in old_folders(&card)? {
            if let Err(err) = self.disk.remove_tree(&old) {
                (self.log)(format!(
                    "sign-in: could not delete the previous session: {err}"
                ));
            }
        }
        self.remove_discard();
        self.delete_marker()?;
        Ok(SignInStatus::Done {
            account: marker.account,
        })
    }

    /// Slot to card. The card's folder appears only when the session is whole in it. By then the session has left the
    /// slot too: a folder that shows up there later is one that the person started using, and is never touched.
    fn place_session(&self, marker: &Marker) -> io::Result<()> {
        let card = &marker.account.profile_dir;
        self.disk
            .create_dir(self.paths.card_dir("").trim_end_matches('\\'))?;
        let partial = format!("{card}{NEW_SUFFIX}");
        let discard = self.paths.discard();
        // The original leaves the slot only after the copy is complete.
        if !exists(&discard)? {
            if self.disk.same_volume(&marker.slot, card)? {
                return self.disk.move_dir(&marker.slot, card);
            }
            self.disk.remove_tree(&partial)?;
            self.disk.copy_tree(&marker.slot, &partial)?;
            self.disk.move_dir(&marker.slot, &discard)?;
        }
        self.disk.move_dir(&partial, card)
    }

    // ---------- Back to how it was ----------

    /// The Main profile goes back and the card keeps the session it had.
    fn undo(&self, marker: &mut Marker) -> io::Result<()> {
        let card = marker.account.profile_dir.clone();
        if marker.state != State::SigningIn {
            // Before anything is deleted: under `Moving`, the next start would take what is left of the session in the slot,
            // or the previous session once it is back in the card, for a complete new one.
            self.set_state(marker, State::SigningIn)?;
        }
        self.restore_main(marker)?;
        self.disk.remove_tree(&format!("{card}{NEW_SUFFIX}"))?;
        if !marker.account.is_new && !exists(&card)? {
            if let Some(old) = old_folders(&card)?.last() {
                self.disk.move_dir(old, &card)?;
            }
        }
        self.remove_discard();
        self.delete_marker()
    }

    /// Renames the Main profile back. Only its existence outside the slot proves that the slot holds something else.
    fn restore_main(&self, marker: &Marker) -> io::Result<()> {
        if real_dir_exists(&marker.stash)? {
            self.disk.remove_tree(&marker.slot)?;
            self.disk.move_dir(&marker.stash, &marker.slot)?;
        } else if marker.stashed && !exists(&marker.slot)? {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "the Main profile is not in its folder and not where it was set aside",
            ));
        }
        self.disk.remove_empty_dir(&self.paths.stash_root());
        Ok(())
    }

    // ---------- Recovery ----------

    /// Finishes or undoes an interrupted sign-in. A failure keeps the marker, so the next start tries again.
    pub fn recover(&self, marker: Marker) -> SignInStatus {
        let result = self.try_recover(marker.clone());
        self.settled(&marker, result)
    }

    fn try_recover(&self, mut marker: Marker) -> io::Result<SignInStatus> {
        let card = marker.account.profile_dir.clone();
        let moved = moved_by_1_0_x(&marker)?;
        // Under `Adopted` the card's folder must be there. Without it (lost in a power cut, deleted by someone), finishing
        // would delete the previous session with nothing in its place.
        let arrived =
            exists(&card)? || (marker.state == State::Moving && exists(&self.paths.discard())?);
        let session_waiting =
            marker.state == State::Moving && !arrived && self.session_in_slot(&marker)?;
        let mut touched = old_folders(&card)?;
        let main_touched = real_dir_exists(&marker.stash)? || session_waiting;
        if main_touched {
            if !self.programs.close_main().map_err(io::Error::other)? {
                return Err(io::Error::other("Claude is still running"));
            }
            touched.extend([marker.slot.clone(), marker.stash.clone()]);
        }
        let touched: Vec<_> = touched.iter().map(String::as_str).collect();
        self.require_free(main_touched, &touched)?;
        if moved {
            self.set_state(&mut marker, State::Adopted)?;
        }

        if marker.state != State::SigningIn && (session_waiting || arrived) {
            return self.finish(marker);
        }
        self.undo(&mut marker)?;
        Ok(SignInStatus::Cancelled)
    }

    // ---------- Helpers ----------

    /// The slot holds the sign-in's session, not the Main profile.
    fn session_in_slot(&self, marker: &Marker) -> io::Result<bool> {
        Ok(exists(&marker.slot)? && (!marker.stashed || real_dir_exists(&marker.stash)?))
    }

    /// Best effort, with no waiting because it also runs before the window opens: what stays is deleted at the next
    /// start or before the next sign-in.
    fn remove_discard(&self) {
        if let Err(err) = self.disk.remove_tree_now(&self.paths.discard()) {
            (self.log)(format!(
                "sign-in: could not delete the copied session: {err}"
            ));
        }
    }

    fn require_free(&self, main: bool, dirs: &[&str]) -> io::Result<()> {
        if !dirs.is_empty() && self.programs.in_use(main, dirs).map_err(io::Error::other)? {
            return Err(io::Error::other("a program is running from the folder"));
        }
        Ok(())
    }

    fn settled(&self, marker: &Marker, result: io::Result<SignInStatus>) -> SignInStatus {
        result.unwrap_or_else(|err| {
            (self.log)(format!("sign-in: stopped, kept for the next start: {err}"));
            // "Could not tell" shows the path too.
            let set_aside = !matches!(exists(&marker.stash), Ok(false));
            SignInStatus::Failed {
                stash_path: set_aside.then(|| marker.stash.clone()),
            }
        })
    }

    fn set_state(&self, marker: &mut Marker, state: State) -> io::Result<()> {
        let next = Marker {
            state,
            ..marker.clone()
        };
        self.write_marker(&next)?;
        *marker = next;
        Ok(())
    }

    fn write_marker(&self, marker: &Marker) -> io::Result<()> {
        let json = serde_json::to_vec_pretty(marker)?;
        self.disk.write_file(&self.paths.marker_file(), &json)
    }

    fn delete_marker(&self) -> io::Result<()> {
        self.disk.remove_file(&self.paths.marker_file())
    }
}

/// 1.0.x has no `Moving` state, so a crash between its move and its next marker leaves the session in the card with a
/// marker that still says `signing-in`. The time tells that session from a folder that was there before: the sign-in's
/// folder was filled after it started. With a folder still in the slot, a copy to another drive may be half done, so the
/// one in the card does not count.
fn moved_by_1_0_x(marker: &Marker) -> io::Result<bool> {
    let card = &marker.account.profile_dir;
    if marker.version != 1
        || marker.state != State::SigningIn
        || exists(&marker.slot)?
        || !exists(card)?
    {
        return Ok(false);
    }
    let meta = fs::symlink_metadata(claude::to_extended_length_path(card))?;
    if !meta.is_dir() || claude::is_reparse_point(&meta) {
        return Ok(false);
    }
    let filled = meta.modified()?;
    let filled = filled.duration_since(UNIX_EPOCH).unwrap_or_default();
    Ok(filled.as_millis() >= u128::from(marker.started_at)
        && (marker.account.is_new || !old_folders(card)?.is_empty()))
}

fn old_folder(card: &str, n: usize) -> String {
    if n == 1 {
        format!("{card}{OLD_SUFFIX}")
    } else {
        format!("{card}{OLD_SUFFIX}-{n}")
    }
}

const MAX_OLD_FOLDERS: usize = 9;

/// Previous sessions set aside, the most recent one last. More than one: an earlier one could not be deleted.
fn old_folders(card: &str) -> io::Result<Vec<String>> {
    let mut found = Vec::new();
    for n in 1..=MAX_OLD_FOLDERS {
        let dir = old_folder(card, n);
        if exists(&dir)? {
            found.push(dir);
        }
    }
    Ok(found)
}

/// Always after the ones already there, so that the last one is the session to put back.
fn next_old_folder(card: &str) -> io::Result<String> {
    for n in (1..=MAX_OLD_FOLDERS).rev() {
        if exists(&old_folder(card, n))? {
            if n == MAX_OLD_FOLDERS {
                return Err(io::Error::other("too many previous sessions set aside"));
            }
            return Ok(old_folder(card, n + 1));
        }
    }
    Ok(old_folder(card, 1))
}

/// Main profiles that are set aside right now, here or in the 1.0.x place.
/// Skips plain non-link files (like `desktop.ini`); directories and links are always reported.
pub(super) fn set_aside_folders(paths: &Paths) -> io::Result<Vec<String>> {
    let mut found = Vec::new();
    let claude_data = claude::win32_join(&paths.local_appdata, "Claude-Data");
    for (root, suffix) in [(paths.stash_root(), ""), (claude_data, STASH_SUFFIX)] {
        if !exists(&root)? {
            continue;
        }
        let root = match validate_main_path(&root, Some(&paths.local_appdata)) {
            // `Claude-Data` moved elsewhere by the person: no sign-in ever starts there.
            Err(MainProfileGuardError::EscapesLocalAppData) if !suffix.is_empty() => continue,
            other => other.map_err(io::Error::other)?,
        };
        for entry in fs::read_dir(&root)? {
            let entry = entry?;
            let meta = fs::symlink_metadata(entry.path())?;
            if meta.is_file() && !claude::is_reparse_point(&meta) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.to_lowercase().ends_with(suffix) {
                found.push(claude::win32_join(&root, &name));
            }
        }
    }
    Ok(found)
}

/// Whether `Continue sign-in` is safe at startup: ONLY when this version wrote the marker (one from
/// 1.0.x is always restored: `moving` does not exist there, and 1.0.5 kept the Main profile inside
/// `Claude-Data`, which Claude reports as renamed), it is still `signing-in`,
/// the card's drive is reachable, 1.0.x is proven not to have moved the session (`Ok(false)`),
/// and the Main profile is proven to be set aside as a real folder (never when `stashed == false`
/// or stash is missing/link).
pub fn can_continue(marker: &Marker) -> bool {
    marker.version == marker::VERSION
        && marker.state == State::SigningIn
        && marker.stashed
        && matches!(real_dir_exists(&marker.stash), Ok(true))
        && exists(&marker.account.profile_dir).is_ok()
        && matches!(moved_by_1_0_x(marker), Ok(false))
}

/// Each folder with the place it came from, for the person to move it back. An MSIX Main folder is just named `Claude`,
/// which does not tell the package it belongs to.
fn with_places(paths: &Paths, folders: &[String]) -> Vec<(String, Option<String>)> {
    let claude_data = claude::win32_join(&paths.local_appdata, "Claude-Data");
    let place = |folder: &str| {
        let name = folder.rsplit('\\').next()?;
        let lower = name.to_ascii_lowercase();
        let name = &name[..lower.strip_suffix(STASH_SUFFIX).unwrap_or(&lower).len()];
        lower
            .starts_with("claude_")
            .then(|| claude::win32_join(&claude_data, name))
    };
    folders
        .iter()
        .map(|folder| (folder.clone(), place(folder)))
        .collect()
}

// ---------- Startup ----------

/// A message for the person: title and body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub title: &'static str,
    pub body: String,
}

/// Runs before the window and before anything reads the Main profile.
/// `ask` receives `(notice, can_continue)` and returns the person's choice; `Continue` is honored
/// ONLY when `can_continue` is true (Main profile proven set aside as a real folder).
pub fn recover_pending(
    flow: &SignIn,
    ask: &dyn Fn(Notice, bool) -> RecoveryChoice,
) -> StartupOutcome {
    let marker = match marker::read(flow.paths) {
        MarkerRead::Valid(marker) => marker,
        MarkerRead::Missing => {
            return match set_aside_folders(flow.paths) {
                Ok(folders) if folders.is_empty() => {
                    flow.disk.remove_empty_dir(&flow.paths.stash_root());
                    flow.remove_discard();
                    StartupOutcome::Done { reopen_main: false }
                }
                Ok(folders) => {
                    (flow.log)(
                        "recovery: a Main profile is set aside without a marker".to_string(),
                    );
                    StartupOutcome::Notice(notice(text::set_aside_without_marker(&with_places(
                        flow.paths, &folders,
                    ))))
                }
                Err(err) => {
                    (flow.log)(format!(
                        "recovery: could not look for set-aside folders: {err}"
                    ));
                    StartupOutcome::Notice(notice(text::set_aside_unknown(&err.to_string())))
                }
            };
        }
        MarkerRead::Unreadable(reason) => {
            (flow.log)(format!("recovery: unreadable marker: {reason}"));
            return StartupOutcome::Notice(notice(text::unreadable_marker(
                &flow.paths.marker_file(),
                set_aside_folders(flow.paths)
                    .ok()
                    .map(|found| with_places(flow.paths, &found))
                    .as_deref(),
            )));
        }
    };

    // With the card's drive disconnected (or 1.0.x move check unreadable) nothing can be restored yet.
    if marker.state == State::SigningIn
        && exists(&marker.account.profile_dir).is_ok()
        && matches!(moved_by_1_0_x(&marker), Ok(false))
    {
        let allow_continue = can_continue(&marker);
        let choice = ask(
            notice(text::sign_in_interrupted(
                &marker.account.label,
                allow_continue,
            )),
            allow_continue,
        );
        if choice == RecoveryChoice::Continue && allow_continue {
            return StartupOutcome::Continue(marker);
        }
    }
    let status = flow.recover(marker.clone());
    (flow.log)(format!(
        "recovery: card {}: {}",
        marker.account.id,
        match &status {
            SignInStatus::Done { .. } => "sign-in finished",
            SignInStatus::Cancelled => "Main profile restored",
            _ => "failed",
        }
    ));
    let SignInStatus::Failed { stash_path } = status else {
        return StartupOutcome::Done {
            reopen_main: marker.main_was_running,
        };
    };
    StartupOutcome::Notice(failed_recovery_notice(flow.paths, &marker, stash_path))
}

fn failed_recovery_notice(paths: &Paths, marker: &Marker, stash_path: Option<String>) -> Notice {
    let main_lost = marker.stashed
        && matches!(exists(&marker.stash), Ok(false))
        && matches!(exists(&marker.slot), Ok(false));
    notice(if main_lost {
        text::main_profile_not_found(&marker.slot, &marker.stash)
    } else if exists(&marker.account.profile_dir).is_err() {
        text::card_folder_unreachable(&marker.account.profile_dir, stash_path.as_deref())
    } else {
        let unfinished = marker::read(paths) != MarkerRead::Missing;
        text::sign_in_failed(stash_path.as_deref(), unfinished)
    })
}

fn notice((title, body): (&'static str, String)) -> Notice {
    Notice { title, body }
}

fn recover_at_startup_with<FAsk, FReopen, FResume, FNotify>(
    flow: &SignIn,
    ask: FAsk,
    reopen_main: FReopen,
    resume_continued: FResume,
    notify: FNotify,
) where
    FAsk: Fn(&str, &str, bool) -> bool,
    FReopen: FnOnce(),
    FResume: FnOnce(Marker) -> Option<Notice>,
    FNotify: FnOnce(Notice),
{
    match recover_pending(flow, &|n, allow_continue| {
        if ask(n.title, &n.body, allow_continue) && allow_continue {
            RecoveryChoice::Continue
        } else {
            RecoveryChoice::Restore
        }
    }) {
        StartupOutcome::Done { reopen_main: true } => reopen_main(),
        StartupOutcome::Done { reopen_main: false } => {}
        StartupOutcome::Notice(notice) => notify(notice),
        StartupOutcome::Continue(marker) => {
            if let Some(notice) = resume_continued(marker) {
                notify(notice);
            }
        }
    }
}

/// Returns what the person still has to read.
pub fn recover_at_startup(
    manager: &SignInManager,
    config: &ConfigStore,
    log: &TimingsLog,
) -> Option<Notice> {
    let write = |line: String| {
        eprintln!("{line}");
        log.write(line);
    };
    let Some(paths) = Paths::from_env() else {
        write("recovery: LOCALAPPDATA or USERPROFILE is not set".to_string());
        return None;
    };
    let known_exe = config.current().claude_app.map(|app| app.exe);
    if let Some(exe) = known_exe.as_deref() {
        manager.set_known_exe(exe);
    }
    let reopen_exe = known_exe.clone();
    let programs = LivePrograms { known_exe };
    let flow = SignIn {
        paths: &paths,
        disk: &Disk::new(),
        programs: &programs,
        save_card: &|account| {
            config
                .update(|c| store::after_sign_in(c, account))
                .map(|_| ())
                .map_err(|e| e.to_string())
        },
        log: &write,
    };
    let mut unread = None;
    recover_at_startup_with(
        &flow,
        window::ask_recovery_choice,
        || {
            // Parity with 1.0.6 (`SignInFlow::restore` + `openDefaultClaude`): after a clean
            // Restore or Adopted recovery, reopen Main Claude when it had a visible window.
            let exe = reopen_exe.filter(|p| Path::new(p).exists()).or_else(|| {
                match accounts::find_claude_logged(config, log) {
                    ClaudeLookup::Found { app, .. } => {
                        manager.set_known_exe(&app.exe);
                        Some(app.exe)
                    }
                    _ => None,
                }
            });
            if let Some(exe) = exe {
                if let Err(err) = claude::launch_claude(&exe, None, None) {
                    write(format!(
                        "recovery: could not reopen Main Claude after restore: {err}"
                    ));
                }
            }
        },
        |marker| manager.resume_continued(marker),
        |notice| unread = Some(notice),
    );
    unread
}

// ---------- While a sign-in is not finished ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Open,
    Close,
    Remove,
}

/// Read from the disk each time. While a sign-in is unfinished the Main folder may hold a throwaway profile, and the
/// marker's card may be half moved. "Could not tell" refuses.
fn refuses(paths: &Paths, action: Action, account: &Account) -> bool {
    let main = store::is_main(account);
    match marker::read(paths) {
        MarkerRead::Missing => {
            main && !matches!(set_aside_folders(paths), Ok(folders) if folders.is_empty())
        }
        MarkerRead::Valid(marker) => {
            main || (marker.account.id == account.id && action != Action::Close)
        }
        // Any card may be the marker's. Opening one whose folder is missing would put a blank profile in its place.
        MarkerRead::Unreadable(_) => {
            main || match action {
                Action::Open => {
                    !matches!(account.profile_dir.as_deref().map(exists), Some(Ok(true)))
                }
                Action::Close => false,
                Action::Remove => true,
            }
        }
    }
}

/// Whether an update install must be refused (F15 T15): any active sign-in in memory, any marker on
/// disk (valid or unreadable), or any set-aside Main profile (including "could not tell").
pub fn blocks_update(paths: &Paths, flow_active: bool) -> bool {
    flow_active
        || marker::read(paths) != MarkerRead::Missing
        || !matches!(set_aside_folders(paths), Ok(folders) if folders.is_empty())
}

fn refuses_with_live(
    live: &LiveSignInSlot,
    paths: Option<&Paths>,
    action: Action,
    account: &Account,
) -> bool {
    if live.refuses(account) {
        return true;
    }
    paths.is_none_or(|p| refuses(p, action, account))
}

pub fn refuses_now(action: Action, account: &Account) -> bool {
    let paths = Paths::from_env();
    refuses_with_live(&ACTIVE_LIVE_SIGN_IN, paths.as_ref(), action, account)
}

// ---------- Live Tauri integration & IPC commands ----------

struct LiveFlowSystem {
    app: AppHandle,
    paths: Paths,
    disk: Disk,
    known_exe: Mutex<Option<String>>,
    origin: Instant,
    poller_running: Arc<AtomicBool>,
    window_gate: WindowGate,
    live_slot: &'static LiveSignInSlot,
}

impl LiveFlowSystem {
    fn emit(&self, status: &SignInStatus) {
        let _ = self.app.emit("launcher:sign-in", status);
    }

    fn known_exe(&self) -> Option<String> {
        self.known_exe
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn resolve_exe_for_launch(&self) -> Result<String, String> {
        if let Some(exe) = self.known_exe() {
            if Path::new(&exe).exists() {
                return Ok(exe);
            }
        }
        let store = self.app.state::<ConfigStore>();
        let log = self.app.state::<TimingsLog>();
        match accounts::find_claude_logged(&store, &log) {
            ClaudeLookup::Found { app, .. } => {
                *self.known_exe.lock().unwrap_or_else(|e| e.into_inner()) = Some(app.exe.clone());
                Ok(app.exe)
            }
            ClaudeLookup::NotInstalled => Err("Claude is not installed".to_string()),
            ClaudeLookup::Failed { reason } => Err(reason),
        }
    }
}

impl FlowSystem for LiveFlowSystem {
    fn paths(&self) -> &Paths {
        &self.paths
    }

    fn disk(&self) -> &Disk {
        &self.disk
    }

    fn list_default_pids(&self) -> Result<Vec<u32>, String> {
        let exe = self.known_exe();
        let procs =
            claude::query_claude_processes_strict(exe.as_deref()).map_err(|e| e.to_string())?;
        Ok(claude::pids_for_profile(&procs, None))
    }

    fn list_default_windows(&self) -> Result<DefaultWindows, String> {
        let exe = self.known_exe();
        let procs =
            claude::query_claude_windows_strict(exe.as_deref()).map_err(|e| e.to_string())?;
        Ok(DefaultWindows {
            pids: claude::pids_for_profile(&procs, None),
            visible: claude::window_pid(&procs, None).is_some(),
        })
    }

    fn close_gracefully(&self, pids: &[u32]) {
        claude::request_close_profile_pids(None, self.known_exe().as_deref(), pids);
    }

    fn helpers(&self, pids: &[u32]) -> Vec<claude::SelectedProcess> {
        claude::profile_helpers(None, self.known_exe().as_deref(), pids)
    }

    fn end_helpers(&self, helpers: &[claude::SelectedProcess]) -> usize {
        let exe = self.known_exe();
        claude::end_helpers(helpers, None, exe.as_deref(), Duration::from_secs(1))
    }

    fn kill_default(&self, only_main_pids: Option<&[u32]>) -> Result<(), String> {
        let exe = self.known_exe();
        claude::force_close_profile_pids(None, exe.as_deref(), only_main_pids)
            .map_err(|e| e.to_string())
    }

    fn is_alive(&self, pid: u32) -> bool {
        claude::is_pid_alive(pid)
    }

    fn in_use(&self, main: bool, dirs: &[&str]) -> Result<bool, String> {
        let exe = self.known_exe();
        let main_running = main
            && claude::is_profile_running_strict(None, exe.as_deref())
                .map_err(|e| e.to_string())?;
        Ok(main_running
            || claude::is_folder_in_use(dirs, exe.as_deref()).map_err(|e| e.to_string())?)
    }

    fn launch_default(&self) -> Result<(), String> {
        let exe = self.resolve_exe_for_launch()?;
        claude::launch_claude(&exe, None, None).map_err(|e| e.to_string())
    }

    fn focus_default(
        &self,
        open_again: Arc<dyn Fn() + Send + Sync>,
        is_stale: Arc<dyn Fn() -> bool + Send + Sync>,
    ) {
        let exe = self.known_exe();
        let start = Instant::now();
        let mut launched_once = false;
        let shown = claude::launch_until_window(
            claude::WindowWaitConfig::default(),
            || -> Result<(), &'static str> {
                // First launch was done by `start()` / `recover()` / `notSaved`.
                if launched_once {
                    open_again();
                }
                launched_once = true;
                Ok(())
            },
            || {
                if is_stale() {
                    return Some(0);
                }
                let procs = claude::query_claude_windows(exe.as_deref()).ok()?;
                claude::window_pid(&procs, None)
            },
            std::thread::sleep,
            || start.elapsed(),
        )
        .ok()
        .flatten();

        if is_stale() {
            return;
        }
        match shown {
            Some(pid) if pid != 0 => {
                let res = if claude::bring_to_front(pid) {
                    "done"
                } else {
                    "refused"
                };
                self.log(format!(
                    "start: bring the sign-in window to the front: {res}"
                ));
            }
            _ => {
                self.log("start: no sign-in window after ~8 s".to_string());
            }
        }
    }

    fn save_card(&self, account: &MarkerAccount) -> Result<(), String> {
        let store = self.app.state::<ConfigStore>();
        store
            .update(|c| store::after_sign_in(c, account))
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn on_status(&self, status: SignInStatus) {
        let final_status = matches!(
            status,
            SignInStatus::Done { .. } | SignInStatus::Cancelled | SignInStatus::Failed { .. }
        );
        if final_status {
            self.live_slot.clear();
        }
        if let SignInStatus::Done { ref account } = status {
            if let Some(accounts) = self.app.try_state::<AccountsState>() {
                accounts.forget_signed_in(&account.id);
            }
        }
        self.window_gate.deliver(status, |s| self.emit(s));
    }

    fn log(&self, line: String) {
        eprintln!("[sign-in] {line}");
        if let Some(log) = self.app.try_state::<TimingsLog>() {
            log.write(line);
        }
    }

    fn sleep(&self, dur: Duration) {
        std::thread::sleep(dur);
    }

    fn now(&self) -> Duration {
        self.origin.elapsed()
    }
}

pub struct SignInManager {
    flow: Option<Arc<SignInFlow<LiveFlowSystem>>>,
    live_slot: &'static LiveSignInSlot,
    leaving: Mutex<Leaving>,
}

/// What closing the launcher is waiting for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Leaving {
    No,
    /// A thread is finishing or undoing the sign-in, and then closes the launcher.
    Waiting,
    Ready,
}

/// The launcher is about to close. True = not yet: a sign-in moves the Main profile back first, and the launcher closes
/// by itself right after, with `code` (F15 T2, T6). A crash in between is handled at the next start.
pub fn settle_before_leaving(app: &AppHandle, code: i32) -> bool {
    let Some(manager) = app.try_state::<SignInManager>() else {
        return false;
    };
    let mut leaving = manager.leaving.lock().unwrap_or_else(|e| e.into_inner());
    if *leaving != Leaving::No {
        return *leaving == Leaving::Waiting;
    }
    let Some(flow) = manager.flow.clone().filter(|flow| flow.begin_closing()) else {
        return false;
    };
    let app = app.clone();
    let waiting = std::thread::Builder::new()
        .name("sign-in-leaving".to_string())
        .spawn(move || {
            if let Some(SignInStatus::Failed { stash_path }) = flow.cancel_and_wait_for_close() {
                // The window goes with the launcher, and the person has to know where the main profile is.
                let unfinished = marker::read(flow.sys.paths()) != MarkerRead::Missing;
                let (title, body) = text::sign_in_failed(stash_path.as_deref(), unfinished);
                crate::window::show_warning_box(title, &body);
            }
            let manager = app.state::<SignInManager>();
            *manager.leaving.lock().unwrap_or_else(|e| e.into_inner()) = Leaving::Ready;
            app.exit(code);
        })
        .is_ok();
    if waiting {
        *leaving = Leaving::Waiting;
    }
    waiting
}

/// The launcher was about to close and goes on: someone asked for an account meanwhile.
pub fn stay_open(app: &AppHandle) {
    let manager = app.state::<SignInManager>();
    *manager.leaving.lock().unwrap_or_else(|e| e.into_inner()) = Leaving::No;
    if let Some(flow) = &manager.flow {
        flow.stay_open();
    }
}

impl SignInManager {
    pub fn new(app: AppHandle) -> Self {
        let flow = Paths::from_env().map(|paths| {
            SignInFlow::new(
                LiveFlowSystem {
                    app,
                    paths,
                    disk: Disk::new(),
                    known_exe: Mutex::new(None),
                    origin: Instant::now(),
                    poller_running: Arc::new(AtomicBool::new(false)),
                    window_gate: WindowGate::default(),
                    live_slot: &ACTIVE_LIVE_SIGN_IN,
                },
                FlowTimings::default(),
            )
        });
        Self {
            flow,
            live_slot: &ACTIVE_LIVE_SIGN_IN,
            leaving: Mutex::new(Leaving::No),
        }
    }

    fn set_known_exe(&self, exe: &str) {
        if let Some(flow) = &self.flow {
            *flow.sys.known_exe.lock().unwrap_or_else(|e| e.into_inner()) = Some(exe.to_string());
        }
    }

    pub fn is_active(&self) -> bool {
        self.live_slot.is_active() || self.flow.as_ref().is_some_and(|f| f.is_active())
    }

    pub fn current_status(&self) -> Option<SignInStatus> {
        self.flow.as_ref().and_then(|f| f.current_status())
    }

    fn ensure_poller(&self) {
        let Some(flow) = &self.flow else {
            return;
        };
        ensure_poller_with(
            flow,
            &flow.sys.poller_running,
            Duration::from_secs(1),
            |task| {
                std::thread::Builder::new()
                    .name("sign-in-poll".to_string())
                    .spawn(task)
                    .map(|_| ())
            },
        );
    }

    /// Called from `window::cards_shown` once `AccountsState`, `SignInManager`, the main window
    /// and JS event listeners are ready. Enables live event emission and starts polling if a
    /// startup `Continue` sign-in is waiting.
    pub fn on_window_ready(&self) {
        let Some(flow) = &self.flow else {
            return;
        };
        on_window_ready_with(
            flow,
            &flow.sys.window_gate,
            |status| flow.sys.emit(status),
            || self.ensure_poller(),
        );
    }

    fn resume_continued(&self, marker: Marker) -> Option<Notice> {
        let Some(flow) = &self.flow else {
            return None;
        };
        resume_continued_with(flow, self.live_slot, &flow.sys.window_gate, marker, || {
            self.ensure_poller()
        })
    }
}

fn ensure_poller_with<S, FSpawn>(
    flow: &Arc<SignInFlow<S>>,
    poller_running: &Arc<AtomicBool>,
    poll_interval: Duration,
    spawn: FSpawn,
) where
    S: FlowSystem,
    FSpawn: FnOnce(Box<dyn FnOnce() + Send + 'static>) -> io::Result<()>,
{
    if !flow.is_active() {
        return;
    }
    if poller_running.swap(true, Ordering::SeqCst) {
        return;
    }
    let flow_for_thread = Arc::clone(flow);
    let flag_for_thread = Arc::clone(poller_running);
    if let Err(err) = spawn(Box::new(move || loop {
        while flow_for_thread.is_active() {
            std::thread::sleep(poll_interval);
            if flow_for_thread.is_active() {
                flow_for_thread.poll();
            }
        }
        flag_for_thread.store(false, Ordering::SeqCst);
        if !flow_for_thread.is_active() || flag_for_thread.swap(true, Ordering::SeqCst) {
            break;
        }
    })) {
        eprintln!("Could not start sign-in poller: {err}");
        poller_running.store(false, Ordering::SeqCst);
    }
}

/// Statuses reach the interface only once it listens. The last one from before that waits here: without
/// it, a Cancel pressed on a window shown early would leave the sign-in dialog open for good.
#[derive(Default)]
struct WindowGate(Mutex<WindowGateState>);

#[derive(Default)]
struct WindowGateState {
    open: bool,
    missed: Option<SignInStatus>,
}

impl WindowGate {
    fn lock(&self) -> MutexGuard<'_, WindowGateState> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Emits under the lock, so a status kept by `deliver` never arrives after a newer one.
    fn deliver(&self, status: SignInStatus, emit: impl FnOnce(&SignInStatus)) {
        let mut gate = self.lock();
        if gate.open {
            emit(&status);
        } else {
            gate.missed = Some(status);
        }
    }

    fn open(&self, emit: impl FnOnce(&SignInStatus)) {
        let mut gate = self.lock();
        gate.open = true;
        if let Some(status) = gate.missed.take() {
            emit(&status);
        }
    }

    fn is_open(&self) -> bool {
        self.lock().open
    }

    fn forget_missed(&self) {
        self.lock().missed = None;
    }
}

fn on_window_ready_with<S, FEmit, FStartPoller>(
    flow: &Arc<SignInFlow<S>>,
    window_gate: &WindowGate,
    emit: FEmit,
    start_poller: FStartPoller,
) where
    S: FlowSystem,
    FEmit: FnOnce(&SignInStatus),
    FStartPoller: FnOnce(),
{
    window_gate.open(emit);
    if flow.is_active() {
        start_poller();
    }
}

fn resume_continued_with<S, FStartPoller>(
    flow: &Arc<SignInFlow<S>>,
    live_slot: &LiveSignInSlot,
    window_gate: &WindowGate,
    marker: Marker,
    start_poller: FStartPoller,
) -> Option<Notice>
where
    S: FlowSystem,
    FStartPoller: FnOnce(),
{
    let live_guard = live_slot.try_reserve(Some(marker.account.id.clone()))?;
    let status = flow.recover(marker.clone(), RecoveryChoice::Continue);
    // No window exists yet: it reads the current status when it loads, and a failure becomes a notice.
    window_gate.forget_missed();
    if flow.is_active() {
        live_guard.commit();
        // Do not start polling before `cards_shown` (an open `window_gate`): `AccountsState`,
        // `SignInManager`, the main window and JS listeners do not exist yet.
        if window_gate.is_open() {
            start_poller();
        }
        return None;
    }
    if let SignInStatus::Failed { stash_path } = status {
        return Some(failed_recovery_notice(
            flow.sys.paths(),
            &marker,
            stash_path,
        ));
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn run_start_sign_in_with<S, FFind, FProfile, FRunning, FBeforeStart, FStarted>(
    store: &ConfigStore,
    accounts: &AccountsState,
    flow: Option<&Arc<SignInFlow<S>>>,
    live_slot: &LiveSignInSlot,
    log: &TimingsLog,
    target: SignInTarget,
    find_claude: FFind,
    resolve_profile: FProfile,
    is_card_running: FRunning,
    on_before_start: FBeforeStart,
    on_started: FStarted,
) -> Option<ActionError>
where
    S: FlowSystem,
    FFind: FnOnce() -> ClaudeLookup,
    FProfile: FnOnce(Option<&str>, &str, &str) -> DefaultProfile,
    FRunning: FnOnce(&str, &str) -> Result<bool, ProcessQueryError>,
    FBeforeStart: FnOnce(&str),
    FStarted: FnOnce(),
{
    let Some(flow) = flow else {
        return Some(ActionError::NoProfile);
    };
    // Reserve the shared action lock and live sign-in slot BEFORE any slow lookup so another
    // `start_sign_in`, `open_account`, `close_account` or `remove_account` cannot race through.
    let _action_guard = match accounts.try_acquire_sign_in_action() {
        Some(guard) => guard,
        None => return Some(ActionError::Pending),
    };
    // Also before the lookups: closing the launcher waits for this start, or stops it (F15 T2).
    let Some(reserved_start) = flow.reserve_start() else {
        return Some(ActionError::Pending);
    };
    let initial_target_id = match &target {
        SignInTarget::Existing { account_id } => Some(account_id.clone()),
        SignInTarget::New { .. } => None,
    };
    let live_guard = match live_slot.try_reserve(initial_target_id) {
        Some(guard) => guard,
        None => return Some(ActionError::Pending),
    };

    let t0 = Instant::now();
    let kind = match &target {
        SignInTarget::New { .. } => "Add account",
        SignInTarget::Existing { .. } => "Sign in",
    };
    log.write(format!("--- {kind}"));

    let claude = find_claude();
    let (exe, family) = match claude {
        ClaudeLookup::Found { app, .. } => (app.exe, app.family),
        other => return claude::lookup_error(&other),
    };
    let ver = claude_version(&exe).unwrap_or_else(|| "unknown".to_string());
    log.write(format!("start: Claude version: {ver}"));

    // Never use the cached profile path: only a fresh lookup is safe before moving the Main profile.
    let t1 = Instant::now();
    let local_appdata = flow.sys.paths().local_appdata.clone();
    let found = resolve_profile(family.as_deref(), &exe, &local_appdata);
    log.write(format!(
        "start: find the main profile: {} ms",
        t1.elapsed().as_millis()
    ));
    let report = describe_profile_lookup(&found, &log::format_utc_iso(SystemTime::now()));
    if found.slot.is_none() {
        eprintln!("{report}");
    }
    if let Err(err) = fs::write(store.sign_in_log_path(), report) {
        eprintln!("Could not write {}: {err}", store.sign_in_log_path());
    }
    let Some(slot) = found.slot else {
        return Some(ActionError::NoProfile);
    };

    let cfg = store.current();
    let account = match target {
        SignInTarget::New {
            label,
            email,
            real_name,
        } => {
            let (_, added) =
                store::add_account(&cfg, &label, &flow.sys.paths().user_profile, |dir| {
                    fs::symlink_metadata(claude::to_extended_length_path(dir)).is_ok()
                })?;
            let Ok(details) = store::check_details(&email, &real_name) else {
                return None;
            };
            let (Some(profile_dir), Some(clean_label)) = (added.profile_dir, added.label) else {
                return None;
            };
            MarkerAccount {
                id: added.id,
                label: clean_label,
                profile_dir,
                is_new: true,
                email: Some(details.email),
                real_name: details.real_name,
            }
        }
        SignInTarget::Existing { account_id } => {
            let card = cfg.accounts.iter().find(|a| a.id == account_id)?;
            let profile_dir = card.profile_dir.clone()?;
            if !matches!(is_card_running(&profile_dir, &exe), Ok(false)) {
                return Some(ActionError::Running);
            }
            MarkerAccount {
                id: card.id.clone(),
                label: card.label.clone().unwrap_or_else(|| card.id.clone()),
                profile_dir,
                is_new: false,
                email: None,
                real_name: None,
            }
        }
    };

    live_guard.set_target_card(account.id.clone());
    on_before_start(&exe);
    match flow.start_reserved(reserved_start, &slot, account) {
        Ok(()) => {
            live_guard.commit();
            on_started();
            None
        }
        Err(err) => {
            log.write(format!(
                "start: stopped ({err:?}): {} ms",
                t0.elapsed().as_millis()
            ));
            Some(err)
        }
    }
}

fn run_start_sign_in(
    store: &ConfigStore,
    accounts: &AccountsState,
    sign_in: &SignInManager,
    log: &TimingsLog,
    target: SignInTarget,
) -> Option<ActionError> {
    run_start_sign_in_with(
        store,
        accounts,
        sign_in.flow.as_ref(),
        sign_in.live_slot,
        log,
        target,
        || accounts::find_claude_logged(store, log),
        |family, exe, local_appdata| {
            resolve_default_profile_live(family, Some(exe), Some(local_appdata))
        },
        |profile_dir, exe| claude::is_profile_running_strict(Some(profile_dir), Some(exe)),
        |exe| {
            sign_in.set_known_exe(exe);
            if let Some(flow) = &sign_in.flow {
                flow.sys.window_gate.open(|status| flow.sys.emit(status));
            }
        },
        || sign_in.ensure_poller(),
    )
}

#[tauri::command]
pub async fn start_sign_in(app: AppHandle, target: SignInTarget) -> ActionResult {
    let app_task = app.clone();
    match tauri::async_runtime::spawn_blocking(move || {
        let store = app_task.state::<ConfigStore>();
        let accounts = app_task.state::<AccountsState>();
        let sign_in = app_task.state::<SignInManager>();
        let log = app_task.state::<TimingsLog>();
        let error = if app_task.state::<Updates>().is_active() {
            Some(ActionError::Pending)
        } else {
            run_start_sign_in(&store, &accounts, &sign_in, &log, target)
        };
        let latest = store.current();
        ActionResult {
            state: accounts::build_state(&app_task, &store, &accounts, &latest),
            error,
        }
    })
    .await
    {
        Ok(res) => res,
        Err(err) => {
            eprintln!("start_sign_in worker failed: {err}");
            let store = app.state::<ConfigStore>();
            let accounts = app.state::<AccountsState>();
            let latest = store.current();
            ActionResult {
                state: accounts::build_state(&app, &store, &accounts, &latest),
                error: Some(ActionError::Folder),
            }
        }
    }
}

#[tauri::command]
pub async fn confirm_sign_in(app: AppHandle) {
    let _ = tauri::async_runtime::spawn_blocking(move || {
        if let Some(flow) = app.state::<SignInManager>().flow.as_ref() {
            flow.confirm();
        }
    })
    .await;
}

#[tauri::command]
pub async fn cancel_sign_in(app: AppHandle) {
    let _ = tauri::async_runtime::spawn_blocking(move || {
        if let Some(flow) = app.state::<SignInManager>().flow.as_ref() {
            flow.cancel();
        }
    })
    .await;
}

#[tauri::command]
pub async fn finish_sign_in(app: AppHandle) {
    let _ = tauri::async_runtime::spawn_blocking(move || {
        if let Some(flow) = app.state::<SignInManager>().flow.as_ref() {
            flow.finish_by_hand();
        }
    })
    .await;
}

#[tauri::command]
pub async fn wait_longer_sign_in(app: AppHandle) {
    let _ = tauri::async_runtime::spawn_blocking(move || {
        if let Some(flow) = app.state::<SignInManager>().flow.as_ref() {
            flow.wait_longer();
        }
    })
    .await;
}
