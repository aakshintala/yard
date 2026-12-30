//! The job runner of a role that has an account of its own (`docs/design/
//! roles.md`, section 7): its sessions and plain helpers run in that
//! account's runner, `yard runner` with a `[role]` table, on this host.
//!
//! Holds: [`RoleRouter`], which sends each call about a job to the runner
//! that has it, and [`RoleJobRunner`], one account's runner as `yardd` calls
//! it. A runner that cannot be reached is an error that names it: nothing
//! here ever starts a role's job in `yardd` instead. `yardd` opens no file
//! in the role's home; what it reads of a job comes over the socket.
//!
//! Edit it for: where a role's job runs, how its runner is asked, or the
//! policy files a session starts with.

use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::live::{LiveJobRunner, ORDER, Order, PolicyFiles, check_key};
use super::remote::take_result;
use super::{
    JobHandle, JobKind, JobResult, JobRunner, JobSpec, JobState, Pick, SessionStop, builtin,
};
use crate::ports::PortError;
use crate::worker::key_kind;
use crate::worker::protocol::{Ended, Message, SessionFacts};
use crate::worker::runner::peer_ids;

const PORT: &str = "job_runner";
/// How long a runner has to answer one call. A start waits for the job's
/// supervisor, and a stop for its end.
const ANSWER: Duration = Duration::from_secs(60);
/// The longest line a runner may answer with: a `fetch` carries 1 MiB, a
/// `result` the job's record.
const LINE_MAX: usize = 64 << 20;
/// How often a wait asks whether its job ended.
const POLL: Duration = Duration::from_millis(250);
/// The file in `yardd`'s own dir for a job that names the runner it was
/// given to, a [`Mark`].
const MARK: &str = "runner";
/// The folder the policy files of a role's sessions sit in, each session's
/// under its key, beside the role's activation settings.
const POLICY: &str = "policy";

fn failed(message: String) -> PortError {
    PortError::Failed {
        port: PORT,
        message,
    }
}

/// The account a role runs in and the socket of its runner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RoleAccount {
    pub(crate) account: String,
    pub(crate) socket: PathBuf,
}

/// The runner of every role in `config` that sets an account, by role name.
pub(crate) fn accounts(config: &crate::config::Config) -> BTreeMap<String, RoleAccount> {
    let roles = config.roles.iter().flatten();
    roles
        .filter_map(|(name, role)| {
            let to = RoleAccount {
                account: role.account.clone()?,
                socket: role.runner_socket()?,
            };
            Some((name.clone(), to))
        })
        .collect()
}

/// What `yardd` keeps of a job it gave to a role's runner, written before
/// the launch: every later call about the job goes there, whatever the
/// config then says.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Mark {
    #[serde(flatten)]
    to: RoleAccount,
    /// The session's policy folder, removed once it ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    policy: Option<PathBuf>,
}

/// One account's runner. `policy` picks the model and fills the order, and
/// its state dir holds `yardd`'s copies of what the runner's jobs left.
pub(crate) struct RoleJobRunner<'a> {
    to: RoleAccount,
    policy: &'a LiveJobRunner,
    send_mid_run: bool,
}

impl RoleAccount {
    /// The socket recorded for a job, independent of current configuration.
    pub(crate) fn marked_socket(dir: &Path) -> Result<PathBuf, PortError> {
        read_mark(&dir.join(MARK))?
            .map(|mark| mark.to.socket)
            .ok_or_else(|| failed("the job has no runner mark".to_string()))
    }

