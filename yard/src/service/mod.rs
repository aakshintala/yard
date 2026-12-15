//! `yardd`: the one process that writes the database. It serves the CLI on a
//! Unix socket ([`server`]), runs the [`crate::dispatcher`], which launches
//! conductor passes from the ready list, and makes the backups.
//!
//! The service schedules passes and reimplements no step: a pass is
//! [`crate::conductor::Conductor::run`] with two wrappers around its ports,
//! the build cap ([`gate`]) and the merge hold ([`hold`]).

pub mod actor;
pub mod authz;
pub mod console;
pub mod dead_holds;
pub mod deploy_pick;
pub mod gate;
pub mod hold;
pub mod hosts;
mod lines;
pub mod owner;
pub mod quick_check;
pub mod reload;
pub mod roles_d;
pub mod server;
pub mod slot;
pub mod tokens;
pub mod tools;
pub mod workers;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use clap::Parser;
use serde::Serialize;

use crate::cli::{LivePorts, live_ports as direct_ports};
use crate::conductor::{self, Conductor, ConductorError, Report};
use crate::config::{Config, ConfigError};
use crate::dispatcher::{self, Dispatcher, MainRun};
use crate::ports::PortError;
use crate::ports::clock::{Clock, SystemClock};
use crate::ports::git::Git;
use crate::ports::git::live::LiveGit;
use crate::ports::git::remote::RemoteGit;
use crate::ports::github::live::TokenCache;
use crate::ports::github::redact::{Redacting, Redactor};
use crate::ports::github::{BaseCi, Check, GitHub};
use crate::ports::job_runner::live::LiveJobRunner;
use crate::ports::job_runner::remote::{LaneToken, RemoteJobRunner, ReviewRouter, Workers};
use crate::ports::job_runner::{
    JobHandle, JobKind, JobResult, JobRunner, JobSpec, JobState, Pick, Usage,
};
use crate::store::{EventRow, NOT_STARTED, Store, StoreError, UnfinishedJob};
use crate::types::TicketId;
use crate::worker::protocol::{JobDirState, JobEntry};
use std::rc::Rc;

use gate::{BuildSlots, Gated, Starts};
use hold::HoldMerges;
use tokens::LaneTokens;

/// The name passes on `host` hold their claims under. `yard run` uses the
/// same one, so a pass run by hand and one `yardd` runs share the claim and
/// the host's pass lock.
pub fn holder(host: &str) -> String {
    format!("run@{host}")
}

/// What the dispatcher, the server and the passes share in memory.
pub struct Shared {
    state: Mutex<State>,
    /// Held across one admission's store reads, so admissions do not race
    /// each other while `state` stays free for everyone else.
    admission: Mutex<()>,
    /// The fence between each ticket's job starts and the owner's Stop.
    pub starts: Starts,
    /// One `BuildSlots` per host, made on first use with the cap
    /// [`Shared::new`] was given; the dispatcher sets each host's cap.
    slots: Mutex<HashMap<String, Arc<BuildSlots>>>,
    /// Where the hosts' slot holds are kept for a restart, once set.
    holds: Mutex<Option<Arc<dyn gate::HoldLedger>>>,
    first_cap: u32,
    /// Held while a host's caps are read and set on its slots.
    caps: Mutex<()>,
    /// Held while a clear deletes build output and credits its bytes, and
    /// while the in-process hosts' disks are read: a reading taken after the
    /// deletion must not be credited again, and a second host's low-disk
    /// check sees the first one's credit.
    pub disk: Mutex<()>,
    /// The workers' connections, by host.
    pub workers: Arc<Workers>,
    /// The hosts' slot directories as last read, for `yard status`.
    pub sizes: slot::SlotSizes,
    /// `yard wait` requests being answered now.
    pub waits: AtomicUsize,
    /// The GitHub tokens, kept across passes and main reads, and the values
    /// `yard gh-token` hands out, so redaction sees them.
    pub tokens: TokenCache,
    /// Whether the dispatcher reads the disks and memory of each host that
    /// runs in this process. Set by `yardd`; tests set readings themselves.
    read_local_gauges: std::sync::atomic::AtomicBool,
    /// What the console tells the notification sender: which device's
    /// console is in view, and the tests asked for.
    pub push: Arc<crate::push::Hub>,
}

/// The longest reason a pause may carry, in bytes.
pub const PAUSE_REASON_MAX: usize = 200;

/// The one plain line a pause is recorded under on the board and in the
/// activity: "Paused launching: <reason>".
pub fn pause_line(reason: Option<&str>) -> String {
    match reason {
        Some(reason) => format!("Paused launching: {reason}"),
        None => "Paused launching".to_string(),
    }
}

/// A pause's reason as it is held: `None` for none or a blank one; refused
/// when it is more than one line or over [`PAUSE_REASON_MAX`] bytes.
pub fn pause_reason(reason: Option<&str>) -> Result<Option<String>, String> {
    let Some(reason) = reason.map(str::trim).filter(|reason| !reason.is_empty()) else {
        return Ok(None);
    };
    if reason.contains(['\n', '\r']) {
        return Err("a pause's reason is one line".into());
    }
    if reason.len() > PAUSE_REASON_MAX {
        return Err(format!(
            "a pause's reason is at most {PAUSE_REASON_MAX} bytes; this one is {}",
            reason.len()
        ));
    }
    Ok(Some(reason.to_string()))
}

/// The service's state. Only the pause is stored, so a restart keeps it
/// (`docs/design/settings.md`); a restart rereads main's CI.
#[derive(Debug, Clone, Default, Serialize)]
pub struct State {
    /// Launching is paused: no pass starts until it is resumed.
    pub paused: bool,
    /// Why, when the pause was given a reason: one line, at most
    /// [`PAUSE_REASON_MAX`] bytes. Cleared by a resume.
    pub pause_reason: Option<String>,
    /// Who paused, while paused: `owner` for the console's button, else
    /// the actor the socket resolved (`admin` with none given). Cleared by a
    /// resume.
    pub paused_by: Option<String>,
    /// When launching was paused, while paused: a second pause keeps it.
    /// Cleared by a resume.
    #[serde(skip)]
    pub paused_since: Option<crate::types::Timestamp>,
    /// Repos whose main is red: nothing new launches there and merges wait.
    pub red: BTreeSet<String>,
    /// What the release run of each repo with a `release_hold` reads
    /// (order.md, Amendment 2026-12-09): rebuilt from GitHub, memory only. A
    /// repo `yardd` has not read yet since it started is `Unread`.
    #[serde(skip)]
    pub release: BTreeMap<String, hold::Release>,
    /// The PRs whose merge waited on each red main, counted when it turns
    /// green. Memory only, and not in the status payload.
    #[serde(skip)]
    pub held: BTreeMap<String, BTreeSet<crate::types::PrNumber>>,
    /// Tickets with a pass running in this process.
    pub running: BTreeSet<TicketId>,
    /// When a ticket whose last pass ended in a wait or an error may run
    /// again, on the clock's monotonic reading: a wall clock step neither
    /// delays nor hastens it.
    #[serde(skip)]
    pub not_before: HashMap<TicketId, Duration>,
    /// How many passes in a row over a ticket ended in an error, counted
    /// since the ticket's latest `unparked`, by its event seq.
    #[serde(skip)]
    pub errors: HashMap<TicketId, (i64, u32)>,
    /// Hosts whose jobs run in a worker that has not registered since yardd
    /// started: their unfinished jobs are not yet reserved, so no pass
    /// launches there.
    #[serde(skip)]
    pub awaiting: BTreeSet<String>,
    /// Each host `yardd` alerted on as down past `host_alert_secs`, with
    /// the `down_since` it alerted for, so each time it goes down alerts
    /// once.
    #[serde(skip)]
    pub down_alerted: HashMap<String, i64>,
    /// The refusal each host's open down card was last told of (t-719): a
    /// worker refused after the card opened adds its reason to the card once.
    #[serde(skip)]
    pub down_refused: HashMap<String, String>,
    /// The jobs whose stop failed, by key, with their tickets: each keeps
    /// its build slot and is stopped again on every tick until it stops,
    /// whatever the ticket's state. No pass over the ticket starts meanwhile.
    #[serde(skip)]
    pub unstopped: BTreeMap<String, TicketId>,
    /// Tickets yardd stopped whose stop failed before its jobs could be
    /// listed, so none is in `unstopped` yet: all its jobs are stopped again
    /// on every tick until one stop gets through. No pass over the ticket
    /// starts meanwhile.
    #[serde(skip)]
    pub unlisted: BTreeSet<TicketId>,
    /// The host each running pass runs on. An entry outlives its pass; only
    /// a ticket in `running` is read.
    #[serde(skip)]
    pub on_host: HashMap<TicketId, String>,
    /// Ready tickets whose repo no connected host lists, ready tickets held
    /// for the host they are marked for ("held for host <name>: <why>"),
    /// and tickets placed on a host not in `[hosts]`, as the last tick found
    /// them, with the repo and why.
    #[serde(skip)]
    pub unplaced: std::collections::BTreeMap<TicketId, (String, String)>,
    /// Tickets logged as unplaced in this run of yardd: each is logged once.
    #[serde(skip)]
    pub unplaced_logged: BTreeSet<TicketId>,
    /// The Apps whose key yardd found at startup: `agents`, `reviewer`.
    /// `yard doctor` reads them from the status.
    pub keys: Vec<String>,
    /// Tickets whose `host:<name>:harness` wait ended on a tick, and whose
    /// pass has not started since: their admission checks the lane cap as a
    /// ticket's start does. Memory only.
    #[serde(skip)]
    pub harness_resumed: BTreeSet<TicketId>,
    /// The `NoModel` wait each ticket's last pass ended in, so it is told to
    /// the operator once, not on every pass.
    #[serde(skip)]
    pub no_model: HashMap<TicketId, String>,
}

impl State {
    /// Pause launching for `by`, holding `reason`. `paused_since` is kept
    /// from the first pause while it lasts.
    pub fn pause(&mut self, by: String, reason: Option<String>, now: crate::types::Timestamp) {
        if !self.paused {
            self.paused_since = Some(now);
        }
        self.paused = true;
        self.pause_reason = reason;
        self.paused_by = Some(by);
    }

    /// Whether `repo`'s merges are held by its release run: it is red, or
    /// not read yet since `yardd` started.
    pub fn release_held(&self, repo: &str) -> bool {
        matches!(
            self.release.get(repo),
            Some(hold::Release::Unread | hold::Release::Red(_))
        )
    }

    /// The run that holds `repo`'s merges, while its release run is red.
    pub fn release_red(&self, repo: &str) -> Option<&hold::RedRun> {
        match self.release.get(repo) {
            Some(hold::Release::Red(run)) => Some(run),
            _ => None,
        }
    }

    /// Resume launching, forgetting who paused, why and when.
    pub fn resume(&mut self) {
        self.paused = false;
        self.pause_reason = None;
        self.paused_by = None;
        self.paused_since = None;
    }

    /// When a pause given at `now` is paused since: the first pause's time
    /// while it lasts.
    pub fn pause_since(&self, now: crate::types::Timestamp) -> crate::types::Timestamp {
        self.paused_since.filter(|_| self.paused).unwrap_or(now)
    }

    /// Store a pause for `by`, holding `reason`, in one transaction with
    /// `post` (the action post saying so, `None` for a repeat that changes
    /// nothing), then pause launching: the stored pause is what a restarted
    /// `yardd` starts paused with. A failure leaves both the store and
    /// memory as they were.
    pub fn pause_stored(
        &mut self,
        store: &Store,
        by: String,
        reason: Option<String>,
        now: crate::types::Timestamp,
        post: Option<&str>,
    ) -> Result<(), StoreError> {
        let since = self.pause_since(now);
        store.joined(|| {
            if let Some(line) = post {
                store.action_post(&by, None, line)?;
            }
            store.set_pause(&crate::store::Pause {
                by: by.clone(),
                reason: reason.clone(),
                since,
            })
        })?;
        self.pause(by, reason, since);
        Ok(())
    }

    /// Take up the pause `store` holds, as `yardd` does at start.
    pub fn restore_pause(&mut self, store: &Store) -> Result<(), StoreError> {
        if let Some(pause) = store.pause()? {
            self.pause(pause.by, pause.reason, pause.since);
        }
        Ok(())
    }
}

impl Shared {
    pub fn new(build_cap: u32) -> Shared {
        Shared {
            state: Mutex::new(State::default()),
            admission: Mutex::new(()),
            starts: Starts::default(),
            slots: Mutex::new(HashMap::new()),
            holds: Mutex::new(None),
            first_cap: build_cap,
            caps: Mutex::new(()),
            disk: Mutex::new(()),
            workers: Arc::new(Workers::default()),
            sizes: slot::SlotSizes::default(),
            waits: AtomicUsize::new(0),
            tokens: TokenCache::default(),
            read_local_gauges: std::sync::atomic::AtomicBool::new(false),
            push: Arc::default(),
        }
    }

