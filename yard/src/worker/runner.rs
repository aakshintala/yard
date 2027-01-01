//! `yard runner`: the half of a lane host's worker that touches the lane's
//! disk (worker.md section 7). It listens on a Unix socket, and on the
//! worker's request starts each job and check, runs each git command, and
//! answers with results. It holds no token: on the box it runs as the lane
//! user, so a job it starts cannot read the worker's token or process.
//!
//! It takes the calls the worker takes from yardd (`launch`, `find`,
//! `result`, `fetch`, `cancel`, `git`), plus `jobs`, which lists its job dirs
//! for `register.jobs`, `repos`, which lists its clones for `capacity.repos`,
//! `cargo`, which `yard doctor` sends to learn what a build gets,
//! and it sends `ended` when a job ends, which the
//! worker forwards as `finished`.
//!
//! The fences of worker.md section 5 are checked here, under the ticket's
//! lock, at the moment of start. A call belongs to the socket connection
//! that carried it: the worker opens one per connection to yardd and closes
//! it when that one drops, so a `launch` or `git` call whose yardd
//! connection is gone does nothing.

use std::collections::HashSet;
use std::fs;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use super::protocol::{CallError, Fetched, JobDirState, JobEntry};
use super::protocol::{Message, TestCall};
use super::{WorkerConfig, failed, job_file, key_kind, key_ticket, read, ticket_lock};
use crate::ports::PortError;
use crate::ports::job_runner::builtin;
use crate::ports::job_runner::live::outputs::safe_output_name;
use crate::ports::job_runner::live::{
    BASE_SUFFIX, BASE_WAIT, LiveConfig, LiveJobRunner, ORDER, Order, RERUN_SUFFIX, ReviewOrder,
    Tokens, check_key, lock_held, lock_held_from, lock_starts,
};
use crate::ports::job_runner::supervise::{self, STOPPED, lease_past};
use crate::ports::job_runner::{JobHandle, JobKind, JobRunner};

mod cargo;
mod clones;
mod edit;
mod git;
mod lifecycle;
mod relay;
mod remove;
mod role;
mod tool;
mod tool_check;
mod tools;
mod watch;

use git::{git, git_out};
pub(crate) use role::RoleRunner;
#[cfg(test)]
pub(crate) use role::TargetAccount;
pub(crate) use tool::probe as probe_tool;
pub(crate) use tools::TOOLS_GONE;
pub(crate) use tools::link_version;

/// The folder in a role's home its sessions run in ([`Runner::role_folder`]).
const ROLE_FOLDER: &str = "session";

/// How long `watch` gives a job dir's supervisor to take its lock.
const LOCK_WAIT: Duration = Duration::from_secs(10);

/// How long a wait on a job whose token file could not be removed sleeps
/// before it tries the removal again.
const TOKEN_RETRY: Duration = Duration::from_secs(1);

/// What a deploy note names as unpinned for a model job on a host whose
/// `worker.toml` has no `[skills]`: no harness has a per-job skills dir.
pub(crate) const NO_SKILLS_TABLE: &str = "every harness (worker.toml has no [skills])";

/// The most a `fetch` reply carries, whatever `max` it was asked for.
const FETCH_MAX: u64 = 4 << 20;

/// One worker connection to the runner.
struct Peer {
    writer: Mutex<UnixStream>,
    fd: RawFd,
    /// Cleared when the reader sees the connection end.
    open: AtomicBool,
    relay: relay::Pending,
}

impl Peer {
    fn send(&self, message: &Message) {
        let mut writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = writer.write_all(message.line().as_bytes());
    }

    /// Whether the worker still holds this connection. The reader notes the
    /// end when it reads it; a poll for the peer's hangup catches an end it
    /// has not read yet. A peek would not: bytes the worker sent before it
    /// went are still queued and read as data, not as the end.
    fn open(&self) -> bool {
        if !self.open.load(Ordering::SeqCst) {
            return false;
        }
        let mut poll = libc::pollfd {
            fd: self.fd,
            events: HANGUP_EVENT,
            revents: 0,
        };
        // SAFETY: `fd` is the writer's, which lives as long as `self`; a
        // zero timeout polls once and reads nothing.
        let polled = unsafe { libc::poll(&mut poll, 1, 0) };
        if polled > 0 && poll.revents & (libc::POLLHUP | libc::POLLERR | HANGUP_EVENT) != 0 {
            return false;
        }
        !self.read_side_ended()
    }

