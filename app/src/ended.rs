//! How the app last ended (app.md, "How the app last ended"; t-1177, D-1177-1). A panic hook, an
//! exit hook and a marker kept while the app is in front write to `ended/` beside the settings.
//! The next launch reads what the last one left into one report, and sends it to `yardd` as a
//! new thread to design, the app's role, once the session is back. The report is deleted only
//! after `yardd` takes it.
//!
//! - `panic`: a panic's message, place, thread and backtrace, from the hook, on any thread.
//! - `exit`: `exit()` was called, or `main` returned, without a quit: the backtrace of that call.
//! - `running`: kept only while the app is in front. It names the build, launch time, platform,
//!   device model and OS version, and the last reading of the app's memory footprint and of the
//!   screen in front, rewritten at most every `EVERY_MS` while in front (t-1197). If it is still
//!   there at the next launch, with no `panic` and no `exit`, the process was ended from outside
//!   while in front: a kill, a watchdog, a memory limit or a signal; the footprint tells a memory
//!   kill from the others.
//! - `report`: the text waiting to be sent.
//!
//! Only `main` installs the hooks, so tests and `--snap` runs write nothing here.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::client::Fetch;
use crate::client::picture::WriteError;
use crate::client::topics::{self, NewThread, To};

mod probe;

const PANIC: &str = "panic";
const EXIT: &str = "exit";
const RUNNING: &str = "running";
const REPORT: &str = "report";
/// The role a report is sent to: design, the app's role (t-1197).
const TO: &str = "design";
/// The least time between two rewrites of `running` while in front, in milliseconds.
const EVERY_MS: u64 = 10_000;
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
    let _ = MARK.set(Mark {
        build: version.to_string(),
        launched: now_ms(),
        platform: probe::platform(),
    });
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
            MARK.get().map(Mark::head).unwrap_or_default(),
            now_ms(),
        );
        let _ = std::fs::write(dir.join(PANIC), text);
        previous(info);
    })
}

/// What `running` holds that the launch fixes.
static MARK: OnceLock<Mark> = OnceLock::new();
/// The app is in front, so `running` is kept.
static FRONT: AtomicBool = AtomicBool::new(false);
/// When `running` was last written, in milliseconds since 1970.
static WRITTEN: AtomicU64 = AtomicU64::new(0);
/// The screen in front, as `tick` last gave it.
static SCREEN: Mutex<String> = Mutex::new(String::new());

struct Mark {
    build: String,
    launched: u128,
    /// The platform, device model and OS version (`probe::platform`).
    platform: String,
}

impl Mark {
    /// The build and launch time, as a panic names them.
    fn head(&self) -> String {
        format!("{}, launched {}", self.build, self.launched)
    }
}

/// One reading taken when `running` is written.
struct Reading<'a> {
    footprint: Option<u64>,
    screen: &'a str,
    at: u128,
}

/// The text of `running`: one `key: value` a line, read back by `Running::parse`.
fn marker(mark: &Mark, r: &Reading<'_>) -> String {
    let footprint = r.footprint.map_or("unknown".into(), |b| b.to_string());
    let screen = if r.screen.is_empty() {
        "none yet"
    } else {
        r.screen
    };
    format!(
        "build: {}\nlaunched: {}\nplatform: {}\nfootprint: {footprint}\nscreen: {screen}\nat: {}\n",
        mark.build, mark.launched, mark.platform, r.at
    )
}

/// `running` as read back at the next launch.
#[derive(Debug, Default, PartialEq)]
struct Running {
    /// The build and launch time; the whole text of a marker written before t-1197.
    head: String,
    platform: Option<String>,
    footprint: Option<String>,
    screen: Option<String>,
    /// How long the launch ran, launch to the last reading, in milliseconds.
    ran: Option<u128>,
}

impl Running {
    fn parse(text: &str) -> Running {
        let field = |key: &str| {
            text.lines()
                .find_map(|l| l.strip_prefix(key)?.strip_prefix(": "))
                .map(str::trim)
                .filter(|v| !v.is_empty())
        };
        let Some(build) = field("build") else {
            return Running {
                head: text.trim().to_string(),
                ..Running::default()
            };
        };
        let launched = field("launched").and_then(|v| v.parse::<u128>().ok());
        let at = field("at").and_then(|v| v.parse::<u128>().ok());
        Running {
            head: match launched {
                Some(l) => format!("{build}, launched {l}"),
                None => build.to_string(),
            },
            platform: field("platform").map(String::from),
            footprint: field("footprint").map(String::from),
            screen: field("screen").map(String::from),
            ran: launched.zip(at).map(|(l, a)| a.saturating_sub(l)),
        }
    }
}

/// Bytes as megabytes, one decimal: `812.3 MB (851754598 bytes)`.
fn megabytes(bytes: &str) -> String {
    match bytes.parse::<u64>() {
        Ok(b) => format!("{:.1} MB ({b} bytes)", b as f64 / (1024.0 * 1024.0)),
        Err(_) => bytes.to_string(),
    }
}