    /// Read one batch through the job's immutable runner mark.
    pub(crate) fn marked_events(
        dir: &Path,
        key: &str,
        from: u64,
    ) -> Result<(crate::worker::protocol::EventLines, bool), PortError> {
        check_key(key)?;
        let runner = read_mark(&dir.join(MARK))?
            .ok_or_else(|| failed("the job has no runner mark".to_string()))?
            .to;
        let value = |call| match runner.ask(call)? {
            Message::Reply { ok, .. } => Ok(ok),
            other => Err(failed(format!("unexpected reply: {other:?}"))),
        };
        // Observe the end before reading EOF. Otherwise a job could append
        // its last lines and end between the read and the end check, and we
        // would certify a log that is missing those lines.
        let ended = if dir.join("exit").is_file() {
            true
        } else {
            let end: Option<Ended> = serde_json::from_value(value(Message::Result {
                id: 0,
                key: key.to_string(),
            })?)
            .map_err(|error| failed(format!("runner result: {error}")))?;
            end.is_some()
        };
        let lines = serde_json::from_value(value(Message::Events {
            id: 0,
            key: key.to_string(),
            from,
            max: crate::worker::LOG_BATCH,
        })?)
        .map_err(|error| failed(format!("runner events: {error}")))?;
        Ok((lines, ended))
    }

    fn name(&self) -> String {
        format!(
            "the runner of account {} at {}",
            self.account,
            self.socket.display()
        )
    }

    fn unreachable(&self, why: impl std::fmt::Display) -> PortError {
        failed(format!("{} cannot be reached: {why}", self.name()))
    }

    /// A connection to the runner, once its process is seen to be the
    /// account's.
    fn connect(&self) -> Result<UnixStream, PortError> {
        let Some((uid, _)) = crate::accounts::user(&self.account) else {
            return Err(self.unreachable("this host has no such user"));
        };
        let stream = UnixStream::connect(&self.socket).map_err(|error| self.unreachable(error))?;
        match peer_ids(stream.as_raw_fd()) {
            Some((peer, _)) if peer == uid => Ok(stream),
            _ => Err(self.unreachable("another user listens on the socket")),
        }
    }

    /// The reply to `call`, on a connection of its own. The runner is the
    /// role's, so its answer is bounded in time and length.
    fn ask(&self, call: Message) -> Result<Message, PortError> {
        let mut stream = self.connect()?;
        let deadline = Instant::now() + ANSWER;
        let id = 1;
        let io = |error: std::io::Error| match error.kind() {
            ErrorKind::WouldBlock | ErrorKind::TimedOut => {
                self.unreachable(format!("no answer within {} s", ANSWER.as_secs()))
            }
            _ => self.unreachable(error),
        };
        stream.set_write_timeout(Some(ANSWER)).map_err(io)?;
        stream
            .write_all(call.with_id(id).line().as_bytes())
            .map_err(io)?;
        let mut held = Vec::new();
        let mut chunk = vec![0; 1 << 16];
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io(ErrorKind::TimedOut.into()));
            }
            stream.set_read_timeout(Some(left)).map_err(io)?;
            let read = match stream.read(&mut chunk) {
                Ok(0) => return Err(self.unreachable("it closed the connection unanswered")),
                Ok(read) => read,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => return Err(io(error)),
            };
            let mut searched = held.len();
            held.extend_from_slice(&chunk[..read]);
            while let Some(at) = held[searched..].iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = held.drain(..=searched + at).collect();
                searched = 0;
                // What the runner sends unasked is some other job's.
                match serde_json::from_slice::<Message>(&line) {
                    Ok(Message::Error { id: got, error }) if got == id => {
                        return Err(error.into_port(PORT));
                    }
                    Ok(message) if message.id() == Some(id) => return Ok(message),
                    Ok(_) => {}
                    Err(error) => {
                        return Err(self.unreachable(format!("it answered no message: {error}")));
                    }
                }
            }
            if held.len() > LINE_MAX {
                return Err(self.unreachable("its answer is too long"));
            }
        }
    }
}

