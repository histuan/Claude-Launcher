// Self-check after a Claude update (guard 9, matches src/core/selfCheck.ts):
// Quick no-account checks of what the launcher reads from Claude. Runs in the background after the
// cards are shown; result goes to log, config and diagnostics, and a calm native notice shows only
// for a new failure. Opening accounts never depends on it.
use std::collections::HashSet;

use crate::claude::cookies::claude_version;
use crate::store::{CachedClaude, ClaudeCheck};

const CHECKS: &[&str] = &[
    "exe",
    "mainProfile",
    "processQuery",
    "accountKeys",
    "cookieColumns",
];

/// Columns the card cookie check reads (`src-tauri/src/claude/cookies.rs`).
const COOKIE_COLUMNS: &[&str] = &[
    "name",
    "host_key",
    "expires_utc",
    "value",
    "encrypted_value",
];

fn missing_cookie_columns(columns: &[String]) -> Vec<&'static str> {
    COOKIE_COLUMNS
        .iter()
        .copied()
        .filter(|col| !columns.iter().any(|c| c == col))
        .collect()
}

pub trait SelfCheckDeps {
    /// Claude.exe found and exists on disk.
    fn exe(&mut self) -> Result<bool, String>;
    /// Main profile folder (already validated inside %LOCALAPPDATA%), or `None` when none found.
    fn main_profile(&mut self) -> Result<Option<String>, String>;
    /// Claude process query; `Err` means the query failed.
    fn process_query(&mut self) -> Result<(), String>;
    /// Account key names in the Main profile's `config.json` (names only).
    fn account_keys(&mut self, profile_dir: &str) -> Result<Vec<String>, String>;
    /// Whether that profile's cookie files ever held a session.
    fn ever_signed_in(&mut self, profile_dir: &str) -> Result<bool, String>;
    /// Columns of the `cookies` table in a closed profile's cookie DB; `Ok(None)` = every profile running (skipped).
    fn cookie_columns(&mut self) -> Result<Option<Vec<String>>, String>;
}

/// Names of the checks that failed, in `CHECKS` order (`[]` = all passed).
/// A check returning `Err` fails. A check with nothing to look at (`None`) is skipped and keeps its
/// result from `previous`.
pub fn run_self_check(deps: &mut impl SelfCheckDeps, previous: &[String]) -> Vec<String> {
    let mut failed: HashSet<&'static str> = HashSet::new();

    let mut record = |name: &'static str, outcome: Option<bool>| match outcome {
        Some(false) => {
            failed.insert(name);
        }
        None if previous.iter().any(|p| p == name) => {
            failed.insert(name);
        }
        _ => {}
    };

    let exe_ok = deps.exe().unwrap_or(false);
    record("exe", Some(exe_ok));

    let profile = deps.main_profile().ok().flatten();
    record("mainProfile", Some(profile.is_some()));

    let proc_ok = deps.process_query().is_ok();
    record("processQuery", Some(proc_ok));

    let keys_outcome = match profile.as_deref() {
        None => None,
        Some(dir) => match deps.ever_signed_in(dir) {
            Ok(false) => None,
            Ok(true) => Some(
                deps.account_keys(dir)
                    .map(|k| !k.is_empty())
                    .unwrap_or(false),
            ),
            Err(_) => Some(false),
        },
    };
    record("accountKeys", keys_outcome);

    let cols_outcome = match deps.cookie_columns() {
        Ok(None) => None,
        Ok(Some(cols)) => Some(missing_cookie_columns(&cols).is_empty()),
        Err(_) => Some(false),
    };
    record("cookieColumns", cols_outcome);

    CHECKS
        .iter()
        .copied()
        .filter(|name| failed.contains(name))
        .map(str::to_string)
        .collect()
}

/// Run on this start: never checked, Claude's version changed since the last check, or last check failed.
/// Without Claude there is nothing to check yet: it is not installed, and no update of it changed anything.
pub fn should_self_check(saved: Option<&ClaudeCheck>, version: Option<&str>) -> bool {
    match saved {
        None => version.is_some(),
        Some(check) => check.version.as_deref() != version || !check.failed.is_empty(),
    }
}