    /// Have the dispatcher read this process's own disks and memory for each
    /// host that runs in it.
    pub fn read_local_gauges(&self) {
        self.read_local_gauges
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn reads_local_gauges(&self) -> bool {
        self.read_local_gauges
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The state if no one holds it now, for a test that checks the lock is
    /// held across a read.
    #[cfg(test)]
    pub fn try_lock(&self) -> Option<MutexGuard<'_, State>> {
        self.state.try_lock().ok()
    }

    /// The build slots of `host`.
    pub fn slots(&self, host: &str) -> Arc<BuildSlots> {
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        let ledger = self.holds.lock().unwrap_or_else(PoisonError::into_inner);
        slots
            .entry(host.to_string())
            .or_insert_with(|| {
                let made = Arc::new(BuildSlots::new(self.first_cap));
                if let Some(ledger) = ledger.as_ref() {
                    made.keep_in(host, ledger.clone());
                }
                made
            })
            .clone()
    }

    /// Keep every host's slot holds in `ledger` from now on.
    pub fn keep_holds(&self, ledger: Arc<dyn gate::HoldLedger>) {
        let slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        for (host, held) in slots.iter() {
            held.keep_in(host, ledger.clone());
        }
        *self.holds.lock().unwrap_or_else(PoisonError::into_inner) = Some(ledger);
    }

    /// The host a pass over `id` runs on: the one `admit` let it in on, else
    /// `[service] host`.
    pub fn host_of(&self, id: TicketId, config: &Config) -> String {
        let state = self.lock();
        match state.running.contains(&id) {
            true => state.on_host.get(&id).cloned(),
            false => None,
        }
        .unwrap_or_else(|| config.service.host.clone())
    }

    /// The lock [`dispatcher::apply_caps`] holds from reading a host's caps
    /// to setting them.
    pub fn caps_guard(&self) -> MutexGuard<'_, ()> {
        self.caps.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The lock one admission holds from its first check to its insert.
    pub fn admission(&self) -> MutexGuard<'_, ()> {
        self.admission
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// What the service runs passes and reads main through. The live one wires
/// the real adapters from the config; tests use the fakes.
/// The live git and GitHub [`Lanes::move_ports`] gives.
pub type MovePorts = (Box<dyn Git>, Box<dyn crate::ports::github::GitHub>);

pub trait Lanes: Send + Sync {
    /// Run one conductor pass over the ticket on this host, through
    /// [`run_pass`].
    fn pass(&self, ticket: TicketId, shared: &Shared) -> Result<Report, ConductorError>;

    /// CI on the head of the repo's base branch.
    fn main_ci(&self, repo: &str) -> Result<BaseCi, ConductorError>;

    /// Whether the repo allows GitHub's auto-merge, as `yard review
    /// trust-on` reads it (identities.md, the amendment of 2026-12-06). An
    /// implementation that cannot read it answers an error, never "off".
    fn allows_auto_merge(&self, repo: &str) -> Result<bool, ConductorError> {
        Err(ConductorError::Port(PortError::Failed {
            port: "github",
            message: format!("cannot read whether {repo} allows auto-merge here"),
        }))
    }

    /// The failed checks on the head of the repo's base branch, named in
    /// the alert of a red main. None where they cannot be read.
    fn main_failed(&self, _repo: &str) -> Result<Vec<Check>, ConductorError> {
        Ok(Vec::new())
    }

    /// Main's red run for its fix ticket (pipeline.md section 5), unless
    /// `filed` says its head was. None where it cannot be read.
    fn main_run(
        &self,
        _: &str,
        _: &dispatcher::Filed<'_>,
    ) -> Result<Option<MainRun>, ConductorError> {
        Ok(None)
    }

    /// The newest runs of `workflow` on `branch`, for the release hold
    /// (order.md, Amendment 2026-12-09). Lanes with no GitHub cannot read
    /// them.
    fn workflow_runs(
        &self,
        _repo: &str,
        _workflow: &str,
        _branch: &str,
    ) -> Result<Vec<crate::ports::github::WorkflowRun>, ConductorError> {
        Err(ConductorError::Port(PortError::NotImplemented {
            port: "github",
            operation: "workflow_runs",
        }))
    }

    /// The jobs of one attempt of a run, for the release hold.
    fn run_jobs(
        &self,
        _repo: &str,
        _run: crate::ports::github::RunAttempt,
    ) -> Result<Vec<crate::ports::github::RunJob>, ConductorError> {
        Err(ConductorError::Port(PortError::NotImplemented {
            port: "github",
            operation: "run_jobs",
        }))
    }

    /// Sync the repo's issues and tickets (`docs/design/move.md`, section
    /// 5): read the issues changed since the last poll when `poll`, then
    /// write yard's side to GitHub. Lanes with no GitHub sync nothing.
    fn sync_issues(&self, _repo: &str, _poll: bool) -> Result<(), ConductorError> {
        Ok(())
    }

    /// Stop the ticket's unfinished jobs on this host through [`stop_jobs`],
    /// after yardd stopped the ticket, or only those under `keys`. Lanes
    /// that start no job of their own have none to stop.
    fn stop_jobs(
        &self,
        _ticket: TicketId,
        _keys: Option<&[String]>,
        _shared: &Shared,
    ) -> Result<(), ServiceError> {
        Ok(())
    }

    /// Stop the ticket's job started under `key` on this host, through the
    /// runner its passes use, and return once it no longer runs.
    fn stop_job(&self, ticket: TicketId, key: &str) -> Result<(), ConductorError> {
        let _ = ticket;
        Err(ConductorError::Port(PortError::Failed {
            port: "job_runner",
            message: format!("this yardd runs no jobs, so cannot stop {key}"),
        }))
    }

    /// Live git and GitHub for the repo, as `yard export github` and
    /// `yard ticket return` write them (move.md sections 6 and 8): git on
    /// this box's clone, pushing with yard's credentials. Lanes with no
    /// live adapters have none.
    fn move_ports(&self, repo: &str) -> Result<MovePorts, ConductorError> {
        Err(ConductorError::Port(PortError::Failed {
            port: "git",
            message: format!("this yardd has no live adapters to write {repo} with"),
        }))
    }

    /// Whether `host` can run no harness entry of `ticket`'s `kind` job at
    /// `tier` under the ticket's `not-harness` marks now (D-164-1), read the
    /// way a pick reads it. Lanes with no job runner refuse no harness, so
    /// there is no gap; `None` is a read that failed, which no caller takes
    /// for a fit.
    fn harness_gap(
        &self,
        _ticket: TicketId,
        _host: &str,
        _kind: crate::ports::job_runner::JobKind,
        _tier: crate::types::Tier,
    ) -> Option<bool> {
        Some(false)
    }

    /// [`Lanes::pick`] as placement reads it: on `host`'s own job runner,
    /// whatever review routing sends the job elsewhere (models.md M6: fit is
    /// the candidate host's refusals alone).
    fn fit_pick(
        &self,
        ticket: TicketId,
        host: &str,
        kind: crate::ports::job_runner::JobKind,
        tier: crate::types::Tier,
        quota: &crate::ports::job_runner::QuotaView,
    ) -> Option<crate::ports::job_runner::Pick> {
        self.pick(ticket, host, kind, tier, quota)
    }

    /// The pick `host` makes for `ticket`'s `kind` job at `tier` with the
    /// quota readings `quota`, read as the job reads it: the list, the
    /// host's harness refusals, the ticket's `not-harness` marks and quota.
    /// `None` where it cannot be read: lanes with no job runner, or one that
    /// fails.
    fn pick(
        &self,
        _ticket: TicketId,
        _host: &str,
        _kind: crate::ports::job_runner::JobKind,
        _tier: crate::types::Tier,
        _quota: &crate::ports::job_runner::QuotaView,
    ) -> Option<crate::ports::job_runner::Pick> {
        None
    }

    /// Give the running job `job` of `ticket`, or the running activation
    /// `job` when `ticket` is none, the message `text` through the runner
    /// its passes use, and return its supervisor's answer
    /// (`docs/design/harness.md` section 2). Lanes that start no job answer
    /// `ended`.
    fn send(
        &self,
        ticket: Option<TicketId>,
        job: &crate::ports::job_runner::JobHandle,
        text: &str,
    ) -> Result<harness::Sent, PortError> {
        let _ = (ticket, job, text);
        Ok(harness::Sent::Ended)
    }

    /// The job runner activations start on: `[service] host`'s
    /// (`docs/design/roles.md`, section 3). Lanes that start no job have
    /// none.
    fn activation_jobs(&self) -> Result<Box<dyn JobRunner>, PortError> {
        Err(PortError::Failed {
            port: "job_runner",
            message: "this yardd runs no jobs, so starts no activation".to_string(),
        })
    }

    /// The ticket's worktree's head and uncommitted paths on its host, read
    /// before `yard job stop` stops its jobs. `None` when it has none, or
    /// for lanes with no worktrees.
    fn worktree_state(
        &self,
        ticket: TicketId,
    ) -> Result<Option<crate::ports::git::WorktreeState>, ConductorError> {
        let _ = ticket;
        Ok(None)
    }

    /// The paths a push of `source` from the ticket's worktree sends: those
    /// every commit of `source` that main lacks changes. Uncommitted files
    /// are not in it: a push sends commits. An error where they cannot be
    /// read.
    fn pushed_paths(&self, ticket: TicketId, source: &str) -> Result<Vec<String>, ConductorError> {
        let _ = source;
        Err(ConductorError::Port(PortError::Failed {
            port: "git",
            message: format!("this yardd has no git, so cannot read {ticket}'s commits"),
        }))
    }

    /// Delete the ref a close saved the ticket's work to, through the git of
    /// the ticket's host.
    fn delete_closed(&self, ticket: TicketId) -> Result<(), ConductorError> {
        Err(ConductorError::Port(PortError::Failed {
            port: "git",
            message: format!("this yardd has no git, so cannot delete {ticket}'s saved work"),
        }))
    }

    /// Delete the build output at `paths` in the ticket's worktree through
    /// the git of the ticket's host ([`Git::clear_build`]).
    fn clear_build(
        &self,
        ticket: TicketId,
        _paths: Option<&[String]>,
    ) -> Result<Vec<crate::ports::git::ClearedPath>, ConductorError> {
        Err(ConductorError::Port(PortError::Failed {
            port: "git",
            message: format!("this yardd has no git, so cannot clear {ticket}'s build"),
        }))
    }

    /// `yard park bundle`: the commit `outgoing` names in the ticket's
    /// worktree, as a bundle the runner on the ticket's host writes
    /// ([`Git::park_bundle`]). A remote host's comes back over its worker's
    /// connection.
    fn park_bundle(
        &self,
        ticket: TicketId,
        outgoing: crate::ports::git::live::bundle::Outgoing,
    ) -> Result<Option<crate::ports::git::live::bundle::Bundled>, ConductorError> {
        let _ = outgoing;
        Err(ConductorError::Port(PortError::Failed {
            port: "git",
            message: format!("this yardd has no git, so cannot bundle {ticket}'s commit"),
        }))
    }

    /// Whether `path` is a file on `repo`'s base branch, read in this box's
    /// own clone after a fetch (`yard unpark --not-a-gap`).
    fn exists_on_base(&self, repo: &str, path: &str) -> Result<bool, ConductorError> {
        let _ = (repo, path);
        Err(ConductorError::Port(PortError::Failed {
            port: "git",
            message: "this yardd has no git, so cannot read the base branch".to_string(),
        }))
    }

    /// Whether `commit` is on `repo`'s base branch, read in this box's own
    /// clone after a fetch (`yard tools deploy`).
    fn commit_on_base(&self, repo: &str, commit: &str) -> Result<bool, ConductorError> {
        let _ = (repo, commit);
        Err(ConductorError::Port(PortError::Failed {
            port: "git",
            message: "this yardd has no git, so cannot read the base branch".to_string(),
        }))
    }

    /// The head of `branch` of `repo` on GitHub, read with yardd's own
    /// token: `None` when the branch is not there. What releases a
    /// `workflow_edit` park.
    fn branch_head(
        &self,
        repo: &str,
        branch: &str,
    ) -> Result<Option<crate::types::CommitSha>, ConductorError> {
        let _ = (repo, branch);
        Err(ConductorError::Port(PortError::Failed {
            port: "github",
            message: "this yardd reads no remote branch".to_string(),
        }))
    }

    /// `yard adopt`: [`crate::conductor::adopt`] with this host's git and
    /// GitHub for the ticket's repo; `rewritten` permits a head that does
    /// not descend from the last pushed commit.
    fn adopt(
        &self,
        ticket: TicketId,
        by: &str,
        note: &str,
        rewritten: bool,
    ) -> Result<Vec<EventRow>, ConductorError>;
}

/// The ports one pass runs with.
pub struct Ports<'a> {
    pub store: &'a Store,
    pub github: &'a dyn GitHub,
    pub jobs: &'a dyn JobRunner,
    pub git: &'a dyn Git,
}

/// One conductor pass over `ticket` on the service's host, its builds and
/// checks under the build cap and its merge held while main is red.
pub fn run_pass(
    ports: Ports<'_>,
    config: &Config,
    shared: &Shared,
    host: &str,
    ticket: TicketId,
) -> Result<Report, ConductorError> {
    run_pass_on(ports, config, None, shared, host, ticket)
}

/// [`run_pass`], with `live` the config in force: when given, each build
/// admission and each step of the conductor reads it as it stands then, so
/// a reload between two jobs of the pass is seen by the second. `config` is
/// what the pass began with.
pub fn run_pass_on(
    ports: Ports<'_>,
    config: &Config,
    live: Option<&crate::config::Live>,
    shared: &Shared,
    host: &str,
    ticket: TicketId,
) -> Result<Report, ConductorError> {
    let host = &host.to_string();
    let held_by = holder(host);
    let slots = shared.slots(host);
    let review_slots = shared.slots(crate::store::REVIEW_WORKER);
    let apply_caps = || admit_caps(ports.store, live, config, shared, host);
    let store = ports.store;
    let issued = move |word: &str| !matches!(store.token_by_hash(&actor::hash(word)), Ok(None));
    let redactor = Redactor::from_config(config, Box::new(issued));
    let redacted = Redacting {
        github: ports.github,
        redactor: &redactor,
    };
    // Read at the merge from the config in force then, so a reload of
    // `red_main_holds_merges` is seen by a pass already running.
    let red_main_holds = |repo: &str| {
        let now = live.map(crate::config::Live::get);
        now.as_deref()
            .unwrap_or(config)
            .repos
            .get(repo)
            .is_none_or(|settings| settings.red_main_holds_merges)
    };
    let github = HoldMerges {
        github: &redacted,
        shared,
        wait: Duration::from_secs(config.service.wait_secs),
        pass: Some((ports.store, ticket)),
        red_main_holds: &red_main_holds,
    };
    let repo = ports.store.ticket(ticket)?.repo;
    let need = |id: TicketId| {
        let now = live.map(crate::config::Live::get);
        gate::Need::of_ticket(now.as_deref().unwrap_or(config), ports.store, &repo, id)
    };
    let clear_one = |ticket: TicketId, paths: Option<&[String]>| {
        let repo = ports.store.ticket(ticket).map_err(|e| e.to_string())?.repo;
        ports
            .git
            .clear_build(&repo, ticket, paths)
            .map_err(|e| e.to_string())
    };
    let clear = || {
        dispatcher::builds::Clearing {
            store: ports.store,
            config,
            shared,
            clear: &clear_one,
        }
        .low_disk(host);
    };
    let jobs = Gated {
        jobs: ports.jobs,
        slots: &slots,
        review_slots: Some(&review_slots),
        starts: &shared.starts,
        apply_caps: &apply_caps,
        clear: &clear,
        need: &need,
        store: ports.store,
        holder: &held_by,
        lease: config.lease(),
        queue: config.lease() / 2,
        retry: Duration::from_secs(config.service.wait_secs),
        spend_factor: config.limits.spend_factor,
    };
    let of = |config: &Config| conductor_config(config, &repo, host, &held_by);
    let cache: std::cell::RefCell<Option<(Arc<Config>, Rc<conductor::Config>)>> =
        Default::default();
    let fresh = || {
        let Some(live) = live else {
            return Rc::new(of(config));
        };
        let now = live.get();
        let mut cache = cache.borrow_mut();
        match cache.as_ref() {
            Some((seen, held)) if Arc::ptr_eq(seen, &now) => held.clone(),
            _ => {
                let made = Rc::new(of(&now));
                *cache = Some((now, made.clone()));
                made
            }
        }
    };
    let conductor = Conductor {
        store: ports.store,
        github: &github,
        jobs: &jobs,
        git: ports.git,
        config: of(config),
        fresh: live.is_some().then_some(&fresh),
    };
    conductor.run(ticket)
}

/// What each admission of a pass does first: set `host`'s caps from the
/// config in force now (`live`), or from `started` where there is none, so
/// a reload that lowers a ceiling is not undone by a pass that began before
/// it.
fn admit_caps(
    store: &Store,
    live: Option<&crate::config::Live>,
    started: &Config,
    shared: &Shared,
    host: &str,
) -> Result<(), StoreError> {
    let now = live.map(crate::config::Live::get);
    dispatcher::apply_caps(store, now.as_deref().unwrap_or(started), shared, host)?;
    dispatcher::apply_review_job_cap(shared);
    Ok(())
}

/// What the conductor reads of `config` for `repo`'s pass on `host`.
fn conductor_config(config: &Config, repo: &str, host: &str, held_by: &str) -> conductor::Config {
    let settings = config.repos.get(repo);
    let (deep_paths, ci_start, required_checks, environment_hints, docs, merge) = match settings {
        Some(repo) => (
            repo.deep_paths.clone(),
            repo.ci_start(),
            repo.required_checks.clone(),
            repo.environment_hints.clone(),
            repo.docs.clone(),
            repo.merge_measure(),
        ),
        None => (
            Vec::new(),
            crate::config::Repo::default_ci_start(),
            Vec::new(),
            Vec::new(),
            crate::config::Docs::default(),
            crate::config::MergeMeasure::default(),
        ),
    };
    conductor::Config {
        holder: held_by.to_string(),
        host: host.to_string(),
        lease: config.lease(),
        passes: config.jobs.state.join("passes"),
        deep_paths,
        ci_start,
        required_checks,
        main_checks: settings
            .map(|repo| repo.main_checks.clone())
            .unwrap_or_default(),
        waits: config.waits,
        quota: config.quota.clone(),
        models: config.models.clone(),
        environment_hints,
        docs,
        merge,
        receipt_days: settings.map_or(0, |repo| repo.receipt_days),
        pipelines: config.repo_pipelines(repo),
        merge_check: settings.and_then(|repo| repo.merge_check.clone()),
        merge_lock_lease: config.merge_lock_lease(),
        pull_requests: settings
            .map(|repo| repo.pull_requests.clone())
            .unwrap_or_default(),
        check_timeout: settings.map_or_else(
            || config.check_timeout(),
            |repo| config.repo_check_timeout(repo),
        ),
        migrations: settings.and_then(|repo| repo.migrations.clone()),
        pr_template: config.templates.pr(repo).clone(),
        briefs: config.briefs_for(repo),
        title_max: config.tickets.title_max,
        dispatch_stop_after: config.dispatch_stop_after,
        failed_test_pattern: settings.and_then(|repo| repo.failed_test_pattern.clone()),
        second_review: settings.and_then(|repo| repo.second_review_gate()),
        limits: config.limits,
    }
}

/// Hold a build slot for each build or check on `host` that the store shows
/// unfinished and the runner has a job for, before anything new is admitted.
/// yardd does this at start, so a job a killed yardd left running counts
/// against the cap.
///
/// A row the runner has no job for holds no slot. The runner spawns a
/// supervisor before the supervisor takes its lock, and `find` sees only the
/// lock, so yardd may have died in that window and the supervisor may still
/// arrive. Each such row is therefore stopped by key first: `stop` takes the
/// job's lock itself when none exists, so a late supervisor exits without
/// running, and one that won the race is stopped. The row is then ended as not
/// started, unfenced, since yardd holds no claim yet and serves nothing; the
/// conductor's next pass starts a fresh job.
///
/// A row whose ticket is stopped (a park or a spend stop with no release
/// after it) holds no slot either: no pass waits on it, so the slot would
/// never free. It is stopped and ended, as [`stop_jobs`] does.
///
/// A stop that fails does not end startup: it is logged, the job keeps its
/// build slot, and it goes into `unstopped`, so the dispatcher stops
/// it again on every tick until it stops. An error from `find` still ends
/// the call: a live job must never go without its slot.
///
/// For a worker host, `listed` is the job dirs its `register` named: a job
/// is found when it is listed and not `pending`, without a call per job. One
/// listed `lost` holds no slot and is not stopped: its wait ends it `lost`.
///
/// `guards` are the keys of the slot guards found running on the host: the
/// worker's `register` names them for a worker host, and yardd reads them
/// from its own worktrees for a host it runs. `None` when they cannot be
/// told (a worker that does not report them, or a guard directory that cannot
/// be read): every hold is then kept, as nothing says its guard is gone.
#[allow(clippy::too_many_arguments)]
pub fn reserve_unfinished(
    store: &Store,
    config: &Config,
    host: &str,
    shared: &Shared,
    jobs: &dyn JobRunner,
    listed: Option<&[JobEntry]>,
    guards: Option<&[String]>,
) -> Result<(), ServiceError> {
    let slots = &shared.slots(host);
    let find = |key: &str| match listed {
        Some(listed) => Ok(listed
            .iter()
            .any(|entry| entry.key == key && entry.state != JobDirState::Pending)
            .then(|| JobHandle(key.to_string()))),
        None => jobs.find(key),
    };
    let lost = |key: &str| {
        listed.is_some_and(|listed| {
            listed
                .iter()
                .any(|entry| entry.key == key && entry.state == JobDirState::Lost)
        })
    };
    // What the build was promised when it started, so it counts against its
    // repo's build ceiling and the host's memory and disk as it did.
    let need = |job: &UnfinishedJob| -> Result<gate::Need, StoreError> {
        let repo = store.ticket(job.ticket)?.repo;
        Ok(gate::Need::of(config, &repo, job.ticket))
    };
    // A model job holds a job slot as it did (worker.md section 6a). A
    // pending one may already be starting: it holds its slot until it is
    // found running, or it is stopped.
    // What it asks includes whether it is its repo's fix of a red main, so
    // the exemption a fix that ran over a role's cap used is still used.
    let ask = |job: &UnfinishedJob| gate::job_ask_of(store, job.ticket);
    // The slots the store kept for this host (repos.md section 3). A `yard
    // slot run`'s hold comes back as it was, for as long as its guard may
    // still be running the command: yardd's restart does not free its slot.
    // A check keeps the number it was given, so it keeps its checkout. A hold
    // whose guard has not claimed it keeps its deadline. One past its
    // deadline or its end is dropped unless its guard is still running: one
    // found by its key in `guards`, or, on a host yardd runs, by the pid it
    // claimed with. An unclaimed hold whose guard is found running stays
    // unclaimed: the guard has not started its command, so the 30 seconds
    // between build starts run from its real claim, which checks the CPU
    // guard as any first claim does (repos.md section 5). One whose deadline
    // passed while yardd was down gets a fresh one, as the guard is alive.
    let kept = store.slot_holds(host)?;
    let now_ms = crate::ports::job_runner::remote::now_ms();
    for hold in kept.iter().filter(|hold| hold.key.contains(slot::MARK)) {
        let mut unclaimed_for = hold.claim_by_ms.map(|by| by - now_ms);
        let overdue = unclaimed_for.is_some_and(|left| left <= 0);
        let ended = hold.until_ms.is_some_and(|until| until < now_ms);
        let mut seen = false;
        if overdue || ended || unclaimed_for.is_some() {
            seen = guards.is_some_and(|guards| guards.contains(&hold.key))
                || slot::guard_runs(config, host, hold);
            let runs = seen || guards.is_none();
            if !runs && (overdue || ended) {
                store.drop_slot_hold(&hold.key)?;
                continue;
            }
            if runs && overdue {
                let within = i64::try_from(gate::CLAIM_WITHIN.as_millis()).unwrap_or(i64::MAX);
                store.renew_slot_claim(&hold.key, now_ms.saturating_add(within))?;
                unclaimed_for = Some(within);
            }
        }
        // One kept only as the guards are not known keeps its end, so the
        // pass at the worker's register drops it if its guard is gone.
        if ended && seen {
            let grace = i64::try_from(gate::HOLD_GRACE.as_millis()).unwrap_or(i64::MAX);
            store.extend_slot_hold(&hold.key, now_ms.saturating_add(grace))?;
        }
        let need = gate::Need {
            ticket: hold.ticket.map(TicketId),
            repo: hold.repo.clone(),
            builds: hold.builds,
            mem_mb: hold.mem_mb,
            disk_gb: hold.disk_gb,
            hold_secs: None,
            claim_within: None,
            fix: false,
            first: false,
        };
        slots.reserve_numbered(&hold.key, None, need, Some(hold.slot));
        if let Some(left) = unclaimed_for {
            slots.lend(
                &hold.key,
                Duration::from_millis(u64::try_from(left).unwrap_or(0)),
            );
        }
    }
    // The build that started last still holds its slot: the next start on
    // the host waits out what remains of its 30 seconds (repos.md,
    // Amendment 2026-12-12).
    if let Some(at) = store.latest_slot_start(host)? {
        let ago = u64::try_from(store.now().0.saturating_sub(at)).unwrap_or(0);
        slots.restore_start(Duration::from_millis(ago));
    }
    let slot = |job: &UnfinishedJob| -> Option<u32> {
        kept.iter()
            .find(|hold| hold.key == job.key)
            .map(|hold| hold.slot)
    };
    let restarted = format!("{NOT_STARTED}yardd restarted before the job began");
    for job in store.unfinished_jobs_on(host)? {
        // A job sent to the review worker is its, not this host's: the pass
        // that waits on it finds it there. One started here before trust is
        // recovered here, and the pass discards it.
        if job.to_review_worker {
            continue;
        }
        let ended = if dispatcher::stopped(&store.events(job.ticket)?).is_some() {
            STOPPED
        } else if lost(&job.key) {
            // Its supervisor died with no `exit`: nothing runs to hold a
            // slot for. The wait on it ends it as `lost`.
            continue;
        } else if let Some(handle) = find(&job.key)? {
            if gate::takes_a_slot(job.kind) {
                slots.reserve_numbered(&job.key, Some(&handle), need(&job)?, slot(&job));
            }
            if gate::takes_a_job(job.kind) {
                slots.reserve_job(&job.key, Some(&handle), ask(&job)?);
            }
            continue;
        } else {
            &restarted
        };
        match slots
            .stop(jobs, &job.key)
            .and_then(|()| spent_by(jobs, &job))
        {
            Ok(spent) => {
                store.end_job_unfenced(&job.key, ended, spent)?;
                shared.lock().unstopped.remove(&job.key);
            }
            Err(error) => {
                eprintln!("yardd: stopping {}'s job {}: {error}", job.ticket, job.key);
                if gate::takes_a_slot(job.kind) {
                    slots.reserve_numbered(&job.key, None, need(&job)?, slot(&job));
                }
                if gate::takes_a_job(job.kind) {
                    slots.reserve_job(&job.key, None, ask(&job)?);
                }
                shared.lock().unstopped.insert(job.key, job.ticket);
            }
        }
    }
    // A kept hold nothing took up again is of a job that ended while yardd
    // was down.
    for hold in &kept {
        if slots.number(&hold.key).is_none() {
            store.drop_slot_hold(&hold.key)?;
        }
    }
    Ok(())
}

/// What yardd does for each host before it serves: a host whose jobs run in a
/// worker is awaited until its worker registers; any other host has its
/// unfinished jobs reserved or ended by [`reserve_unfinished`]. `local_jobs`
/// gives the runner for the local hosts, and is called only for one.
pub fn reserve_at_start<J>(
    config: &Config,
    store: &Store,
    shared: &Shared,
    local_jobs: &dyn Fn() -> Result<J, ServiceError>,
) -> Result<(), ServiceError>
where
    J: std::ops::Deref,
    J::Target: JobRunner + Sized,
{
    for host in config.hosts.keys() {
        match config.remote(host) {
            true => {
                shared.lock().awaiting.insert(host.clone());
            }
            false => {
                let guards = crate::ports::job_runner::slots::running_guards(&config.worktrees)
                    .inspect_err(|error| eprintln!("yardd: listing the slot guards: {error}"))
                    .ok();
                reserve_unfinished(
                    store,
                    config,
                    host,
                    shared,
                    &*local_jobs()?,
                    None,
                    guards.as_deref(),
                )?
            }
        }
    }
    Ok(())
}

/// What a job's record gave once yardd stopped it: nothing known when the
/// runner has no job under its key. An error reading the record (a worker
/// that dropped, say) is returned, not taken for "nothing known": the caller
/// leaves the job unfinished and tries again, since an ended job is never
/// read again and its usage would be lost.
fn spent_by(jobs: &dyn JobRunner, job: &UnfinishedJob) -> Result<(Option<u64>, Usage), PortError> {
    let handle = match &job.handle {
        Some(handle) => Some(JobHandle(handle.clone())),
        None => jobs.find(&job.key)?,
    };
    match handle {
        Some(handle) => {
            let result = jobs.result(&handle)?;
            Ok((result.tokens, result.usage))
        }
        None => Ok((None, Usage::default())),
    }
}

/// The log of a job yardd stopped because its ticket was stopped.
const STOPPED: &str = "stopped: yardd stopped the ticket; yard unpark lets it run";

/// Stop and end every unfinished job of `ticket` on `host`, or only those
/// under `keys`, freeing each one's build slot. yardd calls this once it has
/// stopped the ticket itself (a `pass_failed` park or a spend stop): no pass
/// waits on those jobs until a release, so nothing else would end them or
/// free their slots. Each is ended `failed`, unfenced, since yardd holds no
/// claim; the next pass after a release starts the step's job afresh.
///
/// A stop that fails is logged and the job goes into `unstopped`, keeping its
/// slot; the others are still stopped. The dispatcher calls this again with
/// that job's key alone, so a job of an active ticket that stopped is not
/// stopped twice. A key whose job is no longer unfinished is dropped from
/// `unstopped` and its slot freed.
pub fn stop_jobs(
    store: &Store,
    host: &str,
    shared: &Shared,
    jobs: &dyn JobRunner,
    ticket: TicketId,
    keys: Option<&[String]>,
) -> Result<(), ServiceError> {
    let wanted = |key: &String| keys.is_none_or(|keys| keys.contains(key));
    let slots = shared.slots(host);
    let review_slots = shared.slots(crate::store::REVIEW_WORKER);
    let mut seen = Vec::new();
    for job in store.unfinished_jobs_on(host)? {
        if job.ticket != ticket || !wanted(&job.key) {
            continue;
        }
        seen.push(job.key.clone());
        match slots
            .stop(jobs, &job.key)
            .and_then(|()| spent_by(jobs, &job))
        {
            Ok(spent) => {
                store.end_job_unfenced(&job.key, STOPPED, spent)?;
                // A job sent to the review worker counts under its slots.
                review_slots.free_key(&job.key);
                shared.lock().unstopped.remove(&job.key);
            }
            Err(error) => {
                eprintln!("yardd: stopping {ticket}'s job {}: {error}", job.key);
                shared.lock().unstopped.insert(job.key, ticket);
            }
        }
    }
    for key in keys
        .unwrap_or_default()
        .iter()
        .filter(|key| !seen.contains(key))
    {
        slots.free_key(key);
        review_slots.free_key(key);
        shared.lock().unstopped.remove(key);
    }
    Ok(())
}

fn failed(message: String) -> PortError {
    PortError::Failed {
        port: "yardd",
        message,
    }
}

/// A pass's job runner that is made again from the config in force when a
/// job or check starts, so a reload between two of a pass's jobs is seen by
/// the second. The runner a job started on goes on serving it.
#[allow(clippy::type_complexity)]
struct FreshJobs<'a> {
    live: &'a crate::config::Live,
    build: &'a dyn Fn(&Config) -> Result<Box<dyn JobRunner>, ConductorError>,
    current: std::cell::RefCell<(Arc<Config>, Rc<dyn JobRunner>)>,
}

