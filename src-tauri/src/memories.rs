// "Receive memories from…": the guided steps, ported from src/main/memoryTransfer.ts. The memory text (one or more
// parts, each imported on its own) lives only in this object: never on disk, never in the log, gone on Done, on Cancel
// and when the launcher closes. The window splits the text (src/core/memories.ts).
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::SystemTime;

use tauri::{AppHandle, Manager, State};

use crate::accounts::{self, AccountsState, OpenAt};
use crate::api::{Account, ActionError};
use crate::clipboard;
use crate::log::TimingsLog;
use crate::sign_in::SignInManager;
use crate::signed_in::CardChecks;
use crate::store::{self, ConfigStore};
use crate::updates::Updates;

/// Same limits as src/core/memories.ts, in UTF-16 units like the length of a JavaScript string.
const MAX_CHARS: usize = 40_000;
const MAX_PARTS: usize = 200;
/// MAX_ZIP_FILE_BYTES in src/core/memoryZip.ts.
const MAX_EXPORT_BYTES: u64 = 20 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Nothing is opened and no text is taken until Proceed.
    Warning,
    Copy,
    /// A part is on the clipboard.
    Import,
}

struct Session {
    source: String,
    target: String,
    step: Step,
    parts: Vec<String>,
    /// Only an export newer than this is taken: an older one can be of another account, or was already read.
    exports_after: SystemTime,
}

trait Clipboard {
    fn write(&self, text: &str) -> io::Result<()>;
    fn clear_if(&self, ours: &dyn Fn(&str) -> bool) -> io::Result<()>;
}

struct WindowsClipboard;
impl Clipboard for WindowsClipboard {
    fn write(&self, text: &str) -> io::Result<()> {
        clipboard::write_private_text(text)
    }
    fn clear_if(&self, ours: &dyn Fn(&str) -> bool) -> io::Result<()> {
        clipboard::clear_if(ours)
    }
}

/// Accounts a target may receive from: every other signed-in one. Main counts as signed in; an account still being
/// checked does not. A signed-out target gets none, it could not import.
fn can_receive(accounts: &[Account], source: &str, target: &str, cards: &CardChecks) -> bool {
    let signed_in = |id: &str| {
        accounts.iter().find(|a| a.id == id).is_some_and(|a| {
            store::is_main(a)
                || !(cards.signed_out.contains(&a.id) || cards.checking.contains(&a.id))
        })
    };
    source != target && signed_in(source) && signed_in(target)
}

fn check_parts(parts: Vec<String>) -> Result<Vec<String>, String> {
    if parts.is_empty() || parts.len() > MAX_PARTS {
        return Err(format!("Memory parts refused: {}", parts.len()));
    }
    let mut checked = Vec::with_capacity(parts.len());
    for (i, part) in parts.iter().enumerate() {
        // The clipboard cannot hold a NUL, and the text must read back the same to be taken off it.
        let text = part.replace('\0', "").trim().to_string();
        if text.is_empty() || text.encode_utf16().count() > MAX_CHARS {
            return Err(format!("Memory part {} refused", i + 1));
        }
        checked.push(text);
    }
    Ok(checked)
}

#[derive(Default)]
pub struct MemoryTransfer(Mutex<Option<Session>>);

