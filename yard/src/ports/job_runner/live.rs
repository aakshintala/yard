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
//! - `<id>.txt`: a finished model job's final text, raw. This is the job's log.
//! - `<key>.check.log` and `<key>.check.exit`: the check's output, and how it
//!   ended (`0`, `exit <n>`, `signal` or `timeout`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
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

/// Every job record field this adapter reads, as JSON pointers into the record
/// `delegate watch` prints. The only other `delegate` output it reads: `run`
/// prints the job id on its first stdout line, and `watch --timeout` exits 0
/// once the job has ended and 1 while it still runs.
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
    /// The `delegate` binary: a bare name is looked up on `PATH`.
    pub delegate: PathBuf,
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
    /// How long a check may run before it is killed and fails.
    pub check_timeout: Duration,
}

pub struct LiveJobRunner {
    config: LiveConfig,
    checks: RefCell<HashMap<String, Running>>,
}

/// A check this process started and has not seen end.
struct Running {
    child: Child,
    deadline: Instant,
    tmp: PathBuf,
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
        let id_path = self.path(key, ".id");
        let id_file = File::create(&id_path).map_err(io_failed(&id_path))?;
        let run = Command::new(&self.config.delegate)
            .args(["run", "--model", &model, "--cwd"])
            .arg(&spec.worktree)
            .arg("--prompt-file")
            .arg(&prompt)
            .stdin(Stdio::null())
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

    /// The job id `delegate run` printed for `key`, when it printed one.
    fn started_id(&self, key: &str) -> Result<Option<String>, PortError> {
        let path = self.path(key, ".id");
        let text = match fs::read_to_string(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            read => read.map_err(io_failed(&path))?,
        };
        let id = text.lines().next().unwrap_or("").trim();
        Ok((!id.is_empty()).then(|| id.to_string()))
    }

    fn start_check(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        let tmp = self.config.check_tmp.join(key);
        fs::create_dir_all(&tmp).map_err(io_failed(&tmp))?;
        let exit = self.path(key, ".check.exit");
        if let Err(error) = fs::remove_file(&exit)
            && error.kind() != io::ErrorKind::NotFound
        {
            return Err(io_failed(&exit)(error));
        }
        let log_path = self.path(key, ".check.log");
        let log = File::create(&log_path).map_err(io_failed(&log_path))?;
        let err_log = log.try_clone().map_err(io_failed(&log_path))?;
        let child = Command::new("/bin/sh")
            .arg("-c")
            .arg(&self.config.check)
            .current_dir(&spec.worktree)
            .env("TMPDIR", &tmp)
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(err_log)
            // Its own process group, so a timeout kills everything it started.
            .process_group(0)
            .spawn()
            .map_err(|error| failed(format!("starting the check: {error}")))?;
        let deadline = Instant::now() + self.config.check_timeout;
        let running = Running {
            child,
            deadline,
            tmp,
        };
        self.checks.borrow_mut().insert(key.to_string(), running);
        Ok(handle(JobKind::Check, key))
    }

