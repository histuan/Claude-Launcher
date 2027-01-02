// Ordered, non-blocking writer for sign-in-timings.log (ISO-8601 UTC, two spaces, message).
// Restarts the file past 64 KB. Never blocks callers; write errors only warn on stderr.
// Leaf module: may be used by any feature, must never depend on any feature module.
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const MAX_LOG_BYTES: u64 = 64 * 1024;
const FLUSH_TIMEOUT: Duration = Duration::from_secs(2);

enum LogMsg {
    Line(String),
    Flush(mpsc::Sender<()>),
}

/// Converts days since 1970-01-01 to Gregorian (year, month, day).
/// Howard Hinnant's civil-from-days algorithm (public domain).
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32)
}

pub fn format_utc_iso(time: SystemTime) -> String {
    let dur = time.duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO);
    let total_secs = dur.as_secs();
    let millis = dur.subsec_millis();
    let days = (total_secs / 86_400) as i64;
    let rem = total_secs % 86_400;
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

pub fn format_log_line(time: SystemTime, line: &str) -> String {
    let clean = line.replace(['\r', '\n'], " ");
    format!("{}  {clean}\n", format_utc_iso(time))
}

fn write_line_to_disk(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if size > MAX_LOG_BYTES {
        fs::write(path, text.as_bytes())
    } else {
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        file.write_all(text.as_bytes())
    }
}

pub struct TimingsLog {
    path: PathBuf,
    tx: Mutex<mpsc::Sender<LogMsg>>,
}

impl TimingsLog {
    pub fn new(path: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel::<LogMsg>();
        let worker_path = path.clone();
        let _ = thread::Builder::new()
            .name("timings-log".to_string())
            .spawn(move || {
                while let Ok(msg) = rx.recv() {
                    match msg {
                        LogMsg::Line(text) => {
                            if let Err(err) = write_line_to_disk(&worker_path, &text) {
                                eprintln!("Could not write {}: {err}", worker_path.display());
                            }
                        }
                        LogMsg::Flush(ack) => {
                            let _ = ack.send(());
                        }
                    }
                }
            });
        Self {
            path,
            tx: Mutex::new(tx),
        }
    }

    pub fn folder(&self) -> &std::path::Path {
        self.path.parent().unwrap_or(&self.path)
    }

    pub fn write(&self, line: impl AsRef<str>) {
        let formatted = format_log_line(SystemTime::now(), line.as_ref());
        if let Ok(guard) = self.tx.lock() {
            let _ = guard.send(LogMsg::Line(formatted));
        }
    }

    /// Waits briefly for all lines queued so far to hit disk.
    pub fn flush(&self) {
        let (ack_tx, ack_rx) = mpsc::channel();
        let sent = self
            .tx
            .lock()
            .map(|guard| guard.send(LogMsg::Flush(ack_tx)).is_ok())
            .unwrap_or(false);
        if sent {
            let _ = ack_rx.recv_timeout(FLUSH_TIMEOUT);
        }
    }

    /// Flushes queued writes and returns the current log file content (empty string when missing/unreadable).
    pub fn read_text(&self) -> String {
        self.flush();
        fs::read_to_string(&self.path).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(prefix: &str) -> PathBuf {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "launcher-log-{prefix}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn log_does_not_depend_on_other_modules() {
        let code = include_str!("log.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap_or("");
        assert!(
            !code.contains("crate::"),
            "log.rs must not depend on any crate module"
        );
    }

    #[test]
    fn utc_iso_formats_epoch_leap_day_and_current_dates() {
        assert_eq!(format_utc_iso(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        // 2000-02-29T23:59:59.999Z -> 951868799 s + 999 ms
        let leap = UNIX_EPOCH + Duration::new(951_868_799, 999_000_000);
        assert_eq!(format_utc_iso(leap), "2000-02-29T23:59:59.999Z");
        // 2026-12-22T21:20:05.042Z -> 1797974405 s + 42 ms
        let sample = UNIX_EPOCH + Duration::new(1_797_974_405, 42_000_000);
        assert_eq!(format_utc_iso(sample), "2026-12-22T21:20:05.042Z");
    }

    #[test]
    fn writes_lines_in_order_with_iso_prefix_and_two_spaces() {
        let dir = temp_dir("order");
        let file = dir.join("sign-in-timings.log");
        let log = TimingsLog::new(file.clone());

        for i in 1..=20 {
            log.write(format!("step {i}"));
        }
        let text = log.read_text();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 20);
        for (idx, line) in lines.iter().enumerate() {
            let parts: Vec<&str> = line.splitn(2, "  ").collect();
            assert_eq!(parts.len(), 2, "expected ISO + two spaces + text: {line}");
            assert!(
                parts[0].ends_with('Z') && parts[0].len() == 24,
                "bad timestamp: {}",
                parts[0]
            );
            assert_eq!(parts[1], format!("step {}", idx + 1));
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn restarts_log_file_once_size_exceeds_64_kb() {
        let dir = temp_dir("rotate");
        let file = dir.join("sign-in-timings.log");
        fs::write(&file, "x".repeat((MAX_LOG_BYTES as usize) + 10)).expect("seed oversized log");

        let log = TimingsLog::new(file.clone());
        log.write("fresh line after rotation");
        let text = log.read_text();
        assert_eq!(text.lines().count(), 1);
        assert!(text.contains("  fresh line after rotation"));
        assert!(!text.contains("xxxxx"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_failure_never_blocks_or_panics_caller() {
        let dir = temp_dir("fail");
        // Pointing the log path to an existing directory forces every open/write to fail.
        let bad_path = dir.join("is-a-dir");
        fs::create_dir(&bad_path).expect("create blocking dir");

        let log = TimingsLog::new(bad_path);
        log.write("this write fails safely");
        log.flush();
        assert_eq!(log.read_text(), "");

        let _ = fs::remove_dir_all(&dir);
    }
}