impl RoleJobRunner<'_> {
    fn name(&self) -> String {
        self.to.name()
    }

    fn ask(&self, call: Message) -> Result<Message, PortError> {
        self.to.ask(call)
    }

    /// The value a plain reply to `call` carries.
    fn value(&self, call: Message) -> Result<Value, PortError> {
        match self.ask(call)? {
            Message::Reply { ok, .. } => Ok(ok),
            other => Err(failed(format!(
                "{}: unexpected reply: {other:?}",
                self.name()
            ))),
        }
    }

    fn typed<T: serde::de::DeserializeOwned>(&self, call: Message) -> Result<T, PortError> {
        serde_json::from_value(self.value(call)?)
            .map_err(|error| failed(format!("{}: unexpected reply: {error}", self.name())))
    }

    fn ended(&self, key: &str) -> Result<Option<Ended>, PortError> {
        check_key(key)?;
        self.typed(Message::Result {
            id: 0,
            key: key.to_string(),
        })
    }

    fn facts(&self, key: &str, ended: bool) -> Result<SessionFacts, PortError> {
        check_key(key)?;
        self.typed(Message::Session {
            id: 0,
            key: key.to_string(),
            ended,
        })
    }

    fn mark_path(&self, key: &str) -> PathBuf {
        self.policy.state().join(key).join(MARK)
    }

    /// Launch `order` under `key`. The mark goes first, so a launch whose
    /// answer is lost is found on this runner and nowhere else.
    fn launch(&self, key: &str, spec: &JobSpec, mut order: Order) -> Result<JobHandle, PortError> {
        let mut mark = Mark {
            to: self.to.clone(),
            policy: None,
        };
        if order.kind == JobKind::Activation {
            // `spec.worktree` is the folder `yardd` keeps the role's
            // activation settings in; the session runs in the role's own.
            mark.policy = policy_files(&spec.worktree, key, &mut order)?;
            order.worktree = PathBuf::new();
        }
        // The job reaches `yardd` by the socket this config names, whether or
        // not the role's runner was started with one.
        if let Some(config) = self.policy.config_file() {
            let config = std::path::absolute(config)
                .map_err(|error| failed(format!("{}: {error}", config.display())))?;
            order.env.retain(|(name, _)| name != "YARD_CONFIG");
            order
                .env
                .push(("YARD_CONFIG".to_string(), config.display().to_string()));
        }
        let path = self.mark_path(key);
        let text = serde_json::to_string(&mark).map_err(|error| failed(error.to_string()))?;
        fs::create_dir_all(path.parent().unwrap_or(&path))
            .and_then(|()| super::supervise::write_atomic(&path, &text))
            .map_err(|error| failed(format!("{}: {error}", path.display())))?;
        match self.ask(Message::Launch {
            id: 0,
            key: key.to_string(),
            order: Box::new(order),
            token: None,
        })? {
            Message::Started { handle, .. } => Ok(JobHandle(handle)),
            other => Err(failed(format!(
                "{}: unexpected reply to launch: {other:?}",
                self.name()
            ))),
        }
    }

    /// Resume `from`, whose harness session is `session` when this runner
    /// never ran it.
    fn resume_as(
        &self,
        key: &str,
        from: &JobHandle,
        session: Option<String>,
        spec: &JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        check_key(key)?;
        if let Some(handle) = self.find(key)? {
            return Ok(handle);
        }
        let mut order = self.policy.prepare_refusing(spec, &[])?;
        order.prompt = Some(prompt.to_string());
        order.resume = Some(from.0.clone());
        order.resume_session = session;
        // The session keeps the system prompt it started with.
        order.system = None;
        self.launch(key, spec, order)
    }

    /// Remove the policy folder of the ended session `key`.
    fn forget_policy(&self, key: &str) {
        if let Some(folder) = read_mark(&self.mark_path(key))
            .ok()
            .flatten()
            .and_then(|mark| mark.policy)
        {
            let _ = fs::remove_dir_all(folder);
        }
    }
}

fn read_mark(path: &Path) -> Result<Option<Mark>, PortError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(None);
        }
        Err(error) => return Err(failed(format!("{}: {error}", path.display()))),
    };
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|error| failed(format!("{}: {error}", path.display())))
}

