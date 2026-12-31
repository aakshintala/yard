//! The harness layer: starts a model's command-line agent (its harness),
//! reads its stream and holds the run until it ends. It depends on nothing
//! in the `yard` crate. See yard/docs/design/harness.md section 1.
//!
//! The operations of section 1 map to:
//! - Start and Resume: [`run`] with [`Spec::resume`] unset or set.
//! - Events: the callback [`run`] calls as each [`Event`] arrives.
//! - Send: [`Handle::send`].
//! - Stop: [`Handle::stop`].
//! - Result: the [`Finished`] that [`run`] returns.
//!
//! Holds: The harness layer: start, resume, events, send, stop and result of
//! one harness run, its recorded streams and contract tests.
//!
//! Edit it for: A new harness driver (`docs/design/harness.md`).

pub mod antigravity;
pub mod canary;
pub mod claude;
pub mod codex;
pub mod env;
pub mod fiber;
pub mod grok;
#[cfg(test)]
#[path = "../../store/src/testing/hermetic.rs"]
pub(crate) mod hermetic;
mod inbox;
pub mod pi;
pub mod pricing;
mod process;
pub mod status;

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(crate) use inbox::Inbox;
pub use inbox::NO_MORE_TURN;

/// A run's token counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Usage {
    pub fn add(&mut self, other: &Usage) {
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
    }

    /// Each count less `other`'s, none below zero.
    pub fn minus(&self, other: &Usage) -> Usage {
        Usage {
            input: self.input.saturating_sub(other.input),
            output: self.output.saturating_sub(other.output),
            cache_read: self.cache_read.saturating_sub(other.cache_read),
            cache_write: self.cache_write.saturating_sub(other.cache_write),
        }
    }

    /// The larger of each count.
    pub fn most(&self, other: &Usage) -> Usage {
        Usage {
            input: self.input.max(other.input),
            output: self.output.max(other.output),
            cache_read: self.cache_read.max(other.cache_read),
            cache_write: self.cache_write.max(other.cache_write),
        }
    }
}

/// What the stream shows, as it arrives.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The harness's session id, the first time the stream shows it.
    Session(String),
    /// What a turn of the model added to the run's usage: its counts when
    /// first seen, then the growth of each repeat of its message. The events
    /// sum to the run's usage.
    Usage(Usage),
    /// Usage attached to the first model response, when the harness exposes it.
    Call1Usage {
        input: Option<u64>,
        cache_read: Option<u64>,
        cache_write: Option<u64>,
    },
    /// The harness compacted the session's context.
    Compacted { before: u64, after: u64 },
    /// What the session was given, whole: an attempt's prompt, the status
    /// instruction and the owner's messages included.
    Told(String),
    /// The model's text, whole. Its private reasoning is never an event.
    Said(String),
    /// A tool call and its result, whole: who stores them cuts them. A call
    /// the run ended before it answered has an empty result.
    Tool {
        name: String,
        /// The call's input as the stream gives it, JSON.
        input: String,
        result: String,
        failed: bool,
        /// The harness's id of the call, which ties it to its `Permission`
        /// and `ReviewerUsage`; only Fiber gives one.
        action: Option<String>,
    },
    /// How the call `action` was allowed or denied; `reviewer_model` and
    /// `stage` are set when the harness's reviewer decided.
    Permission {
        action: Option<String>,
        decision: String,
        decided_by: String,
        /// Empty when none was given.
        reason: String,
        reviewer_model: Option<String>,
        stage: Option<u64>,
    },
    /// One model call of the reviewer. Its tokens are also in `Usage`, so
    /// the two are never added. A `generation` seen again replaces itself.
    ReviewerUsage {
        generation: String,
        purpose: String,
        /// The call under review; none on a compaction.
        action: Option<String>,
        model: String,
        input: u64,
        output: u64,
        cache_read: u64,
        cache_write: u64,
        /// In US dollars; `None` when unknown.
        cost: Option<f64>,
        subscription: bool,
    },
}

/// How a run's process ended.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Ended {
    /// It exited by itself.
    #[default]
    Exited,
    /// [`Handle::stop`] stopped it.
    Stopped,
    /// No output for the idle window.
    Idle,
    /// No output for the tool idle window while a tool ran.
    ToolIdle,
    /// The job's deadline passed.
    TimedOut,
}

