// Window creation, navigation lock, 5 s fallback visibility, single-instance reveal,
// native Windows startup/corrupt notices, and fixed external GitHub links.
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Deserialize;
use tauri::webview::NewWindowResponse;
use tauri::{AppHandle, Manager, State, Url, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_opener::OpenerExt;

use crate::accounts::{self, AccountsState};
use crate::dwm;
use crate::log::TimingsLog;
use crate::memories::MemoryTransfer;
use crate::sign_in::{self, SignInManager};
use crate::store::ConfigStore;
use crate::text;
use crate::updates;

pub const REPO_URL: &str = "https://github.com/histuan/Claude-Launcher";
pub const RELEASES_URL: &str = "https://github.com/histuan/Claude-Launcher/releases";
pub const FALLBACK_SHOW_DELAY: Duration = Duration::from_secs(5);

pub struct WindowState {
    started: Instant,
    config_ms: OnceLock<u128>,
    window_ms: OnceLock<u128>,
    /// The number of the newest window, and whether it was shown.
    window: Mutex<(u32, bool)>,
    cards_shown_done: AtomicBool,
}

impl WindowState {
    pub fn new(started: Instant) -> Self {
        Self {
            started,
            config_ms: OnceLock::new(),
            window_ms: OnceLock::new(),
            window: Mutex::new((0, false)),
            cards_shown_done: AtomicBool::new(false),
        }
    }

    pub fn record_config_loaded(&self) {
        let _ = self.config_ms.set(self.started.elapsed().as_millis());
    }

    pub fn record_window_created(&self) {
        let _ = self.window_ms.set(self.started.elapsed().as_millis());
    }

    /// Before a window is built, because its page can be ready before the build returns. Also when the person closed the
    /// window and something still needs one: it starts hidden like the first.
    fn next_window(&self) -> u32 {
        let mut window = self.window.lock().unwrap_or_else(|e| e.into_inner());
        *window = (window.0 + 1, false);
        window.0
    }

    /// True for the first one to show the newest window. `only`: nothing to do when that is another one by now.
    fn first_show(&self, only: Option<u32>) -> bool {
        let mut window = self.window.lock().unwrap_or_else(|e| e.into_inner());
        if only.is_some_and(|number| number != window.0) {
            return false;
        }
        !std::mem::replace(&mut window.1, true)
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
    show_recovery_choice_dialog(
        title,
        body,
        text::recovery_restore(),
        text::recovery_continue(),
    )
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
    const SS_NOPREFIX: u32 = 0x0080;
    const BS_PUSHBUTTON: u32 = 0x0000;
    const BS_DEFPUSHBUTTON: u32 = 0x0001;
    const IDOK: u16 = 1;
    const IDNO: u16 = 7;

    let mut buf = Vec::with_capacity(512);
    let push_u16 = |b: &mut Vec<u8>, v: u16| b.extend_from_slice(&v.to_le_bytes());
    let push_i16 = |b: &mut Vec<u8>, v: i16| b.extend_from_slice(&v.to_le_bytes());
    let push_u32 = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_le_bytes());
    let push_wstr = |b: &mut Vec<u8>, s: &str| {
        for u in s.encode_utf16().filter(|&u| u != 0) {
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

    // Item 1: Static body text (class atom 0x0082 = Static, read by ChildStaticTexts).
    // SS_NOPREFIX prevents `&` in card names from turning into an underlined accelerator.
    push_item(
        &mut buf,
        WS_CHILD | WS_VISIBLE | SS_LEFT | SS_NOPREFIX,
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

/// Maps a `WM_COMMAND` `wParam` for the recovery dialog to its `EndDialog` result.
/// Only `BN_CLICKED` (0, which also covers Esc -> `IDCANCEL` and Enter -> default button) ends
/// the dialog; focus/hover/double-click notifications are ignored.
fn recovery_command_result(wparam: usize) -> Option<isize> {
    const BN_CLICKED: u16 = 0;
    const IDOK: u16 = 1;
    const IDCANCEL: u16 = 2;
    const IDNO: u16 = 7;

    let notify = ((wparam >> 16) & 0xFFFF) as u16;
    if notify != BN_CLICKED {
        return None;
    }
    match (wparam & 0xFFFF) as u16 {
        IDNO => Some(IDNO as isize),
        IDOK | IDCANCEL => Some(IDCANCEL as isize),
        _ => None,
    }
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
        DialogBoxIndirectParamW, EndDialog, SetForegroundWindow, DLGTEMPLATE, IDCANCEL, IDNO,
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
                if let Some(res) = recovery_command_result(wparam) {
                    let _ = EndDialog(hwnd, res);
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

/// The same one, waited for: with no window the launcher quits right after.
pub fn show_corrupt_notice_now(app: &AppHandle) {
    if let Some(backup) = app.state::<ConfigStore>().take_corrupt_backup() {
        show_warning_box(
            text::corrupt_config_title(),
            &text::corrupt_config_body(&backup),
        );
    }
}

fn show_corrupt_notice_async(backup: PathBuf) {
    let _ = std::thread::Builder::new()
        .name("corrupt-config-notice".to_string())
        .spawn(move || {
            show_warning_box(
                text::corrupt_config_title(),
                &text::corrupt_config_body(&backup),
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

fn show_window_once(app: &AppHandle, window: &WebviewWindow, only: Option<u32>) -> bool {
    let first_show = app.state::<WindowState>().first_show(only);
    if first_show {
        let _ = window.show();
        let _ = window.set_focus();
    }
    maybe_show_corrupt_notice(app);
    first_show
}

/// Builds the main window from tauri.conf.json with navigation/popup restrictions, DWM dark titlebar,
/// and a 5-second fallback that guarantees the window becomes visible even if JavaScript never runs.
pub fn create_main_window(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let mut win_cfg = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == "main")
        .ok_or_else(|| tauri::Error::WindowNotFound)?
        .clone();
    // The page needs its language before its first line runs.
    win_cfg.url = tauri::WebviewUrl::App(
        format!("renderer/index.html?lang={}", text::page_language()).into(),
    );

    let number = app.state::<WindowState>().next_window();
    let win = WebviewWindowBuilder::from_config(app, &win_cfg)?
        .on_navigation(is_allowed_navigation)
        .on_new_window(|_url, _features| NewWindowResponse::Deny)
        .build()?;

    let handle = app.clone();
    win.on_window_event(move |event| {
        // The window stays, with what the sign-in is doing, until the Main profile is back.
        if let WindowEvent::CloseRequested { api, .. } = event {
            if sign_in::settle_before_leaving(&handle, 0) {
                api.prevent_close();
            }
        }
    });

    dwm::style_titlebar(&win, true, (0x26, 0x26, 0x24), (0xF5, 0xF4, 0xEE));
    app.state::<WindowState>().record_window_created();

    let handle = app.clone();
    let _ = std::thread::Builder::new()
        .name("window-show-fallback".to_string())
        .spawn(move || {
            std::thread::sleep(FALLBACK_SHOW_DELAY);
            show_fallback_if_still_hidden(&handle, number);
        });

    Ok(win)
}

#[derive(Debug, Deserialize)]
pub struct TitleBarColours {
    dark: bool,
    background: String,
    foreground: String,
}

/// "#rrggbb" → (r, g, b).
fn parse_hex(colour: &str) -> Option<(u8, u8, u8)> {
    let hex = colour.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let part = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some((part(0)?, part(2)?, part(4)?))
}

/// Windows draws the title bar: it follows the colours of the page.
#[tauri::command]
pub fn set_title_bar(window: WebviewWindow, colours: TitleBarColours) -> Result<(), String> {
    let (Some(background), Some(foreground)) = (
        parse_hex(&colours.background),
        parse_hex(&colours.foreground),
    ) else {
        return Err("Not a colour".to_string());
    };
    dwm::style_titlebar(&window, colours.dark, background, foreground);
    // What shows at the edges while the window is resized, before the page is drawn again.
    let (r, g, b) = background;
    window
        .set_background_color(Some(tauri::window::Color(r, g, b, 255)))
        .map_err(|e| e.to_string())
}

fn show_fallback_if_still_hidden(app: &AppHandle, number: u32) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    if show_window_once(app, &win, Some(number)) {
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
        state.first_show(None);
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
    sign_in: State<'_, SignInManager>,
    log: State<'_, TimingsLog>,
) {
    let _ = show_window_once(&app, &window, None);
    if !state.cards_shown_done.swap(true, Ordering::SeqCst) {
        let cards_ms = state.started.elapsed().as_millis();
        let config_ms = state.config_ms();
        let window_ms = state.window_ms();
        let (first_state_ms, name_ms) = accounts.first_state_timing();
        log.write(format!(
            "startup: cards shown: {cards_ms} ms after the launcher started \
(config {config_ms} ms, window {window_ms} ms, first state {first_state_ms} ms: \
waited for the Windows name {name_ms} ms)"
        ));
        sign_in.on_window_ready();
        updates::start_check(&app);
        accounts::on_cards_shown(app);
    } else {
        // The page was drawn again in another language.
        app.state::<MemoryTransfer>().forget_now();
        updates::tell_again(&app);
    }
}

#[tauri::command]
pub fn open_repo(app: AppHandle) -> Result<(), String> {
    app.opener()
        .open_url(REPO_URL, None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn open_bug_form(app: AppHandle) -> Result<(), String> {
    let version = &app.package_info().version;
    app.opener()
        .open_url(
            format!("{REPO_URL}/issues/new?template=bug_report.yml&launcher_version={version}"),
            None::<&str>,
        )
        .map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn open_log_folder(app: AppHandle, log: State<'_, TimingsLog>) -> Result<(), String> {
    let folder = log.folder().to_string_lossy();
    app.opener()
        .open_path(folder, None::<&str>)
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
    fn a_window_made_after_the_first_was_closed_is_shown_too() {
        let state = WindowState::new(Instant::now());
        let first = state.next_window();
        assert!(state.first_show(None));
        assert!(
            !state.first_show(Some(first)),
            "the 5 s fallback has nothing to do"
        );
        let second = state.next_window();
        assert!(
            !state.first_show(Some(first)),
            "the fallback of the first window leaves the second alone"
        );
        assert!(state.first_show(Some(second)));
        assert!(!state.first_show(None));
    }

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
        assert!(is_allowed_navigation(
            &Url::parse("http://tauri.localhost/renderer/index.html?lang=pt&settings").unwrap()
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
    fn title_bar_colours_are_six_hex_digits() {
        assert_eq!(parse_hex("#262624"), Some((0x26, 0x26, 0x24)));
        for bad in ["262624", "#26262", "#2626244", "#26262g", "#ééé", ""] {
            assert_eq!(parse_hex(bad), None, "{bad}");
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    struct ParsedDlgItem {
        offset: usize,
        style: u32,
        id: u16,
        atom: u16,
        text: String,
    }

    #[derive(Debug, PartialEq, Eq)]
    struct ParsedDlgTemplate {
        style: u32,
        title: String,
        font_size: u16,
        font_name: String,
        items: Vec<ParsedDlgItem>,
    }

    fn parse_dialog_template(bytes: &[u8]) -> ParsedDlgTemplate {
        const DS_SETFONT: u32 = 0x40;
        let mut pos = 0usize;
        let read_u16 = |p: &mut usize| -> u16 {
            let v = u16::from_le_bytes([bytes[*p], bytes[*p + 1]]);
            *p += 2;
            v
        };
        let read_u32 = |p: &mut usize| -> u32 {
            let v = u32::from_le_bytes([bytes[*p], bytes[*p + 1], bytes[*p + 2], bytes[*p + 3]]);
            *p += 4;
            v
        };
        let read_wstr = |p: &mut usize| -> String {
            let mut units = Vec::new();
            loop {
                let u = read_u16(p);
                if u == 0 {
                    break;
                }
                units.push(u);
            }
            String::from_utf16(&units).expect("valid UTF-16 in DLGTEMPLATE")
        };
        let align_dword = |p: &mut usize| {
            while !(*p).is_multiple_of(4) {
                assert_eq!(bytes[*p], 0, "padding byte at offset {} must be 0", *p);
                *p += 1;
            }
        };

        let style = read_u32(&mut pos);
        let _ex_style = read_u32(&mut pos);
        let cdit = read_u16(&mut pos);
        let _x = read_u16(&mut pos);
        let _y = read_u16(&mut pos);
        let _cx = read_u16(&mut pos);
        let _cy = read_u16(&mut pos);
        assert_eq!(read_u16(&mut pos), 0, "no menu expected");
        assert_eq!(read_u16(&mut pos), 0, "default #32770 class expected");
        let title = read_wstr(&mut pos);
        assert_ne!(style & DS_SETFONT, 0, "DS_SETFONT must be set");
        let font_size = read_u16(&mut pos);
        let font_name = read_wstr(&mut pos);

        let mut items = Vec::with_capacity(usize::from(cdit));
        for _ in 0..cdit {
            align_dword(&mut pos);
            let offset = pos;
            assert_eq!(offset % 4, 0, "every DLGITEMTEMPLATE must be DWORD-aligned");
            let item_style = read_u32(&mut pos);
            let _item_ex_style = read_u32(&mut pos);
            let _ix = read_u16(&mut pos);
            let _iy = read_u16(&mut pos);
            let _icx = read_u16(&mut pos);
            let _icy = read_u16(&mut pos);
            let id = read_u16(&mut pos);
            assert_eq!(
                read_u16(&mut pos),
                0xFFFF,
                "predefined class marker expected"
            );
            let atom = read_u16(&mut pos);
            let text = read_wstr(&mut pos);
            assert_eq!(read_u16(&mut pos), 0, "no extra creation data expected");
            items.push(ParsedDlgItem {
                offset,
                style: item_style,
                id,
                atom,
                text,
            });
        }
        align_dword(&mut pos);
        assert_eq!(
            pos,
            bytes.len(),
            "entire DLGTEMPLATE buffer must be consumed cleanly"
        );
        ParsedDlgTemplate {
            style,
            title,
            font_size,
            font_name,
            items,
        }
    }

    #[test]
    fn recovery_dialog_template_parses_completely_with_alignment_defaults_noprefix_and_nuls() {
        const SS_NOPREFIX: u32 = 0x0080;
        const BS_DEFPUSHBUTTON: u32 = 0x0001;

        let bytes = build_recovery_dialog_template(
            "A sign-in was interrupted",
            "Body mentioning R&D Work",
            text::recovery_restore(),
            text::recovery_continue(),
        );
        assert_eq!(bytes.len() % 4, 0, "DLGTEMPLATE must be DWORD-aligned");
        let parsed = parse_dialog_template(&bytes);
        assert_eq!(parsed.title, "A sign-in was interrupted");
        assert_eq!(parsed.font_size, 9);
        assert_eq!(parsed.font_name, "Segoe UI");
        assert_eq!(parsed.items.len(), 3);

        // Item 0: Static body with SS_NOPREFIX so `&` is displayed literally.
        assert_eq!(parsed.items[0].atom, 0x0082);
        assert_ne!(
            parsed.items[0].style & SS_NOPREFIX,
            0,
            "Static body must set SS_NOPREFIX"
        );
        assert_eq!(parsed.items[0].text, "Body mentioning R&D Work");

        // Item 1: Default button (BS_DEFPUSHBUTTON) must be Restore (IDOK = 1).
        assert_eq!(parsed.items[1].atom, 0x0080);
        assert_eq!(parsed.items[1].id, 1);
        assert_eq!(
            parsed.items[1].style & BS_DEFPUSHBUTTON,
            BS_DEFPUSHBUTTON,
            "Restore must be the default button"
        );
        assert_eq!(parsed.items[1].text, text::recovery_restore());

        // Item 2: Secondary button must be Continue (IDNO = 7) and NOT default.
        assert_eq!(parsed.items[2].atom, 0x0080);
        assert_eq!(parsed.items[2].id, 7);
        assert_eq!(
            parsed.items[2].style & BS_DEFPUSHBUTTON,
            0,
            "Continue must never be the default button"
        );
        assert_eq!(parsed.items[2].text, text::recovery_continue());

        // Interior NULs in any string must be stripped so they never corrupt DLGTEMPLATE framing.
        let with_nuls = build_recovery_dialog_template(
            "Title\0Injected",
            "Body\0With\0&Nul",
            "Restore\0Now",
            "Continue\0Later",
        );
        let parsed_nuls = parse_dialog_template(&with_nuls);
        assert_eq!(parsed_nuls.title, "TitleInjected");
        assert_eq!(parsed_nuls.items.len(), 3);
        assert_eq!(parsed_nuls.items[0].text, "BodyWith&Nul");
        assert_eq!(parsed_nuls.items[1].text, "RestoreNow");
        assert_eq!(parsed_nuls.items[2].text, "ContinueLater");
    }

    #[test]
    fn recovery_command_result_accepts_only_bn_clicked() {
        const BN_CLICKED: usize = 0;
        const BN_DBLCLK: usize = 5;
        const BN_SETFOCUS: usize = 6;
        const BN_KILLFOCUS: usize = 7;
        const IDOK: usize = 1;
        const IDCANCEL: usize = 2;
        const IDNO: usize = 7;

        let make = |notify: usize, id: usize| (notify << 16) | id;
        assert_eq!(recovery_command_result(make(BN_CLICKED, IDNO)), Some(7));
        assert_eq!(recovery_command_result(make(BN_CLICKED, IDOK)), Some(2));
        assert_eq!(recovery_command_result(make(BN_CLICKED, IDCANCEL)), Some(2));
        assert_eq!(recovery_command_result(make(BN_CLICKED, 99)), None);
        assert_eq!(recovery_command_result(make(BN_SETFOCUS, IDNO)), None);
        assert_eq!(recovery_command_result(make(BN_KILLFOCUS, IDOK)), None);
        assert_eq!(recovery_command_result(make(BN_DBLCLK, IDNO)), None);
    }
}
