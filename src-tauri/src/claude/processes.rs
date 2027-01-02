// Running Claude Desktop processes, main windows and safe profile closing via the Windows API
// (no PowerShell, no taskkill).
// Safety rules:
// - A confirmed Claude Desktop process whose command line cannot be read returns an error instead
//   of falling back to Main (no --user-data-dir).
// - In strict mode (close/remove), any unreadable candidate claude.exe in the current Windows
//   session returns an error; processes in other Windows sessions are filtered out via
//   NtQuerySystemInformation(SystemProcessInformation) without calling OpenProcess.
// - Process termination verifies exe path, command line, creation time and parent PID while
//   holding the process handle open, kills mains first then descendants, and waits on the handles.
// - A program with its own window that was opened from Claude (a browser, an editor) is left running.
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::fmt;
use std::io;
use std::path::Path;
use std::time::Duration;

use super::profile::canonicalize_comparable;
use crate::api::Account;
use crate::claude::{is_desktop_exe, is_other_app, same_path};

pub const DEFAULT_CLOSE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeProcess {
    pub pid: u32,
    /// `--user-data-dir` value; `None` = default profile (Main).
    pub profile_dir: Option<String>,
    /// Populated only by the window query (`Some(true)` when the process has a visible unowned top-level window).
    pub has_window: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawProcess {
    pub pid: u32,
    pub exe: Option<String>,
    pub command_line: Option<String>,
    pub has_window: Option<bool>,
}

/// Claude Desktop process entry with parent PID (main + Chromium `--type=` children),
/// used to extract the default profile's `--user-data-dir` from a running Main Claude.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DesktopProcessInfo {
    pub pid: u32,
    pub parent_pid: Option<u32>,
    pub exe: String,
    pub command_line: String,
}

/// Snapshot node used by the pure process-tree selector (`select_processes_to_close`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessNode {
    pub pid: u32,
    pub parent_pid: u32,
    pub session_id: u32,
    /// Process creation time in 100-ns intervals since 1601-01-01 UTC (Windows FILETIME).
    pub created_at: u64,
    /// Process executable filename from the kernel snapshot (available without OpenProcess).
    pub image_name: String,
    /// Full executable path (populated when opened).
    pub exe: Option<String>,
    /// Full command line (populated when opened).
    pub command_line: Option<String>,
    /// True when a candidate Claude process in this session failed to open or inspect.
    pub unreadable_candidate: bool,
    /// True when the process has a visible window of its own (filled only for close/remove).
    pub has_window: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedProcess {
    pub pid: u32,
    pub parent_pid: u32,
    pub created_at: u64,
    pub image_name: String,
    pub exe: Option<String>,
    pub command_line: Option<String>,
    pub is_main: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosePlan {
    /// True if at least one Claude Desktop main process of the target profile exists in this session.
    pub profile_running: bool,
    /// Ordered termination targets: target mains first, then descendants in BFS order.
    /// Never includes the launcher, its ancestors, or another profile's main (or its descendants).
    pub targets: Vec<SelectedProcess>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveProcessIdentity {
    pub pid: u32,
    pub parent_pid: u32,
    pub created_at: u64,
    pub exe: String,
    pub command_line: String,
}

#[derive(Debug)]
pub enum ProcessQueryError {
    #[cfg(target_os = "windows")]
    Snapshot(io::Error),
    UnreadableProcess {
        pid: u32,
    },
    UnreadableCommandLine {
        pid: u32,
    },
    #[cfg(not(target_os = "windows"))]
    UnsupportedPlatform,
}

impl fmt::Display for ProcessQueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            #[cfg(target_os = "windows")]
            Self::Snapshot(err) => write!(f, "Could not enumerate Windows processes: {err}"),
            Self::UnreadableProcess { pid } => {
                write!(f, "Could not inspect Claude process {pid}")
            }
            Self::UnreadableCommandLine { pid } => {
                write!(f, "Could not read command line of Claude process {pid}")
            }
            #[cfg(not(target_os = "windows"))]
            Self::UnsupportedPlatform => write!(f, "Process query is only supported on Windows"),
        }
    }
}

impl std::error::Error for ProcessQueryError {}

/// Splits a Windows command line into arguments; double quotes group and are stripped.
/// Matches `splitArgs` in `src/core/processes.ts`.
pub fn split_args(command_line: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut started = false;
    for ch in command_line.chars() {
        if ch == '"' {
            quoted = !quoted;
            started = true;
            continue;
        }
        if !quoted && ch.is_whitespace() {
            if started {
                args.push(std::mem::take(&mut current));
                started = false;
            }
            continue;
        }
        current.push(ch);
        started = true;
    }
    if started {
        args.push(current);
    }
    args
}

fn is_chromium_child(args: &[String]) -> bool {
    args.iter().any(|a| a.starts_with("--type="))
}

/// A process that is not an open account: a Chromium child or, in Antigravity, its own exe running a script for an
/// agent (`Antigravity.exe server.js`), which has no `--user-data-dir` and would pass for the first account. Any other
/// path is a project or a file the person opened with it, a folder called `three.js` included.
/// shortcut: a single .js file opened with Antigravity closed passes for a script, until its next start.
fn is_helper(args: &[String], known_exe: Option<&str>) -> bool {
    is_chromium_child(args)
        || (is_other_app(known_exe)
            && extract_profile_dir(args).is_none()
            && args
                .iter()
                .skip(1)
                .find(|a| !a.starts_with('-'))
                .is_some_and(|a| {
                    let path = Path::new(a);
                    let script = |e: &OsStr| {
                        ["js", "cjs", "mjs"]
                            .iter()
                            .any(|js| e.eq_ignore_ascii_case(js))
                    };
                    path.extension().is_some_and(script) && !path.is_dir()
                }))
}

fn extract_profile_dir(args: &[String]) -> Option<String> {
    args.iter()
        .find_map(|a| a.strip_prefix("--user-data-dir="))
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

/// Filters raw processes to Claude Desktop main processes.
/// Returns `Err(UnreadableCommandLine)` if a confirmed Claude Desktop process has an unreadable or
/// empty command line, so callers never mistake an unreadable extra account for Main.
pub fn classify_claude_processes(
    raw: &[RawProcess],
    known_exe: Option<&str>,
) -> Result<Vec<ClaudeProcess>, ProcessQueryError> {
    let mut result = Vec::new();
    for proc in raw {
        let Some(exe) = proc.exe.as_deref() else {
            continue;
        };
        if !is_desktop_exe(exe, known_exe) {
            continue;
        }
        let Some(cmd) = proc
            .command_line
            .as_deref()
            .filter(|c| !c.trim().is_empty())
        else {
            return Err(ProcessQueryError::UnreadableCommandLine { pid: proc.pid });
        };
        let args = split_args(cmd);
        if is_helper(&args, known_exe) {
            continue;
        }
        let profile_dir = extract_profile_dir(&args);
        result.push(ClaudeProcess {
            pid: proc.pid,
            profile_dir,
            has_window: proc.has_window,
        });
    }
    Ok(result)
}

pub fn same_profile(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => same_path(x) == same_path(y),
        _ => false,
    }
}

/// Main PIDs matching one profile only (`None` = default/Main, `Some(dir)` = exact normalized path).
/// Matches `pidsForProfile` in `src/core/processes.ts`.
pub fn pids_for_profile(processes: &[ClaudeProcess], profile_dir: Option<&str>) -> Vec<u32> {
    processes
        .iter()
        .filter(|p| same_profile(p.profile_dir.as_deref(), profile_dir))
        .map(|p| p.pid)
        .collect()
}

/// PID of that profile's main process when it has a visible unowned top-level window.
pub fn window_pid(processes: &[ClaudeProcess], profile_dir: Option<&str>) -> Option<u32> {
    processes
        .iter()
        .find(|p| p.has_window == Some(true) && same_profile(p.profile_dir.as_deref(), profile_dir))
        .map(|p| p.pid)
}

pub fn running_account_ids(accounts: &[Account], processes: &[ClaudeProcess]) -> Vec<String> {
    let dirs: HashSet<Option<String>> = processes
        .iter()
        .map(|p| p.profile_dir.as_deref().map(same_path))
        .collect();
    accounts
        .iter()
        .filter(|a| dirs.contains(&a.profile_dir.as_deref().map(same_path)))
        .map(|a| a.id.clone())
        .collect()
}

/// Accounts that run without any window to click on: Claude was closed, but stayed beside the clock.
pub fn hidden_account_ids(accounts: &[Account], processes: &[ClaudeProcess]) -> Vec<String> {
    let windowed: Vec<ClaudeProcess> = processes
        .iter()
        .filter(|p| p.has_window == Some(true))
        .cloned()
        .collect();
    let shown = running_account_ids(accounts, &windowed);
    let mut ids = running_account_ids(accounts, processes);
    ids.retain(|id| !shown.contains(id));
    ids
}

/// Real folder of the default profile from a running default Claude: its main process has no
/// `--user-data-dir`, while its Chromium `--type=` children receive `--user-data-dir=<profile>`.
pub(super) fn default_profile_from_processes(
    procs: &[DesktopProcessInfo],
    known_exe: Option<&str>,
) -> Option<String> {
    let desktop: Vec<(&DesktopProcessInfo, Vec<String>)> = procs
        .iter()
        .filter(|p| is_desktop_exe(&p.exe, known_exe))
        .map(|p| (p, split_args(&p.command_line)))
        .collect();
    let mains: HashSet<u32> = desktop
        .iter()
        .filter(|(_, args)| !is_chromium_child(args) && extract_profile_dir(args).is_none())
        .map(|(p, _)| p.pid)
        .collect();
    for (child, args) in &desktop {
        let Some(ppid) = child.parent_pid else {
            continue;
        };
        if !mains.contains(&ppid) || !is_chromium_child(args) {
            continue;
        }
        if let Some(dir) = extract_profile_dir(args) {
            return Some(dir);
        }
    }
    None
}

/// Pure selector for closing one Claude profile's process tree safely:
/// - Ignores processes from other Windows sessions (`session_id != my_session_id`).
/// - Errors on any unreadable Claude candidate or empty command line in `my_session_id`.
/// - Finds main Claude Desktop processes matching `profile_dir` (`None` = Main, `Some` = exact path).
/// - Protects `self_pid`, all verified ancestors of `self_pid` (`parent.created_at <= child.created_at`),
///   and every other Claude Desktop main process (along with its descendants).
/// - Includes descendants in BFS order only when born on or after their parent (`child.created_at >= parent.created_at`,
///   rejecting any older process caused by PID reuse while allowing Windows's 15.6 ms system-clock tick).
/// - Leaves out any other program that has a visible window, with its descendants: a link clicked in Claude can start
///   the browser as Claude's child, and closing the account must not close the person's tabs.
pub fn select_processes_to_close(
    processes: &[ProcessNode],
    profile_dir: Option<&str>,
    known_exe: Option<&str>,
    self_pid: u32,
    my_session_id: u32,
) -> Result<ClosePlan, ProcessQueryError> {
    select_processes_to_close_matching(
        processes,
        profile_dir,
        known_exe,
        self_pid,
        my_session_id,
        None,
    )
}

