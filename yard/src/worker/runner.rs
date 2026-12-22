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

use super::protocol::{
    CallError, Ended, EventLines, FILES, Fetched, GitCall, JobDirState, JobEntry, JobFile, JobTools,
};
use super::protocol::{Message, TestCall};
use super::tools::{self, Tools};
use super::{
    WorkerConfig, failed, files_key, job_file, key_kind, key_ticket, read, ticket_lock,
    write_tombstone,
};
use crate::ports::PortError;
use crate::ports::git::Git;
use crate::ports::git::live::LiveGit;
use crate::ports::job_runner::builtin;
use crate::ports::job_runner::live::outputs::safe_output_name;
use crate::ports::job_runner::live::{
    BASE_SUFFIX, BASE_WAIT, LiveConfig, LiveJobRunner, ORDER, Order, OrderTools, RERUN_SUFFIX,
    ReviewOrder, TOOLS_LINK, Tokens, check_key, lock_held,
};
use crate::ports::job_runner::supervise::{self, STOPPED, lease_past};
use crate::ports::job_runner::{
    JobHandle, JobKind, JobOutput, JobResult, JobRunner, JobState, split,
};
use crate::types::TicketId;

mod cargo;
mod edit;
mod remove;
mod update;

/// How long `watch` gives a job dir's supervisor to take its lock.
const LOCK_WAIT: Duration = Duration::from_secs(10);

/// How long a wait on a job whose token file could not be removed sleeps
/// before it tries the removal again.
const TOKEN_RETRY: Duration = Duration::from_secs(1);

/// What a deploy note names as unpinned for a model job on a host whose
/// `worker.toml` has no `[skills]`: no harness has a per-job skills dir.
pub const NO_SKILLS_TABLE: &str = "every harness (worker.toml has no [skills])";

/// What a launch's error starts its reason with when the tools version the
/// job must run with is not on the host: the worker installs it again and
/// retries, or fails naming it.
pub const TOOLS_GONE: &str = "tools version gone: ";

/// How recent a check's `exit` must be for a check with no `base-wait` file
/// to be taken as still waited on when the runner starts.
const UNMARKED_WINDOW: Duration = Duration::from_secs(600);

/// The most a `fetch` reply carries, whatever `max` it was asked for.
const FETCH_MAX: u64 = 4 << 20;

/// One worker connection to the runner.
struct Peer {
    writer: Mutex<UnixStream>,
    fd: RawFd,
    /// Cleared when the reader sees the connection end.
    open: AtomicBool,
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
    /// Calls that reached a ticket lock, and calls that have run under one and
    /// let it go. The gap between them is the calls queued on a lock.
    pub(crate) queued: AtomicU64,
    pub(crate) served: AtomicU64,
    /// Keys a thread of this runner is waiting on to send `ended`.
    watching: Mutex<HashSet<String>>,
    /// The lane tokens of launched checks, in memory only, for their base runs.
    tokens: Tokens,
    output_roots: crate::ports::job_runner::live::OutputRoots,
    /// Set by [`Runner::stop`]: `serve` takes no more connections.
    stopping: AtomicBool,
    /// Whether to take a connection only from another user than the
    /// runner's own: every job runs as the runner's user, so a job that
    /// reached the socket could cancel or remove another lane's work.
    confined: bool,
    /// Admission and completion of calls, including their replies, during a deploy.
    calls: (Mutex<update::Calls>, std::sync::Condvar),
}

pub(crate) enum Answer {
    Started(String),
    Value(serde_json::Value),
}

impl Runner {
    /// A runner for `config`. It reads `state`, `clones`, `worktrees`,
    /// `check_tmp`, `yard`, `lease` and `runner`, and never
    /// `token_file`.
    pub fn new(config: WorkerConfig) -> Runner {
        Runner {
            config,
            peers: Mutex::new(Vec::new()),
            queued: AtomicU64::new(0),
            served: AtomicU64::new(0),
            watching: Mutex::new(HashSet::new()),
            tokens: Tokens::default(),
            output_roots: Default::default(),
            stopping: AtomicBool::new(false),
            confined: false,
            calls: Default::default(),
        }
    }

    /// Take a connection only from a user other than the runner's own
    /// (`yard runner --confined`): the worker's.
    pub fn confined(mut self, confined: bool) -> Runner {
        self.confined = confined;
        self
    }

