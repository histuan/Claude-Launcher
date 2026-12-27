// The folder work of a sign-in: set the Main profile aside, put the new session in its card, bring the Main profile
// back, and recover from an interruption at any point (docs/WINDOWS.md §4). Closing, opening and watching Claude during a
// sign-in come in step 7 of #83.
//
// Above everything else: the Main profile is never deleted and there is always exactly one copy of it. It only ever
// moves by rename, and the folder in its place is deleted only while the Main profile is known to be set aside.
mod disk;
pub mod marker;
#[cfg(test)]
mod recovery_tests;
#[cfg(test)]
mod test_world;

use std::fs;
use std::io;
use std::path::Path;
use std::time::UNIX_EPOCH;

use crate::api::{Account, ActionError, MarkerAccount, SignInStatus};
use crate::claude;
use crate::claude::profile::{validate_main_path, MainProfileGuardError, STASH_SUFFIX};
use crate::log::TimingsLog;
use crate::store::{self, ConfigStore};
use crate::text;
use crate::window;

use disk::{exists, real_dir_exists, Disk};
use marker::{Marker, MarkerRead, Paths, State};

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
    #[cfg_attr(not(test), allow(dead_code))] // Called by the sign-in of step 7.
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
            || exists(&marker.stash).map_err(io_folder)?
            || exists(&format!("{slot}{STASH_SUFFIX}")).map_err(io_folder)?
            || !set_aside_folders(self.paths).map_err(io_folder)?.is_empty()
        {
            return Err(ActionError::Pending);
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
    #[cfg_attr(not(test), allow(dead_code))] // Called by the sign-in of step 7.
    pub fn adopt(&self, marker: Marker) -> SignInStatus {
        let result = self.try_adopt(marker.clone());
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
fn set_aside_folders(paths: &Paths) -> io::Result<Vec<String>> {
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
            let name = entry?.file_name().to_string_lossy().into_owned();
            if name.to_lowercase().ends_with(suffix) {
                found.push(claude::win32_join(&root, &name));
            }
        }
    }
    Ok(found)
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

/// Runs before the window and before anything reads the Main profile. `ask` returns when the person agreed to restore.
pub fn recover_pending(flow: &SignIn, ask: &dyn Fn(Notice)) -> Option<Notice> {
    let marker = match marker::read(flow.paths) {
        MarkerRead::Valid(marker) => marker,
        MarkerRead::Missing => {
            return match set_aside_folders(flow.paths) {
                Ok(folders) if folders.is_empty() => {
                    flow.disk.remove_empty_dir(&flow.paths.stash_root());
                    flow.remove_discard();
                    None
                }
                Ok(folders) => {
                    (flow.log)(
                        "recovery: a Main profile is set aside without a marker".to_string(),
                    );
                    Some(notice(text::set_aside_without_marker(&with_places(
                        flow.paths, &folders,
                    ))))
                }
                Err(err) => {
                    (flow.log)(format!(
                        "recovery: could not look for set-aside folders: {err}"
                    ));
                    Some(notice(text::set_aside_unknown(&err.to_string())))
                }
            };
        }
        MarkerRead::Unreadable(reason) => {
            (flow.log)(format!("recovery: unreadable marker: {reason}"));
            return Some(notice(text::unreadable_marker(
                &flow.paths.marker_file(),
                set_aside_folders(flow.paths)
                    .ok()
                    .map(|found| with_places(flow.paths, &found))
                    .as_deref(),
            )));
        }
    };

    // With the card's drive disconnected nothing can be restored yet: only the notice at the end is shown.
    if marker.state == State::SigningIn
        && exists(&marker.account.profile_dir).is_ok()
        && !matches!(moved_by_1_0_x(&marker), Ok(true))
    {
        ask(notice(text::sign_in_interrupted(&marker.account.label)));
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
        return None;
    };
    let main_lost = marker.stashed
        && matches!(exists(&marker.stash), Ok(false))
        && matches!(exists(&marker.slot), Ok(false));
    Some(notice(if main_lost {
        text::main_profile_not_found(&marker.slot, &marker.stash)
    } else if exists(&marker.account.profile_dir).is_err() {
        text::card_folder_unreachable(&marker.account.profile_dir, stash_path.as_deref())
    } else {
        let unfinished = marker::read(flow.paths) != MarkerRead::Missing;
        text::sign_in_failed(stash_path.as_deref(), unfinished)
    }))
}

fn notice((title, body): (&'static str, String)) -> Notice {
    Notice { title, body }
}

pub fn recover_at_startup(config: &ConfigStore, log: &TimingsLog) {
    let write = |line: String| {
        eprintln!("{line}");
        log.write(line);
    };
    let Some(paths) = Paths::from_env() else {
        write("recovery: LOCALAPPDATA or USERPROFILE is not set".to_string());
        return;
    };
    let programs = LivePrograms {
        known_exe: config.current().claude_app.map(|app| app.exe),
    };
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
    if let Some(notice) = recover_pending(&flow, &|n| window::show_warning_box(n.title, &n.body)) {
        window::show_warning_box_async(notice.title, notice.body);
    }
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

pub fn refuses_now(action: Action, account: &Account) -> bool {
    Paths::from_env().is_none_or(|paths| refuses(&paths, action, account))
}
