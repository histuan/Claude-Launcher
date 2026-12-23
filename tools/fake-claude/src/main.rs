// Stand-in Claude.exe used exclusively by automated real-app tests (never shipped in release builds).
// Implements single-instance per profile folder, a Chromium-like --type= child process,
// profile config.json key names from the fixtures, configurable window behaviors, and a 60 s self-exit.
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const MAX_LIFETIME: Duration = Duration::from_secs(60);
const BEHAVIOR_FILE: &str = "fake-claude.behavior";
const LAUNCH_LOG_FILE: &str = "fake-claude-launches.log";

/// Key names from test/fixtures/claude-5.1231.0.0/config-key-names-new-profile.json with synthetic values.
const PROFILE_CONFIG_JSON: &str = "{\n  \"first_launch_at\": \"2026-01-01T00:00:00.000Z\",\n  \"locale\": \"en-US\",\n  \"updaterLastSeenVersion\": \"9.9.9.0\",\n  \"version_first_launch\": \"9.9.9.0\",\n  \"windowSizeWasSignedIn\": false\n}\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Behavior {
    Normal,
    Slow(Duration),
    SecondLaunch,
    NeverWindow,
    ExitError,
}

fn parse_behavior(content: &str) -> Behavior {
    let mut mode = "normal";
    let mut delay_ms: u64 = 1200;
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            match k.trim() {
                "mode" => mode = v.trim(),
                "delay_ms" => {
                    if let Ok(parsed) = v.trim().parse::<u64>() {
                        delay_ms = parsed;
                    }
                }
                _ => {}
            }
        }
    }
    match mode {
        "slow" => Behavior::Slow(Duration::from_millis(delay_ms)),
        "second_launch" => Behavior::SecondLaunch,
        "never_window" => Behavior::NeverWindow,
        "exit_error" => Behavior::ExitError,
        _ => Behavior::Normal,
    }
}

fn read_behavior(profile_dir: &Path) -> Behavior {
    match fs::read_to_string(profile_dir.join(BEHAVIOR_FILE)) {
        Ok(text) => parse_behavior(&text),
        Err(_) => Behavior::Normal,
    }
}

/// Program this stand-in opens at start (`open=<exe>` in the behavior file), like Claude opening a link in the browser.
fn read_program_to_open(profile_dir: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(profile_dir.join(BEHAVIOR_FILE)).ok()?;
    text.lines()
        .find_map(|l| l.trim().strip_prefix("open="))
        .map(PathBuf::from)
}

fn append_log(profile_dir: &Path, line: &str) {
    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(profile_dir.join(LAUNCH_LOG_FILE))
    {
        let _ = writeln!(file, "{line}");
    }
}

fn ensure_profile_config(profile_dir: &Path) {
    let path = profile_dir.join("config.json");
    if !path.exists() {
        let _ = fs::write(path, PROFILE_CONFIG_JSON);
    }
}

