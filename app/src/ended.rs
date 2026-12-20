//! How the app last ended (app.md, "How the app last ended"; t-1177, D-1177-1). A panic hook, an
//! exit hook and a marker kept while the app is in front write to `ended/` beside the settings.
//! The next launch reads what the last one left into one report, and sends it to `yardd` as a
//! new thread once the session is back. The report is deleted only after `yardd` takes it.
//!
//! - `panic`: a panic's message, place, thread and backtrace, from the hook, on any thread.
//! - `exit`: `exit()` was called, or `main` returned, without a quit: the backtrace of that call.
//! - `running`: the launch's version and time, kept only while the app is in front. If it is
//!   still there at the next launch, with no `panic` and no `exit`, the process was ended from
//!   outside while in front: a kill, a watchdog, a memory limit or a signal.
//! - `report`: the text waiting to be sent.
//!
//! Only `main` installs the hooks, so tests and `--snap` runs write nothing here.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::client::Fetch;
use crate::client::topics::{self, NewThread};

const PANIC: &str = "panic";
const EXIT: &str = "exit";
const RUNNING: &str = "running";
const REPORT: &str = "report";
/// The longest report sent, in bytes: under the 64 KB `yardd` takes as a write's body, with
/// room for the JSON around it.
pub const MAX_REPORT: usize = 32 * 1024;

/// Where the files are kept: `ended/` beside the settings. `None` when the settings are kept
/// nowhere, as in a test.
pub fn dir(settings: Option<&Path>) -> Option<PathBuf> {
    Some(settings?.parent()?.join("ended"))
}

static DIR: OnceLock<PathBuf> = OnceLock::new();
/// Set by a quit the owner asked for, or a return from `main` off the iPhone: the exit after
/// it is not recorded.
static QUITTING: AtomicBool = AtomicBool::new(false);

/// Called by `main` before the app starts. Turns what the last launch left into the report,
/// marks this launch as running and installs the hooks. `version` names the build.
pub fn install(dir: PathBuf, version: &str) {
    let _ = std::fs::create_dir_all(&dir);
    collect(&dir);
    if DIR.set(dir).is_err() {
        return;
    }
    let version = version.to_string();
    let _ = MARK.set(format!("{version}, launched {}", now_ms()));
    front(true);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(dir) = DIR.get() {
            let message = payload(info.payload());
            let place = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "an unknown place".into());
            let thread = std::thread::current();
            let backtrace = std::backtrace::Backtrace::force_capture();
            let text = format!(
                "A panic on thread {} at {}, {} ms: {message}\nAt {place}\n\n{backtrace}",
                thread.name().unwrap_or("unnamed"),
                MARK.get().map_or("", String::as_str),
                now_ms(),
            );
            let _ = std::fs::write(dir.join(PANIC), text);
        }
        previous(info);
    }));
    // SAFETY: `atexit` takes a function with C linkage and no arguments, which `exited` is; it is
    // registered once, as `DIR` is set once.
    unsafe {
        atexit(exited);
    }
}

/// The build and launch time `running` holds.
static MARK: OnceLock<String> = OnceLock::new();

unsafe extern "C" {
    fn atexit(f: extern "C" fn()) -> std::ffi::c_int;
}

extern "C" fn exited() {
    let Some(dir) = DIR.get() else {
        return;
    };
    if QUITTING.load(Ordering::SeqCst) {
        let _ = std::fs::remove_file(dir.join(RUNNING));
        return;
    }
    let backtrace = std::backtrace::Backtrace::force_capture();
    let text = format!(
        "exit() was called at {} ms with no quit asked for, by:\n\n{backtrace}",
        now_ms()
    );
    let _ = std::fs::write(dir.join(EXIT), text);
}

/// The owner quit the app (the Mac's Quit, or the window closed off the Mac and the iPhone): the
/// process ends as asked, and the next launch has nothing to report.
pub fn quitting() {
    QUITTING.store(true, Ordering::SeqCst);
}

/// `main`'s run loop returned. On the iPhone that is `UIApplicationMain` giving up, which never
/// happens as asked, so the exit after it is recorded; elsewhere it is a window closed.
pub fn returned() {
    if !cfg!(target_os = "ios") {
        quitting();
    }
}

/// The app came to the front or went behind. An iPhone app is ended in the background as a
/// matter of course, so only an end while in front is reported: `running` is kept only then.
pub fn front(shown: bool) {
    let Some(dir) = DIR.get() else {
        return;
    };
    let running = dir.join(RUNNING);
    if shown {
        let _ = std::fs::write(&running, MARK.get().map_or("", String::as_str));
    } else {
        let _ = std::fs::remove_file(&running);
    }
}

fn payload(p: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "a panic with no message".into()
    }
}

fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

/// Turns `panic`, `exit` and `running` left by the last launch into the text of `report`, added
/// after a report not yet sent, and removes them.
pub fn collect(dir: &Path) {
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).ok();
    let (panic, exit, running) = (read(PANIC), read(EXIT), read(RUNNING));
    let Some(text) = describe(panic.as_deref(), exit.as_deref(), running.as_deref()) else {
        return;
    };
    let mut report = read(REPORT).unwrap_or_default();
    if !report.is_empty() {
        report.push_str("\n\n");
    }
    report.push_str(&text);
    if std::fs::write(dir.join(REPORT), fit(&report)).is_ok() {
        for name in [PANIC, EXIT, RUNNING] {
            let _ = std::fs::remove_file(dir.join(name));
        }
    }
}