/// The answer to [`Handle::send`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sent {
    /// The harness confirmed the model was given the message.
    Sent,
    /// Not given mid-run; given when the turn ends.
    Held,
    /// The run is over.
    Ended,
}

/// What the parser last saw when an idle watchdog fired. A model request
/// means a turn is running without an open tool, not proof a request was sent.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InFlight {
    ToolCall {
        name: String,
    },
    ModelRequest {
        after_tool: Option<String>,
    },
    #[default]
    Neither,
}

/// One attempt's result.
#[derive(Debug, Clone, Default)]
pub struct Outcome {
    /// The final text. Empty when the harness reported an error.
    pub text: String,
    /// The harness's own error or limit message. Never part of `text`.
    pub error: Option<String>,
    /// The error is a usage limit.
    pub limit: bool,
    /// The harness's `is_error`; None when it gave no result.
    pub is_error: Option<bool>,
    /// The provider's HTTP status on an error the harness reported.
    pub api_error_status: Option<u16>,
    /// This run's own usage.
    pub usage: Usage,
    /// The newest turn's counts whole, as its message last showed them: its
    /// input and cache counts are the context the turn read. Zero when the
    /// stream showed no turn.
    pub last_turn: Usage,
    /// This run's own cost as the harness reported it.
    pub cost_usd: Option<f64>,
    /// The harness reported the cost as its own estimate, not a charge.
    pub cost_estimated: bool,
    pub session_id: Option<String>,
    /// The harness's version, from its stream.
    pub version: Option<String>,
    /// The model id the stream gives.
    pub model: Option<String>,
    pub clean_exit: bool,
    /// The harness process's exit code; `None` when a signal ended it or it
    /// never started.
    pub exit_code: Option<i32>,
    /// The tail of the harness's stderr.
    pub stderr: String,
    pub ended: Ended,
    /// Snapshot at the idle stop, before shutdown can change the stream.
    pub in_flight: Option<InFlight>,
    /// How many of [`Spec::owner_messages`], counted from the last, the
    /// session was not seen to take. A further attempt gives them again.
    /// Always 0 on a harness that takes one message: a turn that ran had it
    /// whole.
    pub owner_unread: usize,
    /// The last ending command, if Fiber's reviewer denied it. The form is omitted.
    pub denied_ending: Option<(String, String)>,
}

/// The harnesses this crate can drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Driver {
    Claude,
    /// Sessions run in Fiber's hub, a daemon reached over a socket; they do
    /// not get the job's environment.
    Fiber,
    /// Grok Build, `grok -p`: it bills the plan `grok` is signed in to. Its
    /// runs take no message mid-run, so a send is `held`.
    Grok,
    /// Antigravity, `agy`: lane runs, and a role launch that config refuses
    /// ([`RoleCapabilities::refused`]).
    Antigravity,
    /// Pi JSON lane sessions; role launch is not supported.
    Pi,
}

/// How a tool reports compaction in an activation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compaction {
    Hooks,
    Reported,
    Unseen,
}

/// Role capabilities established by yard's tests, not a tool's claims.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoleCapabilities {
    pub reviewer: bool,
    pub compaction: Compaction,
    pub resume_by_id: bool,
    pub clean_start: bool,
    pub environment: bool,
    /// The driver accepts the fixed text, either as a system prompt or
    /// as the first part of the ordinary prompt.
    pub system_text: bool,
    pub rules: bool,
    pub hooks: bool,
    /// Why no role may run on the tool, whatever its account and access
    /// rules. None refuses nothing.
    pub refused: Option<&'static str>,
}

/// Material supplied to an activation's driver.
#[derive(Debug, Clone, Copy, Default)]
pub struct RoleMaterial {
    pub system_text: bool,
    pub rules: bool,
    pub hooks: bool,
    pub environment: bool,
}

impl RoleCapabilities {
    /// Refuse to discard activation material, naming the tool and input.
    pub fn check(self, tool: &str, material: RoleMaterial) -> Result<(), String> {
        if let Some(why) = self.refused {
            return Err(format!("{tool} cannot run an activation: {why}"));
        }
        for (supplied, supported, name) in [
            (material.system_text, self.system_text, "system text"),
            (material.rules, self.rules, "rules"),
            (material.hooks, self.hooks, "hooks"),
            (material.environment, self.environment, "environment"),
        ] {
            if supplied && !supported {
                return Err(format!("{tool} cannot take activation {name}"));
            }
        }
        Ok(())
    }
}

