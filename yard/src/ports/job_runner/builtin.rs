//! A model job on a `builtin` harness (`docs/design/harness.md`, section 1):
//! `yard supervise --builtin` starts and holds the harness through the
//! `harness` crate, in place of running `delegate run`.
//!
//! In the job dir, beside what every supervisor writes:
//! - `session`: the harness's session id, written when the stream first
//!   shows it. A resume reads it from the job it continues.
//! - `events.jsonl`: one line per event of the session log
//!   (`docs/design/harness.md`, section 3): `told`, `said`, `tool`,
//!   `compacted`, `usage` (what each turn of the model added: its first
//!   count, then the growth of a repeat of its message, so the lines sum to
//!   the run's usage) and `end`, with the outcome and the harness's own
//!   message. Each line's secrets are removed before it is written
//!   ([`crate::session_log`]); a line that removed any says how many in
//!   `removed`. The worker sends the lines to `yardd`.
//! - `record.json`: the result, in the shape of `delegate`'s record, so the
//!   runner reads both paths alike, with the run's harness facts under
//!   `/yard`.
//! - `ctl`: a Unix socket the supervisor listens on while the harness runs.
//!   A line `stop` stops the run; `send <text>` answers `sent`, `held` or
//!   `ended`.
//!
//! The harness's own error or limit message goes to `stderr` as it is, and
//! to the `end` event with its secrets removed: unredacted text is never
//! written to the other files.
//!
//! The harness gets `DELEGATE_JOB_ID` and `DELEGATE_JOB_CHAIN`, set to the
//! job's key: the older ticket tools refuse to run where they are set, as
//! they do under `delegate`.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use harness::{Ended, Event, Finished, Handle};
use serde_json::{Value, json};

use super::live::{ORDER, Order};
use super::supervise::{self, LEASE_CHECK, LOST, STOPPED, TIMED_OUT};
use crate::session_log;

