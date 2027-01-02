// Window creation, navigation lock, 5 s fallback visibility, single-instance reveal,
// native Windows startup/corrupt notices, and fixed external GitHub links.
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use tauri::webview::NewWindowResponse;
use tauri::{AppHandle, Manager, State, Url, WebviewWindow, WebviewWindowBuilder};
use tauri_plugin_opener::OpenerExt;

use crate::accounts::{self, AccountsState};
use crate::dwm;
use crate::log::TimingsLog;
use crate::store::ConfigStore;
use crate::text;

pub const REPO_URL: &str = "https://github.com/histuan/Claude-Launcher";
pub const RELEASES_URL: &str = "https://github.com/histuan/Claude-Launcher/releases";
pub const FALLBACK_SHOW_DELAY: Duration = Duration::from_secs(5);

pub struct WindowState {
    started: Instant,
    config_ms: OnceLock<u128>,
    window_ms: OnceLock<u128>,
    shown: AtomicBool,
    cards_shown_done: AtomicBool,
}

impl WindowState {
    pub fn new(started: Instant) -> Self {
        Self {
            started,
            config_ms: OnceLock::new(),
            window_ms: OnceLock::new(),
            shown: AtomicBool::new(false),
            cards_shown_done: AtomicBool::new(false),
        }
    }

    pub fn record_config_loaded(&self) {
        let _ = self.config_ms.set(self.started.elapsed().as_millis());
    }

    pub fn record_window_created(&self) {
        let _ = self.window_ms.set(self.started.elapsed().as_millis());
    }

    pub fn config_ms(&self) -> u128 {
        *self.config_ms.get().unwrap_or(&0)
    }

    pub fn window_ms(&self) -> u128 {
        *self.window_ms.get().unwrap_or(&0)
    }
}

/// Only the bundled launcher page may load inside the main window.
/// Blocks external URLs, other local paths, file:// drops, data:, javascript: and about:blank.
pub fn is_allowed_navigation(url: &Url) -> bool {
    let app_origin = (url.scheme() == "http"
        && url.host_str() == Some("tauri.localhost")
        && url.port().is_none())
        || (url.scheme() == "tauri" && url.host_str() == Some("localhost") && url.port().is_none());
    app_origin && url.path() == "/renderer/index.html"
}

pub fn release_page_url(releases_url: &str, version: &str) -> String {
    let trimmed = version.trim();
    let bare = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let mut parts = bare.split('.');
    let valid = matches!(
        (parts.next(), parts.next(), parts.next(), parts.next()),
        (Some(a), Some(b), Some(c), None)
            if !a.is_empty()
                && !b.is_empty()
                && !c.is_empty()
                && a.bytes().all(|x| x.is_ascii_digit())
                && b.bytes().all(|x| x.is_ascii_digit())
                && c.bytes().all(|x| x.is_ascii_digit())
    );
    if valid {
        format!("{releases_url}/tag/v{bare}")
    } else {
        releases_url.to_string()
    }
}

#[derive(Clone, Copy)]
enum NoticeKind {
    Info,
    Warning,
    Error,
}

#[cfg(target_os = "windows")]
fn show_native_box(title: &str, body: &str, kind: NoticeKind) {
    use std::ptr;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND,
    };

    let wide_title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let wide_body: Vec<u16> = body.encode_utf16().chain(std::iter::once(0)).collect();
    let icon = match kind {
        NoticeKind::Info => MB_ICONINFORMATION,
        NoticeKind::Warning => MB_ICONWARNING,
        NoticeKind::Error => MB_ICONERROR,
    };
    unsafe {
        // Passing NULL owner keeps the dialog independent so it never freezes the app window.
        let _ = MessageBoxW(
            ptr::null_mut(),
            wide_body.as_ptr(),
            wide_title.as_ptr(),
            MB_OK | icon | MB_SETFOREGROUND,
        );
    }
}

#[cfg(not(target_os = "windows"))]
fn show_native_box(title: &str, body: &str, _kind: NoticeKind) {
    eprintln!("{title}: {body}");
}

/// Blocking native error dialog shown when startup fails before the app window can open.
pub fn show_startup_error_box(reason: &str) {
    show_native_box(
        text::STARTUP_FAILED_TITLE,
        &text::startup_failed_body(reason),
        NoticeKind::Error,
    );
}

/// Blocks until the person closes it. Used before the window exists.
pub fn show_warning_box(title: &str, body: &str) {
    show_native_box(title, body, NoticeKind::Warning);
}

/// Asks whether to restore the Main profile (default, Enter, Esc and close X) or continue the
/// sign-in. Only returns `true` (continue) when `can_continue` is true and the person explicitly
/// chooses the Continue button.
pub fn ask_recovery_choice(title: &str, body: &str, can_continue: bool) -> bool {
    if !can_continue {
        show_warning_box(title, body);
        return false;
    }
    show_recovery_choice_dialog(title, body, text::RECOVERY_RESTORE, text::RECOVERY_CONTINUE)
}