impl Driver {
    /// Whether a role can log in on a Mac home without a login Keychain.
    pub fn mac_home_login_supported(self) -> bool {
        match self {
            Driver::Claude | Driver::Fiber | Driver::Pi => true,
            Driver::Grok | Driver::Antigravity => false,
        }
    }

    /// Each driver must explicitly declare its tested role capabilities.
    pub fn role_capabilities(self) -> RoleCapabilities {
        match self {
            Driver::Claude => claude::ROLE_CAPABILITIES,
            Driver::Fiber => RoleCapabilities {
                reviewer: false,
                compaction: Compaction::Reported,
                resume_by_id: true,
                // A role has its own account (it has no reviewer), and each
                // start checks what that account's home holds
                // (`fiber/clean.rs`).
                clean_start: true,
                // The scratch activation's post and end used its own identity
                // (Fiber 1.2.0-nightly.20261229; harness.md).
                environment: true,
                system_text: true,
                rules: false,
                hooks: false,
                refused: None,
            },
            // Seen on 2.0.25 (`docs/design/harness.md`, "What a role needs
            // from its tool"): its reviewer refused a call unattended, and
            // takes no rules of ours.
            Driver::Grok => RoleCapabilities {
                reviewer: true,
                compaction: Compaction::Unseen,
                resume_by_id: true,
                clean_start: true,
                environment: true,
                system_text: true,
                rules: false,
                hooks: false,
                refused: None,
            },
            Driver::Pi => RoleCapabilities {
                reviewer: false,
                compaction: Compaction::Unseen,
                resume_by_id: false,
                clean_start: false,
                environment: false,
                system_text: false,
                rules: false,
                hooks: false,
                refused: None,
            },
            // Seen on 1.6.5 (the same section): its reviewer let an upload
            // out of the sandbox that it should have refused (D-1831-1).
            Driver::Antigravity => RoleCapabilities {
                reviewer: false,
                compaction: Compaction::Unseen,
                resume_by_id: true,
                clean_start: true,
                environment: true,
                system_text: true,
                rules: false,
                hooks: false,
                refused: Some(
                    "its reviewer let through an upload it should have refused, and no other \
                     protection has been agreed",
                ),
            },
        }
    }