/// Write the session's policy files under `folder` and name them in `order`,
/// in place of the text it carried: the role reads them there and cannot
/// change them. Returns their folder; `None` for a harness that takes no
/// such file, whose order keeps the text.
fn policy_files(folder: &Path, key: &str, order: &mut Order) -> Result<Option<PathBuf>, PortError> {
    let claude = harness::Driver::Claude;
    if order
        .harness
        .as_ref()
        .and_then(|picked| harness::Driver::named(&picked.name))
        != Some(claude)
    {
        return Ok(None);
    }
    let all = folder.join(POLICY);
    let own = all.join(key);
    let io = |path: &Path, error: std::io::Error| failed(format!("{}: {error}", path.display()));
    fs::create_dir_all(&own).map_err(|error| io(&own, error))?;
    // Whatever `yardd`'s umask. Who can reach the folder at all is up to the
    // folders above it, `yardd`'s own.
    for dir in [&all, &own] {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755))
            .map_err(|error| io(dir, error))?;
    }
    let write = |name: &str, text: &str| {
        let path = own.join(name);
        fs::write(&path, text)
            .and_then(|()| fs::set_permissions(&path, fs::Permissions::from_mode(0o644)))
            .map_err(|error| io(&path, error))?;
        Ok::<_, PortError>(path)
    };
    // The role's hooks are project settings when `yardd` runs the session,
    // read from its working directory; here that is the role's to write.
    let hooks = folder.join(crate::activations::HOOK_SETTINGS);
    let hooks = match fs::read_to_string(&hooks) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(io(&hooks, error)),
    };
    let mut settings = serde_json::Map::new();
    for text in [hooks, order.auto_mode_settings.take()]
        .into_iter()
        .flatten()
    {
        match serde_json::from_str(&text) {
            Ok(Value::Object(more)) => settings.extend(more),
            _ => return Err(failed(format!("job {key}: its settings are no object"))),
        }
    }
    let settings = builtin::settings_text(
        &Value::Object(settings).to_string(),
        order.session_keep_days,
    )
    .map_err(|error| failed(format!("job {key}: {error}")))?;
    order.policy = Some(PolicyFiles {
        settings: Some(write("settings.json", &settings)?),
        system: match order.system.take() {
            Some(text) => Some(write("system.md", &text)?),
            None => None,
        },
    });
    Ok(Some(own))
}

