//! Supervised hub client for the Fiber door.
//!
//! Copied from aakshintala/switchyard `delegate/src/backends/fiber/hub.rs`
//! at commit c974031163a213145c8680db1ac68073eff773ad, without its tests and
//! their seam (a test clock and pause points); the contract tests in
//! `tests/fiber.rs` drive it against a fake hub instead. Changed: the
//! imports, the version text of a `hub_hello` mismatch, `fiber_home_from`,
//! which reads a `FIBER_HOME` the caller gives, and the compactions a
//! progress snapshot carries.
//!
//! A program that drives sessions is a client of the hub: it connects to
//! `<FIBER_HOME>/run/hub`, starts a supervised session, drives it with the
//! driver commands and ends it with `close`, reading `fiber_exited` as the
//! verdict. Socket reads are polled in `poll_slice` slices against the
//! `Bounds` totals for the run; all writes go through one locked writer
//! with a per-sequence write deadline. A second thread can stop the run
//! with `kill` or `cancel`: one `close now` goes out (re-subscribing at
//! `summary` when the connection holds no subscription, retried once after
//! `stream_closed`), and the run ends when the stop wait passes or the
//! verdict arrives first.

use super::{BackendResult, EventFn, HubEvent as Event, ProgressSnapshotRaw};
use super::{finish, handle_line};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// A socket path is limited to 103 bytes on macOS.
const MAX_SOCKET_PATH: usize = 103;

/// Fixed closing sentence on every error text the client builds, so no text
/// the client builds ever ends in a hub or model `STATUS:` line.
const FIXED: &str = "The run ended without a verdict.";

fn crash_text(body: String) -> String {
    format!("{body}\n{FIXED}")
}

const ACK_WAIT: Duration = Duration::from_secs(30);
const TURN_START_WAIT: Duration = Duration::from_secs(120);
const STOP_WAIT: Duration = Duration::from_secs(10);
const POLL_SLICE: Duration = Duration::from_millis(200);
const WRITE_DEADLINE: Duration = Duration::from_secs(5);

/// Reconnect attempts and their delays follow the hub restart behavior in
/// `docs/invocation.md`, "Shutdown"; edit this one schedule to change them.
const RECONNECT_BACKOFF: [Duration; 3] = [
    Duration::from_millis(250),
    Duration::from_secs(1),
    Duration::from_secs(2),
];

/// Bounds for every wait in the run. Each bound is a total for its wait: a
/// line that arrives resets nothing. `turn_wait` is `None` by default, which
/// means unbounded, as with `wall_ms` elsewhere.
#[derive(Clone, Debug)]
pub struct Bounds {
    pub ack_wait: Duration,
    pub turn_start_wait: Duration,
    pub turn_wait: Option<Duration>,
    pub stop_wait: Duration,
    pub poll_slice: Duration,
    pub write_deadline: Duration,
}

impl Default for Bounds {
    fn default() -> Self {
        Bounds {
            ack_wait: ACK_WAIT,
            turn_start_wait: TURN_START_WAIT,
            turn_wait: None,
            stop_wait: STOP_WAIT,
            poll_slice: POLL_SLICE,
            write_deadline: WRITE_DEADLINE,
        }
    }
}

/// The OS rejects a zero socket timeout, so a zero bound becomes 1 ms.
fn clamp_bound(bound: Duration) -> Duration {
    bound.max(Duration::from_millis(1))
}

/// The writer side of the connection, shared with the control thread. One
/// lock per write sequence; the driver never holds it across a read.
#[derive(Debug)]
struct Shared {
    out: Mutex<Out>,
}

/// The run's clock.
fn now(_shared: &Shared) -> Instant {
    Instant::now()
}

#[derive(Clone, Debug)]
struct PendingCommand {
    id: String,
    line: String,
    resent: bool,
}

/// The writable half: one sequence at a time, one budget per sequence.
/// `writer` is set once the connect succeeds; `session_id` once the `start`
/// is answered; `subscribed` while the hub holds a subscription for this
/// connection.
#[derive(Debug)]
struct Out {
    writer: Option<UnixStream>,
    deadline: Duration,
    broken: bool,
    ended: bool,
    session_id: Option<String>,
    subscribed: bool,
    summary_sent: bool,
    summary_ids: Vec<String>,
    close_now_id: Option<String>,
    close_now_ids: Vec<String>,
    close_now_open: bool,
    pending: Vec<PendingCommand>,
    intent: Intent,
    stopping: bool,
    retried: bool,
    /// The client's turn has started and not completed: a steer may go out.
    steerable: bool,
    /// The ids of the steers sent: their answers are the client's own.
    steer_ids: Vec<String>,
}

/// What the control thread asked for: `Kill` upgrades a pending `Cancel`,
/// and the two differ only in the crash text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Intent {
    None,
    Cancel,
    Kill,
}

/// Why the run is stopping: a control-thread stop, or an expired phase
/// bound running the stop procedure as for `cancel` (R10).
#[derive(Clone, Copy, PartialEq, Eq)]
enum StopReason {
    Kill,
    Cancel,
    TurnStartWait,
    TurnWait,
}

/// A stop under way: the text is fixed at the deadline, while a `fiber_exited`
/// read before then still wins in the line handler (R3).
struct Stop {
    reason: StopReason,
    deadline: Instant,
}

/// One ack wait: which command is unanswered, and when the wait ends in a
/// crash (R10). The driver installs it in `Rest` around each `await_ack`.
#[derive(Clone, Copy)]
struct AckWait {
    what: &'static str,
    deadline: Instant,
}

/// The ids the driver knows at one pass: answers for these are the client's
/// own commands, never protocol errors. Rebuilt after every line read: a
/// retry or a control-thread `close now` mints ids mid-wait.
#[derive(Default)]
struct KnownIds {
    close_id: Option<String>,
    close_now_ids: Vec<String>,
    summary_ids: Vec<String>,
    pending_ids: Vec<String>,
    resent_ids: Vec<String>,
    steer_ids: Vec<String>,
    stream_closed_pending: bool,
}

fn known_ids(rest: &Rest, shared: &Shared) -> KnownIds {
    let out = lock(&shared.out);
    KnownIds {
        close_id: rest.close_id.clone(),
        close_now_ids: out.close_now_ids.clone(),
        summary_ids: out.summary_ids.clone(),
        pending_ids: out
            .pending
            .iter()
            .map(|command| command.id.clone())
            .collect(),
        resent_ids: out
            .pending
            .iter()
            .filter(|command| command.resent)
            .map(|command| command.id.clone())
            .collect(),
        steer_ids: out.steer_ids.clone(),
        stream_closed_pending: rest.stream_closed_deadline.is_some(),
    }
}

/// The one way to lock `Out`: a poisoned lock is the last holder's panic,
/// not this caller's, so the guard is recovered instead of panicking.
fn lock(mutex: &Mutex<Out>) -> MutexGuard<'_, Out> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Time left in a write budget started at `start`: `None` once spent. A
/// zero remainder is spent too: the OS rejects a zero socket timeout.
fn remaining(start: Instant, now: Instant, budget: Duration) -> Option<Duration> {
    match start
        .checked_add(budget)
        .and_then(|end| end.checked_duration_since(now))
    {
        Some(left) if !left.is_zero() => Some(left),
        _ => None,
    }
}

impl Out {
    /// One line within the sequence budget started at `start`: before every
    /// `write` call the timeout is recomputed from the time left, so a hub
    /// that drains a few bytes at a time cannot hold the lock past one
    /// deadline. A spent budget, a missing writer, or any write error but an
    /// interruption marks the connection `broken` and fails. A write that
    /// fails may have written part of a line, so nothing is written to a
    /// `broken` connection again.
    fn write_line(&mut self, line: &str, start: Instant) -> bool {
        let mut buf: Vec<u8> = Vec::with_capacity(line.len() + 1);
        buf.extend_from_slice(line.as_bytes());
        buf.push(b'\n');
        let mut at = 0;
        while at < buf.len() {
            let Some(left) = remaining(start, Instant::now(), self.deadline) else {
                self.broken = true;
                return false;
            };
            enum Outcome {
                Wrote(usize),
                Retry,
                Fail,
            }
            let outcome = match self.writer.as_mut() {
                None => Outcome::Fail,
                Some(writer) => {
                    if writer.set_write_timeout(Some(left)).is_err() {
                        Outcome::Fail
                    } else {
                        match writer.write(&buf[at..]) {
                            Ok(0) => Outcome::Fail,
                            Ok(n) => Outcome::Wrote(n),
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => Outcome::Retry,
                            Err(_) => Outcome::Fail,
                        }
                    }
                }
            };
            match outcome {
                Outcome::Wrote(n) => at += n,
                Outcome::Retry => continue,
                Outcome::Fail => {
                    self.broken = true;
                    return false;
                }
            }
        }
        match self.writer.as_mut() {
            Some(writer) => {
                if writer.flush().is_err() {
                    self.broken = true;
                    return false;
                }
                true
            }
            None => {
                self.broken = true;
                false
            }
        }
    }

    /// One locked write sequence with one budget: `start` is taken once for
    /// every line, so a `summary` subscribe plus its `close now` share one
    /// deadline. Skips silently when the connection is `broken` or `ended`.
    fn write_lines(&mut self, lines: &[String]) -> bool {
        if self.broken || self.ended {
            return false;
        }
        let start = Instant::now();
        for line in lines {
            if !self.write_line(line, start) {
                return false;
            }
        }
        true
    }
}

impl Out {
    fn new(deadline: Duration) -> Self {
        Out {
            writer: None,
            deadline: clamp_bound(deadline),
            broken: false,
            ended: false,
            session_id: None,
            subscribed: false,
            summary_sent: false,
            summary_ids: Vec::new(),
            close_now_id: None,
            close_now_ids: Vec::new(),
            close_now_open: false,
            pending: Vec::new(),
            intent: Intent::None,
            stopping: false,
            retried: false,
            steerable: false,
            steer_ids: Vec::new(),
        }
    }

    /// One intent-checked locked write: the check and the write are one
    /// locked call, so no line goes out after the intent is set, after a
    /// `close now`, once stopping or ended, or on a broken connection.
    /// False stops the driver at once; the driver tells a failed intent
    /// write from a failed connection write by reading the intent.
    fn send_checked(&mut self, line: &str) -> bool {
        if self.intent != Intent::None
            || self.close_now_id.is_some()
            || self.stopping
            || self.ended
            || self.broken
        {
            return false;
        }
        self.write_lines(&[line.to_string()])
    }

    fn send_session_checked(&mut self, id: &str, line: &str) -> SendResult {
        if self.intent != Intent::None
            || self.close_now_id.is_some()
            || self.stopping
            || self.ended
            || self.broken
        {
            return SendResult::Skipped;
        }
        if self.write_lines(&[line.to_string()]) {
            self.pending.push(PendingCommand {
                id: id.to_string(),
                line: line.to_string(),
                resent: false,
            });
            SendResult::Sent
        } else {
            SendResult::Failed
        }
    }

    fn forget_pending(&mut self, id: &str) {
        self.pending.retain(|command| command.id != id);
    }

    fn resend_pending(&mut self, prompt_seen: Option<&str>, session_mode: bool) -> bool {
        let mut lines = Vec::with_capacity(self.pending.len());
        for command in &mut self.pending {
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&command.line) else {
                continue;
            };
            let name = value.get("command").and_then(|name| name.as_str());
            if session_mode && name == Some("add_directory") {
                continue;
            }
            // Turn mode resends an unanswered `add_directory` with its own id,
            // like `prompt` and `close`: a session rejects a repeat of an id
            // it accepted with `duplicate_command` (docs/invocation.md, "The
            // command line"). Session mode skips it above.
            if !matches!(
                name,
                Some("prompt") | Some("steer") | Some("close") | Some("add_directory")
            ) {
                continue;
            }
            if name == Some("prompt") && prompt_seen == Some(command.id.as_str()) {
                continue;
            }
            command.resent = true;
            lines.push(command.line.clone());
        }
        lines
            .iter()
            .all(|line| self.write_lines(std::slice::from_ref(line)))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SendResult {
    Sent,
    Failed,
    Skipped,
}

impl Shared {
    fn new(deadline: Duration) -> Self {
        Shared {
            out: Mutex::new(Out::new(deadline)),
        }
    }

    /// One best-effort `close now`. On a connection that holds no
    /// subscription it first sends a `summary` subscribe in the same locked
    /// write, then the `close now`, sharing one write budget; the hub
    /// dropped the subscription, so `close` alone would be rejected
    /// `not_subscribed` and the session would keep running. Runs at most
    /// once: a set `close_now_id`, an `ended` or a `broken` connection, or
    /// a run with no session to name all skip.
    fn close_now_once(&self) {
        let mut out = lock(&self.out);
        if out.close_now_id.is_some() || out.ended || out.broken {
            return;
        }
        let Some(session_id) = out.session_id.clone() else {
            return;
        };
        let mut lines = Vec::with_capacity(2);
        if !out.subscribed && !out.summary_sent {
            let summary_id = new_command_id();
            lines.push(subscribe_summary_command(&summary_id, &session_id));
            out.summary_ids.push(summary_id);
            out.summary_sent = true;
        }
        let close_id = new_command_id();
        let close_line = close_now_command(&close_id, &session_id);
        lines.push(close_line.clone());
        if !out.write_lines(&lines) {
            return;
        }
        out.close_now_ids.push(close_id.clone());
        out.pending.push(PendingCommand {
            id: close_id.clone(),
            line: close_line,
            resent: false,
        });
        out.close_now_id = Some(close_id);
        out.close_now_open = true;
    }

