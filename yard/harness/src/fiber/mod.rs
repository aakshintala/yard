//! Fiber: a harness whose sessions run in a daemon, its hub, reached over
//! a Unix socket. Nothing is spawned: the client connects to
//! `<FIBER_HOME>/run/hub`, starts or resumes a supervised session, sends
//! the prompt, and reads `fiber_exited` as the verdict.
//!
//! The daemon runs the session, so the session never gets the job's
//! environment: `[harness.fiber] carries_env = false`. It gets the pairs
//! [`session_env`] picks, and `FIBER_HOME` names the hub.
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
//! an [`Outcome`]; the job's selected environment, including pinned tools,
//! through `start`'s `env` ([`session_env`]); the reading of `compaction_completed` and
//! `fiber_started`; the job's effort as Fiber's thinking level; the usage
//! a lost hub leaves; `cost: null` read as an unknown cost; the window a
//! lane's session compacts at as `compaction.tokens`; [`answers`], which says
//! whether the hub answers; the check of a role's own Fiber home (`clean`,
//! [`check_role_home`]); and [`forget`], which deletes a removed
//! worktree's sessions through the hub; and the log events for the
//! reviewer's decisions and calls (`reviewer`).

pub mod answers;
mod clean;
pub mod forget;
pub(crate) mod hub;
mod reviewer;
mod rules;
pub mod stop;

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
pub(crate) struct BackendResult {
    pub(crate) text: String,
    pub(crate) session_id: Option<String>,
    pub(crate) usage: Option<Tokens>,
    /// Cost the hub reported itself.
    pub(crate) cost_usd: Option<f64>,
    /// True when the amount is the hub's estimate rather than a metered
    /// charge; meaningful only when `cost_usd` is `Some`.
    pub(crate) cost_estimated: bool,
    pub(crate) is_error: Option<bool>,
    pub(crate) clean_exit: bool,
    pub(crate) stderr: String,
    /// Tool calls a reviewer denied.
    pub(crate) permission_denials: Vec<Value>,
    /// The last ending command denied by the reviewer, without its form.
    pub(crate) denied_ending: Option<Box<(String, String)>>,
    /// HTTP status the provider reported with an error.
    pub(crate) provider_status: Option<u16>,
    /// Fiber's version, from `fiber_started` or the hub's hello.
    pub(crate) version: Option<String>,
    /// The model id `usage_recorded` gave.
    pub(crate) model: Option<String>,
}

/// Token counts as the hub gives them.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Tokens {
    pub(crate) input_tokens: f64,
    pub(crate) output_tokens: f64,
    pub(crate) cache_read_tokens: f64,
    pub(crate) cache_write_tokens: f64,
}

/// Live progress fields carried by each `HubEvent::Progress`.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ProgressSnapshotRaw {
    pub(crate) last_tool: Option<String>,
    pub(crate) tokens_so_far: f64,
    pub(crate) last_assistant: Option<String>,
    pub(crate) files_touched: Vec<String>,
    pub(crate) phase: Option<String>,
    /// Last observed turn and tool state, independent of the watchdog phase.
    pub in_flight: crate::InFlight,
    pub(crate) session_id: Option<String>,
    /// The context size before each completed compaction, in order.
    pub(crate) compactions: Vec<u64>,
    /// The tokens `usage_recorded` showed so far, summed over generations.
    pub(crate) usage: Usage,
}

impl From<Tokens> for Usage {
    fn from(t: Tokens) -> Usage {
        Usage {
            input: t.input_tokens as u64,
            output: t.output_tokens as u64,
            cache_read: t.cache_read_tokens as u64,
            cache_write: t.cache_write_tokens as u64,
        }
    }
}

/// Signals from a running session. `Activity` fires on every line folded.
#[derive(Debug, Clone)]
pub(crate) enum HubEvent {
    /// The hub named the session, before any turn event need arrive.
    Session(String, std::sync::mpsc::Sender<()>),
    Progress(ProgressSnapshotRaw),
    Activity,
    /// The hub applied the steer the client sent with this id.
    Steered(String),
    /// What the lines just folded add to the session log: the model's text
    /// and the tool calls that completed.
    Log(Vec<Event>),
}

pub(crate) type EventFn<'a> = &'a (dyn Fn(HubEvent) + Sync);

fn homedir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// Strip a `fiber/` prefix to Fiber's own `provider/model` reference.
pub(crate) fn model_reference(model: &str) -> &str {
    model.strip_prefix("fiber/").unwrap_or(model)
}

/// Fiber has no effort setting, only a thinking level, and its names are
/// the job's (`low` to `max`; docs/model-routing.md, "Thinking"). A new
/// session takes it as `-c thinking=<level>`; a resumed one is switched
/// with a `model` command (see [`hub::HubRequest::thinking`]), unless its
/// last job ran at the same model and level ([`Spec::resume_same_level`]).
fn thinking_override(effort: Option<&str>) -> Vec<String> {
    effort
        .filter(|e| !e.is_empty())
        .map(|e| vec![format!("thinking={e}")])
        .unwrap_or_default()
}

