// Main Claude profile path guard and default-profile lookup (step 5B):
// Every candidate Main profile folder (process, package, Claude-Data scan, LocalCache, or cached
// defaultProfile in config) is accepted ONLY when it lives strictly inside the launcher's own
// %LOCALAPPDATA%, both lexically and after resolving junctions/symlinks, and is refused BEFORE any
// exists check, config/cookie read or directory listing inside it.
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::lookup::lookup_package_family_live;
use super::processes::{
    default_profile_from_processes, query_claude_raw_processes, DesktopProcessInfo,
};
use super::{is_reparse_point, same_path, win32_join, win32_normalize};

/// Where 1.0.x sets the Main profile aside: next to the original folder.
pub const STASH_SUFFIX: &str = ".launcher-stash";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MainProfileGuardError {
    MissingLocalAppData,
    InvalidLocalAppData,
    OutsideLocalAppData,
    EscapesLocalAppData,
    NotFound,
    NotADirectory,
    Io(String),
}

impl fmt::Display for MainProfileGuardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingLocalAppData => write!(f, "LOCALAPPDATA is not set"),
            Self::InvalidLocalAppData => write!(f, "LOCALAPPDATA is not a valid folder"),
            Self::OutsideLocalAppData => {
                write!(f, "Main profile folder is outside LOCALAPPDATA")
            }
            Self::EscapesLocalAppData => {
                write!(
                    f,
                    "Main profile folder escapes LOCALAPPDATA via link or junction"
                )
            }
            Self::NotFound => write!(f, "Main profile folder does not exist"),
            Self::NotADirectory => write!(f, "Main profile path is not a directory"),
            Self::Io(msg) => write!(f, "Could not verify main profile folder: {msg}"),
        }
    }
}

impl std::error::Error for MainProfileGuardError {}

/// Strips Windows extended-length prefixes (`\\?\C:\...`, `\\?\UNC\...`) so canonical paths
/// compare cleanly with normal Win32 paths. Rejects device paths (`\\.\`), volume GUIDs and NULs.
fn strip_verbatim_prefix(path: &str) -> Option<String> {
    if path.contains('\0') {
        return None;
    }
    let replaced = path.replace('/', "\\");
    if let Some(unc) = replaced
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| replaced.strip_prefix(r"\\?\unc\"))
    {
        return Some(format!(r"\\{unc}"));
    }
    if let Some(rest) = replaced.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'\\'
        {
            return Some(rest.to_string());
        }
        return None;
    }
    if replaced.starts_with(r"\\.\") {
        return None;
    }
    Some(replaced)
}

/// True only for absolute Windows paths: drive-rooted (`C:\...`) or UNC (`\\server\share...`).
/// Rejects relative paths, drive-relative (`C:foo`) and root-relative (`\foo`) paths.
fn is_windows_abs_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\' {
        return true;
    }
    if let Some(after) = path.strip_prefix(r"\\") {
        let mut parts = after.split('\\').filter(|s| !s.is_empty());
        return parts.next().is_some() && parts.next().is_some();
    }
    false
}

/// True if any path segment is `..` or contains an embedded colon (NTFS alternate data stream).
fn has_unsafe_segments(path: &str) -> bool {
    let mut parts = path.split(['\\', '/']);
    let first = parts.next();
    if first == Some("..") {
        return true;
    }
    if let Some(seg) = first {
        let bytes = seg.as_bytes();
        let is_drive = bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
        if !is_drive && seg.contains(':') {
            return true;
        }
    }
    parts.any(|seg| seg == ".." || seg.contains(':'))
}

fn comparable_path(path: &str) -> Option<String> {
    let stripped = strip_verbatim_prefix(path)?;
    if !is_windows_abs_path(&stripped) {
        return None;
    }
    Some(same_path(&stripped))
}

/// True only when `candidate_same` is strictly inside `base_same` (never equal, never `...\Local2`).
fn is_strict_descendant(candidate_same: &str, base_same: &str) -> bool {
    let Some(rest) = candidate_same.strip_prefix(base_same) else {
        return false;
    };
    let Some(tail) = rest.strip_prefix('\\') else {
        return false;
    };
    !tail.is_empty()
}

/// Pure lexical check (zero filesystem I/O): validates that `dir` is strictly inside
/// `local_appdata`, handling case differences, trailing slashes, `..`, similar prefixes
/// (`...\Local2`), relative paths and missing `LOCALAPPDATA`.
/// Returns `(normalized_dir, normalized_base)` on success.
fn is_within_local_appdata_lexical(
    dir: &str,
    local_appdata: Option<&str>,
) -> Result<(String, String), MainProfileGuardError> {
    let raw_base = local_appdata
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(MainProfileGuardError::MissingLocalAppData)?;
    let stripped_base =
        strip_verbatim_prefix(raw_base).ok_or(MainProfileGuardError::InvalidLocalAppData)?;
    if !is_windows_abs_path(&stripped_base) || has_unsafe_segments(&stripped_base) {
        return Err(MainProfileGuardError::InvalidLocalAppData);
    }

    let raw_dir = dir.trim();
    if raw_dir.is_empty() {
        return Err(MainProfileGuardError::OutsideLocalAppData);
    }
    let stripped_dir =
        strip_verbatim_prefix(raw_dir).ok_or(MainProfileGuardError::OutsideLocalAppData)?;
    if !is_windows_abs_path(&stripped_dir) || has_unsafe_segments(&stripped_dir) {
        return Err(MainProfileGuardError::OutsideLocalAppData);
    }

    let base_same = same_path(&stripped_base);
    let dir_same = same_path(&stripped_dir);
    if !is_strict_descendant(&dir_same, &base_same) {
        return Err(MainProfileGuardError::OutsideLocalAppData);
    }

    let norm_base = win32_normalize(&stripped_base);
    let norm_dir = win32_normalize(&stripped_dir)
        .trim_end_matches('\\')
        .to_string();
    Ok((norm_dir, norm_base))
}