impl<'a> FreshJobs<'a> {
    #[allow(clippy::type_complexity)]
    fn new(
        live: &'a crate::config::Live,
        build: &'a dyn Fn(&Config) -> Result<Box<dyn JobRunner>, ConductorError>,
        config: Arc<Config>,
    ) -> Result<FreshJobs<'a>, ConductorError> {
        let runner: Rc<dyn JobRunner> = Rc::from(build(&config)?);
        Ok(FreshJobs {
            live,
            build,
            current: std::cell::RefCell::new((config, runner)),
        })
    }

    /// The runner for what starts now: made again at each start, from the
    /// file a reload may have replaced and the values `yard set` stored. One that cannot be made (the new
    /// file no longer has the pass's repo or host) is an error: what starts
    /// is never started on the settings the file no longer holds.
    fn fresh(&self) -> Result<Rc<dyn JobRunner>, PortError> {
        let now = self.live.get();
        let runner = (self.build)(&now).map_err(|error| {
            failed(format!(
                "the config now in force cannot run this pass's jobs: {error}"
            ))
        })?;
        let mut current = self.current.borrow_mut();
        *current = (now, Rc::from(runner));
        Ok(current.1.clone())
    }

    fn held(&self) -> Rc<dyn JobRunner> {
        self.current.borrow().1.clone()
    }
}