    /// The one retry of a `close now` (F4, R16): after a `not_subscribed`
    /// rejection, or a `stream_closed` read with the `close now` unanswered.
    /// Skips an already-sent `summary` subscribe (R19): the hub would reject
    /// a subscribe at the held level, F6 would report it as a crash, and the
    /// retry's `close now` would not run. Runs once; write errors are
    /// ignored (the connection goes `broken` inside).
    fn retry_close_now(&self) {
        let mut out = lock(&self.out);
        if out.retried || out.ended || out.broken {
            return;
        }
        out.retried = true;
        let Some(session_id) = out.session_id.clone() else {
            return;
        };
        let mut lines = Vec::with_capacity(2);
        if !out.subscribed && !out.summary_sent {
            let summary_id = new_command_id();
            lines.push(subscribe_summary_command(&summary_id, &session_id));
            out.summary_ids.push(summary_id);
            out.summary_sent = true;
        }
        let close_id = new_command_id();
        let close_line = close_now_command(&close_id, &session_id);
        lines.push(close_line.clone());
        out.close_now_ids.push(close_id.clone());
        out.pending.push(PendingCommand {
            id: close_id.clone(),
            line: close_line,
            resent: false,
        });
        out.close_now_id = Some(close_id);
        out.close_now_open = true;
        out.write_lines(&lines);
    }
}

/// What the driver does with one hub answer for a known id.
enum Answer {
    /// Not ours: a protocol error (or the row's own text) naming it.
    Unknown,
    /// Ours, answered: keep reading.
    Ignore,
    /// Our `close now` was rejected `not_subscribed`: the retry went out.
    Retried,
    /// Our command was rejected: fail naming it.
    Fail(String),
}

/// The `code` and `message` of a hub rejection, with S1's defaults.
fn reject_parts(value: &serde_json::Value) -> (String, String) {
    let payload = value.get("payload");
    (
        payload
            .and_then(|p| p.get("code"))
            .and_then(|c| c.as_str())
            .unwrap_or("unknown")
            .to_string(),
        payload
            .and_then(|p| p.get("message"))
            .and_then(|m| m.as_str())
            .unwrap_or("")
            .to_string(),
    )
}

fn stream_closed_text() -> String {
    crash_text("hub closed the stream (stream_closed)".to_string())
}

/// The crash when an ack wait expires (R10): the command, the session when
/// known (a session whose cleanup is still unconfirmed may still be
/// running), and no wait.
fn ack_crash(session: Option<&str>, what: &str) -> String {
    let mut text = format!("no answer to `{what}` within the ack bound");
    if let Some(id) = session {
        text += &format!(" for session {id}; the session may still be running");
    }
    crash_text(text)
}

/// The crash when a stop finds no `fiber_exited` within `stop_wait`, or when
/// a stop ends before any verdict can arrive (R2, R14). Kill and cancel
/// differ only in this text (R7). A session whose `close now` went
/// unconfirmed may still be running.
fn stop_crash(shared: &Shared, session: Option<String>, reason: StopReason) -> String {
    let base = match reason {
        StopReason::Kill => "killed by the caller",
        StopReason::Cancel => "cancelled by the caller",
        StopReason::TurnStartWait => {
            "no turn_started within the turn-start bound; no fiber_exited within the stop bound"
        }
        StopReason::TurnWait => {
            "no verdict within the turn bound; no fiber_exited within the stop bound"
        }
    };
    let confirmed = {
        let out = lock(&shared.out);
        out.close_now_id.is_some() && !out.close_now_open
    };
    let mut text = base.to_string();
    if let Some(id) = session
        && !confirmed
    {
        text += &format!(" Session {id} gave no verdict; the session may still be running");
    }
    crash_text(text)
}

fn intent_reason(shared: &Shared) -> StopReason {
    match lock(&shared.out).intent {
        Intent::Kill => StopReason::Kill,
        // Only the intent can fail the intent-checked writes below; a missing
        // intent there is unreachable, and cancel is the milder text.
        Intent::Cancel | Intent::None => StopReason::Cancel,
    }
}

/// Classify one hub answer for the close, close-now or summary ids the
/// driver knows: the same set in the ack waits and the live loop (N4), so a
/// late answer is never a protocol error. Side effects (clearing
/// `close_now_open`, the one retry) happen under the one lock here.
fn note_answer(
    kind: &str,
    cid: &str,
    value: &serde_json::Value,
    known: &KnownIds,
    shared: &Shared,
) -> Answer {
    if known.pending_ids.iter().any(|pending| pending == cid) {
        lock(&shared.out).forget_pending(cid);
    }
    // A steer's answer settles nothing here: a rejected one is never
    // reported given, and the message is held.
    if known.steer_ids.iter().any(|id| id == cid) {
        return Answer::Ignore;
    }
    if kind == "command_rejected"
        && known.resent_ids.iter().any(|resent| resent == cid)
        && reject_parts(value).0 == "duplicate_command"
    {
        let mut out = lock(&shared.out);
        if out.close_now_id.as_deref() == Some(cid) {
            out.close_now_open = false;
        }
        return Answer::Ignore;
    }
    if known.close_id.as_deref() == Some(cid) {
        if kind == "command_accepted" {
            return Answer::Ignore;
        }
        let (code, message) = reject_parts(value);
        return Answer::Fail(crash_text(format!("hub rejected close: {code}: {message}")));
    }
    if kind == "command_accepted" {
        let is_known = known.close_now_ids.iter().any(|id| id == cid)
            || known.summary_ids.iter().any(|id| id == cid);
        if !is_known {
            return Answer::Unknown;
        }
        let mut out = lock(&shared.out);
        if out.close_now_id.as_deref() == Some(cid) {
            out.close_now_open = false;
            if known.stream_closed_pending {
                return Answer::Fail(stream_closed_text());
            }
        }
        return Answer::Ignore;
    }
    let (code, message) = reject_parts(value);
    if known.summary_ids.iter().any(|id| id == cid) {
        return Answer::Fail(crash_text(format!(
            "hub rejected subscribe at summary: {code}: {message}"
        )));
    }
    if !known.close_now_ids.iter().any(|id| id == cid) {
        return Answer::Unknown;
    }
    let (current, retried, session) = {
        let out = lock(&shared.out);
        (
            out.close_now_id.as_deref() == Some(cid),
            out.retried,
            out.session_id.clone(),
        )
    };
    if !current {
        // Stale: superseded by the retry, which the hub answers next (R16).
        return Answer::Ignore;
    }
    if !retried && code == "not_subscribed" {
        shared.retry_close_now();
        return Answer::Retried;
    }
    if !retried {
        return Answer::Fail(crash_text(format!(
            "hub rejected close now: {code}: {message}"
        )));
    }
    let mut text = format!("hub rejected close now {cid}: {code}: {message}");
    if let Some(id) = session {
        text += &format!(" Session {id} gave no verdict; the session may still be running");
    }
    Answer::Fail(crash_text(text))
}

/// What went wrong reading one hub line: EOF or a read error means the
/// connection is lost. Hub lines carry no cap, only client lines do: the hub
/// is local, so a line is read to its newline whatever its size.
#[derive(Debug, PartialEq)]
enum ReadErr {
    Lost(String),
}

/// What one fill of the read buffer found: a whole line, or a quiet socket
/// with the bytes so far kept in the caller's buffer.
#[derive(Debug)]
enum Read {
    Line(Vec<u8>),
    Pending,
}

/// What one poll of the socket found: a whole line, a quiet slice, or a
/// lost connection. Partial bytes survive a quiet slice and complete on a
/// later poll, so a line is never split or lost across `Tick`s.
#[derive(Debug)]
enum Next {
    Line(Vec<u8>),
    Tick,
    Lost,
}

/// Read one hub line into `partial`, keeping bytes across polls. A read
/// timeout (`WouldBlock` or `TimedOut`) keeps what arrived and reports
/// `Pending`; an interruption retries; EOF or any other error loses the
/// connection, as `read_line` always did. Bytes that keep arriving without a
/// newline yield too: once `budget` has passed since the call started, the
/// bytes so far stay in `partial` and the call reports `Pending`, so a
/// continuously trickling unfinished line cannot hold the caller past one
/// poll slice and the phase bounds still run.
fn read_line_into<R: BufRead>(
    reader: &mut R,
    partial: &mut Vec<u8>,
    budget: Duration,
) -> Result<Read, ReadErr> {
    read_line_into_at(reader, partial, budget, Instant::now)
}

/// The clock-injected core of `read_line_into`: the production caller passes
/// the wall clock, so behavior is unchanged; the yield test passes its manual
/// clock, so the budget proof advances time per fill instead of sleeping for
/// a real bound.
fn read_line_into_at<R: BufRead>(
    reader: &mut R,
    partial: &mut Vec<u8>,
    budget: Duration,
    clock: impl Fn() -> Instant,
) -> Result<Read, ReadErr> {
    enum Found {
        Done(usize),
        More(usize),
    }
    let start = clock();
    loop {
        let next = match reader.fill_buf() {
            Ok([]) => {
                return Err(ReadErr::Lost("connection closed".to_string()));
            }
            Ok(buf) => match buf.iter().position(|&b| b == b'\n') {
                Some(nl) => {
                    partial.extend_from_slice(&buf[..nl]);
                    Found::Done(nl + 1)
                }
                None => {
                    partial.extend_from_slice(buf);
                    Found::More(buf.len())
                }
            },
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                return Ok(Read::Pending);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(ReadErr::Lost(e.to_string())),
        };
        match next {
            Found::Done(n) => {
                reader.consume(n);
                return Ok(Read::Line(std::mem::take(partial)));
            }
            Found::More(n) => {
                reader.consume(n);
                if clock().saturating_duration_since(start) >= budget {
                    return Ok(Read::Pending);
                }
            }
        }
    }
}

/// First 80 bytes of a line, for `protocol error` crash texts.
fn first80(raw: &[u8]) -> String {
    String::from_utf8_lossy(&raw[..raw.len().min(80)]).into_owned()
}

/// An open hub connection: the reader owns the socket, the writer lives
/// in the shared `Out`. Reads stay on the calling thread; every write
/// sequence locks `Out`. `partial` keeps the bytes of an unfinished line
/// across `Tick`s.
#[derive(Debug)]
struct HubConn {
    reader: BufReader<UnixStream>,
    partial: Vec<u8>,
    shared: Arc<Shared>,
    /// The hub's `fiber_version`, from its hello.
    fiber_version: Option<String>,
}

/// Connect to the hub socket, read `hub_hello` and return the connection.
/// The hello wait is the one poll in this task: each slice is `poll_slice`
/// long and the whole wait is `ack_wait`. A version mismatch names the
/// hub's `fiber_version` in the error text.
fn connect(socket_path: &Path, bounds: &Bounds, shared: Arc<Shared>) -> Result<HubConn, String> {
    let show = socket_path.display().to_string();
    let stream = UnixStream::connect(socket_path)
        .map_err(|e| crash_text(format!("cannot connect to hub socket {show}: {e}")))?;
    let writer = stream
        .try_clone()
        .map_err(|e| crash_text(format!("cannot clone hub socket {show}: {e}")))?;
    let mut conn = HubConn {
        reader: BufReader::new(stream),
        partial: Vec::new(),
        shared,
        fiber_version: None,
    };
    let deadline = now(&conn.shared) + clamp_bound(bounds.ack_wait);
    let raw = loop {
        match conn.next_line(bounds.poll_slice) {
            Next::Line(raw) => break raw,
            Next::Tick => {
                if now(&conn.shared) >= deadline {
                    return Err(crash_text(format!(
                        "no hub_hello within the ack bound from {show}"
                    )));
                }
            }
            Next::Lost => {
                return Err(crash_text(format!(
                    "cannot read hub_hello from {show}: connection lost"
                )));
            }
        }
    };
    // Later reads block, so the poll timeout comes off before the run
    // continues. The driver poll in T3 sets it again on every poll.
    let _ = conn.reader.get_ref().set_read_timeout(None);
    let hello: serde_json::Value = serde_json::from_slice(&raw).map_err(|_| {
        crash_text(format!(
            "protocol error: first hub line is not JSON: {}",
            first80(&raw)
        ))
    })?;
    let kind = hello.get("kind").and_then(|k| k.as_str()).unwrap_or("");
    if kind != "hub_hello" {
        return Err(crash_text(format!(
            "protocol error: first hub line is not hub_hello (kind {kind:?}): {}",
            first80(&raw)
        )));
    }
    let version = hello.get("schema_version");
    if version.and_then(|v| v.as_i64()) != Some(1) {
        let seen = version
            .map(|v| v.to_string())
            .unwrap_or_else(|| "missing".to_string());
        let fiber_version = hello_fiber_version(&hello).unwrap_or("unknown");
        return Err(crash_text(format!(
            "the hub speaks schema_version {seen}; yard reads 1; fiber_version {fiber_version}"
        )));
    }
    conn.fiber_version = hello_fiber_version(&hello).map(String::from);
    {
        let mut out = lock(&conn.shared.out);
        out.writer = Some(writer);
        out.broken = false;
        out.subscribed = false;
        out.summary_sent = false;
    }
    Ok(conn)
}

fn hello_fiber_version(hello: &serde_json::Value) -> Option<&str> {
    hello
        .get("payload")
        .and_then(|p| p.get("fiber_version"))
        .and_then(|v| v.as_str())
        .or_else(|| hello.get("fiber_version").and_then(|v| v.as_str()))
        .filter(|v| !v.is_empty())
}

/// `FIBER_HOME` when it is set and absolute, `<homedir>/.fiber` when it is
/// unset. An empty, relative or non-UTF-8 value is an error naming
/// `FIBER_HOME`, with no `~/.fiber` fallback. Read with `var_os`, so a
/// non-UTF-8 value is the error and never reads as unset.
pub fn fiber_home() -> Result<PathBuf, String> {
    fiber_home_from(std::env::var_os("FIBER_HOME"))
}

/// `fiber_home` for a given `FIBER_HOME` value: the job's own when its
/// environment sets one.
pub fn fiber_home_from(value: Option<std::ffi::OsString>) -> Result<PathBuf, String> {
    match value {
        None => Ok(super::homedir().join(".fiber")),
        Some(v) if v.is_empty() => {
            Err("FIBER_HOME is set but empty; set it to an absolute path or unset it".to_string())
        }
        Some(v) => {
            let Some(s) = v.to_str() else {
                return Err(
                    "FIBER_HOME is set but not valid UTF-8; set it to an absolute path or unset it"
                        .to_string(),
                );
            };
            let path = PathBuf::from(s);
            if path.is_absolute() {
                Ok(path)
            } else {
                Err(format!(
                    "FIBER_HOME is relative ({s}); set it to an absolute path or unset it"
                ))
            }
        }
    }
}

/// `<fiber_home>/run/hub`, failing when the socket path passes the
/// 103-byte limit macOS sets.
pub fn hub_socket_path(fiber_home: &Path) -> Result<PathBuf, String> {
    let path = fiber_home.join("run/hub");
    let len = path.to_string_lossy().len();
    if len > MAX_SOCKET_PATH {
        return Err(format!(
            "FIBER_HOME socket path is {len} bytes, over the 103-byte limit: {}",
            path.display()
        ));
    }
    Ok(path)
}

/// A client-minted command id: `c_` plus 16 lowercase hex from
/// `random_uuid`. A collision between two ids in one run is accepted.
fn new_command_id() -> String {
    let hex: String = crate::process::random_uuid()
        .chars()
        .filter(|c| *c != '-')
        .take(16)
        .collect();
    format!("c_{hex}")
}

/// Exact driver-command bytes. `start` carries no `session_id` and no
/// content; `subscribe`, `prompt` and `close` name the session. No `cancel`
/// or `reply` builder exists: the client never sends them. `env` is
/// `start`'s list of `NAME=value` pairs the hub sets in the session's tool
/// environment (Fiber's `docs/invocation.md`, "A session's environment"),
/// sent only when not empty.
fn start_command_with_overrides(
    id: &str,
    workspace: &str,
    model: &str,
    overrides: &[String],
    env: &[String],
) -> String {
    let mut args = serde_json::Map::new();
    args.insert("workspace".to_string(), workspace.into());
    if !model.is_empty() {
        args.insert("model".to_string(), model.into());
    }
    args.insert("supervised".to_string(), true.into());
    if !overrides.is_empty() {
        args.insert("overrides".to_string(), serde_json::json!(overrides));
    }
    if !env.is_empty() {
        args.insert("env".to_string(), serde_json::json!(env));
    }
    serde_json::json!({
        "id": id,
        "command": "start",
        "args": args,
    })
    .to_string()
}

fn subscribe_command(id: &str, session_id: &str) -> String {
    serde_json::json!({
        "id": id,
        "command": "subscribe",
        "session_id": session_id,
        "args": {"level": "full"},
    })
    .to_string()
}

/// The cleanup subscribe: same shape, but at `summary`, which reads no log
/// and adds nothing to `clients`.
fn subscribe_summary_command(id: &str, session_id: &str) -> String {
    serde_json::json!({
        "id": id,
        "command": "subscribe",
        "session_id": session_id,
        "args": {"level": "summary"},
    })
    .to_string()
}

pub fn prompt_command(id: &str, session_id: &str, prompt: &str) -> String {
    serde_json::json!({
        "id": id,
        "command": "prompt",
        "session_id": session_id,
        "args": {"content": [{"type": "text", "text": prompt}]},
    })
    .to_string()
}

pub fn steer_command(id: &str, session_id: &str, prompt: &str) -> String {
    serde_json::json!({
        "id": id,
        "command": "steer",
        "session_id": session_id,
        "args": {"content": [{"type": "text", "text": prompt}]},
    })
    .to_string()
}

pub fn cancel_command(id: &str, session_id: &str) -> String {
    serde_json::json!({"id":id,"command":"cancel","session_id":session_id}).to_string()
}

/// Switches a session's thinking level at its next turn boundary
/// (docs/invocation.md, `model`); the model is named again, unchanged.
fn model_command(id: &str, session_id: &str, model: &str, thinking: &str) -> String {
    serde_json::json!({
        "id": id,
        "command": "model",
        "session_id": session_id,
        "args": {"model": model, "thinking": thinking},
    })
    .to_string()
}

fn add_directory_command(id: &str, session_id: &str, path: &str) -> String {
    serde_json::json!({
        "id": id,
        "command": "add_directory",
        "session_id": session_id,
        "args": {"path": path},
    })
    .to_string()
}

fn close_command(id: &str, session_id: &str) -> String {
    serde_json::json!({
        "id": id,
        "command": "close",
        "session_id": session_id,
    })
    .to_string()
}

fn close_now_command(id: &str, session_id: &str) -> String {
    serde_json::json!({
        "id": id,
        "command": "close",
        "session_id": session_id,
        "args": {"now": true},
    })
    .to_string()
}

/// The hub's answer to one awaited command.
#[derive(Debug)]
enum Ack {
    Accepted { result: serde_json::Value },
    Rejected { code: String, message: String },
}

/// What one handler step decides: keep reading, send `close` once, end the
/// run, or crash it. `Fail` already holds the final crash text and runs the
/// one best-effort `close now` cleanup when a session is open.
#[derive(Debug)]
enum Step {
    Continue,
    CloseOnce,
    End(BackendResult),
    Fail(String),
}

/// Why waiting for an answer stopped: the answer, a handler stop, or a lost
/// connection. A loss names the wait it was in by context: the start id when
/// the `start` is unanswered, the session id after it.
#[derive(Debug)]
enum WaitOutcome {
    Ack(Ack),
    Stopped(Step),
    Lost,
}

struct ReconnectResult {
    result: serde_json::Value,
    replay: Vec<Vec<u8>>,
    prompt_seen: bool,
    terminal: Option<BackendResult>,
}

impl HubConn {
    /// One poll of the socket: a whole line, a quiet slice, or a lost
    /// connection. The poll lasts at most `poll_slice`; bytes of an
    /// unfinished line stay in `partial` across `Tick`s.
    fn next_line(&mut self, poll_slice: Duration) -> Next {
        let slice = clamp_bound(poll_slice);
        let _ = self.reader.get_ref().set_read_timeout(Some(slice));
        match read_line_into(&mut self.reader, &mut self.partial, slice) {
            Ok(Read::Line(line)) => Next::Line(line),
            Ok(Read::Pending) => Next::Tick,
            Err(ReadErr::Lost(_)) => Next::Lost,
        }
    }

