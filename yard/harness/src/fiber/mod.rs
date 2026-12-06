//! Fiber: a harness whose sessions run in a daemon, its hub, reached over
//! a Unix socket. Nothing is spawned: the client connects to
//! `<FIBER_HOME>/run/hub`, starts or resumes a supervised session, sends
//! the prompt, and reads `fiber_exited` as the verdict.
//!
//! The daemon runs the session, so the session never gets the job's
//! environment: `[harness.fiber] carries_env = false`. The only value read
//! from the job's environment is `FIBER_HOME`, which names the hub.
//!
//! `hub` is copied from aakshintala/switchyard
//! `delegate/src/backends/fiber/hub.rs`. The stream parser below
//! (`FiberState` to `usage_and_cost`) is copied from
//! `delegate/src/backends/fiber/mod.rs`, `model_reference` from the same
//! file, and the steer request's settlement ([`disposition`]) from
//! `delegate/src/session/fiber.rs`, all at commit
//! c974031163a213145c8680db1ac68073eff773ad. The types the copy reads
//! (`BackendResult`, `HubEvent`, `ProgressSnapshotRaw`, `Tokens`) are
//! `delegate`'s, cut to the fields it uses. Not copied: `delegate`'s
//! `fiber ask` argv and its `resolve_bin` (the hub is reached by socket,
//! not by program), its reviewer override, and its `add_dirs`.
//!
//! Added here: [`attempt`], which runs one turn through the hub under the
//! idle, tool idle and deadline windows and a stop, and gives the result as
//! an [`Outcome`]; and the reading of `compaction_completed`.

pub mod hub;

use crate::{Clock, Ended, Event, Handle, Outcome, Spec, Usage};
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const NO_RESULT: &str = "no result line";

/// How often the windows and the stop flag are checked.
const TICK: Duration = Duration::from_millis(200);

/// What the hub client returns when the run ends.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BackendResult {
    pub text: String,
    pub session_id: Option<String>,
    pub usage: Option<Tokens>,
    /// Cost the hub reported itself.
    pub cost_usd: Option<f64>,
    /// True when the amount is the hub's estimate rather than a metered
    /// charge; meaningful only when `cost_usd` is `Some`.
    pub cost_estimated: bool,
    pub is_error: Option<bool>,
    pub clean_exit: bool,
    pub stderr: String,
    /// Tool calls a reviewer denied.
    pub permission_denials: Vec<Value>,
    /// HTTP status the provider reported with an error.
    pub provider_status: Option<u16>,
}

/// Token counts as the hub gives them.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Tokens {
    pub input_tokens: f64,
    pub output_tokens: f64,
    pub cache_read_tokens: f64,
    pub cache_write_tokens: f64,
}

/// Live progress fields carried by each `HubEvent::Progress`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProgressSnapshotRaw {
    pub last_tool: Option<String>,
    pub tokens_so_far: f64,
    pub last_assistant: Option<String>,
    pub files_touched: Vec<String>,
    pub phase: Option<String>,
    pub session_id: Option<String>,
    /// The context size before each completed compaction, in order.
    pub compactions: Vec<u64>,
}

/// Signals from a running session. `Activity` fires on every line folded.
#[derive(Debug, Clone)]
pub enum HubEvent {
    Progress(ProgressSnapshotRaw),
    Stderr,
    Activity,
}

pub type EventFn<'a> = &'a (dyn Fn(HubEvent) + Sync);

fn homedir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// Strip a `fiber/` prefix to Fiber's own `provider/model` reference.
pub fn model_reference(model: &str) -> &str {
    model.strip_prefix("fiber/").unwrap_or(model)
}

/// The hub's socket for a job: `FIBER_HOME` from the job's environment when
/// it sets one, else the process's, else `~/.fiber`.
pub fn socket(spec: &Spec) -> Result<PathBuf, String> {
    let given = spec
        .env
        .iter()
        .rev()
        .find(|(k, _)| k == "FIBER_HOME")
        .map(|(_, v)| std::ffi::OsString::from(v));
    let home = match given {
        Some(v) => hub::fiber_home_from(Some(v)),
        None => hub::fiber_home(),
    }?;
    hub::hub_socket_path(&home)
}