impl JobRunner for FreshJobs<'_> {
    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        self.fresh().ok()?.pick(spec)
    }
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        self.fresh()?.start(key, spec)
    }
    fn start_routed(
        &self,
        key: &str,
        spec: &JobSpec,
        review: Option<bool>,
    ) -> Result<JobHandle, PortError> {
        self.fresh()?.start_routed(key, spec, review)
    }
    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.held().find(key)
    }
    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.held().stop(key)
    }
    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.held().wait(job)
    }
    fn wait_for(&self, job: &JobHandle, timeout: Duration) -> Result<Option<JobState>, PortError> {
        self.held().wait_for(job, timeout)
    }
    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.held().result(job)
    }
    fn reported_tokens(&self, job: &JobHandle) -> Result<Option<u64>, PortError> {
        self.held().reported_tokens(job)
    }
    fn send(&self, job: &JobHandle, text: &str) -> Result<harness::Sent, PortError> {
        self.held().send(job, text)
    }
    fn tools(&self, job: &JobHandle) -> Option<crate::worker::protocol::JobTools> {
        self.held().tools(job)
    }
    fn check_command(&self) -> Option<Vec<String>> {
        self.fresh().ok()?.check_command()
    }
    fn ends_through_tool(&self, kind: JobKind) -> bool {
        self.held().ends_through_tool(kind)
    }
    fn can_resume(&self, job: &JobHandle) -> bool {
        self.held().can_resume(job)
    }
    fn recorded_by(&self, kind: JobKind) -> Option<String> {
        self.held().recorded_by(kind)
    }
    fn resume(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        self.fresh()?.resume(key, from, spec, prompt)
    }
    fn resume_routed(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
        review: Option<bool>,
    ) -> Result<JobHandle, PortError> {
        self.fresh()?.resume_routed(key, from, spec, prompt, review)
    }
}

/// The real adapters, built per pass for the ticket's repo.
pub struct LiveLanes {
    pub config: crate::config::Live,
    /// The `yard` binary the job runner starts supervisors with.
    pub yard: PathBuf,
    /// The workers' connections. A host with a `worker_token` runs its jobs
    /// through its worker; any other host in this process.
    pub workers: Arc<Workers>,
    /// The GitHub tokens, kept across passes and main reads.
    pub tokens: TokenCache,
    /// The lane tokens issued to remote workers' jobs and git calls.
    pub lane_tokens: LaneTokens,
}

impl Lanes for LiveLanes {
    fn pass(&self, ticket: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        // The conductor's claims are held to the host marks as the workers
        // say now which hosts take only marked tickets.
        // The whole pass runs on the config in force as it starts.
        // The values in force now: this pass's first jobs start on them. A
        // `yard set` meanwhile is the next job's: each launch reads them
        // again, and a job already running keeps what it started with
        // (`docs/design/settings.md`).
        let file = self.config.get();
        let store = self.pass_store(&file, shared)?;
        let repo = store.ticket(ticket)?.repo;
        let config = &crate::settings::in_force(&file, &store)?;
        let host = &shared.host_of(ticket, config);
        let live = self.pass_ports(config, &repo, host)?;
        let github = live.github;
        let git = self.pass_git(&store, config, host, ticket, live.git)?;
        self.pass_on(
            &store,
            &file,
            config,
            ticket,
            shared,
            &repo,
            host,
            &github,
            &*git,
            &|jobs| Box::new(jobs),
        )
    }

    fn stop_jobs(
        &self,
        ticket: TicketId,
        keys: Option<&[String]>,
        shared: &Shared,
    ) -> Result<(), ServiceError> {
        let store = Store::open(&self.config.get().database, Arc::new(SystemClock))?;
        let repo = store.ticket(ticket)?.repo;
        let host = &ticket_host(&store, &self.config.get(), ticket)?;
        let jobs = self.jobs(
            host,
            live_ports(&self.config.get(), &self.yard, Some(&repo), &self.tokens)?.jobs,
        )?;
        let routed = ReviewRouter {
            lanes: &*jobs,
            review: self.review_jobs(&self.config.get(), &repo)?,
            store: &store,
        };
        stop_jobs(&store, host, shared, &routed, ticket, keys)
    }

