//! The real job runner. Model jobs go through the `delegate` binary; the local
//! check runs as a direct child of this process, outside any agent's process
//! tree.
//!
//! What it keeps under `state`, named by the caller's idempotency key:
//! - `<key>.kind`: the job's kind, written before the job starts.
//! - `<key>.prompt.md`: the prompt a model job was started with.
//! - `<key>.id`: the stdout of `delegate run`, which is the job id. `delegate`
//!   writes it straight to the file, so the id survives this process dying
//!   just after the start, and [`JobRunner::find`] reads it back.
//! - `<key>.findings` and `<id>.findings`: the ids of the findings the job was
//!   sent, as a JSON list. The second is a copy under the job id, which is all
//!   a [`JobHandle`] carries. A verify job may only report these as open.
//! - `<id>.txt`: a finished model job's final text, raw. This is the job's log.
//! - `<key>.check.pid`: the check's process id and start time, written when it
//!   starts, so a new runner finds a check the old one left running.
//! - `<key>.check.log` and `<key>.check.exit`: the check's output, and how it
//!   ended (`0`, `exit <n>`, `signal`, `timeout` or `lost`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::Value;

use super::{JobHandle, JobKind, JobOutput, JobResult, JobRunner, JobSpec, JobState};
use crate::ports::PortError;
use crate::types::FindingId;

const STATUS: &str = "/status";
const TEXT: &str = "/result/text";
const INPUT_TOKENS: &str = "/result/usage/inputTokens";
const OUTPUT_TOKENS: &str = "/result/usage/outputTokens";

/// `delegate watch` exits 0 when every job has ended and 1 when `--timeout`
/// ran out with a job still `RUNNING`. Any other code is an error.
const WATCH_TIMED_OUT: i32 = 1;
const RUNNING: &str = "RUNNING";

/// The environment names a check inherits. Everything else in this process's
/// environment, which may hold secrets, is left out.
const CHECK_ENV: [&str; 6] = ["PATH", "HOME", "USER", "LANG", "CARGO_HOME", "RUSTUP_HOME"];

/// Every job record field this adapter reads, as JSON pointers into the record
/// `delegate watch` prints. The only other `delegate` output it reads: `run`
/// prints the job id on its first stdout line, `watch --timeout` exits 0 once
/// the job has ended and 1 on a timeout, and `status` prints `<id>: <STATE>`
/// first, which says whether a job that did not end is still running.
pub const RECORD_FIELDS: [&str; 4] = [STATUS, TEXT, INPUT_TOKENS, OUTPUT_TOKENS];

/// The fenced block a review job ends with: `{"findings": ["...", ...]}`.
pub const REVIEW_BLOCK: &str = "yard-review";
/// The fenced block a verify job ends with: `{"open": [<finding id>, ...]}`.
pub const VERIFY_BLOCK: &str = "yard-verify";

/// The model a kind of job runs on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    /// A `delegate models` id, such as `fiber/codex/gpt-6-luna`.
    pub model: String,
    /// `low`, `medium`, `high`, `xhigh` or `max`; the model's default when
    /// absent.
    pub effort: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveConfig {
    /// The `delegate` binary: a bare name is looked up on `path`.
    pub delegate: PathBuf,
    /// The `PATH` `delegate` and the check run with: this process's own when
    /// `None`.
    pub path: Option<OsString>,
    /// Where the runner keeps prompts, job ids and logs.
    pub state: PathBuf,
    /// The installed brief templates, one `<kind>.md` per model job kind.
    pub briefs: PathBuf,
    /// The model for each model job kind. A kind with none cannot start.
    pub models: HashMap<JobKind, Model>,
    /// The repo's check command, run with `/bin/sh -c` in the worktree.
    pub check: String,
    /// The root of the per-lane temp directories the check runs with.
    pub check_tmp: PathBuf,
    /// Environment names the check inherits besides the built-in list
    /// (`PATH`, `HOME`, `USER`, `LANG`, `CARGO_HOME`, `RUSTUP_HOME`).
    pub check_env: Vec<String>,
    /// How long a check may run before it is killed and fails.
    pub check_timeout: Duration,
}

pub struct LiveJobRunner {
    config: LiveConfig,
    checks: RefCell<HashMap<String, Running>>,
}