/// Like `select_processes_to_close`, optionally restricting target mains to `only_main_pids`.
/// Any matching profile main NOT in `only_main_pids` (for example a Main Claude the user reopened
/// mid-close) is treated as protected along with its entire subtree.
pub fn select_processes_to_close_matching(
    processes: &[ProcessNode],
    profile_dir: Option<&str>,
    known_exe: Option<&str>,
    self_pid: u32,
    my_session_id: u32,
    only_main_pids: Option<&[u32]>,
) -> Result<ClosePlan, ProcessQueryError> {
    let mut by_pid: HashMap<u32, &ProcessNode> = HashMap::new();
    let mut children_by_parent: HashMap<u32, Vec<&ProcessNode>> = HashMap::new();
    let mut session_procs: Vec<&ProcessNode> = Vec::new();

    for proc in processes {
        if proc.pid == 0 || proc.session_id != my_session_id {
            continue;
        }
        if proc.unreadable_candidate {
            return Err(ProcessQueryError::UnreadableProcess { pid: proc.pid });
        }
        by_pid.insert(proc.pid, proc);
        children_by_parent
            .entry(proc.parent_pid)
            .or_default()
            .push(proc);
        session_procs.push(proc);
    }

    let mut target_mains: Vec<&ProcessNode> = Vec::new();
    let mut other_profile_mains: HashSet<u32> = HashSet::new();
    let mut profile_running = false;

    for proc in &session_procs {
        let Some(exe) = proc.exe.as_deref() else {
            continue;
        };
        if !is_desktop_exe(exe, known_exe) {
            continue;
        }
        let Some(cmd) = proc
            .command_line
            .as_deref()
            .filter(|c| !c.trim().is_empty())
        else {
            return Err(ProcessQueryError::UnreadableCommandLine { pid: proc.pid });
        };
        let args = split_args(cmd);
        if is_helper(&args, known_exe) {
            continue;
        }
        let proc_profile = extract_profile_dir(&args);
        if same_profile(proc_profile.as_deref(), profile_dir) {
            profile_running = true;
            if only_main_pids.is_none_or(|allowed| allowed.contains(&proc.pid)) {
                target_mains.push(proc);
            } else {
                other_profile_mains.insert(proc.pid);
            }
        } else {
            other_profile_mains.insert(proc.pid);
        }
    }

    if target_mains.is_empty() {
        return Ok(ClosePlan {
            profile_running,
            targets: Vec::new(),
        });
    }

    // Protect the launcher itself and its live ancestor chain.
    let mut protected: HashSet<u32> = HashSet::new();
    if self_pid != 0 {
        protected.insert(self_pid);
        let mut cur = self_pid;
        while let Some(node) = by_pid.get(&cur) {
            let ppid = node.parent_pid;
            if ppid == 0 || ppid == cur || protected.contains(&ppid) {
                break;
            }
            let Some(parent) = by_pid.get(&ppid) else {
                break;
            };
            if parent.created_at == 0 || node.created_at == 0 || parent.created_at > node.created_at
            {
                break;
            }
            protected.insert(ppid);
            cur = ppid;
        }
    }

    let mut targets: Vec<SelectedProcess> = Vec::new();
    let mut visited: HashSet<u32> = HashSet::new();
    let mut queue: VecDeque<&ProcessNode> = VecDeque::new();

    // Target mains first.
    for main in &target_mains {
        if protected.contains(&main.pid) {
            continue;
        }
        if visited.insert(main.pid) {
            targets.push(SelectedProcess {
                pid: main.pid,
                parent_pid: main.parent_pid,
                created_at: main.created_at,
                image_name: main.image_name.clone(),
                exe: main.exe.clone(),
                command_line: main.command_line.clone(),
                is_main: true,
            });
            queue.push_back(main);
        }
    }

    // Descendants in BFS order (children, then grandchildren, ...).
    while let Some(parent) = queue.pop_front() {
        let Some(children) = children_by_parent.get(&parent.pid) else {
            continue;
        };
        for child in children {
            if protected.contains(&child.pid) || other_profile_mains.contains(&child.pid) {
                continue;
            }
            let is_claude = child
                .exe
                .as_deref()
                .is_some_and(|exe| is_desktop_exe(exe, known_exe));
            if child.has_window && !is_claude {
                continue;
            }
            if parent.created_at == 0
                || child.created_at == 0
                || child.created_at < parent.created_at
            {
                continue;
            }
            if visited.insert(child.pid) {
                targets.push(SelectedProcess {
                    pid: child.pid,
                    parent_pid: child.parent_pid,
                    created_at: child.created_at,
                    image_name: child.image_name.clone(),
                    exe: child.exe.clone(),
                    command_line: child.command_line.clone(),
                    is_main: false,
                });
                queue.push_back(child);
            }
        }
    }

    Ok(ClosePlan {
        profile_running: true,
        targets,
    })
}

/// What Claude started and may leave running when it closes by itself (extension servers, for example). Not a Claude
/// Code session with what it started: one that outlives Claude is the person's work, and a sign-in stops instead of
/// ending it. (A forced close ends the sessions open in Claude with it, as quitting Claude does.)
#[cfg(any(target_os = "windows", test))]
fn helpers_in(plan: ClosePlan, known_exe: Option<&str>) -> Vec<SelectedProcess> {
    let mut code: HashSet<u32> = HashSet::new();
    let mut helpers = Vec::new();
    for target in plan.targets.into_iter().filter(|t| !t.is_main) {
        let is_code = target.image_name.eq_ignore_ascii_case("claude.exe")
            && !target
                .exe
                .as_deref()
                .is_some_and(|exe| is_desktop_exe(exe, known_exe));
        // A parent always comes before its children here.
        if is_code || code.contains(&target.parent_pid) {
            code.insert(target.pid);
        } else {
            helpers.push(target);
        }
    }
    helpers
}

/// The processes with a window and what they started: a browser shows one window and keeps its tabs in other processes.
#[cfg(any(target_os = "windows", test))]
fn with_a_window(helpers: &[SelectedProcess], mut windowed: HashSet<u32>) -> HashSet<u32> {
    // A parent always comes before its children here.
    for helper in helpers {
        if windowed.contains(&helper.parent_pid) {
            windowed.insert(helper.pid);
        }
    }
    windowed
}

/// Verifies that an opened process handle still matches the selected target in every detail
/// (PID, parent PID, creation time, executable path, command line and profile boundary).
pub fn matches_verified_target(
    target: &SelectedProcess,
    live: &LiveProcessIdentity,
    profile_dir: Option<&str>,
    known_exe: Option<&str>,
    self_pid: u32,
) -> bool {
    if live.pid == 0 || live.pid != target.pid || live.pid == self_pid {
        return false;
    }
    if target.created_at == 0 || live.created_at != target.created_at {
        return false;
    }
    if live.parent_pid != target.parent_pid {
        return false;
    }
    let Some(expected_exe) = target.exe.as_deref() else {
        return false;
    };
    if same_path(&live.exe) != same_path(expected_exe) {
        return false;
    }
    let Some(expected_cmd) = target.command_line.as_deref() else {
        return false;
    };
    if live.command_line != expected_cmd {
        return false;
    }

    if target.is_main {
        if !is_desktop_exe(&live.exe, known_exe) || live.command_line.trim().is_empty() {
            return false;
        }
        let args = split_args(&live.command_line);
        if is_helper(&args, known_exe) {
            return false;
        }
        if !same_profile(extract_profile_dir(&args).as_deref(), profile_dir) {
            return false;
        }
    } else if is_desktop_exe(&live.exe, known_exe) {
        let args = split_args(&live.command_line);
        if !is_helper(&args, known_exe)
            && !same_profile(extract_profile_dir(&args).as_deref(), profile_dir)
        {
            return false;
        }
    }

    true
}

/// Whether an exe is inside one of the folders, also when one of them is reached through a link.
fn is_inside_any(exe: &str, dirs: &[&str]) -> bool {
    let real = |path: &str| {
        canonicalize_comparable(Path::new(path))
            .map(|(_, cmp)| cmp)
            .ok()
    };
    let inside = |exe: &str, dir: &str| {
        exe.strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('\\'))
    };
    dirs.iter().any(|dir| {
        inside(&same_path(exe), &same_path(dir))
            || matches!((real(exe), real(dir)), (Some(exe), Some(dir)) if inside(&exe, &dir))
    })
}