pub(super) fn canonicalize_comparable(path: &Path) -> io::Result<(PathBuf, String)> {
    let canon = fs::canonicalize(path)?;
    let text = canon.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Canonical path is not valid UTF-8",
        )
    })?;
    let cmp = comparable_path(text).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Unsupported canonical path: {text}"),
        )
    })?;
    Ok((canon, cmp))
}

/// Validates a candidate Main profile folder (or `Claude-Data` before listing it) against the
/// launcher's own `%LOCALAPPDATA%`.
/// Refuses paths outside `%LOCALAPPDATA%` lexically (zero I/O) and verifies every path component
/// below `%LOCALAPPDATA%` so junctions or symlinks that escape `%LOCALAPPDATA%` are rejected BEFORE
/// any file or directory inside the target is ever read or listed.
fn validate_main_profile_dir(
    dir: &str,
    local_appdata: Option<&str>,
) -> Result<String, MainProfileGuardError> {
    let (norm_dir, norm_base) = is_within_local_appdata_lexical(dir, local_appdata)?;

    let base_path = Path::new(&norm_base);
    let (canon_base_path, canon_base_cmp) = canonicalize_comparable(base_path)
        .map_err(|_| MainProfileGuardError::InvalidLocalAppData)?;
    if !fs::metadata(&canon_base_path)
        .map(|m| m.is_dir())
        .unwrap_or(false)
    {
        return Err(MainProfileGuardError::InvalidLocalAppData);
    }

    // Walk each segment below LOCALAPPDATA without entering an escaping junction or symlink.
    let base_seg_count = norm_base.trim_end_matches('\\').split('\\').count();
    let mut cur = PathBuf::from(&norm_base);
    for seg in norm_dir
        .trim_end_matches('\\')
        .split('\\')
        .skip(base_seg_count)
    {
        cur.push(seg);
        let meta = fs::symlink_metadata(&cur).map_err(|err| match err.kind() {
            io::ErrorKind::NotFound => MainProfileGuardError::NotFound,
            _ => MainProfileGuardError::Io(err.to_string()),
        })?;
        if is_reparse_point(&meta) {
            // A link that leads nowhere is not a missing folder.
            let (_, step_cmp) = canonicalize_comparable(&cur)
                .map_err(|_| MainProfileGuardError::EscapesLocalAppData)?;
            if !is_strict_descendant(&step_cmp, &canon_base_cmp) {
                return Err(MainProfileGuardError::EscapesLocalAppData);
            }
        }
    }

    let (canon_final, canon_final_cmp) =
        canonicalize_comparable(&cur).map_err(|err| match err.kind() {
            io::ErrorKind::NotFound => MainProfileGuardError::NotFound,
            _ => MainProfileGuardError::Io(err.to_string()),
        })?;
    if !is_strict_descendant(&canon_final_cmp, &canon_base_cmp) {
        return Err(MainProfileGuardError::EscapesLocalAppData);
    }
    let final_meta = fs::metadata(&canon_final).map_err(|err| match err.kind() {
        io::ErrorKind::NotFound => MainProfileGuardError::NotFound,
        _ => MainProfileGuardError::Io(err.to_string()),
    })?;
    if !final_meta.is_dir() {
        return Err(MainProfileGuardError::NotADirectory);
    }

    Ok(norm_dir)
}

/// The same guard for a folder that may be missing right now (the Main folder and its set-aside copy during a
/// sign-in): the part of the path that exists is still checked for links that leave `%LOCALAPPDATA%`.
pub fn validate_main_path(
    dir: &str,
    local_appdata: Option<&str>,
) -> Result<String, MainProfileGuardError> {
    match validate_main_profile_dir(dir, local_appdata) {
        Err(MainProfileGuardError::NotFound) => {
            is_within_local_appdata_lexical(dir, local_appdata).map(|(norm, _)| norm)
        }
        other => other,
    }
}

/// Runs `inspect` on a candidate Main profile folder ONLY after `validate_main_profile_dir`
/// accepts it. Refused paths never invoke `inspect` (no config, cookie or listing access).
pub fn with_validated_main_profile<T, F>(
    dir: &str,
    local_appdata: Option<&str>,
    inspect: F,
) -> Result<T, MainProfileGuardError>
where
    F: FnOnce(&Path) -> T,
{
    let validated = validate_main_profile_dir(dir, local_appdata)?;
    Ok(inspect(Path::new(&validated)))
}

/// Validates a `defaultProfile` path read from config BEFORE any exists/cookie/config read.
/// Returns `Some(validated_slot)` only when it matches `default_slot` AND passes the
/// `%LOCALAPPDATA%` guard (never accepting stale, edited or junction-escaping config values).
pub fn validate_saved_default_profile(
    saved: Option<&str>,
    local_appdata: Option<&str>,
) -> Option<String> {
    let raw = saved.map(str::trim).filter(|s| !s.is_empty())?;
    let slot = default_slot(raw)?;
    validate_main_profile_dir(&slot, local_appdata).ok()
}

