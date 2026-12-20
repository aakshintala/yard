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
use crate::client::picture::WriteError;
use crate::client::topics::{self, NewThread};

const PANIC: &str = "panic";
const EXIT: &str = "exit";
const RUNNING: &str = "running";
const REPORT: &str = "report";
const MAYBE: &str = "(An earlier send of this report got no answer and may have arrived: this may be its twin.)\n\n";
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
    std::panic::set_hook(panic_hook(DIR.get().cloned().unwrap_or_default(), previous));
    // SAFETY: `atexit` takes a function with C linkage and no arguments, which `exited` is; it is
    // registered once, as `DIR` is set once.
    unsafe {
        atexit(exited);
    }
}

type Hook = Box<dyn Fn(&std::panic::PanicHookInfo<'_>) + Sync + Send + 'static>;

/// The panic hook: writes the panic to `dir`, then calls `previous`.
fn panic_hook(dir: PathBuf, previous: Hook) -> Hook {
    Box::new(move |info| {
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
        previous(info);
    })
}

/// The build and launch time `running` holds.
static MARK: OnceLock<String> = OnceLock::new();

unsafe extern "C" {
    fn atexit(f: extern "C" fn()) -> std::ffi::c_int;
}

extern "C" fn exited() {
    if let Some(dir) = DIR.get() {
        record_exit(dir, QUITTING.load(Ordering::SeqCst));
    }
}

/// What `exit()` leaves: nothing but the marker's removal after a quit, else the `exit` file.
fn record_exit(dir: &Path, quit: bool) {
    if quit {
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
    if let Some(dir) = DIR.get() {
        set_front(dir, MARK.get().map_or("", String::as_str), shown);
    }
}

fn set_front(dir: &Path, mark: &str, shown: bool) {
    let running = dir.join(RUNNING);
    if shown {
        let _ = std::fs::write(&running, mark);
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
    // The new end is kept whole first; what is already waiting gets the room left.
    let text = fit(&text, MAX_REPORT);
    let old = read(REPORT).unwrap_or_default();
    let report = if old.is_empty() {
        text
    } else {
        let room = MAX_REPORT.saturating_sub(text.len() + 2);
        if room < 64 {
            text
        } else {
            format!("{}\n\n{text}", fit(&old, room))
        }
    };
    if std::fs::write(dir.join(REPORT), report).is_ok() {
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

/// `text` cut to `max` bytes at a character's edge, a closing fence added when cut.
fn fit(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max.saturating_sub(32);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n```\n(cut short)", &text[..end])
}

/// A short stable id of `text`, FNV-1a, so a retry can tell whether its first try arrived.
fn id_of(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    format!("Report id: {h:016x}")
}

/// Whether a thread carrying `id` is already on the console's General channel.
fn arrived(fetch: &dyn Fetch, origin: &str, id: &str) -> bool {
    topics::get(fetch, origin, &topics::Channel::General, None)
        .map(|page| page.topics.iter().any(|r| r.root_text.contains(id)))
        .unwrap_or(false)
}

/// Sends the report waiting in `dir`, if any, as a new thread on `origin`, and deletes it once
/// `yardd` takes it. Runs off the UI thread. True when one was sent.
///
/// `POST /api/topics` is not idempotent, so the thread ends with an id of the report's text. A
/// send that got no answer may have arrived: the report is kept marked, and the retry reads
/// General for that id first and sends nothing when it is there. A thread past the first page of
/// General, or one whose text the list cuts short before the id, cannot be seen, and is sent
/// again.
pub fn send(fetch: &dyn Fetch, origin: &str, dir: &Path) -> bool {
    let path = dir.join(REPORT);
    let Some(text) = std::fs::read_to_string(&path)
        .ok()
        .filter(|t| !t.trim().is_empty())
    else {
        return false;
    };
    let (maybe, body) = match text.strip_prefix(MAYBE) {
        Some(rest) => (true, rest.to_string()),
        None => (false, text),
    };
    let id = id_of(&body);
    if maybe && arrived(fetch, origin, &id) {
        let _ = std::fs::remove_file(&path);
        return true;
    }
    let new = NewThread {
        text: format!("{body}\n\n{id}"),
        ..NewThread::default()
    };
    match topics::start(fetch, origin, &new) {
        Ok(()) => {
            let _ = std::fs::remove_file(&path);
            true
        }
        Err(WriteError::NoAnswer) => {
            if !maybe {
                let _ = std::fs::write(&path, format!("{MAYBE}{body}"));
            }
            false
        }
        Err(_) => false,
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
        let cut = fit(&long, MAX_REPORT);
        assert!(cut.len() <= MAX_REPORT);
        assert!(cut.ends_with("(cut short)"));
    }

    #[test]
    fn a_new_end_is_kept_whole_when_the_waiting_report_fills_the_cap() {
        let dir = scratch("full");
        std::fs::write(dir.join(REPORT), "o".repeat(MAX_REPORT)).unwrap();
        std::fs::write(dir.join(EXIT), "exit() was called by:\n\n0: newest_frame").unwrap();
        collect(&dir);
        let report = std::fs::read_to_string(dir.join(REPORT)).unwrap();
        assert!(report.len() <= MAX_REPORT);
        assert!(report.contains("0: newest_frame"));
        assert!(!dir.join(EXIT).exists());
    }

    #[test]
    fn a_real_panic_through_the_hook_is_written_with_its_backtrace() {
        let dir = scratch("hook");
        let before = std::panic::take_hook();
        std::panic::set_hook(panic_hook(dir.clone(), Box::new(|_| {})));
        let caught = std::panic::catch_unwind(|| panic!("boom from the test"));
        let _ = std::panic::take_hook();
        std::panic::set_hook(before);
        assert!(caught.is_err());
        let text = std::fs::read_to_string(dir.join(PANIC)).unwrap();
        assert!(text.contains("boom from the test") && text.contains("src/ended.rs"));
        assert!(text.contains("Backtrace") || text.contains("a_real_panic_through_the_hook"));
        collect(&dir);
        let report = std::fs::read_to_string(dir.join(REPORT)).unwrap();
        assert!(report.starts_with("The app panicked."));
    }

    #[test]
    fn exit_without_a_quit_is_recorded_and_a_quit_is_not() {
        let dir = scratch("exit-hook");
        set_front(&dir, "0.1.0", true);
        record_exit(&dir, true);
        assert!(!dir.join(RUNNING).exists() && !dir.join(EXIT).exists());
        set_front(&dir, "0.1.0", true);
        record_exit(&dir, false);
        assert!(dir.join(EXIT).exists());
        collect(&dir);
        let report = std::fs::read_to_string(dir.join(REPORT)).unwrap();
        assert!(report.contains("called exit() without a quit"));
    }

    #[test]
    fn the_marker_is_kept_in_front_and_dropped_behind() {
        let dir = scratch("front");
        set_front(&dir, "0.1.0", true);
        assert!(dir.join(RUNNING).exists());
        set_front(&dir, "0.1.0", false);
        assert!(!dir.join(RUNNING).exists());
        collect(&dir);
        assert!(
            !dir.join(REPORT).exists(),
            "an end in the background is not reported"
        );
    }

    #[test]
    fn a_send_with_no_answer_is_not_sent_again_when_it_arrived() {
        let dir = scratch("twin");
        std::fs::write(dir.join(REPORT), "The app panicked.").unwrap();
        let fake = Fake::console();
        fake.lose_writes(true);
        assert!(!send(&fake, ORIGIN, &dir));
        let kept = std::fs::read_to_string(dir.join(REPORT)).unwrap();
        assert_eq!(kept, format!("{MAYBE}The app panicked."));
        let posts = |f: &Fake| {
            f.written()
                .iter()
                .filter(|(_, u, _)| u.ends_with("/api/topics"))
                .count()
        };
        assert_eq!(posts(&fake), 1);
        // The console has the thread: General lists it with the id in its text.
        let id = id_of("The app panicked.");
        fake.serve(
            "/api/topics?general=1&state=any&order=started",
            serde_json::json!({"topics": [{
                "id": 9, "title": "The app panicked.", "state": "open", "at": 1, "last_at": 1,
                "root_text": format!("The app panicked.\n\n{id}")
            }]})
            .to_string(),
        );
        assert!(send(&fake, ORIGIN, &dir));
        assert_eq!(posts(&fake), 1, "no second thread is written");
        assert!(!dir.join(REPORT).exists());
    }

    #[test]
    fn a_send_with_no_answer_is_sent_again_when_it_did_not_arrive() {
        let dir = scratch("lost");
        std::fs::write(dir.join(REPORT), "The app panicked.").unwrap();
        let fake = Fake::console();
        fake.lose_writes(false);
        assert!(!send(&fake, ORIGIN, &dir));
        let fake = Fake::console();
        assert!(send(&fake, ORIGIN, &dir));
        assert!(!dir.join(REPORT).exists());
    }

    /// The child half of the next tests: a process that installs the hooks as `main` does and
    /// then ends as the env var says. A normal run of this test does nothing.
    #[test]
    fn child_ends_as_told() {
        let (Ok(dir), Ok(how)) = (
            std::env::var("YARD_ENDED_DIR"),
            std::env::var("YARD_ENDED_HOW"),
        ) else {
            return;
        };
        install(PathBuf::from(dir), "child");
        match how.as_str() {
            "exit" => std::process::exit(0),
            "quit" => {
                quitting();
                std::process::exit(0)
            }
            "panic" => {
                let _ = std::thread::spawn(|| panic!("boom in a worker")).join();
                std::process::exit(0)
            }
            // Neither the panic hook nor atexit runs: the quiet end of D-1177-1.
            "vanish" => std::process::abort(),
            _ => {}
        }
    }

    /// Runs this test binary as a child that ends `how`, and gives its dir.
    fn child(tag: &str, how: &str) -> PathBuf {
        let dir = scratch(tag);
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "ended::tests::child_ends_as_told",
                "--test-threads=1",
            ])
            .env("YARD_ENDED_DIR", &dir)
            .env("YARD_ENDED_HOW", how)
            .output()
            .unwrap();
        // A child that aborts ends by a signal, as a kill from outside does.
        assert!(
            out.status.success() || how == "vanish",
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        dir
    }

    #[test]
    fn a_process_that_calls_exit_leaves_its_exit_through_the_installed_atexit() {
        let dir = child("proc-exit", "exit");
        assert!(dir.join(EXIT).exists());
        collect(&dir);
        let report = std::fs::read_to_string(dir.join(REPORT)).unwrap();
        assert!(report.contains("called exit() without a quit"));
    }

    #[test]
    fn a_process_that_vanishes_in_front_is_reported_as_an_end_from_outside() {
        let dir = child("proc-vanish", "vanish");
        assert!(dir.join(RUNNING).exists());
        assert!(!dir.join(EXIT).exists() && !dir.join(PANIC).exists());
        collect(&dir);
        let report = std::fs::read_to_string(dir.join(REPORT)).unwrap();
        assert!(report.contains("ended from outside while in front"));
    }

    #[test]
    fn a_process_that_quits_leaves_nothing_to_report() {
        let dir = child("proc-quit", "quit");
        assert!(!dir.join(EXIT).exists() && !dir.join(RUNNING).exists());
        collect(&dir);
        assert!(!dir.join(REPORT).exists());
    }

    #[test]
    fn a_panic_on_a_worker_thread_of_an_installed_process_is_reported() {
        let dir = child("proc-panic", "panic");
        assert!(dir.join(PANIC).exists());
        collect(&dir);
        let report = std::fs::read_to_string(dir.join(REPORT)).unwrap();
        assert!(report.starts_with("The app panicked.") && report.contains("boom in a worker"));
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
        assert!(
            body["text"]
                .as_str()
                .unwrap()
                .starts_with("The app panicked.\n\nReport id: ")
        );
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