    /// The arguments that make this tool's program exit 0 when it is signed
    /// in, without starting a model. `None` when it has no way to ask.
    pub fn login_status_args(self) -> Option<&'static [&'static str]> {
        match self {
            Driver::Claude => Some(&["auth", "status"]),
            Driver::Antigravity => Some(&["login", "--status"]),
            Driver::Fiber | Driver::Grok | Driver::Pi => None,
        }
    }

    /// The driver for a configured harness name; None when there is none.
    pub fn named(name: &str) -> Option<Driver> {
        match name {
            "claude" => Some(Driver::Claude),
            "fiber" => Some(Driver::Fiber),
            "grok" => Some(Driver::Grok),
            "antigravity" => Some(Driver::Antigravity),
            "pi" => Some(Driver::Pi),
            _ => None,
        }
    }

    pub const NAMES: [&str; 5] = ["claude", "fiber", "grok", "antigravity", "pi"];

    /// Whether every message a person sent stays whole in the session's
    /// context through a compaction. `false` also where nobody has checked.
    pub fn keeps_person_messages(self) -> bool {
        matches!(self, Driver::Fiber)
    }

    /// The variable and value that make this harness compact a session at
    /// `tokens` of context, set in the job's environment. `None` for a
    /// harness that takes none: a Fiber session gets no environment, and
    /// Grok Build has no such variable.
    pub fn compact_window(self, tokens: u64) -> Option<(String, String)> {
        match self {
            Driver::Claude => Some((claude::COMPACT_WINDOW_VAR.to_string(), tokens.to_string())),
            Driver::Fiber | Driver::Grok | Driver::Antigravity | Driver::Pi => None,
        }
    }

    /// How long the model's prompt cache keeps a session's context after
    /// its last turn, in seconds. Claude Code writes an hour's cache;
    /// Fiber and Grok use the existing half-hour estimate, and
    /// Antigravity and unknown tools use five minutes until measured.
    pub fn default_cache_ttl_secs(name: &str) -> u64 {
        match Self::named(name) {
            Some(Driver::Claude) => 60 * 60,
            Some(Driver::Fiber | Driver::Grok) => 30 * 60,
            Some(Driver::Antigravity | Driver::Pi) | None => 5 * 60,
        }
    }

    /// The directory this harness keeps the files of the sessions run in
    /// `cwd` in, on this host, as the user `var` reads the environment of.
    /// `None` for a harness whose sessions are kept elsewhere: Fiber's are
    /// in its hub, and Grok Build's stay in its own store.
    pub fn sessions_dir(
        self,
        cwd: &std::path::Path,
        var: &dyn Fn(&str) -> Option<String>,
    ) -> Option<PathBuf> {
        match self {
            Driver::Claude => claude::sessions_dir(cwd, var),
            Driver::Fiber | Driver::Grok | Driver::Antigravity | Driver::Pi => None,
        }
    }

    /// Delete what this harness keeps of the sessions run in `cwd` on this
    /// host, as the user `var` reads the environment of: Claude Code's
    /// files in [`Driver::sessions_dir`], Fiber's sessions in its hub
    /// ([`fiber::forget::forget`]). None kept is nothing to delete; the
    /// error says what could not be deleted.
    pub fn forget_sessions(
        self,
        cwd: &std::path::Path,
        var: &dyn Fn(&str) -> Option<String>,
    ) -> Result<(), String> {
        if self == Driver::Fiber {
            return fiber::forget::forget(cwd, var);
        }
        let Some(dir) = self.sessions_dir(cwd, var) else {
            return Ok(());
        };
        match std::fs::remove_dir_all(&dir) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(format!(
                "cannot remove the sessions at {}: {error}",
                dir.display()
            )),
            _ => Ok(()),
        }
    }
}

/// When the job is stopped whatever it is doing: at `at`, or later by what
/// `extra` answers once `at` has come. `extra` is read again at each look,
/// since what it counts may grow while the job runs.
#[derive(Clone)]
pub struct Deadline {
    at: Instant,
    extra: Option<Arc<dyn Fn() -> Duration + Send + Sync>>,
}

impl Deadline {
    pub fn extended(at: Instant, extra: impl Fn() -> Duration + Send + Sync + 'static) -> Deadline {
        Deadline {
            at,
            extra: Some(Arc::new(extra)),
        }
    }

    /// The instant the job is stopped at, as it stands at `now`.
    pub fn instant(&self, now: Instant) -> Instant {
        match &self.extra {
            Some(extra) if now >= self.at => self.at + extra(),
            _ => self.at,
        }
    }
}

impl From<Instant> for Deadline {
    fn from(at: Instant) -> Deadline {
        Deadline { at, extra: None }
    }
}

impl std::fmt::Debug for Deadline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Deadline")
            .field("at", &self.at)
            .field("extended", &self.extra.is_some())
            .finish()
    }
}

