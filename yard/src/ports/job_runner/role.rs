//! The job runner of a role that has an account of its own (`docs/design/
//! roles.md`, section 7): its sessions and plain helpers run in that
//! account's runner, `yard runner` with a `[role]` table, either directly
//! on this host or through a saved remote worker route.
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
use super::remote::Workers;
use super::remote::take_result;
use super::{
    JobHandle, JobKind, JobResult, JobRunner, JobSpec, JobState, Pick, SessionStop, TargetTool,
    builtin,
};
use crate::ports::PortError;
use crate::worker::key_kind;
use crate::worker::protocol::{Ended, Message, RelayRoute, SessionFacts, TargetCheck};
use crate::worker::runner::peer_ids;
use std::sync::Arc;

mod policy;
mod resume;
#[cfg(test)]
mod tests;
use policy::policy_files;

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remote: Option<RemoteRole>,
}

/// The variable naming a placed role session to its own `yard slot run`.
pub(crate) const SLOT_JOB: &str = "YARD_SLOT_JOB";

/// The folder a placed role session's slot guard records itself under: its
/// account runner's state folder, set by that runner as it launches.
pub(crate) const SLOT_GUARDS: &str = "YARD_SLOT_GUARDS";

/// The saved route of the job in `dir`; `None` for a job not placed.
pub(crate) fn marked_route(dir: &Path) -> Result<Option<RelayRoute>, PortError> {
    Ok(read_mark(&dir.join(MARK))?
        .and_then(|mark| mark.remote)
        .map(|remote| remote.route))
}

/// A trusted saved route and the administrator-installed policy for its launch.
/// Built by `activations::remote`, from the saved route or, before one is saved,
/// the administrator's mapping for the placement's host.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct RemoteRole {
    pub(crate) route: RelayRoute,
    pub(crate) policy_digest: String,
}

/// One account's runner. `policy` picks the model and fills the order, and
/// its state dir holds `yardd`'s copies of what the runner's jobs left.
pub(crate) struct RoleJobRunner<'a> {
    to: RoleAccount,
    policy: &'a LiveJobRunner,
    send_mid_run: bool,
    remote: Option<RemoteRole>,
    workers: Option<&'a Workers>,
}

impl RoleAccount {
    /// The socket a job's runner mark names, from the mark's bytes. A mark that
    /// is not JSON of the mark's shape, an empty one for instance, fails.
    pub(crate) fn marked_socket(path: &Path, bytes: &[u8]) -> Result<PathBuf, PortError> {
        serde_json::from_slice::<Mark>(bytes)
            .map(|mark| mark.to.socket)
            .map_err(|error| failed(format!("{}: {error}", path.display())))
    }

    /// Read one batch through the job's immutable runner mark.
    pub(crate) fn marked_events(
        dir: &Path,
        key: &str,
        from: u64,
        workers: Option<&Workers>,
    ) -> Result<(crate::worker::protocol::EventLines, bool), (bool, String)> {
        let job_error = |error: PortError| (false, error.to_string());
        check_key(key).map_err(job_error)?;
        let mark = read_mark(&dir.join(MARK))
            .map_err(job_error)?
            .ok_or_else(|| job_error(failed("the job has no runner mark".to_string())))?;
        let value = |call| {
            let answer = if let Some(remote) = &mark.remote {
                crate::worker::protocol::lifecycle::role_call(&remote.route, &call)
                    .map_err(|error| job_error(failed(error)))?;
                let connection = workers
                    .and_then(|workers| workers.get(&remote.route.host))
                    .ok_or_else(|| {
                        (
                            true,
                            format!("worker {} is disconnected", remote.route.host),
                        )
                    })?;
                connection
                    .call(|id| Message::RoleCall {
                        id,
                        route: Box::new(remote.route.clone()),
                        call: Box::new(call.with_id(id)),
                    })
                    .map_err(|error| {
                        (
                            matches!(error, PortError::HostDown { .. }),
                            error.to_string(),
                        )
                    })?
            } else {
                mark.to
                    .ask_classified(call)
                    .map_err(|(unreachable, error)| (unreachable, error.to_string()))?
            };
            match answer {
                Message::Reply { ok, .. } => Ok(ok),
                other => Err(job_error(failed(format!("unexpected reply: {other:?}")))),
            }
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
            .map_err(|error| job_error(failed(format!("runner result: {error}"))))?;
            end.is_some()
        };
        let lines = serde_json::from_value(value(Message::Events {
            id: 0,
            key: key.to_string(),
            from,
            max: crate::worker::LOG_BATCH,
        })?)
        .map_err(|error| job_error(failed(format!("runner events: {error}"))))?;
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
        self.ask_classified(call).map_err(|(_, error)| error)
    }