/// One attempt through the hub: start a session (or resume `spec.resume`),
/// send the prompt and hold the turn to its verdict. A stop, the deadline,
/// or no line for the idle window (the tool idle window while a tool runs)
/// sends `close now`; the run then ends with the hub's verdict or the
/// client's stop text.
pub(crate) fn attempt(
    spec: &Spec,
    handle: &Handle,
    clock: &dyn Clock,
    on: &mut dyn FnMut(&Event),
) -> Outcome {
    let socket = match socket(spec) {
        Ok(s) => s,
        Err(e) => {
            return outcome(
                crash(spec.resume.clone(), e),
                spec.resume.as_deref(),
                Ended::Exited,
            );
        }
    };
    let request = hub::HubRequest {
        cwd: spec.cwd.display().to_string(),
        model: spec.model.clone(),
        prompt: spec.prompt.clone(),
        bounds: hub::Bounds::default(),
        overrides: Vec::new(),
        add_dirs: Vec::new(),
        resume: spec.resume.clone(),
    };
    let hub::HubRun { control, drive } = hub::spawn_turn(request, socket);
    // What the driver thread saw: when a line last arrived, whether a tool
    // is running, and the session id once shown.
    let seen = Arc::new(Mutex::new(Seen {
        last: clock.now(),
        in_tool: false,
        session: None,
        compactions: Vec::new(),
    }));
    let mut compacted = 0;
    let done = Arc::new(AtomicBool::new(false));
    let mut ended = Ended::Exited;
    let mut shown: Option<String> = None;
    let result = std::thread::scope(|scope| {
        let (seen_d, done_d) = (Arc::clone(&seen), Arc::clone(&done));
        let driver = scope.spawn(move || {
            let on_hub = move |event: HubEvent| {
                let mut s = seen_d.lock().unwrap_or_else(|e| e.into_inner());
                match event {
                    HubEvent::Activity | HubEvent::Stderr => s.last = clock.now(),
                    HubEvent::Progress(p) => {
                        s.last = clock.now();
                        s.in_tool = p.phase.as_deref() == Some("running_tool");
                        if s.session.is_none() {
                            s.session = p.session_id;
                        }
                        s.compactions = p.compactions;
                    }
                }
            };
            let result = drive(&on_hub);
            done_d.store(true, Ordering::SeqCst);
            result
        });
        let mut stopped = false;
        while !done.load(Ordering::SeqCst) {
            std::thread::sleep(TICK);
            let (last, in_tool) = {
                let s = seen.lock().unwrap_or_else(|e| e.into_inner());
                (s.last, s.in_tool)
            };
            report(&seen, &mut shown, &mut compacted, on);
            if stopped {
                continue;
            }
            let window = if in_tool {
                (spec.tool_idle, Ended::ToolIdle)
            } else {
                (spec.idle, Ended::Idle)
            };
            let why = if handle.stopping() {
                Some(Ended::Stopped)
            } else {
                crate::process::expired(clock.now(), last, spec.deadline, window)
            };
            if let Some(why) = why {
                ended = why;
                stopped = true;
                control.kill();
            }
        }
        driver
            .join()
            .unwrap_or_else(|_| crash(spec.resume.clone(), "the hub client panicked".to_string()))
    });
    report(&seen, &mut shown, &mut compacted, on);
    if shown.is_none()
        && let Some(id) = result.session_id.clone().or_else(|| spec.resume.clone())
    {
        on(&Event::Session(id));
    }
    let out = outcome(result, spec.resume.as_deref(), ended);
    if out.usage != Usage::default() {
        on(&Event::Usage(out.usage));
    }
    out
}

