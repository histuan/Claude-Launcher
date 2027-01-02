// `--open <card id>` (1.4.0): what the desktop shortcuts and the taskbar list run. The account opens as if its card had
// been clicked, without the launcher window. The window shows only when there is something to say.
use std::collections::VecDeque;
use std::sync::Mutex;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::api::ActionError;
use crate::sign_in::{self, Notice};
use crate::{accounts, window};

/// An account for the page to open, or one that did not open and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OpenRequest {
    pub id: String,
    pub error: Option<ActionError>,
}

/// Only one of them may create the window, open accounts or quit at a time.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// The config is not loaded yet, and a startup message may be waiting for the person.
    #[default]
    Starting,
    /// A thread is opening accounts with no window on screen.
    Quiet,
    /// The window exists or is being created: the page takes the accounts.
    Window,
    /// The account opened and the launcher is about to close with its window. What is asked for now cancels that.
    Closing,
    /// Nothing left to do with no window on screen.
    Quitting,
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Open(OpenRequest),
    ShowWindow,
    Quit,
}

#[derive(Default)]
struct Requests {
    waiting: VecDeque<OpenRequest>,
    window_wanted: bool,
    stage: Stage,
}

impl Requests {
    fn add(&mut self, id: Option<String>) {
        match id {
            Some(id) => self.waiting.push_back(OpenRequest { id, error: None }),
            None => self.window_wanted = true,
        }
    }

    /// The config is loaded. `id` came on this launcher's own command line, before anything asked for meanwhile.
    fn start(&mut self, id: Option<String>) -> Stage {
        match id {
            Some(id) => self.waiting.push_front(OpenRequest { id, error: None }),
            None => self.window_wanted = true,
        }
        self.stage = if self.window_wanted {
            Stage::Window
        } else {
            Stage::Quiet
        };
        self.stage
    }

    fn next(&mut self) -> Step {
        if self.window_wanted {
            self.stage = Stage::Window;
            return Step::ShowWindow;
        }
        match self.waiting.pop_front() {
            Some(request) => Step::Open(request),
            None => {
                self.stage = Stage::Quitting;
                Step::Quit
            }
        }
    }

    /// It did not open, or the person must be asked: the window comes first, before anything else.
    fn for_the_window(&mut self, request: OpenRequest) {
        self.waiting.push_front(request);
        self.window_wanted = true;
    }

    /// True when the launcher may close with its window: the page has nothing left to open.
    fn close(&mut self) -> bool {
        if !self.waiting.is_empty() {
            return false;
        }
        self.window_wanted = false;
        self.stage = Stage::Closing;
        true
    }

    /// Asked for in the moment it takes to close, with the window already gone.
    fn closing_with_work(&self) -> bool {
        self.stage == Stage::Closing && (self.window_wanted || !self.waiting.is_empty())
    }

    /// Asked for in the moment it takes to quit: who goes on, a thread with no window (`Quiet`) or the page.
    fn resume(&mut self) -> Option<Stage> {
        if !self.window_wanted && self.waiting.is_empty() {
            return None;
        }
        self.stage = match self.stage {
            Stage::Quitting => Stage::Quiet,
            Stage::Closing => Stage::Window,
            _ => return None,
        };
        Some(self.stage)
    }
}

#[derive(Default)]
pub struct OpenRequests(Mutex<Requests>);