    // Only connection and wire failures make other jobs on this socket wait.
    fn ask_classified(&self, call: Message) -> Result<Message, (bool, PortError)> {
        let mut stream = self.connect().map_err(|error| (true, error))?;
        let deadline = Instant::now() + ANSWER;
        let id = 1;
        let io = |error: std::io::Error| {
            (
                true,
                match error.kind() {
                    ErrorKind::WouldBlock | ErrorKind::TimedOut => {
                        self.unreachable(format!("no answer within {} s", ANSWER.as_secs()))
                    }
                    _ => self.unreachable(error),
                },
            )
        };
        stream.set_write_timeout(Some(ANSWER)).map_err(io)?;
        stream
            .write_all(call.with_id(id).line().as_bytes())
            .map_err(io)?;
        self.read_answer(stream, deadline, id)
    }

    fn read_answer(
        &self,
        mut stream: UnixStream,
        deadline: Instant,
        id: u64,
    ) -> Result<Message, (bool, PortError)> {
        let io = |error: std::io::Error| {
            (
                true,
                match error.kind() {
                    ErrorKind::WouldBlock | ErrorKind::TimedOut => {
                        self.unreachable(format!("no answer within {} s", ANSWER.as_secs()))
                    }
                    _ => self.unreachable(error),
                },
            )
        };
        let mut held = Vec::new();
        let mut chunk = vec![0; 1 << 16];
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io(ErrorKind::TimedOut.into()));
            }
            // macOS may reject a timeout on a peer-closed socket with EINVAL;
            // its buffered answer is still readable, and EOF cannot block.
            match stream.set_read_timeout(Some(left)) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::InvalidInput => {}
                Err(error) => return Err(io(error)),
            }
            let read = match stream.read(&mut chunk) {
                Ok(0) => {
                    return Err((
                        true,
                        self.unreachable("it closed the connection unanswered"),
                    ));
                }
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
                        return Err((false, error.into_port(PORT)));
                    }
                    Ok(message) if message.id() == Some(id) => return Ok(message),
                    Ok(_) => {}
                    Err(error) => {
                        return Err((
                            true,
                            self.unreachable(format!("it answered no message: {error}")),
                        ));
                    }
                }
            }
            if held.len() > LINE_MAX {
                return Err((true, self.unreachable("its answer is too long")));
            }
        }
    }
}