/// What to run.
#[derive(Debug, Clone)]
pub struct Spec {
    pub driver: Driver,
    /// The harness's program, a name on `PATH` or a path. Fiber's sessions
    /// run in its hub, which is reached by socket, so its program is not
    /// run.
    pub program: String,
    pub cwd: PathBuf,
    pub model: String,
    /// `low`, `medium`, `high`, `xhigh` or `max`; the model's default when
    /// absent.
    pub effort: Option<String>,
    /// The brief. The status instruction is added to it when `status` is
    /// set.
    pub prompt: String,
    /// The owner's messages, given after `prompt` in this order, each whole
    /// and unchanged. Claude Code gets each as a user message of its own; a
    /// harness that takes one message gets [`Spec::one_message`]
    /// (`docs/design/harness.md`, section 1). Empty when the job carries
    /// none.
    pub owner_messages: Vec<String>,
    /// Whether the run reports through a final `STATUS:` line: the status
    /// instruction is added to each prompt and the line is read. A job that
    /// ends through `yard job end` has its form as its result, so it gets no
    /// instruction and a line it writes anyway is ignored: its status says
    /// only whether its turn ended well (`docs/design/harness.md`).
    pub status: bool,
    /// Added to the inherited environment. A Fiber session runs in the
    /// hub and gets none of it; `FIBER_HOME` here names the hub.
    pub env: Vec<(String, String)>,
    /// The session to continue; None starts a new one.
    pub resume: Option<String>,
    pub idle: Duration,
    pub tool_idle: Duration,
    pub deadline: Option<Deadline>,
    /// Between the stop signal and the kill.
    pub grace: Duration,
    /// Days the harness keeps this session's file, where it has a setting
    /// for it (Claude Code's `cleanupPeriodDays`); Fiber's sessions are in
    /// its hub and take none. None leaves the harness's own.
    pub keep_days: Option<u64>,
    /// The context, in tokens, the session compacts at, for a harness that
    /// takes it in its own settings: a new Fiber session starts with it as
    /// `compaction.tokens` (`docs/design/pipeline.md`, section 4). Fiber's
    /// hub resumes a session with no settings, so a resumed one keeps
    /// Fiber's own. Claude Code takes its window in the environment
    /// instead ([`Driver::compact_window`]). None leaves the harness's own.
    pub compact_tokens: Option<u64>,
    /// An activation's launch (`docs/design/harness.md`, "An activation's
    /// launch"): Claude Code's clean-start flags and system prompt, or a
    /// marker for Grok Build and Fiber's role-only launch settings. None for
    /// a lane job.
    pub startup: Option<Startup>,
    /// Whether the session `resume` names last ran at this spec's model and
    /// effort, as the job that left it was ordered. A resumed Fiber session
    /// is switched to `effort` with a `model` command before its prompt;
    /// one already at it is sent none, since Fiber refuses a `model` command
    /// naming the session's reviewer model (t-1165). False sends the switch.
    pub resume_same_level: bool,
}

impl Spec {
    /// The prompt and the owner's messages as one text, a blank line between
    /// them and the owner's last: what a harness that takes one message is
    /// given.
    pub fn one_message(&self) -> String {
        let mut text = self.prompt.clone();
        for message in &self.owner_messages {
            text.push_str("\n\n");
            text.push_str(message);
        }
        text
    }
}

#[cfg(test)]
mod role_capability_tests {
    use super::*;

    #[test]
    fn every_named_driver_declares_role_capabilities() {
        for name in Driver::NAMES {
            let driver = Driver::named(name).expect("named driver");
            let _ = driver.role_capabilities();
        }
        assert!(Driver::Claude.role_capabilities().reviewer);
        let fiber = Driver::Fiber.role_capabilities();
        assert_eq!(fiber.compaction, Compaction::Reported);
        assert!(fiber.environment);
        assert!(fiber.clean_start);
        assert!(!fiber.reviewer);
        for (driver, reviewer) in [(Driver::Grok, true), (Driver::Antigravity, false)] {
            let capabilities = driver.role_capabilities();
            assert_eq!(capabilities.compaction, Compaction::Unseen);
            assert!(capabilities.resume_by_id);
            assert!(capabilities.system_text);
            assert_eq!(capabilities.reviewer, reviewer);
            assert!(capabilities.clean_start);
            assert!(capabilities.environment);
            assert!(!capabilities.rules);
            assert!(!capabilities.hooks);
            assert_eq!(capabilities.refused.is_none(), reviewer);
        }
    }

    #[test]
    fn one_message_keeps_yards_text_before_the_owners_words() {
        let spec = Spec {
            driver: Driver::Grok,
            program: "grok".into(),
            cwd: PathBuf::from("."),
            model: "example".into(),
            effort: None,
            prompt: "Yard's text.".into(),
            owner_messages: vec!["first owner message".into(), "second owner message".into()],
            status: false,
            env: Vec::new(),
            resume: None,
            idle: Duration::from_secs(30),
            tool_idle: Duration::from_secs(30),
            deadline: None,
            grace: Duration::from_secs(2),
            keep_days: None,
            compact_tokens: None,
            startup: None,
            resume_same_level: false,
        };
        assert_eq!(
            spec.one_message(),
            "Yard's text.\n\nfirst owner message\n\nsecond owner message"
        );
    }