    /// macOS poll hides a hangup while bytes are unread; a kqueue read
    /// filter reports the peer's end (`EV_EOF`) whatever is queued.
    #[cfg(target_os = "macos")]
    fn read_side_ended(&self) -> bool {
        // SAFETY: the kqueue is made and closed here; `fd` outlives `self`;
        // the zero timeout makes one non-blocking pass that reads nothing.
        unsafe {
            let kq = libc::kqueue();
            if kq < 0 {
                return false;
            }
            let change = libc::kevent {
                ident: self.fd as libc::uintptr_t,
                filter: libc::EVFILT_READ,
                flags: libc::EV_ADD | libc::EV_ONESHOT,
                fflags: 0,
                data: 0,
                udata: std::ptr::null_mut(),
            };
            let mut out: libc::kevent = std::mem::zeroed();
            let none = libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            let got = libc::kevent(kq, &change, 1, &mut out, 1, &none);
            libc::close(kq);
            got > 0 && out.flags & libc::EV_EOF != 0
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn read_side_ended(&self) -> bool {
        false
    }
}

/// The event that reports the peer's end of a stream socket whether or not
/// bytes it sent are unread. Linux names it; elsewhere a hangup is reported
/// once nothing is queued, which the reader's own read of the end covers.
#[cfg(target_os = "linux")]
const HANGUP_EVENT: libc::c_short = libc::POLLRDHUP;
#[cfg(not(target_os = "linux"))]
const HANGUP_EVENT: libc::c_short = 0;

/// The runner: its config and the worker connections it serves.
pub struct Runner {
    pub(crate) config: WorkerConfig,
    peers: Mutex<Vec<Arc<Peer>>>,
    relays: Mutex<std::collections::HashMap<String, relay::Open>>,
    /// Calls that reached a ticket lock, and calls that have run under one and
    /// let it go. The gap between them is the calls queued on a lock.
    pub(crate) queued: AtomicU64,
    pub(crate) served: AtomicU64,
    /// Keys a thread of this runner is waiting on to send `ended`.
    watching: Mutex<HashSet<String>>,
    /// The lane tokens of launched checks, in memory only, for their base runs.
    tokens: Tokens,
    base_runs: crate::ports::job_runner::live::BaseRuns,
    output_roots: crate::ports::job_runner::live::OutputRoots,
    /// Set by [`Runner::stop`]: `serve` takes no more connections.
    stopping: AtomicBool,
    /// Whether to take a connection only from another user than the
    /// runner's own: every job runs as the runner's user, so a job that
    /// reached the socket could cancel or remove another lane's work.
    confined: bool,
}

pub(crate) enum Answer {
    Started(String),
    Value(serde_json::Value),
}

/// Write everything the host holds in memory to its disk.
#[cfg(not(test))]
fn flush_disk(_state: &Path) {
    // SAFETY: sync takes nothing and cannot fail. On Linux it returns once
    // the disk has everything.
    unsafe { libc::sync() };
}

/// A test's flush leaves a mark in `state`: a real one waits for every write
/// of the machine the tests share.
#[cfg(test)]
fn flush_disk(state: &Path) {
    fs::write(state.join("flushed"), "").unwrap();
}

impl Runner {
    /// A runner for `config`. It reads `state`, `clones`, `worktrees`,
    /// `check_tmp`, `yard`, `lease` and `runner`, and never
    /// `token_file`.
    pub fn new(config: WorkerConfig) -> Runner {
        Runner {
            config,
            peers: Mutex::new(Vec::new()),
            relays: Mutex::new(std::collections::HashMap::new()),
            queued: AtomicU64::new(0),
            served: AtomicU64::new(0),
            watching: Mutex::new(HashSet::new()),
            tokens: Tokens::default(),
            base_runs: Default::default(),
            output_roots: Default::default(),
            stopping: AtomicBool::new(false),
            confined: false,
        }
    }

    /// Take a connection only from a user other than the runner's own
    /// (`yard runner --confined`): the worker's.
    pub(crate) fn confined(mut self, confined: bool) -> Runner {
        self.confined = confined;
        self
    }

    /// Stop serving: close every worker connection, remove the socket and
    /// make [`Runner::serve`] return. Jobs already started keep running.
    #[cfg(test)]
    pub(crate) fn stop(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        for peer in self.lock_peers().iter() {
            let writer = peer.writer.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = writer.shutdown(std::net::Shutdown::Both);
        }
        // A connection wakes the accept that is waiting.
        let _ = UnixStream::connect(&self.config.runner);
        let _ = fs::remove_file(&self.config.runner);
    }

    /// Bind the socket at the config's `runner` path, mode 0660, replacing a
    /// socket a runner before this one left.
    pub(crate) fn bind(&self) -> std::io::Result<UnixListener> {
        let path = &self.config.runner;
        if let Ok(meta) = fs::symlink_metadata(path) {
            use std::os::unix::fs::FileTypeExt;
            if !meta.file_type().is_socket() {
                return Err(std::io::Error::other(format!(
                    "{} is there and is not a socket",
                    path.display()
                )));
            }
            fs::remove_file(path)?;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let listener = UnixListener::bind(path)?;
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o660))?;
        Ok(listener)
    }

    /// Wait on every job left unfinished by an earlier runner, then serve each
    /// worker connection on its own thread until the listener fails.
    pub(crate) fn serve(self: &Arc<Runner>, listener: UnixListener) -> std::io::Result<()> {
        self.adopt_unmarked_checks();
        self.watch_unfinished();
        self.watch_tool_checks();
        for stream in listener.incoming() {
            let stream = stream?;
            if self.stopping.load(Ordering::SeqCst) {
                break;
            }
            if let Some(who) = role::refusal(self.config.role.as_ref(), self.confined, &stream) {
                eprintln!("yard runner: refusing a connection from {who}");
                continue;
            }
            let runner = self.clone();
            std::thread::spawn(move || runner.serve_peer(stream));
        }
        Ok(())
    }

    /// Answer each call on `stream` on its own thread until it ends.
    fn serve_peer(self: Arc<Runner>, stream: UnixStream) {
        let Ok(writer) = stream.try_clone() else {
            return;
        };
        let peer = Arc::new(Peer {
            fd: writer.as_raw_fd(),
            writer: Mutex::new(writer),
            open: AtomicBool::new(true),
            relay: relay::Pending::default(),
        });
        self.lock_peers().push(peer.clone());
        let mut reader = BufReader::new(stream);
        while let Ok(Some(message)) = read(&mut reader) {
            if let Message::RoleCommandReply { id, response } = message {
                peer.relay.reply(id, response);
                continue;
            }
            let arrived = Instant::now();
            let runner = self.clone();
            let peer = peer.clone();
            std::thread::spawn(move || runner.call(&peer, message, arrived));
        }
        peer.open.store(false, Ordering::SeqCst);
        self.lock_peers().retain(|held| !Arc::ptr_eq(held, &peer));
    }

    /// How many worker connections are open.
    #[cfg(test)]
    pub(crate) fn peer_count(&self) -> usize {
        self.lock_peers().len()
    }

    fn lock_peers(&self) -> MutexGuard<'_, Vec<Arc<Peer>>> {
        self.peers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn lock_watching(&self) -> MutexGuard<'_, HashSet<String>> {
        self.watching.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn call(self: Arc<Runner>, peer: &Arc<Peer>, message: Message, arrived: Instant) {
        let message = match message {
            Message::RoleCall { id, route, call } => {
                if let Err(error) = self.bind_role_call(&route, &call) {
                    peer.send(&Message::Error {
                        id,
                        error: CallError::from_port(&error),
                    });
                    return;
                }
                call.with_id(id)
            }
            message => {
                if crate::worker::protocol::lifecycle::key(&message).is_some_and(|key| {
                    check_key(key).is_ok()
                        && self.config.state.join("role-routes").join(key).exists()
                }) {
                    if let Some(id) = message.id() {
                        peer.send(&Message::Error {
                            id,
                            error: CallError::from_port(&failed(
                                "saved role job requires its lifecycle route".into(),
                            )),
                        });
                    }
                    return;
                }
                message
            }
        };
        if let Some(target) = self
            .config
            .role
            .as_ref()
            .and_then(|role| role.target.as_ref())
            && let Err(reason) = target.call(&message)
        {
            if let Some(id) = message.id() {
                peer.send(&Message::Error {
                    id,
                    error: CallError::from_port(&failed(reason)),
                });
            }
            return;
        }
        let (id, answer) = match message {
            Message::ScrubHandoff { id, key, form } => {
                let result = check_key(&key).and_then(|()| {
                    crate::ports::job_runner::builtin::scrub_handoff(
                        &self.config.state.join(&key),
                        &form.0,
                    )
                    .map(|clean| Answer::Value(serde_json::Value::String(clean)))
                    .map_err(|_| failed("the job's supervisor cannot scrub its handoff".into()))
                });
                (id, result)
            }
            Message::RecoverDenial {
                id,
                session,
                stored,
                rules,
            } => {
                let recovered = (|| {
                    let stored = serde_json::from_value(stored)
                        .map_err(|_| failed("invalid stored call evidence".into()))?;
                    let rules = serde_json::from_value(rules)
                        .map_err(|_| failed("invalid session log rules".into()))?;
                    let home = std::env::var_os("HOME")
                        .ok_or_else(|| failed("the lane home is unavailable".into()))?;
                    let projects = PathBuf::from(home).join(".claude/projects");
                    let secrets = LiveJobRunner::new(self.config.live())
                        .output_secrets_checked()
                        .map_err(|_| {
                            failed("the current secret inventory is unavailable".into())
                        })?;
                    let call = crate::session_log::recover::transcript(
                        &projects, &session, &stored, &rules, secrets,
                    )
                    .map_err(|why| failed(why.into()))?;
                    serde_json::to_value(call)
                        .map(Answer::Value)
                        .map_err(|_| failed("cannot encode recovery".into()))
                })();
                (id, recovered)
            }
            Message::OpenRoleRelay { id, route } => (id, self.open_role_relay(peer, *route)),
            Message::RoleLaunch {
                id,
                key,
                role,
                policy_digest,
                order,
                token,
            } => {
                let order = self
                    .config
                    .role
                    .as_ref()
                    .and_then(|role| role.target.as_ref())
                    .ok_or_else(|| failed("runner has no target role mapping".into()))
                    .and_then(|target| {
                        target
                            .order(&role, &policy_digest, &order, &self.config.state)
                            .map_err(failed)
                    });
                (
                    id,
                    order.and_then(|order| self.launch(peer, &key, &order, token, arrived)),
                )
            }
            Message::Launch {
                id,
                key,
                order,
                token,
            } => (id, self.launch(peer, &key, &order, token, arrived)),
            Message::RoleInventory { id, key } => (id, self.role_inventory(&key)),
            Message::Find { id, key } => (id, self.find(&key)),
            Message::ToolsOf { id, key } => (id, self.tools_of(&key)),
            Message::Result { id, key } => (id, self.result(&key)),
            Message::Tokens { id, key } => (id, self.tokens(&key)),
            Message::Session { id, key, ended } => (id, self.session_facts(&key, ended)),
            Message::HubAnswers { id, key, within_ms } => (id, self.hub_answers(&key, within_ms)),
            Message::StopSession {
                id,
                key,
                session,
                within_ms,
            } => (id, self.stop_session(&key, &session, within_ms)),
            Message::Test { id, key, call } => (id, self.test(&key, call)),
            Message::Fetch {
                id,
                key,
                file,
                output,
                offset,
                max,
            } => (
                id,
                self.fetch(&key, file.as_deref(), output.as_deref(), offset, max),
            ),
            Message::Cancel { id, key, kind } => (id, self.cancel(&key, kind)),
            Message::Git {
                id,
                ticket,
                base_branch,
                reopens,
                call,
                token,
            } => (
                id,
                self.git(peer, ticket, &base_branch, reopens, call, token),
            ),
            Message::JobGit {
                id,
                job,
                base_branch,
                call,
                token,
            } => (id, self.job_git(peer, job, &base_branch, call, token)),
            Message::Cache { id, call } => (id, self.cache(call)),
            Message::Jobs { id } => (
                id,
                serde_json::to_value(self.jobs())
                    .map(Answer::Value)
                    .map_err(|e| failed(e.to_string())),
            ),
            Message::Repos { id } => (
                id,
                serde_json::to_value(super::repos(&self.config.clones))
                    .map(Answer::Value)
                    .map_err(|e| failed(e.to_string())),
            ),
            Message::Cargo { id, repos } => (id, self.cargo(&repos)),
            Message::ToolCheck {
                id,
                harness,
                program,
                version,
                run,
            } => (
                id,
                self.tool_check(&tool_check::Ask {
                    harness,
                    program,
                    version,
                    run,
                }),
            ),
            Message::Tool {
                id,
                harness,
                program,
                models,
            } => {
                // One that cannot be read shows as a tool not signed in.
                let sign_in = self.sign_in().ok().flatten();
                let report = tool::probe(
                    &harness,
                    &program,
                    &self.config.path,
                    &models,
                    sign_in.as_ref(),
                );
                let answer = serde_json::to_value(report)
                    .map(Answer::Value)
                    .map_err(|e| failed(e.to_string()));
                (id, answer)
            }
            Message::Build { id } => (
                id,
                Ok(Answer::Value(serde_json::json!(super::protocol::BUILD))),
            ),
            Message::ToolsTree {
                id,
                repo,
                sha,
                github_token,
            } => (id, self.tools_tree(&repo, &sha, github_token)),
            Message::CloneRepo {
                id,
                repo,
                github_token,
            } => (id, self.clone_repo(&repo, github_token)),
            Message::RemoveClone { id, repo } => (id, self.remove_clone(&repo)),
            Message::Fail { id, key, note } => (id, self.fail(&key, &note)),
            Message::Retool { id, key, to } => {
                (id, self.retool_if(&key, to.as_deref(), || peer.open()))
            }
            Message::LogRefused { id, key, mark } => (id, self.log_refused(&key, mark)),
            Message::Events { id, key, from, max } => (id, self.events(&key, from, max)),
            Message::Remove { id, key } => (id, self.remove(&key)),
            other => {
                eprintln!("yard runner: unexpected message: {other:?}");
                return;
            }
        };
        let reply = match answer {
            Ok(Answer::Started(key)) => {
                let (nonce, head) = self.review_answer(&key).unzip();
                Message::Started {
                    id,
                    tools: self.job_tools(&key),
                    handle: key.clone(),
                    key,
                    nonce,
                    head,
                }
            }
            Ok(Answer::Value(ok)) => Message::Reply { id, ok },
            Err(error) => Message::Error {
                id,
                error: CallError::from_port(&error),
            },
        };
        peer.send(&reply);
    }

    /// A call on the host's repo caches, which the runner's user owns.
    fn cache(&self, call: super::protocol::CacheCall) -> Result<Answer, PortError> {
        use crate::ports::job_runner::slots;
        let value = match call {
            super::protocol::CacheCall::Clear { repo } => {
                let removed = slots::clear_cache(&self.config.worktrees, Path::new(&repo))
                    .map_err(|error| failed(format!("removing {repo}'s cache: {error}")))?;
                serde_json::to_value(removed)
            }
            super::protocol::CacheCall::SlotDirs => {
                serde_json::to_value(slots::slot_dirs(&self.config.worktrees))
            }
            super::protocol::CacheCall::Guards => {
                // A build directory set aside at a deadline goes once its
                // survivors have (D-848-1); yardd asks every heartbeat.
                slots::sweep_set_aside(&self.config.worktrees);
                // A role's account runner lists its own sessions' guards,
                // kept in its state folder (`SLOT_GUARDS`).
                let role = self.config.role.as_ref();
                let root = match role.is_some_and(|role| role.target.is_some()) {
                    true => &self.config.state,
                    false => &self.config.worktrees,
                };
                // Null when the host cannot say (no guard directory, no
                // process list): yardd then keeps every hold.
                let guards = slots::running_guards(root)
                    .inspect_err(|error| eprintln!("yard runner: listing the slot guards: {error}"))
                    .ok();
                serde_json::to_value(guards)
            }
            super::protocol::CacheCall::Sweep { caps, held } => {
                let held =
                    |repo: &str, slot: u32| held.iter().any(|(r, s)| r == repo && *s == slot);
                let removed = slots::sweep_over_cap(&self.config.worktrees, &caps, &held);
                serde_json::to_value(removed)
            }
            super::protocol::CacheCall::Settle => {
                LiveJobRunner::new(self.config.live()).stop_sccache();
                flush_disk(&self.config.state);
                serde_json::to_value(())
            }
            super::protocol::CacheCall::Expire {
                repo,
                slot,
                group,
                job,
                started_ms,
            } => {
                let paths = slots::SlotPaths::new(&self.config.worktrees, Path::new(&repo), slot);
                let held = Some(slots::Held {
                    group,
                    job: job.as_str(),
                    started_ms,
                });
                let left =
                    slots::expire_slot(&paths.cache, slot, held, true, slots::EXPIRE_LOCK_WAIT)
                        .map_err(|error| {
                            failed(format!("expiring {repo}'s slot {slot}: {error}"))
                        })?;
                serde_json::to_value(left)
            }
        };
        value
            .map(Answer::Value)
            .map_err(|error| failed(error.to_string()))
    }

    /// Every job dir under the state root and how it stands.
    pub(crate) fn jobs(&self) -> Vec<JobEntry> {
        let Ok(dirs) = fs::read_dir(&self.config.state) else {
            return Vec::new();
        };
        let watching = self.lock_watching().clone();
        let dirs: Vec<_> = dirs.flatten().collect();
        let locks: Vec<String> = dirs
            .iter()
            .filter_map(|entry| fs::read_to_string(entry.path().join("lock")).ok())
            .collect();
        let starts = lock_starts(locks.iter().map(String::as_str));
        let mut jobs: Vec<JobEntry> = dirs
            .into_iter()
            .filter_map(|entry| {
                let key = entry.file_name().to_str()?.to_string();
                if key_ticket(&key).is_none() || !entry.path().is_dir() {
                    return None;
                }
                let dir = entry.path();
                let mut state = dir_state_with(&dir, SystemTime::now(), |lock| {
                    lock_held_from(lock, &starts)
                });
                // A check that has ended is still the runner's to finish
                // until the wait on it ends: that wait is what starts its
                // base run, which runs through the check's link. Between the
                // check's shell ending and the base run's dir existing,
                // neither entry would keep the version for the GC. The
                // check's `base-wait` file says so on disk, so a runner
                // restarted in that window keeps the version and waits on
                // the check again; a thread waiting on it says so too, for
                // a check launched before that file was written.
                if state == JobDirState::Ended
                    && key_kind(&key) == Some(JobKind::Check)
                    && (dir.join(BASE_WAIT).exists() || watching.contains(&key))
                {
                    state = JobDirState::Running;
                }
                // A check's base run and rerun have no link of their own:
                // each runs through its check's, which ended when the check's
                // shell did, so the version is the check's for as long as
                // either goes on.
                let tools = link_version(&dir).or_else(|| {
                    let parent = key
                        .strip_suffix(BASE_SUFFIX)
                        .or_else(|| key.strip_suffix(RERUN_SUFFIX))?;
                    link_version(&self.config.state.join(parent))
                });
                Some(JobEntry { key, state, tools })
            })
            .collect();
        jobs.sort_by(|a, b| a.key.cmp(&b.key));
        jobs
    }

    /// Persist a refusal without deleting the job or its log.
    fn log_refused(&self, key: &str, mark: bool) -> Result<Answer, PortError> {
        check_key(key)?;
        let path = self.config.state.join(key).join("log-refused");
        if mark {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(mut file) => file
                    .write_all(b"refused\n")
                    .map_err(|e| failed(format!("marking log {key}: {e}")))?,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(failed(format!("marking log {key}: {error}"))),
            }
        }
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_file() => {
                Ok(Answer::Value(serde_json::Value::Bool(true)))
            }
            Ok(_) => Err(failed(format!("refusal mark for {key} is not a file"))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok(Answer::Value(serde_json::Value::Bool(false)))
            }
            Err(error) => Err(failed(format!("reading refusal mark for {key}: {error}"))),
        }
    }

    /// A live job runner for the job under `key`, with the check settings
    /// its order recorded.
    fn live(&self, key: &str) -> LiveJobRunner {
        let order = fs::read_to_string(self.config.state.join(key).join(ORDER)).ok();
        let order: Option<Order> = order.and_then(|text| serde_json::from_str(&text).ok());
        let config = self.config.live();
        LiveJobRunner::new(match order.and_then(|order| order.check) {
            Some(check) => config.with_check(&check),
            None => config,
        })
        .with_tokens(self.tokens.clone())
        .with_base_runs(self.base_runs.clone())
        .with_output_roots(self.output_roots.clone())
        .with_sign_in(self.sign_in().ok().flatten().map(|kept| kept.token))
    }

    /// The Claude sign-in of the target account this runner serves, as its
    /// file says now; `None` for any other runner.
    fn sign_in(&self) -> Result<Option<role::SignIn>, String> {
        let role = self.config.role.as_ref();
        match role.and_then(|role| role.target.as_ref()) {
            Some(target) => role::SignIn::read(&target.home),
            None => Ok(None),
        }
    }

    /// `order` with this host's `check_env` appended after the repo's, so
    /// a small host can lower a build's threads for itself. The job dir
    /// records the result, which later reads of the check see.
    pub(crate) fn with_host_env(&self, order: &Order) -> Order {
        let mut order = order.clone();
        if let Some(check) = &mut order.check {
            for name in &self.config.check_env {
                if !check.check_env.contains(name) {
                    check.check_env.push(name.clone());
                }
            }
        } else if order.kind != JobKind::Activation {
            // A model job's `RUST_TEST_THREADS` is the host's `test_threads`
            // unless a `check_env` entry names it (worker.md section 6c).
            // The worker's entries go after the repo's and the last value
            // wins, so one the repo's list also holds is still appended; a
            // list that already ends with them (this order seen twice) is not.
            let own: Vec<String> = self
                .config
                .check_env
                .iter()
                .filter(|entry| crate::ports::job_runner::live::names(entry, "RUST_TEST_THREADS"))
                .cloned()
                .collect();
            if !order.thread_env.ends_with(&own) {
                order.thread_env.extend(own);
            }
        }
        order
    }

    /// `order` to run in the review runner's own checkout of its head
    /// (identities.md ticket 6): `<worktrees>/<owner>/<name>/<ticket>`, each
    /// directory made mode 0700, so no lane reads it. The head and the base
    /// branch are fetched with the order's fetch token set in that one git
    /// command's environment, then checked out detached in a directory emptied first. Refused by a runner that is not the review
    /// worker's.
    pub fn review_checkout(&self, order: &Order, review: &ReviewOrder) -> Result<Order, PortError> {
        if !self.config.review {
            return Err(failed(
                "a lane host's runner takes no review order".to_string(),
            ));
        }
        let parts: Vec<&str> = review.repo.split('/').collect();
        let named = |part: &&str| {
            !part.is_empty()
                && !part.starts_with('.')
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        };
        if parts.len() != 2 || !parts.iter().all(named) {
            return Err(failed(format!("{:?} is not a repo name", review.repo)));
        }
        let commit = &review.commit.0;
        if commit.len() < 7 || !commit.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(failed(format!("{commit:?} is not a commit")));
        }
        let base = &review.base_branch;
        if base.starts_with('-') || base.contains("..") || base.contains(':') {
            return Err(failed(format!("{base:?} is not a branch")));
        }
        let mut dir = self.config.worktrees.clone();
        let io =
            |path: &Path, error: std::io::Error| failed(format!("{}: {error}", path.display()));
        if let Some(parent) = dir.parent() {
            fs::create_dir_all(parent).map_err(|error| io(parent, error))?;
        }
        for part in parts.iter().copied().chain([order.key_ticket().as_str()]) {
            private_dir(&dir).map_err(|error| io(&dir, error))?;
            dir.push(part);
        }
        // Never reuse a checkout: the last review's job wrote there as this
        // user, and a hook or setting it left in `.git` would run in, or
        // shape, this review's checkout. Start from an empty directory.
        match fs::remove_dir_all(&dir) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(io(&dir, error));
            }
            _ => {}
        }
        private_dir(&dir).map_err(|error| io(&dir, error))?;
        git(&dir, &["init", "--quiet"], &[])?;
        let remote = self
            .config
            .remote
            .as_deref()
            .unwrap_or("https://github.com")
            .trim_end_matches('/');
        let url = format!("{remote}/{}", review.repo);
        let token = review.fetch_token.as_ref().map(|token| &token.0);
        let header = token.map(|token| {
            let basic = STANDARD.encode(format!("x-access-token:{token}"));
            (
                format!("http.{remote}/.extraheader"),
                format!("AUTHORIZATION: basic {basic}"),
            )
        });
        let mut env = Vec::new();
        if let Some((key, value)) = &header {
            env = vec![
                ("GIT_CONFIG_COUNT", "1"),
                ("GIT_CONFIG_KEY_0", key.as_str()),
                ("GIT_CONFIG_VALUE_0", value.as_str()),
            ];
        }
        let base_ref = format!("+refs/heads/{base}:refs/remotes/origin/{base}");
        // A head not pushed yet is on the wip ref, where its job saved it:
        // take it from there only when the ref is at the ordered commit.
        // Otherwise a head already pushed is fetched by its sha, and the
        // review fails when the remote has none; a head not pushed fails
        // below, whatever the remote still holds by its sha (D-859-9).
        let saved = if let Some(bundle) = &review.bundle {
            // The base must be present before a thin bundle can be read.
            git(
                &dir,
                &["fetch", "--quiet", "--no-tags", &url, &base_ref],
                &env,
            )?;
            let bytes = STANDARD
                .decode(bundle)
                .map_err(|error| failed(format!("review bundle: {error}")))?;
            let path = dir.join(".git/yard-review.bundle");
            fs::write(&path, bytes).map_err(|error| io(&path, error))?;
            let source = format!(
                "+refs/yard/bundle/{}:refs/yard/review/head",
                order.key_ticket()
            );
            let path_text = path
                .to_str()
                .ok_or_else(|| failed("review bundle path is not UTF-8".to_string()))?;
            let fetched = git(
                &dir,
                &["fetch", "--quiet", "--no-tags", path_text, &source],
                &[],
            );
            let _ = fs::remove_file(&path);
            fetched?;
            let tip = git_out(&dir, &["rev-parse", "refs/yard/review/head"])?;
            if tip.trim() != commit.as_str() {
                return Err(failed(format!(
                    "review bundle does not hold ordered head {commit}"
                )));
            }
            true
        } else {
            match review.wip_ref.as_deref() {
                Some(wip)
                    if wip.starts_with("refs/yard/wip/")
                        && !wip.contains("..")
                        && !wip.contains(':')
                        && git(
                            &dir,
                            &[
                                "fetch",
                                "--quiet",
                                "--no-tags",
                                &url,
                                &format!("+{wip}:refs/yard/review/head"),
                                &base_ref,
                            ],
                            &env,
                        )
                        .is_ok() =>
                {
                    git_out(&dir, &["rev-parse", "refs/yard/review/head"])
                        .is_ok_and(|tip| tip.trim() == commit.as_str())
                }
                _ => false,
            }
        };
        // A head no push has carried to its branch is only on its wip ref:
        // when the ref did not give it, the sha is not fetched in its place.
        if !saved && !review.published {
            return Err(failed(format!(
                "review of {commit}: its head is unpublished and the wip ref {} does not \
                 hold it",
                review.wip_ref.as_deref().unwrap_or("(none)")
            )));
        }
        if !saved {
            git(
                &dir,
                &["fetch", "--quiet", "--no-tags", &url, commit, &base_ref],
                &env,
            )?;
        }
        git(
            &dir,
            &["checkout", "--quiet", "--detach", "--force", commit],
            &[],
        )?;
        git(&dir, &["clean", "--quiet", "-ffdx"], &[])?;
        Ok(Order {
            worktree: dir,
            token: None,
            ..order.clone()
        })
    }

    /// Hold `ticket`'s lock while `f` runs.
    fn locked<T>(&self, ticket: &str, f: impl FnOnce() -> T) -> Result<T, PortError> {
        let file = ticket_lock(&self.config.state, ticket)?;
        self.queued.fetch_add(1, Ordering::SeqCst);
        file.lock()
            .map_err(|e| failed(format!("locking {ticket}: {e}")))?;
        let out = f();
        let _ = file.unlock();
        self.served.fetch_add(1, Ordering::SeqCst);
        Ok(out)
    }

    /// Start a job under the ticket's lock, unless by then the connection
    /// that carried it has closed, the order's `start_within_secs` since it
    /// `arrived` have passed, the host's lease has ended, the ticket has a
    /// tombstone (closed, or its worktree removed and not made again) or the
    /// key holds a tombstone. Once it runs, a thread waits on it and
    /// sends `ended`.
    fn launch(
        self: &Arc<Runner>,
        peer: &Peer,
        key: &str,
        order: &Order,
        token: Option<String>,
        arrived: Instant,
    ) -> Result<Answer, PortError> {
        self.launch_if(key, order, token, arrived, || peer.open())
    }

    /// [`Runner::launch`], with `open` saying whether the call's connection
    /// is still the worker's.
    pub(crate) fn launch_if(
        self: &Arc<Runner>,
        key: &str,
        order: &Order,
        token: Option<String>,
        arrived: Instant,
        open: impl FnOnce() -> bool,
    ) -> Result<Answer, PortError> {
        let ticket = order.key_ticket();
        if order.edit {
            self.check_edit_cwd(&order.worktree)?;
        }
        if key_ticket(key) != Some(ticket.as_str()) {
            return Err(failed(format!("key {key} is not of {ticket}")));
        }
        if let Some(from) = &order.resume
            && key_ticket(from) != Some(ticket.as_str())
        {
            return Err(failed(format!(
                "launch {key}: cannot resume {from}, of another ticket"
            )));
        }
        let started = self.locked(&ticket, || {
            if !open() {
                return Err(failed(format!(
                    "launch {key}: the connection that sent it has dropped"
                )));
            }
            if let Some(within) = order.start_within_secs
                && arrived.elapsed() > Duration::from_secs(within)
            {
                return Err(failed(format!(
                    "launch {key}: the order was not started within its {within} s"
                )));
            }
            // A role runner has no worker, so no lease.
            if self.config.role.is_none() && lease_past(&self.config.lease()) {
                return Err(failed(format!(
                    "launch {key}: the host's lease with yardd has ended"
                )));
            }
            let lock = fs::read_to_string(self.config.state.join(key).join("lock"));
            if lock.is_ok_and(|lock| lock.trim() == STOPPED) {
                return Err(failed(format!("launch {key}: the key was cancelled")));
            }
            // A removal's tombstone stays under a host check's scratch
            // checkout (t-917): its check job is let past it, though
            // nothing else of the ticket and never a close.
            let tombstone = fs::read(self.closed(&ticket)).ok();
            let scratch_check = order.kind == JobKind::Check
                && order.worktree.file_name().and_then(|name| name.to_str())
                    == Some(format!("{ticket}-check").as_str());
            let past = scratch_check && tombstone.as_deref().is_some_and(|t| t == REMOVED);
            if tombstone.is_some() && !past {
                return Err(failed(format!("launch {key}: {ticket} is closed")));
            }
            // The review worker's launch comes in two (identities.md, the
            // amendment of 2026-12-06): first with no fetch token, which only
            // keeps the order, so the worker can answer `started` with its
            // nonce and head and `yardd` write the receipt; then with the
            // token that receipt grants, which fetches and starts the job.
            let held = match &order.review {
                Some(_) if self.live(key).find(key)?.is_some() => {
                    return Ok(Some(JobHandle(key.to_string())));
                }
                Some(review) if review.fetch_token.is_none() => {
                    self.hold(key, order)?;
                    return Ok(None);
                }
                Some(review) => self.held(key)?.map(|mut held| {
                    if let Some(kept) = held.review.as_mut() {
                        kept.fetch_token = review.fetch_token.clone();
                    }
                    held
                }),
                None => None,
            };
            let order = held.as_ref().unwrap_or(order);
            let order = match &order.review {
                Some(review) => self.review_checkout(order, review)?,
                None => order.clone(),
            };
            let mut order = self.with_host_env(&order);
            // An empty worktree is the role's own folder, which yardd does
            // not enter: a session's, and a plain helper's that named none.
            if order.worktree.as_os_str().is_empty() {
                order.worktree = self.role_folder(key)?;
            }
            let order = order;
            // A runner that is not confined runs as the worker's user, so
            // the worker's `send` comes from the jobs' own uid.
            let mut config = LiveConfig {
                token,
                own_uid_sends: !self.confined && self.config.role.is_none(),
                ..self.config.live()
            };
            // The relay's socket, even while a lost link has it closed: it is
            // opened again at the same path (role-machines.md section 3).
            if self
                .config
                .role
                .as_ref()
                .is_some_and(|role| role.target.is_some())
            {
                config.url = Some(self.relay_url(key));
            }
            let config = match &order.check {
                Some(check) => config.with_check(check),
                None => config,
            };
            let mut order = order.clone();
            order.tools = self.pick_tools(key, &order)?;
            let started = LiveJobRunner::new(config)
                .with_tokens(self.tokens.clone())
                .with_base_runs(self.base_runs.clone())
                .with_output_roots(self.output_roots.clone())
                .with_sign_in(self.sign_in().map_err(failed)?.map(|kept| kept.token))
                .launch(key, &order)?;
            if held.is_some() {
                self.unhold(key)?;
            }
            Ok::<_, PortError>(Some(started))
        })??;
        // A held order has no job yet: nothing to wait on.
        let Some(started) = started else {
            return Ok(Answer::Started(key.to_string()));
        };
        if self.live(key).find(key)?.is_some() {
            self.watch_in_thread(&started.0);
        }
        Ok(Answer::Started(started.0))
    }

    /// Where the review runner keeps the order of a launch whose fetch token
    /// has not come yet: outside the job dirs, so no job is listed for it.
    fn held_path(&self, key: &str) -> PathBuf {
        self.config.state.join("held").join(key)
    }

    /// Keep `order` for `key` until its second launch: the newest order
    /// under a key replaces an older one that never started.
    fn hold(&self, key: &str, order: &Order) -> Result<(), PortError> {
        check_key(key)?;
        let path = self.held_path(key);
        let io = |error: std::io::Error| failed(format!("{}: {error}", path.display()));
        if let Some(parent) = path.parent() {
            private_dir(parent).map_err(io)?;
        }
        let text = serde_json::to_string(order).map_err(|e| failed(format!("an order: {e}")))?;
        supervise::write_atomic(&path, &text).map_err(|e| failed(format!("{key}: {e}")))
    }

    /// The order held for `key`, if any.
    fn held(&self, key: &str) -> Result<Option<Order>, PortError> {
        let path = self.held_path(key);
        match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|e| failed(format!("{}: {e}", path.display()))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(failed(format!("{}: {error}", path.display()))),
        }
    }

    fn unhold(&self, key: &str) -> Result<(), PortError> {
        let path = self.held_path(key);
        match fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(failed(format!("{}: {error}", path.display())))
            }
            _ => Ok(()),
        }
    }

    /// The nonce and head of the order the review runner keeps for `key`:
    /// the started job's own, else the held one's. `None` on a lane host's
    /// runner, or for a key with neither.
    pub(crate) fn review_answer(&self, key: &str) -> Option<(String, String)> {
        if !self.config.review || check_key(key).is_err() {
            return None;
        }
        let recorded = fs::read_to_string(self.config.state.join(key).join(ORDER))
            .ok()
            .and_then(|text| serde_json::from_str::<Order>(&text).ok());
        let order = match recorded {
            Some(order) => order,
            None => self.held(key).ok()??,
        };
        let review = order.review?;
        Some((review.nonce?, review.commit.0))
    }

    /// Under the ticket's lock, end the job under `key` as failed, with
    /// `note` in the log its failure is read from. A job that has ended is
    /// left as it ended, once its token file is gone: a removal that fails
    /// is an error, and the next `fail` tries it again. One that has not
    /// ended is stopped.
    pub(crate) fn fail(&self, key: &str, note: &str) -> Result<Answer, PortError> {
        check_key(key)?;
        let ticket = key_ticket(key).ok_or_else(|| failed(format!("key {key} names no ticket")))?;
        self.locked(ticket, || {
            let dir = self.config.state.join(key);
            if !dir.is_dir() {
                return Ok(());
            }
            if dir.join("exit").exists() {
                return builtin::remove_token(&dir).map_err(|e| {
                    let token = dir.join(builtin::TOKEN_FILE);
                    failed(format!("{key}: removing {}: {e}", token.display()))
                });
            }
            let line = format!("\nyard: {note}\n");
            let model = key_kind(key).is_some_and(|kind| kind != JobKind::Check);
            // A check's log is its stdout. A model job's is its stderr when
            // it failed before its harness ran, and its text with the
            // timeout marker's note after it otherwise: both are written,
            // so the reason is in whichever the failure is read from.
            let log = if model { "stderr" } else { "stdout" };
            supervise::append(&dir.join(log), &line).map_err(|e| failed(format!("{key}: {e}")))?;
            // Before the stop: the stop lets the job's own watcher see its
            // end and send `ended` at once, and the worker keeps the result
            // that carries. The marker makes the job failed whatever its
            // harness did before it was stopped, and puts its note in the
            // text, so it must be there before the end can be read.
            if model {
                supervise::write_atomic(&dir.join(supervise::TIMED_OUT), note)
                    .map_err(|e| failed(format!("{key}: {e}")))?;
            }
            self.live(key).stop(key)?;
            Ok(())
        })??;
        Ok(Answer::Value(serde_json::Value::Null))
    }

    /// Up to `max` bytes of the job file `file` from `offset`.
    fn fetch(
        &self,
        key: &str,
        file: Option<&str>,
        output: Option<&str>,
        offset: u64,
        max: u64,
    ) -> Result<Answer, PortError> {
        check_key(key)?;
        let path = match (file, output) {
            (Some(file), None) => job_file(&self.config.state, key, file)
                .ok_or_else(|| failed(format!("fetch {key}: {file:?} is not a job file")))?,
            (None, Some(name)) => {
                let dir = self.config.state.join(key);
                let manifest = self
                    .output_manifest(key)
                    .ok_or_else(|| failed(format!("fetch {key}: no output manifest")))?;
                if !safe_output_name(name) || !manifest.kept.iter().any(|entry| entry.name == name)
                {
                    return Err(failed(format!("fetch {key}: output {name:?} is not kept")));
                }
                dir.join("out").join(name)
            }
            _ => {
                return Err(failed(
                    "fetch requires exactly one of file or output".to_string(),
                ));
            }
        };
        let io = |e: std::io::Error| failed(format!("fetch {}: {e}", path.display()));
        use std::os::unix::fs::OpenOptionsExt;
        let mut opened = if let Some(output) = output {
            use std::os::fd::FromRawFd;
            let parent_path = path
                .parent()
                .ok_or_else(|| failed("fetch: output has no parent directory".to_string()))?;
            let parent = fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
                .open(parent_path)
                .map_err(io)?;
            let name = std::ffi::CString::new(output).map_err(|e| failed(e.to_string()))?;
            let fd = unsafe {
                libc::openat(
                    parent.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                return Err(io(std::io::Error::last_os_error()));
            }
            unsafe { fs::File::from_raw_fd(fd) }
        } else {
            fs::File::open(&path).map_err(io)?
        };
        if !opened.metadata().map_err(io)?.is_file() {
            return Err(failed("fetch: not a regular file".to_string()));
        }
        let len = opened.metadata().map_err(io)?.len();
        opened.seek(SeekFrom::Start(offset)).map_err(io)?;
        let mut data = Vec::new();
        opened
            .take(max.min(FETCH_MAX))
            .read_to_end(&mut data)
            .map_err(io)?;
        let fetched = Fetched {
            eof: offset + data.len() as u64 >= len,
            data: STANDARD.encode(&data),
        };
        serde_json::to_value(fetched)
            .map(Answer::Value)
            .map_err(|e| failed(e.to_string()))
    }

    /// The review runner answers a job it has with `{handle, nonce, head}`,
    /// so `yardd` can write the job's receipt from a `find` that returns its
    /// start early; a lane host's runner with the handle alone.
    /// The folder a role's sessions run in, `session` beside the job
    /// directories in the role's home, made on first use (roles.md section
    /// 7). Only a role's runner has one.
    fn role_folder(&self, key: &str) -> Result<PathBuf, PortError> {
        if self.config.role.is_none() {
            return Err(failed(format!("launch {key}: the order names no worktree")));
        }
        let folder = self.config.state.with_file_name(ROLE_FOLDER);
        fs::create_dir_all(&folder)
            .map_err(|error| failed(format!("{}: {error}", folder.display())))?;
        Ok(folder)
    }

    fn find(&self, key: &str) -> Result<Answer, PortError> {
        let found = self.live(key).find(key)?;
        let Some(handle) = found else {
            return Ok(Answer::Value(serde_json::Value::Null));
        };
        Ok(Answer::Value(match self.review_answer(key) {
            Some((nonce, head)) => serde_json::json!({
                "handle": handle.0,
                "nonce": nonce,
                "head": head,
            }),
            None => handle.0.into(),
        }))
    }

    /// One call on the test half of the split check `key` (D-874-1). A
    /// start runs under the ticket's lock as a launch does, and then the
    /// check's key is waited on again: its first wait ended with the build,
    /// and the check ends with its test job.
    fn test(self: &Arc<Runner>, key: &str, call: TestCall) -> Result<Answer, PortError> {
        check_key(key)?;
        let ticket = key_ticket(key).ok_or_else(|| failed(format!("key {key} names no ticket")))?;
        let handle = JobHandle(key.to_string());
        let value = |value: serde_json::Value| Ok(Answer::Value(value));
        match call {
            TestCall::Awaits => value(self.live(key).awaits_test(&handle).into()),
            TestCall::SlotOf => value(
                self.live(key)
                    .test_slot_of(&handle)
                    .map_or(serde_json::Value::Null, Into::into),
            ),
            TestCall::Start { slot, threads } => {
                self.locked(ticket, || self.live(key).start_test(&handle, slot, threads))??;
                self.watch_again(key);
                value(serde_json::Value::Null)
            }
            TestCall::NeedsToken => value(self.live(key).needs_token(&handle).into()),
            TestCall::GiveToken { token } => {
                self.locked(ticket, || self.live(key).give_token(&handle, token))??;
                // One whose build awaits its test job is watched from that
                // job's start: a wait now would end with the build again.
                if !self.live(key).awaits_test(&handle) {
                    self.watch_again(key);
                }
                value(serde_json::Value::Null)
            }
        }
    }

    /// Under the ticket's lock: stop the job, or tombstone a key that has
    /// none (and a check's base key), so a later `launch` starts nothing.
    fn cancel(&self, key: &str, kind: JobKind) -> Result<Answer, PortError> {
        let ticket = key_ticket(key).ok_or_else(|| failed(format!("key {key} names no ticket")))?;
        self.locked(ticket, || {
            // A held review order never starts once its key is stopped.
            self.unhold(key)?;
            self.live(key).tombstone(key, kind)
        })??;
        Ok(Answer::Value(serde_json::Value::Null))
    }

    /// The tombstone for `ticket`: [`REMOVED`] once its worktree is removed, and
    /// [`CLOSED`] (optionally followed by the reopen count) once the worker
    /// deletes its branch. A later reopening can clear a close at claim.
    fn closed(&self, ticket: &str) -> PathBuf {
        self.config.state.join("closed").join(ticket)
    }
}

