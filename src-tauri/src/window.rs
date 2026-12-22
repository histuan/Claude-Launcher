// Window lifecycle (cards_shown) and fixed external GitHub links.
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::accounts;

pub const REPO_URL: &str = "https://github.com/histuan/Claude-Launcher";
pub const RELEASES_URL: &str = "https://github.com/histuan/Claude-Launcher/releases";

pub struct WindowState {
    started: Instant,
    cards_shown_done: AtomicBool,
}

impl WindowState {
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
            cards_shown_done: AtomicBool::new(false),
        }
    }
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

#[tauri::command]
pub fn cards_shown(app: AppHandle, window: tauri::WebviewWindow, state: State<'_, WindowState>) {
    if !state.cards_shown_done.swap(true, Ordering::SeqCst) {
        let _ = window.show();
        let _ = window.set_focus();
        let elapsed = state.started.elapsed().as_millis();
        eprintln!("startup: cards shown: {elapsed} ms");
        accounts::refresh_windows_name_in_background(app);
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
}
