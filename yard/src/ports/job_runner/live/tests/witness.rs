//! What a failed live test leaves behind: the job dir's files in the order
//! they were last written, with the time each was written, the session's
//! standard error, the supervisor's log (the job_runner's own errors) and the last session events. A
//! test that waits on a job holds a [`Witness`] for its dir, so a failure
//! shows why the job did not get where the test waited for it, not only
//! that the wait ran out.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::ports::job_runner::builtin::{CTL, EVENTS, SESSION};
use crate::testing::wait::wait_until;

/// The last lines of the events file a report shows.
const LAST_EVENTS: usize = 20;

/// Prints [`report`] for its dir when it is dropped while the test panics.
/// Declare it after the test's `Setup`, so it is dropped first, while the
/// dir is still there.
pub(super) struct Witness {
    dir: PathBuf,
}

impl Witness {
    pub(super) fn new(dir: PathBuf) -> Witness {
        Witness { dir }
    }
}

impl Drop for Witness {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("{}", report(&self.dir));
        }
    }
}

/// Wait until the job's supervisor has its `ctl` and the session has begun.
pub(super) fn wait_for_session(dir: &Path) {
    let what = format!(
        "a session and its ctl (see {})",
        dir.join("supervise.log").display()
    );
    wait_until(&what, || {
        dir.join(SESSION).exists() && dir.join(CTL).exists()
    });
}

/// The job dir at `dir` as a reader of a failed run needs it.
pub(super) fn report(dir: &Path) -> String {
    let mut out = format!("--- job dir {}\n", dir.display());
    let Ok(entries) = fs::read_dir(dir) else {
        out.push_str("(no job dir)\n");
        return out;
    };
    let mut written: Vec<(SystemTime, String)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let at = entry.metadata().ok()?.modified().ok()?;
            Some((at, entry.file_name().to_string_lossy().into_owned()))
        })
        .collect();
    written.sort();
    let first = written.first().map(|(at, _)| *at);
    for (at, name) in &written {
        let ms = first
            .and_then(|first| at.duration_since(first).ok())
            .unwrap_or_default()
            .as_millis();
        out.push_str(&format!("  +{ms} ms {name}\n"));
    }
    for name in [SESSION, CTL] {
        if !dir.join(name).exists() {
            out.push_str(&format!("  (no {name})\n"));
        }
    }
    out.push_str(&tail(
        dir,
        "supervise.log",
        "job_runner events (supervise.log)",
    ));
    for name in ["stderr", "exit", "timeout", "stdout"] {
        if let Ok(text) = fs::read_to_string(dir.join(name)) {
            out.push_str(&format!("--- {name}\n{}\n", text.trim_end()));
        }
    }
    out.push_str(&tail(dir, EVENTS, "session events (events.jsonl)"));
    out
}

/// The last [`LAST_EVENTS`] lines of `name` under `label`; says so when the
/// file is missing or empty, so a startup that wrote nothing is shown as that.
fn tail(dir: &Path, name: &str, label: &str) -> String {
    let text = fs::read_to_string(dir.join(name)).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return format!("--- {label}: none written\n");
    }
    let from = lines.len().saturating_sub(LAST_EVENTS);
    format!(
        "--- last {} of {} {label}\n{}\n",
        lines.len() - from,
        lines.len(),
        lines[from..].join("\n")
    )
}

#[test]
fn a_report_lists_the_files_and_shows_the_stderr_and_the_last_events() {
    let dir = crate::testing::temp_path("witness");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("stderr"), "the harness gave no output\n").unwrap();
    let events: Vec<String> = (0..30).map(|n| format!("{{\"n\":{n}}}")).collect();
    fs::write(dir.join(EVENTS), events.join("\n")).unwrap();

    let bare = report(&dir);
    fs::write(dir.join("supervise.log"), "yard supervise: lock taken\n").unwrap();
    let report = report(&dir);
    let _ = fs::remove_dir_all(&dir);
    assert!(
        bare.contains("job_runner events (supervise.log): none written"),
        "{bare}"
    );
    assert!(
        report
            .contains("last 1 of 1 job_runner events (supervise.log)\nyard supervise: lock taken"),
        "{report}"
    );
    assert!(report.contains(" ms stderr\n"), "{report}");
    assert!(report.contains("(no session)"), "{report}");
    assert!(report.contains("(no ctl)"), "{report}");
    assert!(
        report.contains("--- stderr\nthe harness gave no output\n"),
        "{report}"
    );
    assert!(
        report.contains("last 20 of 30 session events (events.jsonl)"),
        "{report}"
    );
    assert!(
        report.contains("{\"n\":10}") && !report.contains("{\"n\":9}"),
        "{report}"
    );
}