/// What the tombstone of a closed ticket holds ([`Runner::closed`]).
const CLOSED: &[u8] = b"closed\n";

/// What the tombstone of a removed worktree holds; a ticket placed here
/// again clears it. An empty file, from an older worker, is read as a close.
const REMOVED: &[u8] = b"removed\n";

/// How long an empty `lock` reads as a supervisor on its way to writing its
/// pid, by the file's modification time; after that it is `lost`.
pub(crate) const EMPTY_LOCK_GRACE: Duration = Duration::from_secs(60);

/// How the job dir `dir` stands. A dir with a `lock` and no `exit` is
/// `running` while its supervisor holds the lock, and `lost` once it does
/// not: the supervisor died with no `exit` written. A lock a stop took
/// ([`STOPPED`]) names no supervisor and reads `running`: the job is being
/// stopped. An empty lock reads `running` for [`EMPTY_LOCK_GRACE`]. A dir
/// with an `exit` has ended only once its token file is gone: each look
/// tries to remove it, and reads `running` while it cannot.
pub(crate) fn dir_state(dir: &Path) -> JobDirState {
    dir_state_at(dir, SystemTime::now())
}

/// [`dir_state`] as of `now`, which the empty-lock grace is measured to.
pub(crate) fn dir_state_at(dir: &Path, now: SystemTime) -> JobDirState {
    dir_state_with(dir, now, lock_held)
}