struct Seen {
    last: Instant,
    in_tool: bool,
    session: Option<String>,
    compactions: Vec<u64>,
}

/// Give `on` the session the first time it is seen, and each compaction
/// not given yet. Fiber reports no context size after a compaction, so
/// `after` is 0.
fn report(
    seen: &Mutex<Seen>,
    shown: &mut Option<String>,
    compacted: &mut usize,
    on: &mut dyn FnMut(&Event),
) {
    let (session, compactions) = {
        let s = seen.lock().unwrap_or_else(|e| e.into_inner());
        (s.session.clone(), s.compactions.clone())
    };
    if shown.is_none()
        && let Some(id) = session
    {
        on(&Event::Session(id.clone()));
        *shown = Some(id);
    }
    for before in compactions.iter().skip(*compacted) {
        on(&Event::Compacted {
            before: *before,
            after: 0,
        });
    }
    *compacted = compactions.len().max(*compacted);
}

fn crash(session_id: Option<String>, text: String) -> BackendResult {
    BackendResult {
        text,
        session_id,
        is_error: Some(true),
        ..Default::default()
    }
}

/// The hub's result as the crate's [`Outcome`]. The hub reports usage once,
/// at the end, for this run's own turns.
pub fn outcome(r: BackendResult, resumed: Option<&str>, ended: Ended) -> Outcome {
    let usage = r
        .usage
        .map(|t| Usage {
            input: t.input_tokens as u64,
            output: t.output_tokens as u64,
            cache_read: t.cache_read_tokens as u64,
            cache_write: t.cache_write_tokens as u64,
        })
        .unwrap_or_default();
    let mut out = Outcome {
        is_error: r.is_error,
        api_error_status: r.provider_status,
        usage,
        cost_usd: r.cost_usd,
        cost_estimated: r.cost_estimated,
        session_id: r.session_id.or_else(|| resumed.map(String::from)),
        clean_exit: r.clean_exit,
        stderr: r.stderr,
        ended,
        ..Outcome::default()
    };
    if r.is_error == Some(false) {
        out.text = r.text;
    } else {
        out.limit = crate::claude::is_limit(&r.text);
        out.error = Some(if r.text.is_empty() {
            "the harness reported an error".to_string()
        } else {
            r.text
        });
    }
    out
}

/// What a hub line settles for a `prompt` or `steer` the client sent with
/// `command_id`, if anything (Fiber's docs/events.md). A `steer` asks the
/// running turn to take a message; it is settled when the turn applies it
/// (`steering_applied`), queues it for the turn's next step
/// (`steering_queue`), or starts a new turn with it (`turn_started`). A
/// `prompt` the hub rejects `busy` while a turn runs is sent again as a
/// steer, once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Disposition {
    Started(String),
    Steered(String),
    RetrySteer,
    Rejected(String),
}

/// What a hub line settles for the pending command, if anything.
pub fn disposition(event: &Value, command_id: &str, steer: bool) -> Option<Disposition> {
    let kind = event.get("kind").and_then(Value::as_str).unwrap_or("");
    let payload = event.get("payload").unwrap_or(&Value::Null);
    let names_command =
        |item: &Value| item.get("command_id").and_then(Value::as_str) == Some(command_id);
    match kind {
        "turn_started"
            if payload
                .get("input")
                .and_then(Value::as_array)
                .is_some_and(|input| input.iter().any(names_command)) =>
        {
            Some(Disposition::Started(envelope_turn_id(event)))
        }
        // An applied steer and a queued one both settle the pending steer.
        // The queue names each message it holds in `messages[]`.
        "steering_applied" if names_command(payload) => {
            Some(Disposition::Steered(envelope_turn_id(event)))
        }
        "steering_queue"
            if payload
                .get("messages")
                .and_then(Value::as_array)
                .is_some_and(|messages| messages.iter().any(names_command)) =>
        {
            Some(Disposition::Steered(envelope_turn_id(event)))
        }
        "command_rejected" if names_command(payload) => {
            let code = payload
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("rejected");
            if !steer && code == "busy" {
                return Some(Disposition::RetrySteer);
            }
            Some(Disposition::Rejected(format!(
                "hub rejected {code}: {}",
                payload.get("message").and_then(Value::as_str).unwrap_or("")
            )))
        }
        _ => None,
    }
}

