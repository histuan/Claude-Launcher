// Window creation, navigation lock, 5 s fallback visibility, single-instance reveal,
// native Windows startup/corrupt notices, and fixed external GitHub links.
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde::Deserialize;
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
            text::CORRUPT_CONFIG_TITLE,
            &text::corrupt_config_body(&backup),
        );
    }
}

fn show_corrupt_notice_async(backup: PathBuf) {
    let _ = std::thread::Builder::new()
        .name("corrupt-config-notice".to_string())
        .spawn(move || {
            show_warning_box(
                text::CORRUPT_CONFIG_TITLE,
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
pub fn create_main_window(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let win_cfg = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == "main")
        .ok_or_else(|| tauri::Error::WindowNotFound)?
        .clone();

    let win = WebviewWindowBuilder::from_config(app, &win_cfg)?
        .on_navigation(is_allowed_navigation)
        .on_new_window(|_url, _features| NewWindowResponse::Deny)
        .build()?;

    dwm::style_titlebar(&win, true, (0x26, 0x26, 0x24), (0xF5, 0xF4, 0xEE));
    app.state::<WindowState>().record_window_created();

    let handle = app.clone();
    let _ = std::thread::Builder::new()
        .name("window-show-fallback".to_string())
        .spawn(move || {
            std::thread::sleep(FALLBACK_SHOW_DELAY);
            show_fallback_if_still_hidden(&handle);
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
    fn title_bar_colours_are_six_hex_digits() {
        assert_eq!(parse_hex("#262624"), Some((0x26, 0x26, 0x24)));
        for bad in ["262624", "#26262", "#2626244", "#26262g", "#ééé", ""] {
            assert_eq!(parse_hex(bad), None, "{bad}");
        }
    }
}
