// Everything the launcher knows about Claude Desktop: paths, lookup, processes, windows and launch.
// Never depends on feature modules (accounts, updates, window, stubs, dwm).
pub mod cookies;
pub mod lookup;
pub mod processes;
pub mod profile;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(target_os = "windows")]
use std::os::windows::fs::MetadataExt;
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

pub use lookup::{find_claude_live, lookup_error, ClaudeLookup};
pub use processes::{
    bring_to_front, close_profile, end_helpers, force_close_profile_pids, hidden_account_ids,
    is_folder_in_use, is_pid_alive, is_profile_running_strict, pids_for_profile, profile_helpers,
    query_claude_processes, query_claude_processes_strict, query_claude_windows,
    query_claude_windows_strict, request_close_profile_pids, running_account_ids,
    window_pid, ProcessQueryError, SelectedProcess,
};

pub const DEFAULT_WINDOW_TIMEOUT: Duration = Duration::from_secs(8);
pub const DEFAULT_RELAUNCH_AFTER: Duration = Duration::from_secs(3);
pub const DEFAULT_WINDOW_POLL: Duration = Duration::from_millis(250);

/// Lexical Windows path normalization matching Node's `path.win32.normalize` on drive/UNC/relative paths.
pub fn win32_normalize(input: &str) -> String {
    let replaced = input.replace('/', "\\");
    let bytes = replaced.as_bytes();

    // Extract Windows path prefix: UNC (\\server\share), drive root (C:\), drive relative (C:), or root (\).
    let (prefix, rest, is_abs) = if let Some(after) = replaced.strip_prefix("\\\\") {
        let mut parts = after.split('\\').filter(|s| !s.is_empty());
        match (parts.next(), parts.next()) {
            (Some(server), Some(share)) => {
                // Consume past `\\server\share`
                let mut idx = 2;
                let mut seen = 0;
                while idx < bytes.len() && seen < 2 {
                    while idx < bytes.len() && bytes[idx] == b'\\' {
                        idx += 1;
                    }
                    while idx < bytes.len() && bytes[idx] != b'\\' {
                        idx += 1;
                    }
                    seen += 1;
                }
                (format!("\\\\{server}\\{share}\\"), &replaced[idx..], true)
            }
            _ => ("\\\\".to_string(), after, true),
        }
    } else if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        if bytes.get(2) == Some(&b'\\') {
            (
                format!("{}:\\", replaced.chars().next().unwrap()),
                &replaced[3..],
                true,
            )
        } else {
            (
                format!("{}:", replaced.chars().next().unwrap()),
                &replaced[2..],
                false,
            )
        }
    } else if let Some(stripped) = replaced.strip_prefix('\\') {
        ("\\".to_string(), stripped, true)
    } else {
        (String::new(), replaced.as_str(), false)
    };

    let mut stack: Vec<&str> = Vec::new();
    for seg in rest.split('\\') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            if let Some(last) = stack.last() {
                if *last != ".." {
                    stack.pop();
                    continue;
                }
            }
            if !is_abs {
                stack.push("..");
            }
            continue;
        }
        stack.push(seg);
    }

    if stack.is_empty() {
        if !prefix.is_empty() {
            return prefix;
        }
        return ".".to_string();
    }

    let joined = stack.join("\\");
    format!("{prefix}{joined}")
}

pub fn win32_join(base: &str, rel: &str) -> String {
    if base.is_empty() {
        return win32_normalize(rel);
    }
    if rel.is_empty() {
        return win32_normalize(base);
    }
    win32_normalize(&format!("{base}\\{rel}"))
}

/// Case-insensitive normalized Windows path without trailing backslashes, for equality comparisons.
pub fn same_path(path: &str) -> String {
    win32_normalize(path).trim_end_matches('\\').to_lowercase()
}