fn envelope_turn_id(event: &Value) -> String {
    event
        .get("turn_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Pure parse of a recorded Fiber stream. Live runs use the hub driver.
pub fn parse_stdout(stdout: &str, clean_exit: bool, stderr: &str) -> BackendResult {
    let mut state = FiberState::default();
    for line in stdout.split_inclusive('\n') {
        handle_line(line.as_bytes(), &mut state);
    }
    finish(state, clean_exit, stderr, None)
}

/// One tool call's reviewer trail, keyed by `action_id`. The first request,
/// the first resolution and the first completion for an action win.
#[derive(Debug, Default)]
struct ActionRecord {
    action_id: Option<String>,
    tool_name: Option<String>,
    command: Option<String>,
    resolution: Option<ActionResolution>,
    completion: Option<ActionCompletion>,
}

#[derive(Debug)]
struct ActionResolution {
    decision: String,
    decided_by: Option<String>,
    reason: Option<String>,
}

#[derive(Debug)]
struct ActionCompletion {
    status: String,
    reason: Option<String>,
}

#[derive(Debug, Default)]
struct FiberState {
    session_id: Option<String>,
    last_tool: Option<String>,
    files_touched: Vec<String>,
    last_assistant: Option<String>,
    phase: Option<String>,
    usage_by_generation: HashMap<String, (f64, f64)>,
    exited: Option<serde_json::Value>,
    exited_session: Option<String>,
    actions: HashMap<String, ActionRecord>,
    action_order: Vec<String>,
    anonymous_actions: u64,
    /// The first `notice` with `payload.code == "no_model"`: Fiber denied
    /// every reviewed tool call for lack of a reviewer model. The run can
    /// still exit 0 with `turn_completed` completed; the result is an error
    /// whose text starts with this message.
    notice_no_model: Option<String>,
    /// Added here: the context size before each completed compaction.
    compactions: Vec<u64>,
}

impl FiberState {
    fn tokens_so_far(&self) -> f64 {
        self.usage_by_generation.values().map(|(i, o)| i + o).sum()
    }

    /// The denial list, in the order each action first appeared. An action
    /// is a denial when a reviewer-set member denied it (`reviewer`,
    /// `no_reviewer` or `budget`) or when its call completed as denied.
    /// Keys with unknown values are omitted, never invented.
    fn denial_list(&self) -> Vec<serde_json::Value> {
        fn reviewer_set(s: &str) -> bool {
            matches!(s, "reviewer" | "no_reviewer" | "budget")
        }
        let mut out = Vec::new();
        for key in &self.action_order {
            let Some(rec) = self.actions.get(key) else {
                continue;
            };
            let resolution_denial = rec.resolution.as_ref().is_some_and(|r| {
                r.decision == "deny" && r.decided_by.as_deref().is_some_and(reviewer_set)
            });
            let completed_denied = rec
                .completion
                .as_ref()
                .is_some_and(|c| c.status == "denied");
            if !(resolution_denial || completed_denied) {
                continue;
            }
            let mut obj = serde_json::Map::new();
            if let Some(name) = &rec.tool_name {
                obj.insert("tool_name".into(), name.clone().into());
            }
            if let Some(id) = &rec.action_id {
                obj.insert("action_id".into(), id.clone().into());
            }
            if let Some(resolution) = &rec.resolution {
                if let Some(decided_by) = &resolution.decided_by {
                    obj.insert("decided_by".into(), decided_by.clone().into());
                }
                if let Some(reason) = &resolution.reason {
                    obj.insert("reason".into(), reason.clone().into());
                }
            } else if let Some(completion) = &rec.completion
                && let Some(reason) = &completion.reason
            {
                obj.insert("reason".into(), reason.clone().into());
            }
            if let Some(command) = &rec.command {
                obj.insert("command".into(), command.clone().into());
            }
            out.push(serde_json::Value::Object(obj));
        }
        out
    }
}

fn finite(v: Option<&serde_json::Value>) -> f64 {
    v.and_then(|n| n.as_f64())
        .filter(|n| n.is_finite())
        .unwrap_or(0.0)
}

fn cache_write_tokens(tokens: Option<&serde_json::Value>) -> f64 {
    let Some(cw) = tokens.and_then(|t| t.get("cache_write")) else {
        return 0.0;
    };
    if let Some(n) = cw.as_f64().filter(|n| n.is_finite()) {
        return n;
    }
    if let Some(obj) = cw.as_object() {
        return obj
            .values()
            .filter_map(|v| v.as_f64())
            .filter(|n| n.is_finite())
            .sum();
    }
    0.0
}

/// A non-empty string field of a payload object, or `None` when unknown.
fn non_empty(payload: Option<&serde_json::Value>, key: &str) -> Option<String> {
    payload
        .and_then(|p| p.get(key))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// One string argument of a tool call (`command`, `path`, ...). `arguments`
/// is an object, or a string holding raw text when it was not JSON.
fn tool_argument(arguments: Option<&serde_json::Value>, key: &str) -> Option<String> {
    match arguments {
        Some(serde_json::Value::Object(obj)) => obj
            .get(key)
            .and_then(|c| c.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        Some(serde_json::Value::String(raw)) => serde_json::from_str::<serde_json::Value>(raw)
            .ok()
            .and_then(|v| tool_argument(Some(&v), key)),
        _ => None,
    }
}

/// The `command` argument of a tool call.
fn request_command(arguments: Option<&serde_json::Value>) -> Option<String> {
    tool_argument(arguments, "command")
}

/// The record for one event's action. An event without `action_id` gets its
/// own key, so it is never merged with another.
fn action_record<'a>(ev: &serde_json::Value, state: &'a mut FiberState) -> &'a mut ActionRecord {
    let key = ev
        .get("action_id")
        .and_then(|a| a.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            state.anonymous_actions += 1;
            format!("\u{0}anonymous:{}", state.anonymous_actions)
        });
    if !state.actions.contains_key(&key) {
        let action_id = if key.starts_with('\u{0}') {
            None
        } else {
            Some(key.clone())
        };
        state.action_order.push(key.clone());
        state.actions.insert(
            key.clone(),
            ActionRecord {
                action_id,
                ..Default::default()
            },
        );
    }
    state.actions.get_mut(&key).expect("just inserted")
}

fn record_request(ev: &serde_json::Value, state: &mut FiberState) {
    let rec = action_record(ev, state);
    if rec.tool_name.is_none() {
        let payload = ev.get("payload");
        rec.tool_name = non_empty(payload, "name");
        rec.command = request_command(payload.and_then(|p| p.get("arguments")));
    }
}

fn record_resolution(ev: &serde_json::Value, state: &mut FiberState) {
    let rec = action_record(ev, state);
    if rec.resolution.is_none() {
        let payload = ev.get("payload");
        rec.resolution = Some(ActionResolution {
            decision: non_empty(payload, "decision").unwrap_or_default(),
            decided_by: non_empty(payload, "decided_by"),
            reason: non_empty(payload, "reason"),
        });
    }
}

fn record_completion(ev: &serde_json::Value, state: &mut FiberState) {
    let rec = action_record(ev, state);
    if rec.completion.is_none() {
        let payload = ev.get("payload");
        rec.completion = Some(ActionCompletion {
            status: non_empty(payload, "status").unwrap_or_default(),
            reason: non_empty(payload, "reason"),
        });
    }
}

/// Fold one stdout line into the state. Unparseable lines are ignored.
/// Returns whether a progress event should fire.
fn handle_line(line: &[u8], state: &mut FiberState) -> bool {
    let trimmed = String::from_utf8_lossy(line).trim().to_string();
    if trimmed.is_empty() {
        return false;
    }
    let ev: serde_json::Value = match serde_json::from_str(&trimmed) {
        Ok(v) => v,
        Err(_) => return false,
    };
    let Some(kind) = ev.get("kind").and_then(|k| k.as_str()) else {
        return false;
    };
    let mut changed = false;
    if state.session_id.is_none()
        && let Some(sid) = ev.get("session_id").and_then(|s| s.as_str())
        && !sid.is_empty()
    {
        state.session_id = Some(sid.to_string());
        changed = true;
    }
    let payload = ev.get("payload");
    match kind {
        "tool_call_requested" => {
            record_request(&ev, state);
            if let Some(name) = payload.and_then(|p| p.get("name")).and_then(|n| n.as_str())
                && !name.is_empty()
            {
                state.last_tool = Some(name.to_string());
            }
            state.phase = Some("running_tool".into());
            if (state.last_tool.as_deref() == Some("edit")
                || state.last_tool.as_deref() == Some("write"))
                && let Some(path) = tool_path(payload.and_then(|p| p.get("arguments")))
                && !state.files_touched.contains(&path)
            {
                state.files_touched.push(path);
            }
            true
        }
        "text_completed" => {
            if let Some(text) = payload.and_then(|p| p.get("text")).and_then(|t| t.as_str()) {
                let truncated: String = text.chars().take(200).collect();
                state.last_assistant = Some(truncated);
                state.phase = Some("responding".into());
                return true;
            }
            changed
        }
        "assistant_message_delta" => changed,
        "usage_recorded" => {
            let generation = payload
                .and_then(|p| p.get("generation_id"))
                .and_then(|g| g.as_str())
                .unwrap_or("");
            if generation.is_empty() {
                return changed;
            }
            let tokens = payload.and_then(|p| p.get("tokens"));
            let input = finite(tokens.and_then(|t| t.get("input")));
            let output = finite(tokens.and_then(|t| t.get("output")));
            let prev = state.usage_by_generation.get(generation).copied();
            if prev != Some((input, output)) {
                state
                    .usage_by_generation
                    .insert(generation.to_string(), (input, output));
                return true;
            }
            changed
        }
        "permission_resolved" => {
            record_resolution(&ev, state);
            changed
        }
        "tool_call_completed" => {
            record_completion(&ev, state);
            changed
        }
        "turn_completed" => changed,
        // Added here: Fiber's docs/events.md, "compaction_completed".
        "compaction_completed" => {
            if payload
                .and_then(|p| p.get("outcome"))
                .and_then(|o| o.as_str())
                == Some("completed")
            {
                state.compactions.push(
                    payload
                        .and_then(|p| p.get("tokens_before"))
                        .and_then(|t| t.as_u64())
                        .unwrap_or(0),
                );
                return true;
            }
            changed
        }
        "notice" => {
            if state.notice_no_model.is_none()
                && payload.and_then(|p| p.get("code")).and_then(|c| c.as_str()) == Some("no_model")
                && let Some(message) = payload
                    .and_then(|p| p.get("message"))
                    .and_then(|m| m.as_str())
            {
                state.notice_no_model = Some(message.to_string());
            }
            changed
        }
        "fiber_exited" => {
            state.exited = Some(ev.clone());
            state.exited_session = ev
                .get("session_id")
                .and_then(|s| s.as_str())
                .map(str::to_string);
            changed
        }
        _ => changed,
    }
}

/// The `path` argument of an `edit` or `write` call.
fn tool_path(arguments: Option<&serde_json::Value>) -> Option<String> {
    tool_argument(arguments, "path")
}

/// Turn the terminal `fiber_exited` (or the lack of one) into the normalized result.
fn finish(
    state: FiberState,
    clean_exit: bool,
    stderr: &str,
    _stdin_err: Option<String>,
) -> BackendResult {
    let permission_denials = state.denial_list();
    let session_id = state.session_id.or(state.exited_session);
    let notice_no_model = state.notice_no_model;
    let Some(exited) = state.exited else {
        // No `fiber_exited`: the process died before finishing. The stderr
        // tail is the text; without stderr it is still an error with no text.
        let text = if stderr.is_empty() {
            NO_RESULT.to_string()
        } else {
            stderr.to_string()
        };
        return BackendResult {
            text: prefix_notice(text, notice_no_model.as_deref()),
            session_id,
            is_error: Some(true),
            clean_exit,
            stderr: stderr.to_string(),
            permission_denials,
            ..Default::default()
        };
    };
    let payload = exited.get("payload").cloned().unwrap_or_default();
    let exit_code = payload
        .get("exit_code")
        .and_then(|c| c.as_i64())
        .unwrap_or(1);
    let has_error = payload.get("error").is_some() || notice_no_model.is_some();
    let is_error = Some(!(clean_exit && exit_code == 0 && !has_error));
    let text = payload
        .get("text")
        .and_then(|t| t.as_str())
        .map(str::to_string)
        .or_else(|| {
            payload
                .get("error")
                .and_then(|e| e.get("message"))
                .and_then(|m| m.as_str())
                .map(str::to_string)
        })
        .unwrap_or_default();
    let mut text = prefix_notice(text, notice_no_model.as_deref());
    if is_error == Some(false)
        && let Some(section) = questions_section(&payload)
    {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&section);
        // A denial wins: with any permission denial the questions stay in the text and the text ends with STATUS: DONE_WITH_CONCERNS, so finalize_run reports DONE_WITH_CONCERNS.
        text.push_str(if permission_denials.is_empty() {
            "\nSTATUS: NEEDS_CONTEXT"
        } else {
            "\nSTATUS: DONE_WITH_CONCERNS"
        });
    }
    let (usage, cost_usd, cost_estimated) = usage_and_cost(&payload);
    let provider_status = payload
        .get("error")
        .and_then(|e| e.get("provider"))
        .and_then(|p| p.get("status"))
        .and_then(|s| s.as_u64())
        .and_then(|s| u16::try_from(s).ok());
    BackendResult {
        text,
        session_id,
        usage,
        cost_usd,
        cost_estimated,
        is_error,
        clean_exit,
        stderr: stderr.to_string(),
        permission_denials,
        provider_status,
    }
}