/// The settings a new session starts with, as `-c` overrides: the job's
/// thinking level, and `compaction.tokens` when the job gives the window a
/// lane's session compacts at (`docs/design/pipeline.md`, section 4).
/// Fiber also compacts at `compaction.window_fraction` of the model's
/// context, left at its default, so a window over what the model holds
/// compacts at that fraction instead. A resumed session takes none: the
/// hub resumes a session with no overrides.
fn start_overrides(spec: &Spec) -> Vec<String> {
    let mut overrides = thinking_override(spec.effort.as_deref());
    if let Some(tokens) = spec.compact_tokens {
        overrides.push(format!("compaction.tokens={tokens}"));
    }
    if spec.startup.is_some() {
        // Exclude the home extensions and skill seen in the role trial; this
        // is not a general clean start for other accounts (harness.md).
        overrides.extend([
            "reviewer.enabled=true".to_string(),
            "sandbox.enabled=true".to_string(),
            "sandbox.allow_write=[]".to_string(),
            "sandbox.deny_read=[\"/etc/shadow\"]".to_string(),
            "extensions.\"github.com/aakshintala/fiber/extensions/codemode\".enabled=false"
                .to_string(),
            "extensions.\"github.com/aakshintala/fiber/providers/codex\".enabled=false".to_string(),
            "extensions.\"github.com/aakshintala/fiber/providers/opencode\".enabled=false"
                .to_string(),
            "skills.disabled=[\"code-review\"]".to_string(),
        ]);
    }
    overrides
}

/// A role always uses its account's home, not an inherited lane Fiber home.
fn role_home(spec: &Spec) -> Result<PathBuf, String> {
    spec.env
        .iter()
        .rev()
        .find(|(name, _)| name == "HOME")
        .map(|(_, value)| PathBuf::from(value))
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .filter(|home| home.is_absolute())
        .ok_or_else(|| "Fiber role start needs an absolute HOME".to_string())
}

/// What `yard doctor` says of the Fiber home in `home`, a role's own: the
/// check each start on `model` makes, and whether the hub there answers a
/// connection, which a start finds out by itself.
pub fn check_role_home(home: &std::path::Path, model: &str) -> Result<(), String> {
    clean::check(home, model)?;
    let socket = hub::hub_socket_path(&home.join(".fiber"))?;
    std::os::unix::net::UnixStream::connect(&socket)
        .map(drop)
        .map_err(|e| {
            let socket = socket.display();
            format!("no Fiber hub answers in the role's own home: {socket}: {e}")
        })
}

/// The hub's socket for a job: a role's own home, otherwise the lane's
/// `FIBER_HOME` or its default home.
pub(crate) fn socket(spec: &Spec) -> Result<PathBuf, String> {
    if spec.startup.is_some() {
        return hub::hub_socket_path(&role_home(spec)?.join(".fiber"));
    }
    socket_in(&spec.env)
}