/// A check that has not been seen to end: this process's own child, or one a
/// dead runner left behind, known by its pid file.
struct Running {
    pid: u32,
    child: Option<Child>,
    deadline: Instant,
}

fn failed(message: String) -> PortError {
    PortError::Failed {
        port: "job_runner",
        message,
    }
}

fn io_failed(path: &Path) -> impl FnOnce(io::Error) -> PortError + '_ {
    move |error| failed(format!("{}: {error}", path.display()))
}

fn handle(kind: JobKind, name: &str) -> JobHandle {
    JobHandle(format!("{kind}:{name}"))
}

/// A handle's kind and name: the delegate job id, or the key for a check.
fn parse_handle(job: &JobHandle) -> Result<(JobKind, &str), PortError> {
    let bad = || failed(format!("not a job handle: {}", job.0));
    let (kind, name) = job.0.split_once(':').ok_or_else(bad)?;
    let kind = serde_json::from_value(Value::String(kind.to_string())).map_err(|_| bad())?;
    Ok((kind, name))
}

impl LiveJobRunner {
    pub fn new(config: LiveConfig) -> LiveJobRunner {
        LiveJobRunner {
            config,
            checks: RefCell::new(HashMap::new()),
        }
    }

    fn path(&self, name: &str, suffix: &str) -> PathBuf {
        self.config.state.join(format!("{name}{suffix}"))
    }

    /// A `delegate` command: `args`, no stdin, and the configured `PATH`.
    fn delegate(&self, args: &[&str]) -> Command {
        let mut command = Command::new(&self.config.delegate);
        command.args(args).stdin(Stdio::null());
        if let Some(path) = &self.config.path {
            command.env("PATH", path);
        }
        command
    }

    fn start_model(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        let kind = spec.kind;
        let model = self.config.models.get(&kind);
        let model = model.ok_or_else(|| failed(format!("no model configured for {kind} jobs")))?;
        let model = match &model.effort {
            Some(effort) => format!("{}:{effort}", model.model),
            None => model.model.clone(),
        };
        let template = self.config.briefs.join(format!("{kind}.md"));
        let template = fs::read_to_string(&template).map_err(io_failed(&template))?;
        let prompt = self.path(key, ".prompt.md");
        fs::write(&prompt, fill(&template, spec)).map_err(io_failed(&prompt))?;
        let sent: Vec<i64> = spec.findings.iter().map(|finding| finding.id.0).collect();
        let sent_path = self.path(key, ".findings");
        fs::write(&sent_path, serde_json::to_string(&sent).unwrap_or_default())
            .map_err(io_failed(&sent_path))?;
        let id_path = self.path(key, ".id");
        let id_file = File::create(&id_path).map_err(io_failed(&id_path))?;
        let cwd = spec.worktree.to_string_lossy();
        let prompt_arg = prompt.to_string_lossy();
        let args = [
            "run",
            "--model",
            &model,
            "--cwd",
            &cwd,
            "--prompt-file",
            &prompt_arg,
        ];
        let run = self
            .delegate(&args)
            .stdout(id_file)
            .output()
            .map_err(io_failed(&self.config.delegate))?;
        if !run.status.success() {
            let stderr = String::from_utf8_lossy(&run.stderr);
            return Err(failed(format!("delegate run: {}", stderr.trim())));
        }
        match self.started_id(key)? {
            Some(id) => Ok(handle(kind, &id)),
            None => Err(failed("delegate run printed no job id".to_string())),
        }
    }

    /// The job id `delegate run` printed for `key`, when it printed one. It
    /// also copies the findings the job was sent under the id, once.
    fn started_id(&self, key: &str) -> Result<Option<String>, PortError> {
        let path = self.path(key, ".id");
        let text = match fs::read_to_string(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            read => read.map_err(io_failed(&path))?,
        };
        let id = text.lines().next().unwrap_or("").trim();
        if id.is_empty() {
            return Ok(None);
        }
        let (from, to) = (self.path(key, ".findings"), self.path(id, ".findings"));
        if !to.exists() {
            fs::copy(&from, &to).map_err(io_failed(&from))?;
        }
        Ok(Some(id.to_string()))
    }