pub(super) fn dir_state_with(
    dir: &Path,
    now: SystemTime,
    held_by_supervisor: impl FnOnce(&str) -> bool,
) -> JobDirState {
    if dir.join("exit").exists() {
        return match builtin::remove_token(dir) {
            Ok(()) => JobDirState::Ended,
            Err(_) => JobDirState::Running,
        };
    }
    let path = dir.join("lock");
    let Ok(lock) = fs::read_to_string(&path) else {
        return match path.exists() {
            true => JobDirState::Running,
            false => JobDirState::Pending,
        };
    };
    let lock = lock.trim();
    let held = if lock == STOPPED {
        true
    } else if lock.is_empty() {
        fs::metadata(&path)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|at| now.duration_since(at).ok())
            .is_none_or(|age| age < EMPTY_LOCK_GRACE)
    } else {
        held_by_supervisor(lock)
    };
    match held {
        true => JobDirState::Running,
        // The supervisor can write exit and end after the first check but
        // before its lock is checked. Never report that completed job lost.
        false if dir.join("exit").exists() => match builtin::remove_token(dir) {
            Ok(()) => JobDirState::Ended,
            Err(_) => JobDirState::Running,
        },
        false => JobDirState::Lost,
    }
}

/// Whether the job dir `dir` has an `exit` and still holds a token file.
fn token_held(dir: &Path) -> bool {
    dir.join("exit").exists() && fs::symlink_metadata(dir.join(builtin::TOKEN_FILE)).is_ok()
}