/// Show the calm notice only when a check fails now that did not fail last time.
pub fn should_notify(saved: Option<&ClaudeCheck>, failed: &[String]) -> bool {
    let before = saved.map(|c| c.failed.as_slice()).unwrap_or(&[]);
    failed.iter().any(|f| !before.iter().any(|b| b == f))
}

/// Claude changed since the last start (round 1 of the card checks uses the all-flip rule):
/// the cached exe is gone, or its version differs from the last self-check.
pub fn claude_changed_since(
    cached: Option<&CachedClaude>,
    check: Option<&ClaudeCheck>,
    exists: impl Fn(&str) -> bool,
) -> bool {
    let Some(app) = cached else {
        return false;
    };
    if !exists(&app.exe) {
        return true;
    }
    let current_ver = claude_version(&app.exe);
    let saved_ver = check.and_then(|c| c.version.as_deref());
    current_ver.as_deref() != saved_ver
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::fs;
    use std::path::PathBuf;

    struct FakeDeps {
        exe: Result<bool, String>,
        main_profile: Result<Option<String>, String>,
        process_query: Result<(), String>,
        account_keys: Result<Vec<String>, String>,
        ever_signed_in: Result<bool, String>,
        cookie_columns: Result<Option<Vec<String>>, String>,
    }

    impl FakeDeps {
        fn passing() -> Self {
            Self {
                exe: Ok(true),
                main_profile: Ok(Some(r"C:\d\claude_x".to_string())),
                process_query: Ok(()),
                account_keys: Ok(vec!["lastKnownAccountUuid".to_string()]),
                ever_signed_in: Ok(true),
                cookie_columns: Ok(Some(vec![
                    "name".to_string(),
                    "host_key".to_string(),
                    "expires_utc".to_string(),
                    "value".to_string(),
                    "encrypted_value".to_string(),
                    "path".to_string(),
                ])),
            }
        }
    }

    impl SelfCheckDeps for FakeDeps {
        fn exe(&mut self) -> Result<bool, String> {
            self.exe.clone()
        }
        fn main_profile(&mut self) -> Result<Option<String>, String> {
            self.main_profile.clone()
        }
        fn process_query(&mut self) -> Result<(), String> {
            self.process_query.clone()
        }
        fn account_keys(&mut self, _profile_dir: &str) -> Result<Vec<String>, String> {
            self.account_keys.clone()
        }
        fn ever_signed_in(&mut self, _profile_dir: &str) -> Result<bool, String> {
            self.ever_signed_in.clone()
        }
        fn cookie_columns(&mut self) -> Result<Option<Vec<String>>, String> {
            self.cookie_columns.clone()
        }
    }

    #[test]
    fn guard_9_names_each_broken_assumption_and_skips_when_nothing_to_read() {
        assert_eq!(
            run_self_check(&mut FakeDeps::passing(), &[]),
            Vec::<String>::new()
        );

        let mut all_running = FakeDeps::passing();
        all_running.cookie_columns = Ok(None);
        assert_eq!(run_self_check(&mut all_running, &[]), Vec::<String>::new());

        let mut broken = FakeDeps::passing();
        broken.exe = Ok(false);
        broken.process_query = Err("timeout".to_string());
        broken.account_keys = Ok(Vec::new());
        broken.cookie_columns = Ok(Some(vec!["name".to_string(), "host_key".to_string()]));
        assert_eq!(
            run_self_check(&mut broken, &[]),
            vec!["exe", "processQuery", "accountKeys", "cookieColumns"]
        );

        let mut no_main = FakeDeps::passing();
        no_main.main_profile = Ok(None);
        no_main.account_keys = Ok(Vec::new());
        assert_eq!(run_self_check(&mut no_main, &[]), vec!["mainProfile"]);

        assert_eq!(
            missing_cookie_columns(&["name".to_string(), "value".to_string()]),
            vec!["host_key", "expires_utc", "encrypted_value"]
        );
    }

    #[test]
    fn guard_9_never_signed_in_skips_account_keys_and_skipped_keeps_previous_result() {
        let mut never_signed_in = FakeDeps::passing();
        never_signed_in.account_keys = Ok(Vec::new());
        never_signed_in.ever_signed_in = Ok(false);
        assert_eq!(
            run_self_check(&mut never_signed_in, &[]),
            Vec::<String>::new()
        );
        assert_eq!(
            run_self_check(&mut never_signed_in, &["accountKeys".to_string()]),
            vec!["accountKeys"]
        );

        let mut all_running = FakeDeps::passing();
        all_running.cookie_columns = Ok(None);
        assert_eq!(
            run_self_check(
                &mut all_running,
                &["cookieColumns".to_string(), "exe".to_string()]
            ),
            vec!["cookieColumns"]
        );
    }

    #[test]
    fn guard_9_when_it_runs_and_when_it_shows_the_notice() {
        assert!(should_self_check(None, Some("4.23118.0.0")));
        assert!(!should_self_check(None, None), "first start without Claude");
        let clean = ClaudeCheck {
            version: Some("4.23118.0.0".to_string()),
            failed: Vec::new(),
        };
        assert!(!should_self_check(Some(&clean), Some("4.23118.0.0")));
        assert!(should_self_check(Some(&clean), Some("4.24000.0.0")));
        let failing = ClaudeCheck {
            version: Some("4.23118.0.0".to_string()),
            failed: vec!["accountKeys".to_string()],
        };
        assert!(should_self_check(Some(&failing), Some("4.23118.0.0")));

        assert!(!should_notify(None, &[]));
        assert!(should_notify(None, &["accountKeys".to_string()]));
        let prev_ak = ClaudeCheck {
            version: Some("a".to_string()),
            failed: vec!["accountKeys".to_string()],
        };
        assert!(!should_notify(Some(&prev_ak), &["accountKeys".to_string()]));
        assert!(should_notify(
            Some(&prev_ak),
            &["accountKeys".to_string(), "exe".to_string()]
        ));
        let prev_both = ClaudeCheck {
            version: Some("a".to_string()),
            failed: vec!["exe".to_string(), "accountKeys".to_string()],
        };
        assert!(!should_notify(
            Some(&prev_both),
            &["accountKeys".to_string()]
        ));
        let prev_exe = ClaudeCheck {
            version: Some("a".to_string()),
            failed: vec!["exe".to_string()],
        };
        assert!(should_notify(Some(&prev_exe), &["accountKeys".to_string()]));
        assert!(!should_notify(Some(&prev_exe), &[]));
    }

    #[test]
    fn claude_changed_since_detects_missing_exe_or_version_mismatch() {
        let exe = r"C:\Program Files\WindowsApps\Claude_5.1.0.0_x64__pzs8sxrjxfjjc\app\Claude.exe";
        let app = CachedClaude {
            exe: exe.to_string(),
            family: None,
        };
        let same = ClaudeCheck {
            version: Some("5.1.0.0".to_string()),
            failed: Vec::new(),
        };
        let older = ClaudeCheck {
            version: Some("4.23118.0.0".to_string()),
            failed: Vec::new(),
        };

        assert!(!claude_changed_since(None, None, |_| true));
        assert!(!claude_changed_since(Some(&app), Some(&same), |_| true));
        assert!(claude_changed_since(Some(&app), Some(&same), |_| false));
        assert!(claude_changed_since(Some(&app), Some(&older), |_| true));
        assert!(claude_changed_since(Some(&app), None, |_| true));
    }

    #[test]
    fn stored_claude_fixtures_have_all_required_cookie_columns() {
        let fixtures_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("test")
            .join("fixtures");
        let dirs: Vec<PathBuf> = fs::read_dir(&fixtures_root)
            .expect("read test/fixtures")
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                p.is_dir()
                    && p.file_name()
                        .and_then(|s| s.to_str())
                        .is_some_and(|n| n.starts_with("claude-"))
            })
            .collect();
        assert!(!dirs.is_empty());

        for dir in dirs {
            let raw = fs::read_to_string(dir.join("cookies-columns.json"))
                .expect("read cookies-columns.json");
            let v: Value = serde_json::from_str(&raw).expect("parse cookies-columns.json");
            let cols: Vec<String> = v["columns"]
                .as_array()
                .expect("columns array")
                .iter()
                .map(|c| c["name"].as_str().unwrap().to_string())
                .collect();
            assert!(
                missing_cookie_columns(&cols).is_empty(),
                "fixture {:?} missing columns: {:?}",
                dir.file_name(),
                missing_cookie_columns(&cols)
            );
        }
    }
}