/// [`socket`] for a job whose environment is `env`.
fn socket_in(env: &[(String, String)]) -> Result<PathBuf, String> {
    let given = env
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

/// The pairs `start` sets in the session's tool environment, each when the
/// job's environment sets it: the host's `RUST_TEST_THREADS` (worker.md
/// section 6c), an activation's `TMPDIR` (roles.md section 7), the mark by
/// which yard ends what the session started (worker.md section 7), the pinned
/// tools environment (section 9), and what its `yard` commands need
/// (harness.md, "One harness refused"). The hub logs these pairs in plain
/// text, so `YARD_TOKEN` is always sent empty, which `yard` reads as unset.
/// The hub builds every session's environment itself and takes nothing else
/// of the job's.
fn session_env(spec: &Spec) -> Vec<String> {
    crate::env::FIBER_SESSION
        .iter()
        .filter_map(|name| spec.env.iter().rev().find(|(k, _)| k == name))
        .map(|(k, v)| match k.as_str() {
            "YARD_TOKEN" => format!("{k}="),
            _ => format!("{k}={v}"),
        })
        .collect()
}

/// The steers of one attempt: each id with its text until the hub applies
/// it, and each applied id whose text is not known yet.
#[derive(Default)]
struct Steers {
    sent: Vec<(String, String)>,
    early: Vec<String>,
}

impl Steers {
    /// The steer `id` of `text` went out; true when the hub already applied
    /// it.
    fn sent(&mut self, id: String, text: &str) -> bool {
        if let Some(at) = self.early.iter().position(|e| *e == id) {
            self.early.remove(at);
            return true;
        }
        self.sent.push((id, text.to_string()));
        false
    }

    /// The hub applied steer `id`: its text, or None when that is not known
    /// yet (it is kept, and [`Steers::sent`] answers it).
    fn applied(&mut self, id: String) -> Option<String> {
        match self.sent.iter().position(|(sent, _)| *sent == id) {
            Some(at) => Some(self.sent.remove(at).1),
            None => {
                self.early.push(id);
                None
            }
        }
    }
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
    if spec.startup.is_some() {
        let checked = role_home(spec).and_then(|home| {
            clean::check(&home, &spec.model)?;
            rules::install(&home)
        });
        if let Err(error) = checked {
            return outcome(
                crash(spec.resume.clone(), error),
                spec.resume.as_deref(),
                Ended::Exited,
            );
        }
    }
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
        prompt: spec.one_message(),
        bounds: hub::Bounds::default(),
        overrides: start_overrides(spec),
        env: session_env(spec),
        // A resumed session already at the job's level needs no switch.
        thinking: spec
            .effort
            .clone()
            .filter(|e| !e.is_empty() && !(spec.resume.is_some() && spec.resume_same_level)),
        add_dirs: Vec::new(),
        resume: spec.resume.clone(),
    };
    let hub::HubRun { control, drive } = hub::spawn_turn(request, socket);
    let seen = Arc::new(Mutex::new(Seen {
        last: clock.now(),
        in_tool: false,
        in_flight: crate::InFlight::Neither,
        session: None,
        session_reported: None,
        compactions: Vec::new(),
        usage: Usage::default(),
        log: Vec::new(),
    }));
    // A message is sent to the running turn as a steer, and is given once
    // the hub applies it (harness.md section 2).
    let steers: Arc<Mutex<Steers>> = Arc::default();
    {
        let (control, steers, inbox, seen) = (
            control.clone(),
            Arc::clone(&steers),
            Arc::clone(&handle.inbox),
            Arc::clone(&seen),
        );
        handle.inbox.attach(Box::new(move |text| {
            let id = control
                .steer(text)
                .ok_or_else(|| std::io::Error::other("no turn to steer"))?;
            // The hub can report the steer applied before its id is known
            // here: that report was kept, and is the answer now.
            let applied = steers
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .sent(id, text);
            if applied {
                told(&inbox, &seen, text);
            }
            Ok(())
        }));
    }
    // What the driver thread saw: when a line last arrived, whether a tool
    // is running, and the session id once shown.
    let mut compacted = 0;
    let mut given = Usage::default();
    let done = Arc::new(AtomicBool::new(false));
    let mut ended = Ended::Exited;
    let mut in_flight = None;
    let mut shown: Option<String> = None;
    let result = std::thread::scope(|scope| {
        let (seen_d, done_d) = (Arc::clone(&seen), Arc::clone(&done));
        let (inbox, steers) = (Arc::clone(&handle.inbox), Arc::clone(&steers));
        let seen_told = Arc::clone(&seen);
        let driver = scope.spawn(move || {
            let on_hub = move |event: HubEvent| {
                if let HubEvent::Steered(id) = event {
                    seen_d.lock().unwrap_or_else(|e| e.into_inner()).last = clock.now();
                    // No lock is held across `given`: it takes the inbox's.
                    let text = steers.lock().unwrap_or_else(|e| e.into_inner()).applied(id);
                    if let Some(text) = text {
                        told(&inbox, &seen_told, &text);
                    }
                    return;
                }
                let mut s = seen_d.lock().unwrap_or_else(|e| e.into_inner());
                match event {
                    HubEvent::Steered(_) => {}
                    HubEvent::Session(id, reported) => {
                        if s.session.is_none() {
                            s.session = Some(id);
                        }
                        s.session_reported = Some(reported);
                    }
                    HubEvent::Log(events) => {
                        s.last = clock.now();
                        s.log.extend(events);
                    }
                    HubEvent::Activity => s.last = clock.now(),
                    HubEvent::Progress(p) => {
                        s.last = clock.now();
                        s.in_tool = p.phase.as_deref() == Some("running_tool");
                        s.in_flight = p.in_flight;
                        if s.session.is_none() {
                            s.session = p.session_id;
                        }
                        s.compactions = p.compactions;
                        s.usage = p.usage;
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
            let (last, in_tool, observed) = {
                let s = seen.lock().unwrap_or_else(|e| e.into_inner());
                (s.last, s.in_tool, s.in_flight.clone())
            };
            report(&seen, &mut shown, &mut compacted, &mut given, on);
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
                let now = clock.now();
                let deadline = spec.deadline.as_ref().map(|d| d.instant(now));
                crate::process::expired(now, last, deadline, window)
            };
            if let Some(why) = why {
                ended = why;
                if matches!(why, Ended::Idle | Ended::ToolIdle) {
                    in_flight = Some(observed);
                }
                stopped = true;
                control.kill();
            }
        }
        driver
            .join()
            .unwrap_or_else(|_| crash(spec.resume.clone(), "the hub client panicked".to_string()))
    });
    report(&seen, &mut shown, &mut compacted, &mut given, on);
    if shown.is_none()
        && let Some(id) = result.session_id.clone().or_else(|| spec.resume.clone())
    {
        on(&Event::Session(id));
    }
    let mut out = outcome(result, spec.resume.as_deref(), ended);
    out.in_flight = in_flight;
    // What the hub's result adds to the usage already given as it arrived.
    let rest = out.usage.minus(&given);
    if rest != Usage::default() {
        on(&Event::Usage(rest));
    }
    out
}

struct Seen {
    last: Instant,
    in_tool: bool,
    in_flight: crate::InFlight,
    session: Option<String>,
    session_reported: Option<std::sync::mpsc::Sender<()>>,
    compactions: Vec<u64>,
    /// The usage the hub showed so far.
    usage: Usage,
    /// Log events not given to `on` yet.
    log: Vec<Event>,
}

/// A steer the hub applied is given to the inbox; one that confirms a
/// message sent to the run is also an event of the session log.
fn told(inbox: &crate::inbox::Inbox, seen: &Mutex<Seen>, text: &str) {
    if inbox.given(text) {
        seen.lock()
            .unwrap_or_else(|e| e.into_inner())
            .log
            .push(Event::Told(text.to_string()));
    }
}

/// Give `on` the session the first time it is seen, the usage the hub
/// showed since the last call (so a run lost before its result still has
/// the usage it incurred), and each compaction not given yet. Fiber reports no context size after a compaction, so
/// `after` is 0.
fn report(
    seen: &Mutex<Seen>,
    shown: &mut Option<String>,
    compacted: &mut usize,
    given: &mut Usage,
    on: &mut dyn FnMut(&Event),
) {
    let (session, reported, compactions, usage, log) = {
        let mut s = seen.lock().unwrap_or_else(|e| e.into_inner());
        (
            s.session.clone(),
            s.session_reported.take(),
            s.compactions.clone(),
            s.usage,
            std::mem::take(&mut s.log),
        )
    };
    if shown.is_none()
        && let Some(id) = session
    {
        on(&Event::Session(id.clone()));
        *shown = Some(id);
    }
    if let Some(reported) = reported {
        let _ = reported.send(());
    }
    let more = usage.minus(given);
    if more != Usage::default() {
        given.add(&more);
        on(&Event::Usage(more));
    }
    for before in compactions.iter().skip(*compacted) {
        on(&Event::Compacted {
            before: *before,
            after: 0,
        });
    }
    *compacted = compactions.len().max(*compacted);
    for event in &log {
        on(event);
    }
}

fn crash(session_id: Option<String>, text: String) -> BackendResult {
    BackendResult {
        text,
        session_id,
        is_error: Some(true),
        ..Default::default()
    }
}

/// The hub's result as the crate's [`Outcome`]. The result's usage is for
/// this run's own turns; the hub also reports each generation's as it ends,
/// which [`attempt`] gives `on` as it arrives.
pub(crate) fn outcome(r: BackendResult, resumed: Option<&str>, ended: Ended) -> Outcome {
    let usage = r.usage.map(Usage::from).unwrap_or_default();
    let mut out = Outcome {
        is_error: r.is_error,
        api_error_status: r.provider_status,
        usage,
        cost_usd: r.cost_usd,
        cost_estimated: r.cost_estimated,
        session_id: r.session_id.or_else(|| resumed.map(String::from)),
        version: r.version,
        model: r.model,
        clean_exit: r.clean_exit,
        stderr: r.stderr,
        ended,
        denied_ending: r.denied_ending.map(|denial| *denial),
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

/// One tool call's reviewer trail, keyed by `action_id`. The first request,
/// the first resolution and the first completion for an action win.
#[derive(Debug, Default)]
struct ActionRecord {
    /// A `tool_call_requested` named this action.
    requested: bool,
    action_id: Option<String>,
    tool_name: Option<String>,
    command: Option<String>,
    /// The call's arguments, as JSON.
    input: Option<String>,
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
    turn_running: bool,
    last_completed_tool: Option<String>,
    usage_by_generation: HashMap<String, Tokens>,
    /// The last `reviewer_usage` event logged for each generation.
    reviewer_logged: HashMap<String, Event>,
    /// First response action and generation; usage is held until the generation ends.
    call1_action: Option<String>,
    call1_generation: Option<String>,
    call1_pending: Option<Event>,
    call1_seen: bool,
    /// Fiber's version: `fiber_started`'s, else the hub's hello.
    version: Option<String>,
    /// The first model id a `usage_recorded` gave.
    model: Option<String>,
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
    /// Log events folded and not taken yet.
    log: Vec<Event>,
    /// The `text_completed` actions already logged, so a line seen twice
    /// is said once.
    said: std::collections::HashSet<String>,
}

impl FiberState {
    fn in_flight(&self) -> crate::InFlight {
        if let Some(call) = self
            .action_order
            .iter()
            .filter_map(|key| self.actions.get(key))
            .find(|call| call.requested && call.completion.is_none())
        {
            crate::InFlight::ToolCall {
                name: call.tool_name.clone().unwrap_or_else(|| "tool".into()),
            }
        } else if self.turn_running {
            crate::InFlight::ModelRequest {
                after_tool: self.last_completed_tool.clone(),
            }
        } else {
            crate::InFlight::Neither
        }
    }

    fn flush_call1(&mut self) {
        if !self.call1_seen && (self.call1_action.is_some() || self.call1_pending.is_some()) {
            self.call1_seen = true;
            self.log
                .push(self.call1_pending.take().unwrap_or(Event::Call1Usage {
                    input: None,
                    cache_read: None,
                    cache_write: None,
                }));
        }
    }

    fn tokens_so_far(&self) -> f64 {
        self.usage_by_generation
            .values()
            .map(|t| t.input_tokens + t.output_tokens)
            .sum()
    }

    /// The tokens `usage_recorded` showed so far, summed over generations;
    /// `None` when it showed none. This is all a run has when the hub is
    /// lost before `fiber_exited`.
    fn observed_usage(&self) -> Option<Tokens> {
        if self.usage_by_generation.is_empty() {
            return None;
        }
        Some(
            self.usage_by_generation
                .values()
                .fold(Tokens::default(), |a, t| Tokens {
                    input_tokens: a.input_tokens + t.input_tokens,
                    output_tokens: a.output_tokens + t.output_tokens,
                    cache_read_tokens: a.cache_read_tokens + t.cache_read_tokens,
                    cache_write_tokens: a.cache_write_tokens + t.cache_write_tokens,
                }),
        )
    }

    /// The calls requested and not completed, as events with no result.
    fn open_events(&self) -> Vec<Event> {
        self.action_order
            .iter()
            .filter_map(|key| self.actions.get(key))
            .filter(|r| r.requested && r.completion.is_none())
            .map(|r| Event::Tool {
                name: r.tool_name.clone().unwrap_or_default(),
                input: r.input.clone().unwrap_or_default(),
                result: String::new(),
                failed: false,
                action: r.action_id.clone(),
            })
            .collect()
    }

    /// Tool calls requested and not yet completed.
    fn open_tool_calls(&self) -> usize {
        self.actions
            .values()
            .filter(|r| r.requested && r.completion.is_none())
            .count()
    }

    /// The last requested `yard job end`, only when the reviewer denied it.
    fn denied_ending(&self) -> Option<(String, String)> {
        let action = self
            .action_order
            .iter()
            .rev()
            .filter_map(|key| self.actions.get(key))
            .find(|rec| {
                rec.requested
                    && rec.command.as_deref().is_some_and(|command| {
                        let mut words = command.lines().next().unwrap_or("").split_whitespace();
                        let Some(mut program) = words.next() else {
                            return false;
                        };
                        if program.rsplit('/').next() == Some("env") {
                            while let Some(word) = words.next() {
                                if word == "-u" {
                                    if words.next().is_none() {
                                        return false;
                                    }
                                } else if word.contains('=') {
                                    continue;
                                } else {
                                    program = word;
                                    break;
                                }
                            }
                        }
                        let program = program.trim_matches(['\'', '"']);
                        program.rsplit('/').next() == Some("yard")
                            && words.next() == Some("job")
                            && words.next() == Some("end")
                    })
            })?;
        let resolution = action.resolution.as_ref()?;
        if resolution.decision != "deny" || resolution.decided_by.as_deref() != Some("reviewer") {
            return None;
        }
        Some((
            action.command.as_ref()?.lines().next()?.to_string(),
            resolution.reason.clone().unwrap_or_default(),
        ))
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
    rec.requested = true;
    if rec.tool_name.is_none() {
        let payload = ev.get("payload");
        rec.tool_name = non_empty(payload, "name");
        rec.command = request_command(payload.and_then(|p| p.get("arguments")));
        rec.input = payload
            .and_then(|p| p.get("arguments"))
            .map(serde_json::Value::to_string);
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
        let event = reviewer::permission(payload, rec.action_id.clone());
        state.log.push(event);
    }
}

/// The first completion of an action, as the call's log event.
fn record_completion(ev: &serde_json::Value, state: &mut FiberState) -> Option<Event> {
    let rec = action_record(ev, state);
    if rec.completion.is_some() {
        return None;
    }
    let payload = ev.get("payload");
    let status = non_empty(payload, "status").unwrap_or_default();
    let event = rec.requested.then(|| Event::Tool {
        name: rec.tool_name.clone().unwrap_or_default(),
        input: rec.input.clone().unwrap_or_default(),
        result: crate::claude::result_text(payload.and_then(|p| p.get("content"))),
        // A command that ran and exited non-zero failed too.
        failed: status != "completed"
            || payload
                .and_then(|p| p.pointer("/process/exit_code"))
                .and_then(serde_json::Value::as_i64)
                .is_some_and(|code| code != 0),
        action: rec.action_id.clone(),
    });
    rec.completion = Some(ActionCompletion {
        status,
        reason: non_empty(payload, "reason"),
    });
    event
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
        "turn_started" => {
            state.turn_running = true;
            state.last_completed_tool = None;
            true
        }
        "tool_call_requested" => {
            if state.call1_action.is_none() && !state.call1_seen {
                state.call1_action = ev
                    .get("action_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
            }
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
            if state.call1_action.is_none() && !state.call1_seen {
                state.call1_action = ev
                    .get("action_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
            }
            if let Some(text) = payload.and_then(|p| p.get("text")).and_then(|t| t.as_str()) {
                let truncated: String = text.chars().take(200).collect();
                let id = ev.get("action_id").and_then(|a| a.as_str()).unwrap_or("");
                if !text.is_empty() && (id.is_empty() || state.said.insert(id.to_string())) {
                    state.log.push(Event::Said(text.to_string()));
                }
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
            if state.model.is_none() {
                state.model = non_empty(payload, "model");
            }
            if let Some(event) = reviewer::usage(payload, generation)
                && state.reviewer_logged.get(generation) != Some(&event)
            {
                state
                    .reviewer_logged
                    .insert(generation.to_string(), event.clone());
                state.log.push(event);
            }
            let tokens = payload.and_then(|p| p.get("tokens"));
            let action = ev.get("action_id").and_then(Value::as_str);
            if !state.call1_seen
                && state
                    .call1_generation
                    .as_deref()
                    .is_some_and(|g| g != generation)
            {
                state.flush_call1();
            }
            if !state.call1_seen
                && (state.call1_action.is_none() || action == state.call1_action.as_deref())
            {
                state.call1_generation = Some(generation.to_string());
                let count = |key: &str| {
                    tokens
                        .and_then(|t| t.get(key))
                        .and_then(Value::as_f64)
                        .filter(|n| n.is_finite() && *n >= 0.0)
                        .map(|n| n as u64)
                };
                let cache_write = tokens.and_then(|t| t.get("cache_write")).and_then(|v| {
                    let valid = |n: f64| n.is_finite() && n >= 0.0;
                    if let Some(n) = v.as_f64().filter(|n| valid(*n)) {
                        Some(n as u64)
                    } else {
                        let values = v.as_object()?;
                        if values.is_empty() {
                            return None;
                        }
                        let mut sum = 0.0;
                        for value in values.values() {
                            sum += value.as_f64().filter(|n| valid(*n))?;
                        }
                        valid(sum).then_some(sum as u64)
                    }
                });
                state.call1_pending = Some(Event::Call1Usage {
                    input: count("input"),
                    cache_read: count("cache_read"),
                    cache_write,
                });
            }
            let seen = Tokens {
                input_tokens: finite(tokens.and_then(|t| t.get("input"))),
                output_tokens: finite(tokens.and_then(|t| t.get("output"))),
                cache_read_tokens: finite(tokens.and_then(|t| t.get("cache_read"))),
                cache_write_tokens: cache_write_tokens(tokens),
            };
            if state.usage_by_generation.get(generation) != Some(&seen) {
                state
                    .usage_by_generation
                    .insert(generation.to_string(), seen);
                return true;
            }
            changed
        }
        "permission_resolved" => {
            record_resolution(&ev, state);
            changed
        }
        "tool_call_completed" => {
            let logged = record_completion(&ev, state);
            let completed = logged.is_some();
            if let Some(Event::Tool { name, action, .. }) = &logged {
                state.last_completed_tool = Some(name.clone());
                // A completion can say denied without a permission resolution.
                // Preserve that distinction from an ordinary failed command.
                let recorded_denial = action
                    .as_ref()
                    .and_then(|id| state.actions.get(id))
                    .and_then(|record| record.resolution.as_ref())
                    .is_some_and(|resolution| {
                        resolution.decision == "deny"
                            && matches!(
                                resolution.decided_by.as_deref(),
                                Some("reviewer" | "no_reviewer" | "budget")
                            )
                    });
                if non_empty(payload, "status").as_deref() == Some("denied") && !recorded_denial {
                    state.log.push(Event::Permission {
                        action: action.clone(),
                        decision: "deny".into(),
                        decided_by: "completion".into(),
                        reason: non_empty(payload, "reason").unwrap_or_default(),
                        reviewer_model: None,
                        stage: None,
                    });
                }
            }
            state.log.extend(logged);
            // The model is on its own again once no call is open: a stall
            // now is the idle window's, not the tool idle window's.
            if state.phase.as_deref() == Some("running_tool") && state.open_tool_calls() == 0 {
                state.phase = Some("waiting".into());
                return true;
            }
            completed || changed
        }
        "fiber_started" => {
            if let Some(v) = non_empty(payload, "version") {
                state.version = Some(v);
            }
            changed
        }
        "turn_completed" => {
            state.turn_running = false;
            state.flush_call1();
            true
        }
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
            state.flush_call1();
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
    let denied_ending = state.denied_ending().map(Box::new);
    let permission_denials = state.denial_list();
    let usage = state.observed_usage();
    let (version, model) = (state.version, state.model);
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
            denied_ending,
            usage,
            version,
            model,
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
        denied_ending,
        provider_status,
        version,
        model,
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
    // `cost` is null when billed calls had no known cost: the amount is
    // unknown, not zero, so no cost is reported and the crate's pricing
    // fills it in.
    let cost = usage
        .get("cost")
        .and_then(|c| c.as_f64())
        .filter(|n| n.is_finite());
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
        cost.map(|c| c + subscription),
        estimated,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn role_socket_ignores_the_process_fiber_home() {
        // Test in a child: changing process environment would race other tests.
        // hermetic: this marker is set for the child launched just below.
        if std::env::var_os("YARD_TEST_ROLE_SOCKET").is_none() {
            let result = crate::hermetic::command(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "fiber::tests::role_socket_ignores_the_process_fiber_home",
                ])
                .env("YARD_TEST_ROLE_SOCKET", "1")
                .env("HOME", "/scratch/account")
                .env("FIBER_HOME", "/scratch/wrong")
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            return;
        }
        let mut spec = Spec {
            driver: crate::Driver::Fiber,
            program: "fiber".into(),
            cwd: ".".into(),
            model: "example/model".into(),
            effort: None,
            prompt: String::new(),
            owner_messages: vec![],
            status: false,
            env: vec![],
            resume: None,
            idle: Duration::from_secs(1),
            tool_idle: Duration::from_secs(1),
            deadline: None,
            grace: Duration::from_secs(1),
            keep_days: None,
            compact_tokens: None,
            startup: Some(crate::Startup::default()),
            resume_same_level: false,
        };
        assert_eq!(
            socket(&spec).unwrap(),
            PathBuf::from("/scratch/account/.fiber/run/hub")
        );
        spec.startup = None;
        assert_eq!(
            socket(&spec).unwrap(),
            PathBuf::from("/scratch/wrong/run/hub")
        );
        spec.startup = Some(crate::Startup::default());
        spec.env
            .push(("FIBER_HOME".into(), "/scratch/explicit".into()));
        assert_eq!(
            socket(&spec).unwrap(),
            PathBuf::from("/scratch/account/.fiber/run/hub")
        );
        spec.env.push(("HOME".into(), "/scratch/role".into()));
        assert_eq!(
            socket(&spec).unwrap(),
            PathBuf::from("/scratch/role/.fiber/run/hub")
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

    fn fold(lines: &[Value]) -> FiberState {
        let mut state = FiberState::default();
        for line in lines {
            handle_line(line.to_string().as_bytes(), &mut state);
        }
        state
    }

    /// The verdict a recorded stream gives.
    fn parse_stdout(stdout: &str) -> BackendResult {
        let mut state = FiberState::default();
        for line in stdout.split_inclusive('\n') {
            handle_line(line.as_bytes(), &mut state);
        }
        finish(state, true, "", None)
    }

    #[test]
    fn only_the_last_ending_denied_by_the_reviewer_is_reported() {
        let call = |id: &str, command: &str| json!({"kind":"tool_call_requested","action_id":id,"payload":{"name":"shell","arguments":{"command":command}}});
        let deny = |id| json!({"kind":"permission_resolved","action_id":id,"payload":{"decision":"deny","decided_by":"reviewer","reason":"not authorized"}});
        let command =
            "'/usr/local/bin/yard' job end question --job 't-3-build-1-1' --form - <<'EOF'";
        let with_form = format!("{command}\n{{\"findings\":[\"private form\"]}}\nEOF");
        let state = fold(&[call("a", &with_form), deny("a")]);
        assert_eq!(
            state.denied_ending(),
            Some((command.into(), "not authorized".into()))
        );
        let actual = outcome(finish(state, true, "", None), None, Ended::Exited);
        assert_eq!(
            actual.denied_ending,
            Some((command.into(), "not authorized".into()))
        );
        let prefixed = format!(
            "env -u YARD_CONFIG -u YARD_TOKEN YARD_URL=address YARD_TOKEN_FILE=file {command}"
        );
        let resumed = fold(&[call("a", &prefixed), deny("a")]);
        assert_eq!(
            resumed.denied_ending(),
            Some((prefixed, "not authorized".into()))
        );
        let other = fold(&[call("a", "git status"), deny("a")]);
        assert_eq!(other.denied_ending(), None);
        let later = fold(&[
            call("a", &with_form),
            deny("a"),
            call("b", "yard job end done --form -"),
        ]);
        assert_eq!(later.denied_ending(), None);
    }

    #[test]
    fn denied_completion_without_resolution_is_distinct_from_a_failed_command() {
        let request = json!({"kind":"tool_call_requested","action_id":"a","payload":{"name":"shell","arguments":{"command":"make"}}});
        let denied =
            json!({"kind":"tool_call_completed","action_id":"a","payload":{"status":"denied"}});
        let state = fold(&[request.clone(), denied.clone()]);
        assert!(
            matches!(state.log.as_slice(), [Event::Permission { decision, decided_by, .. }, Event::Tool { failed: true, .. }] if decision == "deny" && decided_by == "completion")
        );
        let resolution = json!({"kind":"permission_resolved","action_id":"a","payload":{"decision":"deny","decided_by":"reviewer","reason":"refused"}});
        let state = fold(&[request, resolution, denied]);
        assert_eq!(
            state
                .log
                .iter()
                .filter(|event| matches!(event, Event::Permission { .. }))
                .count(),
            1
        );
    }

    #[test]
    fn a_completed_command_that_exited_non_zero_is_failed() {
        let state = fold(&[
            json!({"kind":"tool_call_requested","action_id":"a1","payload":{"name":"shell","arguments":{"command":"make"}}}),
            json!({"kind":"tool_call_completed","action_id":"a1","payload":{"status":"completed","process":{"exit_code":2}}}),
        ]);
        assert!(matches!(state.log[..], [Event::Tool { failed: true, .. }]));
    }

    /// The model's text and each tool call with its result become log
    /// events once each; a call with no answer is one with no result.
    #[test]
    fn text_and_tool_calls_are_log_events_once_each() {
        let said = json!({"kind":"text_completed","action_id":"a0","payload":{"text":"on it"}});
        let call = |id: &str| json!({"kind":"tool_call_requested","action_id":id,"payload":{"name":"shell","arguments":{"command":"ls"}}});
        let done = json!({"kind":"tool_call_completed","action_id":"a1","payload":{"status":"failed","content":[{"type":"text","text":"boom"}]}});
        let state = fold(&[
            said.clone(),
            said,
            call("a1"),
            done.clone(),
            done,
            call("a2"),
        ]);
        assert_eq!(
            state.log,
            [
                Event::Said("on it".into()),
                Event::Tool {
                    name: "shell".into(),
                    input: r#"{"command":"ls"}"#.into(),
                    result: "boom".into(),
                    failed: true,
                    action: Some("a1".into()),
                },
            ]
        );
        assert_eq!(
            state.open_events(),
            [Event::Tool {
                name: "shell".into(),
                input: r#"{"command":"ls"}"#.into(),
                result: String::new(),
                failed: false,
                action: Some("a2".into()),
            }]
        );
    }

    #[test]
    fn the_phase_leaves_running_tool_when_the_last_call_completes() {
        let request = |id: &str| json!({"kind":"tool_call_requested","action_id":id,"payload":{"name":"shell"}});
        let done = |id: &str| json!({"kind":"tool_call_completed","action_id":id,"payload":{"status":"completed"}});
        let mut state = FiberState::default();
        let line = |v: Value, state: &mut FiberState| handle_line(v.to_string().as_bytes(), state);
        line(request("a1"), &mut state);
        line(request("a2"), &mut state);
        assert_eq!(state.phase.as_deref(), Some("running_tool"));
        // One call is still open, and a repeat completion counts once.
        assert!(line(done("a1"), &mut state));
        assert!(!line(done("a1"), &mut state));
        assert_eq!(state.phase.as_deref(), Some("running_tool"));
        // The last one ends the phase, and that is published.
        assert!(line(done("a2"), &mut state));
        assert_ne!(state.phase.as_deref(), Some("running_tool"));
        // The next call starts it again.
        line(request("a3"), &mut state);
        assert_eq!(state.phase.as_deref(), Some("running_tool"));
    }

    #[test]
    fn a_null_cost_is_unknown_and_a_number_is_kept() {
        let exit = |usage: Value| {
            json!({"kind":"fiber_exited","payload":{"exit_code":0,"text":"DONE","usage":usage}})
                .to_string()
        };
        let tokens = json!({"input":1,"output":2,"cache_read":0,"cache_write":0});
        let unknown = parse_stdout(&exit(
            json!({"tokens":tokens,"cost":null,"subscription_cost":0}),
        ));
        assert_eq!(unknown.cost_usd, None);
        let zero = parse_stdout(&exit(
            json!({"tokens":tokens,"cost":0,"subscription_cost":0}),
        ));
        assert_eq!(zero.cost_usd, Some(0.0));
        assert!(!zero.cost_estimated);
        let sub = parse_stdout(&exit(
            json!({"tokens":tokens,"cost":0.5,"subscription_cost":0.25}),
        ));
        assert_eq!(sub.cost_usd, Some(0.75));
        assert!(sub.cost_estimated);
    }

    #[test]
    fn first_generation_usage_is_reported_once() {
        let state = fold(&[
            json!({"kind":"usage_recorded","payload":{"generation_id":"g1","tokens":{"input":10,"cache_read":4,"cache_write":{"x":3}}}}),
            json!({"kind":"usage_recorded","payload":{"generation_id":"g1","tokens":{"input":11,"cache_read":4,"cache_write":{"x":3}}}}),
            json!({"kind":"usage_recorded","payload":{"generation_id":"g2","tokens":{"input":50,"cache_read":5,"cache_write":{"x":7}}}}),
        ]);
        assert_eq!(
            state.log,
            [Event::Call1Usage {
                input: Some(11),
                cache_read: Some(4),
                cache_write: Some(3)
            }]
        );
        let missing = fold(&[
            json!({"kind":"text_completed","payload":{"text":"first"}}),
            json!({"kind":"usage_recorded","payload":{"generation_id":"g2","tokens":{"input":50,"cache_read":5,"cache_write":7}}}),
            json!({"kind":"turn_completed"}),
        ]);
        assert_eq!(
            missing
                .log
                .iter()
                .filter(|e| matches!(e, Event::Call1Usage { .. }))
                .count(),
            1
        );
        assert!(matches!(
            missing
                .log
                .iter()
                .find(|e| matches!(e, Event::Call1Usage { .. }))
                .unwrap(),
            Event::Call1Usage {
                input: Some(50),
                cache_read: Some(5),
                cache_write: Some(7)
            }
        ));
    }

    #[test]
    fn a_later_response_does_not_replace_missing_first_usage() {
        let state = fold(&[
            json!({"kind":"text_completed","action_id":"first","payload":{"text":"first"}}),
            json!({"kind":"usage_recorded","action_id":"later","payload":{"generation_id":"g2","tokens":{"input":50}}}),
            json!({"kind":"turn_completed"}),
        ]);
        assert!(state.log.iter().any(|event| matches!(
            event,
            Event::Call1Usage {
                input: None,
                cache_read: None,
                cache_write: None
            }
        )));
    }

    #[test]
    fn recorded_fiber_first_response_usage() {
        let mut state = FiberState::default();
        for line in include_str!("../../tests/streams/fiber-clean-end.jsonl").lines() {
            handle_line(line.as_bytes(), &mut state);
        }
        assert!(state.log.iter().any(|e| matches!(
            e,
            Event::Call1Usage {
                input: Some(5542),
                cache_read: Some(0),
                cache_write: None
            }
        )));
    }

    #[test]
    fn a_stream_with_no_exit_keeps_its_observed_usage() {
        let state = fold(&[
            json!({"kind":"usage_recorded","payload":{"generation_id":"g1","model":"p/m","tokens":{"input":10,"output":2,"cache_read":4,"cache_write":{"x":3}}}}),
            json!({"kind":"usage_recorded","payload":{"generation_id":"g2","tokens":{"input":5,"output":1}}}),
            // A repeat of a generation replaces it, never adds.
            json!({"kind":"usage_recorded","payload":{"generation_id":"g2","tokens":{"input":6,"output":1}}}),
        ]);
        let r = finish(state, false, "", None);
        assert_eq!(
            r.usage,
            Some(Tokens {
                input_tokens: 16.0,
                output_tokens: 3.0,
                cache_read_tokens: 4.0,
                cache_write_tokens: 3.0
            })
        );
        assert_eq!(r.model.as_deref(), Some("p/m"));
    }

    #[test]
    fn model_reference_strips_only_the_fiber_prefix() {
        assert_eq!(model_reference("fiber/p/m"), "p/m");
        assert_eq!(model_reference("p/m"), "p/m");
    }

    /// A fast hub reports a steer applied before the sender has its id: the
    /// report is kept and answers the steer when its id arrives, so the
    /// message is not held and given again.
    #[test]
    fn a_steer_applied_before_its_id_is_known_is_still_its_answer() {
        let mut steers = Steers::default();
        assert_eq!(steers.applied("c-1".to_string()), None);
        assert!(steers.sent("c-1".to_string(), "note"));
        assert!(!steers.sent("c-2".to_string(), "later"));
        assert_eq!(steers.applied("c-2".to_string()).as_deref(), Some("later"));
        assert_eq!(steers.applied("c-2".to_string()), None);
    }
}
