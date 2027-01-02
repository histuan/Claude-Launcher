// Signed-in signals from a Claude profile:
// 1. A valid claude.ai "sessionKey" row in <profile>\Network\Cookies (SQLite), queried ONLY on a
//    temporary copy outside any profile folder that is always deleted (including on error or panic,
//    without following links). Only names, hosts, expiry and value LENGTHS are ever selected;
//    cookie values and encrypted_value bytes are never read, decrypted or logged.
// 2. Account-related key NAMES in <profile>\config.json (never values). Unreadable JSON = None.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use super::remove_tree_no_follow;

pub const SESSION_COOKIE: &str = "sessionKey";

/// Seconds between 1601-01-01 (Chromium epoch) and 1970-01-01.
const EPOCH_1601_S: i64 = 11_644_473_600;

const SESSION_QUERY: &str =
    "SELECT expires_utc / 1000000 AS exp, length(value) AS v, length(encrypted_value) AS e \
     FROM cookies WHERE name = ?1 AND (host_key = 'claude.ai' OR host_key LIKE '%.claude.ai')";

const CLEANUP_RETRIES: usize = 5;
const CLEANUP_RETRY_DELAY: Duration = Duration::from_millis(100);

const TEMP_PREFIX: &str = "claude-launcher-cookies-";

static TEMP_COOKIE_SEQ: AtomicU64 = AtomicU64::new(0);
static EXITING: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CookieSignal {
    Found,
    Missing,
    Expired,
    Empty,
}

