// Pre-UI user-facing texts shown in native Windows dialogs before the webview is ready.
// Kept in one place, in English. APP_NAME matches the window title in tauri.conf.json (the name from 1.1.0 on).
use std::path::Path;

pub const APP_NAME: &str = "Multi-Account Launcher for AI";
pub const CORRUPT_CONFIG_TITLE: &str = "Your cards could not be read";
pub const STARTUP_FAILED_TITLE: &str = APP_NAME;
pub const SELF_CHECK_TITLE: &str = APP_NAME;
const SELF_CHECK_NOTICE: &str = "A Claude update changed something";
const SELF_CHECK_DETAIL: &str = "Opening accounts still works. Some \"Not signed in\" labels may not show until the launcher is updated. Copy diagnostics (bottom-right) has the details.";

pub fn self_check_body() -> String {
    format!("{SELF_CHECK_NOTICE}\n\n{SELF_CHECK_DETAIL}")
}

pub fn corrupt_config_body(backup_path: &Path) -> String {
    format!(
        "The file that lists your cards was damaged, so the launcher started without them. \
Your accounts are safe: each one is still in its own folder.\n\n\
A copy of the damaged file is at: {}",
        backup_path.display()
    )
}

pub fn startup_failed_body(reason: &str) -> String {
    format!("Could not start the launcher.\n\n{reason}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn corrupt_config_notice_keeps_reassurance_and_backup_path() {
        let backup = PathBuf::from(
            r"C:\Users\JohnDoe\AppData\Roaming\claude-launcher-tauri-dev\config.json.corrupt-123",
        );
        let body = corrupt_config_body(&backup);
        assert!(body.contains("The file that lists your cards was damaged"));
        assert!(body.contains("Your accounts are safe: each one is still in its own folder."));
        assert!(body.contains(&format!(
            "A copy of the damaged file is at: {}",
            backup.display()
        )));
    }

    #[test]
    fn startup_failed_notice_includes_reason() {
        let body = startup_failed_body("Environment variable APPDATA is missing or empty");
        assert!(body.starts_with("Could not start the launcher."));
        assert!(body.contains("APPDATA"));
    }

    #[test]
    fn self_check_notice_matches_strings_self_check() {
        let body = self_check_body();
        assert!(body.contains("A Claude update changed something"));
        assert!(body.contains(
            "Opening accounts still works. Some \"Not signed in\" labels may not show until the launcher is updated. Copy diagnostics (bottom-right) has the details."
        ));
    }

    #[test]
    fn text_does_not_depend_on_other_modules() {
        let code = include_str!("text.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap_or("");
        assert!(!code.contains("crate::"));
    }
}