    /// The ids of the findings the model job `id` was sent.
    fn sent(&self, id: &str) -> Result<Vec<FindingId>, PortError> {
        let path = self.path(id, ".findings");
        let text = fs::read_to_string(&path).map_err(io_failed(&path))?;
        let ids: Vec<i64> = serde_json::from_str(&text)
            .map_err(|error| failed(format!("{}: {error}", path.display())))?;
        Ok(ids.into_iter().map(FindingId).collect())
    }

    fn start_check(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        let tmp = self.config.check_tmp.join(key);
        fs::create_dir_all(&tmp).map_err(io_failed(&tmp))?;
        for suffix in [".check.exit", ".check.pid"] {
            let stale = self.path(key, suffix);
            if let Err(error) = fs::remove_file(&stale)
                && error.kind() != io::ErrorKind::NotFound
            {
                return Err(io_failed(&stale)(error));
            }
        }
        let log_path = self.path(key, ".check.log");
        let log = File::create(&log_path).map_err(io_failed(&log_path))?;
        let err_log = log.try_clone().map_err(io_failed(&log_path))?;
        let mut command = Command::new("/bin/sh");
        command.arg("-c").arg(&self.config.check).env_clear();
        let names = CHECK_ENV
            .into_iter()
            .chain(self.config.check_env.iter().map(String::as_str));
        for name in names {
            let value = match (name, &self.config.path) {
                ("PATH", Some(path)) => Some(path.clone()),
                _ => std::env::var_os(name),
            };
            if let Some(value) = value {
                command.env(name, value);
            }
        }
        let mut child = command
            .env("TMPDIR", &tmp)
            .current_dir(&spec.worktree)
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(err_log)
            // Its own process group, so a timeout kills everything it started.
            .process_group(0)
            .spawn()
            .map_err(|error| failed(format!("starting the check: {error}")))?;
        let pid = child.id();
        let pid_path = self.path(key, ".check.pid");
        let ident = format!("{pid} {}", process_start(pid).unwrap_or_default());
        if let Err(error) = fs::write(&pid_path, ident) {
            kill_group(pid, Some(&mut child));
            return Err(io_failed(&pid_path)(error));
        }
        let deadline = Instant::now() + self.config.check_timeout;
        let running = Running {
            pid,
            child: Some(child),
            deadline,
        };
        self.checks.borrow_mut().insert(key.to_string(), running);
        Ok(handle(JobKind::Check, key))
    }

    /// The process id and start time recorded when the check began, when it
    /// is still the process that is running: a pid that is gone, or that
    /// something else has since taken, is not.
    fn check_process(&self, key: &str) -> Result<Option<(u32, Instant)>, PortError> {
        let path = self.path(key, ".check.pid");
        let text = match fs::read_to_string(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            read => read.map_err(io_failed(&path))?,
        };
        let (pid, start) = text.split_once(' ').unwrap_or((&text, ""));
        let Ok(pid) = pid.parse::<u32>() else {
            return Ok(None);
        };
        if start.is_empty() || process_start(pid).as_deref() != Some(start) {
            return Ok(None);
        }
        // Its deadline counts from when the file was written.
        let age = fs::metadata(&path).and_then(|meta| meta.modified());
        let age = age.ok().and_then(|written| written.elapsed().ok());
        let left = self
            .config
            .check_timeout
            .saturating_sub(age.unwrap_or_default());
        Ok(Some((pid, Instant::now() + left)))
    }