/// The text of a report on how the last launch ended, or `None` when it ended as asked.
pub fn describe(panic: Option<&str>, exit: Option<&str>, running: Option<&str>) -> Option<String> {
    let (what, log) = match (panic, exit) {
        (Some(p), _) => ("panicked", p),
        (None, Some(e)) => ("called exit() without a quit", e),
        (None, None) => (
            "was ended from outside while in front, with no panic and no exit: a kill by the \
             system (a watchdog or memory limit) or a signal",
            "",
        ),
    };
    if panic.is_none() && exit.is_none() && running.is_none() {
        return None;
    }
    let mut text = format!("The app {what}.");
    if let Some(r) = running.filter(|r| !r.is_empty()) {
        let _ = write!(text, " Build {r}.");
    }
    if !log.is_empty() {
        let _ = write!(text, "\n\n```\n{}\n```", log.trim_end());
    }
    if let (Some(_), Some(e)) = (panic, exit) {
        let _ = write!(text, "\n\nThen exit():\n\n```\n{}\n```", e.trim_end());
    }
    Some(text)
}

/// `text` cut to [`MAX_REPORT`] bytes at a character's edge, a closing fence added when cut.
fn fit(text: &str) -> String {
    if text.len() <= MAX_REPORT {
        return text.to_string();
    }
    let mut end = MAX_REPORT - 32;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n```\n(cut short)", &text[..end])
}

/// Sends the report waiting in `dir`, if any, as a new thread on `origin`, and deletes it once
/// `yardd` takes it. Runs off the UI thread. True when one was sent.
pub fn send(fetch: &dyn Fetch, origin: &str, dir: &Path) -> bool {
    let path = dir.join(REPORT);
    let Some(text) = std::fs::read_to_string(&path)
        .ok()
        .filter(|t| !t.trim().is_empty())
    else {
        return false;
    };
    let new = NewThread {
        text,
        ..NewThread::default()
    };
    if topics::start(fetch, origin, &new).is_ok() {
        let _ = std::fs::remove_file(&path);
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    const ORIGIN: &str = "https://yard.example.ts.net";

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("yard-ended-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_clean_end_leaves_nothing_to_report() {
        assert_eq!(describe(None, None, None), None);
        let dir = scratch("clean");
        collect(&dir);
        assert!(!dir.join(REPORT).exists());
    }

    #[test]
    fn a_panic_is_reported_with_its_place_and_backtrace() {
        let dir = scratch("panic");
        std::fs::write(dir.join(RUNNING), "0.1.0, launched 5").unwrap();
        std::fs::write(
            dir.join(PANIC),
            "A panic on thread main: boom\nAt src/ui/ticket_sheet.rs:217:22\n\n0: ticket_sheet::view",
        )
        .unwrap();
        collect(&dir);
        let report = std::fs::read_to_string(dir.join(REPORT)).unwrap();
        assert!(report.starts_with("The app panicked. Build 0.1.0, launched 5."));
        assert!(report.contains("src/ui/ticket_sheet.rs:217:22"));
        assert!(report.contains("0: ticket_sheet::view"));
        assert!(!dir.join(PANIC).exists() && !dir.join(RUNNING).exists());
    }

    #[test]
    fn a_marker_left_with_no_panic_or_exit_is_an_end_from_outside() {
        let dir = scratch("outside");
        std::fs::write(dir.join(RUNNING), "0.1.0, launched 5").unwrap();
        collect(&dir);
        let report = std::fs::read_to_string(dir.join(REPORT)).unwrap();
        assert!(report.contains("ended from outside while in front"));
    }

    #[test]
    fn an_exit_is_reported_and_a_report_not_sent_is_kept_before_the_next() {
        let dir = scratch("exit");
        std::fs::write(dir.join(REPORT), "The app panicked.").unwrap();
        std::fs::write(dir.join(EXIT), "exit() was called by:\n\n0: measure::exit").unwrap();
        collect(&dir);
        let report = std::fs::read_to_string(dir.join(REPORT)).unwrap();
        assert!(report.starts_with("The app panicked.\n\nThe app called exit() without a quit."));
        assert!(report.contains("0: measure::exit"));
    }

    #[test]
    fn a_long_report_is_cut_to_what_yardd_takes() {
        let long = "é".repeat(MAX_REPORT);
        let cut = fit(&long);
        assert!(cut.len() <= MAX_REPORT);
        assert!(cut.ends_with("(cut short)"));
    }

    #[test]
    fn the_report_is_sent_as_a_new_thread_and_deleted_once_taken() {
        let dir = scratch("send");
        std::fs::write(dir.join(REPORT), "The app panicked.").unwrap();
        let fake = Fake::console();
        assert!(send(&fake, ORIGIN, &dir));
        let written = fake.written();
        let (_, url, body) = written.last().unwrap();
        assert_eq!(url, &format!("{ORIGIN}/api/topics"));
        let body: serde_json::Value = serde_json::from_slice(body).unwrap();
        assert_eq!(body["text"], "The app panicked.");
        assert!(body["to"].is_null());
        assert!(!dir.join(REPORT).exists());
        assert!(!send(&fake, ORIGIN, &dir), "nothing is left to send");
    }

    #[test]
    fn a_report_yardd_refuses_is_kept_for_the_next_launch() {
        let dir = scratch("refused");
        std::fs::write(dir.join(REPORT), "The app panicked.").unwrap();
        let fake = Fake::console();
        fake.answer_writes(500, r#"{"error":"down"}"#);
        assert!(!send(&fake, ORIGIN, &dir));
        assert!(dir.join(REPORT).exists());
    }
}