    fn move_ports(&self, repo: &str) -> Result<MovePorts, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok((Box::new(live.git), Box::new(live.github)))
    }

    fn main_ci(&self, repo: &str) -> Result<BaseCi, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(live.github.base_ci(repo)?)
    }

    fn main_failed(&self, repo: &str) -> Result<Vec<Check>, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(live.github.base_failed(repo)?)
    }

    fn main_run(
        &self,
        repo: &str,
        filed: &dispatcher::Filed<'_>,
    ) -> Result<Option<MainRun>, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(dispatcher::read_main_run(&live.github, repo, filed)?)
    }

    fn allows_auto_merge(&self, repo: &str) -> Result<bool, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(live.github.allows_auto_merge(repo)?)
    }

    fn workflow_runs(
        &self,
        repo: &str,
        workflow: &str,
        branch: &str,
    ) -> Result<Vec<crate::ports::github::WorkflowRun>, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(live.github.workflow_runs(repo, workflow, branch)?)
    }

    fn run_jobs(
        &self,
        repo: &str,
        run: crate::ports::github::RunAttempt,
    ) -> Result<Vec<crate::ports::github::RunJob>, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(live.github.run_jobs(repo, run)?)
    }

    fn sync_issues(&self, repo: &str, poll: bool) -> Result<(), ConductorError> {
        let store = Store::open_configured(&self.config.get(), Arc::new(SystemClock))?
            .with_held_tokens(self.tokens.clone());
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        let store = &store;
        let issued = move |word: &str| !matches!(store.token_by_hash(&actor::hash(word)), Ok(None));
        let redactor = Redactor::from_config(&self.config.get(), Box::new(issued));
        let github = Redacting {
            github: &live.github,
            redactor: &redactor,
        };
        let clean = |text: &str| github.clean(text);
        if poll {
            crate::sync::poll(store, &self.config.get(), &github, repo, &clean)?;
        }
        crate::sync::publish(store, &self.config.get(), &github, repo, &clean)?;
        Ok(())
    }

    fn adopt(
        &self,
        ticket: TicketId,
        by: &str,
        note: &str,
        rewritten: bool,
    ) -> Result<Vec<EventRow>, ConductorError> {
        let store = Store::open_configured(&self.config.get(), Arc::new(SystemClock))?
            .with_held_tokens(self.tokens.clone());
        let repo = store.ticket(ticket)?.repo;
        let live = live_ports(&self.config.get(), &self.yard, Some(&repo), &self.tokens)?;
        // The worktree is on the ticket's host: read it through that host's
        // worker when the host has one.
        let host = ticket_host(&store, &self.config.get(), ticket)?;
        let git: Box<dyn Git> = match dispatcher::forgotten(&store.events(ticket)?) {
            Some(_) => Box::new(live.git),
            None => self.git(&host, live.git)?,
        };
        crate::conductor::adopt(&store, &*git, &live.github, ticket, by, note, rewritten)
    }

    fn exists_on_base(&self, repo: &str, path: &str) -> Result<bool, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(live.git.exists_on_base(repo, path)?)
    }

    fn commit_on_base(&self, repo: &str, commit: &str) -> Result<bool, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(live.git.commit_on_base(repo, commit)?)
    }

    fn branch_head(
        &self,
        repo: &str,
        branch: &str,
    ) -> Result<Option<crate::types::CommitSha>, ConductorError> {
        let base = self
            .config
            .get()
            .repos
            .get(repo)
            .map(|served| served.base_branch.clone())
            .ok_or_else(|| {
                ConductorError::Port(PortError::Failed {
                    port: "github",
                    message: format!("{repo} is not a repo yard serves"),
                })
            })?;
        let github = crate::cli::live_github(&self.config.get(), &base, &self.tokens)?;
        Ok(github.branch_head(repo, branch)?)
    }

    fn harness_gap(
        &self,
        ticket: TicketId,
        host: &str,
        kind: crate::ports::job_runner::JobKind,
        tier: crate::types::Tier,
    ) -> Option<bool> {
        // The gap reads the list, the host's refusals and the marks only.
        self.pick_via(ticket, host, kind, tier, &Default::default(), false)
            .map(|pick| pick.harness_gap)
    }

    fn pick(
        &self,
        ticket: TicketId,
        host: &str,
        kind: crate::ports::job_runner::JobKind,
        tier: crate::types::Tier,
        quota: &crate::ports::job_runner::QuotaView,
    ) -> Option<crate::ports::job_runner::Pick> {
        self.pick_via(ticket, host, kind, tier, quota, true)
    }

    fn fit_pick(
        &self,
        ticket: TicketId,
        host: &str,
        kind: crate::ports::job_runner::JobKind,
        tier: crate::types::Tier,
        quota: &crate::ports::job_runner::QuotaView,
    ) -> Option<crate::ports::job_runner::Pick> {
        self.pick_via(ticket, host, kind, tier, quota, false)
    }

    fn activation_jobs(&self) -> Result<Box<dyn JobRunner>, PortError> {
        let live =
            live_ports(&self.config.get(), &self.yard, None, &self.tokens).map_err(|error| {
                PortError::Failed {
                    port: "job_runner",
                    message: error.to_string(),
                }
            })?;
        self.jobs(&self.config.get().service.host, live.jobs)
    }

    fn worktree_state(
        &self,
        ticket: TicketId,
    ) -> Result<Option<crate::ports::git::WorktreeState>, ConductorError> {
        let store = Store::open_configured(&self.config.get(), Arc::new(SystemClock))?;
        let repo = store.ticket(ticket)?.repo;
        let live = live_ports(&self.config.get(), &self.yard, Some(&repo), &self.tokens)?;
        let host = ticket_host(&store, &self.config.get(), ticket)?;
        Ok(self.git(&host, live.git)?.state(&repo, ticket)?)
    }

    fn pushed_paths(&self, ticket: TicketId, source: &str) -> Result<Vec<String>, ConductorError> {
        let store = Store::open_configured(&self.config.get(), Arc::new(SystemClock))?;
        let repo = store.ticket(ticket)?.repo;
        let live = live_ports(&self.config.get(), &self.yard, Some(&repo), &self.tokens)?;
        let host = ticket_host(&store, &self.config.get(), ticket)?;
        let git = self.git(&host, live.git)?;
        if git.state(&repo, ticket)?.is_none() {
            return Err(ConductorError::Port(PortError::Failed {
                port: "git",
                message: format!("{ticket} has no worktree"),
            }));
        }
        Ok(git.pushed_paths(&git.worktree(&repo, ticket)?, source)?)
    }

    fn delete_closed(&self, ticket: TicketId) -> Result<(), ConductorError> {
        let store = Store::open_configured(&self.config.get(), Arc::new(SystemClock))?;
        let repo = store.ticket(ticket)?.repo;
        let live = live_ports(&self.config.get(), &self.yard, Some(&repo), &self.tokens)?;
        let host = ticket_host(&store, &self.config.get(), ticket)?;
        Ok(self.git(&host, live.git)?.delete_closed(&repo, ticket)?)
    }

    fn send(
        &self,
        ticket: Option<TicketId>,
        job: &crate::ports::job_runner::JobHandle,
        text: &str,
    ) -> Result<harness::Sent, PortError> {
        let store_error = |error: StoreError| PortError::Failed {
            port: "job_runner",
            message: error.to_string(),
        };
        let Some(ticket) = ticket else {
            return self.activation_jobs()?.send(job, text);
        };
        let store = Store::open_configured(&self.config.get(), Arc::new(SystemClock))
            .map_err(store_error)?
            .with_held_tokens(self.tokens.clone());
        let repo = store.ticket(ticket).map_err(store_error)?.repo;
        let live = live_ports(&self.config.get(), &self.yard, Some(&repo), &self.tokens)
            .map_err(store_error)?;
        let host = &ticket_host(&store, &self.config.get(), ticket).map_err(store_error)?;
        let lanes = self.jobs(host, live.jobs)?;
        // A review job on the review worker is reached there.
        let routed = ReviewRouter {
            lanes: &*lanes,
            review: self
                .review_jobs(&self.config.get(), &repo)
                .map_err(store_error)?,
            store: &store,
        };
        routed.send(job, text)
    }

    fn clear_build(
        &self,
        ticket: TicketId,
        paths: Option<&[String]>,
    ) -> Result<Vec<crate::ports::git::ClearedPath>, ConductorError> {
        let store = Store::open_configured(&self.config.get(), Arc::new(SystemClock))?;
        let repo = store.ticket(ticket)?.repo;
        let live = live_ports(&self.config.get(), &self.yard, Some(&repo), &self.tokens)?;
        let host = ticket_host(&store, &self.config.get(), ticket)?;
        Ok(self
            .git(&host, live.git)?
            .clear_build(&repo, ticket, paths)?)
    }

    fn park_bundle(
        &self,
        ticket: TicketId,
        outgoing: crate::ports::git::live::bundle::Outgoing,
    ) -> Result<Option<crate::ports::git::live::bundle::Bundled>, ConductorError> {
        let store = Store::open_configured(&self.config.get(), Arc::new(SystemClock))?;
        let repo = store.ticket(ticket)?.repo;
        let live = live_ports(&self.config.get(), &self.yard, Some(&repo), &self.tokens)?;
        // As `adopt` reads it: on the ticket's host, through its worker when
        // it has one; a ticket `yard host forget` took is on this box.
        let host = ticket_host(&store, &self.config.get(), ticket)?;
        let git: Box<dyn Git> = match dispatcher::forgotten(&store.events(ticket)?) {
            Some(_) => Box::new(live.git),
            None => self.git(&host, live.git)?,
        };
        Ok(git.park_bundle(&repo, ticket, outgoing)?)
    }

    fn stop_job(&self, ticket: TicketId, key: &str) -> Result<(), ConductorError> {
        let store = Store::open_configured(&self.config.get(), Arc::new(SystemClock))?
            .with_held_tokens(self.tokens.clone());
        let repo = store.ticket(ticket)?.repo;
        let live = live_ports(&self.config.get(), &self.yard, Some(&repo), &self.tokens)?;
        let host = &ticket_host(&store, &self.config.get(), ticket)?;
        Ok(self.jobs(host, live.jobs)?.stop(key)?)
    }
}

/// How a store yardd opens reads a remote branch's head, through `lanes`
/// (`Lanes::branch_head`), to release a `workflow_edit` park.
pub fn branch_heads(lanes: Arc<dyn Lanes>) -> crate::store::BranchHeads {
    Arc::new(move |repo: &str, branch: &str| {
        lanes
            .branch_head(repo, branch)
            .map_err(|error| format!("the remote branch {branch} was not read: {error}"))
    })
}

/// The host a ticket's jobs run on: the one its `placed` names, else
/// `[service] host`.
pub fn ticket_host(store: &Store, config: &Config, ticket: TicketId) -> Result<String, StoreError> {
    let events = store.events(ticket)?;
    Ok(dispatcher::placed(&events)
        .unwrap_or(&config.service.host)
        .to_string())
}

/// A host not in `[hosts]` is down, never this process: a ticket placed on
/// one waits, and nothing of it runs or stops here.
fn known(config: &Config, host: &str) -> Result<(), PortError> {
    match config.hosts.contains_key(host) {
        true => Ok(()),
        false => Err(PortError::HostDown {
            host: host.to_string(),
        }),
    }
}

/// A ticket's lane token, issued under its live claim; `None` while it has
/// none. A store that cannot be opened, or a token that cannot be issued, is
/// an error, so the launch it was for does not start without one.
pub fn lane_token_from(config: &Config, tokens: &LaneTokens) -> LaneToken {
    let (config, tokens) = (config.clone(), tokens.clone());
    Arc::new(move |ticket| {
        let store = Store::open_configured(&config, Arc::new(SystemClock)).map_err(|error| {
            PortError::Failed {
                port: "lane token",
                message: format!("no token for {ticket}: {error}"),
            }
        })?;
        tokens.for_ticket(&store, ticket)
    })
}

/// [`direct_ports`] for `yardd`, whose jobs get a lane token and so end
/// through `yard job end`.
fn live_ports(
    config: &Config,
    yard: &Path,
    repo: Option<&str>,
    tokens: &TokenCache,
) -> Result<LivePorts, StoreError> {
    let live = direct_ports(config, yard, repo, tokens)?;
    Ok(LivePorts {
        jobs: live.jobs.through_tool(),
        ..live
    })
}

impl LiveLanes {
    /// The ticket's git: its host's worker's when the ticket runs there,
    /// else `live`'s, in this process. A ticket `yard host forget` took from
    /// its host runs here, on the box's own clone, where its worktree is not.
    fn pass_git(
        &self,
        store: &Store,
        config: &Config,
        host: &str,
        ticket: TicketId,
        live: LiveGit,
    ) -> Result<Box<dyn Git>, ConductorError> {
        let forgotten = dispatcher::forgotten(&store.events(ticket)?).is_some();
        Ok(match config.remote(host) && !forgotten {
            true => Box::new(RemoteGit {
                workers: self.workers.clone(),
                host: host.to_string(),
                main: live.main.clone(),
                lane_token: self.lane_token(),
            }),
            false => Box::new(live),
        })
    }
}