/// The file the result is kept in.
pub const RECORD: &str = "record.json";
/// The file the harness's session id is kept in.
pub const SESSION: &str = "session";
/// The file the run's events are appended to.
pub const EVENTS: &str = "events.jsonl";
/// The socket the supervisor listens on.
pub const CTL: &str = "ctl";
/// Between the stop signal and the kill.
const GRACE: Duration = Duration::from_secs(10);

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// Run the job in `dir` on its builtin harness and return how it ended, as
/// `exit` records it: `0` when the harness ran to its end (the record
/// says how it went), [`TIMED_OUT`], [`LOST`] or [`STOPPED`].
pub fn run(dir: &Path, lease: Option<&Path>, job_timeout: Option<Duration>) -> io::Result<String> {
    let text = fs::read_to_string(dir.join(ORDER))?;
    let order: Order = serde_json::from_str(&text).map_err(|e| invalid(format!("{ORDER}: {e}")))?;
    let picked = order
        .harness
        .as_ref()
        .filter(|h| h.builtin)
        .ok_or_else(|| invalid("the order names no builtin harness".into()))?;
    let driver = harness::Driver::named(&picked.name)
        .ok_or_else(|| invalid(format!("yard has no driver for harness {:?}", picked.name)))?;
    let resume = match &order.resume {
        Some(from) => {
            let path = dir.with_file_name(from).join(SESSION);
            let id = fs::read_to_string(&path)
                .map_err(|e| invalid(format!("{}: {e}", path.display())))?;
            Some(id.trim().to_string())
        }
        None => None,
    };
    let key = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let spec = harness::Spec {
        driver,
        program: picked.program.clone(),
        cwd: order.worktree.clone(),
        model: picked.model.clone(),
        effort: picked.effort.clone(),
        prompt: fs::read_to_string(dir.join("prompt.md"))?,
        env: vec![
            ("DELEGATE_JOB_ID".into(), key.clone()),
            ("DELEGATE_JOB_CHAIN".into(), key),
        ],
        resume,
        idle: Duration::from_secs(picked.idle_secs),
        tool_idle: Duration::from_secs(picked.tool_idle_secs),
        deadline: job_timeout.map(|limit| Instant::now() + limit),
        grace: GRACE,
    };
    File::create(dir.join("stdout"))?;
    File::create(dir.join("stderr"))?;
    let mut events = OpenOptions::new()
        .append(true)
        .create(true)
        .open(dir.join(EVENTS))?;

    let mut log = writer(&order, picked)?;

    let handle = Handle::default();
    let lost = Arc::new(AtomicBool::new(false));
    if let Some(lease) = lease {
        let (lease, handle, lost) = (lease.to_path_buf(), handle.clone(), Arc::clone(&lost));
        thread::spawn(move || {
            loop {
                if supervise::lease_past(&lease) {
                    lost.store(true, Ordering::SeqCst);
                    handle.stop();
                    return;
                }
                thread::sleep(LEASE_CHECK);
            }
        });
    }
    listen(dir, &handle);

    let session = dir.join(SESSION);
    // The first write that failed, such as for a full disk: the run goes on
    // so its usage is kept, but it does not end as a success, since a
    // resume would find no session or an account short of turns.
    let mut unwritten: Option<io::Error> = None;
    let finished = harness::run(&spec, &handle, &mut |event| {
        if let Event::Session(id) = event
            && let Err(error) = supervise::write_atomic(&session, id)
        {
            unwritten.get_or_insert(error);
        }
        if let Some(line) = log.line(event, now_ms())
            && let Err(error) = writeln!(events, "{line}")
        {
            unwritten.get_or_insert(error);
        }
    });
    let _ = fs::remove_file(dir.join(CTL));

    let lost = lost.load(Ordering::SeqCst);
    let mut errors = finished.last.stderr.clone();
    if let Some(error) = &finished.last.error {
        errors.push_str(&format!("\n{error}\n"));
    }
    let limit = job_timeout.unwrap_or_default();
    let note = match finished.last.ended {
        Ended::Exited => None,
        Ended::Stopped if lost => {
            Some("\nyard: the host's lease with yardd ended, so the job was stopped\n".to_string())
        }
        Ended::Stopped => Some("\nyard: the job was stopped\n".to_string()),
        Ended::Idle => Some(format!(
            "\nyard: the harness gave no output for {} s and was stopped\n",
            picked.idle_secs
        )),
        Ended::ToolIdle => Some(format!(
            "\nyard: a tool gave no output for {} s and the harness was stopped\n",
            picked.tool_idle_secs
        )),
        Ended::TimedOut => Some(format!("\n{}", supervise::timeout_note(limit))),
    };
    if let Some(note) = &note {
        errors.push_str(note);
    }
    supervise::append(&dir.join("stderr"), &errors)?;
    supervise::write_atomic(
        &dir.join(RECORD),
        &record(&finished, &picked.name).to_string(),
    )?;
    let outcome = json!({"status": finished.status, "ended": ended_name(finished.last.ended),
        "limit": finished.last.limit, "retries": finished.retries});
    let end = log.end(now_ms(), outcome, finished.last.error.as_deref());
    if let Err(error) = writeln!(events, "{end}") {
        unwritten.get_or_insert(error);
    }
    let ended = match finished.last.ended {
        Ended::Stopped if lost => LOST.to_string(),
        Ended::Stopped => STOPPED.to_string(),
        Ended::TimedOut => {
            let note = supervise::timeout_note(limit);
            supervise::write_atomic(&dir.join(TIMED_OUT), &note)?;
            TIMED_OUT.to_string()
        }
        _ => "0".to_string(),
    };
    match unwritten {
        Some(error) if ended == "0" => Err(io::Error::new(
            error.kind(),
            format!("the job's own files could not be written: {error}"),
        )),
        _ => Ok(ended),
    }
}

/// The writer of the job's events: `[session_log]` as the order carries
/// it, every secret value of the environment the harness runs with, and the
/// home directory of the job's user.
fn writer(order: &Order, picked: &super::live::HarnessOrder) -> io::Result<session_log::Writer> {
    // `vars` would panic on a value that is not UTF-8: such a one is skipped.
    let own: Vec<(String, String)> = std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .collect();
    let mut secrets = session_log::secret_values(
        own.iter()
            .chain(order.env.iter())
            .map(|(name, value)| (name.as_str(), value.as_str())),
    );
    if let Some(token) = &order.token {
        secrets.push(token.0.clone());
    }
    let home = std::env::var("HOME").ok();
    let redactor = session_log::Redactor::new(&picked.session_log, secrets, home)
        .map_err(|e| invalid(format!("[session_log] remove: {e}")))?;
    Ok(session_log::Writer::new(
        redactor,
        picked.session_log.clone(),
    ))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

fn ended_name(ended: Ended) -> &'static str {
    match ended {
        Ended::Exited => "exited",
        Ended::Stopped => "stopped",
        Ended::Idle => "idle",
        Ended::ToolIdle => "tool_idle",
        Ended::TimedOut => "timeout",
    }
}