/// Render `payload.questions` as a `Questions:` section. `Some` only when the
/// field is a non-empty array after skipping null and blank entries; any
/// other shape leaves the text exactly as it was. A string renders as
/// itself, an object with a string `question` renders that text with an
/// optional non-blank string `header` in brackets and each option's `label`
/// on its own indented line under it, and anything else renders as compact
/// JSON.
fn questions_section(payload: &serde_json::Value) -> Option<String> {
    let questions = payload.get("questions")?.as_array()?;
    let mut items: Vec<String> = Vec::new();
    for q in questions {
        if let Some(s) = q.as_str() {
            if s.trim().is_empty() {
                continue;
            }
            items.push(s.to_string());
        } else if let Some(obj) = q.as_object() {
            if let Some(question) = obj.get("question").and_then(|v| v.as_str()) {
                let mut item = if let Some(header) = obj
                    .get("header")
                    .and_then(|header| header.as_str())
                    .filter(|header| !header.trim().is_empty())
                {
                    format!("[{header}] {question}")
                } else {
                    question.to_string()
                };
                if let Some(options) = obj.get("options").and_then(|v| v.as_array()) {
                    for opt in options {
                        if let Some(label) = opt.get("label").and_then(|v| v.as_str())
                            && !label.trim().is_empty()
                        {
                            item.push_str(&format!("\n  - {label}"));
                        }
                    }
                }
                items.push(item);
            } else {
                items.push(q.to_string());
            }
        } else if !q.is_null() {
            items.push(q.to_string());
        }
    }
    if items.is_empty() {
        return None;
    }
    let mut section = String::from("Questions:");
    for (i, item) in items.iter().enumerate() {
        section.push_str(&format!("\n{}. {item}", i + 1));
    }
    Some(section)
}