impl CookieSignal {
    pub fn log_label(self) -> &'static str {
        match self {
            Self::Found => "cookie found",
            Self::Missing => "cookie not found",
            Self::Expired => "cookie expired",
            Self::Empty => "cookie empty",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CookieCheck {
    Found,
    Missing,
    Expired,
    Empty,
    Unreadable(String),
}

impl CookieCheck {
    pub fn signal(&self) -> Option<CookieSignal> {
        match self {
            Self::Found => Some(CookieSignal::Found),
            Self::Missing => Some(CookieSignal::Missing),
            Self::Expired => Some(CookieSignal::Expired),
            Self::Empty => Some(CookieSignal::Empty),
            Self::Unreadable(_) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardState {
    SignedIn,
    SignedOut,
    Unknown,
}

impl CardState {
    pub fn as_saved_bool(self) -> Option<bool> {
        match self {
            Self::SignedIn => Some(true),
            Self::SignedOut => Some(false),
            Self::Unknown => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SessionRow {
    /// `expires_utc / 1_000_000` (seconds since 1601-01-01); 0 = session cookie (no expiry).
    exp: Option<i64>,
    /// `length(value)` only: the value is never read.
    v: Option<i64>,
    /// `length(encrypted_value)` only: the encrypted value is never read.
    e: Option<i64>,
}

/// Pure decision on the sessionKey rows (any valid non-expired, non-empty row wins).
fn classify_session_rows(rows: &[SessionRow], now_ms: i64) -> CookieSignal {
    if rows.is_empty() {
        return CookieSignal::Missing;
    }
    let now_s = now_ms.div_euclid(1000).saturating_add(EPOCH_1601_S);
    let is_expired = |r: &SessionRow| {
        let exp = r.exp.unwrap_or(0);
        exp > 0 && exp <= now_s
    };
    let is_empty = |r: &SessionRow| r.v.unwrap_or(0) == 0 && r.e.unwrap_or(0) == 0;
    if rows.iter().any(|r| !is_expired(r) && !is_empty(r)) {
        return CookieSignal::Found;
    }
    if rows.iter().any(is_expired) {
        CookieSignal::Expired
    } else {
        CookieSignal::Empty
    }
}

pub fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// RAII temporary folder for a private SQLite copy. Deleted on drop (normal return, error, or panic)
/// using `remove_tree_no_follow` with brief retries for transient Windows handle releases.
struct TempCookieDir(PathBuf);

impl TempCookieDir {
    fn create_in(root: &Path) -> io::Result<Self> {
        if EXITING.load(Ordering::SeqCst) {
            return Err(io::Error::other("the launcher is closing"));
        }
        let seq = TEMP_COOKIE_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = root.join(format!("{TEMP_PREFIX}{}-{seq}", std::process::id()));
        // Never reuse an existing folder: it could hold another copy's -wal or be a link.
        fs::create_dir(&dir)?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempCookieDir {
    fn drop(&mut self) {
        for attempt in 0..CLEANUP_RETRIES {
            match remove_tree_no_follow(&self.0) {
                Ok(()) => return,
                Err(_) if attempt + 1 < CLEANUP_RETRIES => {
                    std::thread::sleep(CLEANUP_RETRY_DELAY);
                }
                Err(_) => return,
            }
        }
    }
}

/// Called first on exit: background reads end with the process, so no new copy may start.
pub fn stop_new_copies() {
    EXITING.store(true, Ordering::SeqCst);
}

/// The launcher did not close after all.
pub fn allow_new_copies() {
    EXITING.store(false, Ordering::SeqCst);
}

/// Deletes temporary copies whose `Drop` never ran because the launcher ended in the middle of a read:
/// `own` = this process's copies (on exit), otherwise the ones other launcher processes left (on start).
pub fn remove_leftover_copies(root: &Path, own: bool) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let pid = name
            .to_str()
            .and_then(|n| n.strip_prefix(TEMP_PREFIX))
            .and_then(|rest| rest.split_once('-'))
            .filter(|(_, seq)| seq.parse::<u64>().is_ok())
            .and_then(|(pid, _)| pid.parse::<u32>().ok());
        if pid.is_some_and(|pid| (pid == std::process::id()) == own) {
            drop(TempCookieDir(entry.path()));
        }
    }
}

fn copy_err_reason(err: &io::Error) -> String {
    if let Some(code) = err.raw_os_error() {
        format!("copy failed (os error {code})")
    } else {
        format!("copy failed ({})", err.kind())
    }
}

fn find_cookie_source(profile_dir: &Path) -> Option<PathBuf> {
    let candidates = [
        profile_dir.join("Network").join("Cookies"),
        profile_dir.join("Cookies"),
    ];
    candidates
        .into_iter()
        .find(|path| fs::metadata(path).map(|m| m.is_file()).unwrap_or(false))
}

fn copy_companion(source: &Path, dest: &Path, suffix: &str) {
    let mut src_os = source.as_os_str().to_os_string();
    src_os.push(suffix);
    let src_path = PathBuf::from(src_os);
    let mut dst_os = dest.as_os_str().to_os_string();
    dst_os.push(suffix);
    let dst_path = PathBuf::from(dst_os);
    let _ = fs::copy(&src_path, &dst_path);
}

fn open_temp_sqlite(copy: &Path, read_only: bool) -> rusqlite::Result<Connection> {
    let flags = if read_only {
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX
    };
    Connection::open_with_flags(copy, flags)
}

/// Runs `read` on a private temporary copy of the profile's cookie database (including `-journal`
/// and `-wal`), outside any profile folder, and always deletes the copy before returning or unwinding.
fn on_cookie_copy<T, F>(
    profile_dir: &Path,
    temp_root: Option<&Path>,
    mut read: F,
) -> Result<T, String>
where
    F: FnMut(&Connection) -> rusqlite::Result<T>,
{
    let Some(source) = find_cookie_source(profile_dir) else {
        return Err("no cookie file".to_string());
    };
    let root = temp_root
        .map(Path::to_path_buf)
        .unwrap_or_else(std::env::temp_dir);
    let temp_dir =
        TempCookieDir::create_in(&root).map_err(|err| format!("temp dir failed ({err})"))?;
    let copy = temp_dir.path().join("Cookies");
    if let Err(err) = fs::copy(&source, &copy) {
        return Err(copy_err_reason(&err));
    }
    copy_companion(&source, &copy, "-journal");
    copy_companion(&source, &copy, "-wal");

    // Read-only first; if a copied -journal / -wal needs replay, reopen read-write ONLY on our copy.
    let ro_attempt = open_temp_sqlite(&copy, true).and_then(|conn| {
        let res = read(&conn);
        drop(conn);
        res
    });
    match ro_attempt {
        Ok(value) => Ok(value),
        Err(_) => {
            let rw_attempt = open_temp_sqlite(&copy, false).and_then(|conn| {
                let res = read(&conn);
                drop(conn);
                res
            });
            rw_attempt.map_err(|err| format!("sqlite: {err}"))
        }
    }
}

/// Checks for a valid `claude.ai` `sessionKey` cookie on a temporary copy of the profile's cookie DB.
/// Never opens the profile's real file with SQLite and never selects cookie values.
pub fn read_session_cookie(
    profile_dir: &Path,
    temp_root: Option<&Path>,
    now_ms: i64,
    cookie_name: &str,
) -> CookieCheck {
    let result = on_cookie_copy(profile_dir, temp_root, |conn| {
        let mut stmt = conn.prepare(SESSION_QUERY)?;
        let rows = stmt
            .query_map([cookie_name], |row| {
                Ok(SessionRow {
                    exp: row.get(0)?,
                    v: row.get(1)?,
                    e: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    });
    match result {
        Ok(rows) => match classify_session_rows(&rows, now_ms) {
            CookieSignal::Found => CookieCheck::Found,
            CookieSignal::Missing => CookieCheck::Missing,
            CookieSignal::Expired => CookieCheck::Expired,
            CookieSignal::Empty => CookieCheck::Empty,
        },
        Err(reason) => CookieCheck::Unreadable(reason),
    }
}

/// Column names of the `cookies` table (self-check); `Some([])` when no such table; `None` when unreadable.
pub fn read_cookie_columns(profile_dir: &Path, temp_root: Option<&Path>) -> Option<Vec<String>> {
    on_cookie_copy(profile_dir, temp_root, |conn| {
        let mut stmt = conn.prepare("PRAGMA table_info(cookies)")?;
        let cols = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(cols)
    })
    .ok()
}

/// Account-related key NAMES in `<profile>\config.json` (values are never read):
/// any `"oauth:*"` key, `"lastKnownAccountUuid"`, or any key containing `"Account"`.
/// Unparseable or non-object JSON returns `None` (unreadable, never "no keys").
fn account_key_names(config_json: &str) -> Option<Vec<String>> {
    let value: Value = serde_json::from_str(config_json).ok()?;
    let obj = value.as_object()?;
    let keys = obj
        .keys()
        .filter(|k| {
            k.starts_with("oauth:") || k.as_str() == "lastKnownAccountUuid" || k.contains("Account")
        })
        .cloned()
        .collect();
    Some(keys)
}

/// Reads account key names from `<profile>\config.json`.
/// `Some([])` = file missing or no account keys; `None` = unreadable or invalid JSON.
pub fn profile_account_keys(profile_dir: &Path) -> Option<Vec<String>> {
    match fs::read_to_string(profile_dir.join("config.json")) {
        Ok(text) => account_key_names(&text),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Some(Vec::new()),
        Err(_) => None,
    }
}

/// Whether Claude wrote in `<profile>\config.json` that its window was last signed out. The cookie and the account keys
/// stay there after the session ends inside Claude. A missing key says nothing.
pub fn session_ended(profile_dir: &Path) -> bool {
    fs::read_to_string(profile_dir.join("config.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .is_some_and(|config| config["windowSizeWasSignedIn"] == false)
}

/// First account-related key name in `config_json` not in `baseline` (values are never read).
pub fn new_account_key(baseline: &[String], config_json: &str) -> Option<String> {
    account_key_names(config_json)?
        .into_iter()
        .find(|key| !baseline.iter().any(|b| b == key))
}

/// Reads `<profile>\config.json` and returns the first new account-related key name not in `baseline`.
pub fn profile_new_account_key(profile_dir: &Path, baseline: &[String]) -> Option<String> {
    let text = fs::read_to_string(profile_dir.join("config.json")).ok()?;
    new_account_key(baseline, &text)
}

/// Stat-only fingerprint (mtime + size) of `<profile>\Network\Cookies` and its `-journal` / `-wal`.
/// Never opens the files while Claude runs. Missing files show as `"-"`.
pub fn cookie_db_stats(profile_dir: &Path) -> String {
    let net = profile_dir.join("Network");
    ["Cookies", "Cookies-journal", "Cookies-wal"]
        .iter()
        .map(|name| {
            fs::metadata(net.join(name))
                .and_then(|meta| {
                    let mtime = meta.modified()?;
                    let nanos = mtime
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_nanos();
                    Ok(format!("{nanos}:{}", meta.len()))
                })
                .unwrap_or_else(|_| "-".to_string())
        })
        .collect::<Vec<_>>()
        .join("|")
}

/// Card state from two signals (guard 3): a found cookie = SignedIn; SignedOut only when both agree
/// (missing/expired/empty cookie AND readable config.json with zero account keys); disagreement or
/// unreadable config.json = Unknown.
pub fn card_state(cookie: CookieSignal, keys: Option<&[String]>) -> CardState {
    if cookie == CookieSignal::Found {
        return CardState::SignedIn;
    }
    match keys {
        Some([]) => CardState::SignedOut,
        _ => CardState::Unknown,
    }
}

/// Extracts Claude's version from its MSIX exe path (`...\Claude_<digits.digits...>_...`), or `None`.
pub fn claude_version(exe: &str) -> Option<String> {
    for seg in exe.split(['\\', '/']) {
        if seg.len() <= "Claude_".len() {
            continue;
        }
        let Some(prefix) = seg.get(..7) else {
            continue;
        };
        if !prefix.eq_ignore_ascii_case("Claude_") {
            continue;
        }
        let rest = &seg[7..];
        let Some((ver, _)) = rest.split_once('_') else {
            continue;
        };
        let valid = ver.contains('.')
            && ver
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()));
        if valid {
            return Some(ver.to_string());
        }
    }
    None
}

/// Whether raw bytes contain the plain ASCII cookie name `sessionKey` (never reads or returns values).
fn contains_session_key_bytes(files: &[Vec<u8>]) -> bool {
    let needle = SESSION_COOKIE.as_bytes();
    files
        .iter()
        .any(|buf| buf.windows(needle.len()).any(|w| w == needle))
}

/// Checks whether a profile's cookie files ever held a `sessionKey` (for self-check `everSignedIn`).
pub fn profile_ever_signed_in(profile_dir: &Path) -> bool {
    let names = ["Cookies", "Cookies-journal", "Cookies-wal"];
    let mut files = Vec::with_capacity(6);
    for name in names {
        for path in [
            profile_dir.join("Network").join(name),
            profile_dir.join(name),
        ] {
            if let Ok(bytes) = fs::read(path) {
                files.push(bytes);
            }
        }
    }
    contains_session_key_bytes(&files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{catch_unwind, AssertUnwindSafe};

    const NOW_MS: i64 = 1_793_145_600_000; // 2026-10-28T00:00:00Z

    fn chromium_time(ms: i64) -> i64 {
        (ms + 11_644_473_600_000) * 1000
    }

    fn future_time() -> i64 {
        chromium_time(NOW_MS + 30 * 86_400_000)
    }

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(prefix: &str) -> Self {
            let seq = TEMP_COOKIE_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "launcher-cookie-test-{prefix}-{}-{seq}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create test dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = remove_tree_no_follow(&self.0);
        }
    }

    fn create_cookie_db(file: &Path, rows: &[(&str, &str, i64, &[u8])]) {
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent).expect("create db parent");
        }
        let conn = Connection::open(file).expect("open test db");
        conn.execute_batch(
            "CREATE TABLE cookies (creation_utc INTEGER, host_key TEXT, name TEXT, value TEXT, \
             encrypted_value BLOB, expires_utc INTEGER);",
        )
        .expect("create cookies table");
        for &(host, name, expires, enc) in rows {
            conn.execute(
                "INSERT INTO cookies VALUES (0, ?1, ?2, '', ?3, ?4)",
                rusqlite::params![host, name, enc, expires],
            )
            .expect("insert cookie row");
        }
    }

    #[test]
    fn leftover_copies_are_removed_by_owner_and_nothing_else_is_touched() {
        let root = TestDir::new("leftover");
        let own = std::process::id();
        let make = |name: String| {
            let dir = root.path().join(name);
            fs::create_dir(&dir).expect("create dir");
            fs::write(dir.join("Cookies"), "copy").expect("write copy");
            dir
        };
        let mine = make(format!("{TEMP_PREFIX}{own}-7"));
        let other = make(format!("{TEMP_PREFIX}{}-0", own.wrapping_add(1)));
        let electron = make(format!("{TEMP_PREFIX}a1B2c3"));
        let unrelated = make("something-else-1-2".to_string());

        remove_leftover_copies(root.path(), false);
        assert!(!other.exists(), "copy left by a dead launcher is removed");
        assert!(mine.exists(), "a copy in use by this process is kept");

        remove_leftover_copies(root.path(), true);
        assert!(!mine.exists(), "own copies are removed on exit");
        assert!(electron.exists() && unrelated.exists());
    }

    #[test]
    fn temp_copy_never_reuses_an_existing_folder() {
        let root = TestDir::new("no-reuse");
        let own = std::process::id();
        // Other tests advance the sequence in parallel: occupy a wide range of the next names.
        let next = TEMP_COOKIE_SEQ.load(Ordering::Relaxed);
        for seq in next..next + 500 {
            fs::create_dir(root.path().join(format!("{TEMP_PREFIX}{own}-{seq}"))).expect("occupy");
        }
        assert!(TempCookieDir::create_in(root.path()).is_err());
    }

    #[test]
    fn session_key_found_and_deleted_after_sign_out_with_temp_copy_cleaned() {
        let profile = TestDir::new("found-del");
        let temp = TestDir::new("found-del-tmp");
        let file = profile.path().join("Network").join("Cookies");
        create_cookie_db(
            &file,
            &[
                (".claude.ai", "sessionKey", future_time(), &[0x01]),
                (".claude.ai", "anthropic-device-id", future_time(), &[0x02]),
            ],
        );

        assert_eq!(
            read_session_cookie(profile.path(), Some(temp.path()), NOW_MS, SESSION_COOKIE),
            CookieCheck::Found
        );

        // Sign-out deletes the row; SQLite may keep bytes in free pages.
        let conn = Connection::open(&file).expect("reopen db");
        conn.execute("DELETE FROM cookies WHERE name = 'sessionKey'", [])
            .expect("delete sessionKey");
        drop(conn);

        assert_eq!(
            read_session_cookie(profile.path(), Some(temp.path()), NOW_MS, SESSION_COOKIE),
            CookieCheck::Missing
        );
        let leftover: Vec<_> = fs::read_dir(temp.path())
            .expect("read temp")
            .filter_map(Result::ok)
            .collect();
        assert!(leftover.is_empty(), "temporary copy must be deleted");
    }

    #[test]
    fn only_claude_ai_hosts_count_and_fallback_cookies_path_works() {
        let profile = TestDir::new("hosts");
        let net_file = profile.path().join("Network").join("Cookies");
        create_cookie_db(
            &net_file,
            &[
                (".example.com", "sessionKey", future_time(), &[0x01]),
                (".notclaude.ai", "sessionKey", future_time(), &[0x01]),
            ],
        );
        assert_eq!(
            read_session_cookie(profile.path(), None, NOW_MS, SESSION_COOKIE),
            CookieCheck::Missing
        );

        // Fallback <profile>\Cookies is used only when Network\Cookies is missing.
        create_cookie_db(
            &profile.path().join("Cookies"),
            &[("claude.ai", "sessionKey", future_time(), &[0x01])],
        );
        assert_eq!(
            read_session_cookie(profile.path(), None, NOW_MS, SESSION_COOKIE),
            CookieCheck::Missing
        );
        fs::remove_file(&net_file).expect("remove Network/Cookies");
        assert_eq!(
            read_session_cookie(profile.path(), None, NOW_MS, SESSION_COOKIE),
            CookieCheck::Found
        );
    }

    #[test]
    fn unreadable_cookie_db_returns_unreadable_with_reason() {
        let profile = TestDir::new("unreadable");
        let temp = TestDir::new("unreadable-tmp");
        assert_eq!(
            read_session_cookie(profile.path(), Some(temp.path()), NOW_MS, SESSION_COOKIE),
            CookieCheck::Unreadable("no cookie file".to_string())
        );

        let file = profile.path().join("Network").join("Cookies");
        fs::create_dir_all(file.parent().unwrap()).expect("create Network");
        fs::write(&file, b"not a database").expect("write garbage");
        let res = read_session_cookie(profile.path(), Some(temp.path()), NOW_MS, SESSION_COOKIE);
        assert!(
            matches!(&res, CookieCheck::Unreadable(r) if r.starts_with("sqlite: ")),
            "expected sqlite unreadable, got {res:?}"
        );

        fs::remove_file(&file).expect("remove garbage");
        let conn = Connection::open(&file).expect("open db");
        conn.execute("CREATE TABLE other (x INTEGER)", [])
            .expect("create other");
        drop(conn);
        let res2 = read_session_cookie(profile.path(), Some(temp.path()), NOW_MS, SESSION_COOKIE);
        assert!(matches!(res2, CookieCheck::Unreadable(_)));

        let leftover: Vec<_> = fs::read_dir(temp.path())
            .expect("read temp")
            .filter_map(Result::ok)
            .collect();
        assert!(
            leftover.is_empty(),
            "temporary copy must be deleted even on query failure"
        );
    }

    #[test]
    fn expired_empty_session_cookie_and_mixed_rows_classify_correctly() {
        let profile = TestDir::new("states");
        let file = profile.path().join("Network").join("Cookies");

        create_cookie_db(
            &file,
            &[(
                ".claude.ai",
                "sessionKey",
                chromium_time(NOW_MS - 1000),
                &[0x01],
            )],
        );
        assert_eq!(
            read_session_cookie(profile.path(), None, NOW_MS, SESSION_COOKIE),
            CookieCheck::Expired
        );

        fs::remove_file(&file).unwrap();
        create_cookie_db(&file, &[("claude.ai", "sessionKey", future_time(), &[])]);
        assert_eq!(
            read_session_cookie(profile.path(), None, NOW_MS, SESSION_COOKIE),
            CookieCheck::Empty
        );

        fs::remove_file(&file).unwrap();
        create_cookie_db(&file, &[("claude.ai", "sessionKey", 0, &[0x01])]);
        assert_eq!(
            read_session_cookie(profile.path(), None, NOW_MS, SESSION_COOKIE),
            CookieCheck::Found
        );

        fs::remove_file(&file).unwrap();
        create_cookie_db(
            &file,
            &[
                (
                    "claude.ai",
                    "sessionKey",
                    chromium_time(NOW_MS - 1000),
                    &[0x01],
                ),
                (".claude.ai", "sessionKey", future_time(), &[0x01]),
            ],
        );
        assert_eq!(
            read_session_cookie(profile.path(), None, NOW_MS, SESSION_COOKIE),
            CookieCheck::Found
        );
    }

    #[test]
    fn wal_file_is_copied_alongside_cookies_and_temp_copy_is_removed() {
        let profile = TestDir::new("wal");
        let temp = TestDir::new("wal-tmp");
        let file = profile.path().join("Network").join("Cookies");
        create_cookie_db(&file, &[]);

        let conn = Connection::open(&file).expect("open wal db");
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;")
            .expect("enable wal");
        conn.execute(
            "INSERT INTO cookies VALUES (0, '.claude.ai', 'sessionKey', '', x'01', ?1)",
            [future_time()],
        )
        .expect("insert into wal");

        let wal_path = profile.path().join("Network").join("Cookies-wal");
        let wal_len = fs::metadata(&wal_path).expect("wal exists").len();
        assert!(wal_len > 0, "row must reside in -wal file");

        let check = read_session_cookie(profile.path(), Some(temp.path()), NOW_MS, SESSION_COOKIE);
        drop(conn);

        assert_eq!(check, CookieCheck::Found);
        let leftover: Vec<_> = fs::read_dir(temp.path())
            .expect("read temp")
            .filter_map(Result::ok)
            .collect();
        assert!(
            leftover.is_empty(),
            "temporary copy and its -wal/-shm must be deleted"
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn locked_cookie_db_returns_unreadable_never_missing_and_cleans_temp() {
        use std::fs::OpenOptions;
        use std::os::windows::fs::OpenOptionsExt;

        let profile = TestDir::new("locked");
        let temp = TestDir::new("locked-tmp");
        let file = profile.path().join("Network").join("Cookies");
        create_cookie_db(
            &file,
            &[(".claude.ai", "sessionKey", future_time(), &[0x01])],
        );

        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&file)
            .expect("lock Cookies exclusively");

        let res = read_session_cookie(profile.path(), Some(temp.path()), NOW_MS, SESSION_COOKIE);
        drop(lock);

        assert!(
            matches!(&res, CookieCheck::Unreadable(r) if r.starts_with("copy failed")),
            "locked DB must be Unreadable (never Missing), got {res:?}"
        );
        let leftover: Vec<_> = fs::read_dir(temp.path())
            .expect("read temp")
            .filter_map(Result::ok)
            .collect();
        assert!(
            leftover.is_empty(),
            "temporary folder must be removed after copy failure"
        );
    }

    #[test]
    fn temp_copy_is_deleted_even_if_query_callback_panics() {
        let profile = TestDir::new("panic");
        let temp = TestDir::new("panic-tmp");
        let file = profile.path().join("Network").join("Cookies");
        create_cookie_db(
            &file,
            &[(".claude.ai", "sessionKey", future_time(), &[0x01])],
        );

        let caught = catch_unwind(AssertUnwindSafe(|| {
            let _ = on_cookie_copy(
                profile.path(),
                Some(temp.path()),
                |_conn| -> rusqlite::Result<()> {
                    panic!("simulated query panic");
                },
            );
        }));
        assert!(caught.is_err(), "expected panic to propagate");

        let leftover: Vec<_> = fs::read_dir(temp.path())
            .expect("read temp")
            .filter_map(Result::ok)
            .collect();
        assert!(
            leftover.is_empty(),
            "temporary copy must be deleted even after panic"
        );
    }

    #[test]
    fn only_a_clear_signed_out_window_means_the_session_ended() {
        let dir = std::env::temp_dir().join(format!("claude-ended-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        assert!(!session_ended(&dir), "no config.json");
        for (text, ended) in [
            (
                r#"{"windowSizeWasSignedIn":false,"lastKnownAccountUuid":"x"}"#,
                true,
            ),
            (r#"{"windowSizeWasSignedIn":true}"#, false),
            (r#"{"windowSizeWasSignedIn":null}"#, false),
            (r#"{"locale":"en"}"#, false),
            ("[]", false),
            (r#"{"windowSizeWas"#, false),
        ] {
            fs::write(dir.join("config.json"), text).unwrap();
            assert_eq!(session_ended(&dir), ended, "{text}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn account_keys_card_state_version_and_columns_match_electron() {
        assert_eq!(account_key_names(r#"{"locale":"en"}"#), Some(vec![]));
        assert_eq!(
            account_key_names(r#"{"lastKnownAccountUuid":"x"}"#),
            Some(vec!["lastKnownAccountUuid".to_string()])
        );
        for bad in ["", r#"{"locale":"#, "[]", "null", "42"] {
            assert_eq!(account_key_names(bad), None, "bad json: {bad}");
        }

        assert_eq!(
            card_state(CookieSignal::Found, Some(&[])),
            CardState::SignedIn
        );
        assert_eq!(card_state(CookieSignal::Found, None), CardState::SignedIn);
        for sig in [
            CookieSignal::Missing,
            CookieSignal::Expired,
            CookieSignal::Empty,
        ] {
            assert_eq!(card_state(sig, Some(&[])), CardState::SignedOut);
            assert_eq!(
                card_state(sig, Some(&["oauth:tokenCache".to_string()])),
                CardState::Unknown
            );
            assert_eq!(card_state(sig, None), CardState::Unknown);
        }

        assert_eq!(
            claude_version(
                r"C:\Program Files\WindowsApps\Claude_5.1231.0.0_x64__pzs8sxrjxfjjc\app\Claude.exe"
            ),
            Some("5.1231.0.0".to_string())
        );
        assert_eq!(
            claude_version(r"C:\Users\u\AppData\Local\AnthropicClaude\claude.exe"),
            None
        );

        // read_cookie_columns
        let profile = TestDir::new("cols");
        let file = profile.path().join("Network").join("Cookies");
        create_cookie_db(&file, &[]);
        let cols = read_cookie_columns(profile.path(), None).expect("columns");
        for expected in [
            "name",
            "host_key",
            "expires_utc",
            "value",
            "encrypted_value",
        ] {
            assert!(cols.iter().any(|c| c == expected), "missing {expected}");
        }
    }

    #[test]
    fn stored_claude_fixtures_parse_account_keys_and_cookie_columns() {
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
            let parse_keys = |file_name: &str| {
                let raw = fs::read_to_string(dir.join(file_name)).expect("read keys fixture");
                let v: Value = serde_json::from_str(&raw).expect("parse keys fixture");
                let mut map = serde_json::Map::new();
                for k in v["keys"].as_array().expect("keys array") {
                    map.insert(k.as_str().unwrap().to_string(), Value::from(1));
                }
                account_key_names(&Value::Object(map).to_string())
            };
            let signed_keys = parse_keys("config-key-names.json").expect("valid json");
            assert!(
                !signed_keys.is_empty(),
                "signed-in fixture has account keys"
            );
            let new_keys = parse_keys("config-key-names-new-profile.json").expect("valid json");
            assert!(
                new_keys.is_empty(),
                "new-profile fixture has no account keys"
            );
            assert_eq!(
                card_state(CookieSignal::Missing, Some(&new_keys)),
                CardState::SignedOut
            );
        }
    }

    #[test]
    fn new_account_key_and_cookie_db_stats_detect_changes_without_opening_cookies() {
        let baseline = vec!["lastKnownAccountUuid".to_string()];
        assert_eq!(
            new_account_key(&baseline, r#"{"locale":"en","lastKnownAccountUuid":null}"#),
            None
        );
        assert_eq!(
            new_account_key(
                &baseline,
                r#"{"locale":"en","lastKnownAccountUuid":"x","oauth:tokenCacheV2":"secret"}"#
            ),
            Some("oauth:tokenCacheV2".to_string())
        );
        assert_eq!(
            new_account_key(&[], r#"{"locale":"en","lastKnownAccountUuid":"x"}"#),
            Some("lastKnownAccountUuid".to_string())
        );
        assert_eq!(new_account_key(&[], "not json"), None);

        let profile = TestDir::new("cookie-stats");
        assert_eq!(cookie_db_stats(profile.path()), "-|-|-");
        let net = profile.path().join("Network");
        fs::create_dir_all(&net).unwrap();
        fs::write(net.join("Cookies"), "startup").unwrap();
        let before = cookie_db_stats(profile.path());
        assert_ne!(before, "-|-|-");
        fs::write(net.join("Cookies-wal"), "more bytes").unwrap();
        let after = cookie_db_stats(profile.path());
        assert_ne!(after, before);
    }
}