#[cfg(target_os = "windows")]
mod win {
    use std::collections::{HashMap, HashSet};
    use std::ffi::c_void;
    use std::io;
    use std::mem::{align_of, size_of};
    use std::time::{Duration, Instant};

    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_PARAMETER, FILETIME,
        HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, RECT, STILL_ACTIVE, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcessId, GetExitCodeProcess, GetProcessTimes, OpenProcess,
        QueryFullProcessImageNameW, TerminateProcess, WaitForMultipleObjects, WaitForSingleObject,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, EnumWindows, GetWindow, GetWindowRect, GetWindowThreadProcessId,
        IsIconic, IsWindowVisible, PostMessageW, SetForegroundWindow, ShowWindowAsync, GW_OWNER,
        SW_RESTORE, WM_CLOSE,
    };

    use super::{
        classify_claude_processes, is_inside_any, matches_verified_target, pids_for_profile,
        select_processes_to_close, select_processes_to_close_matching, ClaudeProcess,
        DesktopProcessInfo, LiveProcessIdentity, ProcessNode, ProcessQueryError, RawProcess,
        SelectedProcess, DEFAULT_CLOSE_TIMEOUT,
    };
    use crate::claude::{is_desktop_exe, is_other_app};

    const MAXIMUM_WAIT_OBJECTS_USIZE: usize = 64;

    const SYSTEM_PROCESS_INFORMATION_CLASS: u32 = 5;
    const PROCESS_BASIC_INFORMATION_CLASS: u32 = 0;
    const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;

    const STATUS_BUFFER_OVERFLOW: i32 = 0x8000_0005u32 as i32;
    const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004u32 as i32;
    const STATUS_BUFFER_TOO_SMALL: i32 = 0xC000_0023u32 as i32;
    const STATUS_PROCESS_IS_TERMINATING: i32 = 0xC000_010Au32 as i32;

    #[repr(C)]
    struct UnicodeString {
        length: u16,
        maximum_length: u16,
        buffer: *const u16,
    }

    /// Leading fields of `SYSTEM_PROCESS_INFORMATION` (`winternl.h`) returned by
    /// `NtQuerySystemInformation(SystemProcessInformation = 5)`.
    /// Gives PID, parent PID, CreateTime, ImageName and SessionId for every session without OpenProcess.
    #[repr(C)]
    struct SystemProcessInformationHeader {
        next_entry_offset: u32,
        number_of_threads: u32,
        working_set_private_size: i64,
        hard_fault_count: u32,
        number_of_threads_high_watermark: u32,
        cycle_time: u64,
        create_time: i64,
        user_time: i64,
        kernel_time: i64,
        image_name: UnicodeString,
        base_priority: i32,
        unique_process_id: usize,
        inherited_from_unique_process_id: usize,
        handle_count: u32,
        session_id: u32,
    }

    #[repr(C)]
    struct ProcessBasicInformation {
        exit_status: i32,
        peb_base_address: *mut c_void,
        affinity_mask: usize,
        base_priority: i32,
        unique_process_id: usize,
        inherited_from_unique_process_id: usize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn ProcessIdToSessionId(dw_process_id: u32, p_session_id: *mut u32) -> BOOL;
    }

    #[link(name = "ntdll")]
    extern "system" {
        fn NtQuerySystemInformation(
            system_information_class: u32,
            system_information: *mut c_void,
            system_information_length: u32,
            return_length: *mut u32,
        ) -> i32;

        fn NtQueryInformationProcess(
            process_handle: HANDLE,
            process_information_class: u32,
            process_information: *mut c_void,
            process_information_length: u32,
            return_length: *mut u32,
        ) -> i32;
    }

    struct OwnedHandle(HANDLE);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    pub(super) struct SysProcessEntry {
        pub pid: u32,
        pub parent_pid: u32,
        pub session_id: u32,
        pub created_at: u64,
        pub image_name: String,
    }

    fn exe_file_name(path: &str) -> Option<&str> {
        path.rsplit(['\\', '/']).next().filter(|s| !s.is_empty())
    }

    pub(super) fn current_session_id() -> Result<u32, ProcessQueryError> {
        let mut session_id: u32 = 0;
        let ok = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session_id) };
        if ok != 0 {
            Ok(session_id)
        } else {
            Err(ProcessQueryError::Snapshot(io::Error::last_os_error()))
        }
    }

    /// Queries the kernel process table across all sessions without opening any process handles.
    pub(super) fn query_system_processes() -> Result<Vec<SysProcessEntry>, ProcessQueryError> {
        let mut buf_size: usize = 256 * 1024;
        for _ in 0..8 {
            let words = buf_size.div_ceil(size_of::<u64>());
            let mut storage = vec![0u64; words];
            let byte_len = (storage.len() * size_of::<u64>()) as u32;
            let mut ret_len: u32 = 0;

            let status = unsafe {
                NtQuerySystemInformation(
                    SYSTEM_PROCESS_INFORMATION_CLASS,
                    storage.as_mut_ptr() as *mut c_void,
                    byte_len,
                    &mut ret_len,
                )
            };

            if status >= 0 {
                let valid_len = if ret_len > 0 && (ret_len as usize) <= byte_len as usize {
                    ret_len as usize
                } else {
                    byte_len as usize
                };
                let base_ptr = storage.as_ptr() as *const u8;
                let base_addr = base_ptr as usize;
                let end_addr = base_addr + valid_len;
                let header_size = size_of::<SystemProcessInformationHeader>();
                let header_align = align_of::<SystemProcessInformationHeader>();

                let mut entries = Vec::new();
                let mut offset = 0usize;
                while offset.saturating_add(header_size) <= valid_len {
                    let entry_addr = base_addr + offset;
                    if !entry_addr.is_multiple_of(header_align) {
                        break;
                    }
                    let info = unsafe { &*(entry_addr as *const SystemProcessInformationHeader) };
                    let pid = u32::try_from(info.unique_process_id).unwrap_or(0);
                    let parent_pid =
                        u32::try_from(info.inherited_from_unique_process_id).unwrap_or(0);
                    let created_at = u64::try_from(info.create_time).unwrap_or(0);

                    let image_name = if info.image_name.length > 0
                        && !info.image_name.buffer.is_null()
                    {
                        let ptr_addr = info.image_name.buffer as usize;
                        let len_bytes = info.image_name.length as usize;
                        if ptr_addr >= base_addr
                            && ptr_addr.saturating_add(len_bytes) <= end_addr
                            && ptr_addr.is_multiple_of(align_of::<u16>())
                            && len_bytes.is_multiple_of(2)
                        {
                            let slice = unsafe {
                                std::slice::from_raw_parts(info.image_name.buffer, len_bytes / 2)
                            };
                            String::from_utf16_lossy(slice)
                        } else {
                            String::new()
                        }
                    } else {
                        String::new()
                    };

                    entries.push(SysProcessEntry {
                        pid,
                        parent_pid,
                        session_id: info.session_id,
                        created_at,
                        image_name,
                    });

                    if info.next_entry_offset == 0 {
                        break;
                    }
                    let step = info.next_entry_offset as usize;
                    if step < header_size {
                        break;
                    }
                    let Some(next) = offset.checked_add(step) else {
                        break;
                    };
                    offset = next;
                }
                return Ok(entries);
            }

            if status == STATUS_INFO_LENGTH_MISMATCH
                || status == STATUS_BUFFER_TOO_SMALL
                || status == STATUS_BUFFER_OVERFLOW
            {
                buf_size = (ret_len as usize)
                    .max(buf_size * 2)
                    .saturating_add(64 * 1024);
                continue;
            }

            return Err(ProcessQueryError::Snapshot(io::Error::other(format!(
                "NtQuerySystemInformation failed (NTSTATUS 0x{:08X})",
                status as u32
            ))));
        }

        Err(ProcessQueryError::Snapshot(io::Error::other(
            "NtQuerySystemInformation buffer grew past limit",
        )))
    }

    fn is_process_exited(handle: HANDLE) -> bool {
        unsafe {
            if WaitForSingleObject(handle, 0) == WAIT_OBJECT_0 {
                return true;
            }
            let mut code: u32 = 0;
            GetExitCodeProcess(handle, &mut code) != 0 && code != STILL_ACTIVE as u32
        }
    }

    pub(super) fn query_creation_time(handle: HANDLE) -> Option<u64> {
        let mut creation = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut exit = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut kernel = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut user = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let ok =
            unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) };
        if ok == 0 {
            return None;
        }
        let ticks = (u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime);
        (ticks > 0).then_some(ticks)
    }

    pub(super) fn query_parent_pid(handle: HANDLE) -> Option<u32> {
        let mut pbi: ProcessBasicInformation = unsafe { std::mem::zeroed() };
        let mut ret_len: u32 = 0;
        let status = unsafe {
            NtQueryInformationProcess(
                handle,
                PROCESS_BASIC_INFORMATION_CLASS,
                &mut pbi as *mut ProcessBasicInformation as *mut c_void,
                size_of::<ProcessBasicInformation>() as u32,
                &mut ret_len,
            )
        };
        if status >= 0 {
            u32::try_from(pbi.inherited_from_unique_process_id).ok()
        } else {
            None
        }
    }

    fn query_full_image_name(handle: HANDLE) -> Option<String> {
        let mut cap = 1024usize;
        for _ in 0..4 {
            let mut buf = vec![0u16; cap];
            let mut size = buf.len() as u32;
            let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size) };
            if ok != 0 {
                return Some(String::from_utf16_lossy(&buf[..size as usize]));
            }
            let err = unsafe { GetLastError() };
            if err == ERROR_INSUFFICIENT_BUFFER {
                cap *= 2;
                continue;
            }
            return None;
        }
        None
    }

    enum CmdLineRead {
        Ok(String),
        ProcessExited,
        Failed,
    }

    fn read_command_line(handle: HANDLE) -> CmdLineRead {
        let mut buf_size: usize = 2048;
        for _ in 0..4 {
            // Allocate u64-aligned buffer so casting to UnicodeString is always aligned.
            let words = buf_size.div_ceil(size_of::<u64>());
            let mut storage = vec![0u64; words];
            let byte_len = (storage.len() * size_of::<u64>()) as u32;
            let mut ret_len: u32 = 0;

            let status = unsafe {
                NtQueryInformationProcess(
                    handle,
                    PROCESS_COMMAND_LINE_INFORMATION,
                    storage.as_mut_ptr() as *mut c_void,
                    byte_len,
                    &mut ret_len,
                )
            };

            if status >= 0 {
                let base_addr = storage.as_ptr() as usize;
                let end_addr = base_addr + byte_len as usize;
                let us = unsafe { &*(storage.as_ptr() as *const UnicodeString) };
                if us.length == 0 || us.buffer.is_null() {
                    return CmdLineRead::Ok(String::new());
                }
                let ptr_addr = us.buffer as usize;
                let len_bytes = us.length as usize;
                if ptr_addr < base_addr
                    || ptr_addr.saturating_add(len_bytes) > end_addr
                    || !ptr_addr.is_multiple_of(align_of::<u16>())
                    || !len_bytes.is_multiple_of(2)
                {
                    return CmdLineRead::Failed;
                }
                let slice = unsafe { std::slice::from_raw_parts(us.buffer, len_bytes / 2) };
                return CmdLineRead::Ok(String::from_utf16_lossy(slice));
            }

            if status == STATUS_INFO_LENGTH_MISMATCH
                || status == STATUS_BUFFER_TOO_SMALL
                || status == STATUS_BUFFER_OVERFLOW
            {
                buf_size = (ret_len as usize).max(buf_size * 2).saturating_add(256);
                continue;
            }

            if status == STATUS_PROCESS_IS_TERMINATING || is_process_exited(handle) {
                return CmdLineRead::ProcessExited;
            }
            return CmdLineRead::Failed;
        }
        if is_process_exited(handle) {
            CmdLineRead::ProcessExited
        } else {
            CmdLineRead::Failed
        }
    }

    struct EnumWindowsCtx {
        target_pids: HashSet<u32>,
        found: HashMap<u32, HWND>,
    }

    unsafe extern "system" fn enum_windows_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam as *mut EnumWindowsCtx);
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if !ctx.target_pids.contains(&pid) || ctx.found.contains_key(&pid) {
            return 1;
        }
        // MainWindowHandle criteria: visible top-level window with no owner.
        let owner = GetWindow(hwnd, GW_OWNER);
        if owner.is_null() && IsWindowVisible(hwnd) != 0 {
            ctx.found.insert(pid, hwnd);
        }
        1
    }

    fn collect_main_windows(pids: &HashSet<u32>) -> HashMap<u32, HWND> {
        if pids.is_empty() {
            return HashMap::new();
        }
        let mut ctx = EnumWindowsCtx {
            target_pids: pids.clone(),
            found: HashMap::new(),
        };
        unsafe {
            EnumWindows(
                Some(enum_windows_cb),
                &mut ctx as *mut EnumWindowsCtx as LPARAM,
            );
        }
        ctx.found
    }

    unsafe extern "system" fn collect_windowed_pid_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let pids = &mut *(lparam as *mut HashSet<u32>);
        let mut rect: RECT = std::mem::zeroed();
        // Some background helpers keep a "visible" 0x0 window: that is not a window the person sees.
        if IsWindowVisible(hwnd) != 0
            && GetWindow(hwnd, GW_OWNER).is_null()
            && GetWindowRect(hwnd, &mut rect) != 0
            && rect.right > rect.left
            && rect.bottom > rect.top
        {
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            pids.insert(pid);
        }
        1
    }

    fn pids_with_visible_window() -> HashSet<u32> {
        let mut pids: HashSet<u32> = HashSet::new();
        unsafe {
            EnumWindows(
                Some(collect_windowed_pid_cb),
                &mut pids as *mut HashSet<u32> as LPARAM,
            );
        }
        pids
    }

    fn build_session_snapshot(
        known_exe: Option<&str>,
        strict: bool,
    ) -> Result<(u32, Vec<ProcessNode>), ProcessQueryError> {
        let my_session_id = current_session_id()?;
        let entries = query_system_processes()?;
        let known_name = known_exe.and_then(exe_file_name);
        let other_app = is_other_app(known_exe);

        let mut nodes = Vec::new();
        for entry in entries {
            if entry.pid == 0 || entry.session_id != my_session_id {
                continue;
            }
            let candidate_name = (!other_app
                && entry.image_name.eq_ignore_ascii_case("claude.exe"))
                || known_name.is_some_and(|k| entry.image_name.eq_ignore_ascii_case(k));

            if !candidate_name {
                nodes.push(ProcessNode {
                    pid: entry.pid,
                    parent_pid: entry.parent_pid,
                    session_id: entry.session_id,
                    created_at: entry.created_at,
                    image_name: entry.image_name,
                    exe: None,
                    command_line: None,
                    unreadable_candidate: false,
                    has_window: false,
                });
                continue;
            }

            let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.pid) };
            if handle.is_null() {
                let err = unsafe { GetLastError() };
                if err == ERROR_INVALID_PARAMETER {
                    // Process exited between the snapshot and OpenProcess.
                    continue;
                }
                if strict {
                    nodes.push(ProcessNode {
                        pid: entry.pid,
                        parent_pid: entry.parent_pid,
                        session_id: entry.session_id,
                        created_at: entry.created_at,
                        image_name: entry.image_name,
                        exe: None,
                        command_line: None,
                        unreadable_candidate: true,
                        has_window: false,
                    });
                }
                continue;
            }
            let _handle_guard = OwnedHandle(handle);

            let Some(live_created) = query_creation_time(handle) else {
                if is_process_exited(handle) {
                    continue;
                }
                if strict {
                    nodes.push(ProcessNode {
                        pid: entry.pid,
                        parent_pid: entry.parent_pid,
                        session_id: entry.session_id,
                        created_at: entry.created_at,
                        image_name: entry.image_name,
                        exe: None,
                        command_line: None,
                        unreadable_candidate: true,
                        has_window: false,
                    });
                }
                continue;
            };

            let (parent_pid, created_at) = if live_created == entry.created_at {
                (entry.parent_pid, entry.created_at)
            } else {
                // PID was reused between snapshot and OpenProcess: use the live handle's own PPID/CreateTime.
                (query_parent_pid(handle).unwrap_or(0), live_created)
            };

            let Some(exe_path) = query_full_image_name(handle) else {
                if is_process_exited(handle) {
                    continue;
                }
                if strict {
                    nodes.push(ProcessNode {
                        pid: entry.pid,
                        parent_pid,
                        session_id: entry.session_id,
                        created_at,
                        image_name: entry.image_name,
                        exe: None,
                        command_line: None,
                        unreadable_candidate: true,
                        has_window: false,
                    });
                }
                continue;
            };

            if is_desktop_exe(&exe_path, known_exe) {
                match read_command_line(handle) {
                    CmdLineRead::Ok(cmd) => {
                        nodes.push(ProcessNode {
                            pid: entry.pid,
                            parent_pid,
                            session_id: entry.session_id,
                            created_at,
                            image_name: entry.image_name,
                            exe: Some(exe_path),
                            command_line: Some(cmd),
                            unreadable_candidate: false,
                            has_window: false,
                        });
                    }
                    CmdLineRead::ProcessExited => {}
                    CmdLineRead::Failed => {
                        nodes.push(ProcessNode {
                            pid: entry.pid,
                            parent_pid,
                            session_id: entry.session_id,
                            created_at,
                            image_name: entry.image_name,
                            exe: Some(exe_path),
                            command_line: None,
                            unreadable_candidate: false,
                            has_window: false,
                        });
                    }
                }
            } else {
                nodes.push(ProcessNode {
                    pid: entry.pid,
                    parent_pid,
                    session_id: entry.session_id,
                    created_at,
                    image_name: entry.image_name,
                    exe: Some(exe_path),
                    command_line: None,
                    unreadable_candidate: false,
                    has_window: false,
                });
            }
        }

        if strict {
            let windowed = pids_with_visible_window();
            for node in &mut nodes {
                node.has_window = windowed.contains(&node.pid);
            }
        }

        Ok((my_session_id, nodes))
    }

    fn query(
        known_exe: Option<&str>,
        with_windows: bool,
        strict: bool,
    ) -> Result<Vec<ClaudeProcess>, ProcessQueryError> {
        let (_, nodes) = build_session_snapshot(known_exe, strict)?;
        if strict {
            if let Some(bad) = nodes.iter().find(|n| n.unreadable_candidate) {
                return Err(ProcessQueryError::UnreadableProcess { pid: bad.pid });
            }
        }
        let mut raw: Vec<RawProcess> = nodes
            .into_iter()
            .filter(|n| {
                n.exe
                    .as_deref()
                    .is_some_and(|exe| is_desktop_exe(exe, known_exe))
            })
            .map(|n| RawProcess {
                pid: n.pid,
                exe: n.exe,
                command_line: n.command_line,
                has_window: None,
            })
            .collect();

        if with_windows {
            let pids: HashSet<u32> = raw.iter().map(|p| p.pid).collect();
            let windows = collect_main_windows(&pids);
            for p in &mut raw {
                p.has_window = Some(windows.contains_key(&p.pid));
            }
        }

        classify_claude_processes(&raw, known_exe)
    }

    pub fn query_claude_processes(
        known_exe: Option<&str>,
    ) -> Result<Vec<ClaudeProcess>, ProcessQueryError> {
        query(known_exe, false, false)
    }

    pub fn query_claude_windows(
        known_exe: Option<&str>,
    ) -> Result<Vec<ClaudeProcess>, ProcessQueryError> {
        query(known_exe, true, false)
    }

    pub fn query_claude_processes_strict(
        known_exe: Option<&str>,
    ) -> Result<Vec<ClaudeProcess>, ProcessQueryError> {
        query(known_exe, false, true)
    }

    pub fn query_claude_windows_strict(
        known_exe: Option<&str>,
    ) -> Result<Vec<ClaudeProcess>, ProcessQueryError> {
        query(known_exe, true, true)
    }

    /// Cheap exit check for a single process during the short graceful-close wait (no full snapshot).
    pub fn is_pid_alive(pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
        let handle = unsafe { OpenProcess(access, 0, pid) };
        if handle.is_null() {
            let err = unsafe { GetLastError() };
            return err != ERROR_INVALID_PARAMETER;
        }
        let owned = OwnedHandle(handle);
        !is_process_exited(owned.0)
    }

    /// Best-effort graceful close request: sends `WM_CLOSE` only to visible main windows of verified
    /// Claude Desktop processes matching `profile_dir` and `pids`.
    pub fn request_close_profile_pids(
        profile_dir: Option<&str>,
        known_exe: Option<&str>,
        pids: &[u32],
    ) {
        if pids.is_empty() {
            return;
        }
        let Ok(procs) = query(known_exe, true, false) else {
            return;
        };
        let verified: HashSet<u32> = pids_for_profile(&procs, profile_dir)
            .into_iter()
            .filter(|pid| pids.contains(pid))
            .collect();
        if verified.is_empty() {
            return;
        }
        for hwnd in collect_main_windows(&verified).into_values() {
            unsafe {
                let _ = PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
        }
    }

    /// The helpers of these Claude processes, read while they still run: once Claude is gone nothing says they were its.
    pub fn profile_helpers(
        profile_dir: Option<&str>,
        known_exe: Option<&str>,
        pids: &[u32],
    ) -> Vec<SelectedProcess> {
        let self_pid = std::process::id();
        let plan = build_session_snapshot(known_exe, true).and_then(|(session, nodes)| {
            select_processes_to_close_matching(
                &nodes,
                profile_dir,
                known_exe,
                self_pid,
                session,
                Some(pids),
            )
        });
        let Ok(plan) = plan else {
            return Vec::new();
        };
        super::helpers_in(plan, known_exe)
            .into_iter()
            .filter_map(|mut helper| {
                matches!(inspect_target_identity(&mut helper), InspectOutcome::Ready)
                    .then_some(helper)
            })
            .collect()
    }

    /// Gives the helpers of a Claude that closed `grace` to end by themselves, then ends the rest: one of them holding
    /// a file is enough for Windows to refuse to move the profile folder. Returns how many had to be ended.
    pub fn end_helpers(
        helpers: &[SelectedProcess],
        profile_dir: Option<&str>,
        known_exe: Option<&str>,
        grace: Duration,
    ) -> usize {
        let self_pid = std::process::id();
        let (live, handles): (Vec<&SelectedProcess>, Vec<OwnedHandle>) = helpers
            .iter()
            .filter_map(|helper| {
                match open_and_verify_for_terminate(helper, profile_dir, known_exe, self_pid) {
                    OpenTerminateOutcome::Verified(handle) => Some((helper, handle)),
                    _ => None,
                }
            })
            .unzip();
        if handles.is_empty() || wait_for_handles(&handles, Instant::now() + grace) {
            return 0;
        }
        // A browser that Claude had just started may have its window only now. Asked about all of them: one that ended
        // meanwhile still links a browser to its tabs.
        let spared = super::with_a_window(helpers, pids_with_visible_window());
        let ended: Vec<OwnedHandle> = live
            .iter()
            .zip(handles)
            .filter(|(helper, handle)| {
                !spared.contains(&helper.pid)
                    && !is_process_exited(handle.0)
                    && unsafe { TerminateProcess(handle.0, 1) } != 0
            })
            .map(|(_, handle)| handle)
            .collect();
        if !ended.is_empty() {
            let _ = wait_for_handles(&ended, Instant::now() + Duration::from_secs(1));
        }
        ended.len()
    }

    /// Single verified force-end pass for `profile_dir`, restricting targets to `only_main_pids`
    /// when set (so a newly-reopened Claude is never ended).
    pub fn force_close_profile_pids(
        profile_dir: Option<&str>,
        known_exe: Option<&str>,
        only_main_pids: Option<&[u32]>,
    ) -> Result<(), ProcessQueryError> {
        let self_pid = std::process::id();
        let (my_session_id, nodes) = build_session_snapshot(known_exe, true)?;
        let plan = select_processes_to_close_matching(
            &nodes,
            profile_dir,
            known_exe,
            self_pid,
            my_session_id,
            only_main_pids,
        )?;
        if plan.targets.is_empty() {
            return Ok(());
        }
        let mut verified_mains: Vec<OwnedHandle> = Vec::new();
        let mut verified_children: Vec<OwnedHandle> = Vec::new();
        for mut target in plan.targets {
            match inspect_target_identity(&mut target) {
                InspectOutcome::Ready => {}
                InspectOutcome::Exited | InspectOutcome::Changed | InspectOutcome::Unreadable => {
                    continue
                }
            }
            if let OpenTerminateOutcome::Verified(h) =
                open_and_verify_for_terminate(&target, profile_dir, known_exe, self_pid)
            {
                if target.is_main {
                    verified_mains.push(h);
                } else {
                    verified_children.push(h);
                }
            }
        }
        for h in verified_mains.iter().chain(verified_children.iter()) {
            if !is_process_exited(h.0) {
                unsafe { TerminateProcess(h.0, 1) };
            }
        }
        let mut all_handles = verified_mains;
        all_handles.extend(verified_children);
        if !all_handles.is_empty() {
            let _ = wait_for_handles(&all_handles, Instant::now() + Duration::from_millis(250));
        }
        Ok(())
    }

    /// Lists all running Claude Desktop processes (mains and `--type=` children) with parent PIDs
    /// for default-profile lookup.
    pub fn query_claude_raw_processes(
        known_exe: Option<&str>,
    ) -> Result<Vec<DesktopProcessInfo>, ProcessQueryError> {
        let (_, nodes) = build_session_snapshot(known_exe, false)?;
        let out = nodes
            .into_iter()
            .filter_map(|n| {
                let exe = n.exe?;
                if !is_desktop_exe(&exe, known_exe) {
                    return None;
                }
                let command_line = n.command_line?;
                Some(DesktopProcessInfo {
                    pid: n.pid,
                    parent_pid: (n.parent_pid != 0).then_some(n.parent_pid),
                    exe,
                    command_line,
                })
            })
            .collect();
        Ok(out)
    }

    /// Strict running check for one profile (errors on unreadable claude.exe in this session).
    pub fn is_profile_running_strict(
        profile_dir: Option<&str>,
        known_exe: Option<&str>,
    ) -> Result<bool, ProcessQueryError> {
        let (my_session_id, nodes) = build_session_snapshot(known_exe, true)?;
        let plan = select_processes_to_close(
            &nodes,
            profile_dir,
            known_exe,
            std::process::id(),
            my_session_id,
        )?;
        Ok(plan.profile_running)
    }

    /// Whether a Claude uses one of these folders as its profile, or any program runs from inside one (Claude Code
    /// lives in the profile folder). Errors when a claude.exe of this session cannot be read.
    pub fn is_folder_in_use(
        dirs: &[&str],
        known_exe: Option<&str>,
    ) -> Result<bool, ProcessQueryError> {
        for dir in dirs {
            if is_profile_running_strict(Some(dir), known_exe)? {
                return Ok(true);
            }
        }
        for entry in query_system_processes()? {
            // System processes cannot be opened; they do not run from a profile folder.
            let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.pid) };
            if handle.is_null() {
                continue;
            }
            let _guard = OwnedHandle(handle);
            if query_full_image_name(handle).is_some_and(|exe| is_inside_any(&exe, dirs))
                && !is_process_exited(handle)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) enum InspectOutcome {
        Ready,
        Exited,
        Changed,
        Unreadable,
    }

    pub(super) fn inspect_target_identity(target: &mut SelectedProcess) -> InspectOutcome {
        if target.exe.is_some() && target.command_line.is_some() {
            return InspectOutcome::Ready;
        }
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, target.pid) };
        if handle.is_null() {
            let err = unsafe { GetLastError() };
            return if err == ERROR_INVALID_PARAMETER {
                InspectOutcome::Exited
            } else {
                InspectOutcome::Unreadable
            };
        }
        let _guard = OwnedHandle(handle);
        if is_process_exited(handle) {
            return InspectOutcome::Exited;
        }
        let Some(live_created) = query_creation_time(handle) else {
            return if is_process_exited(handle) {
                InspectOutcome::Exited
            } else {
                InspectOutcome::Unreadable
            };
        };
        let Some(live_ppid) = query_parent_pid(handle) else {
            return if is_process_exited(handle) {
                InspectOutcome::Exited
            } else {
                InspectOutcome::Unreadable
            };
        };
        if live_created != target.created_at || live_ppid != target.parent_pid {
            return InspectOutcome::Changed;
        }
        let Some(exe) = query_full_image_name(handle) else {
            return if is_process_exited(handle) {
                InspectOutcome::Exited
            } else {
                InspectOutcome::Unreadable
            };
        };
        let cmd = match read_command_line(handle) {
            CmdLineRead::Ok(c) => c,
            CmdLineRead::ProcessExited => return InspectOutcome::Exited,
            CmdLineRead::Failed => return InspectOutcome::Unreadable,
        };
        target.exe = Some(exe);
        target.command_line = Some(cmd);
        InspectOutcome::Ready
    }

    enum OpenTerminateOutcome {
        Verified(OwnedHandle),
        AlreadyExited,
        Changed,
        Denied,
    }

    fn open_and_verify_for_terminate(
        target: &SelectedProcess,
        profile_dir: Option<&str>,
        known_exe: Option<&str>,
        self_pid: u32,
    ) -> OpenTerminateOutcome {
        let access = PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
        let handle = unsafe { OpenProcess(access, 0, target.pid) };
        if handle.is_null() {
            let err = unsafe { GetLastError() };
            return if err == ERROR_INVALID_PARAMETER {
                OpenTerminateOutcome::AlreadyExited
            } else {
                OpenTerminateOutcome::Denied
            };
        }
        let owned = OwnedHandle(handle);
        if is_process_exited(owned.0) {
            return OpenTerminateOutcome::AlreadyExited;
        }
        let Some(live_created) = query_creation_time(owned.0) else {
            return if is_process_exited(owned.0) {
                OpenTerminateOutcome::AlreadyExited
            } else {
                OpenTerminateOutcome::Denied
            };
        };
        let Some(live_ppid) = query_parent_pid(owned.0) else {
            return if is_process_exited(owned.0) {
                OpenTerminateOutcome::AlreadyExited
            } else {
                OpenTerminateOutcome::Denied
            };
        };
        let Some(live_exe) = query_full_image_name(owned.0) else {
            return if is_process_exited(owned.0) {
                OpenTerminateOutcome::AlreadyExited
            } else {
                OpenTerminateOutcome::Denied
            };
        };
        let live_cmd = match read_command_line(owned.0) {
            CmdLineRead::Ok(c) => c,
            CmdLineRead::ProcessExited => return OpenTerminateOutcome::AlreadyExited,
            CmdLineRead::Failed => return OpenTerminateOutcome::Denied,
        };

        let live = LiveProcessIdentity {
            pid: target.pid,
            parent_pid: live_ppid,
            created_at: live_created,
            exe: live_exe,
            command_line: live_cmd,
        };
        if matches_verified_target(target, &live, profile_dir, known_exe, self_pid) {
            OpenTerminateOutcome::Verified(owned)
        } else {
            OpenTerminateOutcome::Changed
        }
    }

    fn wait_for_handles(handles: &[OwnedHandle], deadline: Instant) -> bool {
        for chunk in handles.chunks(MAXIMUM_WAIT_OBJECTS_USIZE) {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let timeout_ms = remaining.as_millis().min(u32::MAX as u128 - 1) as u32;
            let raw: Vec<HANDLE> = chunk.iter().map(|h| h.0).collect();
            let res =
                unsafe { WaitForMultipleObjects(raw.len() as u32, raw.as_ptr(), 1, timeout_ms) };
            // With bWaitAll = TRUE, WAIT_OBJECT_0 means every handle in the chunk signaled exit.
            if res != WAIT_OBJECT_0 {
                return false;
            }
        }
        true
    }

    /// Closes only the Claude Desktop main processes of `profile_dir` and their verified descendants,
    /// waiting on the open handles up to `timeout`.
    /// Returns `Ok(true)` only when a strict re-check finds no main process of that profile.
    pub fn close_profile_with_timeout(
        profile_dir: Option<&str>,
        known_exe: Option<&str>,
        timeout: Duration,
    ) -> Result<bool, ProcessQueryError> {
        let deadline = Instant::now() + timeout;
        let self_pid = std::process::id();
        let mut stale_passes = 0u32;

        loop {
            let (my_session_id, nodes) = build_session_snapshot(known_exe, true)?;
            let plan =
                select_processes_to_close(&nodes, profile_dir, known_exe, self_pid, my_session_id)?;

            if !plan.profile_running {
                return Ok(true);
            }
            if plan.targets.is_empty() {
                // Target profile is running, but every main process is protected (e.g. launcher ancestor).
                return Ok(false);
            }

            // Open and verify ALL targets (mains first, then descendants) before terminating the main,
            // so holding handles prevents PID reuse and ensures grandchildren are not orphaned first.
            let mut verified_mains: Vec<OwnedHandle> = Vec::new();
            let mut verified_children: Vec<OwnedHandle> = Vec::new();
            // A helper that cannot be ended (e.g. started as administrator) does not keep the account open;
            // if it still holds a file, Remove stops at the folder.
            let mut unclosable_main = false;

            for mut target in plan.targets {
                match inspect_target_identity(&mut target) {
                    InspectOutcome::Ready => {}
                    InspectOutcome::Exited | InspectOutcome::Changed => continue,
                    InspectOutcome::Unreadable => {
                        unclosable_main |= target.is_main;
                        continue;
                    }
                }
                match open_and_verify_for_terminate(&target, profile_dir, known_exe, self_pid) {
                    OpenTerminateOutcome::Verified(h) => {
                        if target.is_main {
                            verified_mains.push(h);
                        } else {
                            verified_children.push(h);
                        }
                    }
                    OpenTerminateOutcome::AlreadyExited | OpenTerminateOutcome::Changed => {}
                    OpenTerminateOutcome::Denied => {
                        unclosable_main |= target.is_main;
                    }
                }
            }

            // Terminate mains first, then descendants.
            for h in verified_mains.iter().chain(verified_children.iter()) {
                if !is_process_exited(h.0) {
                    // A refusal shows up below: the wait times out and the strict check decides.
                    unsafe { TerminateProcess(h.0, 1) };
                }
            }

            let mut all_handles = verified_mains;
            all_handles.extend(verified_children);

            if !all_handles.is_empty() && !wait_for_handles(&all_handles, deadline) {
                return Ok(!is_profile_running_strict(profile_dir, known_exe)?);
            }
            let terminated_any = !all_handles.is_empty();
            drop(all_handles);

            if unclosable_main {
                return Ok(false);
            }

            if Instant::now() >= deadline {
                // One final strict confirmation after the last wait.
                return Ok(!is_profile_running_strict(profile_dir, known_exe)?);
            }

            if terminated_any {
                stale_passes = 0;
            } else {
                stale_passes += 1;
                if stale_passes >= 3 {
                    return Ok(false);
                }
                let sleep_for = deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(50));
                if sleep_for.is_zero() {
                    return Ok(false);
                }
                std::thread::sleep(sleep_for);
            }
        }
    }

    pub fn close_profile(
        profile_dir: Option<&str>,
        known_exe: Option<&str>,
    ) -> Result<bool, ProcessQueryError> {
        close_profile_with_timeout(profile_dir, known_exe, DEFAULT_CLOSE_TIMEOUT)
    }

    /// Brings the process's main visible unowned window to the front, restoring it if minimised.
    /// Best effort: returns false when no window is found or Windows refuses foreground activation.
    pub fn bring_to_front(pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        let mut target = HashSet::new();
        target.insert(pid);
        let windows = collect_main_windows(&target);
        let Some(&hwnd) = windows.get(&pid) else {
            return false;
        };
        unsafe {
            if IsIconic(hwnd) != 0 {
                let _ = ShowWindowAsync(hwnd, SW_RESTORE);
            }
            let _ = AllowSetForegroundWindow(pid);
            SetForegroundWindow(hwnd) != 0
        }
    }
}