impl MemoryTransfer {
    fn lock(&self) -> MutexGuard<'_, Option<Session>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn is_active(&self) -> bool {
        self.lock().is_some()
    }

    fn begin(&self, clip: &dyn Clipboard, source: &str, target: &str) {
        self.forget(clip);
        *self.lock() = Some(Session {
            source: source.to_string(),
            target: target.to_string(),
            step: Step::Warning,
            parts: Vec::new(),
            exports_after: SystemTime::now(),
        });
    }

    fn proceed(&self) -> Result<(), String> {
        at(&mut self.lock(), Step::Warning)?.step = Step::Copy;
        Ok(())
    }

    /// The account to open now: the source while copying, the target while importing.
    fn account_to_open(&self) -> Result<String, String> {
        match self.lock().as_ref() {
            Some(s) if s.step == Step::Copy => Ok(s.source.clone()),
            Some(s) if s.step == Step::Import => Ok(s.target.clone()),
            _ => Err("Memories: cannot open Claude at this step".to_string()),
        }
    }

    /// The export that reached the downloads since the last look, once each. Claude names it `claude-memory-<date>.zip`.
    fn take_export(&self, downloads: &Path) -> Result<Option<PathBuf>, String> {
        let mut guard = self.lock();
        let session = at(&mut guard, Step::Copy)?;
        let newest = fs::read_dir(downloads)
            .map_err(|e| e.to_string())?
            .flatten()
            .filter(|e| {
                let name = e.file_name().to_string_lossy().to_lowercase();
                name.contains("memory") && name.ends_with(".zip")
            })
            .filter_map(|e| {
                let meta = e.metadata().ok().filter(|m| m.is_file())?;
                (meta.len() <= MAX_EXPORT_BYTES).then_some((meta.modified().ok()?, e.path()))
            })
            .max()
            .filter(|(when, _)| *when > session.exports_after);
        Ok(newest.map(|(when, path)| {
            session.exports_after = when;
            path
        }))
    }

    /// Takes the parts at `from` and puts the first one on the clipboard. Refused or not copied: nothing changes.
    fn take_parts(
        &self,
        clip: &dyn Clipboard,
        from: Step,
        parts: Vec<String>,
    ) -> Result<usize, String> {
        let mut guard = self.lock();
        let session = at(&mut guard, from)?;
        let parts = check_parts(parts)?;
        clip.write(&parts[0]).map_err(|e| e.to_string())?;
        session.parts = parts;
        session.step = Step::Import;
        Ok(session.parts.len())
    }

    fn copy_part(&self, clip: &dyn Clipboard, index: usize) -> Result<usize, String> {
        let mut guard = self.lock();
        let session = at(&mut guard, Step::Import)?;
        let part = session
            .parts
            .get(index)
            .ok_or_else(|| format!("No memory part {}", index + 1))?;
        clip.write(part).map_err(|e| e.to_string())?;
        Ok(session.parts.len())
    }

    /// Forgets the text, and takes it off the clipboard unless the person copied something else since.
    fn forget(&self, clip: &dyn Clipboard) -> bool {
        // Held until the clipboard is clean: closing the launcher waits here instead of leaving the text behind.
        let mut guard = self.lock();
        let Some(session) = guard.take() else {
            return false;
        };
        if !session.parts.is_empty() {
            let _ = clip.clear_if(&|text| session.parts.iter().any(|p| p == text));
        }
        true
    }

    /// The launcher is closing.
    pub fn forget_on_exit(&self) {
        self.forget(&WindowsClipboard);
    }
}

fn at(session: &mut Option<Session>, step: Step) -> Result<&mut Session, String> {
    session
        .as_mut()
        .filter(|s| s.step == step)
        .ok_or_else(|| format!("Memories: not at step {step:?}"))
}

// ---------- Commands. The log gets step names, part numbers and account ids, never text. ----------

#[tauri::command(async)]
#[allow(clippy::too_many_arguments)] // Tauri hands each state over as a parameter.
pub fn memories_begin(
    store: State<'_, ConfigStore>,
    accounts: State<'_, AccountsState>,
    sign_in: State<'_, SignInManager>,
    updates: State<'_, Updates>,
    memories: State<'_, MemoryTransfer>,
    log: State<'_, TimingsLog>,
    source_id: String,
    target_id: String,
) -> Option<ActionError> {
    if sign_in.is_active() || updates.is_active() {
        return Some(ActionError::Pending);
    }
    let cfg = store.current();
    let cards = accounts.card_checks(&cfg.accounts, &accounts.last_running());
    if !can_receive(&cfg.accounts, &source_id, &target_id, &cards) {
        return Some(ActionError::NotSignedIn);
    }
    memories.begin(&WindowsClipboard, &source_id, &target_id);
    log.write(format!("memories: {source_id} → {target_id}: warning"));
    None
}