/// Put a `no_model` notice message first: the result text starts with it,
/// followed by the run's own text when there is any.
fn prefix_notice(text: String, notice: Option<&str>) -> String {
    match notice {
        None => text,
        Some(message) if text.is_empty() || text == message => message.to_string(),
        Some(message) => format!("{message}\n{text}"),
    }
}

fn usage_and_cost(payload: &serde_json::Value) -> (Option<Tokens>, Option<f64>, bool) {
    let Some(usage) = payload.get("usage") else {
        return (None, None, false);
    };
    let Some(tokens) = usage.get("tokens") else {
        return (None, None, false);
    };
    let input = finite(tokens.get("input"));
    let output = finite(tokens.get("output"));
    let cache_read = finite(tokens.get("cache_read"));
    let cache_write = cache_write_tokens(Some(tokens));
    let cost = usage
        .get("cost")
        .and_then(|c| c.as_f64())
        .filter(|n| n.is_finite())
        .unwrap_or(0.0);
    let subscription = usage
        .get("subscription_cost")
        .and_then(|c| c.as_f64())
        .filter(|n| n.is_finite())
        .unwrap_or(0.0);
    // A positive subscription cost means the backend estimated the amount
    // rather than metering a charge; zero, absent, non-finite or negative
    // leaves the sum reported.
    let estimated = subscription > 0.0;
    (
        Some(Tokens {
            input_tokens: input,
            output_tokens: output,
            cache_read_tokens: cache_read,
            cache_write_tokens: cache_write,
        }),
        Some(cost + subscription),
        estimated,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_steer_is_settled_when_applied_queued_or_started() {
        let applied =
            json!({"kind":"steering_applied","turn_id":"t1","payload":{"command_id":"c1"}});
        assert_eq!(
            disposition(&applied, "c1", true),
            Some(Disposition::Steered("t1".into()))
        );
        let queued = json!({"kind":"steering_queue","turn_id":"t1","payload":{"messages":[{"command_id":"c0"},{"command_id":"c1"}]}});
        assert_eq!(
            disposition(&queued, "c1", true),
            Some(Disposition::Steered("t1".into()))
        );
        let other = json!({"kind":"steering_queue","turn_id":"t1","payload":{"messages":[{"command_id":"c0"}]}});
        assert_eq!(disposition(&other, "c1", true), None);
        let started =
            json!({"kind":"turn_started","turn_id":"t2","payload":{"input":[{"command_id":"c1"}]}});
        assert_eq!(
            disposition(&started, "c1", true),
            Some(Disposition::Started("t2".into()))
        );
    }

    #[test]
    fn a_busy_prompt_is_retried_as_a_steer_and_a_rejected_steer_is_not() {
        let busy = json!({"kind":"command_rejected","payload":{"command_id":"c1","code":"busy","message":"turn running"}});
        assert_eq!(
            disposition(&busy, "c1", false),
            Some(Disposition::RetrySteer)
        );
        assert_eq!(
            disposition(&busy, "c1", true),
            Some(Disposition::Rejected(
                "hub rejected busy: turn running".into()
            ))
        );
    }

    #[test]
    fn the_steer_request_names_the_session_and_the_text() {
        let line: Value = serde_json::from_str(&hub::steer_command("c1", "s1", "hi")).unwrap();
        assert_eq!(
            line,
            json!({"id":"c1","command":"steer","session_id":"s1","args":{"content":[{"type":"text","text":"hi"}]}})
        );
    }

    #[test]
    fn model_reference_strips_only_the_fiber_prefix() {
        assert_eq!(model_reference("fiber/p/m"), "p/m");
        assert_eq!(model_reference("p/m"), "p/m");
    }
}