/// Milliseconds as hours, minutes and seconds: `1 h 2 min 3 s`.
fn span(ms: u128) -> String {
    let s = ms / 1000;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    match (h, m) {
        (0, 0) => format!("{s} s"),
        (0, _) => format!("{m} min {s} s"),
        _ => format!("{h} h {m} min {s} s"),
    }
}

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
/// process ends as asked, and the next launch has nothing to report. The marker is removed here
/// and not left to `exited`: Rune ends a quitting Mac app with `_exit`, which runs no `atexit`
/// (t-1482).
pub fn quitting() {
    QUITTING.store(true, Ordering::SeqCst);
    if let Some(dir) = DIR.get() {
        set_front(dir, "", false);
    }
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
    FRONT.store(shown, Ordering::SeqCst);
    if let Some(dir) = DIR.get() {
        if shown {
            rewrite(dir);
        } else {
            set_front(dir, "", false);
        }
    }
}

/// Called at each frame with the screen in front: rewrites `running` with a new reading when the
/// app is in front and the last was `EVERY_MS` ago or more, so the next launch has the last one
/// before a kill. The app wakes at least that often while in front, for Home's reads.
pub fn tick(screen: &str) {
    if let Ok(mut s) = SCREEN.lock()
        && *s != screen
    {
        screen.clone_into(&mut s);
    }
    let Some(dir) = DIR.get() else {
        return;
    };
    let now = u64::try_from(now_ms()).unwrap_or(u64::MAX);
    if FRONT.load(Ordering::SeqCst) && due(WRITTEN.load(Ordering::SeqCst), now) {
        rewrite(dir);
    }
}

/// Whether a reading written at `last` is old enough at `now` to be written again.
fn due(last: u64, now: u64) -> bool {
    now.saturating_sub(last) >= EVERY_MS
}

/// Writes `running` with a reading taken now; nothing once quitting, so a frame or a visibility
/// change before the process ends does not bring the marker back.
fn rewrite(dir: &Path) {
    if QUITTING.load(Ordering::SeqCst) {
        return;
    }
    let Some(mark) = MARK.get() else {
        return;
    };
    let at = now_ms();
    WRITTEN.store(u64::try_from(at).unwrap_or(u64::MAX), Ordering::SeqCst);
    let screen = SCREEN.lock().map(|s| s.clone()).unwrap_or_default();
    let reading = Reading {
        footprint: probe::footprint(),
        screen: &screen,
        at,
    };
    set_front(dir, &marker(mark, &reading), true);
}