    fn wait_check(&self, key: &str, timeout: Duration) -> Result<Option<JobState>, PortError> {
        let exit_path = self.path(key, ".check.exit");
        let mut checks = self.checks.borrow_mut();
        let Some(running) = checks.get_mut(key) else {
            // Ended earlier, perhaps in a pass that has since died.
            let ended = fs::read_to_string(&exit_path).map_err(io_failed(&exit_path))?;
            return Ok(Some(check_state(&ended)));
        };
        let until = Instant::now() + timeout;
        let ended = loop {
            let status = running.child.try_wait();
            match status.map_err(|error| failed(format!("waiting on the check: {error}")))? {
                Some(status) if status.success() => break "0".to_string(),
                Some(status) => match status.code() {
                    Some(code) => break format!("exit {code}"),
                    None => break "signal".to_string(),
                },
                None => {}
            }
            let now = Instant::now();
            if now >= running.deadline {
                kill_group(&mut running.child);
                let seconds = self.config.check_timeout.as_secs_f64();
                let log = self.path(key, ".check.log");
                let mut log = OpenOptions::new().append(true).open(&log);
                let note = format!("\nyard: the check timed out after {seconds} s\n");
                if let Ok(log) = log.as_mut() {
                    let _ = log.write_all(note.as_bytes());
                }
                break "timeout".to_string();
            }
            if now >= until {
                return Ok(None);
            }
            thread::sleep(Duration::from_millis(20).min(until - now));
        };
        if let Some(running) = checks.remove(key) {
            match fs::remove_dir_all(&running.tmp) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => {
                    return Err(io_failed(&running.tmp)(error));
                }
                _ => {}
            }
        }
        fs::write(&exit_path, &ended).map_err(io_failed(&exit_path))?;
        Ok(Some(check_state(&ended)))
    }

    /// Wait up to `timeout` for a `delegate` job and return its record, or
    /// `None` while it still runs.
    fn watch(&self, id: &str, timeout: Duration) -> Result<Option<Value>, PortError> {
        let seconds = timeout.as_secs().max(1).to_string();
        let out = Command::new(&self.config.delegate)
            .args(["watch", id, "--timeout", &seconds])
            // Under Claude Code `delegate watch` ignores `--timeout`, which
            // would hold the claim unrenewed until the job ends.
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_ENTRYPOINT")
            .stdin(Stdio::null())
            .output()
            .map_err(io_failed(&self.config.delegate))?;
        match out.status.code() {
            Some(0) => serde_json::from_slice(&out.stdout)
                .map(Some)
                .map_err(|error| failed(format!("delegate watch {id}: bad record: {error}"))),
            Some(1) => Ok(None),
            _ => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                Err(failed(format!("delegate watch {id}: {}", stderr.trim())))
            }
        }
    }

    fn ended(&self, id: &str) -> Result<Value, PortError> {
        let record = self.watch(id, Duration::from_secs(1))?;
        record.ok_or_else(|| failed(format!("job {id} has not ended")))
    }
}

/// Kill the check and everything it started, then reap it.
fn kill_group(child: &mut Child) {
    let group = format!("-{}", child.id());
    let killed = Command::new("kill")
        .args(["-KILL", "--", &group])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if !killed.is_ok_and(|status| status.success()) {
        let _ = child.kill();
    }
    let _ = child.wait();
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
/// one that parses.
fn parse_output(kind: JobKind, text: &str) -> Option<JobOutput> {
    match kind {
        JobKind::Review => {
            let parsed: ReviewBlock = serde_json::from_str(block(text, REVIEW_BLOCK)?).ok()?;
            Some(JobOutput::Review {
                findings: parsed.findings,
            })
        }
        JobKind::Verify => {
            let parsed: VerifyBlock = serde_json::from_str(block(text, VERIFY_BLOCK)?).ok()?;
            let open = parsed.open.into_iter().map(FindingId).collect();
            Some(JobOutput::Verify { open })
        }
        _ => Some(JobOutput::None),
    }
}

fn text(record: &Value) -> &str {
    record.pointer(TEXT).and_then(Value::as_str).unwrap_or("")
}

/// A job succeeded only when `delegate` says `DONE` and its text holds the
/// output its kind must end with. Anything else failed: never a guess.
fn record_state(kind: JobKind, record: &Value) -> JobState {
    let done = record.pointer(STATUS).and_then(Value::as_str) == Some("DONE");
    match done && parse_output(kind, text(record)).is_some() {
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
    /// found only once it has ended: a check whose pass died is started again.
    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        check_key(key)?;
        let kind_path = self.path(key, ".kind");
        let kind = match fs::read_to_string(&kind_path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            read => read.map_err(io_failed(&kind_path))?,
        };
        let kind = parse_handle(&JobHandle(format!("{}:{key}", kind.trim())))?.0;
        if kind == JobKind::Check {
            let ended = self.path(key, ".check.exit").exists();
            return Ok(ended.then(|| handle(kind, key)));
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
        let record = self.watch(name, timeout)?;
        Ok(record.map(|record| record_state(kind, &record)))
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        let (kind, name) = parse_handle(job)?;
        if kind == JobKind::Check {
            return Ok(JobResult {
                log: self.path(name, ".check.log").display().to_string(),
                tokens: 0,
                output: JobOutput::None,
            });
        }
        let record = self.ended(name)?;
        let log = self.path(name, ".txt");
        fs::write(&log, text(&record)).map_err(io_failed(&log))?;
        let tokens = |field| record.pointer(field).and_then(Value::as_u64).unwrap_or(0);
        let output = match record_state(kind, &record) {
            JobState::Succeeded => parse_output(kind, text(&record)),
            JobState::Failed => None,
        };
        Ok(JobResult {
            log: log.display().to_string(),
            tokens: tokens(INPUT_TOKENS) + tokens(OUTPUT_TOKENS),
            output: output.unwrap_or(JobOutput::None),
        })
    }
}

#[cfg(test)]
mod tests;
