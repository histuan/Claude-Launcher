use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::settings::Settings;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub label: Option<String>,
    pub email: Option<String>,
    pub real_name: Option<String>,
    pub photo: Option<String>,
    pub profile_dir: Option<String>,
    pub signed_in: Option<bool>,
    /// 1.4.0. Left out of config.json while nobody picked one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<CardColor>,
    /// When the launcher last opened it, in milliseconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_opened: Option<u64>,
}

/// Names only: the page knows how each one looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CardColor {
    Blue,
    Green,
    Yellow,
    Purple,
    Teal,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StartStep {
    Closing,
    Preparing,
    Opening,
}

/// The card a sign-in is for. Also saved in the sign-in marker, in the same shape 1.0.x writes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkerAccount {
    pub id: String,
    pub label: String,
    pub profile_dir: String,
    pub is_new: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub real_name: Option<String>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "phase", rename_all = "camelCase")]
pub enum SignInStatus {
    Starting {
        step: StartStep,
    },
    Waiting,
    Saving,
    Checking {
        #[serde(rename = "secondsLeft")]
        seconds_left: u32,
    },
    NotFound,
    Done {
        account: MarkerAccount,
    },
    NotSaved,
    Cancelled,
    Failed {
        #[serde(rename = "stashPath")]
        stash_path: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LauncherState {
    pub default_name: String,
    pub greeting_name: Option<String>,
    pub accounts: Vec<Account>,
    /// 2.0.0. Left out when Antigravity is not installed and has no cards.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub antigravity: Option<Vec<Account>>,
    pub photos: HashMap<String, String>,
    pub signed_out: Vec<String>,
    pub checking: Vec<String>,
    pub sign_in_available: bool,
    pub simulated: bool,
    pub sign_in_log: String,
    pub timings_log: String,
    pub sign_in: Option<SignInStatus>,
    pub version: String,
    /// 1.8.0: "en" or "pt", with the "system" setting already looked up.
    pub language: &'static str,
    pub settings: Settings,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ActionError {
    NotInstalled,
    LookupFailed,
    LaunchFailed,
    Running,
    Folder,
    NoWindow,
    CloseFailed,
    NoProfile,
    Pending,
    DefaultRunning,
    Reopened,
    ProfileInUse,
    Disk,
    NotSignedIn,
    Gone,
    Simulated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionResult {
    pub state: LauncherState,
    pub error: Option<ActionError>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum SignInTarget {
    New {
        label: String,
        email: String,
        #[serde(rename = "realName")]
        real_name: String,
    },
    Existing {
        #[serde(rename = "accountId")]
        account_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangelogContext {
    pub text: &'static str,
    pub version: String,
    pub last_seen_version: Option<String>,
    pub updated: bool,
    pub simulated: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn sample_launcher_state() -> LauncherState {
        LauncherState {
            default_name: "John".to_string(),
            greeting_name: None,
            accounts: vec![
                Account {
                    id: "main".to_string(),
                    label: None,
                    email: Some("johndoe@email.com".to_string()),
                    real_name: Some("John Doe".to_string()),
                    photo: None,
                    profile_dir: None,
                    signed_in: Some(true),
                    color: None,
                    last_opened: None,
                },
                Account {
                    id: "work".to_string(),
                    label: Some("Work".to_string()),
                    email: Some("john.work@email.com".to_string()),
                    real_name: Some("John Doe".to_string()),
                    photo: None,
                    profile_dir: Some("C:\\Users\\JohnDoe\\ClaudeProfiles\\work".to_string()),
                    signed_in: Some(true),
                    color: None,
                    last_opened: None,
                },
            ],
            antigravity: None,
            photos: HashMap::new(),
            signed_out: Vec::new(),
            checking: Vec::new(),
            sign_in_available: true,
            simulated: false,
            sign_in_log: "sign-in-check.log".to_string(),
            timings_log: "sign-in-timings.log".to_string(),
            sign_in: None,
            version: "1.0.5".to_string(),
            language: "en",
            settings: Settings::default(),
        }
    }

    #[test]
    fn launcher_state_json_has_exact_state_and_account_keys() {
        let value =
            serde_json::to_value(sample_launcher_state()).expect("LauncherState should serialize");

        let obj = value
            .as_object()
            .expect("LauncherState must be a JSON object");
        let actual_state_keys: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
        let expected_state_keys: BTreeSet<&str> = BTreeSet::from([
            "defaultName",
            "greetingName",
            "accounts",
            "photos",
            "signedOut",
            "checking",
            "signInAvailable",
            "simulated",
            "signInLog",
            "timingsLog",
            "signIn",
            "version",
            "language",
            "settings",
        ]);
        assert_eq!(actual_state_keys, expected_state_keys);

        let accounts = obj["accounts"]
            .as_array()
            .expect("accounts must be a JSON array");
        assert_eq!(accounts.len(), 2);

        let expected_account_keys: BTreeSet<&str> = BTreeSet::from([
            "id",
            "label",
            "email",
            "realName",
            "photo",
            "profileDir",
            "signedIn",
        ]);
        for account in accounts {
            let acc_obj = account.as_object().expect("Account must be a JSON object");
            let actual_account_keys: BTreeSet<&str> = acc_obj.keys().map(String::as_str).collect();
            assert_eq!(actual_account_keys, expected_account_keys);
        }

        assert_eq!(accounts[0]["id"], "main");
        assert!(accounts[0]["profileDir"].is_null());
        assert_eq!(accounts[1]["id"], "work");
        assert_eq!(obj["version"], "1.0.5");
    }

    #[test]
    fn sign_in_target_deserializes_both_variants_in_camel_case() {
        let new_target: SignInTarget = serde_json::from_str(
            r#"{"label":"Work","email":"johndoe@email.com","realName":"John Doe"}"#,
        )
        .expect("new target should deserialize");
        assert_eq!(
            new_target,
            SignInTarget::New {
                label: "Work".to_string(),
                email: "johndoe@email.com".to_string(),
                real_name: "John Doe".to_string(),
            }
        );

        let existing: SignInTarget = serde_json::from_str(r#"{"accountId":"work"}"#)
            .expect("existing target should deserialize");
        assert_eq!(
            existing,
            SignInTarget::Existing {
                account_id: "work".to_string(),
            }
        );
    }

    #[test]
    fn sign_in_status_serializes_nested_camel_case_fields() {
        let checking = serde_json::to_value(SignInStatus::Checking { seconds_left: 12 })
            .expect("checking should serialize");
        assert_eq!(checking["phase"], "checking");
        assert_eq!(checking["secondsLeft"], 12);

        let failed = serde_json::to_value(SignInStatus::Failed {
            stash_path: Some("stash".to_string()),
        })
        .expect("failed should serialize");
        assert_eq!(failed["phase"], "failed");
        assert_eq!(failed["stashPath"], "stash");
    }
}