impl RoleJobRunner<'_> {
    fn name(&self) -> String {
        self.to.name()
    }

    fn ask(&self, call: Message) -> Result<Message, PortError> {
        if let Some(remote) = &self.remote {
            crate::worker::protocol::lifecycle::role_call(&remote.route, &call).map_err(failed)?;
            return self.connection(remote)?.call(|id| Message::RoleCall {
                id,
                route: Box::new(remote.route.clone()),
                call: Box::new(call.with_id(id)),
            });
        }
        self.to.ask(call)
    }

    /// The live link of the worker on `remote`'s machine.
    fn connection(&self, remote: &RemoteRole) -> Result<Arc<super::remote::Connection>, PortError> {
        self.workers
            .and_then(|workers| workers.get(&remote.route.host))
            .ok_or_else(|| PortError::HostDown {
                host: remote.route.host.clone(),
            })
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
            remote: self.remote.clone(),
        };
        if order.kind == JobKind::Activation {
            // `spec.worktree` is the folder `yardd` keeps the role's
            // activation settings in; the session runs in the role's own.
            if self.remote.is_none() {
                mark.policy = policy_files(&spec.worktree, key, &mut order)?;
            }
            order.worktree = PathBuf::new();
            // A placed session's own `yard slot run` names it by this. Not
            // `YARD_JOB`: the session ends no job.
            if self.remote.is_some() {
                order.env.retain(|(name, _)| name != SLOT_JOB);
                order.env.push((SLOT_JOB.to_string(), key.to_string()));
            }
        }
        // The job reaches `yardd` by the socket this config names, whether or
        // not the role's runner was started with one.
        if let Some(config) = self.policy.config_file().filter(|_| self.remote.is_none()) {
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
        let call = match &self.remote {
            Some(remote) => Message::RoleLaunch {
                id: 0,
                key: key.to_string(),
                role: remote.route.role.clone(),
                policy_digest: remote.policy_digest.clone(),
                order: Box::new(order),
                token: None,
            },
            None => Message::Launch {
                id: 0,
                key: key.to_string(),
                order: Box::new(order),
                token: None,
            },
        };
        match self.ask(call)? {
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

impl JobRunner for RoleJobRunner<'_> {
    fn scrub_handoff(&self, key: &str, form: &str) -> Result<String, PortError> {
        match self.value(Message::ScrubHandoff {
            id: 0,
            key: key.into(),
            form: crate::worker::protocol::HandoffForm(form.into()),
        })? {
            Value::String(clean) => Ok(clean),
            _ => Err(failed(
                "the job's supervisor cannot scrub its handoff".into(),
            )),
        }
    }
    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        self.policy.pick(spec)
    }

    fn ready(&self, key: &str) -> Result<(), PortError> {
        if self.remote.is_some() {
            return self.find(key).map(drop);
        }
        self.value(Message::Jobs { id: 0 }).map(drop)
    }

    fn open_relay(&self, key: &str) -> Result<(), PortError> {
        let Some(remote) = &self.remote else {
            return Ok(());
        };
        if remote.route.key != key {
            return Err(failed("the relay's route is another job's".to_string()));
        }
        let answer = self.connection(remote)?.call(|id| Message::OpenRoleRelay {
            id,
            route: Box::new(remote.route.clone()),
        })?;
        match answer {
            Message::Reply { ok, .. } if ok["url"].is_string() => Ok(()),
            other => Err(failed(format!(
                "{}: unexpected reply: {other:?}",
                self.name()
            ))),
        }
    }

    fn target_tool(
        &self,
        key: &str,
        harness: &str,
        program: &str,
    ) -> Result<Option<TargetTool>, PortError> {
        // A role on this host is checked as this host's tools are.
        let _ = key;
        let Some(remote) = &self.remote else {
            return Ok(None);
        };
        let report = self.typed(Message::Tool {
            id: 0,
            harness: harness.to_string(),
            program: program.to_string(),
            // Each start checks a Fiber home itself.
            models: Vec::new(),
        })?;
        Ok(Some(TargetTool {
            host: remote.route.host.clone(),
            account: remote.route.account.clone(),
            policy_digest: remote.policy_digest.clone(),
            report,
        }))
    }

    fn target_check(
        &self,
        key: &str,
        harness: &str,
        program: &str,
        version: &str,
        run: &str,
    ) -> Result<TargetCheck, PortError> {
        if self.remote.is_none() {
            return Err(failed(format!("{key} runs on no other machine")));
        }
        self.typed(Message::ToolCheck {
            id: 0,
            harness: harness.to_string(),
            program: program.to_string(),
            version: version.to_string(),
            run: run.to_string(),
        })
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
        if self.remote.is_some() {
            let found: Option<crate::worker::protocol::JobEntry> =
                self.typed(Message::RoleInventory {
                    id: 0,
                    key: key.to_string(),
                })?;
            if found.as_ref().is_some_and(|entry| entry.key != key) {
                return Err(failed("role inventory returned another job key".into()));
            }
            return Ok(found.map(|entry| JobHandle(entry.key)));
        }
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

    fn send_durable(
        &self,
        job: &JobHandle,
        delivery: i64,
        text: &str,
    ) -> Result<harness::Sent, PortError> {
        let Some(remote) = &self.remote else {
            return self.send(job, text);
        };
        // The role namespace carries an identified delivery, never a bare
        // message. The worker journals the envelope and posts only its text.
        self.send(
            job,
            &serde_json::to_string(&(delivery, text)).map_err(|e| failed(e.to_string()))?,
        )
        .map_err(|_| PortError::HostDown {
            host: remote.route.host.clone(),
        })
    }

    /// Written to the session's own socket in the runner's send directory
    /// (worker.md section 7), not to the runner. A session with no socket
    /// ended, unless the runner itself is gone.
    fn send(&self, job: &JobHandle, text: &str) -> Result<harness::Sent, PortError> {
        check_key(&job.0)?;
        if self.remote.is_none() && !self.send_mid_run {
            return Ok(harness::Sent::Ended);
        }
        if self.remote.is_some() {
            let sent: String = self.typed(Message::Send {
                id: 0,
                key: job.0.clone(),
                text: text.to_string(),
            })?;
            return match sent.as_str() {
                "sent" => Ok(harness::Sent::Sent),
                "held" => Ok(harness::Sent::Held),
                "ended" => Ok(harness::Sent::Ended),
                _ => Err(failed("unexpected role delivery acknowledgement".into())),
            };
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

/// The route to another machine of the job a key names; `None` for a job of
/// this one, and an error, never `None`, for one placed elsewhere that has
/// no usable route.
pub(crate) type RemoteOf = Box<dyn Fn(&str) -> Result<Option<RemoteRole>, PortError>>;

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
    /// Asked only for a job with neither a mark nor an order in `home`.
    pub(crate) remote: RemoteOf,
    pub(crate) workers: Option<Arc<Workers>>,
}

enum Place<'a> {
    Home(&'a LiveJobRunner),
    Role(Box<RoleJobRunner<'a>>),
}

impl Place<'_> {
    fn runner(&self) -> &dyn JobRunner {
        match self {
            Place::Home(home) => *home,
            Place::Role(role) => &**role,
        }
    }
}

impl RoleRouter {
    /// Sends the job keyed `key` to `remote`, or no longer elsewhere.
    #[cfg(test)]
    pub(crate) fn route_to(&mut self, key: &str, remote: Option<RemoteRole>) {
        let key = key.to_string();
        let before = std::mem::replace(&mut self.remote, Box::new(|_| Ok(None)));
        self.remote = Box::new(move |asked| match asked == key {
            true => Ok(remote.clone()),
            false => before(asked),
        });
    }

    fn at(&self, key: &str) -> Result<Place<'_>, PortError> {
        check_key(key)?;
        let role = |to: RoleAccount, remote: Option<RemoteRole>| {
            Place::Role(Box::new(RoleJobRunner {
                to,
                policy: &self.home,
                send_mid_run: self.send_mid_run,
                remote,
                workers: self.workers.as_deref(),
            }))
        };
        let dir = self.home.state().join(key);
        if let Some(mark) = read_mark(&dir.join(MARK))? {
            return Ok(role(mark.to, mark.remote));
        }
        if dir.join(ORDER).exists() {
            return Ok(Place::Home(&self.home));
        }
        if let Some(remote) = (self.remote)(key)? {
            return Ok(role(
                RoleAccount {
                    account: remote.route.account.clone(),
                    socket: remote.route.runner.clone().into(),
                },
                Some(remote),
            ));
        }
        if self.accounts.is_empty() {
            return Ok(Place::Home(&self.home));
        }
        let account = (self.role_of)(key)?.and_then(|name| self.accounts.get(&name));
        Ok(account.map_or(Place::Home(&self.home), |to| role(to.clone(), None)))
    }
}

impl JobRunner for RoleRouter {
    fn scrub_handoff(&self, key: &str, form: &str) -> Result<String, PortError> {
        self.at(key)?.runner().scrub_handoff(key, form)
    }
    fn await_stop(&self, ticket: crate::types::TicketId) {
        self.home.await_stop(ticket);
    }

    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        self.home.pick(spec)
    }

    fn ready(&self, key: &str) -> Result<(), PortError> {
        self.at(key)?.runner().ready(key)
    }

    fn open_relay(&self, key: &str) -> Result<(), PortError> {
        self.at(key)?.runner().open_relay(key)
    }

    fn target_tool(
        &self,
        key: &str,
        harness: &str,
        program: &str,
    ) -> Result<Option<TargetTool>, PortError> {
        self.at(key)?.runner().target_tool(key, harness, program)
    }

    fn target_check(
        &self,
        key: &str,
        harness: &str,
        program: &str,
        version: &str,
        run: &str,
    ) -> Result<TargetCheck, PortError> {
        self.at(key)?
            .runner()
            .target_check(key, harness, program, version, run)
    }

    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        self.at(key)?.runner().start(key, spec)
    }

    fn rerun_check(
        &self,
        key: &str,
        spec: &JobSpec,
        first: &super::CheckRerun,
    ) -> Result<JobHandle, PortError> {
        self.at(key)?.runner().rerun_check(key, spec, first)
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
        self.resume_on_route(key, from, spec, prompt)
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

    fn send_durable(
        &self,
        job: &JobHandle,
        delivery: i64,
        text: &str,
    ) -> Result<harness::Sent, PortError> {
        self.at(&job.0)?.runner().send_durable(job, delivery, text)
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