#[cfg(target_os = "windows")]
pub(super) use win::query_claude_raw_processes;
#[cfg(target_os = "windows")]
pub use win::{
    bring_to_front, close_profile, end_helpers, force_close_profile_pids, is_folder_in_use,
    is_pid_alive, is_profile_running_strict, profile_helpers, query_claude_processes,
    query_claude_processes_strict, query_claude_windows, query_claude_windows_strict,
    request_close_profile_pids,
};

#[cfg(not(target_os = "windows"))]
pub(super) fn query_claude_raw_processes(
    _known_exe: Option<&str>,
) -> Result<Vec<DesktopProcessInfo>, ProcessQueryError> {
    Err(ProcessQueryError::UnsupportedPlatform)
}

#[cfg(not(target_os = "windows"))]
pub fn query_claude_processes(
    _known_exe: Option<&str>,
) -> Result<Vec<ClaudeProcess>, ProcessQueryError> {
    Err(ProcessQueryError::UnsupportedPlatform)
}

#[cfg(not(target_os = "windows"))]
pub fn query_claude_windows(
    _known_exe: Option<&str>,
) -> Result<Vec<ClaudeProcess>, ProcessQueryError> {
    Err(ProcessQueryError::UnsupportedPlatform)
}

#[cfg(not(target_os = "windows"))]
pub fn query_claude_processes_strict(
    _known_exe: Option<&str>,
) -> Result<Vec<ClaudeProcess>, ProcessQueryError> {
    Err(ProcessQueryError::UnsupportedPlatform)
}