    /// Record how a check ended: its note in the log, its temp dir gone, and
    /// the exit file last, so a found check is one that is over.
    fn finish_check(&self, key: &str, ended: &str) -> Result<(), PortError> {
        let note = match ended {
            "timeout" => {
                let seconds = self.config.check_timeout.as_secs_f64();
                Some(format!("\nyard: the check timed out after {seconds} s\n"))
            }
            "lost" => Some("\nyard: the check's process ended with no exit recorded\n".into()),
            _ => None,
        };
        if let Some(note) = note {
            let log = OpenOptions::new()
                .append(true)
                .open(self.path(key, ".check.log"));
            if let Ok(mut log) = log {
                let _ = log.write_all(note.as_bytes());
            }
        }
        let tmp = self.config.check_tmp.join(key);
        match fs::remove_dir_all(&tmp) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(io_failed(&tmp)(error));
            }
            _ => {}
        }
        let exit_path = self.path(key, ".check.exit");
        fs::write(&exit_path, ended).map_err(io_failed(&exit_path))
    }

    fn wait_check(&self, key: &str, timeout: Duration) -> Result<Option<JobState>, PortError> {
        let exit_path = self.path(key, ".check.exit");
        let mut checks = self.checks.borrow_mut();
        if !checks.contains_key(key) {
            // A pass that has since died may have ended it.
            match fs::read_to_string(&exit_path) {
                Ok(ended) => return Ok(Some(check_state(&ended))),
                Err(error) if error.kind() != io::ErrorKind::NotFound => {
                    return Err(io_failed(&exit_path)(error));
                }
                Err(_) => {}
            }
            // Not ended, and not this process's child: one a dead runner left.
            let Some((pid, deadline)) = self.check_process(key)? else {
                self.finish_check(key, "lost")?;
                return Ok(Some(JobState::Failed));
            };
            let adopted = Running {
                pid,
                child: None,
                deadline,
            };
            checks.insert(key.to_string(), adopted);
        }
        let Some(running) = checks.get_mut(key) else {
            return Err(failed(format!("check {key} is not running")));
        };
        let until = Instant::now() + timeout;
        let ended = loop {
            let gone = match running.child.as_mut() {
                Some(child) => {
                    let status = child.try_wait();
                    match status.map_err(|e| failed(format!("waiting on the check: {e}")))? {
                        Some(status) if status.success() => break "0".to_string(),
                        Some(status) => match status.code() {
                            Some(code) => break format!("exit {code}"),
                            None => break "signal".to_string(),
                        },
                        None => false,
                    }
                }
                None => self.check_process(key)?.is_none(),
            };
            if gone {
                // Not our child, so how it ended is not known.
                break "lost".to_string();
            }
            let now = Instant::now();
            if now >= running.deadline {
                kill_group(running.pid, running.child.as_mut());
                break "timeout".to_string();
            }
            if now >= until {
                return Ok(None);
            }
            thread::sleep(Duration::from_millis(20).min(until - now));
        };
        checks.remove(key);
        drop(checks);
        self.finish_check(key, &ended)?;
        Ok(Some(check_state(&ended)))
    }

    /// Wait up to `timeout` for a `delegate` job and return its record, or
    /// `None` while it still runs.
    ///
    /// `delegate watch` exits 0 when the job has ended and 1 on a timeout. A
    /// timeout is not taken as "running" on the exit code alone: the job's own
    /// state is read from `delegate status`, and a job that has ended is
    /// watched once more, which returns at once. Never loops.
    fn watch(&self, id: &str, timeout: Duration) -> Result<Option<Value>, PortError> {
        let seconds = timeout.as_secs().max(1).to_string();
        let out = self.watch_once(id, &seconds)?;
        match out.status.code() {
            Some(0) => record(id, &out.stdout).map(Some),
            Some(WATCH_TIMED_OUT) => {
                let state = self.job_state(id)?;
                if state == RUNNING {
                    return Ok(None);
                }
                let again = self.watch_once(id, "1")?;
                match again.status.code() {
                    Some(0) => record(id, &again.stdout).map(Some),
                    code => Err(failed(format!(
                        "delegate watch {id}: exit {code:?} though the job is {state}"
                    ))),
                }
            }
            _ => Err(watch_error(id, &out)),
        }
    }

    fn watch_once(&self, id: &str, seconds: &str) -> Result<Output, PortError> {
        self.delegate(&["watch", id, "--timeout", seconds])
            // Under Claude Code `delegate watch` ignores `--timeout`, which
            // would hold the claim unrenewed until the job ends.
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_ENTRYPOINT")
            .output()
            .map_err(io_failed(&self.config.delegate))
    }

    /// The state `delegate status` prints for the job: `RUNNING`, `DONE`, ...
    fn job_state(&self, id: &str) -> Result<String, PortError> {
        let out = self
            .delegate(&["status", id])
            .output()
            .map_err(io_failed(&self.config.delegate))?;
        if !out.status.success() {
            return Err(failed(format!("delegate status {id}: {}", stderr_of(&out))));
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let prefix = format!("{id}: ");
        let line = text.lines().find_map(|line| line.strip_prefix(&prefix));
        let state = line.and_then(|line| line.split_whitespace().next());
        state
            .map(str::to_string)
            .ok_or_else(|| failed(format!("delegate status {id}: no state in {text:?}")))
    }

    /// The findings a verify job was sent; nothing is needed for other kinds.
    fn sent_for(&self, kind: JobKind, id: &str) -> Result<Vec<FindingId>, PortError> {
        match kind {
            JobKind::Verify => self.sent(id),
            _ => Ok(Vec::new()),
        }
    }

    fn find_check(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        let found = Some(handle(JobKind::Check, key));
        if self.path(key, ".check.exit").exists() || self.checks.borrow().contains_key(key) {
            return Ok(found);
        }
        if !self.path(key, ".check.pid").exists() {
            return Ok(None);
        }
        if self.check_process(key)?.is_none() {
            self.finish_check(key, "lost")?;
        }
        Ok(found)
    }

    fn ended(&self, id: &str) -> Result<Value, PortError> {
        let record = self.watch(id, Duration::from_secs(1))?;
        record.ok_or_else(|| failed(format!("job {id} has not ended")))
    }
}