    #[test]
    fn unsupported_material_is_refused_by_name() {
        let capable = Driver::Claude.role_capabilities();
        let all = RoleMaterial {
            system_text: true,
            rules: true,
            hooks: true,
            environment: true,
        };
        assert!(capable.check("test-tool", all).is_ok());
        let refused = RoleCapabilities {
            refused: Some("why not"),
            ..capable
        };
        assert_eq!(
            refused.check("test-tool", all).unwrap_err(),
            "test-tool cannot run an activation: why not"
        );
        for (capabilities, thing) in [
            (
                RoleCapabilities {
                    system_text: false,
                    ..capable
                },
                "system text",
            ),
            (
                RoleCapabilities {
                    rules: false,
                    ..capable
                },
                "rules",
            ),
            (
                RoleCapabilities {
                    hooks: false,
                    ..capable
                },
                "hooks",
            ),
            (
                RoleCapabilities {
                    environment: false,
                    ..capable
                },
                "environment",
            ),
        ] {
            let error = capabilities.check("test-tool", all).unwrap_err();
            assert!(
                error.contains("test-tool") && error.contains(thing),
                "{error}"
            );
        }
    }
}

/// How an activation is started ([`Spec::startup`]). Claude Code takes every
/// field; Grok Build, Fiber and Antigravity take only the fact that it is set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Startup {
    /// One request and no more: a single turn, and no session file kept
    /// (`--max-turns 1 --no-session-persistence`).
    pub one_shot: bool,
    /// The file whose text is appended to Claude Code's system prompt: the
    /// brief's fixed part. None appends nothing, as on a resume, which
    /// keeps the system prompt the session started with.
    pub system_file: Option<PathBuf>,
    /// Tool names to pass to Claude Code, or its defaults when unset.
    pub tools: Option<Vec<String>>,
    /// The settings file passed with `--settings`: the owner's auto-mode
    /// rules with the authority file, and any other setting of this run
    /// (`cleanupPeriodDays`) merged in, since Claude Code takes only the
    /// last `--settings` it is given. A run with this set gets no
    /// [`Spec::keep_days`] argument of its own. None passes none.
    pub settings_file: Option<PathBuf>,
}

/// Steers a run from another thread: stop it, or give it a message.
#[derive(Clone, Default)]
pub struct Handle {
    stop: Arc<AtomicBool>,
    pub(crate) inbox: Arc<Inbox>,
    held: Arc<AtomicUsize>,
    /// The pid of the harness that runs under this process, 0 for none.
    pub(crate) harness: Arc<Mutex<u32>>,
}

/// While it lives, the run waits on someone outside it, and the idle and
/// tool idle windows do not run; the deadline still does. From
/// [`Handle::hold`].
pub struct Hold(Arc<AtomicUsize>);

impl Drop for Hold {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl std::fmt::Debug for Handle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Handle")
            .field("stopping", &self.stopping())
            .finish_non_exhaustive()
    }
}

impl Handle {
    /// Stop the run's process group: a signal, the grace period, a kill.
    /// No later attempt starts.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    pub fn stopping(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// Spawn and publish an attempt under the same lock used by the reaper.
    pub(crate) fn spawn(
        &self,
        command: &mut std::process::Command,
    ) -> std::io::Result<std::process::Child> {
        let mut pid = self.harness.lock().unwrap_or_else(|e| e.into_inner());
        let child = command.spawn()?;
        *pid = child.id();
        Ok(child)
    }

    /// Run a reaper pass while preventing another attempt from spawning.
    /// The current harness, if any, must be left for its driver to wait for.
    /// `None` between attempts and for Fiber, whose sessions run below its hub.
    pub fn with_harness_pid<T>(&self, f: impl FnOnce(Option<u32>) -> T) -> T {
        let pid = self.harness.lock().unwrap_or_else(|e| e.into_inner());
        f(if *pid == 0 { None } else { Some(*pid) })
    }

    /// Hold the idle windows while a tool call waits on the owner: the wait
    /// is not idleness (harness.md, H12). Each hold lasts until dropped.
    pub fn hold(&self) -> Hold {
        self.held.fetch_add(1, Ordering::SeqCst);
        Hold(Arc::clone(&self.held))
    }