impl JobRunner for RoleJobRunner<'_> {
    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        self.policy.pick(spec)
    }

    fn ready(&self, _key: &str) -> Result<(), PortError> {
        self.value(Message::Jobs { id: 0 }).map(drop)
    }

    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        check_key(key)?;
        if let Some(handle) = self.find(key)? {
            return Ok(handle);
        }
        let order = self.policy.prepare_refusing(spec, &[])?;
        self.launch(key, spec, order)
    }

    fn resume(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        self.resume_as(key, from, None, spec, prompt)
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        check_key(key)?;
        let found: Option<String> = self.typed(Message::Find {
            id: 0,
            key: key.to_string(),
        })?;
        Ok(found.map(JobHandle))
    }

    fn stop(&self, key: &str) -> Result<(), PortError> {
        let kind = key_kind(key).ok_or_else(|| failed(format!("key {key} names no job kind")))?;
        self.value(Message::Cancel {
            id: 0,
            key: key.to_string(),
            kind,
        })?;
        self.forget_policy(key);
        Ok(())
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        loop {
            if let Some(state) = self.wait_for(job, Duration::from_secs(3600))? {
                return Ok(state);
            }
        }
    }

    fn wait_for(&self, job: &JobHandle, timeout: Duration) -> Result<Option<JobState>, PortError> {
        let until = Instant::now() + timeout;
        loop {
            if let Some(ended) = self.ended(&job.0)? {
                return Ok(Some(ended.state));
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            std::thread::sleep(left.min(POLL));
        }
    }

    /// Copies the job's files from the runner into `yardd`'s own dir for it.
    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        let key = job.0.as_str();
        let ended = self
            .ended(key)?
            .ok_or_else(|| failed(format!("job {key} has not ended")))?;
        let result = take_result(
            &|call| self.ask(call),
            self.policy.state(),
            &self.name(),
            key,
            ended,
            &|| self.ended(key),
        )?;
        self.forget_policy(key);
        Ok(result)
    }

    fn reported_tokens(&self, job: &JobHandle) -> Result<Option<u64>, PortError> {
        check_key(&job.0)?;
        self.typed(Message::Tokens {
            id: 0,
            key: job.0.clone(),
        })
    }

    fn hub_answers(&self, job: &JobHandle, within: Duration) -> Result<bool, PortError> {
        check_key(&job.0)?;
        self.typed(Message::HubAnswers {
            id: 0,
            key: job.0.clone(),
            within_ms: u64::try_from(within.as_millis()).unwrap_or(u64::MAX),
        })
    }

    fn stop_session(
        &self,
        job: &JobHandle,
        session: &str,
        within: Duration,
    ) -> Result<SessionStop, PortError> {
        check_key(&job.0)?;
        self.typed(Message::StopSession {
            id: 0,
            key: job.0.clone(),
            session: session.to_string(),
            within_ms: u64::try_from(within.as_millis()).unwrap_or(u64::MAX),
        })
    }

    fn compactions_confirmed(
        &self,
        job: &JobHandle,
        ended: bool,
    ) -> Result<Option<u32>, PortError> {
        Ok(self.facts(&job.0, ended)?.compactions)
    }

    /// Written to the session's own socket in the runner's send directory
    /// (worker.md section 7), not to the runner. A session with no socket
    /// ended, unless the runner itself is gone.
    fn send(&self, job: &JobHandle, text: &str) -> Result<harness::Sent, PortError> {
        check_key(&job.0)?;
        if !self.send_mid_run {
            return Ok(harness::Sent::Ended);
        }
        let socket = self.to.socket.with_extension("send").join(&job.0);
        if !socket.exists() {
            self.to.connect()?;
        }
        builtin::post(&socket, text)
            .and_then(builtin::Posted::answer)
            .map_err(|error| failed(format!("{}: {error}", socket.display())))
    }

    fn ends_through_tool(&self, kind: JobKind) -> bool {
        self.policy.ends_through_tool(kind)
    }

    fn reads_result(&self, kind: JobKind) -> bool {
        self.policy.reads_result(kind)
    }

    fn can_resume(&self, job: &JobHandle) -> bool {
        self.facts(&job.0, true).is_ok_and(|facts| facts.can_resume)
    }

    /// `result` writes the copy of the job's `exit` last.
    fn recorded_lost(&self, job: &JobHandle) -> bool {
        self.policy.recorded_lost(job)
    }

    fn supervisor_gone(&self, key: &str) -> bool {
        self.facts(key, false)
            .is_ok_and(|facts| facts.supervisor_gone)
    }

    fn same_harness(&self, job: &JobHandle, model: &str) -> bool {
        let Ok(facts) = self.facts(&job.0, true) else {
            return false;
        };
        match (facts.harness, self.policy.serving_harness(model)) {
            (Some(was), Some(now)) => was == now,
            _ => true,
        }
    }

    fn finished_at(&self, job: &JobHandle) -> Option<crate::types::Timestamp> {
        let facts = self.facts(&job.0, true).ok()?;
        facts.finished_at.map(crate::types::Timestamp)
    }
}

/// The role a key's activation or helper is of; `None` for a job of no role.
pub(crate) type RoleOf = Box<dyn Fn(&str) -> Result<Option<String>, PortError>>;

/// The activations' runner: `home`, `yardd`'s own, and the runners of the
/// roles in `accounts`. A job goes where its mark says; one with an order in
/// `home`'s state ran there, before its role had an account; a new one goes
/// where its role's account says.
pub(crate) struct RoleRouter {
    pub(crate) home: LiveJobRunner,
    /// Whether this host's sessions take messages while they run.
    pub(crate) send_mid_run: bool,
    /// By role name.
    pub(crate) accounts: BTreeMap<String, RoleAccount>,
    pub(crate) role_of: RoleOf,
}

enum Place<'a> {
    Home(&'a LiveJobRunner),
    Role(RoleJobRunner<'a>),
}

impl Place<'_> {
    fn runner(&self) -> &dyn JobRunner {
        match self {
            Place::Home(home) => *home,
            Place::Role(role) => role,
        }
    }
}

impl RoleRouter {
    fn at(&self, key: &str) -> Result<Place<'_>, PortError> {
        check_key(key)?;
        let role = |to: RoleAccount| {
            Place::Role(RoleJobRunner {
                to,
                policy: &self.home,
                send_mid_run: self.send_mid_run,
            })
        };
        let dir = self.home.state().join(key);
        if let Some(mark) = read_mark(&dir.join(MARK))? {
            return Ok(role(mark.to));
        }
        if self.accounts.is_empty() || dir.join(ORDER).exists() {
            return Ok(Place::Home(&self.home));
        }
        let account = (self.role_of)(key)?.and_then(|name| self.accounts.get(&name));
        Ok(account.map_or(Place::Home(&self.home), |to| role(to.clone())))
    }
}

