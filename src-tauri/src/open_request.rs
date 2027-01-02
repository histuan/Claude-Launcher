// `--open <card id>` (1.4.0): what the desktop shortcuts and the taskbar list run. The account opens as if its card had
// been clicked, without the launcher window. The window shows only when there is something to say.
use std::collections::VecDeque;
use std::sync::Mutex;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::api::ActionError;
use crate::{accounts, window};

/// An account for the page to open, or one that did not open and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OpenRequest {
    pub id: String,
    pub error: Option<ActionError>,
}

#[derive(Default)]
struct Requests {
    waiting: VecDeque<OpenRequest>,
    /// A thread is opening accounts with no window on screen.
    working: bool,
}

#[derive(Default)]
pub struct OpenRequests(Mutex<Requests>);

impl OpenRequests {
    fn with<T>(&self, run: impl FnOnce(&mut Requests) -> T) -> T {
        run(&mut self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// True when the caller has to start the thread.
    fn add(&self, id: String) -> bool {
        self.with(|r| {
            r.waiting.push_back(OpenRequest { id, error: None });
            !std::mem::replace(&mut r.working, true)
        })
    }

    fn next(&self) -> Option<OpenRequest> {
        self.with(|r| {
            let next = r.waiting.pop_front();
            r.working = next.is_some();
            next
        })
    }

    /// Leaves it, first in line, for the window.
    fn give_back(&self, request: OpenRequest) {
        self.with(|r| {
            r.waiting.push_front(request);
            r.working = false;
        });
    }
}

/// The id after `--open`. Anything else on the command line is ignored.
pub fn from_args(args: impl IntoIterator<Item = String>) -> Option<String> {
    let mut args = args.into_iter().skip_while(|a| a != "--open").skip(1);
    args.next().filter(|id| !id.trim().is_empty())
}

fn has_window(app: &AppHandle) -> bool {
    app.get_webview_window("main").is_some()
}

/// A launcher that starts with `--open`, or that gets one while it has no window.
pub fn open_without_window(app: &AppHandle, id: String) {
    if app.state::<OpenRequests>().add(id) {
        let app = app.clone();
        std::thread::spawn(move || work(&app));
    }
}

fn work(app: &AppHandle) {
    let requests = app.state::<OpenRequests>();
    while let Some(mut request) = requests.next() {
        if !has_window(app) {
            request.error = accounts::open_and_stay(app, &request.id);
            if request.error.is_none() {
                continue;
            }
            show_window(app);
        }
        requests.give_back(request);
        let _ = app.emit("launcher:open-request", ());
        return;
    }
    // shortcut: a shortcut clicked in the few ms it takes to quit is lost; a click opens it again.
    if !has_window(app) {
        app.exit(0);
    }
}

fn show_window(app: &AppHandle) {
    if let Err(err) = window::create_main_window(app) {
        window::show_startup_error_box(&err.to_string());
        app.exit(1);
    }
}

/// Another launcher started and handed over its command line.
pub fn second_launch(app: &AppHandle, args: Vec<String>) {
    let id = from_args(args);
    if has_window(app) {
        window::reveal_existing_window(app);
        if let Some(id) = id {
            app.state::<OpenRequests>()
                .with(|r| r.waiting.push_back(OpenRequest { id, error: None }));
            let _ = app.emit("launcher:open-request", ());
        }
    } else if let Some(id) = id {
        open_without_window(app, id);
    } else {
        // Not on this thread: WebView2 would wait for it forever.
        let app = app.clone();
        std::thread::spawn(move || show_window(&app));
    }
}

/// The page asks when it is ready and every time it is told there is one.
#[tauri::command]
pub fn take_open_request(requests: State<'_, OpenRequests>) -> Option<OpenRequest> {
    requests.with(|r| r.waiting.pop_front())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Option<String> {
        from_args(args.iter().map(|a| a.to_string()))
    }

    #[test]
    fn only_the_id_after_open_counts() {
        assert_eq!(
            parse(&["app.exe", "--open", "work"]).as_deref(),
            Some("work")
        );
        assert_eq!(
            parse(&["app.exe", "--updated", "--open", "work", "x"]).as_deref(),
            Some("work")
        );
        for none in [
            &["app.exe"][..],
            &["app.exe", "--open"],
            &["app.exe", "--open", " "],
            &["app.exe", "work"],
        ] {
            assert_eq!(parse(none), None);
        }
    }

    #[test]
    fn one_thread_opens_them_in_order_and_a_failure_stays_for_the_window() {
        let requests = OpenRequests::default();
        assert!(requests.add("work".into()));
        assert!(!requests.add("home".into()), "already working");
        let mut first = requests.next().unwrap();
        assert_eq!(first.id, "work");
        first.error = Some(ActionError::NoWindow);
        requests.give_back(first.clone());
        assert!(!requests.with(|r| r.working));
        assert_eq!(requests.with(|r| r.waiting.pop_front()), Some(first));
        assert_eq!(requests.next().unwrap().id, "home");
        assert!(requests.next().is_none());
        assert!(
            requests.add("work".into()),
            "a new thread after the last one ended"
        );
    }
}