/// Matches the usual MSIX exe path `...\WindowsApps\Claude_<pkg>\app\Claude.exe` (case-insensitive).
pub fn is_usual_desktop_exe(exe: &str) -> bool {
    let segs: Vec<&str> = exe.split('\\').collect();
    let n = segs.len();
    if n < 5 {
        return false;
    }
    if !segs[n - 1].eq_ignore_ascii_case("Claude.exe") {
        return false;
    }
    if !segs[n - 2].eq_ignore_ascii_case("app") {
        return false;
    }
    let pkg = segs[n - 3];
    let has_claude_prefix = pkg.len() > "Claude_".len()
        && pkg
            .get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("Claude_"));
    if !has_claude_prefix {
        return false;
    }
    segs[n - 4].eq_ignore_ascii_case("WindowsApps")
}

/// A Claude Desktop exe: the exe cached/found from the package manifest, or the usual MSIX path.
/// Never matches by filename alone (Claude Code CLI is also `claude.exe`).
/// When `known_exe` is another app (Antigravity), only that exact file counts: its first account has no
/// `--user-data-dir`, like the main Claude, and one must never be taken for the other.
pub fn is_desktop_exe(exe: &str, known_exe: Option<&str>) -> bool {
    let matches_known = known_exe
        .filter(|k| !k.trim().is_empty())
        .is_some_and(|k| same_path(exe) == same_path(k));
    matches_known || (!is_other_app(known_exe) && is_usual_desktop_exe(exe))
}

/// Whether the processes asked for are Antigravity's and not Claude's.
pub(crate) fn is_other_app(known_exe: Option<&str>) -> bool {
    known_exe.is_some_and(|k| {
        k.rsplit(['\\', '/'])
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case("Antigravity.exe"))
    })
}

/// Only direct children of `%USERPROFILE%\ClaudeProfiles` may be created or deleted by the launcher.
pub fn is_launcher_profile_dir(dir: &str, user_profile: &str) -> bool {
    is_profile_dir_in(dir, user_profile, "ClaudeProfiles")
}

/// A direct child of `%USERPROFILE%\<folder>`.
pub(crate) fn is_profile_dir_in(dir: &str, user_profile: &str, folder: &str) -> bool {
    if dir.trim().is_empty() || user_profile.trim().is_empty() {
        return false;
    }
    let full = same_path(dir);
    let root = same_path(&win32_join(user_profile, folder));
    let Some(rest) = full.strip_prefix(&root) else {
        return false;
    };
    let Some(leaf) = rest.strip_prefix('\\') else {
        return false;
    };
    !leaf.is_empty() && !leaf.contains('\\')
}

/// Creates an extra account's profile directory only when it is a direct child of `%USERPROFILE%\ClaudeProfiles`.
pub fn create_profile_dir(dir: &str, user_profile: &str) -> io::Result<()> {
    if !is_launcher_profile_dir(dir, user_profile) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("Refusing to touch a folder outside ClaudeProfiles: {dir}"),
        ));
    }
    fs::create_dir_all(dir)
}

#[cfg(target_os = "windows")]
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
#[cfg(target_os = "windows")]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;

const DELETE_RETRY_DELAYS: [Duration; 3] = [
    Duration::from_millis(200),
    Duration::from_millis(300),
    Duration::from_millis(400),
];

/// Converts an absolute normalized Windows path to an extended-length (`\\?\`) path so
/// directories and files deeper than 260 characters (MAX_PATH) can still be deleted.
pub fn to_extended_length_path(dir: &str) -> PathBuf {
    let norm = win32_normalize(dir);
    let trimmed = norm.trim_end_matches('\\');
    if trimmed.starts_with(r"\\?\") {
        return PathBuf::from(trimmed);
    }
    if let Some(unc) = trimmed.strip_prefix(r"\\") {
        return PathBuf::from(format!(r"\\?\UNC\{unc}"));
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\' {
        return PathBuf::from(format!(r"\\?\{trimmed}"));
    }
    PathBuf::from(trimmed)
}

