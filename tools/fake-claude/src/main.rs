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
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rusqlite::Connection;

const MAX_LIFETIME: Duration = Duration::from_secs(60);
const BEHAVIOR_FILE: &str = "fake-claude.behavior";
const LAUNCH_LOG_FILE: &str = "fake-claude-launches.log";

/// Key names from test/fixtures/claude-5.1231.0.0/config-key-names-new-profile.json with synthetic values.
const PROFILE_CONFIG_JSON: &str = "{\n  \"first_launch_at\": \"2026-01-01T00:00:00.000Z\",\n  \"locale\": \"en-US\",\n  \"updaterLastSeenVersion\": \"9.9.9.0\",\n  \"version_first_launch\": \"9.9.9.0\",\n  \"windowSizeWasSignedIn\": false\n}\n";

/// Synthetic signed-in profile config containing an account key name (matching Claude 4+/5+ fixtures).
const SIGNED_IN_CONFIG_JSON: &str = "{\n  \"first_launch_at\": \"2026-01-01T00:00:00.000Z\",\n  \"lastKnownAccountUuid\": \"00000000-0000-0000-0000-000000000000\",\n  \"locale\": \"en-US\",\n  \"updaterLastSeenVersion\": \"9.9.9.0\",\n  \"version_first_launch\": \"9.9.9.0\",\n  \"windowSizeWasSignedIn\": true\n}\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CookieMode {
    SignedIn,
    SignedOut,
    Expired,
    Empty,
    Locked,
}

fn parse_cookie_mode(value: &str) -> Option<CookieMode> {
    match value.trim() {
        "signed_in" => Some(CookieMode::SignedIn),
        "signed_out" => Some(CookieMode::SignedOut),
        "expired" => Some(CookieMode::Expired),
        "empty" => Some(CookieMode::Empty),
        "locked" => Some(CookieMode::Locked),
        _ => None,
    }
}

fn chromium_utc_from_unix_secs(unix_secs: i64) -> i64 {
    (unix_secs + 11_644_473_600) * 1_000_000
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(0))
        .unwrap_or(0)
}

/// Writes a real Chromium-schema SQLite cookie database with synthetic placeholder values (never
/// real credentials) under `<profile_dir>\Network\Cookies`, plus matching `config.json` keys.
fn seed_cookie_database(profile_dir: &Path, mode: CookieMode, account_keys: Option<bool>) {
    let net_dir = profile_dir.join("Network");
    let _ = fs::create_dir_all(&net_dir);
    let db_path = net_dir.join("Cookies");
    let _ = fs::remove_file(&db_path);
    let _ = fs::remove_file(net_dir.join("Cookies-wal"));
    let _ = fs::remove_file(net_dir.join("Cookies-shm"));
    let _ = fs::remove_file(net_dir.join("Cookies-journal"));

    let Ok(conn) = Connection::open(&db_path) else {
        return;
    };
    let _ = conn.execute_batch(
        "CREATE TABLE cookies (creation_utc INTEGER, host_key TEXT, name TEXT, value TEXT, \
         encrypted_value BLOB, expires_utc INTEGER);",
    );

    let future = chromium_utc_from_unix_secs(now_unix_secs() + 30 * 86_400);
    let past = chromium_utc_from_unix_secs(now_unix_secs() - 86_400);
    // Always include a non-session cookie like real Claude profiles do.
    let _ = conn.execute(
        "INSERT INTO cookies VALUES (0, '.claude.ai', 'anthropic-device-id', '', ?1, ?2)",
        rusqlite::params![&[0x02u8][..], future],
    );

    match mode {
        CookieMode::SignedIn | CookieMode::Locked => {
            let _ = conn.execute(
                "INSERT INTO cookies VALUES (0, '.claude.ai', 'sessionKey', '', ?1, ?2)",
                rusqlite::params![&[0x01u8][..], future],
            );
        }
        CookieMode::SignedOut => {}
        CookieMode::Expired => {
            let _ = conn.execute(
                "INSERT INTO cookies VALUES (0, '.claude.ai', 'sessionKey', '', ?1, ?2)",
                rusqlite::params![&[0x01u8][..], past],
            );
        }
        CookieMode::Empty => {
            let _ = conn.execute(
                "INSERT INTO cookies VALUES (0, '.claude.ai', 'sessionKey', '', ?1, ?2)",
                rusqlite::params![&[][..], future],
            );
        }
    }
    drop(conn);

    let with_keys =
        account_keys.unwrap_or(matches!(mode, CookieMode::SignedIn | CookieMode::Locked));
    let cfg_json = if with_keys {
        SIGNED_IN_CONFIG_JSON
    } else {
        PROFILE_CONFIG_JSON
    };
    let _ = fs::write(profile_dir.join("config.json"), cfg_json);
}

fn read_cookie_mode(profile_dir: &Path) -> Option<CookieMode> {
    let text = fs::read_to_string(profile_dir.join(BEHAVIOR_FILE)).ok()?;
    text.lines()
        .find_map(|l| l.trim().strip_prefix("cookies="))
        .and_then(parse_cookie_mode)
}

#[cfg(target_os = "windows")]
fn lock_cookies_file(profile_dir: &Path) -> Option<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    let db_path = profile_dir.join("Network").join("Cookies");
    OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .open(db_path)
        .ok()
}

#[cfg(not(target_os = "windows"))]
fn lock_cookies_file(_profile_dir: &Path) -> Option<fs::File> {
    None
}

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

/// A profile that does not exist yet (a sign-in starts on a blank one) follows the file beside its folder.
fn read_behavior(profile_dir: &Path) -> Behavior {
    fs::read_to_string(profile_dir.join(BEHAVIOR_FILE))
        .or_else(|_| fs::read_to_string(profile_dir.with_file_name(BEHAVIOR_FILE)))
        .map(|text| parse_behavior(&text))
        .unwrap_or(Behavior::Normal)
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
        let mut _cookie_lock: Option<fs::File> = None;
        if let Some(cookie_mode) = read_cookie_mode(profile_dir) {
            seed_cookie_database(profile_dir, cookie_mode, None);
            if cookie_mode == CookieMode::Locked {
                _cookie_lock = lock_cookies_file(profile_dir);
            }
        }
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
    let args: Vec<String> = env::args().collect();

    // Utility mode for automated app tests: seed a real SQLite Cookies DB with synthetic data and exit.
    if let Some(mode_str) = args
        .iter()
        .skip(1)
        .find_map(|a| a.strip_prefix("--seed-cookies="))
    {
        let profile_dir = resolve_profile_dir(&args);
        let _ = fs::create_dir_all(&profile_dir);
        let account_keys = args
            .iter()
            .skip(1)
            .find_map(|a| a.strip_prefix("--account-keys="))
            .map(|v| v == "present");
        if let Some(mode) = parse_cookie_mode(mode_str) {
            seed_cookie_database(&profile_dir, mode, account_keys);
            return;
        }
        std::process::exit(2);
    }

    start_watchdog();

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

    if let Some(link) = args.iter().skip(1).find(|a| a.starts_with("claude://")) {
        append_log(&profile_dir, &format!("link {link}"));
    }

    #[cfg(target_os = "windows")]
    win_impl::run_main_instance(&profile_dir, behavior);
}