#[tauri::command]
pub fn memories_proceed(
    memories: State<'_, MemoryTransfer>,
    log: State<'_, TimingsLog>,
) -> Result<(), String> {
    memories.proceed()?;
    log.write("memories: step copy");
    Ok(())
}

/// Opens the account of this step and leaves the launcher open, whatever the "After it opens" setting says.
#[tauri::command(async)]
pub fn memories_open_claude(
    app: AppHandle,
    memories: State<'_, MemoryTransfer>,
    log: State<'_, TimingsLog>,
) -> Result<Option<ActionError>, String> {
    let id = memories.account_to_open()?;
    let error = accounts::open_and_stay(&app, &id, Some(OpenAt::Memory));
    if let Some(error) = &error {
        log.write(format!("memories: open {id} failed ({error:?})"));
    }
    Ok(error)
}

/// The .zip the person just exported, read and never copied. Empty = not there yet.
#[tauri::command(async)]
pub fn memories_exported(
    app: AppHandle,
    memories: State<'_, MemoryTransfer>,
    log: State<'_, TimingsLog>,
) -> Result<tauri::ipc::Response, String> {
    let downloads = app.path().download_dir().map_err(|e| e.to_string())?;
    let bytes = match memories.take_export(&downloads)? {
        Some(path) => {
            log.write("memories: export found in Downloads");
            fs::read(path).map_err(|e| e.to_string())?
        }
        None => Vec::new(),
    };
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command(async)]
pub fn memories_use_parts(
    memories: State<'_, MemoryTransfer>,
    log: State<'_, TimingsLog>,
    parts: Vec<String>,
) -> Result<(), String> {
    let count = memories.take_parts(&WindowsClipboard, Step::Copy, parts)?;
    log.write(format!(
        "memories: step import (part 1 of {count} on the clipboard)"
    ));
    Ok(())
}

#[tauri::command(async)]
pub fn memories_replace_parts(
    memories: State<'_, MemoryTransfer>,
    log: State<'_, TimingsLog>,
    parts: Vec<String>,
) -> Result<(), String> {
    let count = memories.take_parts(&WindowsClipboard, Step::Import, parts)?;
    log.write(format!(
        "memories: split smaller (part 1 of {count} on the clipboard)"
    ));
    Ok(())
}

#[tauri::command(async)]
pub fn memories_copy_part(
    memories: State<'_, MemoryTransfer>,
    log: State<'_, TimingsLog>,
    index: usize,
) -> Result<(), String> {
    let count = memories.copy_part(&WindowsClipboard, index)?;
    log.write(format!(
        "memories: part {} of {count} on the clipboard",
        index + 1
    ));
    Ok(())
}

#[tauri::command(async)]
pub fn memories_finish(memories: State<'_, MemoryTransfer>, log: State<'_, TimingsLog>) {
    if memories.forget(&WindowsClipboard) {
        log.write("memories: done");
    }
}