#[cfg(target_os = "windows")]
pub fn is_reparse_point(meta: &fs::Metadata) -> bool {
    (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

#[cfg(not(target_os = "windows"))]
pub fn is_reparse_point(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

#[cfg(target_os = "windows")]
fn is_dir_entry(meta: &fs::Metadata) -> bool {
    (meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY) != 0
}

#[cfg(not(target_os = "windows"))]
fn is_dir_entry(meta: &fs::Metadata) -> bool {
    meta.is_dir()
}

#[cfg(target_os = "windows")]
#[allow(clippy::permissions_set_readonly_false)]
fn clear_readonly(path: &Path, meta: &fs::Metadata) -> io::Result<()> {
    let mut perms = meta.permissions();
    if perms.readonly() {
        perms.set_readonly(false);
        fs::set_permissions(path, perms)?;
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn clear_readonly(_path: &Path, _meta: &fs::Metadata) -> io::Result<()> {
    Ok(())
}

/// Recursively deletes `path` without ever descending into junctions or symbolic links,
/// clearing read-only attributes on regular files and real directories.
pub(super) fn remove_tree_no_follow(path: &Path) -> io::Result<()> {
    remove_tree_with(path, &mut |_| Ok(()))
}

/// `remove_tree_no_follow` with a call before each file or folder is deleted; an error from it stops there.
pub fn remove_tree_with(
    path: &Path,
    before: &mut dyn FnMut(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };

    if is_reparse_point(&meta) {
        before(path)?;
        // Delete ONLY the link/junction itself; never traverse or modify attributes of the target.
        let res = if is_dir_entry(&meta) {
            fs::remove_dir(path)
        } else {
            fs::remove_file(path)
        };
        return match res {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        };
    }

    if is_dir_entry(&meta) {
        let entries = match fs::read_dir(path) {
            Ok(rd) => rd,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err),
        };
        for entry in entries {
            let entry = entry?;
            remove_tree_with(&entry.path(), before)?;
        }
        before(path)?;
        clear_readonly(path, &meta)?;
        return match fs::remove_dir(path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        };
    }

    before(path)?;
    clear_readonly(path, &meta)?;
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// Someone may still hold the file for a moment (Claude closing, an antivirus scan).
pub fn is_lock_error(err: &io::Error) -> bool {
    if matches!(
        err.kind(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::DirectoryNotEmpty
    ) {
        return true;
    }
    // Windows: ERROR_ACCESS_DENIED (5), ERROR_SHARING_VIOLATION (32),
    // ERROR_LOCK_VIOLATION (33), ERROR_DIR_NOT_EMPTY (145).
    matches!(err.raw_os_error(), Some(5 | 32 | 33 | 145))
}

/// Deletes an extra account's profile folder only when it is a direct child of `%USERPROFILE%\ClaudeProfiles`.
/// Never follows junctions/symlinks inside the profile (deletes only the link), supports `ClaudeProfiles`
/// itself being a junction to another drive, deletes read-only items and paths > 260 chars, and retries
/// briefly on transient locks.
pub fn delete_profile_dir(dir: &str, user_profile: &str) -> io::Result<()> {
    if !is_launcher_profile_dir(dir, user_profile) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("Refusing to delete a folder outside ClaudeProfiles: {dir}"),
        ));
    }
    delete_tree(dir)
}

/// The deletion itself. The caller has already checked that the folder is one of the launcher's.
pub(crate) fn delete_tree(dir: &str) -> io::Result<()> {
    let target = if cfg!(target_os = "windows") {
        to_extended_length_path(dir)
    } else {
        PathBuf::from(dir)
    };

    for (attempt, delay) in DELETE_RETRY_DELAYS.iter().enumerate() {
        match remove_tree_no_follow(&target) {
            Ok(()) => return Ok(()),
            Err(err) if is_lock_error(&err) => {
                let _ = attempt;
                std::thread::sleep(*delay);
            }
            Err(err) => return Err(err),
        }
    }
    remove_tree_no_follow(&target)
}

/// Starts Claude detached from the launcher, with no console window and stdio ignored.
/// Main receives no flags; extra accounts receive `--user-data-dir=<profile_dir>`.
/// A `claude://` link opens on its screen. Claude keeps one instance per profile, so the link reaches the right account
/// even when it is already open (docs/perf/README.md, question 1).
pub fn launch_claude(exe: &str, profile_dir: Option<&str>, link: Option<&str>) -> io::Result<()> {
    let mut cmd = Command::new(exe);
    if let Some(dir) = profile_dir {
        cmd.arg(format!("--user-data-dir={dir}"));
    }
    if let Some(link) = link {
        cmd.arg(link);
    }
    spawn_detached(cmd)
}

pub(crate) fn spawn_detached(mut cmd: Command) -> io::Result<()> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW};
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }

    let child = cmd.spawn()?;
    drop(child);
    Ok(())
}