impl LiveLanes {
    /// The pick on `host`'s own job runner, or through the router the passes
    /// launch by when `by_trust`: a review the review worker serves is then
    /// judged on its list. Fit is the host's alone (models.md M6).
    fn pick_via(
        &self,
        ticket: TicketId,
        host: &str,
        kind: crate::ports::job_runner::JobKind,
        tier: crate::types::Tier,
        quota: &crate::ports::job_runner::QuotaView,
        by_trust: bool,
    ) -> Option<crate::ports::job_runner::Pick> {
        let config = self.config.get();
        let store = Store::open_configured(&config, Arc::new(SystemClock)).ok()?;
        let ticket = store.ticket(ticket).ok()?;
        // The lists in force, stored values over the file: a `yard set`
        // that frees a host-fit or quota wait is seen by this pick.
        let config = crate::settings::in_force(&config, &store).ok()?;
        let live = live_ports(&config, &self.yard, Some(&ticket.repo), &self.tokens).ok()?;
        let jobs = self.jobs(host, live.jobs).ok()?;
        let routed = match by_trust {
            true => Some(ReviewRouter {
                lanes: &*jobs,
                review: self.review_jobs(&config, &ticket.repo).ok()?,
                store: &store,
            }),
            false => None,
        };
        let jobs = match &routed {
            Some(routed) => routed as &dyn JobRunner,
            None => &*jobs,
        };
        let spec = crate::ports::job_runner::JobSpec {
            models: None,
            command: None,
            ticket: ticket.id,
            ticket_kind: ticket.kind,
            kind,
            worktree: std::path::PathBuf::new(),
            brief: String::new(),
            revision: ticket.revision,
            findings: Vec::new(),
            authors: Vec::new(),
            builder: None,
            tier,
            repair: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            not_harness: ticket.not_harness,
            quota: quota.clone(),
            head: None,
            builds: None,
            token: None,
            lane: Default::default(),
            token_limit: None,
            slot: None,
        };
        jobs.pick(&spec)
    }

    /// The store a pass writes through. An alert it raises (GitHub down, a
    /// check queued too long) is routed by whether the job runner on
    /// `[service] host` is connected, so it is told as the dispatcher's is.
    fn pass_store(&self, config: &Config, shared: &Shared) -> Result<Store, StoreError> {
        let store = Store::open_configured(config, Arc::new(SystemClock))?
            .with_held_tokens(self.tokens.clone())
            .with_only_marked(dispatcher::only_marked_hosts(config, shared));
        store.set_runner_up(dispatcher::connected(config, shared, &config.service.host));
        Ok(store)
    }

    /// The pass over `ticket` once its store, git and GitHub are made:
    /// each job and check starts on a runner built again from the config
    /// then in force. `local` wraps the runner a local start uses, so a
    /// test can watch what it is ordered to run.
    #[allow(clippy::too_many_arguments)]
    fn pass_on(
        &self,
        store: &Store,
        file: &Arc<Config>,
        config: &Config,
        ticket: TicketId,
        shared: &Shared,
        repo: &str,
        host: &str,
        github: &dyn GitHub,
        git: &dyn Git,
        local: &dyn Fn(LiveJobRunner) -> Box<dyn JobRunner>,
    ) -> Result<Report, ConductorError> {
        // A ticket `yard host forget` took from its host runs here, on the
        // box's own clone, where its worktree is not.
        let forgotten = dispatcher::forgotten(&store.events(ticket)?).is_some();
        let remote = config.remote(host) && !forgotten;
        // Each job and check starts on the config file in force then, with
        // the set values over it, not the one the pass began with; a running
        // job keeps its own.
        let build = |file: &Config| -> Result<Box<dyn JobRunner>, ConductorError> {
            let now = crate::settings::in_force(file, store)?;
            let live = self.pass_ports(&now, repo, host)?;
            let jobs = live.jobs;
            Ok(match remote {
                true => Box::new(RemoteJobRunner {
                    workers: self.workers.clone(),
                    host: host.to_owned(),
                    lane_token: self.lane_token(),
                    policy: jobs,
                    review: None,
                    order_review: None,
                    send_mid_run: crate::config::Host::sends_mid_run(&now, host),
                }),
                false => local(jobs),
            })
        };
        let fresh = FreshJobs::new(&self.config, &build, file.clone())?;
        let jobs: &dyn JobRunner = &fresh;
        // Routed by the store at each launch, so a `trust-on` during the
        // pass takes effect without ending it.
        let build_review = |file: &Config| -> Result<Box<dyn JobRunner>, ConductorError> {
            let now = crate::settings::in_force(file, store)?;
            Ok(Box::new(self.review_jobs(&now, repo)?))
        };
        let review = FreshJobs::new(&self.config, &build_review, file.clone())?;
        let routed = ReviewRouter {
            lanes: jobs,
            review,
            store,
        };
        let jobs = &routed as &dyn JobRunner;
        let ports = Ports {
            store,
            github,
            jobs,
            git,
        };
        run_pass_on(ports, config, Some(&self.config), shared, host, ticket)
    }

    /// The ports a pass of a `repo` ticket on `host` runs with, under
    /// `config`: its job runner runs the repo's `check` as `config` gives it.
    fn pass_ports(
        &self,
        config: &Config,
        repo: &str,
        host: &str,
    ) -> Result<LivePorts, ConductorError> {
        let mut live = live_ports(config, &self.yard, Some(repo), &self.tokens)?;
        known(config, host)?;
        live.jobs = live
            .jobs
            .with_send_mid_run(crate::config::Host::sends_mid_run(config, host))
            .with_test_threads(crate::config::Host::test_threads_of(config, host))
            .with_build_threads(crate::config::Host::build_threads_of(config, host));
        Ok(live)
    }

    fn lane_token(&self) -> LaneToken {
        lane_token_from(&self.config.get(), &self.lane_tokens)
    }

    /// The review worker's runner for `repo`'s review, behaviour and verify
    /// jobs (identities.md ticket 6). A [`ReviewRouter`] uses it from
    /// `yard review trust-on` on, and not before.
    fn review_jobs(&self, config: &Config, repo: &str) -> Result<RemoteJobRunner, StoreError> {
        Ok(RemoteJobRunner {
            workers: self.workers.clone(),
            host: crate::store::REVIEW_WORKER.to_string(),
            lane_token: crate::ports::job_runner::remote::no_lane_token(),
            policy: live_ports(config, &self.yard, Some(repo), &self.tokens)?.jobs,
            review: Some(repo.to_string()),
            order_review: Some(crate::ports::job_runner::remote::order_review_in(
                &self.config.get(),
            )),
            send_mid_run: true,
        })
    }

    /// `host`'s git: its worker's when it has a `worker_token`, since its
    /// worktrees are on its machine, otherwise `live`, in this process.
    fn git(&self, host: &str, live: LiveGit) -> Result<Box<dyn Git>, PortError> {
        known(&self.config.get(), host)?;
        Ok(match self.config.get().remote(host) {
            true => Box::new(RemoteGit {
                workers: self.workers.clone(),
                host: host.to_string(),
                main: live.main,
                lane_token: self.lane_token(),
            }),
            false => Box::new(live),
        })
    }

    /// `host`'s job runner: its worker's when it has a `worker_token`,
    /// otherwise `live`, in this process.
    fn jobs(&self, host: &str, live: LiveJobRunner) -> Result<Box<dyn JobRunner>, PortError> {
        known(&self.config.get(), host)?;
        let host = &host.to_string();
        Ok(match self.config.get().remote(host) {
            true => Box::new(RemoteJobRunner {
                workers: self.workers.clone(),
                host: host.clone(),
                lane_token: self.lane_token(),
                policy: live,
                review: None,
                order_review: None,
                send_mid_run: crate::config::Host::sends_mid_run(&self.config.get(), host),
            }),
            false => Box::new(
                live.with_send_mid_run(crate::config::Host::sends_mid_run(
                    &self.config.get(),
                    host,
                ))
                .with_test_threads(crate::config::Host::test_threads_of(
                    &self.config.get(),
                    host,
                ))
                .with_build_threads(crate::config::Host::build_threads_of(
                    &self.config.get(),
                    host,
                )),
            ),
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Port(#[from] PortError),
    #[error("host {0}, named in [service], is not in [hosts]")]
    UnknownHost(String),
    #[error("socket {path}: {source}")]
    Socket {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("socket {0}: another yardd is serving it")]
    Running(PathBuf),
    #[error("[service] socket_group {0}: no such group")]
    SocketGroup(String),
    #[error("{0}")]
    Passkey(String),
    #[error("console {addr}: {source}")]
    Console {
        addr: std::net::SocketAddr,
        source: std::io::Error,
    },
    #[error("worker listen {addr}: {source}")]
    WorkerListen {
        addr: std::net::SocketAddr,
        source: std::io::Error,
    },
    #[error("{0}")]
    WorkerToken(String),
    #[error("review trust is on, and {0}")]
    ReviewTrust(String),
    #[error(
        "the configured pipelines would park {} open ticket(s) pipeline_changed; start with \
         --accept-pipeline-parks to park them, or change the config first:\n{}",
        .0.len(),
        .0.join("\n")
    )]
    PipelineParks(Vec<String>),
    #[error("{0}")]
    TimeZone(String),
    #[error("{0}")]
    Key(String),
    #[error("the yard binary: {0}")]
    Exe(std::io::Error),
    #[error("this install cannot run a ticket (see `yard doctor`):\n{0}")]
    Install(String),
    #[error("{0}")]
    QuickCheck(String),
}

/// Bind the CLI's socket. A socket file nobody answers on is left from a
/// yardd that died, and is replaced; one that answers is another yardd.
/// The socket is readable and writable by its owner and group, so lanes
/// running as another user in the group can reach it. With `group` (the
/// config's `[service] socket_group`), that group is the socket's.
pub fn bind(path: &Path, group: Option<&str>) -> Result<UnixListener, ServiceError> {
    let gid = match group {
        None => None,
        Some(name) => Some(
            crate::accounts::group(name)
                .ok_or_else(|| ServiceError::SocketGroup(name.to_string()))?,
        ),
    };
    if path.exists() {
        if std::os::unix::net::UnixStream::connect(path).is_ok() {
            return Err(ServiceError::Running(path.to_path_buf()));
        }
        std::fs::remove_file(path).map_err(|source| ServiceError::Socket {
            path: path.to_path_buf(),
            source,
        })?;
    }
    bind_new(path, gid)
}

/// The bytes a Unix socket address holds, its terminating NUL included, on
/// the smallest of the systems yardd runs on (macOS).
#[cfg(not(target_os = "linux"))]
const SUN_PATH: usize = 104;

/// Bind the socket at `path`, where nothing may be. It is bound in a private
/// 0700 directory, given its mode, and linked into place, so it never
/// appears with the umask's mode, and a link fails where another yardd's
/// socket appeared meanwhile. On Linux it is bound through the directory's
/// `/proc/self/fd` entry, so the staging adds nothing to the address's
/// length. With `gid` the socket is given that group before it is linked
/// into place. A directory made for the socket is 0750, or 0711 with
/// `gid`: a member of the group passes through to the socket's path, and
/// nobody lists it.
fn bind_new(path: &Path, gid: Option<u32>) -> Result<UnixListener, ServiceError> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let error = |source| ServiceError::Socket {
        path: path.to_path_buf(),
        source,
    };
    let dir = path.parent().unwrap_or(Path::new(""));
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(if gid.is_some() { 0o711 } else { 0o750 })
        .create(dir)
        .map_err(error)?;
    static BINDS: AtomicUsize = AtomicUsize::new(0);
    let bind = BINDS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let private = dir.join(format!(".yardd-{}-{bind}", std::process::id()));
    let _ = std::fs::remove_dir_all(&private);
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&private)
        .map_err(error)?;
    let staged = private.join("s");
    let bound = std::fs::File::open(&private).and_then(|handle| {
        #[cfg(target_os = "linux")]
        let at = {
            use std::os::fd::AsRawFd;
            PathBuf::from(format!("/proc/self/fd/{}/s", handle.as_raw_fd()))
        };
        // Elsewhere the staged path is longer than `path`. Where it will not
        // fit an address, bind `path` itself and set its mode after, as
        // before staging: the umask's mode shows briefly, and a socket that
        // appeared meanwhile makes the bind fail.
        #[cfg(not(target_os = "linux"))]
        let at = staged.clone();
        #[cfg(not(target_os = "linux"))]
        if at.as_os_str().len() >= SUN_PATH {
            let listener = UnixListener::bind(path)?;
            std::os::unix::fs::chown(path, None, gid)?;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o660))?;
            return Ok(listener);
        }
        let listener = UnixListener::bind(&at)?;
        drop(handle);
        std::os::unix::fs::chown(&staged, None, gid)?;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o660))?;
        std::fs::hard_link(&staged, path)?;
        Ok(listener)
    });
    let _ = std::fs::remove_dir_all(&private);
    match bound {
        Err(source) if source.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(ServiceError::Running(path.to_path_buf()))
        }
        bound => bound.map_err(error),
    }
}

