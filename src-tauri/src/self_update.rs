// Self-update (port of src/main/selfUpdate.ts): one check per start, and the person decides (Later / Install). The last
// newer version found is remembered, so the next start shows it at once and the check confirms or clears it. Never
// checks or installs while a sign-in or the memory assistant runs. Logs only versions, sizes and timings.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use serde::Serialize;

use crate::api::ActionError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "phase", rename_all = "camelCase")]
pub enum UpdateStatus {
    None,
    Available { version: String },
    Downloading { version: String, percent: u8 },
    Installing { version: String },
    Failed { version: String },
}

/// The step failed. The reason is not kept: it can carry addresses and folders.
pub struct Failed;

pub trait UpdateSystem: Send + Sync {
    /// The version of the latest release when it is newer.
    fn check(&self) -> Result<Option<String>, Failed>;
    /// Downloads and verifies the version found. Gives its size in bytes.
    fn download(&self, progress: &mut dyn FnMut(u8)) -> Result<usize, Failed>;
    /// Starts the installer and ends the launcher. Returns only when it could not.
    fn install(&self);
    /// Time to read "Installing…" before the window closes.
    fn pause_before_install(&self);
    /// A sign-in or the memory assistant is in progress.
    fn busy(&self) -> bool;
    /// Busy, or a sign-in that did not finish still has something to put back.
    fn install_blocked(&self) -> bool;
    /// Pause between two busy checks.
    fn wait(&self);
    fn remember(&self, version: Option<&str>) -> Result<(), String>;
    fn send(&self, status: &UpdateStatus);
    fn log(&self, line: String);
}

fn parts(version: &str) -> Option<[u64; 3]> {
    let version = version.trim();
    let mut numbers = version.strip_prefix('v').unwrap_or(version).split('.');
    let mut next = || {
        numbers
            .next()
            .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|n| n.parse().ok())
    };
    let parsed = [next()?, next()?, next()?];
    numbers.next().is_none().then_some(parsed)
}

/// True only when both are plain x.y.z versions and `candidate` is newer (src/core/version.ts).
pub fn is_newer_version(candidate: &str, current: &str) -> bool {
    matches!((parts(candidate), parts(current)), (Some(a), Some(b)) if a > b)
}

#[derive(Default)]
struct Offer {
    /// Shown in the dialog and the corner link.
    version: Option<String>,
    /// This start's check found it. A remembered version is not confirmed until then.
    confirmed: bool,
    /// What the config remembers.
    known: Option<String>,
}

pub struct SelfUpdate<S> {
    pub sys: S,
    current: String,
    offer: Mutex<Offer>,
    running: AtomicBool,
    /// Later was chosen: a page drawn again does not ask again.
    deferred: AtomicBool,
    /// Held while a check runs.
    checking: Mutex<()>,
}

/// Downloading or installing, until dropped.
struct Running<'a>(&'a AtomicBool);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl<S: UpdateSystem> SelfUpdate<S> {
    pub fn new(sys: S, current: String, known: Option<String>) -> Self {
        Self {
            sys,
            current,
            offer: Mutex::new(Offer {
                known,
                ..Offer::default()
            }),
            running: AtomicBool::new(false),
            deferred: AtomicBool::new(false),
            checking: Mutex::new(()),
        }
    }