#[cfg(not(target_os = "windows"))]
pub fn query_claude_windows_strict(
    _known_exe: Option<&str>,
) -> Result<Vec<ClaudeProcess>, ProcessQueryError> {
    Err(ProcessQueryError::UnsupportedPlatform)
}

#[cfg(not(target_os = "windows"))]
pub fn is_pid_alive(_pid: u32) -> bool {
    false
}

#[cfg(not(target_os = "windows"))]
pub fn request_close_profile_pids(
    _profile_dir: Option<&str>,
    _known_exe: Option<&str>,
    _pids: &[u32],
) {
}

#[cfg(not(target_os = "windows"))]
pub fn profile_helpers(
    _profile_dir: Option<&str>,
    _known_exe: Option<&str>,
    _pids: &[u32],
) -> Vec<SelectedProcess> {
    Vec::new()
}

#[cfg(not(target_os = "windows"))]
pub fn end_helpers(
    _helpers: &[SelectedProcess],
    _profile_dir: Option<&str>,
    _known_exe: Option<&str>,
    _grace: Duration,
) -> usize {
    0
}

#[cfg(not(target_os = "windows"))]
pub fn force_close_profile_pids(
    _profile_dir: Option<&str>,
    _known_exe: Option<&str>,
    _only_main_pids: Option<&[u32]>,
) -> Result<(), ProcessQueryError> {
    Err(ProcessQueryError::UnsupportedPlatform)
}