#[derive(Debug, Clone, Copy)]
pub struct WindowWaitConfig {
    pub timeout: Duration,
    pub relaunch_after: Duration,
    pub poll: Duration,
}

impl Default for WindowWaitConfig {
    fn default() -> Self {
        Self {
            timeout: DEFAULT_WINDOW_TIMEOUT,
            relaunch_after: DEFAULT_RELAUNCH_AFTER,
            poll: DEFAULT_WINDOW_POLL,
        }
    }
}

/// Launches Claude and waits for a visible top-level window of that profile.
/// If no window appears after `relaunch_after` (~3 s), launches once more (best effort) to trigger
/// Claude's single-instance activation. Returns `Ok(Some(pid))` once a window is found, `Ok(None)`
/// after `timeout` (~8 s), or `Err` if the first launch fails.
pub fn launch_until_window<E, FLaunch, FWindow, FSleep, FNow>(
    config: WindowWaitConfig,
    mut launch: FLaunch,
    mut find_window: FWindow,
    mut sleep: FSleep,
    mut now: FNow,
) -> Result<Option<u32>, E>
where
    E: std::fmt::Display,
    FLaunch: FnMut() -> Result<(), E>,
    FWindow: FnMut() -> Option<u32>,
    FSleep: FnMut(Duration),
    FNow: FnMut() -> Duration,
{
    let start = now();
    launch()?;
    let mut relaunched = false;
    while now().saturating_sub(start) < config.timeout {
        sleep(config.poll);
        if let Some(pid) = find_window() {
            return Ok(Some(pid));
        }
        if !relaunched && now().saturating_sub(start) >= config.relaunch_after {
            relaunched = true;
            if let Err(err) = launch() {
                eprintln!("Second launch failed: {err}");
            }
        }
    }
    Ok(None)
}

/// Production helper that runs `launch_until_window` with real wall clock and thread sleep.
/// The link goes only with the first launch: the second one just brings up a window that did not show.
pub fn launch_and_wait_for_window(
    exe: &str,
    profile_dir: Option<&str>,
    mut link: Option<&str>,
) -> Result<Option<u32>, io::Error> {
    launch_and_wait(exe, profile_dir, || {
        launch_claude(exe, profile_dir, link.take())
    })
}

