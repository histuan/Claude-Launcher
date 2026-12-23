// Everything the launcher knows about Claude Desktop: paths, lookup, processes, windows and launch.
// Never depends on feature modules (accounts, updates, window, stubs, dwm).
pub mod lookup;
pub mod processes;

use std::fs;
use std::io;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

pub use lookup::{find_claude_live, lookup_error, ClaudeLookup};
pub use processes::{
    bring_to_front, query_claude_processes, query_claude_windows, running_account_ids, window_pid,
    ClaudeProcess, ProcessQueryError,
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
pub fn is_desktop_exe(exe: &str, known_exe: Option<&str>) -> bool {
    let matches_known = known_exe
        .filter(|k| !k.trim().is_empty())
        .is_some_and(|k| same_path(exe) == same_path(k));
    matches_known || is_usual_desktop_exe(exe)
}

/// Only direct children of `%USERPROFILE%\ClaudeProfiles` may be created or deleted by the launcher.
pub fn is_launcher_profile_dir(dir: &str, user_profile: &str) -> bool {
    if dir.trim().is_empty() || user_profile.trim().is_empty() {
        return false;
    }
    let full = same_path(dir);
    let root = same_path(&win32_join(user_profile, "ClaudeProfiles"));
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

/// Starts Claude detached from the launcher, with no console window and stdio ignored.
/// Main receives no flags; extra accounts receive `--user-data-dir=<profile_dir>`.
pub fn launch_claude(exe: &str, profile_dir: Option<&str>) -> io::Result<()> {
    let mut cmd = Command::new(exe);
    if let Some(dir) = profile_dir {
        cmd.arg(format!("--user-data-dir={dir}"));
    }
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
pub fn launch_and_wait_for_window(
    exe: &str,
    profile_dir: Option<&str>,
) -> Result<Option<u32>, io::Error> {
    let origin = Instant::now();
    launch_until_window(
        WindowWaitConfig::default(),
        || launch_claude(exe, profile_dir),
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
            ("claude/lookup.rs", include_str!("lookup.rs")),
            ("claude/processes.rs", include_str!("processes.rs")),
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
