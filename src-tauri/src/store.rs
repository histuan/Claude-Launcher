// Launcher config (JSON in userData) and card photos (userData/photos/<id>.png).
// Format-compatible with src/core/config.ts, src/main/configStore.ts, src/core/details.ts and src/main/photos.ts.
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::{Account, CardColor, MarkerAccount};
use crate::claude::{same_path, win32_join};
use crate::settings::Settings;

/// The launcher's folder in %APPDATA%, the same one 1.0.x uses. A debug build has its own: running one never touches the
/// cards of the installed launcher.
pub const DATA_DIR_NAME: &str = if cfg!(debug_assertions) {
    "claude-launcher-tauri-dev"
} else {
    "claude-launcher"
};

pub const CONFIG_VERSION: u32 = 1;
const ANTIGRAVITY_FIRST: &str = "antigravity-main";
pub const MAX_NAME_LENGTH: usize = 40;
pub const MAX_EMAIL_LENGTH: usize = 254;
pub const MAX_REAL_NAME_LENGTH: usize = 60;

const PHOTO_PREFIX: &str = "data:image/png;base64,";
const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
const PHOTO_MAX_SIDE: u32 = 1024;
const PHOTO_MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedClaude {
    pub exe: String,
    pub family: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeCheck {
    pub version: Option<String>,
    pub failed: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LauncherConfig {
    pub version: u32,
    pub greeting_name: Option<String>,
    pub accounts: Vec<Account>,
    /// Google Antigravity accounts, in the same shape. The first one is the account it opens by itself.
    #[serde(skip_serializing_if = "only_first")]
    pub antigravity: Vec<Account>,
    pub claude_app: Option<CachedClaude>,
    pub windows_name: Option<String>,
    pub default_profile: Option<String>,
    pub known_update: Option<String>,
    pub claude_check: Option<ClaudeCheck>,
    pub last_seen_version: Option<String>,
    #[serde(skip_serializing_if = "Settings::is_default")]
    pub settings: Settings,
}

/// Nobody added or changed anything there.
fn only_first(antigravity: &[Account]) -> bool {
    matches!(antigravity, [first] if *first == first_account(&first.id))
}

/// Ids are unique across the two apps, so an id alone says which card it is.
impl LauncherConfig {
    pub fn find(&self, id: &str) -> Option<&Account> {
        self.all_accounts().find(|a| a.id == id)
    }

    pub fn all_accounts(&self) -> impl Iterator<Item = &Account> {
        self.accounts.iter().chain(&self.antigravity)
    }

    /// Whether the launcher opened the account of this folder after it was last signed in.
    pub fn opened_since_sign_in(&self, profile_dir: &str) -> bool {
        self.accounts
            .iter()
            .any(|a| a.profile_dir.as_deref() == Some(profile_dir) && a.last_opened.is_some())
    }

    pub fn saved_signed_out(&self, profile_dir: &str) -> bool {
        self.accounts
            .iter()
            .any(|a| a.profile_dir.as_deref() == Some(profile_dir) && a.signed_in == Some(false))
    }

    pub fn is_antigravity(&self, id: &str) -> bool {
        self.antigravity.iter().any(|a| a.id == id)
    }

    fn find_mut(&mut self, id: &str) -> Option<&mut Account> {
        self.accounts
            .iter_mut()
            .chain(&mut self.antigravity)
            .find(|a| a.id == id)
    }

    /// The cards that are on screen together with this one.
    fn siblings_mut(&mut self, id: &str) -> &mut Vec<Account> {
        if self.is_antigravity(id) {
            &mut self.antigravity
        } else {
            &mut self.accounts
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Details {
    pub email: String,
    pub real_name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailsError {
    EmailMissing,
    EmailInvalid,
}

#[derive(Debug)]
pub enum StoreError {
    MissingEnv(&'static str),
    InvalidConfig(String),
    Io(io::Error),
    Serialize(serde_json::Error),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingEnv(name) => write!(f, "Environment variable {name} is missing or empty"),
            Self::InvalidConfig(msg) => write!(f, "{msg}"),
            Self::Io(err) => write!(f, "{err}"),
            Self::Serialize(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<io::Error> for StoreError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<serde_json::Error> for StoreError {
    fn from(err: serde_json::Error) -> Self {
        Self::Serialize(err)
    }
}

/// Resolves the launcher data folder from %APPDATA% (the single place reading APPDATA).
pub fn data_dir() -> Result<PathBuf, StoreError> {
    let appdata = std::env::var("APPDATA").ok();
    data_dir_from_env(appdata.as_deref())
}

pub fn data_dir_from_env(appdata: Option<&str>) -> Result<PathBuf, StoreError> {
    let base = appdata
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or(StoreError::MissingEnv("APPDATA"))?;
    Ok(PathBuf::from(base).join(DATA_DIR_NAME))
}

pub fn is_main(account: &Account) -> bool {
    account.profile_dir.is_none()
}

fn default_main_account() -> Account {
    first_account("main")
}

/// The first card of an app: the account it opens with no flags.
fn first_account(id: &str) -> Account {
    Account {
        id: id.to_string(),
        label: None,
        email: None,
        real_name: None,
        photo: None,
        profile_dir: None,
        signed_in: None,
        color: None,
        last_opened: None,
    }
}

pub fn default_config() -> LauncherConfig {
    LauncherConfig {
        version: CONFIG_VERSION,
        greeting_name: None,
        accounts: vec![default_main_account()],
        antigravity: vec![first_account(ANTIGRAVITY_FIRST)],
        claude_app: None,
        windows_name: None,
        default_profile: None,
        known_update: None,
        claude_check: None,
        last_seen_version: None,
        settings: Settings::default(),
    }
}

fn is_demo_id(id: &str) -> bool {
    id == "demo-work" || id == "demo-college"
}

fn text(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_string)
}

fn text_non_empty(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Matches `/\\WindowsApps\\[^\\]+\\(?:[^\\]+\\)*Claude\.exe$/i` without `..` segments.
fn is_valid_claude_exe(exe: &str) -> bool {
    if exe.split(['\\', '/']).any(|seg| seg == "..") {
        return false;
    }
    let segs: Vec<&str> = exe.split('\\').collect();
    if segs.len() < 4 {
        return false;
    }
    if !segs[segs.len() - 1].eq_ignore_ascii_case("Claude.exe") {
        return false;
    }
    segs.iter().enumerate().skip(1).any(|(i, seg)| {
        seg.eq_ignore_ascii_case("WindowsApps")
            && i + 2 < segs.len()
            && segs[i + 1..].iter().all(|part| !part.is_empty())
    })
}

fn parse_cached_claude(value: Option<&Value>) -> Option<CachedClaude> {
    let obj = value.and_then(Value::as_object)?;
    let exe = obj.get("exe").and_then(Value::as_str)?;
    if !is_valid_claude_exe(exe) {
        return None;
    }
    Some(CachedClaude {
        exe: exe.to_string(),
        family: text_non_empty(obj.get("family")),
    })
}

fn parse_claude_check(value: Option<&Value>) -> Option<ClaudeCheck> {
    let obj = value.and_then(Value::as_object)?;
    let failed = obj
        .get("failed")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    Some(ClaudeCheck {
        version: text_non_empty(obj.get("version")),
        failed,
    })
}

/// Trims whitespace and caps at MAX_NAME_LENGTH Unicode scalar values (never splits an emoji).
pub fn clean_name(value: Option<&str>) -> Option<String> {
    let capped: String = value
        .unwrap_or("")
        .trim()
        .chars()
        .take(MAX_NAME_LENGTH)
        .collect();
    let capped = capped.trim_end(); // the cut can leave a space
    (!capped.is_empty()).then(|| capped.to_string())
}

/// Validates JSON read from disk. Returns Err when the root is not a config object at all.
pub fn parse_config(raw: &Value) -> Result<LauncherConfig, StoreError> {
    let data = raw
        .as_object()
        .ok_or_else(|| StoreError::InvalidConfig("Config is not an object".to_string()))?;
    let items = data
        .get("accounts")
        .and_then(Value::as_array)
        .ok_or_else(|| StoreError::InvalidConfig("Config has no accounts list".to_string()))?;

    let mut seen: HashSet<String> = HashSet::new();
    let (main, others) = parse_accounts(items, &mut seen);
    let mut accounts = Vec::with_capacity(1 + others.len());
    accounts.push(main.unwrap_or_else(default_main_account));
    accounts.extend(others);

    let items = data.get("antigravity").and_then(Value::as_array);
    let (first, others) = parse_accounts(items.map_or(&[], Vec::as_slice), &mut seen);
    let first = first.unwrap_or_else(|| {
        first_account(&free_id(ANTIGRAVITY_FIRST, |id| {
            !seen.contains(id) && others.iter().all(|a| a.id != id)
        }))
    });
    let mut antigravity = vec![first];
    antigravity.extend(others);

    let last_seen_version = data
        .get("lastSeenVersion")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    Ok(LauncherConfig {
        version: CONFIG_VERSION,
        greeting_name: clean_name(data.get("greetingName").and_then(Value::as_str)),
        accounts,
        antigravity,
        claude_app: parse_cached_claude(data.get("claudeApp")),
        windows_name: text(data.get("windowsName")),
        default_profile: text_non_empty(data.get("defaultProfile")),
        known_update: text_non_empty(data.get("knownUpdate")),
        claude_check: parse_claude_check(data.get("claudeCheck")),
        last_seen_version,
        settings: Settings::parse(data.get("settings")),
    })
}

/// The first card (no folder of its own) and the others, without repeated ids.
fn parse_accounts(items: &[Value], seen: &mut HashSet<String>) -> (Option<Account>, Vec<Account>) {
    let mut main: Option<Account> = None;
    let mut others: Vec<Account> = Vec::new();
    for item in items {
        let Some(a) = item.as_object() else { continue };
        let Some(id) = text_non_empty(a.get("id")) else {
            continue;
        };
        if seen.contains(&id) || is_demo_id(&id) {
            continue;
        }
        let account = Account {
            id: id.clone(),
            label: text(a.get("label")),
            email: text(a.get("email")),
            real_name: text(a.get("realName")),
            photo: text(a.get("photo")),
            profile_dir: text(a.get("profileDir")),
            signed_in: a.get("signedIn").and_then(Value::as_bool),
            color: a.get("color").and_then(|v| CardColor::deserialize(v).ok()),
            last_opened: a.get("lastOpened").and_then(Value::as_u64),
        };
        if is_main(&account) {
            if main.is_some() {
                continue;
            }
            main = Some(account);
        } else {
            others.push(account);
        }
        seen.insert(id);
    }
    (main, others)
}

fn parse_hex4(bytes: &[u8]) -> Option<u16> {
    if bytes.len() < 4 {
        return None;
    }
    let mut val = 0u16;
    for &b in &bytes[..4] {
        let digit = match b {
            b'0'..=b'9' => (b - b'0') as u16,
            b'a'..=b'f' => (b - b'a' + 10) as u16,
            b'A'..=b'F' => (b - b'A' + 10) as u16,
            _ => return None,
        };
        val = (val << 4) | digit;
    }
    Some(val)
}

/// Replaces unpaired UTF-16 surrogate escapes (`\uD800`..`\uDFFF`) inside JSON strings with `\ufffd`.
/// Leaves escaped backslashes (`\\ud83d`) and valid surrogate pairs (`\ud83d\ude80`) intact.
fn repair_lone_surrogates(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut changed = false;
    let mut in_string = false;
    let mut i = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if !in_string {
            if b == b'"' {
                in_string = true;
            }
            let ch = raw[i..].chars().next()?;
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }

        if b == b'"' {
            in_string = false;
            out.push('"');
            i += 1;
            continue;
        }

        if b == b'\\' {
            if i + 1 >= bytes.len() {
                out.push('\\');
                i += 1;
                continue;
            }
            if bytes[i + 1] == b'u' {
                if let Some(code) = parse_hex4(&bytes[i + 2..]) {
                    let is_high = (0xD800..=0xDBFF).contains(&code);
                    let is_low = (0xDC00..=0xDFFF).contains(&code);
                    if is_high {
                        let paired_low = i + 12 <= bytes.len()
                            && bytes[i + 6] == b'\\'
                            && bytes[i + 7] == b'u'
                            && parse_hex4(&bytes[i + 8..])
                                .is_some_and(|low| (0xDC00..=0xDFFF).contains(&low));
                        if paired_low {
                            out.push_str(&raw[i..i + 12]);
                            i += 12;
                        } else {
                            out.push_str("\\ufffd");
                            changed = true;
                            i += 6;
                        }
                        continue;
                    }
                    if is_low {
                        out.push_str("\\ufffd");
                        changed = true;
                        i += 6;
                        continue;
                    }
                    out.push_str(&raw[i..i + 6]);
                    i += 6;
                    continue;
                }
            }
            // Consume `\\`, `\"`, `\n`, etc. as a unit so `\\ud83d` is never mistaken for `\ud83d`.
            let next_ch = raw[i + 1..].chars().next()?;
            out.push('\\');
            out.push(next_ch);
            i += 1 + next_ch.len_utf8();
            continue;
        }

        let ch = raw[i..].chars().next()?;
        out.push(ch);
        i += ch.len_utf8();
    }

    changed.then_some(out)
}

pub fn parse_config_str(raw: &str) -> Result<LauncherConfig, StoreError> {
    let value: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(orig_err) => {
            let Some(repaired) = repair_lone_surrogates(raw) else {
                return Err(StoreError::Serialize(orig_err));
            };
            serde_json::from_str(&repaired).map_err(|_| StoreError::Serialize(orig_err))?
        }
    };
    parse_config(&value)
}

pub fn serialize_config(cfg: &LauncherConfig) -> Result<String, StoreError> {
    let mut json = serde_json::to_string_pretty(cfg)?;
    json.push('\n');
    Ok(json)
}

fn is_valid_email(mail: &str) -> bool {
    if mail.chars().count() > MAX_EMAIL_LENGTH || mail.chars().any(char::is_whitespace) {
        return false;
    }
    let Some((local, domain)) = mail.split_once('@') else {
        return false;
    };
    if local.is_empty() || domain.is_empty() || domain.contains('@') {
        return false;
    }
    let mut parts = domain.split('.');
    let Some(first) = parts.next() else {
        return false;
    };
    let Some(second) = parts.next() else {
        return false;
    };
    !first.is_empty() && !second.is_empty() && parts.all(|part| !part.is_empty())
}

/// Validates account details (matches src/core/details.ts).
pub fn check_details(email: &str, real_name: &str) -> Result<Details, DetailsError> {
    let mail = email.trim();
    if mail.is_empty() {
        return Err(DetailsError::EmailMissing);
    }
    if !is_valid_email(mail) {
        return Err(DetailsError::EmailInvalid);
    }
    let capped: String = real_name
        .trim()
        .chars()
        .take(MAX_REAL_NAME_LENGTH)
        .collect();
    let clean_real = capped.trim();
    Ok(Details {
        email: mail.to_string(),
        real_name: if clean_real.is_empty() {
            None
        } else {
            Some(clean_real.to_string())
        },
    })
}

pub fn set_greeting_name(cfg: &LauncherConfig, name: Option<&str>) -> LauncherConfig {
    let mut next = cfg.clone();
    next.greeting_name = clean_name(name);
    next
}

/// Empty name: Main goes back to its default text (None); other accounts keep their name.
pub fn rename_account(cfg: &LauncherConfig, id: &str, label: &str) -> LauncherConfig {
    let mut next = cfg.clone();
    if let Some(account) = next.find_mut(id) {
        let name = clean_name(Some(label));
        if name.is_some() || is_main(account) {
            account.label = name;
        }
    }
    next
}

/// None = back to the launcher's own color.
pub fn set_color(cfg: &LauncherConfig, id: &str, color: Option<CardColor>) -> LauncherConfig {
    let mut next = cfg.clone();
    if let Some(account) = next.find_mut(id) {
        account.color = color;
    }
    next
}

pub fn set_last_opened(cfg: &LauncherConfig, id: &str, at: u64) -> LauncherConfig {
    let mut next = cfg.clone();
    if let Some(account) = next.find_mut(id) {
        account.last_opened = Some(at);
    }
    next
}

/// Puts an extra account in another place. Main is always the first card, so nothing goes before it.
pub fn move_account(cfg: &LauncherConfig, id: &str, to: usize) -> LauncherConfig {
    let mut next = cfg.clone();
    let cards = next.siblings_mut(id);
    if let Some(from) = cards.iter().position(|a| a.id == id && !is_main(a)) {
        let account = cards.remove(from);
        let to = to.max(1).min(cards.len());
        cards.insert(to, account);
    }
    next
}

/// "Edit details" (any card, Main included). An invalid e-mail leaves the config unchanged.
pub fn set_details(cfg: &LauncherConfig, id: &str, email: &str, real_name: &str) -> LauncherConfig {
    let Ok(details) = check_details(email, real_name) else {
        return cfg.clone();
    };
    let mut next = cfg.clone();
    if let Some(account) = next.find_mut(id) {
        account.email = Some(details.email);
        account.real_name = details.real_name;
    }
    next
}

/// Photo file name in userData/photos (None = back to the initial).
pub fn set_photo(cfg: &LauncherConfig, id: &str, photo: Option<&str>) -> LauncherConfig {
    let mut next = cfg.clone();
    if let Some(account) = next.find_mut(id) {
        account.photo = photo.map(str::to_string);
    }
    next
}

pub fn set_known_update(cfg: &LauncherConfig, version: Option<&str>) -> LauncherConfig {
    LauncherConfig {
        known_update: version.map(str::to_string),
        ..cfg.clone()
    }
}

pub fn set_last_seen_version(cfg: &LauncherConfig, version: Option<&str>) -> LauncherConfig {
    let clean = version
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if cfg.last_seen_version == clean {
        return cfg.clone();
    }
    let mut next = cfg.clone();
    next.last_seen_version = clean;
    next
}

pub fn set_windows_name(cfg: &LauncherConfig, name: Option<&str>) -> LauncherConfig {
    let next_name = name.map(str::to_string);
    if cfg.windows_name == next_name {
        return cfg.clone();
    }
    let mut next = cfg.clone();
    next.windows_name = next_name;
    next
}

pub fn set_claude_app(cfg: &LauncherConfig, app: CachedClaude) -> LauncherConfig {
    if cfg.claude_app.as_ref() == Some(&app) {
        return cfg.clone();
    }
    let mut next = cfg.clone();
    next.claude_app = Some(app);
    next
}

/// Removes an extra account from config; never removes Main (`profile_dir: None`).
pub fn remove_account(cfg: &LauncherConfig, id: &str) -> LauncherConfig {
    let mut next = cfg.clone();
    next.siblings_mut(id).retain(|a| a.id != id || is_main(a));
    next
}

/// Folder-safe id from the card name: ASCII letters, digits and dashes.
fn slug_for(label: &str) -> String {
    let plain = icu_normalizer::DecomposingNormalizerBorrowed::new_nfkd().normalize(label);
    let mut slug = String::new();
    for c in plain.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !('\u{300}'..='\u{36f}').contains(&c) && !slug.is_empty() && !slug.ends_with('-')
        {
            slug.push('-');
        }
    }
    slug.truncate(30);
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() { "account" } else { slug }.to_string()
}

/// An id that an extra account can have: never Main, the demo cards or a Windows device name.
pub fn is_extra_account_id(id: &str) -> bool {
    is_account_id(id) && id != "main" && !is_demo_id(id) && !is_windows_device(id)
}

/// Windows device names cannot be folder names.
fn is_windows_device(id: &str) -> bool {
    matches!(id, "con" | "prn" | "aux" | "nul")
        || (id.len() == 4
            && (id.starts_with("com") || id.starts_with("lpt"))
            && id.ends_with(|c: char| c.is_ascii_digit()))
}

/// The name itself, or the name and the first number that is free.
fn free_id(base: &str, free: impl Fn(&str) -> bool) -> String {
    std::iter::once(base.to_string())
        .chain((2..).map(|n| format!("{base}-{n}")))
        .find(|id| free(id))
        .expect("some number is free")
}

/// New account with its own profile folder. `folder_taken` skips ids whose folder is already on the disk.
/// None for an empty name.
pub fn add_account(
    cfg: &LauncherConfig,
    label: &str,
    user_profile: &str,
    folder_taken: impl Fn(&str) -> bool,
) -> Option<(LauncherConfig, Account)> {
    let account = new_account(cfg, label, |id| {
        let dir = win32_join(user_profile, &format!(r"ClaudeProfiles\{id}"));
        (!folder_taken(&dir)).then_some(dir)
    })?;
    let mut next = cfg.clone();
    next.accounts.push(account.clone());
    Some((next, account))
}

/// `dir_for` gives the folder of an id, or None when that id cannot be used.
fn new_account(
    cfg: &LauncherConfig,
    label: &str,
    dir_for: impl Fn(&str) -> Option<String>,
) -> Option<Account> {
    let name = clean_name(Some(label))?;
    let id = free_id(&slug_for(&name), |id| {
        !cfg.all_accounts().any(|a| a.id.eq_ignore_ascii_case(id))
            && is_extra_account_id(id)
            && dir_for(id).is_some()
    });
    Some(Account {
        profile_dir: dir_for(&id),
        label: Some(name),
        ..first_account(&id)
    })
}

/// New Antigravity account, in a folder of `root`. None for an empty name.
pub fn add_antigravity(
    cfg: &LauncherConfig,
    label: &str,
    details: Details,
    root: &str,
    folder_taken: impl Fn(&str) -> bool,
) -> Option<(LauncherConfig, String)> {
    let account = new_account(cfg, label, |id| {
        let dir = win32_join(root, id);
        (!folder_taken(&dir)).then_some(dir)
    })?;
    let id = account.id.clone();
    let mut next = cfg.clone();
    next.antigravity.push(Account {
        email: Some(details.email),
        real_name: details.real_name,
        ..account
    });
    Some((next, id))
}

/// A new card of either app with only its name, signed out. None for an empty name.
pub fn add_card(
    cfg: &LauncherConfig,
    antigravity: bool,
    label: &str,
    user_profile: &str,
    folder_taken: impl Fn(&str) -> bool,
) -> Option<(LauncherConfig, String)> {
    let (folder, signed_in) = if antigravity {
        (crate::antigravity::PROFILES_FOLDER, None)
    } else {
        ("ClaudeProfiles", Some(false))
    };
    let account = new_account(cfg, label, |id| {
        let dir = win32_join(user_profile, &format!(r"{folder}\{id}"));
        (!folder_taken(&dir)).then_some(dir)
    })?;
    let id = account.id.clone();
    let mut next = cfg.clone();
    let cards = if antigravity {
        &mut next.antigravity
    } else {
        &mut next.accounts
    };
    cards.push(Account {
        signed_in,
        ..account
    });
    Some((next, id))
}

/// A card for an account folder that has none. Nothing changes when it already has one.
pub fn adopt_antigravity(cfg: &LauncherConfig, folder: &str, dir: &str) -> LauncherConfig {
    let mut next = cfg.clone();
    let known = |a: &Account| {
        a.profile_dir
            .as_deref()
            .is_some_and(|d| same_path(d) == same_path(dir))
    };
    if !cfg.antigravity.iter().any(known) {
        next.antigravity
            .extend(new_account(cfg, folder, |_| Some(dir.to_string())));
    }
    next
}

/// After a sign-in: the card is there, once, and signed in. A card that is missing is added even for "Sign in again"
/// (its config may have been damaged meanwhile): a signed-in folder never stays without a card.
pub fn after_sign_in(cfg: &LauncherConfig, account: &MarkerAccount) -> LauncherConfig {
    if cfg.accounts.iter().any(|a| a.id == account.id) {
        let mut next = set_signed_in(cfg, &account.id, Some(true));
        if let Some(card) = next.find_mut(&account.id) {
            card.last_opened = None; // opened_since_sign_in
        }
        return next;
    }
    let details = check_details(
        account.email.as_deref().unwrap_or(""),
        account.real_name.as_deref().unwrap_or(""),
    )
    .ok();
    let mut next = cfg.clone();
    next.accounts.push(Account {
        id: account.id.clone(),
        label: Some(account.label.clone()),
        email: details.as_ref().map(|d| d.email.clone()),
        real_name: details.and_then(|d| d.real_name),
        photo: None,
        profile_dir: Some(account.profile_dir.clone()),
        signed_in: Some(true),
        color: None,
        last_opened: None,
    });
    next
}

/// Updates the saved `signedIn` state for an existing extra account.
/// Checking existence and updating happen inside the same `ConfigStore::update` transaction,
/// so a delayed background check can never write state for an already-removed account.
pub fn set_signed_in(cfg: &LauncherConfig, id: &str, signed_in: Option<bool>) -> LauncherConfig {
    let Some(idx) = cfg.accounts.iter().position(|a| a.id == id) else {
        return cfg.clone();
    };
    if is_main(&cfg.accounts[idx]) || cfg.accounts[idx].signed_in == signed_in {
        return cfg.clone();
    }
    let mut next = cfg.clone();
    next.accounts[idx].signed_in = signed_in;
    next
}

pub fn set_default_profile(cfg: &LauncherConfig, profile: Option<&str>) -> LauncherConfig {
    let clean = profile
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if cfg.default_profile == clean {
        return cfg.clone();
    }
    let mut next = cfg.clone();
    next.default_profile = clean;
    next
}

pub fn set_claude_check(cfg: &LauncherConfig, check: ClaudeCheck) -> LauncherConfig {
    if cfg.claude_check.as_ref() == Some(&check) {
        return cfg.clone();
    }
    let mut next = cfg.clone();
    next.claude_check = Some(check);
    next
}

// ---------- Card photos (matches src/main/photos.ts) ----------

/// A plain account id (`^[a-z0-9][a-z0-9-]*$`), as `add_account` makes them: never something that could be a path.
pub fn is_account_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// `<id>.png` for a plain account id; None for anything that could be a path.
pub fn photo_file_name(id: &str) -> Option<String> {
    is_account_id(id).then(|| format!("{id}.png"))
}

/// Decodes a PNG data URL from the renderer; returns None unless it is a valid square PNG <= 1024 px and <= 2 MB.
pub fn decode_photo(data_url: &str) -> Option<Vec<u8>> {
    let encoded = data_url.strip_prefix(PHOTO_PREFIX)?;
    if data_url.len() > (PHOTO_MAX_BYTES * 4) / 3 + PHOTO_PREFIX.len() + 4 {
        return None;
    }
    let buf = BASE64.decode(encoded).ok()?;
    if buf.len() > PHOTO_MAX_BYTES || buf.len() < 24 {
        return None;
    }
    if buf[0..8] != PNG_SIGNATURE || &buf[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([buf[16], buf[17], buf[18], buf[19]]);
    let height = u32::from_be_bytes([buf[20], buf[21], buf[22], buf[23]]);
    (width > 0 && width == height && width <= PHOTO_MAX_SIDE).then_some(buf)
}

pub fn save_photo(dir: &Path, id: &str, data_url: &str) -> io::Result<Option<String>> {
    let (Some(name), Some(bytes)) = (photo_file_name(id), decode_photo(data_url)) else {
        return Ok(None);
    };
    write_bytes_atomic(&dir.join(&name), &bytes)?;
    Ok(Some(name))
}

pub fn read_photo(dir: &Path, file_name: &str) -> Option<String> {
    let id = file_name.strip_suffix(".png")?;
    if photo_file_name(id).as_deref() != Some(file_name) {
        return None;
    }
    let bytes = fs::read(dir.join(file_name)).ok()?;
    let url = format!("{PHOTO_PREFIX}{}", BASE64.encode(&bytes));
    decode_photo(&url)?;
    Some(url)
}

pub fn delete_photo(dir: &Path, id: &str) -> io::Result<()> {
    let Some(name) = photo_file_name(id) else {
        return Ok(());
    };
    // The copy a desktop shortcut uses (shortcuts.rs); without it Windows shows a plain icon.
    let _ = fs::remove_file(dir.join(format!("{id}.ico")));
    match fs::remove_file(dir.join(name)) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

pub fn load_all_photos<'a>(
    dir: &Path,
    accounts: impl IntoIterator<Item = &'a Account>,
) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for account in accounts {
        if let Some(file_name) = account.photo.as_deref() {
            if let Some(url) = read_photo(dir, file_name) {
                map.insert(account.id.clone(), url);
            }
        }
    }
    map
}

// ---------- Atomic file writes & ConfigStore ----------

fn temp_path_for(target: &Path) -> PathBuf {
    let mut os: OsString = target.as_os_str().to_os_string();
    os.push(".tmp");
    PathBuf::from(os)
}

fn corrupt_backup_path(target: &Path) -> PathBuf {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let mut os: OsString = target.as_os_str().to_os_string();
    os.push(format!(".corrupt-{ms}"));
    let candidate = PathBuf::from(os);
    if !candidate.exists() {
        return candidate;
    }
    for n in 1u32..1000 {
        let mut alt: OsString = target.as_os_str().to_os_string();
        alt.push(format!(".corrupt-{ms}-{n}"));
        let path = PathBuf::from(alt);
        if !path.exists() {
            return path;
        }
    }
    candidate
}

/// Writes bytes via a sibling `.tmp` file with `sync_all` before renaming into place.
pub fn write_bytes_atomic(target: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = temp_path_for(target);
    let write_res = (|| -> io::Result<()> {
        let mut file = File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, target)?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res
}

fn write_config_atomic(target: &Path, cfg: &LauncherConfig) -> Result<(), StoreError> {
    let json = serialize_config(cfg)?;
    write_bytes_atomic(target, json.as_bytes())?;
    Ok(())
}

/// Reads and writes `config.json` atomically, one write at a time.
/// On write failure, the in-memory config stays at its previous value.
pub struct ConfigStore {
    data_dir: PathBuf,
    file: PathBuf,
    photos_dir: PathBuf,
    current: Mutex<LauncherConfig>,
    corrupt_backup: Mutex<Option<PathBuf>>,
}

impl ConfigStore {
    /// Loads `config.json` from `data_dir`.
    /// - Missing file: writes and returns `default_config()`.
    /// - Unreadable JSON/UTF-8 or invalid config shape: renames to `config.json.corrupt-<ms>`, records the backup path, and writes `default_config()`.
    /// - Any other I/O error (access denied, file in use, etc.): returns Err without writing anything.
    pub fn load(data_dir: PathBuf) -> Result<Self, StoreError> {
        let file = data_dir.join("config.json");
        let photos_dir = data_dir.join("photos");
        let mut corrupt_backup: Option<PathBuf> = None;

        let cfg = match fs::read(&file) {
            Ok(bytes) => {
                let parsed = std::str::from_utf8(&bytes)
                    .map_err(|err| StoreError::InvalidConfig(format!("Invalid UTF-8: {err}")))
                    .and_then(parse_config_str);
                match parsed {
                    Ok(valid) => valid,
                    Err(err) => {
                        let backup = corrupt_backup_path(&file);
                        eprintln!("Config unreadable ({err}); moved to {}", backup.display());
                        fs::rename(&file, &backup)?;
                        let fresh = default_config();
                        write_config_atomic(&file, &fresh)?;
                        corrupt_backup = Some(backup);
                        fresh
                    }
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                let fresh = default_config();
                write_config_atomic(&file, &fresh)?;
                fresh
            }
            Err(err) => return Err(StoreError::Io(err)),
        };

        Ok(Self {
            data_dir,
            file,
            photos_dir,
            current: Mutex::new(cfg),
            corrupt_backup: Mutex::new(corrupt_backup),
        })
    }

    /// Returns the backup path once if startup recovered from a damaged config file.
    pub fn take_corrupt_backup(&self) -> Option<PathBuf> {
        self.corrupt_backup
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn current(&self) -> LauncherConfig {
        self.current
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn photos_dir(&self) -> &Path {
        &self.photos_dir
    }

    pub fn sign_in_log_path(&self) -> String {
        self.data_dir
            .join("sign-in-check.log")
            .to_string_lossy()
            .into_owned()
    }

    pub fn timings_log_path(&self) -> String {
        self.data_dir
            .join("sign-in-timings.log")
            .to_string_lossy()
            .into_owned()
    }

    /// Serializes updates one at a time. If writing fails, memory keeps the previous config.
    pub fn update<F>(&self, change: F) -> Result<LauncherConfig, StoreError>
    where
        F: FnOnce(&LauncherConfig) -> LauncherConfig,
    {
        let mut guard = self.current.lock().unwrap_or_else(|e| e.into_inner());
        let next = change(&guard);
        if next == *guard {
            return Ok(guard.clone());
        }
        write_config_atomic(&self.file, &next)?;
        *guard = next.clone();
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    use std::thread;

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(prefix: &str) -> Self {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let pid = std::process::id();
            let dir = std::env::temp_dir().join(format!("launcher-store-{prefix}-{pid}-{seq}"));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn minimal_png(width: u32, height: u32) -> Vec<u8> {
        let mut buf = vec![0u8; 33];
        buf[0..8].copy_from_slice(&PNG_SIGNATURE);
        buf[8..12].copy_from_slice(&13u32.to_be_bytes());
        buf[12..16].copy_from_slice(b"IHDR");
        buf[16..20].copy_from_slice(&width.to_be_bytes());
        buf[20..24].copy_from_slice(&height.to_be_bytes());
        buf
    }

    fn png_data_url(width: u32, height: u32) -> String {
        format!(
            "{PHOTO_PREFIX}{}",
            BASE64.encode(minimal_png(width, height))
        )
    }

    #[test]
    fn store_does_not_depend_on_feature_modules() {
        let src = include_str!("store.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        for forbidden in [
            "crate::accounts",
            "crate::updates",
            "crate::window",
            "crate::stubs",
            "crate::dwm",
            "crate::memories",
            "crate::diagnostics",
            "crate::sign_in",
            "crate::clipboard",
            "crate::text",
        ] {
            assert!(
                !code.contains(forbidden),
                "store.rs must not depend on {forbidden}"
            );
        }
    }

    #[test]
    fn data_dir_uses_appdata_env_and_dev_folder() {
        assert_eq!(DATA_DIR_NAME, "claude-launcher-tauri-dev");
        let dir = data_dir_from_env(Some(r"C:\Temp\AppData")).expect("valid APPDATA");
        assert_eq!(
            dir,
            PathBuf::from(r"C:\Temp\AppData").join("claude-launcher-tauri-dev")
        );
        assert!(data_dir_from_env(None).is_err());
        assert!(data_dir_from_env(Some("   ")).is_err());
    }

    #[test]
    fn default_config_matches_expected_shape() {
        let cfg = default_config();
        assert_eq!(cfg.version, CONFIG_VERSION);
        assert_eq!(cfg.greeting_name, None);
        assert_eq!(cfg.accounts.len(), 1);
        assert_eq!(cfg.accounts[0].id, "main");
        assert_eq!(cfg.accounts[0].profile_dir, None);
        assert_eq!(cfg.claude_app, None);
        assert_eq!(cfg.windows_name, None);
        assert_eq!(cfg.default_profile, None);
        assert_eq!(cfg.known_update, None);
        assert_eq!(cfg.claude_check, None);
        assert_eq!(cfg.last_seen_version, None);
    }

    #[test]
    fn shared_config_fixtures_match_expected_and_roundtrip() {
        let fixtures_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("test")
            .join("fixtures")
            .join("config");
        let mut entries: Vec<PathBuf> = fs::read_dir(&fixtures_dir)
            .expect("test/fixtures/config directory should exist")
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
            .collect();
        entries.sort();
        assert!(!entries.is_empty(), "expected at least one config fixture");

        for path in entries {
            let text = fs::read_to_string(&path).expect("read fixture");
            let doc: Value = serde_json::from_str(&text).expect("parse fixture json");
            let name = doc["name"].as_str().unwrap_or("unnamed");
            if doc["expectError"].as_bool() == Some(true) {
                assert!(
                    parse_config(&doc["input"]).is_err(),
                    "fixture {name} should fail parse_config"
                );
                continue;
            }
            let parsed =
                parse_config(&doc["input"]).unwrap_or_else(|e| panic!("fixture {name}: {e}"));
            let serialized_value = serde_json::to_value(&parsed).expect("serialize parsed");
            assert_eq!(serialized_value, doc["expected"], "fixture {name} mismatch");

            // Round-trip: pretty-printed JSON matches exact 2-space + trailing newline format.
            let written = serialize_config(&parsed).expect("serialize pretty");
            assert!(written.ends_with('\n'));
            let reparsed = parse_config_str(&written).expect("reparse serialized");
            assert_eq!(reparsed, parsed, "fixture {name} round-trip mismatch");
        }
    }

    #[test]
    fn settings_survive_a_round_trip_and_stay_out_of_an_untouched_config() {
        let mut cfg = default_config();
        assert!(!serialize_config(&cfg).unwrap().contains("settings"));
        cfg.settings.privacy = true;
        let renamed = rename_account(&cfg, "main", "Home");
        let back = parse_config_str(&serialize_config(&renamed).unwrap()).unwrap();
        assert_eq!(back, renamed);
        assert!(back.settings.privacy);
    }

    #[test]
    fn clean_name_trims_and_caps_without_splitting_emoji() {
        let cfg = default_config();
        assert_eq!(
            set_greeting_name(&cfg, Some("  John  "))
                .greeting_name
                .as_deref(),
            Some("John")
        );
        assert_eq!(set_greeting_name(&cfg, Some("   ")).greeting_name, None);
        assert_eq!(set_greeting_name(&cfg, None).greeting_name, None);

        let long_ascii = "x".repeat(100);
        assert_eq!(
            set_greeting_name(&cfg, Some(&long_ascii))
                .greeting_name
                .as_deref()
                .map(|s| s.chars().count()),
            Some(MAX_NAME_LENGTH)
        );

        // 39 ASCII chars + emoji = 40 Unicode scalar values: Rust keeps the whole emoji intact.
        let with_emoji = format!("{}🚀extra", "a".repeat(39));
        let cleaned = clean_name(Some(&with_emoji)).expect("non-empty");
        assert_eq!(cleaned.chars().count(), 40);
        assert!(cleaned.ends_with('🚀'));

        // The space where it was cut goes too, so cleaning it again changes nothing.
        let cut = clean_name(Some(&format!("{} extra", "a".repeat(39)))).unwrap();
        assert_eq!(cut, "a".repeat(39));
    }

    #[test]
    fn rename_details_photo_and_versions_preserve_future_fields() {
        let raw = serde_json::json!({
            "version": 1,
            "greetingName": "John",
            "accounts": [
                { "id": "main", "label": "Home", "profileDir": null, "signedIn": null },
                { "id": "work", "label": "Work", "profileDir": "C:\\Users\\John\\ClaudeProfiles\\work", "signedIn": true }
            ],
            "claudeApp": {
                "exe": "C:\\Program Files\\WindowsApps\\Claude_5.1231.0.0_x64__pzs8sxrjxfjjc\\app\\Claude.exe",
                "family": "Claude_pzs8sxrjxfjjc"
            },
            "windowsName": "John",
            "defaultProfile": "C:\\Users\\John\\AppData\\Local\\Claude-Data\\claude_1",
            "knownUpdate": "1.0.6",
            "claudeCheck": { "version": "5.1231.0.0", "failed": ["accountKeys"] },
            "lastSeenVersion": "1.0.4"
        });
        let cfg = parse_config(&raw).expect("valid config");

        let renamed = rename_account(&cfg, "work", "  Job  ");
        assert_eq!(renamed.accounts[1].label.as_deref(), Some("Job"));
        assert_eq!(rename_account(&cfg, "work", "   "), cfg);
        assert_eq!(rename_account(&cfg, "main", "").accounts[0].label, None);
        assert_eq!(rename_account(&cfg, "missing", "X"), cfg);

        let detailed = set_details(&renamed, "main", "  john@example.com ", "  John Doe ");
        assert_eq!(
            detailed.accounts[0].email.as_deref(),
            Some("john@example.com")
        );
        assert_eq!(detailed.accounts[0].real_name.as_deref(), Some("John Doe"));
        assert_eq!(
            set_details(&detailed, "main", "john@example.com", "").accounts[0].real_name,
            None
        );
        assert_eq!(set_details(&detailed, "work", "bad-email", "X"), detailed);
        assert_eq!(set_details(&detailed, "missing", "a@b.cd", "X"), detailed);

        let with_photo = set_photo(&detailed, "main", Some("main.png"));
        assert_eq!(with_photo.accounts[0].photo.as_deref(), Some("main.png"));
        assert_eq!(set_photo(&with_photo, "main", None).accounts[0].photo, None);
        assert_eq!(set_photo(&with_photo, "missing", Some("x.png")), with_photo);

        let seen = set_last_seen_version(&with_photo, Some(" 1.0.5 "));
        assert_eq!(seen.last_seen_version.as_deref(), Some("1.0.5"));
        assert_eq!(
            set_last_seen_version(&seen, Some("   ")).last_seen_version,
            None
        );

        assert_eq!(
            set_known_update(&seen, Some("1.1.1"))
                .known_update
                .as_deref(),
            Some("1.1.1")
        );
        assert_eq!(set_known_update(&seen, None).known_update, None);

        let updated_win = set_windows_name(&seen, Some("Jane"));
        assert_eq!(updated_win.windows_name.as_deref(), Some("Jane"));

        // Every future-stage field survives untouched across all edits.
        assert!(updated_win.claude_app.is_some());
        assert!(updated_win.claude_check.is_some());
        assert_eq!(updated_win.claude_app, cfg.claude_app);
        assert_eq!(updated_win.default_profile, cfg.default_profile);
        assert_eq!(updated_win.known_update, cfg.known_update);
        assert_eq!(updated_win.claude_check, cfg.claude_check);
        assert_eq!(updated_win.accounts[1].signed_in, Some(true));
    }

    #[test]
    fn check_details_validates_email_and_caps_real_name() {
        assert_eq!(
            check_details("  me@work.com ", "  John R. "),
            Ok(Details {
                email: "me@work.com".to_string(),
                real_name: Some("John R.".to_string()),
            })
        );
        assert_eq!(
            check_details("user@sub.example.com", "   "),
            Ok(Details {
                email: "user@sub.example.com".to_string(),
                real_name: None,
            })
        );
        assert_eq!(check_details("   ", "x"), Err(DetailsError::EmailMissing));
        let too_long = format!("{}@b.cd", "a".repeat(250));
        for bad in [
            "me",
            "me@",
            "@work.com",
            "me@work",
            "me@@work.com",
            "me @work.com",
            "me@work.",
            "me@.work.com",
            "me@work..com",
            too_long.as_str(),
        ] {
            assert_eq!(
                check_details(bad, ""),
                Err(DetailsError::EmailInvalid),
                "{bad}"
            );
        }
        let long = check_details("a@b.cd", &"x".repeat(100)).expect("valid");
        assert_eq!(
            long.real_name.as_deref().map(|s| s.chars().count()),
            Some(MAX_REAL_NAME_LENGTH)
        );
    }

    #[test]
    fn claude_app_rejects_paths_outside_windows_apps() {
        let pkg = r"C:\Program Files\WindowsApps\Claude_5.1231.0.0_x64__pzs8sxrjxfjjc";
        let ok_app = parse_config(&serde_json::json!({
            "accounts": [],
            "claudeApp": { "exe": format!("{pkg}\\app\\Claude.exe"), "family": "Claude_pzs8sxrjxfjjc" }
        }))
        .unwrap();
        assert!(ok_app.claude_app.is_some());

        let ok_bin = parse_config(&serde_json::json!({
            "accounts": [],
            "claudeApp": { "exe": format!("{pkg}\\bin\\Claude.exe") }
        }))
        .unwrap();
        assert_eq!(
            ok_bin.claude_app.as_ref().map(|c| c.exe.as_str()),
            Some(format!("{pkg}\\bin\\Claude.exe").as_str())
        );

        for bad in [
            serde_json::json!({ "exe": r"C:\Temp\Claude.exe" }),
            serde_json::json!({ "exe": r"C:\Temp\evil.exe" }),
            serde_json::json!({ "exe": 42 }),
            serde_json::json!("x"),
            serde_json::json!(null),
            serde_json::json!({ "exe": format!("{pkg}\\app\\other.exe") }),
            serde_json::json!({ "exe": format!("{pkg}\\..\\..\\Temp\\Claude.exe") }),
            serde_json::json!({ "exe": format!("{pkg}\\Claude.exe.bak") }),
            serde_json::json!({ "exe": r"C:\Program Files\WindowsApps\Claude.exe" }),
        ] {
            let parsed = parse_config(&serde_json::json!({ "accounts": [], "claudeApp": bad }))
                .expect("config valid");
            assert_eq!(parsed.claude_app, None, "must reject {bad}");
        }
    }

    #[test]
    fn photos_validate_decode_save_read_and_delete() {
        assert_eq!(photo_file_name("main").as_deref(), Some("main.png"));
        assert_eq!(
            photo_file_name("trabalho-agil-2").as_deref(),
            Some("trabalho-agil-2.png")
        );
        for bad in ["..", "../x", r"a\b", "a/b", "", "A B", "-dash", "main.png"] {
            assert_eq!(photo_file_name(bad), None, "must reject {bad}");
        }

        assert!(decode_photo(&png_data_url(256, 256)).is_some());
        assert!(decode_photo(&png_data_url(256, 200)).is_none());
        assert!(decode_photo(&png_data_url(2048, 2048)).is_none());
        assert!(decode_photo(&png_data_url(0, 0)).is_none());
        assert!(decode_photo(&format!(
            "data:image/jpeg;base64,{}",
            BASE64.encode(minimal_png(256, 256))
        ))
        .is_none());
        assert!(
            decode_photo("data:image/png;base64,aGVsbG8gd29ybGQgaGVsbG8gd29ybGQgaGVsbG8=")
                .is_none()
        );
        assert!(decode_photo("file:///C:/x.png").is_none());

        let tmp = TempDir::new("photos");
        let dir = tmp.path().join("photos");
        let data = png_data_url(256, 256);

        assert_eq!(
            save_photo(&dir, "work", &data).expect("save").as_deref(),
            Some("work.png")
        );
        assert_eq!(
            fs::read(dir.join("work.png")).expect("read bytes"),
            minimal_png(256, 256)
        );
        assert_eq!(read_photo(&dir, "work.png").as_deref(), Some(data.as_str()));
        assert_eq!(
            save_photo(&dir, "work", "data:image/png;base64,AAAA").expect("invalid"),
            None
        );
        assert_eq!(save_photo(&dir, "../evil", &data).expect("bad id"), None);
        assert!(!tmp.path().join("evil.png").exists());
        assert_eq!(read_photo(&dir, "../x.png"), None);
        assert_eq!(read_photo(&dir, "missing.png"), None);

        delete_photo(&dir, "work").expect("delete");
        assert!(!dir.join("work.png").exists());
        delete_photo(&dir, "work").expect("delete again is ok");
    }

    #[test]
    fn config_store_creates_updates_concurrently_and_backs_up_corrupt() {
        let tmp = TempDir::new("basic");
        let data_dir = tmp.path().join("sub");
        let store = Arc::new(ConfigStore::load(data_dir.clone()).expect("first load"));
        assert_eq!(store.current(), default_config());
        assert!(data_dir.join("config.json").exists());
        assert!(!data_dir.join("config.json.tmp").exists());

        // Concurrent updates run one at a time without losing either change.
        let s1 = Arc::clone(&store);
        let s2 = Arc::clone(&store);
        let t1 = thread::spawn(move || s1.update(|c| rename_account(c, "main", "Home")));
        let t2 = thread::spawn(move || s2.update(|c| set_greeting_name(c, Some("John"))));
        t1.join().unwrap().expect("rename ok");
        t2.join().unwrap().expect("greeting ok");

        let reloaded = ConfigStore::load(data_dir.clone()).expect("reload");
        assert_eq!(
            reloaded.current().accounts[0].label.as_deref(),
            Some("Home")
        );
        assert_eq!(reloaded.current().greeting_name.as_deref(), Some("John"));

        // Corrupt JSON (and invalid UTF-8) is moved aside as .corrupt-<ms>.
        fs::write(data_dir.join("config.json"), b"{ not json").expect("write corrupt");
        let recovered = ConfigStore::load(data_dir.clone()).expect("recover");
        assert_eq!(recovered.current(), default_config());
        let has_backup = fs::read_dir(&data_dir)
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("config.json.corrupt-")
            });
        assert!(has_backup, "expected config.json.corrupt-* backup");
    }

    #[test]
    fn config_store_writes_via_temp_file_and_keeps_memory_on_write_error() {
        let tmp = TempDir::new("atomic");
        let data_dir = tmp.path().to_path_buf();
        let store = ConfigStore::load(data_dir.clone()).expect("load");
        store
            .update(|c| set_greeting_name(c, Some("Before")))
            .expect("initial update");

        // Blocking the sibling temp file path proves writes go through the temp file (not direct overwrite).
        fs::create_dir(data_dir.join("config.json.tmp")).expect("block tmp path with dir");

        let err = store.update(|c| set_greeting_name(c, Some("After")));
        assert!(
            err.is_err(),
            "write must fail when sibling temp file cannot be created"
        );
        assert_eq!(
            store.current().greeting_name.as_deref(),
            Some("Before"),
            "in-memory config must stay unchanged when write fails"
        );
        let on_disk =
            parse_config_str(&fs::read_to_string(data_dir.join("config.json")).expect("read disk"))
                .expect("disk config intact");
        assert_eq!(on_disk.greeting_name.as_deref(), Some("Before"));
    }

    #[test]
    fn config_store_refuses_non_not_found_read_errors_without_overwriting() {
        let tmp = TempDir::new("read-err");
        let data_dir = tmp.path().to_path_buf();
        // A directory at config.json causes a read error other than NotFound (IsADirectory / PermissionDenied).
        let config_path = data_dir.join("config.json");
        fs::create_dir(&config_path).expect("dir at config.json");
        let sentinel = config_path.join("keep.txt");
        fs::write(&sentinel, "do not touch").expect("sentinel");

        let err = ConfigStore::load(data_dir.clone());
        assert!(err.is_err(), "non-NotFound read error must fail load");
        assert!(
            sentinel.exists(),
            "must not overwrite or rename on non-NotFound error"
        );
        let has_backup = fs::read_dir(&data_dir)
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("config.json.corrupt-")
            });
        assert!(
            !has_backup,
            "must not create corrupt backup on I/O read error"
        );
    }

    #[test]
    fn lone_surrogate_half_emoji_recovers_all_accounts_and_preserves_escaped_backslash() {
        // Raw JSON text as Electron 1.0.x can write when slicing a 40 UTF-16 unit name mid-emoji.
        let raw = r#"{
  "version": 1,
  "greetingName": "Jane\ud83d",
  "accounts": [
    { "id": "main", "label": "Main \ud83d\ude80", "email": null, "realName": null, "photo": null, "profileDir": null, "signedIn": null },
    { "id": "work", "label": "Work \uD83D", "email": "work@example.com", "realName": null, "photo": null, "profileDir": "C:\\ud83d\\ClaudeProfiles\\work", "signedIn": true },
    { "id": "side", "label": "Side \udc00 ok \ud83d\ud83d\ude80", "email": null, "realName": "Path C:\\\\ud83d and C:\\\ud83d", "photo": null, "profileDir": "C:\\Users\\John\\ClaudeProfiles\\side", "signedIn": false }
  ]
}"#;

        let parsed = parse_config_str(raw).expect("lone surrogate config must still load");
        assert_eq!(parsed.greeting_name.as_deref(), Some("Jane\u{FFFD}"));
        assert_eq!(parsed.accounts.len(), 3, "all 3 accounts must survive");
        assert_eq!(parsed.accounts[0].label.as_deref(), Some("Main 🚀"));
        assert_eq!(parsed.accounts[1].label.as_deref(), Some("Work \u{FFFD}"));
        // Escaped backslash before "ud83d" is literal text, NOT a surrogate escape.
        assert_eq!(
            parsed.accounts[1].profile_dir.as_deref(),
            Some(r"C:\ud83d\ClaudeProfiles\work")
        );
        // High surrogate followed by a valid pair becomes U+FFFD + pair; low surrogate alone becomes U+FFFD.
        assert_eq!(
            parsed.accounts[2].label.as_deref(),
            Some("Side \u{FFFD} ok \u{FFFD}🚀")
        );
        // Even backslashes (\\\\ud83d -> \\ud83d literal) vs odd backslashes (\\\ud83d -> \ + lone surrogate).
        assert_eq!(
            parsed.accounts[2].real_name.as_deref(),
            Some("Path C:\\\\ud83d and C:\\\u{FFFD}")
        );

        // Also verify ConfigStore::load does NOT rename this file to .corrupt-*.
        let tmp = TempDir::new("lone-surrogate");
        fs::write(tmp.path().join("config.json"), raw.as_bytes()).expect("write raw config");
        let store = ConfigStore::load(tmp.path().to_path_buf()).expect("load store");
        assert_eq!(store.current().accounts.len(), 3);
        let has_backup = fs::read_dir(tmp.path())
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("config.json.corrupt-")
            });
        assert!(
            !has_backup,
            "lone surrogate must be repaired, not moved to .corrupt-*"
        );
    }

    #[test]
    fn escaped_backslash_ud83d_alone_loads_normally_without_touching_path() {
        let raw = r#"{
  "version": 1,
  "accounts": [
    { "id": "main", "label": null, "profileDir": null },
    { "id": "work", "label": "C:\\ud83d", "profileDir": "C:\\ud83d\\ClaudeProfiles\\work" }
  ]
}"#;
        let parsed = parse_config_str(raw).expect("valid json with escaped \\ud83d");
        assert_eq!(parsed.accounts[1].label.as_deref(), Some(r"C:\ud83d"));
        assert_eq!(
            parsed.accounts[1].profile_dir.as_deref(),
            Some(r"C:\ud83d\ClaudeProfiles\work")
        );
    }

    #[test]
    fn corrupt_config_records_backup_path_once() {
        let tmp = TempDir::new("corrupt-once");
        fs::write(tmp.path().join("config.json"), "{ invalid json").expect("write corrupt");
        let store = ConfigStore::load(tmp.path().to_path_buf()).expect("recover");

        let backup = store
            .take_corrupt_backup()
            .expect("corrupt backup path must be recorded");
        assert!(backup.exists(), "backup file must exist on disk");
        assert!(
            backup
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("config.json.corrupt-"),
            "unexpected backup name: {}",
            backup.display()
        );
        assert_eq!(
            store.take_corrupt_backup(),
            None,
            "corrupt notice path must only be returned once"
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn exclusively_locked_config_fails_load_without_overwriting() {
        use std::fs::OpenOptions;
        use std::os::windows::fs::OpenOptionsExt;

        let tmp = TempDir::new("locked");
        let cfg_path = tmp.path().join("config.json");
        let original = "{\n  \"version\": 1,\n  \"accounts\": [{ \"id\": \"main\", \"label\": \"Keep\", \"profileDir\": null }]\n}\n";
        fs::write(&cfg_path, original).expect("write original config");

        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&cfg_path)
            .expect("lock config exclusively");

        let load_res = ConfigStore::load(tmp.path().to_path_buf());
        assert!(
            load_res.is_err(),
            "loading an exclusively locked config.json must fail"
        );
        drop(lock);

        assert_eq!(
            fs::read_to_string(&cfg_path).expect("read after unlock"),
            original,
            "locked config.json must not be overwritten"
        );
        let has_backup = fs::read_dir(tmp.path())
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("config.json.corrupt-")
            });
        assert!(
            !has_backup,
            "locked config must not produce a .corrupt-* backup"
        );
    }

    #[test]
    fn the_last_opening_is_saved_with_its_card_and_a_bad_one_is_ignored() {
        let raw = serde_json::json!({ "accounts": [
            { "id": "main", "profileDir": null, "lastOpened": "yesterday" },
            { "id": "work", "label": "Work", "profileDir": "w", "lastOpened": 1_700_000_000_000_u64 },
        ] });
        let cfg = parse_config(&raw).unwrap();
        let times: Vec<_> = cfg.accounts.iter().map(|a| a.last_opened).collect();
        assert_eq!(times, vec![None, Some(1_700_000_000_000)]);
        let saved = serde_json::to_value(set_last_opened(&cfg, "main", 5)).unwrap();
        assert_eq!(saved["accounts"][0]["lastOpened"], 5);
        assert_eq!(saved["accounts"][1]["lastOpened"], 1_700_000_000_000_u64);
        assert_eq!(set_last_opened(&cfg, "gone", 5), cfg);
    }

    #[test]
    fn cards_change_places_after_main_and_keep_their_color() {
        let raw = serde_json::json!({ "accounts": [
            { "id": "main", "profileDir": null, "color": "teal" },
            { "id": "work", "label": "Work", "profileDir": "w", "color": "neon" },
            { "id": "home", "label": "Home", "profileDir": "h", "color": "blue" },
            { "id": "club", "label": "Club", "profileDir": "c" },
        ] });
        let cfg = parse_config(&raw).unwrap();
        let order = |c: &LauncherConfig| -> Vec<String> {
            c.accounts.iter().map(|a| a.id.clone()).collect()
        };
        assert_eq!(
            order(&move_account(&cfg, "club", 1)),
            ["main", "club", "work", "home"]
        );
        assert_eq!(
            order(&move_account(&cfg, "work", 2)),
            ["main", "home", "work", "club"]
        );
        // Never before Main, never past the end, never Main itself.
        assert_eq!(
            order(&move_account(&cfg, "home", 0)),
            ["main", "home", "work", "club"]
        );
        assert_eq!(
            order(&move_account(&cfg, "work", 99)),
            ["main", "home", "club", "work"]
        );
        assert_eq!(move_account(&cfg, "main", 2), cfg);
        assert_eq!(move_account(&cfg, "nobody", 2), cfg);

        let colors: Vec<_> = cfg.accounts.iter().map(|a| a.color).collect();
        assert_eq!(
            colors,
            [Some(CardColor::Teal), None, Some(CardColor::Blue), None]
        );
        let changed = set_color(
            &set_color(&cfg, "home", None),
            "club",
            Some(CardColor::Purple),
        );
        let saved = serde_json::to_value(&changed).unwrap();
        assert!(saved["accounts"][2].get("color").is_none());
        assert_eq!(saved["accounts"][3]["color"], "purple");
        assert_eq!(parse_config(&saved).unwrap(), changed);
    }

    fn antigravity_cfg() -> LauncherConfig {
        parse_config(&serde_json::json!({
            "accounts": [
                { "id": "main", "profileDir": null },
                { "id": "work", "label": "Work", "profileDir": "w" },
            ],
            "antigravity": [
                { "id": "work", "label": "Same id", "profileDir": "x" },
                { "id": "lab", "label": "Lab", "profileDir": "l" },
                { "id": "home", "label": "Home", "profileDir": "h" },
            ],
        }))
        .unwrap()
    }

    fn ids(accounts: &[Account]) -> Vec<&str> {
        accounts.iter().map(|a| a.id.as_str()).collect()
    }

    #[test]
    fn antigravity_cards_are_kept_apart_and_never_repeat_an_id() {
        let cfg = antigravity_cfg();
        assert_eq!(ids(&cfg.accounts), ["main", "work"]);
        assert_eq!(ids(&cfg.antigravity), [ANTIGRAVITY_FIRST, "lab", "home"]);
        assert!(!cfg.is_antigravity("work") && cfg.is_antigravity("lab"));

        // The id of the first card belongs to a Claude card: it takes another one.
        let taken = parse_config(&serde_json::json!({ "accounts": [
            { "id": ANTIGRAVITY_FIRST, "label": "Mine", "profileDir": "m" }
        ] }))
        .unwrap();
        assert_eq!(ids(&taken.antigravity), ["antigravity-main-2"]);
    }

    #[test]
    fn edits_reach_the_antigravity_card_and_leave_claude_alone() {
        let cfg = antigravity_cfg();
        let mut next = rename_account(&cfg, "lab", "Studio");
        next = set_color(&next, "lab", Some(CardColor::Teal));
        next = set_details(&next, "lab", "johndoe@email.com", "John Doe");
        next = set_photo(&next, "lab", Some("lab.png"));
        next = move_account(&next, "lab", 99);
        next = rename_account(&next, ANTIGRAVITY_FIRST, "Mine");
        assert_eq!(next.accounts, cfg.accounts);
        assert_eq!(ids(&next.antigravity), [ANTIGRAVITY_FIRST, "home", "lab"]);
        assert_eq!(next.antigravity[0].label.as_deref(), Some("Mine"));
        let lab = next.find("lab").unwrap();
        assert_eq!(lab.label.as_deref(), Some("Studio"));
        assert_eq!(lab.email.as_deref(), Some("johndoe@email.com"));
        assert_eq!(lab.photo.as_deref(), Some("lab.png"));
        assert_eq!(lab.color, Some(CardColor::Teal));
        assert_eq!(
            parse_config_str(&serialize_config(&next).unwrap()).unwrap(),
            next
        );

        assert_eq!(remove_account(&cfg, ANTIGRAVITY_FIRST), cfg);
        let removed = remove_account(&cfg, "lab");
        assert_eq!(ids(&removed.antigravity), [ANTIGRAVITY_FIRST, "home"]);
        assert_eq!(removed.accounts, cfg.accounts);
    }

    #[test]
    fn a_new_antigravity_account_never_takes_the_id_or_folder_of_another() {
        let details = || check_details("johndoe@email.com", "").unwrap();
        let taken = |dir: &str| dir == r"C:\P\work-2";
        let (cfg, id) =
            add_antigravity(&antigravity_cfg(), "Work", details(), r"C:\P", taken).unwrap();
        assert_eq!(id, "work-3", "Claude has work, the disk has work-2");
        let added = cfg.antigravity.last().unwrap();
        assert_eq!(added.profile_dir.as_deref(), Some(r"C:\P\work-3"));
        assert_eq!(added.email.as_deref(), Some("johndoe@email.com"));
        assert!(add_antigravity(&cfg, "  ", details(), r"C:\P", taken).is_none());
        // And a Claude account never takes the id of an Antigravity one: they would share the photo.
        let (_, claude) = add_account(&cfg, "Lab", USER, |_| false).unwrap();
        assert_eq!(claude.id, "lab-2");
    }

    #[test]
    fn a_folder_without_a_card_gets_one_once() {
        let cfg = adopt_antigravity(&default_config(), "Conta 2", r"C:\P\Conta 2");
        let card = &cfg.antigravity[1];
        assert_eq!(card.id, "conta-2");
        assert_eq!(card.label.as_deref(), Some("Conta 2"));
        assert_eq!(card.profile_dir.as_deref(), Some(r"C:\P\Conta 2"));
        assert_eq!(adopt_antigravity(&cfg, "conta 2", r"c:\p\conta 2\"), cfg);
    }

    #[test]
    fn an_untouched_antigravity_side_stays_out_of_the_file() {
        assert!(!serialize_config(&default_config())
            .unwrap()
            .contains("antigravity"));
        let named = rename_account(&default_config(), ANTIGRAVITY_FIRST, "Mine");
        assert!(serialize_config(&named).unwrap().contains("antigravity"));
    }

    #[test]
    fn remove_account_drops_extra_card_and_never_removes_main() {
        let raw = serde_json::json!({
            "version": 1,
            "accounts": [
                { "id": "main", "label": null, "profileDir": null },
                { "id": "work", "label": "Work", "profileDir": "C:\\Users\\John\\ClaudeProfiles\\work" },
                { "id": "home", "label": "Home", "profileDir": "C:\\Users\\John\\ClaudeProfiles\\home" }
            ]
        });
        let cfg = parse_config(&raw).expect("parse");

        // Main is never removed.
        assert_eq!(remove_account(&cfg, "main"), cfg);
        // Unknown id leaves config unchanged.
        assert_eq!(remove_account(&cfg, "nope"), cfg);
        // Extra account is removed, keeping order of remaining cards.
        let after = remove_account(&cfg, "work");
        let ids: Vec<&str> = after.accounts.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, vec!["main", "home"]);
    }

    #[test]
    fn set_signed_in_updates_existing_extra_only_and_never_writes_removed_account() {
        let dir = TempDir::new("set-signed-in");
        let store = ConfigStore::load(dir.0.clone()).expect("load store");
        store
            .update(|c| {
                let mut next = c.clone();
                next.accounts.push(Account {
                    id: "work".to_string(),
                    label: Some("Work".to_string()),
                    email: None,
                    real_name: None,
                    photo: None,
                    profile_dir: Some(r"C:\Users\John\ClaudeProfiles\work".to_string()),
                    signed_in: None,
                    color: None,
                    last_opened: None,
                });
                next
            })
            .expect("seed work");

        let updated = store
            .update(|c| set_signed_in(c, "work", Some(false)))
            .expect("set work false");
        assert_eq!(updated.accounts[1].signed_in, Some(false));

        // Main is never modified by set_signed_in.
        let main_unchanged = store
            .update(|c| set_signed_in(c, "main", Some(false)))
            .expect("ignore main");
        assert_eq!(main_unchanged.accounts[0].signed_in, None);

        // Removing work and then receiving a late set_signed_in must leave config untouched.
        store
            .update(|c| remove_account(c, "work"))
            .expect("remove work");
        let after_late = store
            .update(|c| set_signed_in(c, "work", Some(true)))
            .expect("ignore removed");
        assert_eq!(after_late.accounts.len(), 1);
        assert_eq!(after_late.accounts[0].id, "main");

        // Roundtrip default_profile and claude_check.
        let with_meta = store
            .update(|c| {
                let c1 = set_default_profile(c, Some(r"C:\Temp\Local\Claude-Data\claude_x"));
                set_claude_check(
                    &c1,
                    ClaudeCheck {
                        version: Some("9.9.9.0".to_string()),
                        failed: vec!["accountKeys".to_string()],
                    },
                )
            })
            .expect("save metadata");
        assert_eq!(
            with_meta.default_profile.as_deref(),
            Some(r"C:\Temp\Local\Claude-Data\claude_x")
        );
        assert_eq!(
            with_meta.claude_check,
            Some(ClaudeCheck {
                version: Some("9.9.9.0".to_string()),
                failed: vec!["accountKeys".to_string()],
            })
        );
    }

    const USER: &str = r"C:\Users\alex";

    fn signed_in_account(is_new: bool, email: Option<&str>) -> MarkerAccount {
        MarkerAccount {
            id: "work".into(),
            label: "Work".into(),
            profile_dir: r"C:\Users\alex\ClaudeProfiles\work".into(),
            is_new,
            email: email.map(str::to_string),
            real_name: Some("Alex M.".into()),
        }
    }

    #[test]
    fn add_account_makes_the_same_ids_and_folders_as_1_0_x() {
        let base = default_config();
        let (cfg, account) =
            add_account(&base, "  Trabalho Ágil! ", USER, |_| false).expect("added");
        assert_eq!(account.id, "trabalho-agil");
        assert_eq!(account.label.as_deref(), Some("Trabalho Ágil!"));
        assert_eq!(
            account.profile_dir.as_deref(),
            Some(r"C:\Users\alex\ClaudeProfiles\trabalho-agil")
        );
        assert_eq!(account.signed_in, None);
        assert_eq!(cfg.accounts.len(), 2);
        assert_eq!(base.accounts.len(), 1);

        let mut cfg = default_config();
        let taken = |dir: &str| dir.ends_with(r"\work-3");
        let ids: Vec<String> = ["Work", "work", "Main", "Demo Work", "CON", "日本", ""]
            .iter()
            .map(|name| match add_account(&cfg, name, USER, taken) {
                Some((next, account)) => {
                    cfg = next;
                    account.id
                }
                None => "(none)".to_string(),
            })
            .collect();
        assert_eq!(
            ids,
            [
                "work",
                "work-2",
                "main-2",
                "demo-work-2",
                "con-2",
                "account",
                "(none)"
            ]
        );
        let (_, fourth) = add_account(&cfg, "Work", USER, taken).expect("added");
        assert_eq!(fourth.id, "work-4");

        let (_, long) = add_account(&cfg, &"x".repeat(100), USER, |_| false).expect("added");
        assert_eq!(long.label.map(|l| l.len()), Some(40));
        assert_eq!(long.id.len(), 30);
        assert!(is_account_id(&long.id));
    }

    #[test]
    fn after_sign_in_adds_the_card_once_and_marks_it_signed_in() {
        let base = default_config();
        let added = after_sign_in(&base, &signed_in_account(true, Some(" me@work.com ")));
        let card = &added.accounts[1];
        assert_eq!(card.id, "work");
        assert_eq!(card.email.as_deref(), Some("me@work.com"));
        assert_eq!(card.real_name.as_deref(), Some("Alex M."));
        assert_eq!(card.signed_in, Some(true));
        assert_eq!(after_sign_in(&added, &signed_in_account(true, None)), added);

        let out = set_last_opened(&set_signed_in(&added, "work", Some(false)), "work", 5);
        let dir = card.profile_dir.as_deref().unwrap();
        assert!(out.opened_since_sign_in(dir));
        let again = after_sign_in(&out, &signed_in_account(false, None));
        assert_eq!(again.accounts.len(), 2);
        assert_eq!(again.accounts[1].signed_in, Some(true));
        assert!(!again.opened_since_sign_in(dir));

        let bad_email = after_sign_in(&base, &signed_in_account(true, Some("nope")));
        assert_eq!(bad_email.accounts[1].email, None);
        // The config was lost meanwhile: the signed-in folder gets its card back.
        let lost = after_sign_in(&base, &signed_in_account(false, None));
        assert_eq!(lost.accounts.len(), 2);
    }
}