/// Refuse to start where a pass could not run: a directory yardd writes
/// that it cannot, or a brief it cannot read.
/// Read each App's key once, so a `key_credential` that systemd did not
/// load stops yardd at startup instead of failing the first pass. The key
/// is dropped at once: it is read again for each signature. Returns the
/// Apps whose key was read.
fn load_keys(config: &Config) -> Result<Vec<String>, String> {
    let dir = std::env::var_os("CREDENTIALS_DIRECTORY").map(PathBuf::from);
    load_keys_in(config, dir.as_deref())
}

/// [`load_keys`] with `dir` as `$CREDENTIALS_DIRECTORY`.
fn load_keys_in(config: &Config, dir: Option<&Path>) -> Result<Vec<String>, String> {
    let mut loaded = Vec::new();
    for (name, app) in [
        ("agents", &config.github.agents),
        ("reviewer", &config.github.reviewer),
    ] {
        if app.key_credential.is_none() {
            continue;
        }
        let path = app
            .key_file_in(dir)
            .map_err(|why| format!("[github.{name}] {why}"))?;
        std::fs::read(&path)
            .map(drop)
            .map_err(|error| format!("[github.{name}] key {}: {error}", path.display()))?;
        loaded.push(name.to_string());
    }
    Ok(loaded)
}

fn check_install(config: &Config) -> Result<(), ServiceError> {
    match crate::cli::doctor::failures(&crate::cli::doctor::start_checks(config)) {
        Some(failures) => Err(ServiceError::Install(failures)),
        None => Ok(()),
    }
}

/// The build cap the config gives `host`, before any set in the store.
fn configured_build_cap(config: &Config) -> Result<u32, ServiceError> {
    let host = &config.service.host;
    match config.hosts.get(host) {
        Some(caps) => Ok(caps.builds),
        None => Err(ServiceError::UnknownHost(host.clone())),
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "yardd",
    version,
    about = "The yard service: owns the database, serves the CLI, launches passes"
)]
struct Args {
    /// The config file.
    #[arg(long, env = "YARD_CONFIG")]
    config: PathBuf,
    /// Start though the configured pipelines would park open tickets
    /// `pipeline_changed`: each parks on its next pass, for a role to place
    /// with `yard ticket place` (`docs/design/pipeline.md`).
    #[arg(long)]
    accept_pipeline_parks: bool,
}

/// The open tickets the configured pipelines would park `pipeline_changed`,
/// one line each: `yardd` starts on none unless told to accept them.
pub fn pipeline_parks(config: &Config, store: &Store) -> Result<Vec<String>, ServiceError> {
    let parks = crate::conductor::pipeline_load::would_park(store, &|ticket| {
        config.shape(ticket).pipeline
    })?;
    Ok(parks.iter().map(|park| park.line()).collect())
}

/// The slot holds kept in the store the config names.
struct StoreHolds {
    config: Config,
}

impl gate::HoldLedger for StoreHolds {
    fn kept(&self, hold: &crate::store::SlotHold) -> Result<(), String> {
        Store::open_configured(&self.config, Arc::new(SystemClock))
            .and_then(|store| store.keep_slot_hold(hold))
            .map_err(|error| error.to_string())
    }

    fn claimed(&self, key: &str, pid: Option<u32>) -> Result<(), String> {
        Store::open_configured(&self.config, Arc::new(SystemClock))
            .and_then(|store| store.claim_slot_hold(key, pid.map(i64::from)))
            .map_err(|error| error.to_string())
    }

    fn dropped(&self, key: &str) {
        let dropped = Store::open_configured(&self.config, Arc::new(SystemClock))
            .and_then(|store| store.drop_slot_hold(key));
        if let Err(error) = dropped {
            eprintln!("yardd: dropping the slot hold {key}: {error}");
        }
    }
    fn holds(&self, host: &str) -> Vec<crate::store::SlotHold> {
        match Store::open_configured(&self.config, Arc::new(SystemClock))
            .and_then(|store| store.slot_holds(host))
        {
            Ok(holds) => holds,
            Err(error) => {
                eprintln!("yardd: reading the slot holds of {host}: {error}");
                Vec::new()
            }
        }
    }

    fn waited(&self, key: &str, waited_ms: i64) {
        let noted = Store::open_configured(&self.config, Arc::new(SystemClock))
            .and_then(|store| store.note_build_wait(key, waited_ms));
        if let Err(error) = noted {
            eprintln!("yardd: recording the wait of {key}: {error}");
        }
    }

    fn extended(&self, key: &str, until_ms: i64) {
        let extended = Store::open_configured(&self.config, Arc::new(SystemClock))
            .and_then(|store| store.extend_slot_hold(key, until_ms));
        if let Err(error) = extended {
            eprintln!("yardd: extending the slot hold {key}: {error}");
        }
    }

    fn runs_here(&self, host: &str) -> bool {
        !self.config.remote(host)
    }
}

/// The state `yardd` starts with: its keys and, from `store`, a pause given
/// before a restart, which still holds: nothing launches until `yard resume`.
pub fn started(
    config: &Config,
    store: &Store,
    keys: Vec<String>,
) -> Result<Arc<Shared>, ServiceError> {
    let shared = Arc::new(Shared::new(configured_build_cap(config)?));
    shared.keep_holds(Arc::new(StoreHolds {
        config: config.clone(),
    }));
    shared.read_local_gauges();
    shared.lock().keys = keys;
    shared.lock().restore_pause(store)?;
    // No wait of an earlier run is still open.
    store.waiters_reset()?;
    // Every role is present for `[alerts] present_minutes` from now.
    store.service_started()?;
    // No session from before the start can take an owner's answer
    // (D-283-1, 1).
    store.expire_permissions(None, crate::store::ExpiredWhy::Restart)?;
    // Each role's standing topic with the owner (roles.md section 10).
    store.open_standing_topics(&config.role_names())?;
    Ok(shared)
}

/// Run `yardd` until it is killed: bind the socket, start the dispatcher
/// and serve the CLI. Work in flight survives a kill, since each pass
/// derives its position afresh.
#[allow(clippy::large_stack_frames)] // the stored-settings read grew the frame past the lint; it runs once on a big thread stack
pub fn main() -> Result<(), ServiceError> {
    let args = Args::parse();
    let (config, file) = Config::load_with_file(&args.config)?;
    // Before any thread starts: it sets the process's time zone.
    crate::store::cards::set_process_zone(
        config
            .console
            .as_ref()
            .and_then(|console| console.time_zone.as_deref()),
    )
    .map_err(ServiceError::TimeZone)?;
    // `yardd`'s own git, and anything it starts, find their programs on
    // `[jobs] path` and on nothing of the PATH it was started with
    // (settings.md, "What a check runs with"). Jobs and checks are given
    // it explicitly as well.
    // SAFETY: called from `main` before a thread starts, so nothing else
    // reads or writes the environment while it changes.
    unsafe { std::env::set_var("PATH", &config.jobs.path) };
    Store::own(&config.database)?;
    quick_check::at_start(&config.database, SystemClock.now()).map_err(ServiceError::QuickCheck)?;
    check_install(&config)?;
    let keys = load_keys(&config).map_err(ServiceError::Key)?;
    let yard = std::env::current_exe().map_err(ServiceError::Exe)?;
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let store = Store::open_configured(&config, clock.clone())?;
    quick_check::alert_earlier(&store, &config.database, clock.now())?;
    workers::check_tokens(&config, &store).map_err(ServiceError::WorkerToken)?;
    if store.review_trusted()?
        && let Some(why) = config.review_trust_refusal()
    {
        return Err(ServiceError::ReviewTrust(why));
    }
    let parks = pipeline_parks(&config, &store)?;
    if !parks.is_empty() {
        if !args.accept_pipeline_parks {
            return Err(ServiceError::PipelineParks(parks));
        }
        for park in &parks {
            eprintln!("yardd: will park pipeline_changed: {park}");
        }
    }
    // A stored value the file no longer allows is ignored, and yardd starts
    // (`docs/design/settings.md`); the file alone was checked by its load.
    crate::settings::at_start(&config, &store)?;
    let shared = started(&config, &store, keys)?;
    // A host whose jobs run in a worker is reserved once its worker first
    // registers; until then nothing launches there. Startup never waits on it.
    reserve_at_start(&config, &store, &shared, &|| {
        let live = live_ports(&config, &yard, None, &TokenCache::default())?;
        Ok(Box::new(live.jobs))
    })?;
    drop(store);
    // The one config in force, which every component reads at each use and
    // `yard config reload` replaces (`docs/design/settings.md`).
    let current = crate::config::Live::loaded(config.clone(), file);
    let workers = shared.workers.clone();
    // The deployer runs whether or not `[tools]` is in the file now: it looks
    // at the config in force each time round, so a reload that adds or drops
    // the section starts or ends its work with no restart.
    start_deployer(&current, &yard, &shared);
    let lanes: Arc<dyn Lanes> = Arc::new(LiveLanes {
        config: current.clone(),
        yard: yard.clone(),
        workers: workers.clone(),
        tokens: shared.tokens.clone(),
        lane_tokens: LaneTokens::default(),
    });
    let listener = bind(
        &config.service.socket,
        config.service.socket_group.as_deref(),
    )?;
    start_listeners(&current, &yard, &clock, &shared, &lanes)?;
    // Decisions, notes and subject posts reach running sessions
    // (`docs/design/harness.md` section 2).
    let deliverer = crate::sends::Deliverer {
        config: current.clone(),
        clock: clock.clone(),
        lanes: lanes.clone(),
        busy: Default::default(),
    };
    std::thread::spawn(move || deliverer.run());
    start_pusher(&current, &clock, &shared)?;
    let dispatcher = Dispatcher::new(&current, clock.clone(), lanes.clone(), shared.clone())?;
    std::thread::spawn(move || dispatcher.run());
    let server = server::Server {
        config: current,
        clock,
        lanes,
        shared,
        request_timeout: server::REQUEST_TIMEOUT,
        response_timeout: server::RESPONSE_TIMEOUT,
    };
    server.serve(listener);
    Ok(())
}

/// Start the sender of notifications to the owner's devices, on a thread of
/// its own so a push service that never answers delays nothing else: its own
/// function so `main`'s frame stays small (t-470).
fn start_pusher(
    current: &crate::config::Live,
    clock: &Arc<dyn Clock>,
    shared: &Arc<Shared>,
) -> Result<(), ServiceError> {
    let config = current.get();
    let pusher = crate::push::Pusher::new(
        (*config).clone(),
        clock.clone(),
        shared.push.clone(),
        Arc::new(crate::push::Live::new(crate::push::SEND_LIMIT)),
        &Store::open_configured(&config, clock.clone())?,
    )?
    .following(current.clone());
    std::thread::spawn(move || pusher.run());
    Ok(())
}

/// Start the deployer, which pins worker builds and deploys tools: its own
/// function so `main`'s frame stays small (t-470).
fn start_deployer(current: &crate::config::Live, yard: &Path, shared: &Arc<Shared>) {
    shared.workers.set_pinning(current.get().tools.is_some());
    let (read_config, read_yard, read_tokens) =
        (current.clone(), yard.to_path_buf(), shared.tokens.clone());
    let deployer = tools::Deployer::new(current, shared.workers.clone()).with_pr_text(Box::new(
        move |repo, pr, sha| {
            let live = live_ports(&read_config.get(), &read_yard, Some(repo), &read_tokens).ok()?;
            let text = crate::ports::github::GitHub::merged_pr(
                &live.github,
                repo,
                &crate::types::CommitSha(sha.to_string()),
                pr.map(crate::types::PrNumber),
            )
            .ok()??;
            Some((text.title, text.body))
        },
    ));
    std::thread::spawn(move || deployer.run());
}

/// Start the worker listener and the console, when the config asks for
/// them: their own function so `main`'s frame stays small (t-470).
fn start_listeners(
    current: &crate::config::Live,
    yard: &Path,
    clock: &Arc<dyn Clock>,
    shared: &Arc<Shared>,
    lanes: &Arc<dyn Lanes>,
) -> Result<(), ServiceError> {
    let config = current.get();
    if let Some(addr) = config.service.worker_listen {
        let tcp = std::net::TcpListener::bind(addr)
            .map_err(|source| ServiceError::WorkerListen { addr, source })?;
        let workers = workers::Listener {
            config: current.clone(),
            yard: yard.to_path_buf(),
            shared: shared.clone(),

            silence: workers::SILENCE,
        };
        std::thread::spawn(move || workers.serve(tcp));
    }
    if let Some(console) = &config.console {
        let addr = console.listen;
        console::relying_party(console).map_err(ServiceError::Passkey)?;
        let tcp = console::bind(addr).map_err(|source| ServiceError::Console { addr, source })?;
        let console = console::Console {
            config: current.clone(),
            clock: clock.clone(),
            shared: shared.clone(),
            lanes: lanes.clone(),
            timeout: Duration::from_secs(5),
        };
        std::thread::spawn(move || console.serve(tcp));
    }
    Ok(())
}