    /// Read until a `command_accepted` or `command_rejected` whose
    /// `payload.command_id` equals `id`. Every other line passes to
    /// `on_other` in arrival order (which no longer borrows `rest`: it
    /// only observes), then folds through the loop's own handler, so no
    /// line is lost while waiting. Answers for the known ids (the plain
    /// close, the close-now ids, the summary-subscribe ids) are the
    /// client's own commands: the live handler accepts the same set, so a
    /// late answer is never a protocol error. After every `Next` the stop
    /// and bound checks run, exactly as in the read loop (N4, R3).
    /// The seven arguments are the plan's call shape (N4): the wait's own
    /// data, the loop's state, the known ids, and the observer.
    #[allow(clippy::too_many_arguments)]
    fn await_ack(
        &mut self,
        id: &str,
        known: &mut KnownIds,
        rest: &mut Rest,
        shared: &Shared,
        wait: AckWait,
        live: bool,
        on_other: impl FnMut(&[u8]) -> Option<Step>,
    ) -> WaitOutcome {
        self.await_ack_inner(id, known, rest, shared, wait, live, None, on_other)
    }

    #[allow(clippy::too_many_arguments)]
    fn await_ack_reconnecting(
        &mut self,
        id: &str,
        known: &mut KnownIds,
        rest: &mut Rest,
        shared: &Shared,
        wait: AckWait,
        live: bool,
        socket_path: &Path,
        bounds: &Bounds,
        on_other: impl FnMut(&[u8]) -> Option<Step>,
    ) -> WaitOutcome {
        self.await_ack_inner(
            id,
            known,
            rest,
            shared,
            wait,
            live,
            Some((socket_path, bounds)),
            on_other,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn await_ack_inner(
        &mut self,
        id: &str,
        known: &mut KnownIds,
        rest: &mut Rest,
        shared: &Shared,
        wait: AckWait,
        live: bool,
        reconnect: Option<(&Path, &Bounds)>,
        mut on_other: impl FnMut(&[u8]) -> Option<Step>,
    ) -> WaitOutcome {
        rest.ack = Some(wait);
        let outcome = loop {
            match self.next_line(rest.bounds.poll_slice) {
                Next::Tick => {
                    if let Some(stop) = rest.check(shared, now(shared)) {
                        break WaitOutcome::Stopped(stop);
                    }
                }
                Next::Lost => {
                    let Some((socket_path, bounds)) = reconnect else {
                        break WaitOutcome::Lost;
                    };
                    let recovering_subscribe = rest.sub_id == id;
                    match self.reconnect(socket_path, bounds, rest, known) {
                        Ok(reconnected) => {
                            *known = known_ids(rest, shared);
                            if let Some(result) = reconnected.terminal {
                                break WaitOutcome::Stopped(Step::End(result));
                            }
                            if recovering_subscribe {
                                rest.recovered_replay = Some(reconnected.replay);
                                break WaitOutcome::Ack(Ack::Accepted {
                                    result: reconnected.result,
                                });
                            }
                            if id == rest.prompt_id && reconnected.prompt_seen {
                                break WaitOutcome::Ack(Ack::Accepted {
                                    result: serde_json::Value::Null,
                                });
                            }
                        }
                        Err(text) => break WaitOutcome::Stopped(Step::Fail(text)),
                    }
                }
                Next::Line(raw) => {
                    // Rebuilt after the read, before the classify: a retry
                    // or a control-thread `close now` mints ids mid-wait.
                    *known = known_ids(rest, shared);
                    let (kind, value) = match parse_line(&raw) {
                        Ok(parsed) => parsed,
                        Err(_) => {
                            // Not JSON or kindless: the observer sees it
                            // first, then the handlers fail closed on it, as
                            // they always did.
                            if let Some(stop) = on_other(&raw) {
                                break WaitOutcome::Stopped(stop);
                            }
                            if live {
                                break WaitOutcome::Stopped(rest.handle_live(&raw, shared));
                            }
                            break WaitOutcome::Stopped(rest.handle_history(&raw));
                        }
                    };
                    let kind = kind.as_str();
                    if kind == "command_accepted" || kind == "command_rejected" {
                        // Answers never reach the observer: they end the
                        // wait, answer a known id, or fail closed.
                        let cid = value
                            .get("payload")
                            .and_then(|p| p.get("command_id"))
                            .and_then(|c| c.as_str());
                        let Some(cid) = cid else {
                            break WaitOutcome::Stopped(Step::Fail(crash_text(format!(
                                "protocol error: hub answer without command_id: {}",
                                first80(&raw)
                            ))));
                        };
                        if cid == id {
                            if known.pending_ids.iter().any(|pending| pending == cid) {
                                lock(&shared.out).forget_pending(cid);
                            }
                            if kind == "command_accepted" {
                                let result = value
                                    .get("payload")
                                    .and_then(|p| p.get("result"))
                                    .cloned()
                                    .unwrap_or(serde_json::Value::Null);
                                break WaitOutcome::Ack(Ack::Accepted { result });
                            }
                            let (code, message) = reject_parts(&value);
                            if code == "duplicate_command"
                                && known.resent_ids.iter().any(|resent| resent == cid)
                            {
                                break WaitOutcome::Ack(Ack::Accepted {
                                    result: serde_json::Value::Null,
                                });
                            }
                            break WaitOutcome::Ack(Ack::Rejected { code, message });
                        }
                        match note_answer(kind, cid, &value, known, shared) {
                            Answer::Ignore | Answer::Retried => {
                                if let Some(stop) = rest.check(shared, now(shared)) {
                                    break WaitOutcome::Stopped(stop);
                                }
                            }
                            Answer::Fail(text) => {
                                break WaitOutcome::Stopped(Step::Fail(text));
                            }
                            Answer::Unknown => {
                                break WaitOutcome::Stopped(Step::Fail(crash_text(format!(
                                    "protocol error: hub answer for unknown command {cid}"
                                ))));
                            }
                        }
                        continue;
                    }
                    if let Some(stop) = on_other(&raw) {
                        break WaitOutcome::Stopped(stop);
                    }
                    let step = if live {
                        rest.handle_live(&raw, shared)
                    } else {
                        rest.handle_history(&raw)
                    };
                    match step {
                        Step::Continue => {
                            if let Some(stop) = rest.check(shared, now(shared)) {
                                break WaitOutcome::Stopped(stop);
                            }
                        }
                        stop => break WaitOutcome::Stopped(stop),
                    }
                }
            }
        };
        rest.ack = None;
        outcome
    }

    fn reconnect(
        &mut self,
        socket_path: &Path,
        bounds: &Bounds,
        rest: &mut Rest,
        known: &mut KnownIds,
    ) -> Result<ReconnectResult, String> {
        let Some(session_id) = rest.session_id.clone() else {
            return Err(lost_text("unknown"));
        };
        let shared = Arc::clone(&self.shared);
        let old_ack = rest.ack;
        let (old_broken, old_subscribed, old_summary_sent) = {
            let mut out = lock(&shared.out);
            let previous = (out.broken, out.subscribed, out.summary_sent);
            out.broken = true;
            out.subscribed = false;
            out.summary_sent = false;
            previous
        };
        let deadline = reconnect_deadline(rest);
        let mut fatal = None;
        let mut last_connect_error = None;
        let mut connected = false;
        let mut prompt_was_seen = pending_prompt(&shared).is_some() && rest.turn_started;
        let mut close_after_replay = false;

        for delay in RECONNECT_BACKOFF {
            if let Some(deadline) = deadline {
                let Some(left) = deadline.checked_duration_since(now(&shared)) else {
                    break;
                };
                std::thread::sleep(delay.min(left));
                if now(&shared) >= deadline {
                    break;
                }
            } else {
                std::thread::sleep(delay);
            }

            let mut attempt_bounds = bounds.clone();
            attempt_bounds.ack_wait = clamp_bound(attempt_bounds.ack_wait.min(delay));
            if let Some(deadline) = deadline {
                let Some(left) = deadline.checked_duration_since(now(&shared)) else {
                    break;
                };
                attempt_bounds.ack_wait = clamp_bound(attempt_bounds.ack_wait.min(left));
            }
            let mut candidate = match connect(socket_path, &attempt_bounds, Arc::clone(&shared)) {
                Ok(conn) => {
                    connected = true;
                    conn
                }
                Err(text) if reconnectable_connect_error(&text) => {
                    last_connect_error = Some(text);
                    continue;
                }
                Err(text) => {
                    fatal = Some(text);
                    break;
                }
            };
            let subscribe_id = new_command_id();
            rest.sub_id = subscribe_id.clone();
            if !lock(&shared.out).write_lines(&[subscribe_command(&subscribe_id, &session_id)]) {
                continue;
            }
            let subscribe_deadline = now(&shared) + clamp_bound(attempt_bounds.ack_wait);
            let subscribe_wait = AckWait {
                what: "subscribe",
                deadline: deadline.map_or(subscribe_deadline, |end| end.min(subscribe_deadline)),
            };
            *known = known_ids(rest, &shared);
            match candidate.await_ack(
                &subscribe_id,
                known,
                rest,
                &shared,
                subscribe_wait,
                false,
                |_| None,
            ) {
                WaitOutcome::Ack(Ack::Accepted { result }) => {
                    rest.ack = old_ack;
                    let replay_end = last_seq_of(&result);
                    let inspect_replay =
                        !rest.prompt_id.is_empty() || rest.turn_started || rest.forwarded;
                    let prompt = pending_prompt(&shared);
                    let mut replay = Vec::new();
                    let mut terminal = None;
                    let mut replay_lost = false;

                    if let Some(end) = replay_end
                        && end > rest.highest_seq.unwrap_or(0)
                    {
                        loop {
                            match candidate.next_line(rest.bounds.poll_slice) {
                                Next::Tick => {
                                    if let Some(step) = rest.check(&shared, now(&shared)) {
                                        match step {
                                            Step::Continue => {}
                                            Step::CloseOnce => close_after_replay = true,
                                            Step::End(result) => {
                                                lock(&shared.out).ended = true;
                                                terminal = Some(result);
                                            }
                                            Step::Fail(text) => fatal = Some(text),
                                        }
                                    }
                                }
                                Next::Lost => {
                                    replay_lost = true;
                                    break;
                                }
                                Next::Line(raw) => {
                                    let (kind, value) = match parse_line(&raw) {
                                        Ok(parsed) => parsed,
                                        Err(text) => {
                                            fatal = Some(text);
                                            break;
                                        }
                                    };
                                    if !inspect_replay || rest.mode == RestMode::Session {
                                        replay.push(raw.clone());
                                    }
                                    if inspect_replay && terminal.is_none() {
                                        if kind == "turn_started"
                                            && prompt.as_ref().is_some_and(|prompt| {
                                                prompt_is_in_turn_started(&value, prompt)
                                            })
                                        {
                                            prompt_was_seen = true;
                                            rest.turn_started = true;
                                        }
                                        let forward_session_line = rest.mode == RestMode::Session
                                            && (value
                                                .get("seq")
                                                .and_then(serde_json::Value::as_u64)
                                                .is_some_and(|seq| {
                                                    rest.highest_seq
                                                        .is_none_or(|highest| seq > highest)
                                                })
                                                || kind == "command_rejected"
                                                    && value
                                                        .get("payload")
                                                        .and_then(|payload| {
                                                            payload.get("command_id")
                                                        })
                                                        .and_then(serde_json::Value::as_str)
                                                        .is_some_and(|id| {
                                                            known_ids(rest, &shared)
                                                                .pending_ids
                                                                .iter()
                                                                .any(|pending| pending == id)
                                                        }));
                                        let step = rest.handle_live(&raw, &shared);
                                        if forward_session_line
                                            && let Some(tx) = &rest.session_lines
                                        {
                                            let _ = tx.send(HubSessionLine::Line(
                                                String::from_utf8_lossy(&raw).into_owned(),
                                            ));
                                        }
                                        match step {
                                            Step::Continue => {}
                                            Step::CloseOnce => close_after_replay = true,
                                            Step::End(result) => {
                                                lock(&shared.out).ended = true;
                                                terminal = Some(result);
                                            }
                                            Step::Fail(text) => fatal = Some(text),
                                        }
                                        if fatal.is_none()
                                            && terminal.is_none()
                                            && let Some(step) = rest.check(&shared, now(&shared))
                                        {
                                            match step {
                                                Step::Continue => {}
                                                Step::CloseOnce => close_after_replay = true,
                                                Step::End(result) => {
                                                    lock(&shared.out).ended = true;
                                                    terminal = Some(result);
                                                }
                                                Step::Fail(text) => fatal = Some(text),
                                            }
                                        }
                                    }
                                    if value
                                        .get("seq")
                                        .and_then(serde_json::Value::as_u64)
                                        .is_some_and(|seq| seq >= end)
                                    {
                                        break;
                                    }
                                }
                            }
                            if replay_lost || fatal.is_some() || terminal.is_some() {
                                break;
                            }
                        }
                    }
                    if fatal.is_some() {
                        break;
                    }
                    if replay_lost {
                        continue;
                    }
                    if let Some(end) = replay_end {
                        rest.last_seq = Some(end);
                        rest.highest_seq = Some(end);
                    }

                    let prompt_seen = prompt_was_seen && prompt.is_some();
                    let suppressed_prompt = prompt
                        .as_ref()
                        .filter(|_| prompt_seen)
                        .map(|(id, _)| id.as_str());
                    if prompt_seen && let Some((id, _)) = prompt.as_ref() {
                        lock(&shared.out).forget_pending(id);
                    }

                    if rest.mode == RestMode::Session {
                        let mut applied = Vec::new();
                        for raw in &replay {
                            let Ok((kind, value)) = parse_line(raw) else {
                                continue;
                            };
                            let payload = value.get("payload");
                            if kind == "steering_applied"
                                && let Some(id) = payload
                                    .and_then(|payload| payload.get("command_id"))
                                    .and_then(serde_json::Value::as_str)
                            {
                                applied.push(id.to_string());
                            }
                            if kind == "turn_started"
                                && let Some(items) = payload
                                    .and_then(|payload| payload.get("input"))
                                    .and_then(serde_json::Value::as_array)
                            {
                                applied.extend(items.iter().filter_map(|item| {
                                    item.get("command_id")
                                        .and_then(serde_json::Value::as_str)
                                        .map(str::to_string)
                                }));
                            }
                        }
                        let mut out = lock(&shared.out);
                        for id in applied {
                            out.forget_pending(&id);
                        }
                    }
                    let resent = {
                        let mut out = lock(&shared.out);
                        out.subscribed = true;
                        if terminal.is_some() {
                            true
                        } else {
                            out.resend_pending(suppressed_prompt, rest.mode == RestMode::Session)
                        }
                    };
                    if !resent {
                        continue;
                    }
                    if let Some(verdict) = terminal {
                        *self = candidate;
                        rest.ack = old_ack;
                        *known = known_ids(rest, &shared);
                        return Ok(ReconnectResult {
                            result: result.clone(),
                            replay,
                            prompt_seen,
                            terminal: Some(verdict),
                        });
                    }
                    if close_after_replay {
                        let _ = apply_step(&mut candidate, rest, Step::CloseOnce);
                    }
                    if lock(&shared.out).intent != Intent::None {
                        shared.close_now_once();
                    }
                    if lock(&shared.out).broken {
                        continue;
                    }
                    *self = candidate;
                    rest.ack = old_ack;
                    *known = known_ids(rest, &shared);
                    return Ok(ReconnectResult {
                        result,
                        replay,
                        prompt_seen,
                        terminal: None,
                    });
                }
                WaitOutcome::Ack(Ack::Rejected { code, message }) => {
                    fatal = Some(crash_text(format!(
                        "hub rejected subscribe: {code}: {message}"
                    )));
                    break;
                }
                WaitOutcome::Stopped(Step::Fail(text)) => {
                    fatal = Some(text);
                    break;
                }
                WaitOutcome::Stopped(_) => {
                    fatal = Some(crash_text(
                        "protocol error: reconnect subscribe wait stopped without an answer"
                            .to_string(),
                    ));
                    break;
                }
                WaitOutcome::Lost => continue,
            }
        }
        // When no replacement passed hub_hello, the old writer is still in
        // place. Preserve its subscription state for the best-effort close
        // now; a successful reconnect always takes the path above.
        if !connected {
            {
                let mut out = lock(&shared.out);
                out.broken = old_broken;
                out.subscribed = old_subscribed;
                out.summary_sent = old_summary_sent;
            }
            if fatal.is_none() && lock(&shared.out).close_now_id.is_none() {
                shared.close_now_once();
            }
        } else {
            let mut out = lock(&shared.out);
            out.broken = true;
            out.subscribed = false;
            out.summary_sent = false;
        }
        rest.ack = old_ack;
        Err(fatal.unwrap_or_else(|| {
            last_connect_error
                .map(|error| reconnect_exhaustion_text(&session_id, &error))
                .unwrap_or_else(|| lost_text(&session_id))
        }))
    }
}

fn reconnect_exhaustion_text(session_id: &str, last_error: &str) -> String {
    let suffix = format!("\n{FIXED}");
    let lost = lost_text(session_id);
    let lost_body = lost.strip_suffix(&suffix).unwrap_or(&lost);
    let last_error = last_error.strip_suffix(&suffix).unwrap_or(last_error);
    crash_text(format!("{lost_body}; last reconnect error: {last_error}"))
}

fn reconnect_deadline(rest: &Rest) -> Option<Instant> {
    let mut deadlines = Vec::new();
    if let Some(ack) = rest.ack {
        deadlines.push(ack.deadline);
    }
    if let Some(stop) = &rest.stop {
        deadlines.push(stop.deadline);
    }
    if !rest.turn_started
        && let Some(deadline) = rest.turn_start_deadline
    {
        deadlines.push(deadline);
    }
    if let Some(deadline) = rest.turn_wait_deadline {
        deadlines.push(deadline);
    }
    if let Some(deadline) = rest.stream_closed_deadline {
        deadlines.push(deadline);
    }
    deadlines.into_iter().min()
}

fn reconnectable_connect_error(text: &str) -> bool {
    text.starts_with("cannot connect to hub socket")
        || text.starts_with("cannot read hub_hello")
        || text.starts_with("no hub_hello within the ack bound")
}

/// The `session_id` a `start` answer carries. Anything else is a crash:
/// without a session the run cannot continue.
fn start_session(result: &serde_json::Value) -> Result<String, String> {
    match result
        .get("session_id")
        .and_then(|s| s.as_str())
        .filter(|s| !s.is_empty())
    {
        Some(s) => Ok(s.to_string()),
        None => Err(crash_text(
            "protocol error: start accepted with no session_id".to_string(),
        )),
    }
}

fn pending_prompt(shared: &Shared) -> Option<(String, serde_json::Value)> {
    let out = lock(&shared.out);
    out.pending.iter().find_map(|command| {
        let value = serde_json::from_str::<serde_json::Value>(&command.line).ok()?;
        if value.get("command").and_then(|name| name.as_str()) != Some("prompt") {
            return None;
        }
        Some((
            command.id.clone(),
            value.get("args")?.get("content")?.clone(),
        ))
    })
}

fn prompt_is_in_turn_started(
    value: &serde_json::Value,
    prompt: &(String, serde_json::Value),
) -> bool {
    value
        .get("payload")
        .and_then(|payload| payload.get("input"))
        .and_then(|input| input.as_array())
        .is_some_and(|items| {
            items.iter().any(|item| {
                item.get("command_id").and_then(|id| id.as_str()) == Some(prompt.0.as_str())
            })
        })
}

/// The fold point a `subscribe` answer carries, when it carries a numeric
/// one. A missing or non-numeric `last_seq` means every later line is live.
fn last_seq_of(result: &serde_json::Value) -> Option<u64> {
    result.get("last_seq")?.as_u64()
}

/// A resumed run can be driven only when its replayed session start records
/// that a program owns the session.
fn resumed_supervised(fold: &[serde_json::Value]) -> bool {
    fold.iter().any(|line| {
        line.get("kind").and_then(|kind| kind.as_str()) == Some("session_started")
            && line
                .get("payload")
                .and_then(|payload| payload.get("supervised"))
                .and_then(|supervised| supervised.as_bool())
                == Some(true)
    })
}

fn resume_fold_end(kind: &str, value: &serde_json::Value, last_seq: u64) -> bool {
    kind == "session_started" || value.get("seq").and_then(|seq| seq.as_u64()) == Some(last_seq)
}

/// A supervised session stream over the hub: start, subscribe at `full`,
/// forward commands and events until the bridge closes the session. The child
/// process speaks MSP to the delegate supervisor; this API owns the hub link.
pub enum HubSessionLine {
    Ready(String),
    Line(String),
    Lost(String),
}

pub struct HubSession {
    commands: std::sync::mpsc::Sender<String>,
    lines: std::sync::mpsc::Receiver<HubSessionLine>,
}

impl HubSession {
    pub fn send(&self, command: serde_json::Value) -> Result<String, String> {
        let id = command
            .get("id")
            .and_then(|id| id.as_str())
            .ok_or_else(|| "hub command needs an id".to_string())?
            .to_string();
        self.commands
            .send(command.to_string())
            .map_err(|_| "Fiber hub session stopped".to_string())?;
        Ok(id)
    }

    pub fn try_recv(&self) -> Option<HubSessionLine> {
        self.lines.try_recv().ok()
    }

    pub fn recv(&self, timeout: Duration) -> Result<HubSessionLine, String> {
        self.lines
            .recv_timeout(timeout)
            .map_err(|error| error.to_string())
    }
}

pub fn spawn_session(model: String, cwd: String, socket: PathBuf) -> HubSession {
    let (command_tx, command_rx) = std::sync::mpsc::channel::<String>();
    let (line_tx, line_rx) = std::sync::mpsc::channel::<HubSessionLine>();
    std::thread::spawn(move || session_loop(model, cwd, socket, command_rx, line_tx));
    HubSession {
        commands: command_tx,
        lines: line_rx,
    }
}

fn session_loop(
    model: String,
    cwd: String,
    socket: PathBuf,
    commands: std::sync::mpsc::Receiver<String>,
    lines: std::sync::mpsc::Sender<HubSessionLine>,
) {
    let bounds = Bounds::default();
    let shared = Arc::new(Shared::new(bounds.write_deadline));
    let mut conn = match connect(&socket, &bounds, Arc::clone(&shared)) {
        Ok(conn) => conn,
        Err(error) => {
            let _ = lines.send(HubSessionLine::Lost(error));
            return;
        }
    };
    let on = |_: Event| {};
    let mut rest = Rest::new(&on, &bounds);
    rest.mode = RestMode::Session;
    rest.session_lines = Some(lines.clone());
    let mut known = known_ids(&rest, &shared);
    let start_id = new_command_id();
    if !lock(&shared.out).send_checked(&start_command_with_overrides(
        &start_id,
        &cwd,
        super::model_reference(&model),
        &[],
        &[],
    )) {
        let _ = lines.send(HubSessionLine::Lost("could not send hub start".into()));
        return;
    }
    rest.start_id = start_id.clone();
    let session_id = match conn.await_ack(
        &start_id,
        &mut known,
        &mut rest,
        &shared,
        ack_deadline(&shared, &bounds, "start"),
        false,
        |_| None,
    ) {
        WaitOutcome::Ack(Ack::Accepted { result }) => match start_session(&result) {
            Ok(id) => id,
            Err(error) => {
                let _ = lines.send(HubSessionLine::Lost(error));
                return;
            }
        },
        WaitOutcome::Ack(Ack::Rejected { code, message }) => {
            let _ = lines.send(HubSessionLine::Lost(format!(
                "hub rejected start: {code}: {message}"
            )));
            return;
        }
        _ => {
            let _ = lines.send(HubSessionLine::Lost("hub start failed".into()));
            return;
        }
    };
    rest.session_id = Some(session_id.clone());
    lock(&shared.out).session_id = Some(session_id.clone());
    let sub_id = new_command_id();
    if !lock(&shared.out).send_checked(&subscribe_command(&sub_id, &session_id)) {
        let _ = lines.send(HubSessionLine::Lost(
            "could not subscribe to Fiber session".into(),
        ));
        return;
    }
    rest.sub_id = sub_id.clone();
    match conn.await_ack_reconnecting(
        &sub_id,
        &mut known,
        &mut rest,
        &shared,
        ack_deadline(&shared, &bounds, "subscribe"),
        false,
        &socket,
        &bounds,
        |_| None,
    ) {
        WaitOutcome::Ack(Ack::Accepted { result }) => {
            rest.last_seq = last_seq_of(&result);
            lock(&shared.out).subscribed = true;
        }
        _ => {
            let _ = lines.send(HubSessionLine::Lost(
                "Fiber session subscribe failed".into(),
            ));
            return;
        }
    }
    let _ = lines.send(HubSessionLine::Ready(session_id));
    loop {
        loop {
            match commands.try_recv() {
                Ok(command) => {
                    let Ok(value) = serde_json::from_str::<serde_json::Value>(&command) else {
                        continue;
                    };
                    let Some(id) = value.get("id").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let name = value.get("command").and_then(serde_json::Value::as_str);
                    if name == Some("close") {
                        rest.closed = true;
                    }
                    match lock(&shared.out).send_session_checked(id, &command) {
                        SendResult::Sent => {}
                        _ => {
                            let _ = lines
                                .send(HubSessionLine::Lost("could not send Fiber command".into()));
                            return;
                        }
                    }
                    // Only a `prompt` is the turn's prompt; `command_name` and
                    // `is_own_turn_started` read `prompt_id` as that.
                    if name == Some("prompt") {
                        rest.prompt_id = id.to_string();
                    }
                    rest.forwarded = true;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
            }
        }
        match conn.next_line(bounds.poll_slice) {
            Next::Tick => {}
            Next::Lost => match conn.reconnect(&socket, &bounds, &mut rest, &mut known) {
                Ok(_) => continue,
                Err(error) => {
                    let _ = lines.send(HubSessionLine::Lost(error));
                    return;
                }
            },
            Next::Line(raw) => {
                let step = rest.handle_live(&raw, &shared);
                let parsed = serde_json::from_slice::<serde_json::Value>(&raw).ok();
                if let Some(value) = parsed.as_ref()
                    && value.get("kind").and_then(serde_json::Value::as_str) == Some("fiber_exited")
                {
                    let payload = value.get("payload").unwrap_or(&serde_json::Value::Null);
                    let bad_exit = payload.get("error").is_some()
                        || payload
                            .get("exit_code")
                            .and_then(serde_json::Value::as_i64)
                            .is_some_and(|code| code != 0);
                    if bad_exit && !rest.closed {
                        let reason = payload
                            .get("error")
                            .map(ToString::to_string)
                            .unwrap_or_else(|| "Fiber exited with a nonzero status".into());
                        let _ = lines.send(HubSessionLine::Lost(reason));
                        return;
                    }
                }
                let text = String::from_utf8_lossy(&raw).into_owned();
                let _ = lines.send(HubSessionLine::Line(text));
                if let Step::Fail(error) = step {
                    let _ = lines.send(HubSessionLine::Lost(error));
                    return;
                }
                if rest.closed
                    && parsed.as_ref().is_some_and(|value| {
                        value.get("kind").and_then(serde_json::Value::as_str)
                            == Some("fiber_exited")
                    })
                {
                    return;
                }
            }
        }
    }
}

/// One supervised turn through the hub: connect, start or resume, subscribe
/// at `full`, send one `prompt`, read to `turn_completed`, `close`, then read
/// `fiber_exited` as the verdict. There is no `bin` field: nothing here spawns
/// anything.
#[derive(Clone)]
pub struct HubRequest {
    pub cwd: String,
    pub model: String,
    pub prompt: String,
    pub bounds: Bounds,
    /// Values passed to Fiber's `start` command as CLI configuration overrides.
    pub overrides: Vec<String>,
    /// `NAME=value` pairs Fiber's `start` sets in a new session's tool
    /// environment; a resumed session keeps the ones it started with.
    pub env: Vec<String>,
    /// The thinking level a resumed session is switched to before its
    /// prompt (a new session takes it in `overrides`).
    pub thinking: Option<String>,
    /// Directories added to a fresh session before its first prompt.
    pub add_dirs: Vec<String>,
    /// Existing session id; when set, the client skips `start`.
    pub resume: Option<String>,
}

/// The run's handle from another thread: `kill` and `cancel` set the intent
/// under the lock, release the guard, and make sure a subscribed session
/// gets its `close now`. They never read the socket and never call `on`.
/// A later `kill` upgrades a pending `cancel` (R7).
#[derive(Clone, Debug)]
pub struct HubControl {
    shared: Arc<Shared>,
}

impl HubControl {
    pub fn kill(&self) {
        self.stop(Intent::Kill);
    }

    pub fn cancel(&self) {
        self.stop(Intent::Cancel);
    }

    /// Send `text` to the running turn as a steer. Its id, or None when no
    /// turn of this client's is running or the write failed. The driver
    /// reports [`super::HubEvent::Steered`] with the id once the hub applies it.
    pub fn steer(&self, text: &str) -> Option<String> {
        let mut out = lock(&self.shared.out);
        let session = out.session_id.clone().filter(|_| out.steerable)?;
        let id = new_command_id();
        if !out.send_checked(&steer_command(&id, &session, text)) {
            return None;
        }
        out.steer_ids.push(id.clone());
        Some(id)
    }

    fn stop(&self, intent: Intent) {
        // A set kill stays; anything else takes the new intent.
        let subscribed = {
            let mut out = lock(&self.shared.out);
            if intent == Intent::Kill || out.intent == Intent::None {
                out.intent = intent;
            }
            out.subscribed
        };
        // The guard is released before the close locks again (D): holding it
        // would self-deadlock, and `close_now_once` no-ops when it should.
        if subscribed {
            self.shared.close_now_once();
        }
    }
}

/// A turn that can be stopped from another thread: the control exists before
/// the connect, so a `kill` before the socket exists is not a panic (N2).
pub struct HubRun {
    pub control: HubControl,
    pub drive: Box<dyn FnOnce(EventFn<'_>) -> BackendResult + Send>,
}

/// Start one supervised turn: build the shared writer first, so the control
/// is live before the connect.
pub fn spawn_turn(req: HubRequest, socket: PathBuf) -> HubRun {
    let shared = Arc::new(Shared::new(req.bounds.write_deadline));
    let control = HubControl {
        shared: Arc::clone(&shared),
    };
    HubRun {
        control,
        drive: Box::new(move |on| {
            let result = drive_turn(&req, &socket, on, Arc::clone(&shared));
            lock(&shared.out).ended = true;
            result
        }),
    }
}

/// Drive one supervised turn to a verdict. The client sends `prompt` itself
/// so it knows the command id C, never answers an approval, and ends the
/// session with `close`, reading `fiber_exited` as the verdict.
pub fn run_turn(req: &HubRequest, socket: &Path, on: EventFn<'_>) -> BackendResult {
    let run = spawn_turn(req.clone(), socket.to_path_buf());
    (run.drive)(on)
}

fn drive_turn(
    req: &HubRequest,
    socket: &Path,
    on: EventFn<'_>,
    shared: Arc<Shared>,
) -> BackendResult {
    let model = super::model_reference(&req.model).to_string();
    let mut conn = match connect(socket, &req.bounds, Arc::clone(&shared)) {
        Ok(ok) => ok,
        Err(text) => return crash_result(None, &super::FiberState::default(), text),
    };
    let mut rest = Rest::new(on, &req.bounds);
    rest.state.version = conn.fiber_version.clone();
    let mut known = known_ids(&rest, &shared);
    let session_id = if let Some(session_id) = req.resume.as_ref() {
        session_id.clone()
    } else {
        // start: no session_id, no content, supervised.
        let start_id = new_command_id();
        if !lock(&shared.out).send_checked(&start_command_with_overrides(
            &start_id,
            &req.cwd,
            &model,
            &req.overrides,
            &req.env,
        )) {
            if lock(&shared.out).intent == Intent::None {
                return rest.crash(lost_before_start_text(&start_id));
            }
            // N2: the intent was set before the `start` line was written: no
            // session to name, no `close`, and the run ends at once.
            return rest.crash(stop_crash(&shared, None, intent_reason(&shared)));
        }
        rest.start_id = start_id.clone();
        match conn.await_ack(
            &start_id,
            &mut known,
            &mut rest,
            &shared,
            ack_deadline(&shared, &req.bounds, "start"),
            false,
            |_| None,
        ) {
            WaitOutcome::Ack(Ack::Accepted { result }) => match start_session(&result) {
                Ok(session_id) => session_id,
                Err(text) => return rest.crash(text),
            },
            WaitOutcome::Ack(Ack::Rejected { code, message }) => {
                return rest.crash(crash_text(format!("hub rejected start: {code}: {message}")));
            }
            WaitOutcome::Stopped(step) => {
                if let Some(done) = apply_step(&mut conn, &mut rest, step) {
                    return done;
                }
                return rest.crash(crash_text(
                    "protocol error: start wait stopped without an answer".to_string(),
                ));
            }
            WaitOutcome::Lost => return rest.crash(lost_before_start_text(&start_id)),
        }
    };
    rest.session_id = Some(session_id.clone());
    lock(&shared.out).session_id = Some(session_id.clone());
    // subscribe at full, unless the run is stopping (R2, R14 F1/A).
    let sub_id = new_command_id();
    if !lock(&shared.out).send_checked(&subscribe_command(&sub_id, &session_id)) {
        if lock(&shared.out).intent == Intent::None {
            return fail_with_cleanup(&mut conn, &mut rest, lost_text(&session_id));
        }
        // F1/A: the intent landed before the full `subscribe` went out:
        // summary-subscribe and `close now` on the known session id (R6, one
        // locked write), no full `subscribe`, no `prompt`, fail at once.
        shared.close_now_once();
        return fail_with_cleanup(
            &mut conn,
            &mut rest,
            stop_crash(&shared, Some(session_id), intent_reason(&shared)),
        );
    }
    rest.sub_id = sub_id.clone();
    let subscribe_wait = ack_deadline(&shared, &req.bounds, "subscribe");
    match conn.await_ack_reconnecting(
        &sub_id,
        &mut known,
        &mut rest,
        &shared,
        subscribe_wait,
        false,
        socket,
        &req.bounds,
        |_| None,
    ) {
        WaitOutcome::Ack(Ack::Accepted { result }) => {
            rest.last_seq = last_seq_of(&result);
            lock(&shared.out).subscribed = true;
            // R2: a stop observed while the ack was in flight armed the stop
            // while unsubscribed, so no `close now` has gone out yet. The ack
            // resolves the subscription now, so it goes out at once instead
            // of waiting for the stop wait to run its course.
            if lock(&shared.out).intent != Intent::None {
                shared.close_now_once();
            }
        }
        WaitOutcome::Ack(Ack::Rejected { code, message }) => {
            // A rejected resumed subscribe did not open this client's
            // subscription, so it must not issue cleanup commands.
            let text = crash_text(format!("hub rejected subscribe: {code}: {message}"));
            if req.resume.is_some() {
                return rest.crash(text);
            }
            lock(&shared.out).subscribed = false;
            return fail_with_cleanup(&mut conn, &mut rest, text);
        }
        WaitOutcome::Stopped(step) => {
            if let Some(done) = apply_step(&mut conn, &mut rest, step) {
                return done;
            }
            return fail_with_cleanup(
                &mut conn,
                &mut rest,
                crash_text("protocol error: subscribe wait stopped without an answer".to_string()),
            );
        }
        WaitOutcome::Lost => {
            return fail_with_cleanup(&mut conn, &mut rest, lost_text(&session_id));
        }
    }
    if req.resume.is_none() {
        rest.recovered_replay = None;
    }
    // prompt with the client-minted id C, unless the run is stopping: then
    // go to the read loop in the stopping state (R2).
    if req.resume.is_none() {
        for dir in &req.add_dirs {
            let add_id = new_command_id();
            let add_send = {
                lock(&shared.out).send_session_checked(
                    &add_id,
                    &add_directory_command(&add_id, &session_id, dir),
                )
            };
            match add_send {
                SendResult::Sent => {}
                SendResult::Failed => {
                    return fail_with_cleanup(&mut conn, &mut rest, lost_text(&session_id));
                }
                SendResult::Skipped if lock(&shared.out).intent == Intent::None => {
                    return fail_with_cleanup(&mut conn, &mut rest, lost_text(&session_id));
                }
                SendResult::Skipped => {
                    return fail_with_cleanup(
                        &mut conn,
                        &mut rest,
                        stop_crash(&shared, Some(session_id), intent_reason(&shared)),
                    );
                }
            }
            match conn.await_ack_reconnecting(
                &add_id,
                &mut known,
                &mut rest,
                &shared,
                ack_deadline(&shared, &req.bounds, "add_directory"),
                false,
                socket,
                &req.bounds,
                |_| None,
            ) {
                WaitOutcome::Ack(Ack::Accepted { .. }) => {}
                WaitOutcome::Ack(Ack::Rejected { code, message }) => {
                    return fail_with_cleanup(
                        &mut conn,
                        &mut rest,
                        crash_text(format!("hub rejected add_directory: {code}: {message}")),
                    );
                }
                WaitOutcome::Stopped(step) => {
                    if let Some(done) = apply_step(&mut conn, &mut rest, step) {
                        return done;
                    }
                    return fail_with_cleanup(
                        &mut conn,
                        &mut rest,
                        crash_text(
                            "protocol error: add_directory wait stopped without an answer"
                                .to_string(),
                        ),
                    );
                }
                WaitOutcome::Lost => {
                    return fail_with_cleanup(&mut conn, &mut rest, lost_text(&session_id));
                }
            }
        }
    }
    let mut resume_buffer = Vec::new();
    if req.resume.is_some() {
        let Some(mut last_seq) = rest.last_seq else {
            return rest.crash(crash_text(format!(
                "session {session_id} was not started supervised; start a new job"
            )));
        };
        rest.ack = Some(subscribe_wait);
        let mut fold = Vec::new();
        let replay_already_read = if let Some(replay) = rest.recovered_replay.take() {
            resume_buffer = replay;
            for raw in &resume_buffer {
                let (kind, value) = match parse_line(raw) {
                    Ok(parsed) => parsed,
                    Err(text) => {
                        rest.ack = None;
                        return fail_with_cleanup(&mut conn, &mut rest, text);
                    }
                };
                if kind == "repository_code_offered" {
                    rest.ack = None;
                    return fail_with_cleanup(&mut conn, &mut rest, repository_offer_text());
                }
                fold.push(value);
            }
            true
        } else {
            false
        };
        if !replay_already_read {
            loop {
                match conn.next_line(rest.bounds.poll_slice) {
                    Next::Tick => {
                        if let Some(Step::Fail(text)) = rest.check(&shared, now(&shared)) {
                            rest.ack = None;
                            return fail_with_cleanup(&mut conn, &mut rest, text);
                        }
                    }
                    Next::Lost => {
                        match conn.reconnect(socket, &req.bounds, &mut rest, &mut known) {
                            Ok(reconnected) => {
                                if let Some(result) = reconnected.terminal {
                                    rest.ack = None;
                                    return apply_step(&mut conn, &mut rest, Step::End(result))
                                        .expect("reconnected terminal ends the run");
                                }
                                let Some(replay_end) = last_seq_of(&reconnected.result) else {
                                    rest.ack = None;
                                    return fail_with_cleanup(
                                        &mut conn,
                                        &mut rest,
                                        crash_text(
                                            "reconnect subscribe accepted without last_seq".into(),
                                        ),
                                    );
                                };
                                last_seq = replay_end;
                                fold = reconnected
                                    .replay
                                    .iter()
                                    .filter_map(|raw| parse_line(raw).ok().map(|(_, value)| value))
                                    .collect();
                                resume_buffer = reconnected.replay;
                                break;
                            }
                            Err(text) => {
                                rest.ack = None;
                                return fail_with_cleanup(&mut conn, &mut rest, text);
                            }
                        }
                    }
                    Next::Line(raw) => {
                        let (kind, value) = match parse_line(&raw) {
                            Ok(parsed) => parsed,
                            Err(text) => {
                                rest.ack = None;
                                return fail_with_cleanup(&mut conn, &mut rest, text);
                            }
                        };
                        if kind == "repository_code_offered" {
                            rest.ack = None;
                            return fail_with_cleanup(
                                &mut conn,
                                &mut rest,
                                repository_offer_text(),
                            );
                        }
                        let fold_end = resume_fold_end(&kind, &value, last_seq);
                        fold.push(value);
                        resume_buffer.push(raw);
                        if fold_end {
                            break;
                        }
                        if let Some(Step::Fail(text)) = rest.check(&shared, now(&shared)) {
                            rest.ack = None;
                            return fail_with_cleanup(&mut conn, &mut rest, text);
                        }
                    }
                }
            }
        }
        rest.last_seq = Some(last_seq);
        rest.ack = None;
        if !resumed_supervised(&fold) {
            return rest.crash(crash_text(format!(
                "session {session_id} was not started supervised; start a new job"
            )));
        }
    }
    // A resumed session was started with its old thinking level, and `start`'s
    // overrides cannot reach it: switch it before the prompt's turn.
    if req.resume.is_some()
        && let Some(level) = req.thinking.as_deref()
    {
        let switch_id = new_command_id();
        let switch_send = {
            lock(&shared.out).send_session_checked(
                &switch_id,
                &model_command(&switch_id, &session_id, &model, level),
            )
        };
        match switch_send {
            SendResult::Sent => match conn.await_ack_reconnecting(
                &switch_id,
                &mut known,
                &mut rest,
                &shared,
                ack_deadline(&shared, &req.bounds, "model"),
                true,
                socket,
                &req.bounds,
                |_| None,
            ) {
                WaitOutcome::Ack(Ack::Accepted { .. }) => {}
                WaitOutcome::Ack(Ack::Rejected { code, message }) => {
                    return fail_with_cleanup(
                        &mut conn,
                        &mut rest,
                        crash_text(format!("hub rejected model: {code}: {message}")),
                    );
                }
                WaitOutcome::Stopped(step) => {
                    if let Some(done) = apply_step(&mut conn, &mut rest, step) {
                        return done;
                    }
                }
                WaitOutcome::Lost => {
                    return fail_with_cleanup(&mut conn, &mut rest, lost_text(&session_id));
                }
            },
            SendResult::Failed => {
                return fail_with_cleanup(&mut conn, &mut rest, lost_text(&session_id));
            }
            SendResult::Skipped if lock(&shared.out).intent == Intent::None => {
                return fail_with_cleanup(&mut conn, &mut rest, lost_text(&session_id));
            }
            // A stop landed first: the prompt's own `Skipped` handling ends
            // the run.
            SendResult::Skipped => {}
        }
    }
    let prompt_id = new_command_id();
    // The prompt ack budget is one total (R17): a `turn_completed` read
    // before the ack folds and closes once but resets nothing, so the
    // deadline is fixed before the loop instead of minting a fresh one per
    // pass.
    let prompt_wait = ack_deadline(&shared, &req.bounds, "prompt");
    let prompt_send = {
        lock(&shared.out).send_session_checked(
            &prompt_id,
            &prompt_command(&prompt_id, &session_id, &req.prompt),
        )
    };
    let prompt_sent = match prompt_send {
        SendResult::Sent => {
            rest.prompt_id = prompt_id.clone();
            true
        }
        SendResult::Failed => {
            return fail_with_cleanup(&mut conn, &mut rest, lost_text(&session_id));
        }
        SendResult::Skipped if lock(&shared.out).intent == Intent::None => {
            return fail_with_cleanup(&mut conn, &mut rest, lost_text(&session_id));
        }
        SendResult::Skipped => false,
    };
    for raw in &resume_buffer {
        let step = rest.handle_buffered(raw, &shared);
        let step = match step {
            Step::Continue | Step::CloseOnce => rest.check(&shared, now(&shared)).unwrap_or(step),
            end_or_fail => end_or_fail,
        };
        if let Some(done) = apply_step(&mut conn, &mut rest, step) {
            return done;
        }
    }
    let prompt_acked = if prompt_sent {
        loop {
            match conn.await_ack_reconnecting(
                &prompt_id,
                &mut known,
                &mut rest,
                &shared,
                prompt_wait,
                true,
                socket,
                &req.bounds,
                |_| None,
            ) {
                WaitOutcome::Ack(Ack::Accepted { .. }) => break true,
                WaitOutcome::Ack(Ack::Rejected { code, message }) => {
                    return fail_with_cleanup(
                        &mut conn,
                        &mut rest,
                        crash_text(format!("hub rejected prompt: {code}: {message}")),
                    );
                }
                WaitOutcome::Stopped(step) => {
                    if let Some(done) = apply_step(&mut conn, &mut rest, step) {
                        return done;
                    }
                    // A `turn_completed` read before the ack only folds and
                    // closes once: the wait ends at the ack line, so keep
                    // waiting for it.
                }
                WaitOutcome::Lost => {
                    return fail_with_cleanup(&mut conn, &mut rest, lost_text(&session_id));
                }
            }
        }
    } else {
        false
    };
    if prompt_acked {
        // Phase bounds run from the `prompt` ack to the verdict (R17).
        let at = now(&shared);
        rest.turn_start_deadline = Some(at + clamp_bound(rest.bounds.turn_start_wait));
        if let Some(turn_wait) = rest.bounds.turn_wait {
            rest.turn_wait_deadline = Some(at + clamp_bound(turn_wait));
        }
    }
    read_pump(
        &mut conn,
        &mut rest,
        socket,
        &req.bounds,
        &mut known,
        &shared,
    )
}

/// Read live hub lines until the current `Rest` mode ends the pump. In turn
/// mode, that is the verdict, which stops the run at once.
fn read_pump(
    conn: &mut HubConn,
    rest: &mut Rest<'_>,
    socket: &Path,
    bounds: &Bounds,
    known: &mut KnownIds,
    shared: &Shared,
) -> BackendResult {
    loop {
        match conn.next_line(rest.bounds.poll_slice) {
            Next::Tick => {
                if let Some(stop) = rest.check(shared, now(shared))
                    && let Some(done) = apply_step(conn, rest, stop)
                {
                    return done;
                }
            }
            Next::Lost => match conn.reconnect(socket, bounds, rest, known) {
                Ok(reconnected) => {
                    if let Some(result) = reconnected.terminal {
                        return apply_step(conn, rest, Step::End(result))
                            .expect("reconnected terminal ends the run");
                    }
                    continue;
                }
                Err(text) => return fail_with_cleanup(conn, rest, text),
            },
            Next::Line(raw) => {
                let step = rest.handle_live(&raw, shared);
                // The line first, then the stop and bound checks (R3).
                let step = match step {
                    Step::Continue | Step::CloseOnce => {
                        rest.check(shared, now(shared)).unwrap_or(step)
                    }
                    end_or_fail => end_or_fail,
                };
                if let Some(done) = apply_step(conn, rest, step) {
                    return done;
                }
            }
        }
    }
}

fn ack_deadline(shared: &Shared, bounds: &Bounds, what: &'static str) -> AckWait {
    AckWait {
        what,
        deadline: now(shared) + clamp_bound(bounds.ack_wait),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RestMode {
    Turn,
    Session,
}

/// The run's fold and gate state. The connection stays outside, so the ack
/// handlers can borrow both without aliasing.
struct Rest<'a> {
    state: super::FiberState,
    on: EventFn<'a>,
    bounds: Bounds,
    session_id: Option<String>,
    start_id: String,
    sub_id: String,
    prompt_id: String,
    close_id: Option<String>,
    closed: bool,
    last_seq: Option<u64>,
    highest_seq: Option<u64>,
    recovered_replay: Option<Vec<Vec<u8>>>,
    turn_started: bool,
    completed_ok: bool,
    bad_outcome: Option<String>,
    questions: Option<serde_json::Value>,
    stop: Option<Stop>,
    ack: Option<AckWait>,
    turn_start_deadline: Option<Instant>,
    turn_wait_deadline: Option<Instant>,
    stream_closed_deadline: Option<Instant>,
    mode: RestMode,
    session_lines: Option<std::sync::mpsc::Sender<HubSessionLine>>,
    /// Session mode has forwarded a command, so a reconnect inspects the
    /// replay for it.
    forwarded: bool,
}

impl<'a> Rest<'a> {
    fn new(on: EventFn<'a>, bounds: &Bounds) -> Self {
        Rest {
            state: super::FiberState::default(),
            on,
            bounds: bounds.clone(),
            session_id: None,
            start_id: String::new(),
            sub_id: String::new(),
            prompt_id: String::new(),
            close_id: None,
            closed: false,
            last_seq: None,
            highest_seq: None,
            recovered_replay: None,
            turn_started: false,
            completed_ok: false,
            bad_outcome: None,
            questions: None,
            stop: None,
            ack: None,
            turn_start_deadline: None,
            turn_wait_deadline: None,
            stream_closed_deadline: None,
            mode: RestMode::Turn,
            session_lines: None,
            forwarded: false,
        }
    }

    fn crash(&mut self, text: String) -> BackendResult {
        crash_result(self.session_id.clone(), &self.state, text)
    }

    /// One tick after the line of the pass (the line first, R3): arm or end
    /// the stop, or fail an expired ack wait. Returns `None` to keep reading.
    /// Never overrides a verdict: the caller consults it only when the line
    /// did not end the run.
    fn check(&mut self, shared: &Shared, now: Instant) -> Option<Step> {
        // The R16 retry waits for its answer or this deadline, then still
        // ends as the `stream_closed` crash.
        if let Some(deadline) = self.stream_closed_deadline
            && now >= deadline
        {
            return Some(Step::Fail(stream_closed_text()));
        }
        // A stop already under way ends at its deadline; a `fiber_exited`
        // read before then wins in the line handler, never here. A `kill`
        // upgrades a pending `cancel` (R7).
        if lock(&shared.out).intent == Intent::Kill
            && let Some(stop) = &mut self.stop
        {
            stop.reason = StopReason::Kill;
        }
        // R14: while a `start` or `subscribe` answer is awaited, the stop
        // deadline waits: the driver keeps reading that answer within
        // `ack_wait`, and only the ack bound can end the wait. A `kill`
        // during the wait still cleans up on the answer (R6), and a silent
        // hub still fails at the ack bound (R10), even with the intent set.
        let defer_stop = matches!(
            self.ack.as_ref().map(|ack| ack.what),
            Some("start" | "subscribe")
        );
        if !defer_stop
            && let Some(stop) = &self.stop
            && now >= stop.deadline
        {
            return Some(Step::Fail(stop_crash(
                shared,
                self.session_id.clone(),
                stop.reason,
            )));
        }
        // An unanswered ack ends the run at once (R10): a hub that does not
        // answer will not be trusted for a verdict.
        if let Some(ack) = &self.ack
            && now >= ack.deadline
        {
            return Some(Step::Fail(ack_crash(self.session_id.as_deref(), ack.what)));
        }
        if self.stop.is_some() {
            return None;
        }
        // The unwritten `start` fails in the driver (N2); here the intent
        // arms the stop. With a subscription the `close now` goes out at
        // once; without one the driver waits for the ack first (R2).
        if lock(&shared.out).intent != Intent::None {
            let reason = intent_reason(shared);
            self.stop = Some(Stop {
                reason,
                deadline: now + clamp_bound(self.bounds.stop_wait),
            });
            let subscribed = {
                let mut out = lock(&shared.out);
                out.stopping = true;
                out.subscribed
            };
            if subscribed {
                shared.close_now_once();
            }
            return None;
        }
        // Phase bounds are totals, not idle timers: a line that arrives
        // resets nothing (R17).
        if !self.turn_started
            && let Some(deadline) = self.turn_start_deadline
            && now >= deadline
        {
            self.stop = Some(Stop {
                reason: StopReason::TurnStartWait,
                deadline: now + clamp_bound(self.bounds.stop_wait),
            });
            lock(&shared.out).stopping = true;
            shared.close_now_once();
            return None;
        }
        if let Some(deadline) = self.turn_wait_deadline
            && now >= deadline
        {
            self.stop = Some(Stop {
                reason: StopReason::TurnWait,
                deadline: now + clamp_bound(self.bounds.stop_wait),
            });
            lock(&shared.out).stopping = true;
            shared.close_now_once();
            return None;
        }
        None
    }

    /// Lines read while waiting for the `start` and `subscribe` acks are
    /// history and dropped. They still pass the JSON and kind check, and a
    /// repository offer is never dropped as history.
    fn handle_history(&mut self, raw: &[u8]) -> Step {
        let (kind, _) = match parse_line(raw) {
            Ok(parsed) => parsed,
            Err(text) => return Step::Fail(text),
        };
        if kind == "repository_code_offered" {
            return Step::Fail(repository_offer_text());
        }
        Step::Continue
    }

    /// Fold the buffered replay prefix after the prompt is sent. The first
    /// `session_started` line seeds state even though its sequence is at or
    /// below the subscribe fold point; other lines keep normal live admission.
    fn handle_buffered(&mut self, raw: &[u8], shared: &Shared) -> Step {
        let (kind, _) = match parse_line(raw) {
            Ok(parsed) => parsed,
            Err(text) => return Step::Fail(text),
        };
        if kind == "session_started" {
            self.fold(raw);
            Step::Continue
        } else {
            self.handle_live(raw, shared)
        }
    }

    /// Lines read once the fold point is known. A `stream_closed` drops the
    /// hub-side subscription, so it clears the subscription flags: the
    /// cleanup re-subscribes before the `close now`.
    fn handle_live(&mut self, raw: &[u8], shared: &Shared) -> Step {
        let (kind, value) = match parse_line(raw) {
            Ok(parsed) => parsed,
            Err(text) => return Step::Fail(text),
        };
        if kind == "stream_reopened" {
            return Step::Continue;
        }
        if kind != "repository_code_offered"
            && !(kind == "fiber_exited" && self.turn_started)
            && value
                .get("seq")
                .and_then(serde_json::Value::as_u64)
                .is_some_and(|seq| self.highest_seq.is_some_and(|highest| seq <= highest))
        {
            return Step::Continue;
        }
        match kind.as_str() {
            "repository_code_offered" => Step::Fail(repository_offer_text()),
            "command_accepted" => match accepted_id(&value) {
                None => Step::Fail(crash_text(format!(
                    "protocol error: hub answer without command_id: {}",
                    first80(raw)
                ))),
                Some(cid) => {
                    let known = known_ids(self, shared);
                    if self.mode == RestMode::Session
                        && known.pending_ids.iter().any(|pending| pending == cid)
                    {
                        lock(&shared.out).forget_pending(cid);
                        return Step::Continue;
                    }
                    match note_answer("command_accepted", cid, &value, &known, shared) {
                        Answer::Ignore | Answer::Retried => Step::Continue,
                        Answer::Fail(text) => Step::Fail(text),
                        Answer::Unknown => Step::Fail(crash_text(format!(
                            "protocol error: hub answer for unknown command {cid}"
                        ))),
                    }
                }
            },
            "command_rejected" => {
                let payload = value.get("payload");
                let cid = payload
                    .and_then(|p| p.get("command_id"))
                    .and_then(|c| c.as_str());
                match cid {
                    None => Step::Fail(crash_text(format!(
                        "protocol error: hub rejection without command_id: {}",
                        first80(raw)
                    ))),
                    Some(cid) => {
                        let known = known_ids(self, shared);
                        if self.mode == RestMode::Session
                            && known.pending_ids.iter().any(|pending| pending == cid)
                        {
                            lock(&shared.out).forget_pending(cid);
                            return Step::Continue;
                        }
                        match note_answer("command_rejected", cid, &value, &known, shared) {
                            Answer::Ignore | Answer::Retried => Step::Continue,
                            Answer::Fail(text) => Step::Fail(text),
                            Answer::Unknown => {
                                let (code, message) = reject_parts(&value);
                                let command = self.command_name(cid).to_string();
                                Step::Fail(crash_text(format!(
                                    "hub rejected {command}: {code}: {message}"
                                )))
                            }
                        }
                    }
                }
            }
            "attention" | "device_changed" => Step::Continue,
            "session_left" => Step::Continue,
            "stream_closed" => {
                // R16: with a `close now` outstanding and unanswered, the old
                // subscription is gone, so retry at once and keep reading;
                // the run still ends as the `stream_closed` crash once the
                // retry is answered or its wait passes. Otherwise the R6 path:
                // clear, re-subscribe in the cleanup, fail at once (F).
                let outstanding = {
                    let out = lock(&shared.out);
                    out.close_now_id.is_some() && out.close_now_open && !out.retried
                };
                if outstanding {
                    {
                        let mut out = lock(&shared.out);
                        out.subscribed = false;
                        out.summary_sent = false;
                    }
                    shared.retry_close_now();
                    self.stream_closed_deadline =
                        Some(now(shared) + clamp_bound(self.bounds.stop_wait));
                    Step::Continue
                } else {
                    let mut out = lock(&shared.out);
                    out.subscribed = false;
                    out.summary_sent = false;
                    Step::Fail(stream_closed_text())
                }
            }
            "turn_completed" => {
                if self.mode == RestMode::Session {
                    self.record_turn_outcome(&value);
                    self.fold(raw);
                    self.turn_started = false;
                    return Step::Continue;
                }
                if !self.turn_started {
                    // Before our turn: fold only when the gate admits, never
                    // flags and never a close.
                    if self.admitted(&value) {
                        self.fold(raw);
                    }
                    return Step::Continue;
                }
                lock(&shared.out).steerable = false;
                self.record_turn_outcome(&value);
                self.fold(raw);
                Step::CloseOnce
            }
            "fiber_exited" => {
                if self.mode == RestMode::Session {
                    self.fold(raw);
                    return Step::Continue;
                }
                self.on_exited(raw, &value)
            }
            // The hub speaks first and once: a later `hub_hello` is a
            // reply kind with no table row, so it fails closed instead
            // of folding as an event (rule 12).
            "hub_hello" => Step::Fail(crash_text(format!(
                "protocol error: hub_hello after the first line: {}",
                first80(raw)
            ))),
            _ => {
                if kind == "turn_started" && self.is_own_turn_started(&value) {
                    self.turn_started = true;
                    lock(&shared.out).steerable = self.mode == RestMode::Turn;
                }
                if kind == "steering_applied"
                    && let Some(id) = value
                        .get("payload")
                        .and_then(|p| p.get("command_id"))
                        .and_then(|c| c.as_str())
                    && lock(&shared.out).steer_ids.iter().any(|s| s == id)
                {
                    (self.on)(Event::Steered(id.to_string()));
                }
                if self.admitted(&value) {
                    self.fold(raw);
                }
                Step::Continue
            }
        }
    }

    fn command_name(&self, cid: &str) -> &str {
        if cid == self.start_id {
            "start"
        } else if cid == self.sub_id {
            "subscribe"
        } else if cid == self.prompt_id {
            "prompt"
        } else if self.close_id.as_deref() == Some(cid) {
            "close"
        } else {
            "unknown command"
        }
    }

    /// C's `turn_started`: a `turn_started` whose `payload.input` carries the
    /// prompt command id.
    fn is_own_turn_started(&self, value: &serde_json::Value) -> bool {
        value
            .get("payload")
            .and_then(|p| p.get("input"))
            .and_then(|i| i.as_array())
            .is_some_and(|items| {
                items.iter().any(|item| {
                    item.get("command_id").and_then(|c| c.as_str()) == Some(&self.prompt_id)
                })
            })
    }

    /// The history gate: a line read after the subscribe ack is admitted to
    /// the fold when C's turn has started, or when its `seq` passes the
    /// subscribe ack's `last_seq`. A missing `last_seq` means every line is
    /// live. Everything else is replayed history and is dropped.
    fn admitted(&self, value: &serde_json::Value) -> bool {
        if self.turn_started {
            return true;
        }
        let Some(last) = self.last_seq else {
            return true;
        };
        value
            .get("seq")
            .and_then(|s| s.as_u64())
            .is_some_and(|seq| seq > last)
    }

    fn fold(&mut self, raw: &[u8]) {
        (self.on)(Event::Activity);
        if let Ok(value) = serde_json::from_slice::<serde_json::Value>(raw)
            && let Some(seq) = value.get("seq").and_then(|seq| seq.as_u64())
        {
            self.highest_seq = Some(self.highest_seq.map_or(seq, |seen| seen.max(seq)));
        }
        let changed = handle_line(raw, &mut self.state);
        let log = std::mem::take(&mut self.state.log);
        if !log.is_empty() {
            (self.on)(Event::Log(log));
        }
        if changed {
            (self.on)(Event::Progress(ProgressSnapshotRaw {
                last_tool: self.state.last_tool.clone(),
                tokens_so_far: self.state.tokens_so_far(),
                last_assistant: self.state.last_assistant.clone(),
                files_touched: self.state.files_touched.clone(),
                phase: self.state.phase.clone(),
                session_id: self.state.session_id.clone(),
                compactions: self.state.compactions.clone(),
                usage: self
                    .state
                    .observed_usage()
                    .map(crate::Usage::from)
                    .unwrap_or_default(),
            }));
        }
    }

    /// A `turn_completed` read after C's `turn_started` decides the verdict:
    /// only `completed` with no questions can end Done. A first failure wins
    /// and stays: a later completed turn never clears it.
    fn record_turn_outcome(&mut self, value: &serde_json::Value) {
        let payload = value.get("payload");
        if self.questions.is_none()
            && payload.is_some_and(|payload| super::questions_section(payload).is_some())
            && let Some(questions) = payload.and_then(|payload| payload.get("questions"))
        {
            self.questions = Some(questions.clone());
        }
        match payload
            .and_then(|p| p.get("outcome"))
            .and_then(|o| o.as_str())
        {
            Some("completed") => {
                self.completed_ok = true;
            }
            Some(outcome) => {
                if self.bad_outcome.is_none() {
                    self.bad_outcome = Some(outcome.to_string());
                }
            }
            None => {
                if self.bad_outcome.is_none() {
                    self.bad_outcome = Some("missing".to_string());
                }
            }
        }
    }

    /// A `fiber_exited` read after C's `turn_started` is the verdict at any
    /// `seq`. Before C's turn it is live only past `last_seq`, and a live one
    /// ends the run as an error: the turn never started. At or below
    /// `last_seq`, read before C's turn, it is replayed history and ignored.
    fn on_exited(&mut self, raw: &[u8], value: &serde_json::Value) -> Step {
        if self.turn_started {
            return Step::End(self.verdict(raw));
        }
        let live = match self.last_seq {
            None => true,
            Some(last) => match value.get("seq").and_then(|s| s.as_u64()) {
                None => true,
                Some(seq) => seq > last,
            },
        };
        if !live {
            return Step::Continue;
        }
        Step::End(self.pre_turn_exit(value))
    }

    /// Fold the verdict line and carry renderable turn questions into the
    /// exit payload when it has none. `finish` then selects NeedsContext (or
    /// DoneWithConcerns for a denial). A failed outcome still wins; Done needs
    /// an admitted `completed` turn.
    fn verdict(&mut self, raw: &[u8]) -> BackendResult {
        self.fold(raw);
        if let Some(questions) = self.questions.as_ref() {
            let exited_has_questions = self
                .state
                .exited
                .as_ref()
                .and_then(|exited| exited.get("payload"))
                .is_some_and(|payload| super::questions_section(payload).is_some());
            if !exited_has_questions
                && let Some(payload) = self
                    .state
                    .exited
                    .as_mut()
                    .and_then(|exited| exited.get_mut("payload"))
                    .and_then(serde_json::Value::as_object_mut)
            {
                payload.insert("questions".to_string(), questions.clone());
            }
        }
        // Calls the run ended before they were answered are still logged.
        let open = self.state.open_events();
        if !open.is_empty() {
            (self.on)(Event::Log(open));
        }
        let mut res = finish(std::mem::take(&mut self.state), true, "", None);
        if res.is_error == Some(false) {
            if let Some(outcome) = self.bad_outcome.as_deref() {
                res.is_error = Some(true);
                res.text = crash_text(format!("turn outcome {outcome}: the turn did not complete"));
            } else if !self.completed_ok {
                res.is_error = Some(true);
                res.text = crash_text("session exited without a completed turn".to_string());
            }
        }
        res
    }

    /// The turn never started: an error with the exit reason, never Done. It
    /// ends in its own fixed sentence, so hub text never ends the error.
    fn pre_turn_exit(&mut self, value: &serde_json::Value) -> BackendResult {
        let payload = value.get("payload");
        let code = payload
            .and_then(|p| p.get("exit_code"))
            .and_then(|c| c.as_i64());
        let message = payload
            .and_then(|p| p.get("error"))
            .and_then(|e| e.get("message"))
            .and_then(|m| m.as_str())
            .or_else(|| {
                payload
                    .and_then(|p| p.get("error"))
                    .and_then(|e| e.as_str())
            });
        let reason = match (code, message) {
            (Some(code), Some(message)) => format!("exit_code {code}: {message}"),
            (Some(code), None) => format!("exit_code {code}"),
            (None, Some(message)) => message.to_string(),
            (None, None) => "no exit details".to_string(),
        };
        crash_result(
            self.session_id.clone(),
            &self.state,
            format!(
                "session exited before the turn started ({reason})\nThe run ended before the turn started."
            ),
        )
    }
}

/// Run one step: send `close` once, end the run, or crash it. Returns `None`
/// to keep reading.
fn apply_step(conn: &mut HubConn, rest: &mut Rest, step: Step) -> Option<BackendResult> {
    match step {
        Step::Continue => None,
        Step::CloseOnce => {
            if !rest.closed {
                rest.closed = true;
                if let Some(session_id) = rest.session_id.clone() {
                    let id = new_command_id();
                    // No plain `close` once a `close now` went out or the
                    // stop is under way (R12); an attempted write is kept so
                    // reconnect can resend it with the same id.
                    match lock(&conn.shared.out)
                        .send_session_checked(&id, &close_command(&id, &session_id))
                    {
                        SendResult::Sent | SendResult::Failed => rest.close_id = Some(id),
                        SendResult::Skipped => {}
                    }
                }
            }
            None
        }
        Step::End(result) => {
            // The verdict flag (R1): no command goes out after it, and a
            // late `kill` is a no-op.
            lock(&conn.shared.out).ended = true;
            Some(result)
        }
        Step::Fail(text) => Some(fail_with_cleanup(conn, rest, text)),
    }
}

/// Crash after the `start` answer, on a live connection: one best-effort
/// `close now`, then the crash. The attempt re-subscribes at `summary` when
/// the connection holds no subscription, so it still lands after the hub
/// dropped the subscription. Skipped when no session is open or a `close
/// now` already went out. It still runs after a plain `close` went out: a
/// crash in a later turn would otherwise leave the session running.
fn fail_with_cleanup(conn: &mut HubConn, rest: &mut Rest, text: String) -> BackendResult {
    conn.shared.close_now_once();
    rest.crash(text)
}

/// A hub line must be JSON with a string `kind`; anything else is a crash
/// naming the first 80 bytes.
fn parse_line(raw: &[u8]) -> Result<(String, serde_json::Value), String> {
    let value: serde_json::Value = serde_json::from_slice(raw).map_err(|_| {
        crash_text(format!(
            "protocol error: hub line is not JSON: {}",
            first80(raw)
        ))
    })?;
    let kind = value.get("kind").and_then(|k| k.as_str()).ok_or_else(|| {
        crash_text(format!(
            "protocol error: hub line has no string kind: {}",
            first80(raw)
        ))
    })?;
    Ok((kind.to_string(), value))
}

/// The `command_id` a hub answer carries, when it carries a string one.
fn accepted_id(value: &serde_json::Value) -> Option<&str> {
    value
        .get("payload")
        .and_then(|p| p.get("command_id"))
        .and_then(|c| c.as_str())
}

/// A repository offer is never answered, so a dropped or folded offer would
/// block: the client never resolves one, and every offer ends the run.
fn repository_offer_text() -> String {
    crash_text(
        "repository offer repository_code_offered cannot be answered; ending the run".to_string(),
    )
}

/// A hub command with no answer when the connection dropped is not resent:
/// before the `start` answer the session may exist, after it the session may
/// still be running.
fn lost_before_start_text(start_id: &str) -> String {
    crash_text(format!(
        "No answer before the connection was lost. Start {start_id} is unanswered; the session may exist"
    ))
}

fn lost_text(session_id: &str) -> String {
    crash_text(format!(
        "No answer before the connection was lost. Session {session_id} gave no verdict; the session may still be running"
    ))
}

/// A run that ended in error. It keeps what the stream showed before: the
/// denials, the usage so far, the version and the model, so a lost hub does
/// not make a run's spend vanish.
fn crash_result(
    session_id: Option<String>,
    state: &super::FiberState,
    text: String,
) -> BackendResult {
    BackendResult {
        text,
        session_id,
        is_error: Some(true),
        clean_exit: false,
        permission_denials: state.denial_list(),
        usage: state.observed_usage(),
        version: state.version.clone(),
        model: state.model.clone(),
        ..Default::default()
    }
}