impl JobRunner for RoleRouter {
    fn await_stop(&self, ticket: crate::types::TicketId) {
        self.home.await_stop(ticket);
    }

    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        self.home.pick(spec)
    }

    fn ready(&self, key: &str) -> Result<(), PortError> {
        self.at(key)?.runner().ready(key)
    }

    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        self.at(key)?.runner().start(key, spec)
    }

    /// A session the account's runner never ran is resumed by its harness
    /// session's id: its saved conversation was copied to the role's home.
    fn resume(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        match self.at(key)? {
            Place::Home(home) => home.resume(key, from, spec, prompt),
            Place::Role(role) => {
                let session = match self.at(&from.0)? {
                    Place::Home(home) => builtin::session(&home.state().join(&from.0)),
                    Place::Role(_) => None,
                };
                role.resume_as(key, from, session, spec, prompt)
            }
        }
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.at(key)?.runner().find(key)
    }

    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.at(key)?.runner().stop(key)
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.at(&job.0)?.runner().wait(job)
    }

    fn wait_for(&self, job: &JobHandle, timeout: Duration) -> Result<Option<JobState>, PortError> {
        self.at(&job.0)?.runner().wait_for(job, timeout)
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.at(&job.0)?.runner().result(job)
    }

    fn reported_tokens(&self, job: &JobHandle) -> Result<Option<u64>, PortError> {
        self.at(&job.0)?.runner().reported_tokens(job)
    }

    fn hub_answers(&self, job: &JobHandle, within: Duration) -> Result<bool, PortError> {
        self.at(&job.0)?.runner().hub_answers(job, within)
    }

    fn stop_session(
        &self,
        job: &JobHandle,
        session: &str,
        within: Duration,
    ) -> Result<SessionStop, PortError> {
        self.at(&job.0)?.runner().stop_session(job, session, within)
    }

    fn compactions_confirmed(
        &self,
        job: &JobHandle,
        ended: bool,
    ) -> Result<Option<u32>, PortError> {
        self.at(&job.0)?.runner().compactions_confirmed(job, ended)
    }

    fn send(&self, job: &JobHandle, text: &str) -> Result<harness::Sent, PortError> {
        self.at(&job.0)?.runner().send(job, text)
    }

    fn tools(&self, job: &JobHandle) -> Option<crate::worker::protocol::JobTools> {
        self.at(&job.0).ok()?.runner().tools(job)
    }

    fn check_command(&self) -> Option<Vec<String>> {
        self.home.check_command()
    }

    fn slot(&self, key: &str) -> Option<u32> {
        self.at(key).ok()?.runner().slot(key)
    }

    fn ends_through_tool(&self, kind: JobKind) -> bool {
        self.home.ends_through_tool(kind)
    }

    fn reads_result(&self, kind: JobKind) -> bool {
        self.home.reads_result(kind)
    }

    fn can_resume(&self, job: &JobHandle) -> bool {
        self.at(&job.0)
            .is_ok_and(|place| place.runner().can_resume(job))
    }

    fn recorded_lost(&self, job: &JobHandle) -> bool {
        self.home.recorded_lost(job)
    }

    fn supervisor_gone(&self, key: &str) -> bool {
        self.at(key)
            .is_ok_and(|place| place.runner().supervisor_gone(key))
    }

    fn same_harness(&self, job: &JobHandle, model: &str) -> bool {
        self.at(&job.0)
            .is_ok_and(|place| place.runner().same_harness(job, model))
    }

    fn finished_at(&self, job: &JobHandle) -> Option<crate::types::Timestamp> {
        self.at(&job.0).ok()?.runner().finished_at(job)
    }

    fn recorded_by(&self, kind: JobKind) -> Option<String> {
        self.home.recorded_by(kind)
    }
}