fn peer_uid(fd: RawFd) -> Option<u32> {
    peer_ids(fd).map(|(uid, _)| uid)
}

/// The user and group of the process at the other end of the socket `fd`.
#[cfg(target_os = "linux")]
pub(crate) fn peer_ids(fd: RawFd) -> Option<(u32, u32)> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `cred` and `len` are valid for the call and `len` is its size.
    let got = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    (got == 0).then_some((cred.uid, cred.gid))
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn peer_ids(fd: RawFd) -> Option<(u32, u32)> {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: both out-pointers are valid for the call.
    let got = unsafe { libc::getpeereid(fd, &mut uid, &mut gid) };
    (got == 0).then_some((uid, gid))
}

/// Why a confined runner will not start: what it can reach that only the
/// worker's user may. The token file must be unreadable to it, and the lease
/// file and its directory unwritable, so a lane can neither read the
/// worker's token nor extend its own lease. A role runner has no lease, and
/// reaches neither the store nor a key ([`RoleRunner`]). Empty when it is
/// confined.
pub(crate) fn unconfined(config: &WorkerConfig) -> Vec<String> {
    let mut found = Vec::new();
    if fs::File::open(&config.token_file).is_ok() {
        found.push(format!(
            "it can read the worker's token file {}",
            config.token_file.display()
        ));
    }
    if let Some(role) = &config.role {
        found.extend(role.unconfined());
        return found;
    }
    let lease = config.lease();
    let writable = |path: &Path| {
        let Ok(text) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else {
            return false;
        };
        // SAFETY: `text` is a valid C string for the call's duration.
        unsafe { libc::access(text.as_ptr(), libc::W_OK) == 0 }
    };
    // The lease, and the nearest directory above it that exists: where the
    // lease or its parent does not exist yet, a lane that can write that
    // directory can make them, with a lease of its own choosing.
    let existing_dir = lease.ancestors().skip(1).find(|dir| dir.exists());
    for path in [Some(lease.as_path()), existing_dir].into_iter().flatten() {
        if path.exists() && writable(path) {
            found.push(format!(
                "it can write {}, where the worker keeps the lease",
                path.display()
            ));
        }
    }
    found
}