fn record(id: &str, stdout: &[u8]) -> Result<Value, PortError> {
    serde_json::from_slice(stdout)
        .map_err(|error| failed(format!("delegate watch {id}: bad record: {error}")))
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).trim().to_string()
}

fn watch_error(id: &str, out: &Output) -> PortError {
    failed(format!("delegate watch {id}: {}", stderr_of(out)))
}

/// When the process `pid` started, as `ps` prints it, or `None` when there is
/// no such process, or it has ended and only waits to be reaped. With the pid
/// it names one process: a pid another process has since taken has another
/// start time.
fn process_start(pid: u32) -> Option<String> {
    let out = Command::new("ps")
        .args(["-o", "stat=,lstart=", "-p", &pid.to_string()])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let (state, start) = text.trim().split_once(' ')?;
    let start = start.trim();
    (out.status.success() && !state.starts_with('Z') && !start.is_empty())
        .then(|| start.to_string())
}

/// Kill the check and everything it started, then reap it when it is ours.
fn kill_group(pid: u32, child: Option<&mut Child>) {
    let group = format!("-{pid}");
    let killed = Command::new("kill")
        .args(["-KILL", "--", &group])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if let Some(child) = child {
        if !killed.is_ok_and(|status| status.success()) {
            let _ = child.kill();
        }
        let _ = child.wait();
    }
}

fn check_state(ended: &str) -> JobState {
    match ended.trim() {
        "0" => JobState::Succeeded,
        _ => JobState::Failed,
    }
}

/// The prompt for a model job: the kind's template with its placeholders
/// filled. The brief goes in last, so text in it is never taken for a
/// placeholder.
fn fill(template: &str, spec: &JobSpec) -> String {
    let findings: String = spec
        .findings
        .iter()
        .map(|finding| format!("- [{}] {}\n", finding.id.0, finding.body))
        .collect();
    template
        .replace("{{ticket}}", &spec.ticket.to_string())
        .replace("{{findings}}", &findings)
        .replace("{{brief}}", &spec.brief)
}

/// The JSON in the last fenced block tagged `tag`.
fn block<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("```{tag}\n");
    let start = text.rfind(&open)? + open.len();
    let rest = &text[start..];
    Some(&rest[..rest.find("```")?])
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewBlock {
    findings: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VerifyBlock {
    open: Vec<i64>,
}

/// The output a kind of job ends with, or `None` when its text does not hold
/// one that parses. A verify job may only name findings it was `sent`.
fn parse_output(kind: JobKind, text: &str, sent: &[FindingId]) -> Option<JobOutput> {
    match kind {
        JobKind::Review => {
            let parsed: ReviewBlock = serde_json::from_str(block(text, REVIEW_BLOCK)?).ok()?;
            Some(JobOutput::Review {
                findings: parsed.findings,
            })
        }
        JobKind::Verify => {
            let parsed: VerifyBlock = serde_json::from_str(block(text, VERIFY_BLOCK)?).ok()?;
            let open: Vec<FindingId> = parsed.open.into_iter().map(FindingId).collect();
            let known = open.iter().all(|id| sent.contains(id));
            known.then_some(JobOutput::Verify { open })
        }
        _ => Some(JobOutput::None),
    }
}

fn text(record: &Value) -> &str {
    record.pointer(TEXT).and_then(Value::as_str).unwrap_or("")
}

/// The token count: input plus output. `Ok(None)` when the record does not
/// give one, `Err` when it gives one that is not a whole number.
fn tokens(record: &Value) -> Result<Option<u64>, ()> {
    let count = |field| match record.pointer(field) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value.as_u64().map(Some).ok_or(()),
    };
    match (count(INPUT_TOKENS)?, count(OUTPUT_TOKENS)?) {
        (Some(input), Some(output)) => input.checked_add(output).map(Some).ok_or(()),
        _ => Ok(None),
    }
}