    /// Whether a [`Hold`] is open.
    pub fn held(&self) -> bool {
        self.held.load(Ordering::SeqCst) > 0
    }

    /// Give the running session a message, and block until it is answered.
    /// Claude Code takes it on its standard input while a turn runs: `sent`
    /// once the stream shows the model was given it, `held` when the
    /// attempt ends first. Fiber takes it as the hub's steer request while
    /// its turn runs: `sent` once the hub applies it, else `held`. A Grok
    /// Build run takes none mid-run, so its answer is always `held`. A held
    /// message is given in one more turn before the run's end. `ended` once the run was found with nothing waiting, or is over.
    pub fn send(&self, message: &str) -> Sent {
        self.inbox.send(message)
    }

    /// [`Handle::send`] in two steps: the message is accepted when this
    /// returns, after every message accepted before it, and the answer is
    /// waited for with [`Posted::answer`].
    pub fn post(&self, message: &str) -> Posted {
        Posted(self.inbox.submit(message))
    }
}

/// A message accepted by [`Handle::post`], and not yet answered.
pub struct Posted(std::sync::mpsc::Receiver<Sent>);

impl Posted {
    /// Block until the message is answered.
    pub fn answer(self) -> Sent {
        self.0.recv().unwrap_or(Sent::Ended)
    }
}

/// The prompt of the turn that gives held messages: each as it was sent,
/// then, with `status`, the status instruction, so the turn's text is the
/// run's result.
pub fn held_prompt(messages: &[String], status: bool) -> String {
    let mut prompt = messages.join("\n\n");
    prompt.push_str(
        "\n\nThese messages arrived after your last turn began. Act on them, then end as \
         before: your final message is your whole report again.",
    );
    status::prompt(&prompt, status)
}

/// A run's result over all its attempts.
#[derive(Debug, Clone)]
pub struct Finished {
    /// The last attempt.
    pub last: Outcome,
    /// `DONE`, `BLOCKED` and the rest of [`status::STATUSES`].
    pub status: &'static str,
    /// Usage summed over the attempts.
    pub usage: Usage,
    pub cost_usd: Option<f64>,
    /// The cost was worked out from the usage, not reported.
    pub cost_estimated: bool,
    /// Attempts after the first.
    pub retries: u32,
}

/// At most this many retries of a passing failure.
pub const MAX_RETRIES: u32 = 2;

/// The prompt a retry resumes the session with.
pub const RETRY_PROMPT: &str =
    "Your last turn ended on a provider error. Continue the task from where you stopped.";

/// Whether an attempt ended on a passing failure worth resuming: a
/// provider's 5xx, or a 401 when none was retried yet.
pub fn retryable(o: &Outcome, retried_401: bool) -> bool {
    o.ended == Ended::Exited
        && o.session_id.is_some()
        && match o.api_error_status {
            Some(s) if (500..600).contains(&s) => true,
            Some(401) => !retried_401,
            _ => false,
        }
}

/// Start or resume a session and hold it to its end, resuming it after a
/// passing failure at most [`MAX_RETRIES`] times. `on` gets each event as
/// it arrives. The run stops early when `handle` is stopped.
pub fn run(spec: &Spec, handle: &Handle, on: &mut dyn FnMut(&Event)) -> Finished {
    run_with_clock(spec, handle, &SystemClock, on)
}

/// The time the watchdog reads: the idle windows and the deadline are
/// judged against it. Tests give it a clock they move.
pub trait Clock: Send + Sync {
    fn now(&self) -> Instant;
}