/// Validates that `dir` has the shape of a default Claude profile folder (trailing separators
/// dropped, never a `.launcher-stash` folder):
/// `...\Claude-Data\claude_<id>` or `...\LocalCache\Roaming\Claude`.
pub fn default_slot(dir: &str) -> Option<String> {
    let trimmed = dir.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.ends_with(STASH_SUFFIX) {
        return None;
    }
    let segs: Vec<&str> = trimmed.split(['\\', '/']).collect();
    let n = segs.len();
    let is_claude_data_slot = n >= 3
        && segs[n - 2].eq_ignore_ascii_case("Claude-Data")
        && segs[n - 1].len() > "claude_".len()
        && segs[n - 1]
            .get(..7)
            .is_some_and(|p| p.eq_ignore_ascii_case("claude_"));
    let is_msix_slot = n >= 4
        && segs[n - 3].eq_ignore_ascii_case("LocalCache")
        && segs[n - 2].eq_ignore_ascii_case("Roaming")
        && segs[n - 1].eq_ignore_ascii_case("Claude");
    (is_claude_data_slot || is_msix_slot).then(|| trimmed.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProfileSource {
    Process,
    Package,
    Scan,
    Msix,
}

impl ProfileSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Process => "process",
            Self::Package => "package",
            Self::Scan => "scan",
            Self::Msix => "msix",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProfileCandidate {
    source: ProfileSource,
    path: String,
    has_cookies: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultProfile {
    pub slot: Option<String>,
    checked: Vec<ProfileCandidate>,
    errors: Vec<String>,
}

#[cfg(test)]
impl DefaultProfile {
    pub fn for_test(slot: Option<String>, errors: Vec<String>) -> Self {
        Self {
            slot,
            checked: Vec::new(),
            errors,
        }
    }
}

/// Finds the default Claude profile in Electron's exact order:
/// 1. `--user-data-dir` of the running default Claude's Chromium children (`process`);
/// 2. `%LOCALAPPDATA%\Claude-Data\<PackageFamilyName lowercased>` (`package`);
/// 3. sorted `%LOCALAPPDATA%\Claude-Data\claude_*` excluding `*.launcher-stash` (`scan`);
/// 4. `%LOCALAPPDATA%\Packages\<family>\LocalCache\Roaming\Claude` (`msix`).
///
/// Every candidate folder (and `Claude-Data` before listing it) MUST pass `validate_dir`
/// against `local_appdata` BEFORE any `exists`, `list_dir` or file read runs inside it.
#[allow(clippy::too_many_arguments)]
fn resolve_default_profile_with<FValidate, FProcs, FFamily, FExists, FListDir>(
    local_appdata: Option<&str>,
    known_family: Option<&str>,
    known_exe: Option<&str>,
    mut validate_dir: FValidate,
    mut list_processes: FProcs,
    mut lookup_family: FFamily,
    mut exists: FExists,
    mut list_dir: FListDir,
) -> DefaultProfile
where
    FValidate: FnMut(&str, Option<&str>) -> Result<String, MainProfileGuardError>,
    FProcs: FnMut() -> Result<Vec<DesktopProcessInfo>, String>,
    FFamily: FnMut() -> Result<Option<String>, String>,
    FExists: FnMut(&str) -> bool,
    FListDir: FnMut(&str) -> Result<Vec<String>, String>,
{
    let mut checked: Vec<ProfileCandidate> = Vec::new();
    let mut errors: Vec<String> = Vec::new();

    #[allow(clippy::too_many_arguments)]
    fn consider<FValidate, FExists>(
        checked: &mut Vec<ProfileCandidate>,
        errors: &mut Vec<String>,
        local_appdata: Option<&str>,
        validate_dir: &mut FValidate,
        exists: &mut FExists,
        source: ProfileSource,
        dir: &str,
    ) -> Option<String>
    where
        FValidate: FnMut(&str, Option<&str>) -> Result<String, MainProfileGuardError>,
        FExists: FnMut(&str) -> bool,
    {
        let dir_same = same_path(dir);
        if checked.iter().any(|c| same_path(&c.path) == dir_same) {
            return None;
        }
        match validate_dir(dir, local_appdata) {
            Ok(validated) => {
                let net_cookies = win32_join(&validated, r"Network\Cookies");
                let old_cookies = win32_join(&validated, "Cookies");
                let has_cookies = exists(&net_cookies) || exists(&old_cookies);
                checked.push(ProfileCandidate {
                    source,
                    path: validated.clone(),
                    has_cookies,
                });
                has_cookies.then_some(validated)
            }
            Err(MainProfileGuardError::NotFound | MainProfileGuardError::NotADirectory) => {
                checked.push(ProfileCandidate {
                    source,
                    path: dir.to_string(),
                    has_cookies: false,
                });
                None
            }
            Err(err) => {
                errors.push(format!("refused [{}] {dir}: {err}", source.as_str()));
                None
            }
        }
    }

    // 1. Running default Claude process.
    match list_processes() {
        Ok(procs) => {
            if let Some(raw) = default_profile_from_processes(&procs, known_exe) {
                match default_slot(&raw) {
                    Some(slot) => {
                        if let Some(found) = consider(
                            &mut checked,
                            &mut errors,
                            local_appdata,
                            &mut validate_dir,
                            &mut exists,
                            ProfileSource::Process,
                            &slot,
                        ) {
                            return DefaultProfile {
                                slot: Some(found),
                                checked,
                                errors,
                            };
                        }
                    }
                    None => {
                        errors.push(format!(
                            "process --user-data-dir is not a Claude profile folder: {raw}"
                        ));
                    }
                }
            }
        }
        Err(err) => errors.push(format!("process query: {err}")),
    }

    let Some(local) = local_appdata.map(str::trim).filter(|s| !s.is_empty()) else {
        errors.push("LOCALAPPDATA is not set".to_string());
        return DefaultProfile {
            slot: None,
            checked,
            errors,
        };
    };

    // 2. PackageFamilyName folder under Claude-Data.
    let family = match known_family.map(str::trim).filter(|s| !s.is_empty()) {
        Some(f) => Some(f.to_string()),
        None => match lookup_family() {
            Ok(f) => f,
            Err(err) => {
                errors.push(format!("Get-AppxPackage: {err}"));
                None
            }
        },
    };

    let data_dir = win32_join(local, "Claude-Data");
    if let Some(ref fam) = family {
        let dir = win32_join(&data_dir, &fam.to_ascii_lowercase());
        if let Some(found) = consider(
            &mut checked,
            &mut errors,
            local_appdata,
            &mut validate_dir,
            &mut exists,
            ProfileSource::Package,
            &dir,
        ) {
            return DefaultProfile {
                slot: Some(found),
                checked,
                errors,
            };
        }
    }

    // 3. Scan %LOCALAPPDATA%\Claude-Data\claude_* (only after Claude-Data itself passes the guard).
    match validate_dir(&data_dir, Some(local)) {
        Ok(valid_data) => {
            if let Ok(names) = list_dir(&valid_data) {
                let mut candidates: Vec<String> = names
                    .into_iter()
                    .filter(|n| {
                        let lower = n.to_ascii_lowercase();
                        lower.starts_with("claude_") && !lower.ends_with(STASH_SUFFIX)
                    })
                    .collect();
                candidates.sort();
                for name in candidates {
                    let dir = win32_join(&valid_data, &name);
                    if let Some(found) = consider(
                        &mut checked,
                        &mut errors,
                        local_appdata,
                        &mut validate_dir,
                        &mut exists,
                        ProfileSource::Scan,
                        &dir,
                    ) {
                        return DefaultProfile {
                            slot: Some(found),
                            checked,
                            errors,
                        };
                    }
                }
            }
        }
        Err(MainProfileGuardError::NotFound | MainProfileGuardError::NotADirectory) => {}
        Err(err) => {
            errors.push(format!("refused [scan] {data_dir}: {err}"));
        }
    }

    // 4. Legacy MSIX LocalCache fallback.
    if let Some(ref fam) = family {
        let dir = win32_join(local, &format!(r"Packages\{fam}\LocalCache\Roaming\Claude"));
        if let Some(found) = consider(
            &mut checked,
            &mut errors,
            local_appdata,
            &mut validate_dir,
            &mut exists,
            ProfileSource::Msix,
            &dir,
        ) {
            return DefaultProfile {
                slot: Some(found),
                checked,
                errors,
            };
        }
    }

    DefaultProfile {
        slot: None,
        checked,
        errors,
    }
}

/// Live default-profile lookup using Win32 processes, `%LOCALAPPDATA%` guard and real disk checks.
pub fn resolve_default_profile_live(
    known_family: Option<&str>,
    known_exe: Option<&str>,
    local_appdata: Option<&str>,
) -> DefaultProfile {
    resolve_default_profile_with(
        local_appdata,
        known_family,
        known_exe,
        validate_main_profile_dir,
        || query_claude_raw_processes(known_exe).map_err(|e| e.to_string()),
        lookup_package_family_live,
        |file| fs::metadata(file).map(|m| m.is_file()).unwrap_or(false),
        |dir| {
            let entries = fs::read_dir(dir).map_err(|e| e.to_string())?;
            let mut names = Vec::new();
            for entry in entries.flatten() {
                if let Ok(name) = entry.file_name().into_string() {
                    names.push(name);
                }
            }
            Ok(names)
        },
    )
}

/// Plain-text diagnostics for `sign-in-check.log` (paths and yes/no only, never file contents).
pub fn describe_profile_lookup(result: &DefaultProfile, when_iso: &str) -> String {
    let mut lines = vec![format!("Default Claude profile lookup, {when_iso}")];
    for c in &result.checked {
        lines.push(format!(
            "  [{}] {}  cookies: {}",
            c.source.as_str(),
            c.path,
            if c.has_cookies { "yes" } else { "no" }
        ));
    }
    if result.checked.is_empty() {
        lines.push("  (no candidate folder found)".to_string());
    }
    for e in &result.errors {
        lines.push(format!("  error: {e}"));
    }
    lines.push(format!(
        "Result: {}",
        result.slot.as_deref().unwrap_or("none (sign-in disabled)")
    ));
    lines.push(String::new());
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempRoot(PathBuf);

    impl TempRoot {
        fn new(prefix: &str) -> Self {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "launcher-main-guard-{prefix}-{}-{seq}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create temp root");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn seed_fake_profile(dir: &Path) {
        fs::create_dir_all(dir.join("Network")).expect("create Network dir");
        fs::write(dir.join("Network").join("Cookies"), b"fake-cookie-db").expect("write Cookies");
        fs::write(dir.join("config.json"), r#"{"lastKnownAccountUuid":"x"}"#)
            .expect("write config.json");
    }

    #[cfg(target_os = "windows")]
    fn make_junction(link: &Path, target: &Path) {
        let out = Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .stdin(Stdio::null())
            .output()
            .expect("spawn mklink /J");
        assert!(
            out.status.success(),
            "mklink /J failed for {:?} -> {:?}\nstdout: {}\nstderr: {}",
            link,
            target,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn accepts_valid_main_profile_with_case_slash_and_trailing_separator_variations() {
        let root = TempRoot::new("valid");
        let local = root.path().join("Local");
        let slot = local.join("Claude-Data").join("claude_abc123");
        seed_fake_profile(&slot);

        let local_str = local.to_string_lossy().into_owned();
        let slot_str = slot.to_string_lossy().into_owned();

        let variants = [
            (slot_str.clone(), local_str.clone()),
            (format!("{slot_str}\\"), local_str.clone()),
            (format!("{slot_str}\\\\"), format!("{local_str}\\")),
            (slot_str.to_uppercase(), local_str.to_lowercase()),
            (slot_str.replace('\\', "/"), local_str.replace('\\', "/")),
            (format!(r"\\?\{slot_str}"), local_str.clone()),
        ];

        for (candidate, base) in variants {
            let touched = AtomicBool::new(false);
            let res = with_validated_main_profile(&candidate, Some(&base), |p| {
                touched.store(true, Ordering::SeqCst);
                p.join("Network").join("Cookies").is_file()
            });
            assert_eq!(
                res,
                Ok(true),
                "expected valid candidate to pass: {candidate} under {base}"
            );
            assert!(touched.load(Ordering::SeqCst));
        }
    }

    #[test]
    fn rejects_missing_or_invalid_local_appdata_before_any_read() {
        let root = TempRoot::new("missing-env");
        let slot = root.path().join("Claude-Data").join("claude_abc123");
        seed_fake_profile(&slot);
        let slot_str = slot.to_string_lossy().into_owned();

        for (base, expected) in [
            (None, MainProfileGuardError::MissingLocalAppData),
            (Some(""), MainProfileGuardError::MissingLocalAppData),
            (Some("   "), MainProfileGuardError::MissingLocalAppData),
            (
                Some(r"Relative\Local"),
                MainProfileGuardError::InvalidLocalAppData,
            ),
        ] {
            let touched = AtomicBool::new(false);
            let res = with_validated_main_profile(&slot_str, base, |_| {
                touched.store(true, Ordering::SeqCst);
            });
            assert_eq!(res, Err(expected), "base={base:?}");
            assert!(
                !touched.load(Ordering::SeqCst),
                "inspect must never run when LOCALAPPDATA is missing/invalid"
            );
        }
    }

    #[test]
    fn rejects_outside_traversal_similar_prefix_and_self_before_any_read() {
        let root = TempRoot::new("outside");
        let local = root.path().join("Local");
        let local2 = root.path().join("Local2");
        let outside = root.path().join("RealUserLocal");
        let valid_slot = local.join("Claude-Data").join("claude_valid");
        let local2_slot = local2.join("Claude-Data").join("claude_other");
        let outside_slot = outside.join("Claude-Data").join("claude_real");

        seed_fake_profile(&valid_slot);
        seed_fake_profile(&local2_slot);
        seed_fake_profile(&outside_slot);

        let local_str = local.to_string_lossy().into_owned();
        let rejected = [
            outside_slot.to_string_lossy().into_owned(),
            local2_slot.to_string_lossy().into_owned(),
            local_str.clone(),
            format!("{local_str}\\"),
            format!(r"{local_str}\..\RealUserLocal\Claude-Data\claude_real"),
            format!(r"{local_str}\Claude-Data\..\..\RealUserLocal\Claude-Data\claude_real"),
            format!(r"{local_str}\Claude-Data\..\Claude-Data\claude_valid"),
            r"Claude-Data\claude_valid".to_string(),
            r"C:Claude-Data\claude_valid".to_string(),
            r"\Claude-Data\claude_valid".to_string(),
            format!(r"\\.\{}", valid_slot.display()),
            String::new(),
        ];

        for candidate in rejected {
            let touched = AtomicBool::new(false);
            let res = with_validated_main_profile(&candidate, Some(&local_str), |_| {
                touched.store(true, Ordering::SeqCst);
            });
            assert_eq!(
                res,
                Err(MainProfileGuardError::OutsideLocalAppData),
                "candidate must be refused lexically: {candidate}"
            );
            assert!(
                !touched.load(Ordering::SeqCst),
                "inspect must NEVER run for refused path: {candidate}"
            );
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn rejects_direct_and_intermediate_junctions_escaping_local_appdata_before_any_read() {
        let root = TempRoot::new("junction-escape");
        let local = root.path().join("Local");
        let outside_data = root.path().join("Outside").join("Claude-Data");
        let outside_slot = outside_data.join("claude_real");
        seed_fake_profile(&outside_slot);

        let local_data = local.join("Claude-Data");
        fs::create_dir_all(&local_data).expect("create Local\\Claude-Data");
        let local_str = local.to_string_lossy().into_owned();

        let direct_link = local_data.join("claude_escape");
        make_junction(&direct_link, &outside_slot);

        let touched = AtomicBool::new(false);
        let res =
            with_validated_main_profile(&direct_link.to_string_lossy(), Some(&local_str), |_| {
                touched.store(true, Ordering::SeqCst);
            });
        assert_eq!(res, Err(MainProfileGuardError::EscapesLocalAppData));
        assert!(!touched.load(Ordering::SeqCst));
        let _ = fs::remove_dir(&direct_link);

        let local_b = root.path().join("LocalB");
        fs::create_dir_all(&local_b).expect("create LocalB");
        let local_b_str = local_b.to_string_lossy().into_owned();
        let linked_data = local_b.join("Claude-Data");
        make_junction(&linked_data, &outside_data);

        for candidate in [linked_data.clone(), linked_data.join("claude_real")] {
            let touched_b = AtomicBool::new(false);
            let res_b = with_validated_main_profile(
                &candidate.to_string_lossy(),
                Some(&local_b_str),
                |_| {
                    touched_b.store(true, Ordering::SeqCst);
                },
            );
            assert_eq!(
                res_b,
                Err(MainProfileGuardError::EscapesLocalAppData),
                "escaping intermediate junction must fail for {:?}",
                candidate
            );
            assert!(!touched_b.load(Ordering::SeqCst));
        }
        let _ = fs::remove_dir(&linked_data);

        let inside_slot = local_data.join("claude_inside_real");
        seed_fake_profile(&inside_slot);
        let inside_link = local_data.join("claude_inside_link");
        make_junction(&inside_link, &inside_slot);
        assert!(
            validate_main_profile_dir(&inside_link.to_string_lossy(), Some(&local_str)).is_ok()
        );
        let _ = fs::remove_dir(&inside_link);

        let real_local = root.path().join("RealLocal");
        let real_slot = real_local.join("Claude-Data").join("claude_ok");
        seed_fake_profile(&real_slot);
        let local_junction = root.path().join("LocalJunction");
        make_junction(&local_junction, &real_local);
        let via_junction = local_junction.join("Claude-Data").join("claude_ok");
        assert!(validate_main_profile_dir(
            &via_junction.to_string_lossy(),
            Some(&local_junction.to_string_lossy()),
        )
        .is_ok());
        let _ = fs::remove_dir(&local_junction);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn rejects_symlink_escaping_local_appdata_when_os_allows_creating_symlinks() {
        use std::os::windows::fs::symlink_dir;

        let root = TempRoot::new("symlink-escape");
        let local = root.path().join("Local");
        let local_data = local.join("Claude-Data");
        let outside_slot = root.path().join("Outside").join("claude_real");
        fs::create_dir_all(&local_data).expect("create Local\\Claude-Data");
        seed_fake_profile(&outside_slot);

        let link = local_data.join("claude_symlink");
        match symlink_dir(&outside_slot, &link) {
            Ok(()) => {
                let touched = AtomicBool::new(false);
                let res = with_validated_main_profile(
                    &link.to_string_lossy(),
                    Some(&local.to_string_lossy()),
                    |_| {
                        touched.store(true, Ordering::SeqCst);
                    },
                );
                let _ = fs::remove_dir(&link);
                assert_eq!(res, Err(MainProfileGuardError::EscapesLocalAppData));
                assert!(!touched.load(Ordering::SeqCst));
            }
            Err(err) if err.raw_os_error() == Some(1314) => {
                eprintln!("Skipping symlink_dir test (ERROR_PRIVILEGE_NOT_HELD)");
            }
            Err(err) => panic!("unexpected symlink_dir error: {err}"),
        }
    }

    #[test]
    fn rejects_missing_folder_and_regular_file() {
        let root = TempRoot::new("missing-and-file");
        let local = root.path().join("Local");
        fs::create_dir_all(&local).expect("create Local");
        let local_str = local.to_string_lossy().into_owned();

        let missing = local.join("Claude-Data").join("claude_missing");
        assert_eq!(
            validate_main_profile_dir(&missing.to_string_lossy(), Some(&local_str)),
            Err(MainProfileGuardError::NotFound)
        );

        let file_path = local.join("not_a_dir");
        fs::write(&file_path, b"hello").expect("write file");
        assert_eq!(
            validate_main_profile_dir(&file_path.to_string_lossy(), Some(&local_str)),
            Err(MainProfileGuardError::NotADirectory)
        );
    }

    // ---------- Saved config defaultProfile validation ----------

    #[test]
    fn saved_default_profile_from_config_is_rejected_when_outside_or_edited_or_junction() {
        let root = TempRoot::new("saved-config");
        let local = root.path().join("Local");
        let outside = root.path().join("Outside");
        let valid_slot = local.join("Claude-Data").join("claude_abc");
        let outside_slot = outside.join("Claude-Data").join("claude_real");
        let stash_slot = local.join("Claude-Data").join("claude_abc.launcher-stash");
        seed_fake_profile(&valid_slot);
        seed_fake_profile(&outside_slot);
        seed_fake_profile(&stash_slot);

        let local_str = local.to_string_lossy().into_owned();
        assert_eq!(
            validate_saved_default_profile(Some(&valid_slot.to_string_lossy()), Some(&local_str)),
            Some(valid_slot.to_string_lossy().into_owned())
        );
        // Outside LOCALAPPDATA (e.g. edited or stale from another user/session) -> rejected.
        assert_eq!(
            validate_saved_default_profile(Some(&outside_slot.to_string_lossy()), Some(&local_str)),
            None
        );
        // Stash folder saved in config -> rejected.
        assert_eq!(
            validate_saved_default_profile(Some(&stash_slot.to_string_lossy()), Some(&local_str)),
            None
        );
        // Traversal in config -> rejected.
        assert_eq!(
            validate_saved_default_profile(
                Some(&format!(r"{local_str}\..\Outside\Claude-Data\claude_real")),
                Some(&local_str)
            ),
            None
        );
        // Missing LOCALAPPDATA -> rejected.
        assert_eq!(
            validate_saved_default_profile(Some(&valid_slot.to_string_lossy()), None),
            None
        );

        #[cfg(target_os = "windows")]
        {
            let link_slot = local.join("Claude-Data").join("claude_junc");
            make_junction(&link_slot, &outside_slot);
            assert_eq!(
                validate_saved_default_profile(
                    Some(&link_slot.to_string_lossy()),
                    Some(&local_str)
                ),
                None
            );
            let _ = fs::remove_dir(&link_slot);
        }
    }

    // ---------- resolve_default_profile order & guards (matches test/claudeProfile.test.ts) ----------

    const APP: &str = r"C:\Program Files\WindowsApps\Claude_3.6556.2.0_x64__abc123\app\Claude.exe";

    fn running_procs(dir: &str) -> Vec<DesktopProcessInfo> {
        vec![
            DesktopProcessInfo {
                pid: 1,
                parent_pid: None,
                exe: APP.to_string(),
                command_line: format!(r#""{APP}""#),
            },
            DesktopProcessInfo {
                pid: 2,
                parent_pid: Some(1),
                exe: APP.to_string(),
                command_line: format!(r#""{APP}" --type=gpu-process --user-data-dir={dir}"#),
            },
        ]
    }

    #[test]
    fn lookup_order_process_package_scan_msix_and_fail_safe_logging() {
        let local = r"C:\Users\u\AppData\Local";
        let data = r"C:\Users\u\AppData\Local\Claude-Data";
        let real = r"C:\Users\u\AppData\Local\Claude-Data\claude_abc123";
        let other = r"C:\Users\u\AppData\Local\Claude-Data\claude_runningone";
        let msix = r"C:\Users\u\AppData\Local\Packages\Claude_abc123\LocalCache\Roaming\Claude";

        let lexical_only = |dir: &str, base: Option<&str>| {
            is_within_local_appdata_lexical(dir, base).map(|(norm, _)| norm)
        };

        // 1st: running process wins over package folder.
        let r1 = resolve_default_profile_with(
            Some(local),
            None,
            None,
            lexical_only,
            || Ok(running_procs(other)),
            || Ok(Some("Claude_abc123".to_string())),
            |f| f == format!(r"{other}\Network\Cookies") || f == format!(r"{real}\Network\Cookies"),
            |_| Err("ENOENT".to_string()),
        );
        assert_eq!(r1.slot.as_deref(), Some(other));
        assert_eq!(r1.checked.len(), 1);
        assert_eq!(r1.checked[0].source, ProfileSource::Process);

        // 1st: trailing slash dropped; non-Claude --user-data-dir refused.
        let r_slash = resolve_default_profile_with(
            Some(local),
            None,
            None,
            lexical_only,
            || Ok(running_procs(&format!(r"{real}\"))),
            || Ok(Some("Claude_abc123".to_string())),
            |f| f == format!(r"{real}\Network\Cookies"),
            |_| Err("ENOENT".to_string()),
        );
        assert_eq!(r_slash.slot.as_deref(), Some(real));

        let odd = r"C:\Temp\someprofile";
        let r_odd = resolve_default_profile_with(
            Some(local),
            None,
            None,
            lexical_only,
            || Ok(running_procs(odd)),
            || Ok(Some("Claude_abc123".to_string())),
            |f| f == format!(r"{odd}\Network\Cookies"),
            |_| Err("ENOENT".to_string()),
        );
        assert_ne!(r_odd.slot.as_deref(), Some(odd));
        assert!(r_odd.errors.iter().any(|e| e.contains(odd)));

        // 2nd: known_family skips PowerShell lookup.
        let r2 = resolve_default_profile_with(
            Some(local),
            Some("Claude_ABC123"),
            None,
            lexical_only,
            || Ok(Vec::new()),
            || Err("PowerShell must not run".to_string()),
            |f| f == format!(r"{real}\Network\Cookies"),
            |_| Err("ENOENT".to_string()),
        );
        assert_eq!(r2.slot.as_deref(), Some(real));
        assert!(r2.errors.is_empty());

        // 3rd: scan ignores .launcher-stash and checks sorted claude_* folders.
        let found = format!(r"{data}\claude_zzz");
        let r3 = resolve_default_profile_with(
            Some(local),
            Some("Claude_abc123"),
            None,
            lexical_only,
            || Ok(Vec::new()),
            || Ok(None),
            |f| {
                f == format!(r"{data}\claude_abc123.launcher-stash\Network\Cookies")
                    || f == format!(r"{found}\Network\Cookies")
            },
            |d| {
                assert_eq!(d, data);
                Ok(vec![
                    "claude_abc123.launcher-stash".to_string(),
                    "claude_empty".to_string(),
                    "claude_zzz".to_string(),
                    "other".to_string(),
                ])
            },
        );
        assert_eq!(r3.slot.as_deref(), Some(found.as_str()));
        let paths: Vec<&str> = r3.checked.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths, vec![real, &format!(r"{data}\claude_empty"), &found]);

        // 4th: legacy MSIX LocalCache fallback (Cookies or Network\Cookies).
        for cookie_file in [
            format!(r"{msix}\Cookies"),
            format!(r"{msix}\Network\Cookies"),
        ] {
            let r4 = resolve_default_profile_with(
                Some(local),
                Some("Claude_abc123"),
                None,
                lexical_only,
                || Ok(Vec::new()),
                || Ok(None),
                |f| f == cookie_file,
                |_| Err("ENOENT".to_string()),
            );
            assert_eq!(r4.slot.as_deref(), Some(msix));
        }

        // Fail-safe: no cookies anywhere + describe_profile_lookup format.
        let r_none = resolve_default_profile_with(
            Some(local),
            Some("Claude_abc123"),
            None,
            lexical_only,
            || Ok(running_procs(real)),
            || Ok(None),
            |_| false,
            |_| Ok(vec!["claude_abc123".to_string()]),
        );
        assert_eq!(r_none.slot, None);
        assert_eq!(r_none.checked.len(), 2);
        let log = describe_profile_lookup(&r_none, "1970-01-01T00:00:00.000Z");
        assert!(log.contains("[process] ") && log.contains("claude_abc123  cookies: no"));
        assert!(log.contains("Result: none (sign-in disabled)"));

        // Errors logged cleanly; missing LOCALAPPDATA never guesses.
        let r_err = resolve_default_profile_with(
            Some(local),
            None,
            None,
            lexical_only,
            || Err("timeout".to_string()),
            || Err("no ps".to_string()),
            |_| false,
            |_| Err("ENOENT".to_string()),
        );
        assert_eq!(r_err.slot, None);
        assert_eq!(
            r_err.errors,
            vec!["process query: timeout", "Get-AppxPackage: no ps"]
        );

        let r_no_env = resolve_default_profile_with(
            None,
            None,
            None,
            lexical_only,
            || Ok(running_procs(real)),
            || Ok(Some("Claude_abc123".to_string())),
            |_| true,
            |_| Ok(vec!["claude_abc123".to_string()]),
        );
        assert_eq!(r_no_env.slot, None);
        assert!(r_no_env
            .errors
            .iter()
            .any(|e| e.contains("LOCALAPPDATA is not set")));
    }

    #[test]
    fn process_candidate_outside_local_appdata_is_refused_before_exists_check() {
        let root = TempRoot::new("proc-outside");
        let temp_local = root.path().join("TempLocal");
        let real_local = root.path().join("RealUserLocal");
        let real_slot = real_local.join("Claude-Data").join("claude_real");
        fs::create_dir_all(&temp_local).expect("create temp local");
        seed_fake_profile(&real_slot);

        let exists_calls: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let res = resolve_default_profile_with(
            Some(&temp_local.to_string_lossy()),
            Some("Claude_teste"),
            None,
            validate_main_profile_dir,
            || Ok(running_procs(&real_slot.to_string_lossy())),
            || Ok(None),
            |file| {
                exists_calls.borrow_mut().push(file.to_string());
                fs::metadata(file).map(|m| m.is_file()).unwrap_or(false)
            },
            |_| Ok(Vec::new()),
        );

        assert_eq!(res.slot, None);
        assert!(
            exists_calls.borrow().is_empty(),
            "exists must NEVER be called for a process profile outside LOCALAPPDATA: {:?}",
            exists_calls.borrow()
        );
        assert!(res
            .errors
            .iter()
            .any(|e| e.contains("refused [process]") && e.contains("outside LOCALAPPDATA")));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn claude_data_junction_to_outside_is_refused_before_listing_or_reading() {
        let root = TempRoot::new("scan-junction");
        let temp_local = root.path().join("TempLocal");
        let outside_data = root.path().join("Outside").join("Claude-Data");
        let outside_slot = outside_data.join("claude_teste");
        fs::create_dir_all(&temp_local).expect("create temp local");
        seed_fake_profile(&outside_slot);

        let linked_data = temp_local.join("Claude-Data");
        make_junction(&linked_data, &outside_data);

        let listed = AtomicBool::new(false);
        let existed = AtomicBool::new(false);
        let res = resolve_default_profile_with(
            Some(&temp_local.to_string_lossy()),
            Some("Claude_teste"),
            None,
            validate_main_profile_dir,
            || Ok(Vec::new()),
            || Ok(None),
            |_| {
                existed.store(true, Ordering::SeqCst);
                true
            },
            |_| {
                listed.store(true, Ordering::SeqCst);
                Ok(vec!["claude_teste".to_string()])
            },
        );
        let _ = fs::remove_dir(&linked_data);

        assert_eq!(res.slot, None);
        assert!(!listed.load(Ordering::SeqCst), "list_dir must NEVER run");
        assert!(!existed.load(Ordering::SeqCst), "exists must NEVER run");
        assert!(res
            .errors
            .iter()
            .any(|e| e.contains("escapes LOCALAPPDATA")));
    }

    #[test]
    fn a_missing_main_folder_is_accepted_only_where_it_could_be() {
        let root = TempRoot::new("missing-main");
        let local = root.path().join("Local");
        let outside = root.path().join("Outside");
        fs::create_dir_all(&local).expect("create Local");
        fs::create_dir_all(&outside).expect("create Outside");
        let local_str = local.to_string_lossy().into_owned();
        let check = |dir: &Path| validate_main_path(&dir.to_string_lossy(), Some(&local_str));

        let missing = local.join("Claude-Data").join("claude_abc");
        assert_eq!(check(&missing), Ok(missing.to_string_lossy().into_owned()));
        assert!(check(&outside.join("claude_abc")).is_err());
        assert!(check(&local.join("..").join("Outside").join("claude_abc")).is_err());
        assert!(validate_main_path(&missing.to_string_lossy(), None).is_err());

        make_junction(&local.join("Claude-Data"), &outside);
        assert!(check(&missing).is_err(), "its parent leads outside");
        fs::remove_dir_all(&outside).expect("remove Outside");
        assert_eq!(
            check(&missing),
            Err(MainProfileGuardError::EscapesLocalAppData),
            "a link that leads nowhere is not a missing folder"
        );
    }
}