/// Builds an in-memory Win32 `DLGTEMPLATE` for a native `#32770` dialog with a `Static` body
/// control, a default `IDOK` Restore button (Enter), and an `IDNO` Continue button.
/// `WM_CLOSE` and Esc map to `IDCANCEL` -> Restore.
fn build_recovery_dialog_template(
    title: &str,
    body: &str,
    restore_label: &str,
    continue_label: &str,
) -> Vec<u8> {
    const DS_MODALFRAME: u32 = 0x80;
    const DS_SETFONT: u32 = 0x40;
    const DS_CENTER: u32 = 0x0800;
    const WS_POPUP: u32 = 0x8000_0000;
    const WS_CAPTION: u32 = 0x00C0_0000;
    const WS_SYSMENU: u32 = 0x0008_0000;
    const WS_CHILD: u32 = 0x4000_0000;
    const WS_VISIBLE: u32 = 0x1000_0000;
    const WS_TABSTOP: u32 = 0x0001_0000;
    const SS_LEFT: u32 = 0x0000;
    const BS_PUSHBUTTON: u32 = 0x0000;
    const BS_DEFPUSHBUTTON: u32 = 0x0001;
    const IDOK: u16 = 1;
    const IDNO: u16 = 7;

    let mut buf = Vec::with_capacity(512);
    let push_u16 = |b: &mut Vec<u8>, v: u16| b.extend_from_slice(&v.to_le_bytes());
    let push_i16 = |b: &mut Vec<u8>, v: i16| b.extend_from_slice(&v.to_le_bytes());
    let push_u32 = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_le_bytes());
    let push_wstr = |b: &mut Vec<u8>, s: &str| {
        for u in s.encode_utf16() {
            push_u16(b, u);
        }
        push_u16(b, 0);
    };
    let align_dword = |b: &mut Vec<u8>| {
        while !b.len().is_multiple_of(4) {
            b.push(0);
        }
    };

    // DLGTEMPLATE header
    let dlg_style = DS_MODALFRAME | DS_SETFONT | DS_CENTER | WS_POPUP | WS_CAPTION | WS_SYSMENU;
    push_u32(&mut buf, dlg_style);
    push_u32(&mut buf, 0); // dwExtendedStyle
    push_u16(&mut buf, 3); // cdit: body Static + Restore button + Continue button
    push_i16(&mut buf, 0); // x
    push_i16(&mut buf, 0); // y
    push_i16(&mut buf, 268); // cx (DLUs)
    push_i16(&mut buf, 92); // cy (DLUs)
    push_u16(&mut buf, 0); // menu (none)
    push_u16(&mut buf, 0); // window class (default #32770)
    push_wstr(&mut buf, title);
    push_u16(&mut buf, 9); // font point size (DS_SETFONT)
    push_wstr(&mut buf, "Segoe UI");

    let push_item = |b: &mut Vec<u8>,
                     style: u32,
                     x: i16,
                     y: i16,
                     cx: i16,
                     cy: i16,
                     id: u16,
                     atom: u16,
                     text: &str| {
        align_dword(b);
        push_u32(b, style);
        push_u32(b, 0); // dwExtendedStyle
        push_i16(b, x);
        push_i16(b, y);
        push_i16(b, cx);
        push_i16(b, cy);
        push_u16(b, id);
        push_u16(b, 0xFFFF); // predefined system class atom
        push_u16(b, atom);
        push_wstr(b, text);
        push_u16(b, 0); // creation data length
    };

    // Item 1: Static body text (class atom 0x0082 = Static, read by ChildStaticTexts)
    push_item(
        &mut buf,
        WS_CHILD | WS_VISIBLE | SS_LEFT,
        12,
        12,
        244,
        46,
        100,
        0x0082,
        body,
    );
    // Item 2: Default button "Restore main profile" (IDOK)
    push_item(
        &mut buf,
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON,
        54,
        66,
        98,
        16,
        IDOK,
        0x0080,
        restore_label,
    );
    // Item 3: Secondary button "Continue sign-in" (IDNO)
    push_item(
        &mut buf,
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON,
        158,
        66,
        98,
        16,
        IDNO,
        0x0080,
        continue_label,
    );
    align_dword(&mut buf);
    buf
}