/// A job succeeded only when `delegate` says `DONE`, its text holds the output
/// its kind must end with and its token count, if it has one, is well formed.
/// Anything else failed: never a guess.
fn record_state(kind: JobKind, record: &Value, sent: &[FindingId]) -> JobState {
    let done = record.pointer(STATUS).and_then(Value::as_str) == Some("DONE");
    let output = parse_output(kind, text(record), sent);
    match done && output.is_some() && tokens(record).is_ok() {
        true => JobState::Succeeded,
        false => JobState::Failed,
    }
}

/// Keys name files, so only plain names are accepted.
fn check_key(key: &str) -> Result<(), PortError> {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    match !key.is_empty() && key.chars().all(plain) {
        true => Ok(()),
        false => Err(failed(format!("not a usable job key: {key:?}"))),
    }
}

impl JobRunner for LiveJobRunner {
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        check_key(key)?;
        if let Some(started) = self.find(key)? {
            return Ok(started);
        }
        let state = &self.config.state;
        fs::create_dir_all(state).map_err(io_failed(state))?;
        let kind_path = self.path(key, ".kind");
        fs::write(&kind_path, spec.kind.to_string()).map_err(io_failed(&kind_path))?;
        match spec.kind {
            JobKind::Check => self.start_check(key, spec),
            _ => self.start_model(key, spec),
        }
    }

    /// A model job is found once `delegate run` printed its id. A check is
    /// found when it has ended or its process still runs. One whose process
    /// is gone with no exit recorded is found as a failed check.
    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        check_key(key)?;
        let kind_path = self.path(key, ".kind");
        let kind = match fs::read_to_string(&kind_path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            read => read.map_err(io_failed(&kind_path))?,
        };
        let kind = parse_handle(&JobHandle(format!("{}:{key}", kind.trim())))?.0;
        if kind == JobKind::Check {
            return self.find_check(key);
        }
        Ok(self.started_id(key)?.map(|id| handle(kind, &id)))
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        loop {
            if let Some(state) = self.wait_for(job, Duration::from_secs(3600))? {
                return Ok(state);
            }
        }
    }

    fn wait_for(&self, job: &JobHandle, timeout: Duration) -> Result<Option<JobState>, PortError> {
        let (kind, name) = parse_handle(job)?;
        if kind == JobKind::Check {
            return self.wait_check(name, timeout);
        }
        let Some(record) = self.watch(name, timeout)? else {
            return Ok(None);
        };
        let sent = self.sent_for(kind, name)?;
        Ok(Some(record_state(kind, &record, &sent)))
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        let (kind, name) = parse_handle(job)?;
        if kind == JobKind::Check {
            return Ok(JobResult {
                log: self.path(name, ".check.log").display().to_string(),
                tokens: None,
                output: JobOutput::None,
            });
        }
        let record = self.ended(name)?;
        let log = self.path(name, ".txt");
        fs::write(&log, text(&record)).map_err(io_failed(&log))?;
        let sent = self.sent_for(kind, name)?;
        let (output, tokens) = match record_state(kind, &record, &sent) {
            JobState::Succeeded => (
                parse_output(kind, text(&record), &sent),
                tokens(&record).ok().flatten(),
            ),
            JobState::Failed => (None, None),
        };
        Ok(JobResult {
            log: log.display().to_string(),
            tokens,
            output: output.unwrap_or(JobOutput::None),
        })
    }
}

#[cfg(test)]
mod tests;