pub(crate) fn launch_and_wait(
    exe: &str,
    profile_dir: Option<&str>,
    launch: impl FnMut() -> io::Result<()>,
) -> io::Result<Option<u32>> {
    let origin = Instant::now();
    launch_until_window(
        WindowWaitConfig::default(),
        launch,
        || {
            let procs = query_claude_windows(Some(exe)).ok()?;
            window_pid(&procs, profile_dir)
        },
        std::thread::sleep,
        || origin.elapsed(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(prefix: &str) -> PathBuf {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "launcher-claude-{prefix}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn claude_does_not_depend_on_feature_modules() {
        let sources = [
            ("claude/mod.rs", include_str!("mod.rs")),
            ("claude/cookies.rs", include_str!("cookies.rs")),
            ("claude/lookup.rs", include_str!("lookup.rs")),
            ("claude/processes.rs", include_str!("processes.rs")),
            ("claude/profile.rs", include_str!("profile.rs")),
        ];
        for (name, src) in sources {
            let code = src.split("#[cfg(test)]").next().unwrap_or(src);
            for forbidden in [
                "crate::accounts",
                "crate::updates",
                "crate::window",
                "crate::stubs",
                "crate::dwm",
                "crate::memories",
                "crate::diagnostics",
                "crate::sign_in",
                "crate::clipboard",
                "crate::text",
            ] {
                assert!(
                    !code.contains(forbidden),
                    "{name} must not depend on {forbidden}"
                );
            }
        }
    }

    #[test]
    fn launcher_profile_dir_allows_only_direct_children_of_claude_profiles() {
        let home = r"C:\Users\alex";
        assert!(is_launcher_profile_dir(
            r"C:\Users\alex\ClaudeProfiles\work",
            home
        ));
        assert!(is_launcher_profile_dir(
            r"c:\users\ALEX\claudeprofiles\work\",
            home
        ));
        assert!(is_launcher_profile_dir(
            "c:/users/alex/ClaudeProfiles/my work/",
            home
        ));
        assert!(!is_launcher_profile_dir(
            r"C:\Users\alex\ClaudeProfiles",
            home
        ));
        assert!(!is_launcher_profile_dir(
            r"C:\Users\alex\ClaudeProfiles\..",
            home
        ));
        assert!(!is_launcher_profile_dir(
            r"C:\Users\alex\ClaudeProfiles\..\Documents",
            home
        ));
        assert!(!is_launcher_profile_dir(
            r"C:\Users\alex\ClaudeProfiles\a\b",
            home
        ));
        assert!(!is_launcher_profile_dir(
            r"C:\Users\alex\AppData\Roaming\Claude",
            home
        ));
        assert!(!is_launcher_profile_dir("", home));
        assert!(!is_launcher_profile_dir(
            r"C:\Users\alex\ClaudeProfiles\work",
            ""
        ));
    }

    #[test]
    fn create_profile_dir_refuses_folder_outside_claude_profiles() {
        let root = temp_dir("profile-guard");
        let user_profile = root.to_string_lossy().into_owned();
        let allowed = root.join("ClaudeProfiles").join("work");
        let outside = root.join("Elsewhere").join("work");

        create_profile_dir(&allowed.to_string_lossy(), &user_profile)
            .expect("direct child must be created");
        assert!(allowed.is_dir());

        let err = create_profile_dir(&outside.to_string_lossy(), &user_profile);
        assert!(
            err.is_err(),
            "folder outside ClaudeProfiles must be refused"
        );
        assert!(!outside.exists(), "outside folder must never be created");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn delete_profile_dir_refuses_outside_paths_and_accepts_missing_child() {
        let root = temp_dir("delete-guard");
        let user_profile = root.to_string_lossy().into_owned();
        let profiles = root.join("ClaudeProfiles");
        let work = profiles.join("work");
        let nested = work.join("sub");
        let outside = root.join("Elsewhere").join("work");
        fs::create_dir_all(&nested).expect("create nested");
        fs::create_dir_all(&outside).expect("create outside");
        fs::write(outside.join("keep.txt"), "safe").expect("write outside");
        fs::write(nested.join("keep.txt"), "safe").expect("write nested");

        for bad in [
            outside.to_string_lossy().into_owned(),
            profiles.to_string_lossy().into_owned(),
            format!("{}\\..\\Elsewhere\\work", profiles.display()),
            nested.to_string_lossy().into_owned(),
        ] {
            let err = delete_profile_dir(&bad, &user_profile);
            assert!(
                err.as_ref()
                    .is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied),
                "path outside direct child must be refused with PermissionDenied: {bad} -> {err:?}"
            );
        }
        assert!(outside.join("keep.txt").exists());
        assert!(nested.join("keep.txt").exists());

        // Missing direct child succeeds cleanly (idempotent).
        let missing = profiles.join("missing");
        delete_profile_dir(&missing.to_string_lossy(), &user_profile)
            .expect("missing profile child should succeed");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn delete_profile_dir_removes_readonly_files_and_paths_over_260_chars() {
        let root = temp_dir("delete-long-ro");
        let user_profile = root.to_string_lossy().into_owned();
        let work = root.join("ClaudeProfiles").join("work");
        let ro_dir = work.join("ro-folder");
        fs::create_dir_all(&ro_dir).expect("create ro dir");
        let ro_file = ro_dir.join("readonly.txt");
        fs::write(&ro_file, "locked-attr").expect("write ro file");

        let mut f_perms = fs::metadata(&ro_file).unwrap().permissions();
        f_perms.set_readonly(true);
        fs::set_permissions(&ro_file, f_perms).expect("set file readonly");

        let mut d_perms = fs::metadata(&ro_dir).unwrap().permissions();
        d_perms.set_readonly(true);
        fs::set_permissions(&ro_dir, d_perms).expect("set dir readonly");

        // Build a nested path well past MAX_PATH (260 chars).
        let mut deep = if cfg!(target_os = "windows") {
            to_extended_length_path(&work.to_string_lossy())
        } else {
            work.clone()
        };
        for i in 0..8 {
            deep = deep.join(format!("segment_{i}_0123456789_0123456789_0123456789"));
        }
        let deep_file = deep.join("deep-readonly-file.txt");
        assert!(
            deep_file.to_string_lossy().len() > 300,
            "expected > 300 chars, got {}",
            deep_file.to_string_lossy().len()
        );
        fs::create_dir_all(&deep).expect("create deep dir");
        fs::write(&deep_file, "deep content").expect("write deep file");
        let mut df_perms = fs::metadata(&deep_file).unwrap().permissions();
        df_perms.set_readonly(true);
        fs::set_permissions(&deep_file, df_perms).expect("set deep file readonly");

        delete_profile_dir(&work.to_string_lossy(), &user_profile)
            .expect("delete_profile_dir must delete readonly files and >260 char paths");
        assert!(!work.exists(), "work folder must be gone");

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn delete_profile_dir_never_follows_junctions_and_supports_junction_claude_profiles_root() {
        fn make_junction(link: &Path, target: &Path) {
            let out = Command::new("cmd")
                .args(["/d", "/c", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .stdin(Stdio::null())
                .output()
                .expect("spawn mklink /J");
            assert!(
                out.status.success(),
                "mklink /J failed for {:?} (code {:?})\nstdout: {}\nstderr: {}",
                link,
                out.status.code(),
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }

        let root = temp_dir("delete-junction");
        let user_profile = root.to_string_lossy().into_owned();
        let profiles = root.join("ClaudeProfiles");

        // Case 1: junction INSIDE a profile must be removed without touching its target.
        let work = profiles.join("work");
        let sub = work.join("sub");
        let ext_target = root.join("ExternalKeep");
        fs::create_dir_all(&sub).expect("create sub");
        fs::create_dir_all(&ext_target).expect("create ext target");
        let keep_file = ext_target.join("keep.txt");
        fs::write(&keep_file, "do-not-delete").expect("write keep file");
        make_junction(&sub.join("link-out"), &ext_target);

        delete_profile_dir(&work.to_string_lossy(), &user_profile)
            .expect("delete profile with inner junction");
        assert!(!work.exists(), "work profile must be removed");
        assert!(
            keep_file.exists(),
            "junction target contents MUST NEVER be deleted"
        );
        assert_eq!(fs::read_to_string(&keep_file).unwrap(), "do-not-delete");

        // Case 2: profile folder ITSELF is a junction -> remove only the junction, keep target.
        let ext_target2 = root.join("ExternalKeep2");
        fs::create_dir_all(&ext_target2).expect("create ext target 2");
        let keep_file2 = ext_target2.join("keep2.txt");
        fs::write(&keep_file2, "still-safe").expect("write keep2");
        let link_card = profiles.join("link-card");
        make_junction(&link_card, &ext_target2);

        delete_profile_dir(&link_card.to_string_lossy(), &user_profile)
            .expect("delete profile that is itself a junction");
        assert!(!link_card.exists(), "junction itself must be removed");
        assert!(
            keep_file2.exists(),
            "direct junction target contents MUST NEVER be deleted"
        );

        // Case 3: ClaudeProfiles ITSELF is a junction pointing to another folder/drive.
        let root2 = temp_dir("delete-junction-root");
        let other_drive_profiles = root2.join("OtherDisk").join("Profiles");
        let redirected_work = other_drive_profiles.join("work");
        let redirected_home = other_drive_profiles.join("home");
        fs::create_dir_all(&redirected_work).expect("create redirected work");
        fs::create_dir_all(&redirected_home).expect("create redirected home");
        fs::write(redirected_work.join("data.txt"), "bye").expect("write work data");
        fs::write(redirected_home.join("stay.txt"), "stay").expect("write home data");

        let user_profile2 = root2.join("UserHome");
        fs::create_dir_all(&user_profile2).expect("create user home");
        let profiles_junction = user_profile2.join("ClaudeProfiles");
        make_junction(&profiles_junction, &other_drive_profiles);

        let via_junction = profiles_junction.join("work");
        delete_profile_dir(
            &via_junction.to_string_lossy(),
            &user_profile2.to_string_lossy(),
        )
        .expect("delete through junction ClaudeProfiles root must succeed");
        assert!(!redirected_work.exists(), "redirected work must be deleted");
        assert!(
            profiles_junction.exists(),
            "ClaudeProfiles junction must remain intact"
        );
        assert!(
            redirected_home.join("stay.txt").exists(),
            "sibling profile must remain intact"
        );

        let _ = fs::remove_dir(&profiles_junction);
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&root2);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn delete_profile_dir_errors_when_file_is_locked_exclusively() {
        use std::fs::OpenOptions;
        use std::os::windows::fs::OpenOptionsExt;

        let root = temp_dir("delete-locked");
        let user_profile = root.to_string_lossy().into_owned();
        let work = root.join("ClaudeProfiles").join("work");
        fs::create_dir_all(&work).expect("create work");
        let locked_file = work.join("locked.dat");
        fs::write(&locked_file, "held").expect("write locked file");

        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&locked_file)
            .expect("lock file exclusively");

        let res = delete_profile_dir(&work.to_string_lossy(), &user_profile);
        assert!(
            res.is_err(),
            "locked file must cause delete_profile_dir to fail"
        );
        drop(lock);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn desktop_exe_matches_msix_path_or_known_exe_never_filename_alone() {
        let msix =
            r"C:\Program Files\WindowsApps\Claude_5.1231.0.0_x64__pzs8sxrjxfjjc\app\Claude.exe";
        let cli = r"C:\Users\alex\AppData\Local\Claude-Data\x\claude-code\2.1.0\claude.exe";
        let temp_fake = r"C:\Temp\WindowsApps\Claude_9.9.9.0_x64__teste\app\Claude.exe";
        let moved = r"C:\Program Files\WindowsApps\Claude_5.1.0.0_x64__x\bin\claude-desktop.exe";

        assert!(is_desktop_exe(msix, None));
        assert!(is_desktop_exe(&msix.to_uppercase(), None));
        assert!(is_desktop_exe(temp_fake, None));
        assert!(!is_desktop_exe(cli, None));
        assert!(!is_desktop_exe(r"C:\Temp\Claude.exe", None));
        assert!(!is_desktop_exe(
            r"C:\WindowsApps\Claude_\app\Claude.exe",
            None
        ));
        assert!(!is_desktop_exe(moved, None));
        assert!(is_desktop_exe(moved, Some(&moved.to_uppercase())));
    }

    #[test]
    fn launch_until_window_already_visible_launches_once() {
        let elapsed = Cell::new(Duration::ZERO);
        let mut launches = 0usize;
        let cfg = WindowWaitConfig {
            timeout: Duration::from_secs(8),
            relaunch_after: Duration::from_secs(3),
            poll: Duration::from_millis(500),
        };
        let pid = launch_until_window(
            cfg,
            || -> Result<(), &'static str> {
                launches += 1;
                Ok(())
            },
            || Some(1234),
            |d| elapsed.set(elapsed.get() + d),
            || elapsed.get(),
        )
        .expect("launch ok");

        assert_eq!(pid, Some(1234));
        assert_eq!(launches, 1);
        assert!(elapsed.get() <= Duration::from_millis(500));
    }

    #[test]
    fn launch_until_window_relaunches_once_at_3s_and_returns_pid() {
        let elapsed = Cell::new(Duration::ZERO);
        let launches = Cell::new(0usize);
        let relaunch_at = Cell::new(None);
        let cfg = WindowWaitConfig {
            timeout: Duration::from_secs(8),
            relaunch_after: Duration::from_secs(3),
            poll: Duration::from_millis(500),
        };
        let pid = launch_until_window(
            cfg,
            || -> Result<(), &'static str> {
                let n = launches.get() + 1;
                launches.set(n);
                if n == 2 {
                    relaunch_at.set(Some(elapsed.get()));
                }
                Ok(())
            },
            || (launches.get() >= 2).then_some(4242),
            |d| elapsed.set(elapsed.get() + d),
            || elapsed.get(),
        )
        .expect("launch ok");

        assert_eq!(pid, Some(4242));
        assert_eq!(launches.get(), 2);
        assert_eq!(relaunch_at.get(), Some(Duration::from_secs(3)));
    }

    #[test]
    fn launch_until_window_gives_up_after_8s_with_two_launches_only() {
        let elapsed = Cell::new(Duration::ZERO);
        let mut launches = 0usize;
        let cfg = WindowWaitConfig {
            timeout: Duration::from_secs(8),
            relaunch_after: Duration::from_secs(3),
            poll: Duration::from_millis(500),
        };
        let pid = launch_until_window(
            cfg,
            || -> Result<(), &'static str> {
                launches += 1;
                Ok(())
            },
            || None,
            |d| elapsed.set(elapsed.get() + d),
            || elapsed.get(),
        )
        .expect("launch ok");

        assert_eq!(pid, None);
        assert_eq!(launches, 2);
        assert!(elapsed.get() >= Duration::from_secs(8));
        assert!(elapsed.get() <= Duration::from_millis(8500));
    }

    #[test]
    fn launch_until_window_propagates_first_launch_error_and_tolerates_second() {
        let elapsed = Cell::new(Duration::ZERO);
        let cfg = WindowWaitConfig {
            timeout: Duration::from_secs(8),
            relaunch_after: Duration::from_secs(3),
            poll: Duration::from_millis(500),
        };
        let err = launch_until_window(
            cfg,
            || -> Result<(), &'static str> { Err("ENOENT") },
            || Some(1),
            |d| elapsed.set(elapsed.get() + d),
            || elapsed.get(),
        );
        assert_eq!(err, Err("ENOENT"));

        // Second launch error is best effort and does not abort waiting.
        let elapsed2 = Cell::new(Duration::ZERO);
        let launches = Cell::new(0usize);
        let pid = launch_until_window(
            cfg,
            || -> Result<(), &'static str> {
                let n = launches.get() + 1;
                launches.set(n);
                if n == 2 {
                    return Err("busy");
                }
                Ok(())
            },
            || (elapsed2.get() >= Duration::from_secs(4)).then_some(77),
            |d| elapsed2.set(elapsed2.get() + d),
            || elapsed2.get(),
        )
        .expect("second launch failure must not fail the wait");
        assert_eq!(pid, Some(77));
        assert_eq!(launches.get(), 2);
    }
}