/// The result in `delegate`'s record shape. Its text is the final text
/// alone: the harness's error message is never in it.
fn record(finished: &Finished, harness: &str) -> Value {
    let usage = &finished.usage;
    json!({
        "status": finished.status,
        "result": {
            "status": finished.status,
            "text": finished.last.text,
            "usage": {
                "inputTokens": usage.input,
                "outputTokens": usage.output,
                "cacheReadTokens": usage.cache_read,
                "cacheWriteTokens": usage.cache_write,
            },
            "costUsd": finished.cost_usd,
            "costEstimated": finished.cost_estimated,
        },
        "yard": {
            "sessionId": finished.last.session_id,
            "harness": harness,
            "harnessVersion": finished.last.version,
            "modelReported": finished.last.model,
            "retries": finished.retries,
        },
    })
}

/// Listen on `ctl` for the run's life. A socket that cannot be made, such
/// as for a path too long for one, is noted in `stderr`: the runner then
/// stops the job by its session, as for a check.
fn listen(dir: &Path, handle: &Handle) {
    let path = dir.join(CTL);
    let _ = fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(listener) => listener,
        Err(error) => {
            let note = format!("yard: no {CTL} socket at {}: {error}\n", path.display());
            let _ = supervise::append(&dir.join("supervise.log"), &note);
            return;
        }
    };
    let handle = handle.clone();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut line = String::new();
            let mut reader = BufReader::new(&stream);
            if reader.read_line(&mut line).is_err() {
                continue;
            }
            let answer = match line.trim_end().split_once(' ') {
                _ if line.trim_end() == "stop" => {
                    handle.stop();
                    "stopping"
                }
                Some(("send", text)) => match handle.send(text) {
                    harness::Sent::Sent => "sent",
                    harness::Sent::Held => "held",
                    harness::Sent::Ended => "ended",
                },
                _ => "unknown",
            };
            let _ = writeln!(&stream, "{answer}");
        }
    });
}

/// Ask the supervisor of the job in `dir` to stop its run. False when it
/// does not answer.
pub fn stop(dir: &Path) -> bool {
    let Ok(stream) = UnixStream::connect(dir.join(CTL)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    if writeln!(&stream, "stop").is_err() {
        return false;
    }
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line).is_ok() && line.trim() == "stopping"
}

/// Input plus output over the turns the job has reported so far.
pub fn tokens_so_far(dir: &Path) -> Option<u64> {
    let text = fs::read_to_string(dir.join(EVENTS)).ok()?;
    let mut total = None;
    for line in text.lines() {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if event["kind"] == "usage" {
            let count = |field: &str| event[field].as_u64().unwrap_or(0);
            total = Some(total.unwrap_or(0) + count("input") + count("output"));
        }
    }
    total
}

/// The whole lines of the `events.jsonl` in `dir` from line `from` on: at
/// least one, and no more once `max` bytes are read, and whether none
/// follow them. A line still being written, with no newline yet, is left
/// for the next read; one that is not JSON keeps its number as an
/// `unreadable` event. No file is no lines.
pub fn read_events(dir: &Path, from: u64, max: u64) -> io::Result<(Vec<Value>, bool)> {
    let text = match fs::read(dir.join(EVENTS)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error),
    };
    let whole = text
        .iter()
        .rposition(|b| *b == b'\n')
        .map_or(0, |at| at + 1);
    let mut lines = Vec::new();
    let mut bytes = 0u64;
    let complete = text[..whole].split_inclusive(|b| *b == b'\n');
    for line in complete.skip(usize::try_from(from).unwrap_or(usize::MAX)) {
        if !lines.is_empty() && bytes >= max {
            return Ok((lines, false));
        }
        bytes += line.len() as u64;
        let line = &line[..line.len() - 1];
        lines.push(
            serde_json::from_slice(line)
                .unwrap_or_else(|_| json!({"kind": "unreadable", "text": ""})),
        );
    }
    Ok((lines, true))
}

/// The result `run` kept, when it has written one.
pub fn read_record(dir: &Path) -> Option<Value> {
    let text = fs::read_to_string(dir.join(RECORD)).ok()?;
    serde_json::from_str(&text).ok()
}

/// The session id the job in `dir` ran, when its stream showed one.
pub fn session(dir: &Path) -> Option<String> {
    let id = fs::read_to_string(dir.join(SESSION)).ok()?;
    let id = id.trim();
    (!id.is_empty()).then(|| id.to_string())
}