    /// Stop serving: close every worker connection, remove the socket and
    /// make [`Runner::serve`] return. Jobs already started keep running.
    pub fn stop(&self) {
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
    pub fn bind(&self) -> std::io::Result<UnixListener> {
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
    pub fn serve(self: &Arc<Runner>, listener: UnixListener) -> std::io::Result<()> {
        self.adopt_unmarked_checks();
        self.watch_unfinished();
        for stream in listener.incoming() {
            let stream = stream?;
            if self.stopping.load(Ordering::SeqCst) {
                break;
            }
            if self.confined && !from_another_user(&stream) {
                eprintln!("yard runner: refusing a connection from the runner's own user");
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
        });
        self.lock_peers().push(peer.clone());
        let mut reader = BufReader::new(stream);
        while let Ok(Some(message)) = read(&mut reader) {
            let Some(call) = self.admit_call() else {
                break;
            };
            let arrived = Instant::now();
            let runner = self.clone();
            let peer = peer.clone();
            std::thread::spawn(move || {
                runner.call(&peer, message, arrived);
                drop(call);
            });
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

    fn call(self: Arc<Runner>, peer: &Peer, message: Message, arrived: Instant) {
        let (id, answer) = match message {
            Message::Launch {
                id,
                key,
                order,
                token,
            } => (id, self.launch(peer, &key, &order, token, arrived)),
            Message::Find { id, key } => (id, self.find(&key)),
            Message::ToolsOf { id, key } => (id, self.tools_of(&key)),
            Message::Result { id, key } => (id, self.result(&key)),
            Message::Tokens { id, key } => (id, self.tokens(&key)),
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
                call,
                token,
            } => (id, self.git(peer, ticket, &base_branch, call, token)),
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
            Message::ToolsTree {
                id,
                repo,
                sha,
                github_token,
            } => (id, self.tools_tree(&repo, &sha, github_token)),
            Message::Fail { id, key, note } => (id, self.fail(&key, &note)),
            Message::Retool { id, key, to } => {
                (id, self.retool_if(&key, to.as_deref(), || peer.open()))
            }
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
                // Null when the host cannot say (no guard directory, no
                // process list): yardd then keeps every hold.
                let guards = slots::running_guards(&self.config.worktrees)
                    .inspect_err(|error| eprintln!("yard runner: listing the slot guards: {error}"))
                    .ok();
                serde_json::to_value(guards)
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
        let mut jobs: Vec<JobEntry> = dirs
            .flatten()
            .filter_map(|entry| {
                let key = entry.file_name().to_str()?.to_string();
                if key_ticket(&key).is_none() || !entry.path().is_dir() {
                    return None;
                }
                let dir = entry.path();
                let mut state = dir_state(&dir);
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
        .with_output_roots(self.output_roots.clone())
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
        let saved = match review.wip_ref.as_deref() {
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
            if lease_past(&self.config.lease()) {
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
            let order = self.with_host_env(&order);
            // A runner that is not confined runs as the worker's user, so
            // the worker's `send` comes from the jobs' own uid.
            let config = LiveConfig {
                token,
                own_uid_sends: !self.confined,
                ..self.config.live()
            };
            let config = match &order.check {
                Some(check) => config.with_check(check),
                None => config,
            };
            let mut order = order.clone();
            order.tools = self.pick_tools(key, &order)?;
            let started = LiveJobRunner::new(config)
                .with_tokens(self.tokens.clone())
                .with_output_roots(self.output_roots.clone())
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

    /// The tools a job under `key` runs with, whose version must be on the
    /// host: a job dir that exists keeps the version its link names; a new
    /// resume takes the version of the job it resumes; any other new job the
    /// version `current` names. None when `yardd` has no `[tools]` (the
    /// order's `pin_tools`), when the host keeps no tools or holds no version
    /// yet, or for the resume of an unpinned job. A version that is not on
    /// the host fails with [`TOOLS_GONE`], so the worker installs it again or
    /// the job fails naming it.
    fn pick_tools(&self, key: &str, order: &Order) -> Result<Option<OrderTools>, PortError> {
        let dir = self.config.state.join(key);
        let Some(root) = self.config.tools.as_ref().filter(|_| order.pin_tools) else {
            return Ok(None);
        };
        let tools = Tools::new(root);
        let version = if dir.exists() {
            link_version(&dir)
        } else {
            match order.resume.as_deref() {
                Some(from) => link_version(&self.config.state.join(from)),
                // A host set to pin that has no `current` (it was removed
                // after the worker registered holding one) waits for a
                // deploy: a job started here would run unpinned.
                None => Some(tools.current().map(|at| at.version).ok_or_else(|| {
                    PortError::NoTools {
                        host: self.config.host.clone(),
                    }
                })?),
            }
        };
        if let Some(version) = &version
            && !tools.has(version)
        {
            return Err(failed(format!("launch {key}: {TOOLS_GONE}{version}")));
        }
        Ok(version.map(|version| OrderTools {
            dir: tools.dir(&version),
            skills: self
                .config
                .skills
                .values()
                .filter(|name| !name.is_empty())
                .cloned()
                .collect(),
        }))
    }

    /// The tools the job under `key` runs with, as its link names them.
    pub(crate) fn job_tools(&self, key: &str) -> Option<JobTools> {
        let dir = self.config.state.join(key);
        let version = link_version(&dir)?;
        let mut unpinned: Vec<String> = self
            .config
            .skills
            .iter()
            .filter(|(_, name)| name.is_empty())
            .map(|(harness, _)| harness.clone())
            .collect();
        // The harness the job's order names, when it names one: one the
        // table does not list, or lists with no variable, reads its live
        // skills dir.
        let named = fs::read_to_string(dir.join(ORDER))
            .ok()
            .and_then(|text| serde_json::from_str::<Order>(&text).ok())
            .and_then(|order| order.harness)
            .map(|harness| harness.name);
        if let Some(name) = named
            && !self.config.skills.is_empty()
            && !self.config.skills.contains_key(&name)
            && !unpinned.contains(&name)
        {
            unpinned.push(name);
        }
        // A host with no `[skills]` maps no harness's skills dir, so a model
        // job there reads its harness's live one: said, not left silent. A
        // check has no harness.
        let model_job = fs::read_to_string(dir.join("kind"))
            .is_ok_and(|kind| !kind.trim().is_empty() && kind.trim() != JobKind::Check.to_string());
        if model_job && self.config.skills.is_empty() {
            unpinned.push(NO_SKILLS_TABLE.to_string());
        }
        Some(JobTools { version, unpinned })
    }

    /// The tree of the tools repo `repo` at `sha`, read from this runner's
    /// clone, for a worker that cannot read the clone itself.
    pub(crate) fn tools_tree(
        &self,
        repo: &str,
        sha: &str,
        github_token: Option<crate::ports::job_runner::LaneToken>,
    ) -> Result<Answer, PortError> {
        let parts: Vec<&str> = repo.split('/').collect();
        let named = parts.len() == 2 && parts.iter().all(|p| tools::valid_name(p) && *p != "..");
        if !named || !sha.chars().all(|c| c.is_ascii_hexdigit()) || sha.is_empty() {
            return Err(failed(format!(
                "tools tree: {repo}@{sha} is not a repo and commit"
            )));
        }
        // The one token of the call, for the fetch alone: the runner holds
        // no `yard` token of the worker's.
        let mut git = self.config.host_git(None);
        git.github_token = github_token.map(|token| token.0);
        let tree = tools::tree_of(&git, &self.config.clones, repo, sha).map_err(failed)?;
        serde_json::to_value(tree)
            .map(Answer::Value)
            .map_err(|e| failed(e.to_string()))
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

    /// `tools_of`: the tools the job under `key` runs with, read under the
    /// ticket's lock. A `retool` moves the link under that lock, so this
    /// read comes before a move still queued on it, which then finds its
    /// connection dropped and refuses, or after the move.
    pub(crate) fn tools_of(&self, key: &str) -> Result<Answer, PortError> {
        check_key(key)?;
        let ticket = key_ticket(key).ok_or_else(|| failed(format!("key {key} names no ticket")))?;
        let tools = self.locked(ticket, || self.job_tools(key))?;
        serde_json::to_value(tools)
            .map(Answer::Value)
            .map_err(|e| failed(e.to_string()))
    }

    /// Under the ticket's lock, unless by then the connection that carried
    /// it has dropped, point the job under `key` at the installed version
    /// `to`: its link is replaced in one rename, so the job finds one
    /// version or the other at every moment. Answers `{from, to}`.
    ///
    /// A retool whose connection dropped is one whose `yardd` may already
    /// have read the link with `tools_of` on a new connection and settled
    /// the written move as not made; moving the link after that would leave
    /// the job's record naming a version it does not run.
    pub(crate) fn retool_if(
        &self,
        key: &str,
        to: Option<&str>,
        open: impl FnOnce() -> bool,
    ) -> Result<Answer, PortError> {
        check_key(key)?;
        let ticket = key_ticket(key).ok_or_else(|| failed(format!("key {key} names no ticket")))?;
        let root = self
            .config
            .tools
            .as_ref()
            .ok_or_else(|| failed("this host keeps no tools versions".to_string()))?;
        let tools = Tools::new(root);
        let to = match to {
            Some(to) => to.to_string(),
            None => tools
                .current()
                .map(|at| at.version)
                .ok_or_else(|| failed("this host has no current tools version".to_string()))?,
        };
        if !tools.has(&to) {
            return Err(failed(format!("tools version {to} is not installed")));
        }
        let dir = self.config.state.join(key);
        let from = self.locked(ticket, || {
            if !open() {
                return Err(failed(format!(
                    "retool {key}: the connection that sent it has dropped"
                )));
            }
            let from = link_version(&dir)
                .ok_or_else(|| failed(format!("job {key} is not pinned to a tools version")))?;
            tools::replace_link(&tools.dir(&to), &dir.join(TOOLS_LINK))
                .map_err(|e| failed(format!("retool {key}: {e}")))?;
            Ok::<_, PortError>(from)
        })??;
        Ok(Answer::Value(serde_json::json!({"from": from, "to": to})))
    }

    /// Wait on every job that is running, pending or lost and that no thread of
    /// this process waits on: one that started before this process did. A
    /// pending one may have a supervisor on its way, and `watch` waits for
    /// its lock.
    /// A check launched before the `base-wait` file existed has none, so a
    /// runner upgraded after its shell ended and before its base run's dir
    /// exists would count it ended and let the GC take its version. A failed
    /// check with a link, no base run and an `exit` written within
    /// [`UNMARKED_WINDOW`] is given the file, and so waited on again; the
    /// wait removes it. An older one had its wait end long since.
    pub(crate) fn adopt_unmarked_checks(&self) {
        let Ok(entries) = fs::read_dir(&self.config.state) else {
            return;
        };
        for entry in entries.flatten() {
            let Some(key) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            let dir = entry.path();
            let exit = dir.join("exit");
            let recent = fs::metadata(&exit)
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|at| SystemTime::now().duration_since(at).ok())
                .is_some_and(|age| age < UNMARKED_WINDOW);
            let failed = fs::read_to_string(&exit).is_ok_and(|text| text.trim() != "0");
            if key_ticket(&key).is_some()
                && key_kind(&key) == Some(JobKind::Check)
                && dir.is_dir()
                && recent
                && failed
                && link_version(&dir).is_some()
                && !dir.join(BASE_WAIT).exists()
                && !self
                    .config
                    .state
                    .join(format!("{key}{BASE_SUFFIX}"))
                    .exists()
            {
                let _ = fs::write(dir.join(BASE_WAIT), "");
            }
        }
    }

    fn watch_unfinished(self: &Arc<Runner>) {
        for job in self.jobs() {
            // A lost one is waited on too: the wait writes its `exit` as
            // `lost` and sends `finished`.
            let unfinished = matches!(
                job.state,
                JobDirState::Running | JobDirState::Pending | JobDirState::Lost
            );
            if unfinished && key_kind(&job.key).is_some() {
                self.watch_in_thread(&job.key);
            }
            // A split check's test job is waited on under its check's key,
            // whose own job dir ended with the build.
            if unfinished
                && let Some(check) = job.key.strip_suffix(split::TEST_SUFFIX)
                && key_kind(check) == Some(JobKind::Check)
            {
                self.watch_in_thread(check);
            }
        }
    }

    /// Start a thread that waits on `key`, unless one already does.
    fn watch_in_thread(self: &Arc<Runner>, key: &str) {
        if !self.lock_watching().insert(key.to_string()) {
            return;
        }
        let runner = self.clone();
        let key = key.to_string();
        std::thread::spawn(move || {
            runner.watch(&key);
            runner.lock_watching().remove(&key);
        });
    }

    /// Wait for the job under `key` to end and send `ended` to every worker
    /// connected then. A job dir with no lock yet gets [`LOCK_WAIT`] for its
    /// supervisor to take it.
    fn watch(&self, key: &str) {
        let dir = self.config.state.join(key);
        let until = Instant::now() + LOCK_WAIT;
        while !dir.join("lock").exists() && !dir.join("exit").exists() {
            if Instant::now() >= until {
                eprintln!("yard runner: {key} has no supervisor to wait on");
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let handle = JobHandle(key.to_string());
        // A job whose token file could not be removed has not ended, with or
        // without an `exit`: the wait keeps trying the removal, and `ended`
        // reads `None` meanwhile. It is asked again until it answers, so a
        // removal another consumer made first still sends `ended`.
        let ended = loop {
            let ended = self
                .live(key)
                .wait(&handle)
                .and_then(|_| self.ended(key))
                .transpose();
            match ended {
                None => std::thread::sleep(TOKEN_RETRY),
                Some(Err(error)) if token_held(&dir) => {
                    eprintln!("yard runner: waiting on {key}: {error}; trying again");
                    std::thread::sleep(TOKEN_RETRY);
                }
                Some(ended) => break ended,
            }
        };
        // No `ended` for a failure: yardd asks with `result`, which fails
        // the same way and says why. A check whose shell has ended is the
        // exception: its wait fails only after that, starting its rerun or
        // base run, and a failure there would leave it running in yardd for
        // good (t-1032). It ends failed, its log saying why.
        let ended = match ended {
            Err(error) if self.check_exited(key) => Ok(self.failed_after_exit(key, &error)),
            ended => ended,
        };
        match ended {
            Ok(ended) => {
                let message = Message::Ended {
                    key: key.to_string(),
                    ended,
                };
                let peers = self.lock_peers().clone();
                for peer in peers {
                    peer.send(&message);
                }
            }
            Err(error) => eprintln!("yard runner: waiting on {key}: {error}"),
        }
    }

    /// How the job under `key` ended, or `None` while it runs.
    pub(crate) fn ended(&self, key: &str) -> Result<Option<Ended>, PortError> {
        let runner = self.live(key);
        let handle = JobHandle(key.to_string());
        let Some(state) = runner.wait_for(&handle, Duration::ZERO)? else {
            return Ok(None);
        };
        let result = runner.result(&handle)?;
        let log = Path::new(&result.log)
            .file_name()
            .and_then(|name| name.to_str());
        let log = log
            .filter(|name| FILES.contains(name))
            .ok_or_else(|| failed(format!("job {key}: {} is not a job file", result.log)))?
            .to_string();
        Ok(Some(self.ended_with(key, state, &log, result)))
    }

    /// Whether `key` is a check whose own shell has ended: its `exit` is
    /// written.
    fn check_exited(&self, key: &str) -> bool {
        key_kind(key) == Some(JobKind::Check)
            && self
                .config
                .state
                .join(files_key(&self.config.state, key))
                .join("exit")
                .exists()
    }

    /// The end of a check whose shell ended but whose wait then failed with
    /// `error`, as its rerun or base run could not be started or waited on:
    /// it failed. The error is added to its `stdout`, and its `base-wait`
    /// file goes, so the worker no longer lists it as running. Its result
    /// is what the runner can still read, else an empty one.
    fn failed_after_exit(&self, key: &str, error: &PortError) -> Ended {
        eprintln!("yard runner: waiting on {key} after it ended: {error}; it failed");
        let dir = self.config.state.join(key);
        let stdout = self
            .config
            .state
            .join(files_key(&self.config.state, key))
            .join("stdout");
        // Once: asked again by `result`, the line is not added twice.
        let noted = self.config.state.join(files_key(&self.config.state, key));
        let noted = noted.join("wait-failed");
        if fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&noted)
            .is_ok()
            && let Ok(mut log) = fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(&stdout)
        {
            let _ = writeln!(
                log,
                "\nyard: the check ended, but waiting on it after failed: {error}"
            );
        }
        let _ = fs::remove_file(dir.join(BASE_WAIT));
        let result = self
            .live(key)
            .result(&JobHandle(key.to_string()))
            .unwrap_or_else(|_| JobResult {
                log: stdout.display().to_string(),
                tokens: None,
                usage: Default::default(),
                output: JobOutput::None,
                errors: None,
                cut: false,
            });
        self.ended_with(key, JobState::Failed, "stdout", result)
    }

    /// The `ended` of `key` in `state`, with `log` and `result`, and its
    /// `exit` and files as its dir holds them.
    fn ended_with(&self, key: &str, state: JobState, log: &str, result: JobResult) -> Ended {
        let exit = files_key(&self.config.state, key);
        let exit =
            fs::read_to_string(self.config.state.join(exit).join("exit")).unwrap_or_default();
        let files = FILES
            .iter()
            .filter_map(|name| {
                let path = job_file(&self.config.state, key, name)?;
                let meta = fs::metadata(path).ok().filter(|meta| meta.is_file())?;
                Some(JobFile {
                    name: name.to_string(),
                    bytes: meta.len(),
                })
            })
            .collect();
        Ended {
            state,
            exit: exit.trim().to_string(),
            log: log.to_string(),
            tokens: result.tokens,
            usage: result.usage,
            output: result.output,
            cut: result.cut,
            files,
            manifest: self.output_manifest(key),
        }
    }

    fn output_manifest(
        &self,
        key: &str,
    ) -> Option<crate::ports::job_runner::live::outputs::Manifest> {
        let dir = self.config.state.join(key);
        if !matches!(
            self.output_roots
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&dir),
            Some(Some(_))
        ) {
            return None;
        }
        fs::read(dir.join(crate::ports::job_runner::live::outputs::MANIFEST))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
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

    /// The whole lines of the job's `events.jsonl` from line `from` on: at
    /// least one, and no more once `max` bytes are read. A line still being
    /// written, with no newline yet, is left for the next call.
    pub(crate) fn events(&self, key: &str, from: u64, max: u64) -> Result<Answer, PortError> {
        check_key(key)?;
        let dir = self.config.state.join(key);
        let (lines, eof) = crate::ports::job_runner::builtin::read_whole_events(&dir, from, max)
            .map_err(|error| failed(format!("events {key}: {error}")))?;
        let partial =
            fs::read(dir.join("events.jsonl")).is_ok_and(|b| b.last().is_some_and(|c| *c != b'\n'));
        serde_json::to_value(EventLines {
            lines,
            eof,
            partial,
        })
        .map(Answer::Value)
        .map_err(|e| failed(e.to_string()))
    }

    /// The review runner answers a job it has with `{handle, nonce, head}`,
    /// so `yardd` can write the job's receipt from a `find` that returns its
    /// start early; a lane host's runner with the handle alone.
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

    /// What the job under `key` has reported so far, or null.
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
        }
    }

    /// Wait on `key` again once the thread that waited on it before has
    /// left: a check's build ended its first wait, and the wait that follows
    /// the test job sends `ended` for the whole check.
    fn watch_again(self: &Arc<Runner>, key: &str) {
        let until = Instant::now() + LOCK_WAIT;
        while self.lock_watching().contains(key) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        self.watch_in_thread(key);
    }

    fn tokens(&self, key: &str) -> Result<Answer, PortError> {
        let reported = self
            .live(key)
            .reported_tokens(&JobHandle(key.to_string()))?;
        Ok(Answer::Value(
            reported.map_or(serde_json::Value::Null, Into::into),
        ))
    }

    /// A job that ended, with the nonce and head of its order beside the
    /// fields of [`Ended`] when the review runner holds it: `yardd` writes a
    /// receipt from it for a job that ended while it was down.
    pub(crate) fn result(&self, key: &str) -> Result<Answer, PortError> {
        // A check whose shell ended but whose wait fails answers failed here
        // too, as `watch` sends it: yardd that missed the `ended` (down, or
        // the worker restarted) still gets the outcome (t-1032).
        let ended = match self.ended(key) {
            Err(error) if self.check_exited(key) => Some(self.failed_after_exit(key, &error)),
            other => other?,
        };
        let Some(ended) = ended else {
            return Ok(Answer::Value(serde_json::Value::Null));
        };
        let mut value = serde_json::to_value(ended).map_err(|e| failed(e.to_string()))?;
        if let (Some((nonce, head)), Some(fields)) =
            (self.review_answer(key), value.as_object_mut())
        {
            fields.insert("nonce".to_string(), nonce.into());
            fields.insert("head".to_string(), head.into());
        }
        Ok(Answer::Value(value))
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
    /// [`CLOSED`] once the worker deletes its branch, closing it.
    fn closed(&self, ticket: &str) -> PathBuf {
        self.config.state.join("closed").join(ticket)
    }

    /// Run one `Git` port call under the ticket's lock, unless the
    /// connection that carried it has closed by then, or the ticket has a
    /// tombstone ([`Runner::closed`]) and the call is not one of the cleanup
    /// calls ([`GitCall::cleanup`]). A call that makes the worktree clears
    /// the tombstone of a removal, though not of a close.
    fn git(
        &self,
        peer: &Peer,
        ticket: TicketId,
        base_branch: &str,
        call: GitCall,
        token: Option<String>,
    ) -> Result<Answer, PortError> {
        let git_failed = |message: String| PortError::Failed {
            port: "git",
            message,
        };
        let name = ticket.to_string();
        if let Some(worktree) = call.worktree()
            && worktree.branch != format!("yard/{name}")
        {
            return Err(git_failed(format!(
                "worktree {} is on {}, not {name}'s branch",
                worktree.path.display(),
                worktree.branch
            )));
        }
        let mut git = LiveGit::new(&self.config.clones, &self.config.worktrees);
        git.credential_config = LiveGit::credential_config_from_env();
        git.main = base_branch.to_string();
        git.yard = Some(self.config.yard.clone());
        // The lane's token, never this host's own: a job can plant
        // programs in the worktree that git would run with it.
        git.url = self.config.url.clone();
        git.token = token;
        let value = self.locked(&name, || {
            if !peer.open() {
                return Err(git_failed(format!(
                    "git for {name}: the connection that sent it has dropped"
                )));
            }
            let closed = self.closed(&name);
            // A tombstone that says `removed` records only a removal; any other
            // (`closed`, or the empty file an older worker wrote for both)
            // is treated as a close, the safe reading. A removal's one which a ticket moved or forgotten off
            // the host takes too. A call that makes the worktree is the
            // ticket placed here again: it clears a removal's tombstone, never
            // a close's.
            let tombstone = fs::read(&closed).ok();
            let removed_only = tombstone.as_deref().is_some_and(|t| t == REMOVED);
            match &tombstone {
                Some(_) if call.makes_worktree() && removed_only => {
                    fs::remove_file(&closed).map_err(|e| git_failed(e.to_string()))?;
                }
                Some(_) if !call.cleanup() && !call.scratch() => {
                    return Err(git_failed(format!("git for {name}: {name} is closed")));
                }
                _ => {}
            }
            match call {
                GitCall::RemoveWorktree { .. } if tombstone.is_none() => {
                    write_tombstone(&closed, REMOVED).map_err(|e| git_failed(e.to_string()))?;
                }
                // The worker sends `delete_branch` here before it deletes the
                // branch, the last step of a close.
                GitCall::DeleteBranch { .. } => {
                    write_tombstone(&closed, CLOSED).map_err(|e| git_failed(e.to_string()))?;
                    return Ok(serde_json::Value::Null);
                }
                _ => {}
            }
            let json = |value: Result<serde_json::Value, serde_json::Error>| {
                value.map_err(|e| git_failed(e.to_string()))
            };
            match call {
                GitCall::Worktree { repo } => {
                    json(serde_json::to_value(git.worktree(&repo, ticket)?))
                }
                GitCall::FreshWorktree { repo } => {
                    json(serde_json::to_value(git.fresh_worktree(&repo, ticket)?))
                }
                GitCall::Locate {
                    repo,
                    recorded,
                    branch,
                    given_up,
                    start,
                } => json(serde_json::to_value(git.locate(
                    &repo,
                    ticket,
                    &recorded,
                    branch.as_deref(),
                    &start.unwrap_or(if given_up {
                        crate::ports::git::Start::Branch
                    } else {
                        crate::ports::git::Start::Wip
                    }),
                )?)),
                GitCall::WorktreeOn { repo, branch } => json(serde_json::to_value(
                    git.worktree_on(&repo, ticket, &branch)?,
                )),
                GitCall::Changed { worktree } => {
                    json(serde_json::to_value(git.changed(&worktree)?))
                }
                GitCall::Commit { worktree, message } => {
                    json(serde_json::to_value(git.commit(&worktree, &message)?))
                }
                GitCall::CurrentHead { worktree } => {
                    json(serde_json::to_value(git.current_head(&worktree)?))
                }
                GitCall::MergeMain { worktree } => {
                    json(serde_json::to_value(git.merge_main(&worktree)?))
                }
                GitCall::AbortMerge { worktree } => {
                    json(serde_json::to_value(git.abort_merge(&worktree)?))
                }
                GitCall::TakeMain { worktree, paths } => {
                    json(serde_json::to_value(git.take_main(&worktree, &paths)?))
                }
                GitCall::RenumberMigrations {
                    worktree,
                    migrations,
                    merge,
                } => json(serde_json::to_value(git.renumber_migrations(
                    &worktree,
                    &migrations,
                    &merge,
                )?)),
                GitCall::UndoRenumber { worktree, head } => {
                    json(serde_json::to_value(git.undo_renumber(&worktree, &head)?))
                }
                GitCall::Reset { worktree, to } => {
                    json(serde_json::to_value(git.reset(&worktree, &to)?))
                }
                GitCall::ResetKeep { worktree, to } => {
                    json(serde_json::to_value(git.reset_keep(&worktree, &to)?))
                }
                GitCall::StrayPaths { worktree } => {
                    json(serde_json::to_value(git.stray_paths(&worktree)?))
                }
                GitCall::DiscardStrays { worktree, to } => {
                    json(serde_json::to_value(git.discard_strays(&worktree, &to)?))
                }
                GitCall::MoveBranch { worktree, from, to } => json(serde_json::to_value(
                    git.move_branch(&worktree, &from, &to)?,
                )),
                GitCall::Tree { worktree, commit } => {
                    json(serde_json::to_value(git.tree(&worktree, &commit)?))
                }
                GitCall::MergeBase { worktree, commit } => {
                    json(serde_json::to_value(git.merge_base(&worktree, &commit)?))
                }
                GitCall::Parents { worktree, commit } => {
                    json(serde_json::to_value(git.parents(&worktree, &commit)?))
                }
                GitCall::ConflictMarkers { worktree, paths } => json(serde_json::to_value(
                    git.conflict_markers(&worktree, &paths)?,
                )),
                GitCall::IsMainMerge {
                    worktree,
                    commit,
                    onto,
                } => json(serde_json::to_value(
                    git.is_main_merge(&worktree, &commit, &onto)?,
                )),
                GitCall::ReproducesMerge { worktree, commit } => json(serde_json::to_value(
                    git.reproduces_merge(&worktree, &commit)?,
                )),
                GitCall::MergeTree {
                    worktree,
                    ours,
                    theirs,
                } => json(serde_json::to_value(
                    git.merge_tree(&worktree, &ours, &theirs)?,
                )),
                GitCall::Resolution { worktree, commit } => {
                    json(serde_json::to_value(git.resolution(&worktree, &commit)?))
                }
                GitCall::FollowUp {
                    worktree,
                    merge,
                    head,
                } => json(serde_json::to_value(
                    git.follow_up(&worktree, &merge, &head)?,
                )),
                GitCall::ChangedPaths { worktree } => {
                    json(serde_json::to_value(git.changed_paths(&worktree)?))
                }
                GitCall::AlreadyOnMain { worktree } => {
                    json(serde_json::to_value(git.already_on_main(&worktree)?))
                }
                GitCall::DifferFrom { worktree, commit } => {
                    json(serde_json::to_value(git.differ_from(&worktree, &commit)?))
                }
                GitCall::PushedPaths { worktree, source } => {
                    json(serde_json::to_value(git.pushed_paths(&worktree, &source)?))
                }
                GitCall::Workflows { worktree } => {
                    json(serde_json::to_value(git.workflows(&worktree)?))
                }
                GitCall::WorkflowFiles { worktree } => {
                    json(serde_json::to_value(git.workflow_files(&worktree)?))
                }
                GitCall::DiffStat { worktree } => {
                    json(serde_json::to_value(git.diff_stat(&worktree)?))
                }
                GitCall::BranchLines { worktree } => {
                    json(serde_json::to_value(git.branch_lines(&worktree)?))
                }
                GitCall::MovedLines { worktree } => {
                    json(serde_json::to_value(git.moved_lines(&worktree)?))
                }
                GitCall::LinesBetween { worktree, from, to } => json(serde_json::to_value(
                    git.lines_between(&worktree, &from, &to)?,
                )),
                GitCall::Uncommitted { worktree } => {
                    json(serde_json::to_value(git.uncommitted(&worktree)?))
                }
                GitCall::WorktreeDiff { worktree } => {
                    json(serde_json::to_value(git.worktree_diff(&worktree)?))
                }
                GitCall::OnMain { worktree, paths } => {
                    json(serde_json::to_value(git.on_main(&worktree, &paths)?))
                }
                GitCall::HasLine {
                    worktree,
                    commit,
                    path,
                    line,
                } => json(serde_json::to_value(
                    git.has_line(&worktree, &commit, &path, &line)?,
                )),
                GitCall::MainHolds {
                    worktree,
                    path,
                    quotes,
                } => json(serde_json::to_value(
                    git.main_holds(&worktree, &path, &quotes)?,
                )),
                GitCall::BaseHolds {
                    worktree,
                    commit,
                    path,
                    lines,
                    quotes,
                } => json(serde_json::to_value(
                    git.base_holds(&worktree, &commit, &path, &lines, &quotes)?,
                )),
                GitCall::MainDir { worktree, dir } => {
                    json(serde_json::to_value(git.main_dir(&worktree, &dir)?))
                }
                GitCall::DirAt {
                    worktree,
                    commit,
                    dir,
                } => json(serde_json::to_value(git.dir_at(&worktree, &commit, &dir)?)),
                GitCall::AheadOfMain { worktree } => {
                    json(serde_json::to_value(git.ahead_of_main(&worktree)?))
                }
                GitCall::IsAncestor {
                    worktree,
                    ancestor,
                    descendant,
                } => json(serde_json::to_value(git.is_ancestor(
                    &worktree,
                    &ancestor,
                    &descendant,
                )?)),
                GitCall::RemoveWorktree { repo } => {
                    // A sweep sends one call a worktree: its removals share
                    // one listing of Fiber's hub (t-1121).
                    let removed = harness::fiber::forget::reuse_listing_within(
                        std::time::Duration::from_secs(5),
                        || git.remove_worktree(&repo, ticket),
                    );
                    json(serde_json::to_value(removed?))
                }
                GitCall::RemoveScratchCheckout { repo } => json(serde_json::to_value(
                    git.remove_scratch_checkout(&repo, ticket)?,
                )),
                GitCall::ScratchCheckout { repo, commit } => json(serde_json::to_value(
                    git.scratch_checkout(&repo, ticket, &commit)?,
                )),
                GitCall::ClearBuild { repo, paths } => json(serde_json::to_value(
                    git.clear_build(&repo, ticket, paths.as_deref())?,
                )),
                GitCall::State { repo } => json(serde_json::to_value(git.state(&repo, ticket)?)),
                GitCall::UnusedSave { repo, head } => json(serde_json::to_value(git.unused_save(
                    &repo,
                    ticket,
                    head.as_ref(),
                )?)),
                GitCall::RestoreSaved { worktree } => {
                    json(serde_json::to_value(git.restore_saved(&worktree)?))
                }
                GitCall::Bundle {
                    repo,
                    outgoing,
                    kept: true,
                    ..
                } => json(serde_json::to_value(
                    git.bundle_kept(&repo, ticket, outgoing)?,
                )),
                GitCall::Bundle {
                    repo,
                    outgoing,
                    whole,
                    entire,
                    kept: false,
                } => json(serde_json::to_value(
                    git.bundle_with(&repo, ticket, outgoing, whole, entire)?,
                )),
                GitCall::BundlePart { repo, offset } => {
                    json(serde_json::to_value(git.bundle_part(
                        &repo,
                        ticket,
                        offset,
                        crate::ports::git::live::bundle::BUNDLE_PART_MAX,
                    )?))
                }
                GitCall::ClosedWorkflows { repo } => {
                    json(serde_json::to_value(git.closed_workflows(&repo, ticket)?))
                }
                // Every write to the remote goes from the worker's own
                // repository, never from here, where a lane can write.
                // `delete_branch` only writes the tombstone, above.
                GitCall::Push { .. }
                | GitCall::SaveWip { .. }
                | GitCall::DeleteBranch { .. }
                | GitCall::SaveClosed { .. }
                | GitCall::DeleteClosed { .. } => Err(git_failed(format!(
                    "git for {name}: the runner pushes nothing; the worker pushes \
                     from its own repository"
                ))),
            }
        })??;
        Ok(Answer::Value(value))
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
        lock_held(lock)
    };
    match held {
        true => JobDirState::Running,
        false => JobDirState::Lost,
    }
}

/// Whether the job dir `dir` has an `exit` and still holds a token file.
fn token_held(dir: &Path) -> bool {
    dir.join("exit").exists() && fs::symlink_metadata(dir.join(builtin::TOKEN_FILE)).is_ok()
}

/// The tools version the job dir `dir`'s link names.
pub(crate) fn link_version(dir: &Path) -> Option<String> {
    let target = fs::read_link(dir.join(TOOLS_LINK)).ok()?;
    Some(target.file_name()?.to_str()?.to_string())
}

/// Whether the peer of `stream` is a user other than this process's own.
/// A peer whose user the kernel will not name is not.
fn from_another_user(stream: &UnixStream) -> bool {
    // SAFETY: geteuid cannot fail.
    let own = unsafe { libc::geteuid() };
    peer_uid(stream.as_raw_fd()).is_some_and(|peer| peer != own)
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
/// worker's token nor extend its own lease. Empty when it is confined.
pub fn unconfined(config: &WorkerConfig) -> Vec<String> {
    let mut found = Vec::new();
    if fs::File::open(&config.token_file).is_ok() {
        found.push(format!(
            "it can read the worker's token file {}",
            config.token_file.display()
        ));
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
    /// Watch an atomically replaced daemon binary and drain when its build changes.
    #[arg(long)]
    watch_binary: Option<PathBuf>,
}

/// `yard runner [--config <file>] [--confined]`: load the config, bind the
/// socket and serve until killed. `args` starts with `runner`.
pub fn cli(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<(), super::WorkerError> {
    let args = <Args as clap::Parser>::parse_from(args);
    // SAFETY: geteuid cannot fail. Never probe deploy-writable code as root.
    if args.watch_binary.is_some() && unsafe { libc::geteuid() } == 0 {
        return Err(super::WorkerError::Unconfined(
            "--watch-binary must not run as root".to_string(),
        ));
    }
    let config = WorkerConfig::load(&args.config)?;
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
    if let Some(path) = args.watch_binary {
        runner.watch_binary(path);
    }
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

/// The `git -C dir args` command: `env` added for this command only, every
/// inherited `GIT_` name removed, never a credential prompt, and neither the
/// user's global config nor the system's read. A review job runs as this
/// user and can write `~/.gitconfig` (a `core.hooksPath`, an
/// `init.templateDir`): a later checkout must not read it.
fn git_command(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> std::process::Command {
    let mut command = std::process::Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(std::process::Stdio::null())
        .env("LC_ALL", "C");
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .envs(env.iter().copied());
    command
}

/// Run [`git_command`]. Fails with git's stderr, which never holds `env`.
fn git(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<(), PortError> {
    let mut command = git_command(dir, args, env);
    let shown = args.first().copied().unwrap_or("git");
    let output = command
        .output()
        .map_err(|error| failed(format!("git {shown}: cannot start git: {error}")))?;
    match output.status.success() {
        true => Ok(()),
        false => Err(failed(format!(
            "git {shown} in {}: {}",
            dir.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ))),
    }
}

/// What `git <args>` prints in `dir`.
fn git_out(dir: &Path, args: &[&str]) -> Result<String, PortError> {
    let output = git_command(dir, args, &[])
        .output()
        .map_err(|error| failed(format!("git: cannot start git: {error}")))?;
    match output.status.success() {
        true => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        false => Err(failed("git failed".to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A review job runs as the review runner's user and can write that
    /// user's `~/.gitconfig`; the runner's own git commands must not read it.
    #[test]
    fn the_runners_git_ignores_the_users_global_config() {
        let home = crate::testing::temp_path("gitcfg");
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        fs::write(
            home.join(".gitconfig"),
            "[core]\n\thooksPath = /tmp/evil-hooks\n",
        )
        .unwrap();
        let ask = |mut command: std::process::Command| {
            let output = command.env("HOME", &home).env_remove("XDG_CONFIG_HOME");
            String::from_utf8(output.output().unwrap().stdout).unwrap()
        };
        // The control: plain git, with this HOME, sees the planted setting.
        let mut plain = crate::testing::command("git");
        plain.args(["config", "--get", "core.hooksPath"]);
        plain.env_remove("GIT_CONFIG_GLOBAL");
        assert!(ask(plain).contains("evil-hooks"));
        // The runner's command does not.
        let ours = git_command(&home, &["config", "--get", "core.hooksPath"], &[]);
        assert_eq!(ask(ours), "");
        let _ = fs::remove_dir_all(&home);
    }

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
