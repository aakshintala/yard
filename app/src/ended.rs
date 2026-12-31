//! How the app last ended (app.md, "How the app last ended"; t-1177, D-1177-1). A panic hook, an
//! exit hook and a marker kept while the app is in front write to `ended/` beside the settings.
//! The next launch reads what the last one left into a report of its own, and sends it to
//! `yardd` once the session is back, as an automatic report of the app's and not as the owner's
//! words (t-1488). A report is deleted only after `yardd` takes it; `report` holds the waiting
//! ones and their sending.
//!
//! - `panic`: a panic's message, place, thread and backtrace, from the hook, on any thread.
//! - `exit`: `exit()` was called, or `main` returned, without a quit: the backtrace of that call.
//! - `running`: kept only while the app is in front: on screen, and on the iPhone also active, so
//!   an app swiped away from the app switcher leaves none (t-1704). It names the build, launch
//!   time, platform, device model and OS version, and the last reading of the app's memory
//!   footprint and of the screen in front, rewritten at most every `EVERY_MS` while in front
//!   (t-1197). If it is still there at the next launch, with no `panic` and no `exit`, the process
//!   was ended from outside while in front: a kill, a watchdog, a memory limit or a signal; the
//!   footprint tells a memory kill from the others. It also names the installed copy (`copy`,
//!   read at launch, t-1705): a `running` left with no panic and no exit, whose copy differs from
//!   the one this launch finds, was ended by an install, and the report says so first.
//! - `collected-<id>.<mark>...`: a report whose `panic`, `exit` and `running` are still being
//!   removed, so a launch ended part way through does not report the same end twice. The marks
//!   are hashes of those files, so a later launch's are not taken for them.
//! - `report-<id>`: a report waiting to be sent. `report`: the one an older app left.
//!
//! Only `main` installs the hooks, so tests and `--snap` runs write nothing here.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

pub(crate) mod probe;
mod report;

pub(crate) use report::send;

const PANIC: &str = "panic";
const EXIT: &str = "exit";
const RUNNING: &str = "running";
const REPORT: &str = "report";
/// The least time between two rewrites of `running` while in front, in milliseconds.
const EVERY_MS: u64 = 10_000;
/// The longest report sent, in bytes.
pub(crate) const MAX_REPORT: usize = 32 * 1024;
/// The longest a report's text may be once escaped as JSON: under the 64 KB `yardd` takes as a
/// write's body, with 1 KB for the id and the JSON around it. A control character is six bytes
/// there, so `MAX_REPORT` alone does not keep a report under it.
const MAX_ESCAPED: usize = 63 * 1024;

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
        copy: probe::copy(),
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
/// The app is in front, so `running` is kept: `settle` gives it from `SHOWN` and `ACTIVE`.
static FRONT: AtomicBool = AtomicBool::new(false);
/// The app is on screen, as `front` last said.
static SHOWN: AtomicBool = AtomicBool::new(false);
/// The app is active, as `focus` last said. It starts active, as an app is at launch.
static ACTIVE: AtomicBool = AtomicBool::new(true);
/// When `running` was last written, in milliseconds since 1970.
static WRITTEN: AtomicU64 = AtomicU64::new(0);
/// The screen in front, as `tick` last gave it.
static SCREEN: Mutex<String> = Mutex::new(String::new());
/// Held by each test that panics on purpose, or sets the panic hook, so one test's panic is not
/// written to another's report: the hook is process-wide and the tests run in parallel.
#[cfg(test)]
pub(crate) static PANIC_TESTS: Mutex<()> = Mutex::new(());
/// Held by each test that drives the focus hook, which sets `ACTIVE` for the whole process.
#[cfg(test)]
pub(crate) static FOCUS_TESTS: Mutex<()> = Mutex::new(());

/// Whether the app is on screen and active, as Rune last said through the hooks.
#[cfg(test)]
pub(crate) fn presence() -> (bool, bool) {
    (SHOWN.load(Ordering::SeqCst), ACTIVE.load(Ordering::SeqCst))
}