impl OpenRequests {
    fn with<T>(&self, run: impl FnOnce(&mut Requests) -> T) -> T {
        run(&mut self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// The id after `--open`. Anything else on the command line is ignored.
pub fn from_args(args: impl IntoIterator<Item = String>) -> Option<String> {
    let mut args = args.into_iter().skip_while(|a| a != "--open").skip(1);
    args.next().filter(|id| !id.trim().is_empty())
}

/// Opens with the window even when it was started to open an account without it.
pub fn want_window(app: &AppHandle) {
    app.state::<OpenRequests>().with(|r| r.add(None));
}

/// The last step of starting: the window, or the account with no window. `notice` is what the person must read first.
pub fn start(app: &AppHandle, id: Option<String>, notice: Option<Notice>) -> tauri::Result<()> {
    if app.state::<OpenRequests>().with(|r| r.start(id)) == Stage::Window {
        if let Some(notice) = notice {
            window::show_warning_box_async(notice.title, notice.body);
        }
        window::create_main_window(app)?;
        return Ok(());
    }
    let app = app.clone();
    std::thread::spawn(move || {
        // Waited for: the launcher quits by itself, and the message would go with it.
        if let Some(notice) = notice {
            window::show_warning_box(notice.title, &notice.body);
        }
        window::show_corrupt_notice_now(&app);
        work(&app);
    });
    Ok(())
}

fn work(app: &AppHandle) {
    let requests = app.state::<OpenRequests>();
    loop {
        match requests.with(Requests::next) {
            // The window asks, like a click on the card.
            Step::Open(request) if accounts::asks_first(app, &request.id) => {
                requests.with(|r| r.for_the_window(request));
            }
            Step::Open(mut request) => {
                request.error = accounts::open_and_stay(app, &request.id, None);
                if request.error.is_some() {
                    requests.with(|r| r.for_the_window(request));
                }
            }
            Step::ShowWindow => {
                if let Err(err) = window::create_main_window(app) {
                    window::show_startup_error_box(&err.to_string());
                    app.exit(1);
                }
                return;
            }
            Step::Quit => {
                app.exit(0);
                return;
            }
        }
    }
}

/// The event loop is about to end. True = not yet: another shortcut was clicked in the meantime.
pub fn keep_running(app: &AppHandle) -> bool {
    match app.state::<OpenRequests>().with(Requests::resume) {
        None => false,
        Some(Stage::Window) => {
            sign_in::stay_open(app);
            app.state::<accounts::AccountsState>().allow_actions();
            if app.get_webview_window("main").is_some() {
                show_page(app);
            } else {
                // The person closed it meanwhile: there is no page to open the accounts.
                app.state::<OpenRequests>().with(|r| r.stage = Stage::Quiet);
                work_apart(app);
            }
            true
        }
        Some(_) => {
            sign_in::stay_open(app);
            work_apart(app);
            true
        }
    }
}

/// Not on the thread of the event loop: WebView2 would wait for it forever.
fn work_apart(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || work(&app));
}

/// The person closed the window while the launcher was about to quit with something still to open. True = not yet: that
/// quit comes in a moment, and `keep_running` decides then.
pub fn quits_soon_with_work(app: &AppHandle) -> bool {
    app.state::<OpenRequests>().with(|r| r.closing_with_work())
}

/// False while the page still has accounts to open: the launcher does not close after the first one. After a true,
/// `keep_running` decides about what comes until it really closes.
pub fn may_close(app: &AppHandle) -> bool {
    app.state::<OpenRequests>().with(Requests::close)
}

/// The page asks for what is waiting when it is told.
fn show_page(app: &AppHandle) {
    window::reveal_existing_window(app);
    let _ = app.emit("launcher:open-request", ());
}

/// Another launcher started and handed over its command line.
pub fn second_launch(app: &AppHandle, args: Vec<String>) {
    let id = from_args(args);
    let stage = app.state::<OpenRequests>().with(|r| {
        r.add(id);
        r.stage
    });
    if stage == Stage::Window {
        show_page(app);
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

    fn request(id: &str) -> OpenRequest {
        OpenRequest {
            id: id.to_string(),
            error: None,
        }
    }

    #[test]
    fn accounts_open_in_order_and_then_it_quits() {
        let mut r = Requests::default();
        r.add(Some("home".into())); // during a startup message
        assert_eq!(r.stage, Stage::Starting, "nothing runs before the config");
        assert_eq!(r.start(Some("work".into())), Stage::Quiet);
        assert_eq!(r.next(), Step::Open(request("work")));
        assert_eq!(r.next(), Step::Open(request("home")));
        assert_eq!(r.next(), Step::Quit);
        assert_eq!(r.resume(), None, "nothing came meanwhile");
        r.add(Some("work".into()));
        assert_eq!(
            r.resume(),
            Some(Stage::Quiet),
            "a shortcut clicked while it quits still opens"
        );
        assert_eq!(r.resume(), None, "only one thread");
        assert_eq!(r.next(), Step::Open(request("work")));
    }

    #[test]
    fn a_failure_goes_first_to_the_window_and_the_others_wait_there() {
        let mut r = Requests::default();
        r.start(Some("work".into()));
        r.add(Some("home".into()));
        let Step::Open(mut first) = r.next() else {
            panic!("nothing to open")
        };
        first.error = Some(ActionError::NoWindow);
        r.for_the_window(first.clone());
        assert_eq!(r.next(), Step::ShowWindow);
        assert_eq!(r.stage, Stage::Window);
        assert_eq!(r.waiting, [first, request("home")]);
    }

    #[test]
    fn a_plain_second_launch_gets_exactly_one_window() {
        let mut r = Requests::default();
        r.add(None); // during a startup message
        assert_eq!(r.start(Some("work".into())), Stage::Window);
        assert_eq!(r.waiting, [request("work")], "the page opens it");

        let mut r = Requests::default();
        r.start(Some("work".into()));
        assert_eq!(r.next(), Step::Open(request("work")));
        r.add(None);
        r.add(None);
        assert_eq!(r.next(), Step::ShowWindow);
        assert_eq!(r.stage, Stage::Window);
        assert_eq!(r.resume(), None);
    }

    #[test]
    fn what_comes_while_the_window_closes_keeps_it_open() {
        let mut r = Requests::default();
        r.start(None);
        r.add(Some("work".into()));
        assert!(!r.close(), "the page still has one to open");
        assert_eq!(r.stage, Stage::Window);
        assert!(
            !r.closing_with_work(),
            "closing the window by hand closes the launcher"
        );
        r.waiting.clear();

        assert!(r.close());
        assert_eq!(r.resume(), None, "nothing came: it closes");
        assert!(!r.closing_with_work());

        r.add(Some("home".into()));
        assert!(r.closing_with_work(), "also with the window closed by hand");
        assert_eq!(r.resume(), Some(Stage::Window));
        assert_eq!(r.waiting, [request("home")], "the page takes it");
        r.waiting.clear();

        assert!(r.close());
        r.add(None);
        assert_eq!(r.resume(), Some(Stage::Window), "opened again by hand");
    }
}