/// The hosts that run a worker, in config order: those with a worker
/// connected, and those not connected.
pub(crate) fn workers_up(config: &Config, shared: &Shared) -> (Vec<String>, Vec<String>) {
    let (mut up, mut down) = (Vec::new(), Vec::new());
    for (name, host) in &config.hosts {
        if host.worker_token.is_none() {
            continue;
        }
        match shared.workers.get(name).is_some() {
            true => up.push(name.clone()),
            false => down.push(name.clone()),
        }
    }
    (up, down)
}

/// Send `restart` to the worker of each of `hosts`, in order, and return the
/// hosts it did not reach. The worker re-execs itself; its jobs outlive it
/// (worker.md, section 5).
pub(crate) fn restart_workers(shared: &Shared, hosts: &[String]) -> Vec<String> {
    let mut missed = Vec::new();
    for name in hosts {
        let sent = shared
            .workers
            .get(name)
            .map(|c| c.send(&crate::worker::protocol::Message::Restart));
        if !matches!(sent, Some(Ok(()))) {
            eprintln!("yardd: restart workers: the worker on {name} was not reached");
            missed.push(name.clone());
        }
    }
    missed
}

/// What a restart-workers press says: the hosts whose workers were sent
/// `restart` (`restarted`), those with no worker connected (`down`), and those
/// whose worker dropped before the message went (`missed`).
pub(crate) fn restart_text(restarted: &[String], down: &[String], missed: &[String]) -> String {
    let mut text = match restarted.is_empty() && missed.is_empty() {
        true => "No worker is connected".to_string(),
        false if restarted.is_empty() => "No worker was restarted".to_string(),
        false => format!("Restarted the workers on {}", restarted.join(", ")),
    };
    if !missed.is_empty() {
        text += &format!("; not reached: {}", missed.join(", "));
    }
    if !down.is_empty() {
        let sep = if restarted.is_empty() && missed.is_empty() {
            ": "
        } else {
            "; not connected: "
        };
        text += &format!("{sep}{}", down.join(", "));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = crate::testing::temp_path(&format!("bind-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn yardd_will_not_start_without_a_key_credential_systemd_loaded() {
        let dir = temp_dir("credentials");
        let text = crate::config::testing::text("yard.db").replacen(
            "key_path = \"keys/agents.pem\"",
            "key_credential = \"agents.pem\"",
            1,
        );
        let config = Config::parse(&text, &dir).unwrap();
        let unset = load_keys_in(&config, None).unwrap_err();
        assert!(unset.contains("$CREDENTIALS_DIRECTORY is unset"), "{unset}");
        let missing = load_keys_in(&config, Some(&dir)).unwrap_err();
        assert!(missing.contains("[github.agents] key "), "{missing}");
        std::fs::write(dir.join("agents.pem"), "key").unwrap();
        assert_eq!(load_keys_in(&config, Some(&dir)).unwrap(), ["agents"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn yardd_will_not_start_without_its_briefs() {
        let dir = temp_dir("briefs");
        let text = crate::config::testing::text("yard.db");
        let config = Config::parse(&text, &dir).unwrap();
        let error = check_install(&config).unwrap_err().to_string();
        assert!(error.contains("[jobs] briefs review.md: "), "{error}");
        let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let text = text.replacen("\"briefs\"", &format!("{briefs:?}"), 1);
        let config = Config::parse(&text, &dir).unwrap();
        assert!(check_install(&config).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_socket_appearing_after_the_check_is_not_replaced() {
        let dir = temp_dir("race");
        let socket = dir.join("yardd.sock");
        let first = bind(&socket, None).unwrap();
        // The second yardd passed its check before the first bound.
        assert!(matches!(
            bind_new(&socket, None),
            Err(ServiceError::Running(_))
        ));
        let _client = std::os::unix::net::UnixStream::connect(&socket).unwrap();
        first.set_nonblocking(true).unwrap();
        assert!(first.accept().is_ok(), "the first yardd lost its socket");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// With `[service] socket_group` the socket is 0660 in that group, a
    /// directory made for it is 0711, and nothing but the socket is left in
    /// it (identities.md section 3, D-62-1 5).
    #[test]
    fn a_socket_group_gives_the_socket_its_group_and_leaves_only_the_socket() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let dir = temp_dir("group");
        let socket = dir.join("run").join("yardd.sock");
        // A group this process may give a file: its own.
        // SAFETY: no preconditions.
        let gid = unsafe { libc::getegid() };
        let group = crate::accounts::group_name(gid).unwrap();
        let _listener = bind(&socket, Some(&group)).unwrap();
        let meta = std::fs::symlink_metadata(&socket).unwrap();
        assert_eq!(meta.mode() & 0o7777, 0o660);
        assert_eq!(meta.gid(), gid);
        let run = std::fs::metadata(dir.join("run")).unwrap();
        assert_eq!(run.permissions().mode() & 0o7777, 0o711);
        let left: Vec<_> = std::fs::read_dir(dir.join("run"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left, ["yardd.sock"]);
        std::os::unix::net::UnixStream::connect(&socket).unwrap();

        // Without it, a directory made for the socket is 0750, as before.
        let plain = dir.join("plain").join("yardd.sock");
        let _plain = bind(&plain, None).unwrap();
        let made = std::fs::metadata(dir.join("plain")).unwrap();
        assert_eq!(made.permissions().mode() & 0o7777, 0o750);

        let missing = bind(&dir.join("other.sock"), Some("no-such-group-yard-test"));
        assert!(
            matches!(&missing, Err(ServiceError::SocketGroup(name)) if name == "no-such-group-yard-test")
        );
        assert!(!dir.join("other.sock").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_socket_path_near_the_address_limit_still_binds() {
        // A short base, whatever `TMPDIR` is, leaves room to pad.
        let dir = PathBuf::from(format!("/tmp/yard-bind-{}-long", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // sun_path holds 108 bytes on Linux and 104 on macOS, its
        // terminating NUL included.
        let longest = if cfg!(target_os = "linux") { 107 } else { 103 };
        let name = "yardd.sock";
        let pad = longest - dir.as_os_str().len() - 2 - name.len();
        let socket = dir.join("d".repeat(pad)).join(name);
        assert_eq!(socket.as_os_str().len(), longest);
        let _listener = bind(&socket, None).unwrap();
        std::os::unix::net::UnixStream::connect(&socket).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adopt_reads_a_remote_hosts_worktree_through_its_worker() {
        use crate::ports::git::Worktree;
        let dir = temp_dir("adopt-git");
        let text = crate::config::testing::text("yard.db")
            .replacen(
                "builds = 1\n",
                "builds = 1\nworker_token = \"keys/lane.token\"\n",
                1,
            )
            .replacen(
                "[service]\n",
                "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
                1,
            );
        let config = Config::parse(&text, &dir).unwrap();
        let host = config.service.host.clone();
        assert!(config.remote(&host));
        let lanes = LiveLanes {
            config: config.into(),
            yard: PathBuf::from("yard"),
            workers: Arc::new(Workers::default()),
            tokens: TokenCache::default(),
            lane_tokens: LaneTokens::default(),
        };
        // No worker is connected, and no such path exists here: the call
        // goes to the worker (and finds the host down), it does not read
        // yardd's own disk.
        let worktree = Worktree {
            path: dir.join("not-on-this-machine"),
            branch: "yard/t-1".to_string(),
        };
        let git = lanes.git(&host, LiveGit::new(&dir, &dir)).unwrap();
        let error = git.current_head(&worktree).unwrap_err();
        assert!(matches!(error, PortError::HostDown { .. }), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_pass_store_knows_whether_the_job_runner_that_starts_activations_is_connected() {
        let dir = temp_dir("pass-store");
        let charter = dir.join("charter.md");
        std::fs::write(&charter, "# Flywheel\n## May decide\n").unwrap();
        let roles = format!(
            "{}\n[roles.flywheel]\ncharter = {:?}\nmax_tokens_per_day = 100\n\
             model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n",
            crate::config::testing::authority(&dir),
            charter.display().to_string()
        );
        let local = crate::config::testing::text("yard.db") + &roles;
        // The same service host, run by a worker no one has connected.
        let remote = local
            .replacen(
                "builds = 1\n",
                "builds = 1\nworker_token = \"keys/lane.token\"\n",
                1,
            )
            .replacen(
                "[service]\n",
                "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
                1,
            );
        let lanes = |text: &str| LiveLanes {
            config: crate::config::Live::from(Config::parse(text, &dir).unwrap()),
            yard: PathBuf::from("yard"),
            workers: Arc::new(Workers::default()),
            tokens: TokenCache::default(),
            lane_tokens: LaneTokens::default(),
        };
        let shared = Shared::new(1);
        let store = |lanes: LiveLanes| lanes.pass_store(&lanes.config.get(), &shared).unwrap();
        assert!(store(lanes(&local)).can_start("flywheel").unwrap());
        let down = store(lanes(&remote));
        assert!(!down.can_start("flywheel").unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_ticket_placed_on_a_host_gone_from_the_config_is_stopped_and_adopted_nowhere() {
        let dir = temp_dir("gone-host");
        let config = Config::parse(&crate::config::testing::text("yard.db"), &dir).unwrap();
        let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
        let id = crate::store::testing::ticket(&store, "t", &[]).id;
        let payload = serde_json::json!({"host": "gone-host"});
        store
            .append_event(id, dispatcher::PLACED, &payload)
            .unwrap();
        let lanes = LiveLanes {
            config: config.into(),
            yard: PathBuf::from("yard"),
            workers: Arc::new(Workers::default()),
            tokens: TokenCache::default(),
            lane_tokens: LaneTokens::default(),
        };
        let down = |error: &PortError| matches!(error, PortError::HostDown { host } if host == "gone-host");
        // None of them falls back to this process's job runner or git.
        let shared = Shared::new(1);
        match lanes.stop_jobs(id, None, &shared) {
            Err(ServiceError::Port(error)) if down(&error) => {}
            other => panic!("stop_jobs: {other:?}"),
        }
        match lanes.stop_job(id, &format!("{id}-build-1-1")) {
            Err(ConductorError::Port(error)) if down(&error) => {}
            other => panic!("stop_job: {other:?}"),
        }
        match lanes.adopt(id, "flywheel", "fixed by hand", false) {
            Err(ConductorError::Port(error)) if down(&error) => {}
            other => panic!("adopt: {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adopting_a_ticket_placed_on_a_remote_host_reads_its_worktree_through_that_hosts_worker() {
        use crate::conductor::{Event, ParkReason, ParkReport, Step};
        use crate::ports::git::Worktree;
        use crate::types::{CommitSha, PrNumber};
        let dir = temp_dir("adopt-placed");
        // yardd's own host runs in this process; far-host has a worker.
        let text = crate::config::testing::text("yard.db")
            .replacen(
                "\n[github]\n",
                "\n[hosts.far-host]\nlanes = 1\nbuilds = 1\nworker_token = \"keys/far.token\"\n\n[github]\n",
                1,
            )
            .replacen(
                "[service]\n",
                "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
                1,
            );
        let config = Config::parse(&text, &dir).unwrap();
        assert!(!config.remote(&config.service.host));
        assert!(config.remote("far-host"));
        let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
        let id = crate::store::testing::ticket(&store, "t", &[]).id;
        // The worktree's path is on far-host's machine, not this one.
        let worktree = Worktree {
            path: dir.join("on-far-host"),
            branch: format!("yard/{id}"),
        };
        let record = [
            Event::Other {
                name: dispatcher::PLACED.to_string(),
                payload: serde_json::json!({"host": "far-host"}),
            },
            Event::Claimed {
                holder: holder("far-host"),
                worktree,
            },
            Event::Pushed {
                commit: CommitSha("c1".to_string()),
            },
            Event::PrOpened { pr: PrNumber(1) },
            Event::Parked(ParkReport {
                step: Step::WaitCi,
                reason: ParkReason::HeadMoved,
                seen: "the PR shows c2".to_string(),
                logs: Vec::new(),
            }),
        ];
        for event in record {
            let (name, payload) = event.to_row().unwrap();
            store.append_event(id, &name, &payload).unwrap();
        }
        let lanes = LiveLanes {
            config: config.into(),
            yard: PathBuf::from("yard"),
            workers: Arc::new(Workers::default()),
            tokens: TokenCache::default(),
            lane_tokens: LaneTokens::default(),
        };
        // far-host's worker is not connected: the adoption's first read goes
        // to it and finds the host down. It does not read the path here.
        let error = lanes
            .adopt(id, "flywheel", "fixed by hand", false)
            .unwrap_err();
        assert!(
            matches!(
                &error,
                ConductorError::Port(PortError::HostDown { host }) if host == "far-host"
            ),
            "{error}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