    /// Downloading or installing: sign-ins and the memory assistant must wait.
    pub fn is_active(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    fn offer(&self) -> MutexGuard<'_, Offer> {
        self.offer.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn check_lock(&self) -> MutexGuard<'_, ()> {
        self.checking.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The version on offer, if any.
    pub fn offered(&self) -> Option<String> {
        self.offer().version.clone()
    }

    /// Once per start: a remembered newer version is offered at once, then the check.
    pub fn start(&self) {
        let _checking = self.check_lock();
        let known = {
            let mut offer = self.offer();
            offer.version = offer
                .known
                .clone()
                .filter(|v| is_newer_version(v, &self.current));
            offer.version.clone()
        };
        if let Some(version) = known {
            self.sys.log(format!(
                "update: {version} known from an earlier check, shown at once"
            ));
            self.sys.send(&UpdateStatus::Available { version });
        }
        self.run_check();
    }

    fn run_check(&self) {
        while self.sys.busy() {
            self.sys.wait();
        }
        let t0 = Instant::now();
        let Ok(found) = self.sys.check() else {
            self.sys.log(format!(
                "update: check failed ({} ms)",
                t0.elapsed().as_millis()
            ));
            return;
        };
        let found = found.filter(|v| is_newer_version(v, &self.current));
        let (ms, current) = (t0.elapsed().as_millis(), &self.current);
        self.sys.log(match &found {
            Some(v) => format!("update: check: {v} available, current {current} ({ms} ms)"),
            None => format!("update: check: none newer than {current} ({ms} ms)"),
        });
        let changed = {
            let mut offer = self.offer();
            offer.confirmed = found.is_some();
            let changed = offer.version != found;
            offer.version.clone_from(&found);
            changed
        };
        if changed {
            self.sys.send(&match &found {
                Some(version) => UpdateStatus::Available {
                    version: version.clone(),
                },
                None => UpdateStatus::None,
            });
        }
        self.save(found);
    }

    fn save(&self, version: Option<String>) {
        let mut offer = self.offer();
        if offer.known == version {
            return;
        }
        if self.sys.remember(version.as_deref()).is_err() {
            self.sys
                .log("update: could not save the known version".to_string());
            return;
        }
        offer.known = version;
    }

    /// Later: the corner link keeps the offer.
    pub fn later(&self) {
        self.deferred.store(true, Ordering::SeqCst);
        if let Some(version) = self.offered().filter(|_| !self.is_active()) {
            self.sys.log(format!("update: {version} later"));
        }
    }

    pub fn is_deferred(&self) -> bool {
        self.deferred.load(Ordering::SeqCst)
    }

    /// The corner link ("Update to X").
    pub fn reopen(&self) -> Option<ActionError> {
        if self.sys.install_blocked() {
            return Some(ActionError::Pending);
        }
        if let Some(version) = self.offered().filter(|_| !self.is_active()) {
            self.sys
                .log(format!("update: {version} reopened from the link"));
        }
        None
    }

    /// Downloads with progress, then installs without questions and opens the new version. `Pending` while busy, and
    /// nothing downloads. After any failure the launcher goes on as it was.
    pub fn install(&self) -> Result<Option<ActionError>, String> {
        let Some(version) = self.offered() else {
            return Err("No update on offer".to_string());
        };
        if self.running.swap(true, Ordering::SeqCst) {
            return Ok(None);
        }
        let _running = Running(&self.running);
        // After `running` is set: a sign-in starting now sees it, or is seen here.
        if self.sys.install_blocked() {
            return Ok(Some(ActionError::Pending));
        }
        if !self.confirmed(&version) {
            let _checking = self.check_lock();
            let offer = self.offer();
            // The check it waited for may have taken this version off.
            let unsure = !offer.confirmed && offer.version.as_ref() == Some(&version);
            drop(offer);
            if unsure {
                self.run_check();
            }
        }
        if !self.confirmed(&version) {
            // Gone, or a newer one: that notice was already sent. Otherwise the check failed.
            if self.offered().as_ref() == Some(&version) {
                self.sys.log(format!(
                    "update: {version} could not be confirmed (check failed)"
                ));
                self.sys.send(&UpdateStatus::Failed { version });
            }
            return Ok(None);
        }
        let t0 = Instant::now();
        let mut sent = None;
        let mut progress = |percent: u8| {
            let percent = percent.min(100);
            if sent != Some(percent) {
                sent = Some(percent);
                self.sys.send(&UpdateStatus::Downloading {
                    version: version.clone(),
                    percent,
                });
            }
        };
        progress(0);
        let downloaded = self.sys.download(&mut progress);
        let ms = t0.elapsed().as_millis();
        let Ok(bytes) = downloaded else {
            self.sys
                .log(format!("update: download {version} failed ({ms} ms)"));
            self.sys.send(&UpdateStatus::Failed { version });
            return Ok(None);
        };
        self.sys.log(format!(
            "update: download {version}: {bytes} bytes, {ms} ms; installing"
        ));
        self.sys.send(&UpdateStatus::Installing {
            version: version.clone(),
        });
        self.sys.pause_before_install();
        // The installer ends the launcher: never in the middle of a sign-in, however it got here.
        if self.sys.install_blocked() {
            self.sys.log(format!(
                "update: {version} not installed, a sign-in or the memory import started"
            ));
        } else {
            self.sys.install();
            self.sys
                .log(format!("update: the installer of {version} did not start"));
        }
        self.sys.send(&UpdateStatus::Failed { version });
        Ok(None)
    }

    fn confirmed(&self, version: &str) -> bool {
        let offer = self.offer();
        offer.confirmed && offer.version.as_deref() == Some(version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[derive(Default)]
    struct Fake {
        /// One answer per check; the last one repeats. None = the check fails.
        found: Mutex<VecDeque<Option<Option<&'static str>>>>,
        download_fails: Mutex<VecDeque<bool>>,
        busy: Mutex<VecDeque<bool>>,
        /// The disk still has something of a sign-in, with nothing in progress.
        leftover: AtomicBool,
        calls: Mutex<Vec<String>>,
        sent: Mutex<Vec<UpdateStatus>>,
        logs: Mutex<Vec<String>>,
    }

    impl Fake {
        fn call(&self, name: impl Into<String>) {
            self.calls.lock().unwrap().push(name.into());
        }
    }

    impl UpdateSystem for Fake {
        fn check(&self) -> Result<Option<String>, Failed> {
            self.call("check");
            let mut found = self.found.lock().unwrap();
            let answer = if found.len() > 1 {
                found.pop_front()
            } else {
                found.front().copied()
            };
            answer.unwrap().map(|v| v.map(str::to_string)).ok_or(Failed)
        }
        fn download(&self, progress: &mut dyn FnMut(u8)) -> Result<usize, Failed> {
            self.call("download");
            for percent in [10, 10, 55] {
                progress(percent);
            }
            if self
                .download_fails
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(false)
            {
                return Err(Failed);
            }
            progress(100);
            Ok(4_200_000)
        }
        fn install(&self) {
            self.call("install");
        }
        fn pause_before_install(&self) {
            self.call("pause");
        }
        fn busy(&self) -> bool {
            self.busy.lock().unwrap().pop_front().unwrap_or(false)
        }
        fn install_blocked(&self) -> bool {
            self.busy() || self.leftover.load(Ordering::SeqCst)
        }
        fn wait(&self) {
            self.call("wait");
        }
        fn remember(&self, version: Option<&str>) -> Result<(), String> {
            self.call(format!("remember {version:?}"));
            Ok(())
        }
        fn send(&self, status: &UpdateStatus) {
            self.sent.lock().unwrap().push(status.clone());
        }
        fn log(&self, line: String) {
            self.logs.lock().unwrap().push(line);
        }
    }

    fn updates(found: &[Option<Option<&'static str>>], known: Option<&str>) -> SelfUpdate<Fake> {
        let sys = Fake {
            found: Mutex::new(found.iter().copied().collect()),
            ..Fake::default()
        };
        SelfUpdate::new(sys, "1.1.0".to_string(), known.map(str::to_string))
    }

    fn calls(u: &SelfUpdate<Fake>) -> Vec<String> {
        u.sys.calls.lock().unwrap().clone()
    }

    fn sent(u: &SelfUpdate<Fake>) -> Vec<UpdateStatus> {
        u.sys.sent.lock().unwrap().clone()
    }

    fn logs(u: &SelfUpdate<Fake>) -> String {
        u.sys.logs.lock().unwrap().join("\n")
    }

    fn available(version: &str) -> UpdateStatus {
        UpdateStatus::Available {
            version: version.to_string(),
        }
    }

    fn failed(version: &str) -> UpdateStatus {
        UpdateStatus::Failed {
            version: version.to_string(),
        }
    }

    fn downloading(percent: u8) -> UpdateStatus {
        UpdateStatus::Downloading {
            version: "1.1.1".to_string(),
            percent,
        }
    }

    #[test]
    fn versions_are_compared_by_number_and_only_when_plain() {
        assert!(is_newer_version("1.10.0", "1.9.9"));
        assert!(is_newer_version("v2.0.0", "1.9.9"));
        for not_newer in [
            "1.1.0",
            "1.0.9",
            "1.2",
            "1.2.0.1",
            "1.2.0-beta",
            "1.+2.0",
            "",
            "1..2",
        ] {
            assert!(!is_newer_version(not_newer, "1.1.0"), "{not_newer}");
        }
    }

    #[test]
    fn statuses_have_the_shape_the_page_reads() {
        let json = |s: &UpdateStatus| serde_json::to_string(s).unwrap();
        assert_eq!(json(&UpdateStatus::None), r#"{"phase":"none"}"#);
        assert_eq!(
            json(&downloading(7)),
            r#"{"phase":"downloading","version":"1.1.1","percent":7}"#
        );
        assert_eq!(
            json(&available("1.1.1")),
            r#"{"phase":"available","version":"1.1.1"}"#
        );
    }

    #[test]
    fn nothing_newer_or_a_failed_check_shows_nothing() {
        let none = updates(&[Some(None)], None);
        none.start();
        assert!(sent(&none).is_empty());
        assert!(logs(&none).contains("none newer than 1.1.0"));

        // An older or odd version in the feed is not an update either.
        let older = updates(&[Some(Some("1.0.9"))], None);
        older.start();
        assert!(sent(&older).is_empty());

        let offline = updates(&[None], None);
        offline.start();
        assert!(sent(&offline).is_empty());
        assert!(logs(&offline).contains("check failed"));
        assert_eq!(calls(&offline), ["check"]);
        assert!(offline.install().is_err());
    }

    #[test]
    fn a_found_version_is_offered_and_remembered_and_nothing_downloads() {
        let u = updates(&[Some(Some("1.1.1"))], None);
        u.start();
        assert!(!u.is_deferred());
        u.later();
        assert!(u.is_deferred());
        assert_eq!(sent(&u), [available("1.1.1")]);
        assert_eq!(calls(&u), ["check", r#"remember Some("1.1.1")"#]);
        assert!(logs(&u).ends_with("update: 1.1.1 later"));
        assert_eq!(u.reopen(), None);
    }

    #[test]
    fn a_remembered_version_is_shown_at_once_and_then_confirmed_replaced_or_cleared() {
        let same = updates(&[Some(Some("1.1.1"))], Some("1.1.1"));
        same.sys.busy.lock().unwrap().extend([true, true]);
        same.start();
        assert_eq!(sent(&same), [available("1.1.1")]);
        assert_eq!(calls(&same), ["wait", "wait", "check"]);

        let newer = updates(&[Some(Some("1.1.2"))], Some("1.1.1"));
        newer.start();
        assert_eq!(sent(&newer), [available("1.1.1"), available("1.1.2")]);

        let gone = updates(&[Some(None)], Some("1.1.1"));
        gone.start();
        assert_eq!(sent(&gone), [available("1.1.1"), UpdateStatus::None]);
        assert_eq!(calls(&gone), ["check", "remember None"]);
        assert!(gone.install().is_err());

        // Already installed since: dropped without being shown.
        let installed = updates(&[Some(None)], Some("1.1.0"));
        installed.start();
        assert!(sent(&installed).is_empty());
        assert_eq!(calls(&installed), ["check", "remember None"]);
    }

    #[test]
    fn install_sends_whole_percents_then_pauses_and_installs() {
        let u = updates(&[Some(Some("1.1.1"))], Some("1.1.1"));
        u.start();
        assert_eq!(u.install(), Ok(None));
        let installing = UpdateStatus::Installing {
            version: "1.1.1".to_string(),
        };
        assert_eq!(
            sent(&u)[1..6],
            [
                downloading(0),
                downloading(10),
                downloading(55),
                downloading(100),
                installing
            ]
        );
        assert_eq!(calls(&u), ["check", "download", "pause", "install"]);
        // The fake installer did not start, so the launcher is still here: it says so and is free again.
        assert_eq!(sent(&u).last(), Some(&failed("1.1.1")));
        assert!(!u.is_active());
    }

    #[test]
    fn a_failed_download_installs_nothing_and_can_be_tried_again() {
        let u = updates(&[Some(Some("1.1.1"))], Some("1.1.1"));
        u.sys.download_fails.lock().unwrap().push_back(true);
        u.start();
        assert_eq!(u.install(), Ok(None));
        assert_eq!(calls(&u), ["check", "download"]);
        assert_eq!(sent(&u).last(), Some(&failed("1.1.1")));
        assert!(!u.is_active());
        assert_eq!(u.install(), Ok(None));
        assert_eq!(calls(&u)[2..], ["download", "pause", "install"]);
    }

    #[test]
    fn install_is_refused_while_busy_or_with_a_sign_in_to_put_back() {
        let u = updates(&[Some(Some("1.1.1"))], Some("1.1.1"));
        u.start();
        u.sys.busy.lock().unwrap().push_back(true);
        assert_eq!(u.install(), Ok(Some(ActionError::Pending)));
        u.sys.leftover.store(true, Ordering::SeqCst);
        assert_eq!(u.install(), Ok(Some(ActionError::Pending)));
        assert_eq!(u.reopen(), Some(ActionError::Pending));
        assert_eq!(calls(&u), ["check"]);
        assert!(!u.is_active());
    }

    #[test]
    fn a_sign_in_that_started_during_the_download_is_never_cut_by_the_installer() {
        let u = updates(&[Some(Some("1.1.1"))], Some("1.1.1"));
        u.start();
        u.sys.busy.lock().unwrap().extend([false, true]);
        assert_eq!(u.install(), Ok(None));
        assert_eq!(calls(&u), ["check", "download", "pause"]);
        assert_eq!(sent(&u).last(), Some(&failed("1.1.1")));
    }

    #[test]
    fn a_remembered_version_is_checked_again_before_it_downloads() {
        let offline = updates(&[None], Some("1.1.1"));
        offline.start();
        assert_eq!(offline.install(), Ok(None));
        assert_eq!(calls(&offline), ["check", "check"]);
        assert_eq!(sent(&offline), [available("1.1.1"), failed("1.1.1")]);

        let back_online = updates(&[None, Some(Some("1.1.1"))], Some("1.1.1"));
        back_online.start();
        assert_eq!(back_online.install(), Ok(None));
        assert_eq!(
            calls(&back_online),
            ["check", "check", "download", "pause", "install"]
        );

        // A newer one appeared meanwhile: the dialog changes to it, and nothing downloads without another click.
        let newer = updates(&[None, Some(Some("1.1.2"))], Some("1.1.1"));
        newer.start();
        assert_eq!(newer.install(), Ok(None));
        assert_eq!(sent(&newer), [available("1.1.1"), available("1.1.2")]);
        assert!(!calls(&newer).contains(&"download".to_string()));
    }

    #[test]
    fn a_version_taken_off_while_install_waits_for_the_first_check_is_not_checked_again() {
        let u = updates(&[Some(Some("1.1.1"))], Some("1.1.1"));
        u.offer().version = Some("1.1.1".to_string());
        std::thread::scope(|s| {
            let first_check = u.check_lock();
            let install = s.spawn(|| u.install());
            while !u.is_active() {
                std::thread::yield_now();
            }
            u.offer().version = None;
            drop(first_check);
            assert_eq!(install.join().unwrap(), Ok(None));
        });
        assert!(calls(&u).is_empty());
        assert!(sent(&u).is_empty());
    }

    #[test]
    fn a_second_install_during_the_first_does_nothing() {
        let u = updates(&[Some(Some("1.1.1"))], Some("1.1.1"));
        u.start();
        u.running.store(true, Ordering::SeqCst);
        assert_eq!(u.install(), Ok(None));
        assert_eq!(calls(&u), ["check"]);
        assert!(u.is_active());
    }
}