struct Mark {
    build: String,
    launched: u128,
    /// The platform, device model and OS version (`probe::platform`).
    platform: String,
    /// The installed copy, read once at launch (`probe::copy`), not at each rewrite: an install
    /// replaces the files under the running process.
    copy: Option<String>,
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
    let copy = mark.copy.as_deref().unwrap_or("unknown");
    format!(
        "build: {}\nlaunched: {}\nplatform: {}\ncopy: {copy}\nfootprint: {footprint}\nscreen: {screen}\nat: {}\n",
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
    /// The installed copy the launch named (`probe::copy`); `None` for a marker that names none,
    /// or `unknown`.
    copy: Option<String>,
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
            copy: field("copy").filter(|c| *c != "unknown").map(String::from),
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
pub(crate) fn quitting() {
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

/// The window went off screen or came back. An iPhone app is ended in the background as a
/// matter of course, so only an end while in front is reported: `running` is kept only then.
pub(crate) fn front(shown: bool) {
    SHOWN.store(shown, Ordering::SeqCst);
    settle(DIR.get().map(PathBuf::as_path), cfg!(target_os = "ios"));
}

/// The app became active or inactive. On the iPhone the app switcher, Control Center and a system
/// alert make it inactive without backgrounding it, and iOS can end it there, so `running` is
/// removed as it goes inactive and written again as it becomes active (t-1704).
pub(crate) fn focus(active: bool) {
    ACTIVE.store(active, Ordering::SeqCst);
    settle(DIR.get().map(PathBuf::as_path), cfg!(target_os = "ios"));
}

/// Sets `running` from what Rune last said about the app (`SHOWN` and `ACTIVE`): written while
/// the app is in front, removed when it is not. Returns whether it is in front, as `FRONT` now is.
fn settle(dir: Option<&Path>, ios: bool) -> bool {
    let now = in_front(
        ios,
        SHOWN.load(Ordering::SeqCst),
        ACTIVE.load(Ordering::SeqCst),
    );
    FRONT.store(now, Ordering::SeqCst);
    if let Some(dir) = dir {
        if now {
            rewrite(dir);
        } else {
            set_front(dir, "", false);
        }
    }
    now
}

/// Whether the app is in front, from what Rune last said: on screen (`shown`) and, on the
/// iPhone, active (`active`). On the Mac an app behind another window stays in front, as
/// before, since it is still on screen.
fn in_front(ios: bool, shown: bool, active: bool) -> bool {
    shown && (active || !ios)
}

/// Called at each frame with the screen in front: rewrites `running` with a new reading when the
/// app is in front and the last was `EVERY_MS` ago or more, so the next launch has the last one
/// before a kill. The app wakes at least that often while in front, for Home's reads.
pub(crate) fn tick(screen: &str) {
    if let Ok(mut s) = SCREEN.lock()
        && *s != screen
    {
        screen.clone_into(&mut s);
    }
    let Some(dir) = DIR.get() else {
        return;
    };
    tick_at(
        dir,
        FRONT.load(Ordering::SeqCst),
        u64::try_from(now_ms()).unwrap_or(u64::MAX),
    );
}

/// The frame's rewrite, given whether the app is in front and the time: nothing while it is not,
/// so a frame drawn while inactive does not bring `running` back (t-1704).
fn tick_at(dir: &Path, front: bool, now: u64) {
    if front && due(WRITTEN.load(Ordering::SeqCst), now) {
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

/// What a launch that ended badly leaves.
const LEFT: [&str; 3] = [PANIC, EXIT, RUNNING];

/// Turns `panic`, `exit` and `running` left by the last launch into a report of its own, and
/// removes them. Ended at any point, the next launch goes on from there with the same report:
/// it is first kept as collected, and becomes a waiting one only once those files are gone. An
/// older report that cannot be finished yet does not hold up the report of a later end.
pub(crate) fn collect(dir: &Path) {
    report::adopt(dir);
    report::finish(dir, &LEFT);
    let left = LEFT.map(|name| report::left(dir, name));
    let [panic, exit, running] = left.each_ref().map(|f| f.as_ref().map(|f| f.text.as_str()));
    if let Some(text) = describe(panic, exit, running, probe::copy().as_deref()) {
        let from = left.iter().flatten();
        if report::collected(dir, &fit(&text, MAX_REPORT), now_ms(), from).is_ok() {
            report::finish(dir, &LEFT);
        }
    }
    report::trim(dir);
}

/// The text of a report on how the last launch ended, or `None` when it ended as asked. `copy`
/// is the installed copy this launch finds (`probe::copy`).
pub(crate) fn describe(
    panic: Option<&str>,
    exit: Option<&str>,
    running: Option<&str>,
    copy: Option<&str>,
) -> Option<String> {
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
    let parsed = running.map(Running::parse).filter(|r| !r.head.is_empty());
    let mut text = String::new();
    // Only an end from outside: a panic or an exit has its cause, so an install did not end it.
    let reinstalled = matches!(
        (panic, exit, parsed.as_ref().and_then(|r| r.copy.as_deref()), copy),
        (None, None, Some(left), Some(now)) if left != now
    );
    if reinstalled {
        text.push_str(
            "The app was installed again between its last launch and this one, so an install \
             probably ended it.\n",
        );
    }
    let _ = write!(text, "The app {what}.");
    if let Some(r) = &parsed {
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

/// The bytes `c` takes in a JSON string, as `serde_json` writes it.
fn escaped(c: char) -> usize {
    match c {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        c if c < ' ' => 6,
        c => c.len_utf8(),
    }
}

/// `text` cut at a character's edge to `max` bytes, and to `MAX_ESCAPED` as JSON; a closing
/// fence is added when cut.
fn fit(text: &str, max: usize) -> String {
    if text.len() <= max && text.chars().map(escaped).sum::<usize>() <= MAX_ESCAPED {
        return text.to_string();
    }
    let (mut end, mut json) = (0, 0);
    for c in text.chars() {
        json += escaped(c);
        if end + c.len_utf8() > max.saturating_sub(32) || json > MAX_ESCAPED - 32 {
            break;
        }
        end += c.len_utf8();
    }
    format!("{}\n```\n(cut short)", &text[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    const ORIGIN: &str = "https://yard.example.ts.net";

    pub(super) fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("yard-ended-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The text of each report waiting in `dir`, oldest first.
    pub(super) fn reports(dir: &Path) -> Vec<String> {
        report::waiting(dir)
            .iter()
            .map(|(_, path)| std::fs::read_to_string(path).unwrap())
            .collect()
    }

    /// The one report waiting in `dir`.
    fn only_report(dir: &Path) -> String {
        let mut all = reports(dir);
        assert_eq!(all.len(), 1, "{all:?}");
        all.remove(0)
    }

    #[test]
    fn a_clean_end_leaves_nothing_to_report() {
        assert_eq!(describe(None, None, None, None), None);
        let dir = scratch("clean");
        collect(&dir);
        assert!(reports(&dir).is_empty());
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
        let report = only_report(&dir);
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
        let report = only_report(&dir);
        assert!(report.contains("ended from outside while in front"));
    }

    #[test]
    fn an_end_from_outside_by_another_installed_copy_says_it_was_installed_again() {
        let dir = scratch("installed-again");
        let running = "build: 0.1.0\nlaunched: 5\ncopy: another copy\nat: 9\n";
        std::fs::write(dir.join(RUNNING), running).unwrap();
        collect(&dir);
        let report = only_report(&dir);
        assert!(report.contains("installed again"), "{report}");
    }

    /// The installed copy this test binary runs from, as `collect` finds it.
    fn this_copy() -> String {
        probe::copy().expect("the test binary's copy is readable")
    }

    #[test]
    fn an_end_from_outside_by_the_same_copy_says_nothing_of_an_install() {
        let dir = scratch("same-copy");
        let running = format!("build: 0.1.0\nlaunched: 5\ncopy: {}\nat: 9\n", this_copy());
        std::fs::write(dir.join(RUNNING), running).unwrap();
        collect(&dir);
        let report = only_report(&dir);
        assert!(!report.contains("installed again"), "{report}");
        assert!(
            report.starts_with("The app was ended from outside"),
            "{report}"
        );
    }

    #[test]
    fn an_end_from_outside_by_another_copy_of_the_same_build_says_so_first_and_keeps_the_rest() {
        let dir = scratch("reinstalled");
        let running = "build: 0.1.0\nlaunched: 5\nplatform: iOS, device iPhone15,2, OS 18.2\n\
                       copy: /old/Yard inode 7 modified 1\nfootprint: 1048576\n\
                       screen: Thread\nat: 5005\n";
        std::fs::write(dir.join(RUNNING), running).unwrap();
        collect(&dir);
        let report = only_report(&dir);
        assert!(
            report.starts_with("The app was installed again between its last launch and this one, so an install probably ended it.\n"),
            "{report}"
        );
        assert!(
            report.contains("The app was ended from outside while in front"),
            "{report}"
        );
        assert!(report.contains(" Build 0.1.0, launched 5."), "{report}");
        assert!(
            report.contains("\nPlatform: iOS, device iPhone15,2, OS 18.2."),
            "{report}"
        );
        assert!(
            report.contains("\nMemory footprint at the last reading: 1.0 MB"),
            "{report}"
        );
        assert!(
            report.contains("\nScreen in front at the last reading: Thread."),
            "{report}"
        );
        assert!(
            report.contains("\nThe launch ran at least 5 s,"),
            "{report}"
        );
    }

    #[test]
    fn an_unknown_copy_on_either_side_says_nothing_of_an_install() {
        let named = "build: 0.1.0\nlaunched: 5\ncopy: /old/Yard inode 7 modified 1\nat: 9\n";
        let unknown = "build: 0.1.0\nlaunched: 5\ncopy: unknown\nat: 9\n";
        let older = "0.1.0, launched 5";
        for (running, now) in [
            (named, None),
            (unknown, Some("/new/Yard inode 8 modified 2")),
            (unknown, None),
            (older, Some("/new/Yard inode 8 modified 2")),
        ] {
            let text = describe(None, None, Some(running), now).unwrap();
            assert!(!text.contains("installed again"), "{text}");
            assert!(text.starts_with("The app was ended from outside"), "{text}");
        }
    }

    #[test]
    fn a_panic_or_an_exit_says_nothing_of_an_install_even_with_another_copy() {
        let running = "build: 0.1.0\nlaunched: 5\ncopy: /old/Yard inode 7 modified 1\nat: 9\n";
        let now = Some("/new/Yard inode 8 modified 2");
        let panic = describe(
            Some("A panic on thread main: boom"),
            None,
            Some(running),
            now,
        )
        .unwrap();
        assert!(panic.starts_with("The app panicked."), "{panic}");
        assert!(!panic.contains("installed again"), "{panic}");
        let exit = describe(None, Some("0: exit"), Some(running), now).unwrap();
        assert!(exit.starts_with("The app called exit()"), "{exit}");
        assert!(!exit.contains("installed again"), "{exit}");
    }

    #[test]
    fn a_kill_followed_by_an_install_is_still_reported() {
        let dir = scratch("kill-then-install");
        std::fs::write(
            dir.join(RUNNING),
            "build: 0.1.0\nlaunched: 5\ncopy: /old inode 7 modified 1\n",
        )
        .unwrap();
        collect(&dir);
        assert!(only_report(&dir).contains("installed again"));
    }

    #[test]
    fn an_exit_is_reported_and_a_report_not_sent_is_kept_before_the_next() {
        let dir = scratch("exit");
        std::fs::write(dir.join(REPORT), "The app panicked.").unwrap();
        std::fs::write(dir.join(EXIT), "exit() was called by:\n\n0: measure::exit").unwrap();
        collect(&dir);
        let all = reports(&dir);
        assert_eq!(all.len(), 2, "{all:?}");
        assert_eq!(all[0], "The app panicked.");
        assert!(all[1].starts_with("The app called exit() without a quit."));
        assert!(all[1].contains("0: measure::exit"));
    }

    #[test]
    fn a_long_report_is_cut_to_what_yardd_takes() {
        let long = "é".repeat(MAX_REPORT);
        let cut = fit(&long, MAX_REPORT);
        assert!(cut.len() <= MAX_REPORT);
        assert!(cut.ends_with("(cut short)"));
    }

    /// Keeps `text` as the collected report of the files now in `dir`, none of them removed.
    fn collected(dir: &Path, text: &str, at: u128) {
        let left = LEFT.map(|name| report::left(dir, name));
        report::collected(dir, text, at, left.iter().flatten()).unwrap();
    }

    #[test]
    fn an_end_after_a_collection_that_could_not_remove_its_files_is_its_own_report() {
        // The older end's files stayed, and the launch after it left these over them.
        for later in 1..1 << LEFT.len() {
            let dir = scratch(&format!("not-removed-{later}"));
            for name in LEFT {
                std::fs::write(dir.join(name), format!("older {name}")).unwrap();
            }
            collected(&dir, "The older end.", 6);
            for (n, name) in LEFT.iter().enumerate() {
                if later & (1 << n) != 0 {
                    std::fs::write(dir.join(name), format!("later {name}")).unwrap();
                }
            }
            collect(&dir);
            let all = reports(&dir);
            assert_eq!(all.len(), 2, "{later}: {all:?}");
            assert_eq!(all[0], "The older end.");
            for (n, name) in LEFT.iter().enumerate() {
                let told = all[1].contains(&format!("later {name}"));
                assert_eq!(told, later & (1 << n) != 0, "{later}: {}", all[1]);
            }
            assert!(!all[1].contains("older"), "{later}: {}", all[1]);
            assert!(LEFT.iter().all(|name| !dir.join(name).exists()));
            collect(&dir);
            assert_eq!(reports(&dir), all, "the launch after has nothing new");
        }
    }

    #[test]
    fn an_end_after_a_collection_that_could_not_be_renamed_is_its_own_report() {
        let dir = scratch("not-renamed");
        std::fs::write(dir.join(PANIC), "older panic").unwrap();
        collected(&dir, "The older end.", 6);
        let older = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.unwrap().file_name().into_string().ok())
            .find_map(|n| Some(n.strip_prefix("collected-")?.split('.').next()?.to_string()))
            .unwrap();
        // A directory holds the name the report is renamed to, so the rename fails.
        let blocked = dir.join(format!("report-{older}"));
        std::fs::create_dir(&blocked).unwrap();
        collect(&dir);
        assert!(!dir.join(PANIC).exists());

        // The next launch panics, and the rename still fails at the one after it.
        std::fs::write(dir.join(PANIC), "later panic").unwrap();
        collect(&dir);
        assert!(!dir.join(PANIC).exists());
        std::fs::remove_dir(&blocked).unwrap();
        let later = only_report(&dir);
        assert!(later.contains("later panic"), "{later}");

        collect(&dir);
        assert_eq!(reports(&dir), ["The older end.".to_string(), later]);
    }

    #[test]
    fn a_collection_ended_part_way_leaves_one_report_of_the_end() {
        // The launch was ended with the report kept and this many of the files removed.
        for removed in 0..=LEFT.len() {
            let dir = scratch(&format!("part-way-{removed}"));
            for name in LEFT {
                std::fs::write(dir.join(name), format!("{name} left")).unwrap();
            }
            // The queue is full, so a second report of the end would push one more out.
            for n in 1..=5 {
                report::keep(&dir, &format!("end {n}"), n).unwrap();
            }
            collected(&dir, "The app panicked.", 6);
            for name in &LEFT[..removed] {
                std::fs::remove_file(dir.join(name)).unwrap();
            }
            collect(&dir);
            let want = ["end 2", "end 3", "end 4", "end 5", "The app panicked."];
            assert_eq!(reports(&dir), want, "{removed} removed");
            collect(&dir);
            assert_eq!(reports(&dir), want, "{removed} removed, the launch after");
            assert!(LEFT.iter().all(|name| !dir.join(name).exists()));
        }
    }

    #[test]
    fn each_report_has_the_whole_cap_to_itself() {
        let dir = scratch("full");
        std::fs::write(dir.join(REPORT), "o".repeat(MAX_REPORT)).unwrap();
        let exit = format!("0: newest_frame\n{}", "n".repeat(MAX_REPORT));
        std::fs::write(dir.join(EXIT), exit).unwrap();
        collect(&dir);
        let all = reports(&dir);
        assert_eq!(all[0], "o".repeat(MAX_REPORT), "the waiting one is not cut");
        assert!(all[1].len() <= MAX_REPORT && all[1].len() > MAX_REPORT - 64);
        assert!(all[1].contains("0: newest_frame"));
        assert!(!dir.join(EXIT).exists());
    }

    #[test]
    fn a_real_panic_through_the_hook_is_written_with_its_backtrace() {
        // The panic runs in a child, so the hook is not set in the shared test process, where a
        // panic on purpose in another test would overwrite the report (t-1539).
        let dir = child("real-panic", "real_panic");
        let text = std::fs::read_to_string(dir.join(PANIC)).unwrap();
        assert!(text.contains("boom from the test") && text.contains("src/ended.rs"));
        assert!(text.contains("Backtrace") || text.contains("child_ends_as_told"));
        collect(&dir);
        let report = only_report(&dir);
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
        let report = only_report(&dir);
        assert!(report.contains("called exit() without a quit"));
    }

    #[test]
    fn on_the_iphone_an_app_made_inactive_is_not_in_front() {
        // The app switcher makes it inactive without backgrounding it: iOS can end it there,
        // and the next launch must not take that for an end in front (t-1704).
        assert!(!in_front(true, true, false));
    }

    #[test]
    fn on_the_iphone_an_app_on_screen_and_active_is_in_front() {
        assert!(in_front(true, true, true));
    }

    #[test]
    fn on_the_iphone_an_app_off_screen_is_not_in_front() {
        assert!(!in_front(true, false, true));
    }

    #[test]
    fn on_the_mac_an_app_behind_another_window_is_in_front() {
        assert!(in_front(false, true, false));
    }

    #[test]
    fn on_the_iphone_running_follows_shown_and_active_through_a_switcher_trip() {
        // The app as iOS leaves it: launched, then the app switcher from Yard (inactive, still
        // shown), then a frame drawn while inactive, then back (visible before active, t-1704).
        let ios = true;
        let launch = (true, true);
        let switcher = (true, false);
        let frame_while_inactive = (true, false);
        let back_visible = (true, false);
        let back_active = (true, true);
        let steps = [
            launch,
            switcher,
            frame_while_inactive,
            back_visible,
            back_active,
        ];
        let kept: Vec<bool> = steps
            .iter()
            .map(|&(shown, active)| in_front(ios, shown, active))
            .collect();
        assert_eq!(kept, [true, false, false, false, true]);
    }

    #[test]
    fn on_the_iphone_an_app_inactive_is_not_in_front_whether_shown_or_not() {
        assert!(!in_front(true, false, false));
        assert!(!in_front(true, true, false));
    }

    #[test]
    fn on_the_iphone_the_marker_goes_on_inactive_and_comes_back_on_active() {
        // The switcher trip at the marker, not the rule: `settle` writes and removes `running`,
        // and `tick_at` gets the value `settle` returned, as a frame does (t-1704). It sets the
        // process-wide `SHOWN` and `ACTIVE`, so it holds the lock the other focus tests hold.
        let _alone = FOCUS_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        MARK.get_or_init(|| Mark {
            build: "0.1.0 (test)".into(),
            launched: 1_000,
            platform: "test".into(),
            copy: None,
        });
        let dir = scratch("focus-marker");
        let running = dir.join(RUNNING);
        let far = u64::MAX / 2;
        // Launched, on screen and active: in front, so written.
        SHOWN.store(true, Ordering::SeqCst);
        ACTIVE.store(true, Ordering::SeqCst);
        assert!(settle(Some(&dir), true));
        assert!(running.exists());
        // The app switcher from Yard: inactive, still shown. Removed as it goes inactive.
        SHOWN.store(true, Ordering::SeqCst);
        ACTIVE.store(false, Ordering::SeqCst);
        assert!(!settle(Some(&dir), true));
        assert!(!running.exists());
        // A frame drawn while inactive, long after the last write, writes nothing.
        tick_at(&dir, FRONT.load(Ordering::SeqCst), far);
        assert!(!running.exists());
        // Hidden and shown again while still inactive: still nothing.
        SHOWN.store(false, Ordering::SeqCst);
        assert!(!settle(Some(&dir), true));
        SHOWN.store(true, Ordering::SeqCst);
        assert!(!settle(Some(&dir), true));
        tick_at(&dir, FRONT.load(Ordering::SeqCst), far);
        assert!(!running.exists());
        // Active again: written again, with the launch's mark.
        ACTIVE.store(true, Ordering::SeqCst);
        assert!(settle(Some(&dir), true));
        let text = std::fs::read_to_string(&running).unwrap();
        assert!(text.contains("build: 0.1.0 (test)"), "{text}");
        // The Mac keeps it behind another window, as before.
        ACTIVE.store(false, Ordering::SeqCst);
        assert!(settle(Some(&dir), false));
        assert!(running.exists());
        SHOWN.store(false, Ordering::SeqCst);
        ACTIVE.store(true, Ordering::SeqCst);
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
            reports(&dir).is_empty(),
            "an end in the background is not reported"
        );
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
            // The hook writes the panic, then the caught unwind leaves the child to exit 0.
            "real_panic" => {
                let caught = std::panic::catch_unwind(|| panic!("boom from the test"));
                std::process::exit(if caught.is_err() { 0 } else { 1 })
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
        let report = only_report(&dir);
        assert!(report.contains("called exit() without a quit"));
    }

    #[test]
    fn a_process_that_vanishes_in_front_is_reported_as_an_end_from_outside() {
        let dir = child("proc-vanish", "vanish");
        assert!(dir.join(RUNNING).exists());
        assert!(!dir.join(EXIT).exists() && !dir.join(PANIC).exists());
        collect(&dir);
        let report = only_report(&dir);
        assert!(report.contains("ended from outside while in front"));
    }

    #[test]
    fn a_kill_in_front_is_reported_with_the_device_memory_screen_and_run_time() {
        let dir = child("proc-killed", "killed");
        assert!(dir.join(RUNNING).exists());
        collect(&dir);
        let report = only_report(&dir);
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
            .find(|(_, u, _)| u.ends_with("/api/app-reports"))
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(body).unwrap();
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
    fn a_marker_names_its_installed_copy_and_it_reads_back() {
        let mark = Mark {
            build: "0.2.0 (abc)".into(),
            launched: 1_000,
            platform: "test".into(),
            copy: Some("/old/Yard inode 7 modified 1".into()),
        };
        let reading = Reading {
            footprint: None,
            screen: "",
            at: 1_500,
        };
        let text = marker(&mark, &reading);
        assert!(
            text.contains("\ncopy: /old/Yard inode 7 modified 1\n"),
            "{text}"
        );
        let read = Running::parse(&text);
        assert_eq!(read.copy.as_deref(), Some("/old/Yard inode 7 modified 1"));
        // Written by a launch that found another copy, the report says so first.
        let report = describe(
            None,
            None,
            Some(&text),
            Some("/new/Yard inode 8 modified 2"),
        )
        .unwrap();
        assert!(
            report.starts_with("The app was installed again"),
            "{report}"
        );
        // The same copy, no line.
        let same = describe(
            None,
            None,
            Some(&text),
            Some("/old/Yard inode 7 modified 1"),
        )
        .unwrap();
        assert!(!same.contains("installed again"), "{same}");
    }

    #[test]
    fn a_marker_reads_back_with_its_device_memory_screen_and_run_time() {
        let mark = Mark {
            build: "0.2.0 (abc)".into(),
            launched: 1_000,
            platform: "iOS, device iPhone15,2, OS 18.2".into(),
            copy: None,
        };
        let reading = Reading {
            footprint: Some(1_500 * 1024 * 1024),
            screen: "Thread",
            at: 1_000 + 3_723_000,
        };
        let text = describe(None, None, Some(&marker(&mark, &reading)), None).unwrap();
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
        assert!(reports(&dir).is_empty());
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
        let report = only_report(&dir);
        assert!(report.starts_with("The app panicked.") && report.contains("boom in a worker"));
    }

    #[test]
    fn a_report_is_not_posted_on_the_route_of_the_owners_messages() {
        let dir = scratch("not_the_owner");
        std::fs::write(dir.join(REPORT), "The app panicked.").unwrap();
        let fake = Fake::console();
        assert!(send(&fake, ORIGIN, &dir));
        let owners: Vec<String> = fake
            .written()
            .into_iter()
            .map(|(_, url, _)| url)
            .filter(|url| url.ends_with("/api/topics"))
            .collect();
        assert!(
            owners.is_empty(),
            "the report is posted as the owner's message: {owners:?}"
        );
    }
}