#[cfg(target_os = "windows")]
fn show_recovery_choice_dialog(
    title: &str,
    body: &str,
    restore_label: &str,
    continue_label: &str,
) -> bool {
    use std::ptr;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DialogBoxIndirectParamW, EndDialog, SetForegroundWindow, DLGTEMPLATE, IDCANCEL, IDNO, IDOK,
        WM_CLOSE, WM_COMMAND, WM_INITDIALOG,
    };

    unsafe extern "system" fn dlg_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        _lparam: LPARAM,
    ) -> isize {
        match msg {
            WM_INITDIALOG => {
                let _ = SetForegroundWindow(hwnd);
                1 // let Windows focus the default button (Restore main profile)
            }
            WM_COMMAND => {
                let id = (wparam & 0xFFFF) as i32;
                if id == IDNO {
                    let _ = EndDialog(hwnd, IDNO as isize);
                    1
                } else if id == IDOK || id == IDCANCEL {
                    let _ = EndDialog(hwnd, IDCANCEL as isize);
                    1
                } else {
                    0
                }
            }
            WM_CLOSE => {
                let _ = EndDialog(hwnd, IDCANCEL as isize);
                1
            }
            _ => 0,
        }
    }

    let bytes = build_recovery_dialog_template(title, body, restore_label, continue_label);
    // Align to 4 bytes on a u32 buffer as required by DialogBoxIndirectParamW.
    let words: Vec<u32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c))
        .collect();
    // SAFETY: `words` is 4-byte aligned and holds a complete null-terminated DLGTEMPLATE.
    let result = unsafe {
        DialogBoxIndirectParamW(
            ptr::null_mut(),
            words.as_ptr() as *const DLGTEMPLATE,
            ptr::null_mut(),
            Some(dlg_proc),
            0,
        )
    };
    if result == -1 {
        show_warning_box(title, body);
        return false;
    }
    result == IDNO as isize
}

#[cfg(not(target_os = "windows"))]
fn show_recovery_choice_dialog(
    title: &str,
    body: &str,
    _restore_label: &str,
    _continue_label: &str,
) -> bool {
    show_warning_box(title, body);
    false
}

pub fn show_warning_box_async(title: &'static str, body: String) {
    let _ = std::thread::Builder::new()
        .name("sign-in-notice".to_string())
        .spawn(move || show_warning_box(title, &body));
}

/// Shows the corrupt-config notice at most once, on a background thread so it never blocks the app window.
fn maybe_show_corrupt_notice(app: &AppHandle) {
    let Some(store) = app.try_state::<ConfigStore>() else {
        return;
    };
    let Some(backup) = store.take_corrupt_backup() else {
        return;
    };
    show_corrupt_notice_async(backup);
}

fn show_corrupt_notice_async(backup: PathBuf) {
    let _ = std::thread::Builder::new()
        .name("corrupt-config-notice".to_string())
        .spawn(move || {
            show_native_box(
                text::CORRUPT_CONFIG_TITLE,
                &text::corrupt_config_body(&backup),
                NoticeKind::Warning,
            );
        });
}

/// Shows the self-check notice for a new failure on a background thread without blocking the window.
pub fn show_self_check_notice_async() {
    let _ = std::thread::Builder::new()
        .name("self-check-notice".to_string())
        .spawn(move || {
            show_native_box(
                text::SELF_CHECK_TITLE,
                &text::self_check_body(),
                NoticeKind::Info,
            );
        });
}

fn show_window_once(app: &AppHandle, window: &WebviewWindow) -> bool {
    let state = app.state::<WindowState>();
    let first_show = !state.shown.swap(true, Ordering::SeqCst);
    if first_show {
        let _ = window.show();
        let _ = window.set_focus();
    }
    maybe_show_corrupt_notice(app);
    first_show
}

/// Builds the main window from tauri.conf.json with navigation/popup restrictions, DWM dark titlebar,
/// and a 5-second fallback that guarantees the window becomes visible even if JavaScript never runs.
pub fn create_main_window(app: &mut tauri::App) -> tauri::Result<WebviewWindow> {
    let win_cfg = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == "main")
        .ok_or_else(|| tauri::Error::WindowNotFound)?
        .clone();

    let win = WebviewWindowBuilder::from_config(app.handle(), &win_cfg)?
        .on_navigation(is_allowed_navigation)
        .on_new_window(|_url, _features| NewWindowResponse::Deny)
        .build()?;

    dwm::style_titlebar(&win, true, (0x26, 0x26, 0x24), (0xF5, 0xF4, 0xEE));
    app.state::<WindowState>().record_window_created();

    let handle = app.handle().clone();
    let _ = std::thread::Builder::new()
        .name("window-show-fallback".to_string())
        .spawn(move || {
            std::thread::sleep(FALLBACK_SHOW_DELAY);
            show_fallback_if_still_hidden(&handle);
        });

    Ok(win)
}

fn show_fallback_if_still_hidden(app: &AppHandle) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    if show_window_once(app, &win) {
        if let Some(log) = app.try_state::<TimingsLog>() {
            log.write("window: shown by 5 s fallback (cards_shown did not arrive)");
        }
    }
}