fn set_front(dir: &Path, mark: &str, shown: bool) {
    let running = dir.join(RUNNING);
    if shown {
        // Written beside and renamed over, so a kill mid-write leaves the last whole marker.
        let tmp = dir.join(format!("{RUNNING}.tmp"));
        if std::fs::write(&tmp, mark).is_ok() {
            let _ = std::fs::rename(&tmp, &running);
        }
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
    if let Some(r) = running.map(Running::parse).filter(|r| !r.head.is_empty()) {
        let _ = write!(text, " Build {}.", r.head);
        if let Some(p) = &r.platform {
            let _ = write!(text, "\nPlatform: {p}.");
        }
        if let Some(f) = &r.footprint {
            let _ = write!(
                text,
                "\nMemory footprint at the last reading: {}.",
                megabytes(f)
            );
        }
        if let Some(s) = &r.screen {
            let _ = write!(text, "\nScreen in front at the last reading: {s}.");
        }
        if let Some(ran) = r.ran {
            let _ = write!(
                text,
                "\nThe launch ran at least {}, to the last reading (taken at most every {} s while in front).",
                span(ran),
                EVERY_MS / 1000
            );
        }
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

/// Sends the report waiting in `dir`, if any, as a new thread on `origin` to design, the app's
/// role, so triage does not pick a role for it (t-1197), and deletes it once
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
        to: Some(To::One(TO.into())),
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
    fn a_report_is_sent_to_design() {
        let dir = scratch("to_design");
        std::fs::write(dir.join(REPORT), "The app panicked.").unwrap();
        let fake = Fake::console();
        assert!(send(&fake, ORIGIN, &dir));
        let w = fake.written();
        let (_, _, body) = w
            .iter()
            .find(|(_, u, _)| u.ends_with("/api/topics"))
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(body).unwrap();
        assert_eq!(v["to"], "design", "the report is addressed to design");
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
            // A kill from outside after a reading on a screen: as a memory kill leaves it.
            "killed" => {
                front(true);
                WRITTEN.store(0, Ordering::SeqCst);
                tick("Thread");
                std::process::abort()
            }
            // Brought to the front, then a frame at once: too soon for a new reading.
            "early" => {
                front(true);
                tick("Thread");
                std::process::abort()
            }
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
            out.status.success() || how == "vanish" || how == "killed" || how == "early",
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
    fn a_kill_in_front_is_reported_to_design_with_the_device_memory_screen_and_run_time() {
        let dir = child("proc-killed", "killed");
        assert!(dir.join(RUNNING).exists());
        collect(&dir);
        let report = std::fs::read_to_string(dir.join(REPORT)).unwrap();
        assert!(
            report.starts_with("The app was ended from outside while in front"),
            "{report}"
        );
        assert!(report.contains("Build child, launched "), "{report}");
        let platform = report
            .lines()
            .find(|l| l.starts_with("Platform: "))
            .unwrap_or_else(|| panic!("no platform in {report}"));
        assert!(
            platform.contains(", device ") && platform.contains(", OS "),
            "{platform}"
        );
        assert!(
            report.contains("\nMemory footprint at the last reading: ") && report.contains(" MB ("),
            "{report}"
        );
        assert!(
            report.contains("\nScreen in front at the last reading: Thread."),
            "{report}"
        );
        assert!(report.contains("\nThe launch ran at least "), "{report}");
        let fake = Fake::console();
        assert!(send(&fake, ORIGIN, &dir));
        let w = fake.written();
        let (_, _, body) = w
            .iter()
            .find(|(_, u, _)| u.ends_with("/api/topics"))
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(body).unwrap();
        assert_eq!(v["to"], "design");
        assert!(v["text"].as_str().unwrap().contains("Screen in front"));
    }

    #[test]
    fn a_frame_rewrites_the_marker_only_when_ten_seconds_have_passed() {
        let early = child("proc-early", "early");
        let text = std::fs::read_to_string(early.join(RUNNING)).unwrap();
        assert!(text.contains("screen: none yet"), "{text}");
        let late = child("proc-late", "killed");
        let text = std::fs::read_to_string(late.join(RUNNING)).unwrap();
        assert!(text.contains("screen: Thread"), "{text}");
        assert!(!late.join(format!("{RUNNING}.tmp")).exists());
    }

    #[test]
    fn a_marker_reads_back_with_its_device_memory_screen_and_run_time() {
        let mark = Mark {
            build: "0.2.0 (abc)".into(),
            launched: 1_000,
            platform: "iOS, device iPhone15,2, OS 18.2".into(),
        };
        let reading = Reading {
            footprint: Some(1_500 * 1024 * 1024),
            screen: "Thread",
            at: 1_000 + 3_723_000,
        };
        let text = describe(None, None, Some(&marker(&mark, &reading))).unwrap();
        assert!(
            text.contains(" Build 0.2.0 (abc), launched 1000."),
            "{text}"
        );
        assert!(text.contains("\nPlatform: iOS, device iPhone15,2, OS 18.2."));
        assert!(text.contains("\nMemory footprint at the last reading: 1500.0 MB ("));
        assert!(text.contains("\nScreen in front at the last reading: Thread."));
        assert!(
            text.contains("\nThe launch ran at least 1 h 2 min 3 s,"),
            "{text}"
        );
    }

    #[test]
    fn a_rewrite_that_fails_part_way_leaves_the_last_whole_marker() {
        let dir = scratch("rewrite-interrupted");
        std::fs::write(dir.join(RUNNING), "build: old\nscreen: Thread\n").unwrap();
        // The write beside cannot complete (a directory holds its name), as a kill mid-write:
        // the marker in place must not have been opened for writing.
        std::fs::create_dir(dir.join(format!("{RUNNING}.tmp"))).unwrap();
        set_front(&dir, "build: new\nscreen: Home\n", true);
        let text = std::fs::read_to_string(dir.join(RUNNING)).unwrap();
        assert_eq!(text, "build: old\nscreen: Thread\n");
    }

    #[test]
    fn the_marker_is_rewritten_at_most_every_ten_seconds() {
        assert!(!due(5_000, 14_999));
        assert!(due(5_000, 15_000));
    }

    #[test]
    fn a_process_that_quits_leaves_nothing_to_report() {
        let dir = child("proc-quit", "quit");
        assert!(!dir.join(EXIT).exists() && !dir.join(RUNNING).exists());
        collect(&dir);
        assert!(!dir.join(REPORT).exists());
    }

    /// Rune ends a quitting desktop app with `_exit`, which runs no `atexit` (t-1482). The test
    /// runs itself as the child that quits that way.
    #[test]
    fn a_quit_that_ends_with_no_atexit_leaves_nothing_to_report() {
        const CHILD: &str = "YARD_ENDED_FAST_QUIT_DIR";
        if let Ok(dir) = std::env::var(CHILD) {
            unsafe extern "C" {
                fn _exit(status: std::ffi::c_int) -> !;
            }
            install(PathBuf::from(dir), "child");
            quitting();
            front(true);
            // Due for a new reading, so the frame tries to write the marker.
            WRITTEN.store(0, Ordering::SeqCst);
            tick("Home");
            // SAFETY: `_exit` ends the process and returns to nothing.
            unsafe { _exit(0) }
        }
        let dir = scratch("proc-fast-quit");
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "ended::tests::a_quit_that_ends_with_no_atexit_leaves_nothing_to_report",
                "--test-threads=1",
            ])
            .env(CHILD, &dir)
            .output()
            .unwrap();
        assert!(out.status.success());
        assert!(!dir.join(EXIT).exists());
        assert!(!dir.join(RUNNING).exists(), "the marker outlives the quit");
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
        assert_eq!(body["to"], TO);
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
