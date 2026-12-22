// Running Claude Desktop processes and main windows via the Windows API (no PowerShell).
// Deliberate safety rule: a confirmed Claude Desktop process whose command line cannot be read
// returns an error instead of falling back to Main (no --user-data-dir).
use std::collections::HashSet;
use std::fmt;
use std::io;

use crate::api::Account;
use crate::claude::{is_desktop_exe, same_path};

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

#[derive(Debug)]
pub enum ProcessQueryError {
    #[cfg(target_os = "windows")]
    Snapshot(io::Error),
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
        if args.iter().any(|a| a.starts_with("--type=")) {
            continue;
        }
        let profile_dir = args
            .iter()
            .find_map(|a| a.strip_prefix("--user-data-dir="))
            .filter(|v| !v.is_empty())
            .map(str::to_string);
        result.push(ClaudeProcess {
            pid: proc.pid,
            profile_dir,
            has_window: proc.has_window,
        });
    }
    Ok(result)
}

fn same_profile(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => same_path(x) == same_path(y),
        _ => false,
    }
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

#[cfg(target_os = "windows")]
mod win {
    use std::collections::{HashMap, HashSet};
    use std::ffi::c_void;
    use std::io;
    use std::mem::size_of;

    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_PARAMETER, HANDLE,
        HWND, INVALID_HANDLE_VALUE, LPARAM, STILL_ACTIVE, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, EnumWindows, GetWindow, GetWindowThreadProcessId, IsIconic,
        IsWindowVisible, SetForegroundWindow, ShowWindowAsync, GW_OWNER, SW_RESTORE,
    };

    use super::{classify_claude_processes, ClaudeProcess, ProcessQueryError, RawProcess};
    use crate::claude::is_desktop_exe;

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

    #[link(name = "ntdll")]
    extern "system" {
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

    fn wide_nul_to_string(buf: &[u16]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len])
    }

    fn exe_file_name(path: &str) -> Option<&str> {
        path.rsplit(['\\', '/']).next().filter(|s| !s.is_empty())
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

    fn query(
        known_exe: Option<&str>,
        with_windows: bool,
    ) -> Result<Vec<ClaudeProcess>, ProcessQueryError> {
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return Err(ProcessQueryError::Snapshot(io::Error::last_os_error()));
        }
        let _snap_guard = OwnedHandle(snap);

        let known_name = known_exe.and_then(exe_file_name);
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;

        let mut raw = Vec::new();
        let mut has_entry = unsafe { Process32FirstW(snap, &mut entry) != 0 };
        while has_entry {
            let pid = entry.th32ProcessID;
            let file_name = wide_nul_to_string(&entry.szExeFile);
            let candidate_name = file_name.eq_ignore_ascii_case("claude.exe")
                || known_name.is_some_and(|k| file_name.eq_ignore_ascii_case(k));

            if pid != 0 && candidate_name {
                let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
                if handle.is_null() {
                    let err = unsafe { GetLastError() };
                    if err != ERROR_INVALID_PARAMETER {
                        // Cannot read even image path; cannot confirm it is Claude Desktop.
                    }
                } else {
                    let _handle_guard = OwnedHandle(handle);
                    if let Some(exe_path) = query_full_image_name(handle) {
                        if is_desktop_exe(&exe_path, known_exe) {
                            match read_command_line(handle) {
                                CmdLineRead::Ok(cmd) => {
                                    raw.push(RawProcess {
                                        pid,
                                        exe: Some(exe_path),
                                        command_line: Some(cmd),
                                        has_window: None,
                                    });
                                }
                                CmdLineRead::ProcessExited => {}
                                CmdLineRead::Failed => {
                                    raw.push(RawProcess {
                                        pid,
                                        exe: Some(exe_path),
                                        command_line: None,
                                        has_window: None,
                                    });
                                }
                            }
                        }
                    }
                }
            }

            has_entry = unsafe { Process32NextW(snap, &mut entry) != 0 };
        }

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
        query(known_exe, false)
    }

    pub fn query_claude_windows(
        known_exe: Option<&str>,
    ) -> Result<Vec<ClaudeProcess>, ProcessQueryError> {
        query(known_exe, true)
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
pub use win::{bring_to_front, query_claude_processes, query_claude_windows};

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

    fn raw(pid: u32, exe: Option<&str>, cmd: Option<&str>, has_window: Option<bool>) -> RawProcess {
        RawProcess {
            pid,
            exe: exe.map(str::to_string),
            command_line: cmd.map(str::to_string),
            has_window,
        }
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
                Some(&format!(
                    "\"{APP}\" --user-data-dir=C:\\Users\\alex\\ClaudeProfiles\\work"
                )),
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
                    profile_dir: Some(r"C:\Users\alex\ClaudeProfiles\work".to_string()),
                    has_window: None,
                },
                ClaudeProcess {
                    pid: 201,
                    profile_dir: Some(r"C:\Users\a b\ClaudeProfiles\college".to_string()),
                    has_window: None,
                },
            ]
        );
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
            },
            Account {
                id: "work".to_string(),
                label: Some("Work".to_string()),
                email: None,
                real_name: None,
                photo: None,
                profile_dir: Some(r"C:\Users\alex\ClaudeProfiles\work".to_string()),
                signed_in: None,
            },
            Account {
                id: "home".to_string(),
                label: Some("Home".to_string()),
                email: None,
                real_name: None,
                photo: None,
                profile_dir: Some(r"C:\Users\alex\ClaudeProfiles\home".to_string()),
                signed_in: None,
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

        // Plain process query (has_window: None) never reports a window.
        let plain = vec![ClaudeProcess {
            pid: 200,
            profile_dir: Some(r"C:\P\work".to_string()),
            has_window: None,
        }];
        assert_eq!(window_pid(&plain, Some(r"C:\P\work")), None);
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
        }
    }
}