/// Invoked by tauri-plugin-single-instance when a second launcher starts:
/// restores if minimized, shows if hidden, and brings the existing window to the front.
pub fn reveal_existing_window(app: &AppHandle) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    if let Some(state) = app.try_state::<WindowState>() {
        state.shown.store(true, Ordering::SeqCst);
    }
    if win.is_minimized().unwrap_or(false) {
        let _ = win.unminimize();
    }
    let _ = win.show();
    let _ = win.set_focus();

    // tao caches WindowFlags::VISIBLE and skips ShowWindow when a window was hidden externally
    // or before its async flag update lands. Calling Win32 directly guarantees the window appears.
    #[cfg(target_os = "windows")]
    if let Ok(hwnd) = win.hwnd() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
        };
        unsafe {
            let h = hwnd.0 as _;
            if IsIconic(h) != 0 {
                let _ = ShowWindow(h, SW_RESTORE);
            } else if IsWindowVisible(h) == 0 {
                let _ = ShowWindow(h, SW_SHOW);
            }
            let _ = SetForegroundWindow(h);
        }
    }

    maybe_show_corrupt_notice(app);
}

#[tauri::command]
pub fn cards_shown(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, WindowState>,
    accounts: State<'_, AccountsState>,
    log: State<'_, TimingsLog>,
) {
    if !state.cards_shown_done.swap(true, Ordering::SeqCst) {
        let _ = show_window_once(&app, &window);
        let cards_ms = state.started.elapsed().as_millis();
        let config_ms = state.config_ms();
        let window_ms = state.window_ms();
        let (first_state_ms, name_ms) = accounts.first_state_timing();
        log.write(format!(
            "startup: cards shown: {cards_ms} ms after the launcher started \
(config {config_ms} ms, window {window_ms} ms, first state {first_state_ms} ms: \
waited for the Windows name {name_ms} ms)"
        ));
        accounts::on_cards_shown(app);
    }
}

#[tauri::command]
pub fn open_repo(app: AppHandle) -> Result<(), String> {
    app.opener()
        .open_url(REPO_URL, None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn open_version_notes(app: AppHandle) -> Result<(), String> {
    let version = app.package_info().version.to_string();
    let url = release_page_url(RELEASES_URL, &version);
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_page_url_validates_semver_versions() {
        assert_eq!(
            release_page_url(RELEASES_URL, "1.0.5"),
            "https://github.com/histuan/Claude-Launcher/releases/tag/v1.0.5"
        );
        assert_eq!(
            release_page_url(RELEASES_URL, "v1.1.0"),
            "https://github.com/histuan/Claude-Launcher/releases/tag/v1.1.0"
        );
        assert_eq!(release_page_url(RELEASES_URL, "1.0.5-beta"), RELEASES_URL);
        assert_eq!(release_page_url(RELEASES_URL, "../evil"), RELEASES_URL);
        assert_eq!(release_page_url(RELEASES_URL, ""), RELEASES_URL);
    }

    #[test]
    fn allowed_navigation_permits_only_the_bundled_index_page() {
        assert!(is_allowed_navigation(
            &Url::parse("http://tauri.localhost/renderer/index.html").unwrap()
        ));
        assert!(is_allowed_navigation(
            &Url::parse("tauri://localhost/renderer/index.html").unwrap()
        ));

        for blocked in [
            "https://example.com/",
            "http://example.com/renderer/index.html",
            "https://tauri.localhost/renderer/index.html",
            "http://tauri.localhost:8080/renderer/index.html",
            "http://tauri.localhost/",
            "http://tauri.localhost/renderer/other.html",
            "file:///C:/Windows/win.ini",
            "about:blank",
            "data:text/html,<h1>hi</h1>",
            "javascript:alert(1)",
        ] {
            let url = Url::parse(blocked).expect("valid test URL");
            assert!(
                !is_allowed_navigation(&url),
                "navigation to {blocked} must be blocked"
            );
        }
    }

    #[test]
    fn recovery_dialog_template_is_aligned_and_contains_body_and_both_buttons() {
        let bytes = build_recovery_dialog_template(
            "A sign-in was interrupted",
            "Body mentioning Work",
            text::RECOVERY_RESTORE,
            text::RECOVERY_CONTINUE,
        );
        assert_eq!(bytes.len() % 4, 0, "DLGTEMPLATE must be DWORD-aligned");
        // cdit (item count) at offset 8: Static + Restore + Continue = 3.
        assert_eq!(u16::from_le_bytes([bytes[8], bytes[9]]), 3);
        let utf16: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        let text_dump = String::from_utf16_lossy(&utf16);
        assert!(text_dump.contains("A sign-in was interrupted"));
        assert!(text_dump.contains("Body mentioning Work"));
        assert!(text_dump.contains("Restore main profile"));
        assert!(text_dump.contains("Continue sign-in"));
    }
}