fn fnv1a_64(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn profile_hash(profile_dir: &Path) -> String {
    let norm = profile_dir
        .to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase();
    format!("{:016x}", fnv1a_64(&norm))
}

fn resolve_profile_dir(args: &[String]) -> PathBuf {
    for arg in args.iter().skip(1) {
        if let Some(dir) = arg.strip_prefix("--user-data-dir=") {
            if !dir.trim().is_empty() {
                return PathBuf::from(dir);
            }
        }
    }
    if let Ok(local) = env::var("LOCALAPPDATA") {
        if !local.trim().is_empty() {
            return PathBuf::from(local)
                .join("Claude-Data")
                .join("claude_teste");
        }
    }
    env::temp_dir().join("fake-claude-default")
}

fn start_watchdog() {
    thread::spawn(|| {
        thread::sleep(MAX_LIFETIME);
        std::process::exit(0);
    });
}

#[cfg(target_os = "windows")]
mod win_impl {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::ptr;

    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT,
        WAIT_OBJECT_0, WPARAM,
    };
    use windows_sys::Win32::Graphics::Gdi::UpdateWindow;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::{
        CreateEventW, CreateMutexW, OpenProcess, SetEvent, WaitForSingleObject, CREATE_NO_WINDOW,
        PROCESS_SYNCHRONIZE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, IsIconic,
        IsWindowVisible, MsgWaitForMultipleObjects, PeekMessageW, PostQuitMessage, RegisterClassW,
        ShowWindow, TranslateMessage, CW_USEDEFAULT, MSG, PM_REMOVE, QS_ALLINPUT, SW_RESTORE,
        SW_SHOW, WM_CLOSE, WM_DESTROY, WM_QUIT, WNDCLASSW, WS_OVERLAPPEDWINDOW,
    };

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    struct OwnedHandle(HANDLE);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    fn spawn_mcp_grandchild(profile_dir: &Path) -> Option<Child> {
        let exe = env::current_exe().ok()?;
        let mcp_exe = exe.with_file_name("fake-mcp-server.exe");
        if !mcp_exe.is_file() {
            return None;
        }
        let lock_file = profile_dir.join("mcp-lock.dat");
        Command::new(mcp_exe)
            .arg(format!("--lock-file={}", lock_file.display()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .ok()
    }

    pub fn run_type_child(args: &[String]) {
        let parent_pid = env::var("FAKE_CLAUDE_PARENT_PID")
            .ok()
            .and_then(|v| v.parse::<u32>().ok());
        if let Some(ppid) = parent_pid {
            let profile_dir = resolve_profile_dir(args);
            let _mcp = spawn_mcp_grandchild(&profile_dir);
            let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, ppid) };
            if !handle.is_null() {
                let _guard = OwnedHandle(handle);
                unsafe {
                    WaitForSingleObject(handle, MAX_LIFETIME.as_millis() as u32);
                }
                return;
            }
            // Parent already exited.
            return;
        }
        // Standalone --type= process spawned directly by a test: stay alive until killed or watchdog exits.
        thread::sleep(MAX_LIFETIME);
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    fn spawn_renderer_child(profile_dir: &Path) -> Option<Child> {
        let exe = env::current_exe().ok()?;
        let pid = std::process::id().to_string();
        Command::new(exe)
            .arg("--type=renderer")
            .arg(format!("--user-data-dir={}", profile_dir.display()))
            .env("FAKE_CLAUDE_PARENT_PID", pid)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .ok()
    }

    pub fn run_main_instance(profile_dir: &Path, behavior: Behavior) {
        let hash = profile_hash(profile_dir);
        let event_name = to_wide(&format!("Local\\FakeClaudeActivate_{hash}"));
        let mutex_name = to_wide(&format!("Local\\FakeClaudeLock_{hash}"));

        // Create/open the activation event BEFORE taking the mutex so a second instance never races it.
        let activate_event = unsafe { CreateEventW(ptr::null(), 0, 0, event_name.as_ptr()) };
        if activate_event.is_null() {
            std::process::exit(1);
        }
        let _event_guard = OwnedHandle(activate_event);

        let mutex = unsafe { CreateMutexW(ptr::null(), 1, mutex_name.as_ptr()) };
        if mutex.is_null() {
            std::process::exit(1);
        }
        let already_running = unsafe { GetLastError() == ERROR_ALREADY_EXISTS };
        let _mutex_guard = OwnedHandle(mutex);

        if already_running {
            append_log(profile_dir, &format!("relaunch pid={}", std::process::id()));
            unsafe {
                SetEvent(activate_event);
            }
            return;
        }

        let my_pid = std::process::id();
        ensure_profile_config(profile_dir);
        append_log(profile_dir, &format!("start pid={my_pid}"));

        let mut renderer_child = spawn_renderer_child(profile_dir);
        if let Some(program) = read_program_to_open(profile_dir) {
            let data = program.with_file_name("data");
            let _ = Command::new(&program)
                .arg(format!("--user-data-dir={}", data.display()))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }

        let hinstance = unsafe { GetModuleHandleW(ptr::null()) };
        let class_name = to_wide("FakeClaudeMainWindow");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: ptr::null_mut(),
            hCursor: ptr::null_mut(),
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        unsafe {
            RegisterClassW(&wc);
        }

        let title = to_wide(&format!(
            "Fake Claude - {}",
            profile_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("profile")
        ));
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class_name.as_ptr(),
                title.as_ptr(),
                WS_OVERLAPPEDWINDOW,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                320,
                200,
                ptr::null_mut(),
                ptr::null_mut(),
                hinstance,
                ptr::null(),
            )
        };
        if hwnd.is_null() {
            if let Some(ref mut child) = renderer_child {
                let _ = child.kill();
                let _ = child.wait();
            }
            std::process::exit(1);
        }

        // Windows overrides the very first ShowWindow() call with STARTUPINFO.wShowWindow when a
        // parent sets STARTF_USESHOWWINDOW (e.g. Node's windowsHide: true). Calling ShowWindow a
        // second time if still hidden guarantees the GUI window actually becomes visible.
        let show_window = |hwnd: HWND| unsafe {
            ShowWindow(hwnd, SW_SHOW);
            if IsWindowVisible(hwnd) == 0 {
                ShowWindow(hwnd, SW_SHOW);
            }
            UpdateWindow(hwnd);
        };

        let start = Instant::now();
        let mut shown = false;
        if behavior == Behavior::Normal {
            show_window(hwnd);
            shown = true;
            append_log(profile_dir, "shown immediate");
        }

        let mut msg: MSG = unsafe { std::mem::zeroed() };
        loop {
            let mut should_quit = false;
            unsafe {
                while PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    if msg.message == WM_QUIT {
                        should_quit = true;
                        break;
                    }
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            if should_quit {
                break;
            }

            let elapsed = start.elapsed();
            if elapsed >= MAX_LIFETIME {
                break;
            }

            if let Behavior::Slow(delay) = behavior {
                if !shown && elapsed >= delay {
                    show_window(hwnd);
                    shown = true;
                    append_log(profile_dir, "shown slow");
                }
            }

            let mut wait_duration = MAX_LIFETIME.saturating_sub(elapsed);
            if let Behavior::Slow(delay) = behavior {
                if !shown {
                    let until_show = delay.saturating_sub(elapsed);
                    wait_duration = wait_duration.min(until_show);
                }
            }
            let wait_ms = wait_duration.as_millis().min(u32::MAX as u128) as u32;

            let wait_res =
                unsafe { MsgWaitForMultipleObjects(1, &activate_event, 0, wait_ms, QS_ALLINPUT) };
            if wait_res == WAIT_OBJECT_0 {
                append_log(profile_dir, "activated");
                if behavior != Behavior::NeverWindow {
                    if !shown || unsafe { IsWindowVisible(hwnd) == 0 } {
                        show_window(hwnd);
                        shown = true;
                        append_log(profile_dir, "shown activated");
                    } else if unsafe { IsIconic(hwnd) != 0 } {
                        unsafe {
                            ShowWindow(hwnd, SW_RESTORE);
                        }
                    }
                }
            }
        }

        if let Some(ref mut child) = renderer_child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn main() {
    start_watchdog();

    let args: Vec<String> = env::args().collect();
    if args.iter().skip(1).any(|a| a.starts_with("--type=")) {
        #[cfg(target_os = "windows")]
        win_impl::run_type_child(&args);
        return;
    }

    let profile_dir = resolve_profile_dir(&args);
    let _ = fs::create_dir_all(&profile_dir);
    let behavior = read_behavior(&profile_dir);
    if behavior == Behavior::ExitError {
        append_log(
            &profile_dir,
            &format!("exit_error pid={}", std::process::id()),
        );
        std::process::exit(1);
    }

    #[cfg(target_os = "windows")]
    win_impl::run_main_instance(&profile_dir, behavior);
}