/// The real time.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// `run`, with the time the watchdog reads given.
pub fn run_with_clock(
    spec: &Spec,
    handle: &Handle,
    clock: &dyn Clock,
    on: &mut dyn FnMut(&Event),
) -> Finished {
    let mut attempt = spec.clone();
    attempt.prompt = status::prompt(&spec.prompt, spec.status);
    let mut usage = Usage::default();
    let mut reported = Some(0.0);
    let mut estimated = false;
    let mut retries = 0;
    let mut retried_401 = false;
    let mut session = None;
    let last = loop {
        on(&Event::Told(attempt.one_message()));
        let out = process::attempt(&attempt, handle, clock, on);
        handle.inbox.detach();
        usage.add(&out.usage);
        reported = reported.zip(out.cost_usd).map(|(a, b)| a + b);
        estimated |= out.cost_estimated;
        session = out.session_id.clone().or(session);
        // A further attempt resumes a session that holds the owner's
        // messages it was seen to take: only the others are given again.
        let read = (attempt.owner_messages.len()).saturating_sub(out.owner_unread);
        attempt.owner_messages.drain(..read);
        if retries < MAX_RETRIES && !handle.stopping() && retryable(&out, retried_401) {
            retried_401 |= out.api_error_status == Some(401);
            retries += 1;
            attempt.resume = out.session_id.clone();
            attempt.prompt = status::prompt(RETRY_PROMPT, spec.status);
            continue;
        }
        // Messages the session has not read are given in one more turn, and
        // again while any wait; with none the inbox closes in this step.
        if out.ended == Ended::Exited
            && out.error.is_none()
            && !handle.stopping()
            && let Some(id) = session.clone()
            && let Some(messages) = handle.inbox.take_waiting()
        {
            attempt.resume = Some(id);
            attempt.prompt = held_prompt(&messages, spec.status);
            continue;
        }
        break out;
    };
    handle.inbox.close();
    // A run that reported no usage has no cost to estimate: pricing its zero
    // counts would record $0 as an estimate.
    let (cost_usd, cost_estimated) = match reported {
        Some(c) => (Some(c), estimated),
        None if usage == Usage::default() => (None, false),
        None => (pricing::cost(&spec.model, &usage), true),
    };
    let status = if last.ended == Ended::Exited {
        match spec.status {
            true => status::derive(&last.text, last.is_error, last.clean_exit),
            // A run that ends through `yard job end`: its text is never read
            // for a status, only how its turn ended.
            false => status::derive("", last.is_error, last.clean_exit),
        }
    } else {
        "ERROR"
    };
    Finished {
        status,
        usage,
        cost_usd,
        cost_estimated,
        retries,
        last,
    }
}

/// The version a harness's program prints for `--version`, first line. Grok
/// Build is asked without its update check, as on every run.
pub fn version(driver: Driver, program: &str) -> Result<String, String> {
    let quiet: &[&str] = match driver {
        Driver::Grok => &["--no-auto-update"],
        _ => &[],
    };
    let mut command = std::process::Command::new(program);
    env::clean(driver, &mut command);
    let out = command
        .args(quiet)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!("--version exited {}", out.status));
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hermetic;

    #[test]
    fn a_reaper_pass_excludes_spawning_the_next_attempt() {
        let handle = Handle::default();
        let dir = hermetic::temp_path("harness-spawn");
        std::fs::create_dir(&dir).unwrap();
        let marker = dir.join("started");
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = handle.with_harness_pid(|pid| {
            assert_eq!(pid, None);
            let next = handle.clone();
            let child_marker = marker.clone();
            let worker = std::thread::spawn(move || {
                // Confirm contention while the pass is held, without relying
                // on how long this thread or the child takes to run.
                tx.send(matches!(
                    next.harness.try_lock(),
                    Err(std::sync::TryLockError::WouldBlock)
                ))
                .unwrap();
                let mut child = next
                    .spawn(
                        hermetic::command("sh")
                            .args(["-c", "touch \"$1\"", "sh"])
                            .arg(child_marker),
                    )
                    .unwrap();
                let pid = child.id();
                assert!(child.wait().unwrap().success());
                pid
            });
            assert!(rx.recv().unwrap());
            assert!(!marker.exists(), "child started during the reaper pass");
            worker
        });
        let pid = worker.join().unwrap();
        assert!(marker.exists());
        handle.with_harness_pid(|current| assert_eq!(current, Some(pid)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_5xx_or_one_401_is_a_passing_failure() {
        let at = |s| Outcome {
            api_error_status: Some(s),
            session_id: Some("s".into()),
            ..Outcome::default()
        };
        assert!(retryable(&at(500), false));
        assert!(retryable(&at(529), true));
        assert!(retryable(&at(401), false));
        assert!(!retryable(&at(401), true));
        assert!(!retryable(&at(404), false));
        let stopped = Outcome {
            ended: Ended::Stopped,
            ..at(500)
        };
        assert!(!retryable(&stopped, false));
    }
}