#[cfg(not(target_os = "windows"))]
pub fn is_profile_running_strict(
    _profile_dir: Option<&str>,
    _known_exe: Option<&str>,
) -> Result<bool, ProcessQueryError> {
    Err(ProcessQueryError::UnsupportedPlatform)
}

#[cfg(not(target_os = "windows"))]
pub fn is_folder_in_use(
    _dirs: &[&str],
    _known_exe: Option<&str>,
) -> Result<bool, ProcessQueryError> {
    Err(ProcessQueryError::UnsupportedPlatform)
}

#[cfg(not(target_os = "windows"))]
pub fn close_profile(
    _profile_dir: Option<&str>,
    _known_exe: Option<&str>,
) -> Result<bool, ProcessQueryError> {
    Err(ProcessQueryError::UnsupportedPlatform)
}

#[cfg(not(target_os = "windows"))]
pub fn bring_to_front(_pid: u32) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::fs;
    use std::path::PathBuf;

    const APP: &str =
        r"C:\Program Files\WindowsApps\Claude_3.6556.2.0_x64__pzs8sxrjxfjjc\app\Claude.exe";
    const CLI: &str = r"C:\Users\alex\AppData\Local\Claude-Data\x\claude-code\2.1.0\claude.exe";
    const WORK: &str = r"C:\Users\alex\ClaudeProfiles\work";
    const WORK2: &str = r"C:\Users\alex\ClaudeProfiles\work2";
    const HOME: &str = r"C:\Users\alex\ClaudeProfiles\home";

    fn raw(pid: u32, exe: Option<&str>, cmd: Option<&str>, has_window: Option<bool>) -> RawProcess {
        RawProcess {
            pid,
            exe: exe.map(str::to_string),
            command_line: cmd.map(str::to_string),
            has_window,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn node(
        pid: u32,
        parent_pid: u32,
        session_id: u32,
        created_at: u64,
        image_name: &str,
        exe: Option<&str>,
        cmd: Option<&str>,
    ) -> ProcessNode {
        ProcessNode {
            pid,
            parent_pid,
            session_id,
            created_at,
            image_name: image_name.to_string(),
            exe: exe.map(str::to_string),
            command_line: cmd.map(str::to_string),
            unreadable_candidate: false,
            has_window: false,
        }
    }

    const ANTIGRAVITY: &str = r"C:\Users\alex\AppData\Local\Programs\antigravity\Antigravity.exe";
    const LAB: &str = r"C:\Users\alex\AntigravityProfiles\lab\data";

    #[test]
    fn a_project_folder_with_the_name_of_a_script_is_not_a_helper() {
        let folder = std::env::temp_dir().join(format!("launcher-{}-three.js", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let args = [
            ANTIGRAVITY.to_string(),
            folder.to_string_lossy().to_string(),
        ];
        assert!(!is_helper(&args, Some(ANTIGRAVITY)));
        std::fs::remove_dir(&folder).unwrap();
        assert!(is_helper(&args, Some(ANTIGRAVITY)));
    }

    /// Claude's Main and Antigravity's first account both run with no flags: each app sees only its own.
    #[test]
    fn claude_and_antigravity_never_see_each_other() {
        let lab_cmd = format!("\"{ANTIGRAVITY}\" --user-data-dir=\"{LAB}\"");
        let with_folder = format!("\"{ANTIGRAVITY}\" \"my project\"");
        let with_file = format!("\"{ANTIGRAVITY}\" --reuse-window notes.md");
        let processes = [
            raw(1, Some(APP), Some(APP), None),
            raw(2, Some(ANTIGRAVITY), Some(ANTIGRAVITY), None),
            raw(3, Some(ANTIGRAVITY), Some(&lab_cmd), None),
            // An agent's server runs on the app's own exe, with no profile flag.
            raw(
                4,
                Some(ANTIGRAVITY),
                Some(&format!(
                    "\"{ANTIGRAVITY}\" --no-warnings C:\\mcp\\server.js"
                )),
                None,
            ),
            raw(
                5,
                Some(ANTIGRAVITY),
                Some(&format!("\"{ANTIGRAVITY}\" antigravity://open")),
                None,
            ),
            // Opened with a project or a file: an account, not a helper.
            raw(6, Some(ANTIGRAVITY), Some(&with_folder), None),
            raw(7, Some(ANTIGRAVITY), Some(&with_file), None),
        ];
        let pids = |known: &str| -> Vec<(u32, Option<String>)> {
            classify_claude_processes(&processes, Some(known))
                .unwrap()
                .into_iter()
                .map(|p| (p.pid, p.profile_dir))
                .collect()
        };
        assert_eq!(pids(APP), [(1, None)]);
        assert_eq!(
            pids(ANTIGRAVITY),
            [
                (2, None),
                (3, Some(LAB.to_string())),
                (5, None),
                (6, None),
                (7, None)
            ]
        );
    }

    #[test]
    fn closing_antigravity_ends_its_helpers_and_leaves_claude_open() {
        let lab_cmd = format!("\"{ANTIGRAVITY}\" --user-data-dir=\"{LAB}\"");
        let script = format!("\"{ANTIGRAVITY}\" C:\\mcp\\server.js");
        let name = "Antigravity.exe";
        let nodes = [
            node(10, 1, 1, 100, "Claude.exe", Some(APP), Some(APP)),
            node(20, 1, 1, 100, name, Some(ANTIGRAVITY), Some(ANTIGRAVITY)),
            node(30, 1, 1, 100, name, Some(ANTIGRAVITY), Some(&lab_cmd)),
            node(31, 30, 1, 110, "language_server.exe", None, None),
            node(32, 31, 1, 120, name, Some(ANTIGRAVITY), Some(&script)),
        ];
        let closed = |dir: Option<&str>| -> Vec<u32> {
            select_processes_to_close(&nodes, dir, Some(ANTIGRAVITY), 999, 1)
                .unwrap()
                .targets
                .iter()
                .map(|t| t.pid)
                .collect()
        };
        assert_eq!(closed(None), [20]);
        assert_eq!(closed(Some(LAB)), [30, 31, 32]);
    }

    #[test]
    fn split_args_handles_quotes_spaces_and_empty() {
        assert_eq!(
            split_args(&format!(
                "\"{APP}\" \"--user-data-dir=C:\\Users\\a b\\ClaudeProfiles\\college\" --flag"
            )),
            vec![
                APP.to_string(),
                r"--user-data-dir=C:\Users\a b\ClaudeProfiles\college".to_string(),
                "--flag".to_string(),
            ]
        );
        assert_eq!(split_args(""), Vec::<String>::new());
        assert_eq!(split_args("   "), Vec::<String>::new());
    }

    #[test]
    fn classify_keeps_only_desktop_main_processes_and_reads_user_data_dir() {
        let sample = vec![
            raw(100, Some(APP), Some(&format!("\"{APP}\"")), None),
            raw(
                101,
                Some(APP),
                Some(&format!("\"{APP}\" --type=renderer --user-data-dir=C:\\x")),
                None,
            ),
            raw(
                200,
                Some(APP),
                Some(&format!("\"{APP}\" --user-data-dir={WORK}")),
                None,
            ),
            raw(
                201,
                Some(APP),
                Some(&format!(
                    "\"{APP}\" \"--user-data-dir=C:\\Users\\a b\\ClaudeProfiles\\college\""
                )),
                None,
            ),
            raw(
                300,
                Some(CLI),
                Some(&format!(
                    "\"{CLI}\" --user-data-dir=C:\\Users\\alex\\ClaudeProfiles\\other"
                )),
                None,
            ),
            raw(301, Some(CLI), Some("claude"), None),
            raw(400, None, None, None),
        ];

        let procs = classify_claude_processes(&sample, None).expect("valid sample");
        assert_eq!(
            procs,
            vec![
                ClaudeProcess {
                    pid: 100,
                    profile_dir: None,
                    has_window: None,
                },
                ClaudeProcess {
                    pid: 200,
                    profile_dir: Some(WORK.to_string()),
                    has_window: None,
                },
                ClaudeProcess {
                    pid: 201,
                    profile_dir: Some(r"C:\Users\a b\ClaudeProfiles\college".to_string()),
                    has_window: None,
                },
            ]
        );
        assert_eq!(pids_for_profile(&procs, None), vec![100]);
        assert_eq!(
            pids_for_profile(&procs, Some("c:/users/ALEX/claudeprofiles/work/")),
            vec![200]
        );
        assert_eq!(pids_for_profile(&procs, Some(WORK2)), Vec::<u32>::new());
    }

    #[test]
    fn classify_rejects_unreadable_or_empty_command_line_on_desktop_process_instead_of_main() {
        for bad_cmd in [None, Some(""), Some("   ")] {
            let list = vec![raw(555, Some(APP), bad_cmd, None)];
            let res = classify_claude_processes(&list, None);
            assert!(
                matches!(
                    res,
                    Err(ProcessQueryError::UnreadableCommandLine { pid: 555 })
                ),
                "unreadable command line {bad_cmd:?} must error, never fall back to Main"
            );
        }

        // Non-desktop processes with unreadable command line are ignored (not Claude Desktop).
        let cli_only = vec![raw(301, Some(CLI), None, None)];
        assert_eq!(
            classify_claude_processes(&cli_only, None).expect("cli ignored"),
            Vec::new()
        );
    }

    #[test]
    fn guard_6_matches_known_exe_and_fallback_never_cli() {
        let moved = r"C:\Program Files\WindowsApps\Claude_5.1.0.0_x64__pzs8sxrjxfjjc\bin\claude-desktop.exe";
        let usual =
            r"C:\Program Files\WindowsApps\Claude_5.1.0.0_x64__pzs8sxrjxfjjc\app\Claude.exe";
        let list = vec![
            raw(1, Some(moved), Some(&format!("\"{moved}\"")), None),
            raw(
                2,
                Some(usual),
                Some(&format!("\"{usual}\" --user-data-dir=C:\\p\\work")),
                None,
            ),
            raw(3, Some(CLI), Some("claude"), None),
        ];

        let without_known = classify_claude_processes(&list, None).expect("ok");
        assert_eq!(
            without_known.iter().map(|p| p.pid).collect::<Vec<_>>(),
            vec![2]
        );

        let with_known = classify_claude_processes(&list, Some(&moved.to_uppercase())).expect("ok");
        assert_eq!(
            with_known.iter().map(|p| p.pid).collect::<Vec<_>>(),
            vec![1, 2]
        );
    }

    #[test]
    fn an_account_is_hidden_only_while_none_of_its_processes_has_a_window() {
        let accounts = [
            test_account("main", None),
            test_account("work", Some(WORK)),
            test_account("home", Some(HOME)),
        ];
        let process = |pid, dir: Option<&str>, window| ClaudeProcess {
            pid,
            profile_dir: dir.map(str::to_string),
            has_window: Some(window),
        };
        let processes = [
            process(1, None, false),
            process(2, Some(WORK), false),
            process(3, Some(WORK), true),
        ];
        assert_eq!(hidden_account_ids(&accounts, &processes), vec!["main"]);
        assert!(hidden_account_ids(&accounts, &[]).is_empty());
    }

    fn test_account(id: &str, dir: Option<&str>) -> Account {
        Account {
            id: id.to_string(),
            label: None,
            email: None,
            real_name: None,
            photo: None,
            profile_dir: dir.map(str::to_string),
            signed_in: None,
            color: None,
            last_opened: None,
        }
    }

    #[test]
    fn running_account_ids_matches_case_insensitively_and_ignores_trailing_slash() {
        let accounts = vec![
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
            },
            Account {
                id: "work".to_string(),
                label: Some("Work".to_string()),
                email: None,
                real_name: None,
                photo: None,
                profile_dir: Some(WORK.to_string()),
                signed_in: None,
                color: None,
                last_opened: None,
            },
            Account {
                id: "home".to_string(),
                label: Some("Home".to_string()),
                email: None,
                real_name: None,
                photo: None,
                profile_dir: Some(HOME.to_string()),
                signed_in: None,
                color: None,
                last_opened: None,
            },
        ];

        let work_proc = vec![ClaudeProcess {
            pid: 1,
            profile_dir: Some("c:/users/ALEX/ClaudeProfiles/Work/".to_string()),
            has_window: None,
        }];
        assert_eq!(running_account_ids(&accounts, &work_proc), vec!["work"]);

        let main_proc = vec![ClaudeProcess {
            pid: 1,
            profile_dir: None,
            has_window: None,
        }];
        assert_eq!(running_account_ids(&accounts, &main_proc), vec!["main"]);
        assert!(running_account_ids(&accounts, &[]).is_empty());
    }

    #[test]
    fn window_pid_returns_only_process_with_visible_window() {
        let list = classify_claude_processes(
            &[
                raw(100, Some(APP), Some(&format!("\"{APP}\"")), Some(false)),
                raw(
                    101,
                    Some(APP),
                    Some(&format!("\"{APP}\" --type=gpu-process")),
                    Some(true),
                ),
                raw(
                    200,
                    Some(APP),
                    Some(&format!("\"{APP}\" --user-data-dir=C:\\P\\work")),
                    Some(true),
                ),
                raw(
                    201,
                    Some(APP),
                    Some(&format!("\"{APP}\" --user-data-dir=C:\\P\\home")),
                    Some(false),
                ),
            ],
            None,
        )
        .expect("ok");

        assert_eq!(window_pid(&list, None), None);
        assert_eq!(window_pid(&list, Some(r"c:\p\WORK\")), Some(200));
        assert_eq!(window_pid(&list, Some(r"C:\P\home")), None);

        let plain = vec![ClaudeProcess {
            pid: 200,
            profile_dir: Some(r"C:\P\work".to_string()),
            has_window: None,
        }];
        assert_eq!(window_pid(&plain, Some(r"C:\P\work")), None);
    }

    #[test]
    fn select_close_picks_main_first_then_children_and_grandchildren_for_exact_profile() {
        let procs = vec![
            // Main (default profile) + its child
            node(
                100,
                10,
                1,
                1000,
                "Claude.exe",
                Some(APP),
                Some(&format!("\"{APP}\"")),
            ),
            node(
                101,
                100,
                1,
                1010,
                "Claude.exe",
                Some(APP),
                Some(&format!(
                    "\"{APP}\" --type=renderer --user-data-dir=C:\\Data\\Main"
                )),
            ),
            // Work profile + child + non-Claude MCP grandchild
            node(
                200,
                10,
                1,
                2000,
                "Claude.exe",
                Some(APP),
                Some(&format!("\"{APP}\" --user-data-dir={WORK}")),
            ),
            node(
                201,
                200,
                1,
                2000, // same clock tick as parent is valid
                "Claude.exe",
                Some(APP),
                Some(&format!("\"{APP}\" --type=renderer --user-data-dir={WORK}")),
            ),
            node(202, 201, 1, 2050, "fake-mcp-server.exe", None, None),
            // Work2 profile (similar prefix must NEVER match Work!)
            node(
                300,
                10,
                1,
                3000,
                "Claude.exe",
                Some(APP),
                Some(&format!("\"{APP}\" --user-data-dir={WORK2}")),
            ),
            node(
                301,
                300,
                1,
                3010,
                "Claude.exe",
                Some(APP),
                Some(&format!(
                    "\"{APP}\" --type=renderer --user-data-dir={WORK2}"
                )),
            ),
            // Launcher itself
            node(900, 50, 1, 4000, "multi-account-launcher.exe", None, None),
        ];

        // Closing Work hits only 200 -> 201 -> 202 (never Main 100 or Work2 300).
        let plan = select_processes_to_close(
            &procs,
            Some("c:/users/ALEX/claudeprofiles/work/"),
            None,
            900,
            1,
        )
        .expect("plan ok");
        assert!(plan.profile_running);
        assert_eq!(
            plan.targets
                .iter()
                .map(|t| (t.pid, t.is_main))
                .collect::<Vec<_>>(),
            vec![(200, true), (201, false), (202, false)]
        );

        // Closing Main hits only 100 -> 101 (extra accounts stay untouched).
        let main_plan = select_processes_to_close(&procs, None, None, 900, 1).expect("main plan");
        assert!(main_plan.profile_running);
        assert_eq!(
            main_plan
                .targets
                .iter()
                .map(|t| (t.pid, t.is_main))
                .collect::<Vec<_>>(),
            vec![(100, true), (101, false)]
        );

        // Profile not running returns profile_running = false and empty targets.
        let idle = select_processes_to_close(&procs, Some(HOME), None, 900, 1).expect("idle plan");
        assert!(!idle.profile_running);
        assert!(idle.targets.is_empty());
    }

    #[test]
    fn select_close_rejects_child_older_than_parent_due_to_pid_reuse() {
        let procs = vec![
            // Real Claude main born at t=5000, reusing PID 200 from an earlier exited process.
            node(
                200,
                10,
                1,
                5000,
                "Claude.exe",
                Some(APP),
                Some(&format!("\"{APP}\" --user-data-dir={WORK}")),
            ),
            // Unrelated older process whose parent_pid happened to be 200 (born at t=1000 < 5000!).
            node(201, 200, 1, 1000, "unrelated-app.exe", None, None),
            // Child of that unrelated older process must also be excluded.
            node(202, 201, 1, 6000, "unrelated-child.exe", None, None),
            // Genuine child born after 200 (t=5100 >= 5000).
            node(
                203,
                200,
                1,
                5100,
                "Claude.exe",
                Some(APP),
                Some(&format!("\"{APP}\" --type=renderer --user-data-dir={WORK}")),
            ),
            node(900, 50, 1, 7000, "multi-account-launcher.exe", None, None),
        ];

        let plan = select_processes_to_close(&procs, Some(WORK), None, 900, 1).expect("ok");
        assert_eq!(
            plan.targets.iter().map(|t| t.pid).collect::<Vec<_>>(),
            vec![200, 203],
            "older child (PID reuse) and its subtree must never be selected"
        );
    }

    #[test]
    fn select_close_never_includes_launcher_or_its_ancestors() {
        // Case 1: Launcher (900) was started from a shell (850) inside Claude(Work) (200).
        // Closing Work must NOT select 200, 850 or 900, while still reporting profile_running = true.
        let launched_from_claude = vec![
            node(
                200,
                10,
                1,
                1000,
                "Claude.exe",
                Some(APP),
                Some(&format!("\"{APP}\" --user-data-dir={WORK}")),
            ),
            node(
                201,
                200,
                1,
                1100,
                "Claude.exe",
                Some(APP),
                Some(&format!("\"{APP}\" --type=renderer --user-data-dir={WORK}")),
            ),
            node(850, 200, 1, 1200, "powershell.exe", None, None),
            node(900, 850, 1, 1300, "multi-account-launcher.exe", None, None),
        ];

        let plan =
            select_processes_to_close(&launched_from_claude, Some(WORK), None, 900, 1).expect("ok");
        assert!(plan.profile_running);
        assert!(
            plan.targets.is_empty(),
            "Claude main that is an ancestor of the launcher must never be selected: {:?}",
            plan.targets
        );

        // Case 2: Launcher (900) was started directly from a child (201) of a non-ancestor work2?
        // Even if launcher is directly a child of a non-main descendant, neither 900 nor its ancestors enter.
        let direct_child_launcher = vec![
            node(
                200,
                10,
                1,
                1000,
                "Claude.exe",
                Some(APP),
                Some(&format!("\"{APP}\" --user-data-dir={WORK}")),
            ),
            node(
                205,
                10,
                1,
                1050,
                "Claude.exe",
                Some(APP),
                Some(&format!("\"{APP}\" --user-data-dir={WORK}")),
            ),
            node(900, 200, 1, 1300, "multi-account-launcher.exe", None, None),
        ];
        let plan2 = select_processes_to_close(&direct_child_launcher, Some(WORK), None, 900, 1)
            .expect("ok");
        assert_eq!(
            plan2.targets.iter().map(|t| t.pid).collect::<Vec<_>>(),
            vec![205],
            "only the non-ancestor main 205 may be selected; 200 and 900 stay protected"
        );
    }

    #[test]
    fn select_close_never_crosses_into_another_profile_main_or_its_children() {
        // Suppose Work (200) spawned Home's main Claude (300), which has its own renderer (301) and MCP (302).
        // Closing Work must stop before 300 and never touch 300, 301 or 302.
        let procs = vec![
            node(
                200,
                10,
                1,
                1000,
                "Claude.exe",
                Some(APP),
                Some(&format!("\"{APP}\" --user-data-dir={WORK}")),
            ),
            node(
                201,
                200,
                1,
                1010,
                "Claude.exe",
                Some(APP),
                Some(&format!("\"{APP}\" --type=renderer --user-data-dir={WORK}")),
            ),
            node(
                300,
                200,
                1,
                1100,
                "Claude.exe",
                Some(APP),
                Some(&format!("\"{APP}\" --user-data-dir={HOME}")),
            ),
            node(
                301,
                300,
                1,
                1110,
                "Claude.exe",
                Some(APP),
                Some(&format!("\"{APP}\" --type=renderer --user-data-dir={HOME}")),
            ),
            node(302, 301, 1, 1120, "fake-mcp-server.exe", None, None),
            node(900, 50, 1, 2000, "multi-account-launcher.exe", None, None),
        ];

        let plan = select_processes_to_close(&procs, Some(WORK), None, 900, 1).expect("ok");
        assert_eq!(
            plan.targets.iter().map(|t| t.pid).collect::<Vec<_>>(),
            vec![200, 201],
            "another profile's main and its entire subtree must never be selected"
        );
    }

    #[test]
    fn select_close_leaves_windowed_programs_opened_from_claude_alone() {
        let work = format!("\"{APP}\" --user-data-dir={WORK}");
        let windowed = |n: ProcessNode| ProcessNode {
            has_window: true,
            ..n
        };
        let procs = vec![
            windowed(node(200, 10, 1, 1000, "Claude.exe", Some(APP), Some(&work))),
            // A second window process of Claude itself is still Claude.
            windowed(node(
                201,
                200,
                1,
                1010,
                "Claude.exe",
                Some(APP),
                Some(&format!("{work} --type=renderer")),
            )),
            // Browser started by a clicked link: it and its own children stay.
            windowed(node(210, 200, 1, 1100, "chrome.exe", None, None)),
            node(211, 210, 1, 1110, "chrome.exe", None, None),
            // MCP server without a window: closed with the account.
            node(220, 200, 1, 1200, "node.exe", None, None),
            node(900, 50, 1, 2000, "multi-account-launcher.exe", None, None),
        ];
        let plan = select_processes_to_close(&procs, Some(WORK), None, 900, 1).expect("ok");
        assert_eq!(
            plan.targets.iter().map(|t| t.pid).collect::<Vec<_>>(),
            vec![200, 201, 220]
        );
    }

    #[test]
    fn select_close_errors_on_unreadable_claude_in_same_session_but_ignores_other_sessions() {
        // Unreadable claude.exe in ANOTHER Windows session (session 2 != our session 1) must be ignored.
        let other_session_unreadable = ProcessNode {
            pid: 777,
            parent_pid: 4,
            session_id: 2,
            created_at: 500,
            image_name: "Claude.exe".to_string(),
            exe: None,
            command_line: None,
            unreadable_candidate: true,
            has_window: false,
        };
        let work_main = node(
            200,
            10,
            1,
            1000,
            "Claude.exe",
            Some(APP),
            Some(&format!("\"{APP}\" --user-data-dir={WORK}")),
        );
        let launcher = node(900, 50, 1, 2000, "multi-account-launcher.exe", None, None);

        let ok_plan = select_processes_to_close(
            &[
                other_session_unreadable.clone(),
                work_main.clone(),
                launcher.clone(),
            ],
            Some(WORK),
            None,
            900,
            1,
        )
        .expect("other session unreadable claude must not block");
        assert_eq!(
            ok_plan.targets.iter().map(|t| t.pid).collect::<Vec<_>>(),
            vec![200]
        );

        // Unreadable claude.exe in OUR OWN session (session 1) MUST error (never report "closed").
        let same_session_unreadable = ProcessNode {
            session_id: 1,
            ..other_session_unreadable
        };
        let err = select_processes_to_close(
            &[same_session_unreadable, launcher],
            Some(WORK),
            None,
            900,
            1,
        );
        assert!(
            matches!(err, Err(ProcessQueryError::UnreadableProcess { pid: 777 })),
            "unreadable claude.exe in our session must return error, got {err:?}"
        );
    }

    #[test]
    fn matches_verified_target_rejects_any_changed_field_or_wrong_profile() {
        let cmd = format!("\"{APP}\" --user-data-dir={WORK}");
        let target = SelectedProcess {
            pid: 200,
            parent_pid: 10,
            created_at: 1000,
            image_name: "Claude.exe".to_string(),
            exe: Some(APP.to_string()),
            command_line: Some(cmd.clone()),
            is_main: true,
        };
        let live = LiveProcessIdentity {
            pid: 200,
            parent_pid: 10,
            created_at: 1000,
            exe: APP.to_string(),
            command_line: cmd.clone(),
        };

        assert!(matches_verified_target(
            &target,
            &live,
            Some(WORK),
            None,
            900
        ));
        // Self PID refused
        assert!(!matches_verified_target(
            &target,
            &live,
            Some(WORK),
            None,
            200
        ));
        // Creation time changed (PID reused)
        assert!(!matches_verified_target(
            &target,
            &LiveProcessIdentity {
                created_at: 1001,
                ..live.clone()
            },
            Some(WORK),
            None,
            900
        ));
        // Parent PID changed
        assert!(!matches_verified_target(
            &target,
            &LiveProcessIdentity {
                parent_pid: 11,
                ..live.clone()
            },
            Some(WORK),
            None,
            900
        ));
        // Exe path changed
        assert!(!matches_verified_target(
            &target,
            &LiveProcessIdentity {
                exe: CLI.to_string(),
                ..live.clone()
            },
            Some(WORK),
            None,
            900
        ));
        // Command line changed
        assert!(!matches_verified_target(
            &target,
            &LiveProcessIdentity {
                command_line: format!("\"{APP}\" --user-data-dir={WORK2}"),
                ..live.clone()
            },
            Some(WORK),
            None,
            900
        ));
        // Target expected profile does not match requested profile
        assert!(!matches_verified_target(
            &target,
            &live,
            Some(WORK2),
            None,
            900
        ));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn nt_system_process_snapshot_matches_current_process_metadata() {
        use windows_sys::Win32::System::Threading::GetCurrentProcess;

        let my_pid = std::process::id();
        let my_session = win::current_session_id().expect("current session id");
        let my_created =
            win::query_creation_time(unsafe { GetCurrentProcess() }).expect("current create time");
        let my_parent =
            win::query_parent_pid(unsafe { GetCurrentProcess() }).expect("current parent pid");
        let my_exe_name = std::env::current_exe()
            .expect("current exe")
            .file_name()
            .expect("file name")
            .to_string_lossy()
            .into_owned();

        let entries = win::query_system_processes().expect("NtQuerySystemInformation ok");
        let me = entries
            .iter()
            .find(|e| e.pid == my_pid)
            .expect("current process must appear in NtQuerySystemInformation snapshot");

        assert_eq!(me.session_id, my_session);
        assert_eq!(me.created_at, my_created);
        assert_eq!(me.parent_pid, my_parent);
        assert!(
            me.image_name.eq_ignore_ascii_case(&my_exe_name),
            "expected image_name={my_exe_name}, got {}",
            me.image_name
        );
    }

    #[test]
    fn stored_claude_version_fixtures_classify_processes() {
        let fixtures_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("test")
            .join("fixtures");
        let mut dirs: Vec<PathBuf> = fs::read_dir(&fixtures_root)
            .expect("test/fixtures should exist")
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                p.is_dir()
                    && p.file_name()
                        .and_then(|s| s.to_str())
                        .is_some_and(|n| n.starts_with("claude-"))
            })
            .collect();
        dirs.sort();
        assert!(!dirs.is_empty());

        for dir in dirs {
            let text =
                fs::read_to_string(dir.join("processes.json")).expect("read processes fixture");
            let items: Vec<Value> = serde_json::from_str(&text).expect("parse processes fixture");
            let raws: Vec<RawProcess> = items
                .iter()
                .map(|item| RawProcess {
                    pid: item["ProcessId"].as_u64().expect("ProcessId") as u32,
                    exe: item["ExecutablePath"].as_str().map(str::to_string),
                    command_line: item["CommandLine"].as_str().map(str::to_string),
                    has_window: None,
                })
                .collect();

            let mains = classify_claude_processes(&raws, None).expect("classify fixture");
            assert!(
                mains.iter().any(|p| p.profile_dir.is_none()),
                "main Claude must be detected in {:?}",
                dir.file_name()
            );
            assert_eq!(mains.len(), 1, "only the main process (not --type= or CLI)");

            let infos: Vec<DesktopProcessInfo> = items
                .iter()
                .filter_map(|item| {
                    Some(DesktopProcessInfo {
                        pid: item["ProcessId"].as_u64()? as u32,
                        parent_pid: item["ParentProcessId"].as_u64().map(|v| v as u32),
                        exe: item["ExecutablePath"].as_str()?.to_string(),
                        command_line: item["CommandLine"].as_str()?.to_string(),
                    })
                })
                .collect();
            let slot = default_profile_from_processes(&infos, None)
                .expect("default profile from fixture processes");
            assert!(
                slot.to_ascii_lowercase().contains(r"claude-data\claude_"),
                "unexpected slot in fixture {:?}: {slot}",
                dir.file_name()
            );
        }
    }

    #[test]
    fn a_program_counts_as_inside_a_folder_by_whole_names_and_through_links() {
        let exe = r"C:\Users\Alex\ClaudeProfiles\Work\claude-code\claude.exe";
        assert!(is_inside_any(exe, &[HOME, WORK]));
        assert!(is_inside_any(exe, &[&format!(r"{WORK}\")]));
        assert!(!is_inside_any(
            exe,
            &[r"C:\Users\alex\ClaudeProfiles\wor", WORK2]
        ));
        assert!(!is_inside_any(APP, &[WORK]));
        assert!(!is_inside_any(exe, &[]));

        let root = std::env::temp_dir().join(format!("launcher-inside-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let real = root.join("real");
        fs::create_dir_all(&real).expect("create folder");
        fs::write(real.join("tool.exe"), "x").expect("write file");
        let link = root.join("link");
        let made = std::process::Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&link)
            .arg(&real)
            .output()
            .expect("mklink");
        assert!(made.status.success());
        let tool = real.join("tool.exe");
        assert!(is_inside_any(
            &tool.to_string_lossy(),
            &[&link.to_string_lossy()]
        ));
        let _ = fs::remove_dir(&link);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn this_test_program_is_found_running_from_its_own_folder() {
        let exe = std::env::current_exe().expect("current exe");
        let dir = exe.parent().expect("folder").to_string_lossy().into_owned();
        assert!(matches!(is_folder_in_use(&[&dir], None), Ok(true)));
        assert!(matches!(is_folder_in_use(&[WORK], None), Ok(false)));
    }

    #[test]
    fn helpers_are_what_claude_started_but_never_a_claude_code_session() {
        let main = format!("\"{APP}\"");
        let child = format!("\"{APP}\" --type=renderer");
        let procs = vec![
            node(100, 10, 1, 1000, "Claude.exe", Some(APP), Some(&main)),
            node(101, 100, 1, 1010, "Claude.exe", Some(APP), Some(&child)),
            node(102, 101, 1, 1020, "node.exe", None, None),
            node(103, 102, 1, 1030, "python.exe", None, None),
            node(110, 100, 1, 1040, "claude.exe", Some(CLI), Some(CLI)),
            node(111, 110, 1, 1050, "node.exe", None, None),
            node(900, 50, 1, 3000, "multi-account-launcher.exe", None, None),
        ];
        let plan =
            select_processes_to_close_matching(&procs, None, None, 900, 1, Some(&[100])).unwrap();
        let pids: Vec<u32> = helpers_in(plan, None).iter().map(|h| h.pid).collect();
        assert_eq!(pids, vec![101, 102, 103]);
    }

    #[test]
    fn a_browser_that_got_its_window_keeps_its_tabs() {
        let process = |pid, parent_pid| SelectedProcess {
            pid,
            parent_pid,
            created_at: 1,
            image_name: "browser.exe".to_string(),
            exe: None,
            command_line: None,
            is_main: false,
        };
        let all = [process(2, 1), process(3, 2), process(4, 3), process(5, 1)];
        let spared = with_a_window(&all, HashSet::from([2, 99]));
        assert_eq!(spared, HashSet::from([2, 3, 4, 99]));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn a_helper_that_stays_is_ended_and_one_that_is_not_the_same_is_left_alone() {
        let mut child = std::process::Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("a program that stays");
        let entries = win::query_system_processes().expect("the list");
        let found = entries
            .iter()
            .find(|n| n.pid == child.id())
            .expect("in the list");
        let mut helper = SelectedProcess {
            pid: found.pid,
            parent_pid: found.parent_pid,
            created_at: found.created_at,
            image_name: "PING.EXE".to_string(),
            exe: None,
            command_line: None,
            is_main: false,
        };
        assert!(matches!(
            win::inspect_target_identity(&mut helper),
            win::InspectOutcome::Ready
        ));
        let other = SelectedProcess {
            created_at: helper.created_at + 1,
            ..helper.clone()
        };
        let grace = std::time::Duration::from_millis(50);
        assert_eq!(end_helpers(&[other], None, None, grace), 0);
        assert!(child.try_wait().unwrap().is_none(), "still running");
        assert_eq!(end_helpers(&[helper.clone()], None, None, grace), 1);
        child.wait().unwrap();
        assert_eq!(end_helpers(&[helper], None, None, grace), 0);
    }

    #[test]
    fn select_close_matching_never_touches_a_reopened_main_process_or_its_children() {
        let procs = vec![
            node(
                100,
                10,
                1,
                1000,
                "Claude.exe",
                Some(APP),
                Some(&format!("\"{APP}\"")),
            ),
            node(
                101,
                100,
                1,
                1010,
                "Claude.exe",
                Some(APP),
                Some(&format!("\"{APP}\" --type=renderer")),
            ),
            // Newly reopened Main Claude and its child: not in allowed PIDs.
            node(
                199,
                10,
                1,
                2000,
                "Claude.exe",
                Some(APP),
                Some(&format!("\"{APP}\"")),
            ),
            node(
                200,
                199,
                1,
                2010,
                "Claude.exe",
                Some(APP),
                Some(&format!("\"{APP}\" --type=renderer")),
            ),
            node(900, 50, 1, 3000, "multi-account-launcher.exe", None, None),
        ];

        let plan =
            select_processes_to_close_matching(&procs, None, None, 900, 1, Some(&[100])).unwrap();
        assert!(plan.profile_running);
        assert_eq!(
            plan.targets.iter().map(|t| t.pid).collect::<Vec<_>>(),
            vec![100, 101],
            "reopened Main (199) and its child (200) must never be selected"
        );
    }
}
