// Pre-UI user-facing texts shown in native Windows dialogs before the webview is ready.
// Kept in one place, in English. APP_NAME matches the window title in tauri.conf.json (the name from 1.1.0 on).
use std::path::Path;

pub const APP_NAME: &str = "Multi-Account Launcher for AI";
/// Same as in src/renderer/strings.ts.
pub const MAIN_ACCOUNT: &str = "Main";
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

/// How to put each set-aside folder back by hand.
fn move_back(folders: &[(String, Option<String>)]) -> String {
    let steps: Vec<String> = folders
        .iter()
        .map(|(folder, place)| match place {
            Some(place) => format!("Move this folder:\n{folder}\nto:\n{place}"),
            None => format!("Move this folder back to where it was:\n{folder}"),
        })
        .collect();
    format!(
        "To restore it, close Claude first. {}\n\nIf there is already a folder in that place, rename that one instead of \
deleting it.",
        steps.join("\n\n")
    )
}

pub const RECOVERY_RESTORE: &str = "Restore main profile";
pub const RECOVERY_CONTINUE: &str = "Continue sign-in";

/// Same words as `strings.recovery` in the interface. `can_continue` is true only when the Main
/// profile is proven to be set aside as a real folder; otherwise only Restore is offered.
pub fn sign_in_interrupted(card: &str, can_continue: bool) -> (&'static str, String) {
    let tail = if can_continue {
        "Restore it now, or continue the sign-in."
    } else {
        "Press OK to restore it now."
    };
    (
        "A sign-in was interrupted",
        format!(
            "The launcher closed while signing in to \u{201c}{card}\u{201d}. Your main Claude profile was set aside, \
not lost. {tail}"
        ),
    )
}

/// Same words as `strings.signIn.failed` in the interface. `unfinished`: the next start has something left to do.
pub fn sign_in_failed(set_aside: Option<&str>, unfinished: bool) -> (&'static str, String) {
    let body = match set_aside {
        Some(path) => format!(
            "Your main Claude profile is safe in:\n{path}\nOpen the launcher again to restore it."
        ),
        None if unfinished => {
            "Your main Claude profile is back in place. Open the launcher again to finish."
                .to_string()
        }
        None => "Your main Claude profile is back in place. Try again.".to_string(),
    };
    ("Could not finish the sign-in", body)
}

pub fn card_folder_unreachable(card: &str, set_aside: Option<&str>) -> (&'static str, String) {
    let main = match set_aside {
        Some(path) => format!("Your main Claude profile is safe in:\n{path}"),
        None => "Your main Claude profile is in its place.".to_string(),
    };
    (
        "Could not finish the sign-in",
        format!(
            "The launcher cannot reach the folder of the account being signed in:\n{card}\n\nIf it is on a drive that is \
disconnected, connect the drive and open the launcher again. Nothing was changed.\n\n{main}\n\nUntil then, your main \
account cannot be opened from the launcher."
        ),
    )
}

pub fn main_profile_not_found(slot: &str, set_aside: &str) -> (&'static str, String) {
    (
        "Your main Claude profile was not found",
        format!(
            "A sign-in was interrupted, and your main Claude profile is in neither of these folders:\n{slot}\n\
{set_aside}\n\nIf you moved it, put it back in the first one and open the launcher again. Nothing was changed."
        ),
    )
}

pub fn set_aside_without_marker(folders: &[(String, Option<String>)]) -> (&'static str, String) {
    (
        "Your main Claude profile was set aside",
        format!(
            "A sign-in did not finish, and the launcher has no record of it. Nothing was changed, and your main Claude \
profile is safe.\n\n{}\n\nUntil then, your main account cannot be opened from the launcher.",
            move_back(folders)
        ),
    )
}

pub fn set_aside_unknown(reason: &str) -> (&'static str, String) {
    (
        "Could not check your main Claude profile",
        format!(
            "The launcher could not check whether an unfinished sign-in left your main Claude profile set aside:\n{reason}\n\n\
Nothing was changed. Your main account cannot be opened from the launcher until this is solved."
        ),
    )
}

/// `folders`: None when the launcher could not look for them.
pub fn unreadable_marker(
    marker: &Path,
    folders: Option<&[(String, Option<String>)]>,
) -> (&'static str, String) {
    let place = match folders {
        None => "It could not check whether your main Claude profile is set aside.".to_string(),
        Some([]) => "Your main Claude profile was not found set aside.".to_string(),
        Some(folders) => format!(
            "Your main Claude profile was set aside. {}",
            move_back(folders)
        ),
    };
    (
        "A sign-in did not finish",
        format!(
            "The launcher could not read its record of a sign-in. Nothing was changed.\n\n{place}\n\nWhen your main Claude \
profile is in its place, delete this record and open the launcher again:\n{}\n\nUntil then, your main account cannot \
be opened from the launcher.",
            marker.display()
        ),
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