#[derive(Debug, clap::Parser)]
#[command(
    name = "yard runner",
    bin_name = "yard runner",
    about = "Start the jobs, checks and git commands this host's worker asks for"
)]
struct Args {
    /// The worker config file, which the runner shares with the worker.
    #[arg(long, env = "YARD_WORKER_CONFIG")]
    config: PathBuf,
    /// Refuse to start where the runner can read the worker's token file or
    /// write its lease: the lane user's unit sets it.
    #[arg(long)]
    confined: bool,
}

/// `yard runner [--config <file>] [--confined]`: load the config, bind the
/// socket and serve until killed. `args` starts with `runner`.
pub fn cli(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<(), super::WorkerError> {
    let args = <Args as clap::Parser>::parse_from(args);
    let config = WorkerConfig::load(&args.config)?;
    if let Some(target) = config.role.as_ref().and_then(|role| role.target.as_ref()) {
        target
            .startup(&config, &args.config)
            .map_err(super::WorkerError::Unconfined)?;
    }
    if config.role.is_some() && !args.confined {
        return Err(super::WorkerError::Unconfined(
            "a role's runner starts only with --confined".to_string(),
        ));
    }
    if args.confined {
        let found = unconfined(&config);
        if !found.is_empty() {
            return Err(super::WorkerError::Unconfined(found.join("; ")));
        }
    }
    // A harness that runs a per-user service needs the user's runtime dir,
    // which a system unit does not set (worker.md section 7). Set before
    // any thread starts.
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let dir = PathBuf::from(format!("/run/user/{uid}"));
        if dir.is_dir() {
            // SAFETY: no other thread runs yet.
            unsafe { std::env::set_var("XDG_RUNTIME_DIR", dir) };
        }
    }
    let runner = Arc::new(Runner::new(config).confined(args.confined));
    let listener = runner.bind().map_err(|source| super::WorkerError::Runner {
        path: runner.config.runner.clone(),
        source,
    })?;
    runner
        .serve(listener)
        .map_err(|source| super::WorkerError::Runner {
            path: runner.config.runner.clone(),
            source,
        })
}

/// Make `dir` if it is missing, mode 0700, and set it to 0700 if it is
/// there: only the review runner's user reads a review checkout.
fn private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A worker that sent bytes and then went has its connection read as
    /// ended even while the bytes are unread: a peek would return them.
    #[test]
    fn a_connection_with_unread_bytes_and_a_gone_peer_is_not_open() {
        use std::io::Write;
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let peer = Peer {
            fd: ours.as_raw_fd(),
            writer: Mutex::new(ours),
            open: AtomicBool::new(true),
            relay: relay::Pending::default(),
        };
        theirs.write_all(b"{\"queued\":1}\n").unwrap();
        assert!(peer.open(), "a live peer reads as open");
        drop(theirs);
        // macOS's kqueue may not see the close the instant `drop` returns:
        // poll for up to 5s; an end that stays hidden still fails.
        let deadline = Instant::now() + Duration::from_secs(5);
        while peer.open() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!peer.open(), "unread bytes hid the peer's end");
    }
}