#[tauri::command(async)]
pub fn memories_cancel(memories: State<'_, MemoryTransfer>, log: State<'_, TimingsLog>) {
    if memories.forget(&WindowsClipboard) {
        log.write("memories: cancelled");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    struct FakeClipboard {
        text: RefCell<String>,
        busy: Cell<bool>,
    }
    impl Clipboard for FakeClipboard {
        fn write(&self, text: &str) -> io::Result<()> {
            if self.busy.get() {
                return Err(io::Error::other("busy"));
            }
            *self.text.borrow_mut() = text.to_string();
            Ok(())
        }
        fn clear_if(&self, ours: &dyn Fn(&str) -> bool) -> io::Result<()> {
            let clear = ours(&self.text.borrow());
            if clear {
                self.text.borrow_mut().clear();
            }
            Ok(())
        }
    }

    fn parts(list: &[&str]) -> Vec<String> {
        list.iter().map(|p| p.to_string()).collect()
    }

    /// At the step that waits for the text, with something of the person's on the clipboard.
    fn at_copy() -> (MemoryTransfer, FakeClipboard) {
        let (memories, clip) = (MemoryTransfer::default(), FakeClipboard::default());
        clip.write("before").unwrap();
        memories.begin(&clip, "work", "main");
        memories.proceed().unwrap();
        (memories, clip)
    }

    #[test]
    fn only_an_export_made_during_the_copy_is_taken_and_once() {
        use std::time::Duration;
        let dir = std::env::temp_dir().join(format!("memory-export-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (memories, clip) = at_copy();
        let start = SystemTime::now();
        let file = |name: &str, minutes: i64| {
            let path = dir.join(name);
            let out = fs::File::create(&path).unwrap();
            let by = Duration::from_secs(60 * minutes.unsigned_abs());
            out.set_modified(if minutes < 0 { start - by } else { start + by })
                .unwrap();
            path
        };
        file("claude-memory-old.zip", -5);
        file("photos.zip", 5);
        file("claude-memory.zip.crdownload", 5);
        fs::create_dir_all(dir.join("memory-folder.zip")).unwrap();
        assert_eq!(memories.take_export(&dir), Ok(None));
        let first = file("claude-memory-2027-01-02.zip", 1);
        assert_eq!(memories.take_export(&dir), Ok(Some(first)));
        assert_eq!(memories.take_export(&dir), Ok(None));
        let again = file("claude-memory-2027-01-02 (1).zip", 2);
        assert_eq!(memories.take_export(&dir), Ok(Some(again)));
        memories
            .take_parts(&clip, Step::Copy, parts(&["tea"]))
            .unwrap();
        assert!(memories.take_export(&dir).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_warning_comes_first_then_each_step_opens_its_own_account() {
        let (memories, clip) = (MemoryTransfer::default(), FakeClipboard::default());
        assert!(!memories.is_active());
        assert!(memories.proceed().is_err());
        memories.begin(&clip, "work", "main");
        assert!(memories.is_active());
        assert!(memories.account_to_open().is_err());
        assert!(memories
            .take_parts(&clip, Step::Copy, parts(&["tea"]))
            .is_err());
        assert_eq!(*clip.text.borrow(), "");
        memories.proceed().unwrap();
        assert_eq!(memories.account_to_open().unwrap(), "work");
        memories
            .take_parts(&clip, Step::Copy, parts(&["  tea\n"]))
            .unwrap();
        assert_eq!(*clip.text.borrow(), "tea");
        assert_eq!(memories.account_to_open().unwrap(), "main");
        assert!(memories.proceed().is_err(), "no way back to an older step");
    }

    #[test]
    fn closing_the_launcher_waits_for_a_cancel_that_is_cleaning_the_clipboard() {
        struct Watched<'a>(&'a MemoryTransfer, Cell<bool>);
        impl Clipboard for Watched<'_> {
            fn write(&self, _text: &str) -> io::Result<()> {
                Ok(())
            }
            fn clear_if(&self, _ours: &dyn Fn(&str) -> bool) -> io::Result<()> {
                self.1.set(self.0 .0.try_lock().is_err());
                Ok(())
            }
        }
        let (memories, clip) = at_copy();
        memories
            .take_parts(&clip, Step::Copy, parts(&["one"]))
            .unwrap();
        let watched = Watched(&memories, Cell::new(false));
        assert!(memories.forget(&watched));
        assert!(watched.1.get(), "locked while the clipboard is cleaned");
    }

    #[test]
    fn done_and_cancel_forget_the_text_but_keep_what_the_person_copied_later() {
        let (memories, clip) = at_copy();
        memories
            .take_parts(&clip, Step::Copy, parts(&["one", "two"]))
            .unwrap();
        assert_eq!(memories.copy_part(&clip, 1).unwrap(), 2);
        assert_eq!(*clip.text.borrow(), "two");
        assert!(memories.copy_part(&clip, 2).is_err());
        assert!(memories.forget(&clip));
        assert_eq!(*clip.text.borrow(), "");
        assert!(!memories.is_active());
        assert!(memories.copy_part(&clip, 0).is_err());
        assert!(!memories.forget(&clip), "twice is harmless");

        let (memories, clip) = at_copy();
        memories
            .take_parts(&clip, Step::Copy, parts(&["one"]))
            .unwrap();
        clip.write("copied later").unwrap();
        memories.forget(&clip);
        assert_eq!(*clip.text.borrow(), "copied later");

        let (memories, clip) = at_copy();
        memories.forget(&clip);
        assert_eq!(*clip.text.borrow(), "before", "no text was taken yet");
    }

    #[test]
    fn a_refused_text_changes_nothing() {
        let (memories, clip) = at_copy();
        let long = "x".repeat(MAX_CHARS + 1);
        // 20,001 emoji are 40,002 units, as the window counts them.
        let emoji = "🚀".repeat(MAX_CHARS / 2 + 1);
        for bad in [
            parts(&[]),
            parts(&["ok", " "]),
            parts(&["ok", &long]),
            parts(&[&emoji]),
            vec!["p".to_string(); MAX_PARTS + 1],
        ] {
            assert!(memories.take_parts(&clip, Step::Copy, bad).is_err());
        }
        assert_eq!(*clip.text.borrow(), "before");
        assert_eq!(memories.account_to_open().unwrap(), "work");

        memories
            .take_parts(&clip, Step::Copy, vec!["p".to_string(); MAX_PARTS])
            .unwrap();
        assert!(memories
            .take_parts(&clip, Step::Import, parts(&["a", ""]))
            .is_err());
        assert_eq!(memories.copy_part(&clip, MAX_PARTS - 1).unwrap(), MAX_PARTS);
        assert_eq!(
            memories.take_parts(&clip, Step::Import, parts(&["a", "b"])),
            Ok(2),
            "split smaller"
        );
        assert_eq!(*clip.text.borrow(), "a");
    }

    #[test]
    fn a_busy_clipboard_keeps_the_step_so_the_person_can_try_again() {
        let (memories, clip) = at_copy();
        clip.busy.set(true);
        assert!(memories
            .take_parts(&clip, Step::Copy, parts(&["one"]))
            .is_err());
        assert_eq!(memories.account_to_open().unwrap(), "work");
        clip.busy.set(false);
        memories
            .take_parts(&clip, Step::Copy, parts(&["one"]))
            .unwrap();
    }

    #[test]
    fn starting_over_takes_the_old_text_off_the_clipboard() {
        let (memories, clip) = at_copy();
        memories
            .take_parts(&clip, Step::Copy, parts(&["one"]))
            .unwrap();
        memories.begin(&clip, "home", "main");
        assert_eq!(*clip.text.borrow(), "");
        memories.proceed().unwrap();
        assert_eq!(memories.account_to_open().unwrap(), "home");
    }

    #[test]
    fn only_signed_in_accounts_give_or_receive() {
        let account = |id: &str, folder: Option<&str>| Account {
            id: id.to_string(),
            label: None,
            email: None,
            real_name: None,
            photo: None,
            profile_dir: folder.map(str::to_string),
            signed_in: None,
            color: None,
            last_opened: None,
        };
        let accounts = [
            account("main", None),
            account("work", Some(r"C:\p\work")),
            account("home", Some(r"C:\p\home")),
        ];
        let cards = |signed_out: &[&str], checking: &[&str]| CardChecks {
            signed_out: parts(signed_out),
            checking: parts(checking),
        };
        let none = cards(&[], &[]);
        assert!(can_receive(&accounts, "work", "main", &none));
        assert!(can_receive(&accounts, "main", "work", &none));
        assert!(!can_receive(&accounts, "main", "main", &none));
        assert!(!can_receive(&accounts, "gone", "main", &none));
        assert!(!can_receive(&accounts, "work", "gone", &none));
        assert!(!can_receive(
            &accounts,
            "home",
            "main",
            &cards(&["home"], &[])
        ));
        assert!(!can_receive(
            &accounts,
            "main",
            "home",
            &cards(&["home"], &[])
        ));
        assert!(!can_receive(
            &accounts,
            "work",
            "main",
            &cards(&[], &["work"])
        ));
    }
}
