//! `yardd`: the one process that writes the database. It serves the CLI on a
//! Unix socket ([`server`]), runs the [`crate::dispatcher`], which launches
//! conductor passes from the ready list, and makes the backups.
//!
//! The service schedules passes and reimplements no step: a pass is
//! [`crate::conductor::Conductor::run`] with two wrappers around its ports,
//! the build cap ([`gate`]) and the merge hold ([`hold`]).
//!
//! Holds: `yardd`: the socket server, backups.
//!
//! Edit it for: The CLI's socket.

#[cfg(test)]
mod activation_test;
pub mod actor;
pub(crate) mod authz;
pub(crate) mod backup_push;
pub mod check_machines;
pub mod console;
mod daemon;
pub(crate) mod dead_holds;
pub(crate) mod deploy;
pub(crate) mod deploy_pick;
pub(crate) mod drops;
pub mod gate;
pub(crate) mod hold;
pub mod hosts;
mod job_log;
mod lines;
mod live_lanes;
pub(crate) mod live_reminders;
pub mod machines;
mod outside;
pub mod owner;
pub(crate) mod pass;
pub mod quick_check;
pub mod rehearse;
pub(crate) mod reload;
pub(crate) mod repo_look;
mod requests;
mod role_hosts;
pub(crate) mod roles_d;
pub mod server;
mod skills;
pub(crate) mod slot;
pub(crate) mod tokens;
pub(crate) mod tools;
pub(crate) mod work_log;
pub(crate) mod workers;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::Duration;

use serde::Serialize;

use crate::conductor::{ConductorError, MainSince, Report};
use crate::config::{Config, Live};
use crate::dispatcher::{self, MainRun};
use crate::ports::PortError;
use crate::ports::git::Git;
use crate::ports::github::live::TokenCache;
use crate::ports::github::{BaseCi, Check};
use crate::ports::job_runner::JobRunner;
use crate::ports::job_runner::remote::Workers;
use crate::store::{EventRow, LastClosed, Store, StoreError};
use crate::types::TicketId;

use gate::{BuildSlots, Starts};

pub use daemon::{ServiceError, bind, main, pipeline_parks, started};
use daemon::{check_install, load_keys};
pub(crate) use daemon::{named_thread, restart_text, restart_workers, workers_up};
#[cfg(test)]
pub(crate) use live_lanes::lane_token_from;
use live_lanes::live_ports;
pub(crate) use live_lanes::{LiveLanes, branch_heads, ticket_host};
use pass::FreshJobs;
#[cfg(test)]
use pass::admit_caps;
mod stop_placed;

pub use crate::store::LOST_ON_REGISTER;
pub use pass::{
    HostPorts, Ports, reserve_at_start, reserve_unfinished, run_pass, run_pass_on,
    run_pass_reaching, stop_jobs,
};

/// Construct the configured private network without enabling renting.
pub(crate) fn private_network(
    config: &Config,
) -> Option<crate::ports::network::tailscale::Tailscale> {
    let network = config.network.as_ref()?;
    Some(crate::ports::network::tailscale::Tailscale::new(
        network.key_file()?,
        network.tag.clone(),
    ))
}

/// Construct a configured rental without reading its key or enabling a host.
pub(crate) fn rental_for(config: &Config, name: &str) -> Option<crate::ports::rental::boat::Boat> {
    config
        .rentals
        .get(name)?
        .key_file()
        .map(crate::ports::rental::boat::Boat::new)
}

/// The name passes on `host` hold their claims under. `yard run` uses the
/// same one, so a pass run by hand and one `yardd` runs share the claim and
/// the host's pass lock.
pub(crate) fn holder(host: &str) -> String {
    format!("run@{host}")
}

/// What the dispatcher, the server and the passes share in memory.
pub struct Shared {
    /// Each repo's milestones as GitHub was last told of them
    /// ([`Shared::retiring`]). Empty at a start, so the first sync tells it.
    milestones_told: std::sync::Mutex<
        std::collections::BTreeMap<String, Arc<std::sync::Mutex<crate::sync::Told>>>,
    >,
    state: Mutex<State>,
    /// Held across one admission's store reads, so admissions do not race
    /// each other while `state` stays free for everyone else.
    admission: Mutex<()>,
    /// Held while a pass asks whether its ticket is to move and reserves the
    /// next job, and while the dispatcher notes a ticket, so no note lands
    /// between the two.
    pub(crate) noting: Mutex<()>,
    /// Told when [`Shared::hold_notes`] finds `noting` held, so a test knows
    /// its caller is at the lock.
    #[cfg(test)]
    noting_waits: Mutex<Option<std::sync::mpsc::Sender<&'static str>>>,
    /// Which account each role runs in, held still: read from choosing the
    /// config a session or plain helper starts under until its job is
    /// recorded running, written by a reload from its look for running work
    /// until the new config is in force.
    accounts: RwLock<()>,
    /// Told when an account change finds `accounts` held, so a test knows
    /// the reload is at the fence.
    #[cfg(test)]
    accounts_waiting: Mutex<Option<std::sync::mpsc::Sender<&'static str>>>,
    /// The fence between each ticket's job starts and the owner's Stop.
    pub(crate) starts: Starts,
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
    pub(crate) disk: Mutex<()>,
    /// The workers' connections, by host.
    pub workers: Arc<Workers>,
    /// The hosts' slot directories as last read, for `yard status`.
    pub(crate) sizes: slot::SlotSizes,
    /// The sweeps of the hosts' slot directories over their cap.
    pub(crate) sweeps: slot::CacheSweeps,
    /// `yard wait` requests being answered now.
    pub waits: AtomicUsize,
    requests: requests::Requests,
    /// What yardd is doing, with its memory.
    pub(crate) work: Arc<work_log::WorkLog>,
    /// The console's heavy reads being answered now.
    heavy: console::heavy::Reads,
    /// What the console answers at once, counted.
    places: console::places::Places,
    /// The figures of the live pages someone has open, in memory only.
    pages: console::pages::Figures,
    /// The GitHub tokens, kept across passes and main reads, and the values
    /// `yard gh-token` hands out, so redaction sees them.
    pub(crate) tokens: TokenCache,
    /// What yardd asks of the hosts' update helpers.
    pub(crate) helpers: deploy::Helpers,
    /// Whether the dispatcher reads the disks and memory of each host that
    /// runs in this process. Set by `yardd`; tests set readings themselves.
    read_local_gauges: std::sync::atomic::AtomicBool,
    /// Whether a deploy treats rented hosts apart: `machines::asks::READY`,
    /// which a test turns off to see what an installed yard does.
    renting: std::sync::atomic::AtomicBool,
    /// What the console tells the notification sender: which device's
    /// console is in view, and the tests asked for.
    pub(crate) push: Arc<crate::push::Hub>,
    /// The log of dropped and refused connections, one line per peer and
    /// reason per minute.
    pub(crate) drops: drops::Drops,
    /// The dispatcher's wake signal: raised by what changes what a tick acts
    /// on, so the next tick need not wait out `tick_secs` (pipeline.md,
    /// "Tick cadence").
    pub(crate) wake: Arc<dispatcher::Wake>,
    /// Raised by a config reload, so the skills pack is read at once.
    pub(crate) skills_wake: Arc<dispatcher::Wake>,
    /// The rented hosts that take no new work though their worker may be
    /// connected: they sleep or are going to, or are being set up.
    resting: Mutex<BTreeSet<String>>,
    /// The hours of a host a repo's new ticket is taken to need, and the
    /// closed tickets that say so.
    host_hours: Mutex<std::collections::BTreeMap<String, (LastClosed, f64)>>,
    /// How long the dispatcher's tick has run and its step, for
    /// `yard status` to say when it is stuck.
    pub(crate) tick: dispatcher::TickProgress,
    /// The store backups and pushes running now.
    pub backups: dispatcher::BackupRuns,
    /// Per repo, held while its issues are polled or imported, so the two
    /// never run together (move.md section 5).
    issue_turns: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// Per-repo observer and publish mark, held only at the start and end of a sync.
    issue_sync_idle: Mutex<HashMap<String, Arc<Mutex<live_lanes::sync_idle::Idle>>>>,
}

/// The longest reason a pause may carry, in bytes.
pub(crate) const PAUSE_REASON_MAX: usize = 200;

/// The one plain line a pause is recorded under on the board and in the
/// activity: "Paused launching: <reason>".
pub(crate) fn pause_line(reason: Option<&str>) -> String {
    match reason {
        Some(reason) => format!("Paused launching: {reason}"),
        None => "Paused launching".to_string(),
    }
}

/// The line a pause of one repo is recorded under: "Paused launching for
/// <repo>: <reason>".
pub(crate) fn repo_pause_line(repo: &str, reason: Option<&str>) -> String {
    match reason {
        Some(reason) => format!("Paused launching for {repo}: {reason}"),
        None => format!("Paused launching for {repo}"),
    }
}

/// A pause's reason as it is held: `None` for none or a blank one; refused
/// when it is more than one line or over [`PAUSE_REASON_MAX`] bytes.
pub(crate) fn pause_reason(reason: Option<&str>) -> Result<Option<String>, String> {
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

/// A job yardd is still trying to stop: its host, the last error
/// and since when its stop has failed.
#[derive(Debug, Clone)]
pub(crate) struct StuckStop {
    pub(crate) host: String,
    pub(crate) error: String,
    pub(crate) since: crate::types::Timestamp,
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
    /// Repos paused on their own (`yard pause --repo`): no pass over their
    /// tickets starts and their issues are not polled, whatever the global
    /// pause. Stored, so a restart keeps them (`docs/design/settings.md`, "A
    /// pause for one repo"). Independent of `paused`: each is lifted alone.
    #[serde(skip)]
    pub(crate) paused_repos: BTreeMap<String, crate::store::Pause>,
    /// Repos configured for role access without factory work.
    #[serde(skip)]
    pub(crate) access_only_repos: BTreeSet<String>,
    /// Repos whose main is red: nothing new launches there and merges wait.
    pub red: BTreeSet<String>,
    /// What the release run of each repo with a `release_hold` reads
    /// (order.md, Amendment 2026-12-09): rebuilt from GitHub, memory only. A
    /// repo `yardd` has not read yet since it started is `Unread`.
    #[serde(skip)]
    pub(crate) release: BTreeMap<String, hold::Release>,
    /// The PRs whose merge waited on each red main, counted when it turns
    /// green. Memory only, and not in the status payload.
    #[serde(skip)]
    pub(crate) held: BTreeMap<String, BTreeSet<crate::types::PrNumber>>,
    /// Tickets with a pass running in this process.
    pub running: BTreeSet<TicketId>,
    /// When a ticket whose last pass ended in a wait or an error may run
    /// again, on the clock's monotonic reading: a wall clock step neither
    /// delays nor hastens it.
    #[serde(skip)]
    pub not_before: HashMap<TicketId, Duration>,
    /// Only these retries may be brought forward by a free build slot.
    #[serde(skip)]
    pub(crate) build_slot_waits: BTreeSet<TicketId>,
    /// How many passes in a row over a ticket ended in an error, counted
    /// since the ticket's latest `unparked`, by its event seq.
    #[serde(skip)]
    pub(crate) errors: HashMap<TicketId, (i64, u32)>,
    /// Hosts whose jobs run in a worker that has not registered since yardd
    /// started: their unfinished jobs are not yet reserved, so no pass
    /// launches there.
    #[serde(skip)]
    pub awaiting: BTreeSet<String>,
    /// Each host `yardd` alerted on as down past `host_alert_secs`, with
    /// the `down_since` it alerted for, so each time it goes down alerts
    /// once.
    #[serde(skip)]
    pub(crate) down_alerted: HashMap<String, i64>,
    /// The refusal each host's open down card was last told of (t-719): a
    /// worker refused after the card opened adds its reason to the card once.
    #[serde(skip)]
    pub(crate) down_refused: HashMap<String, String>,
    /// The jobs whose stop failed, by key, with their tickets: each keeps
    /// its build slot and is stopped again on every tick until it stops,
    /// whatever the ticket's state. No pass over the ticket starts meanwhile.
    #[serde(skip)]
    pub unstopped: BTreeMap<String, TicketId>,
    /// The last failed stop of each job in `unstopped`, by key (t-888):
    /// `yard status` lists them. An entry whose key left `unstopped` is
    /// stale and not shown.
    #[serde(skip)]
    pub(crate) stuck_stops: BTreeMap<String, StuckStop>,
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
    pub(crate) unplaced: std::collections::BTreeMap<TicketId, (String, String)>,
    /// Tickets logged as unplaced in this run of yardd: each is logged once.
    #[serde(skip)]
    pub(crate) unplaced_logged: BTreeSet<TicketId>,
    /// The Apps whose key yardd found at startup: `agents`, `reviewer`.
    /// `yard doctor` reads them from the status.
    pub(crate) keys: Vec<String>,
    /// Tickets whose `host:<name>:harness` wait ended on a tick, and whose
    /// pass has not started since: their admission checks the lane cap as a
    /// ticket's start does. Memory only.
    #[serde(skip)]
    pub(crate) harness_resumed: BTreeSet<TicketId>,
    /// Tickets running where their host's own work waits, which another host
    /// would take: each pass starts no further job, so the dispatcher can
    /// move it (parks.md section 3). Set by each tick. Memory only.
    #[serde(skip)]
    pub(crate) yielding: BTreeSet<TicketId>,
    /// The repos with a ticket waiting for a lane, each with a host it could
    /// start on: a repo's
    /// held lanes on a host are lent while it is not here for that host
    /// (repos.md section 5, "Lanes held for a repo"). Set by each tick's
    /// launch, before it admits. Memory only.
    #[serde(skip)]
    pub(crate) lane_wanted: BTreeSet<(String, String)>,
    /// The repos with a ticket ready to start, which `started_limit` keeps
    /// their minimum places for (order.md section 3). Set with `lane_wanted`.
    /// Memory only.
    #[serde(skip)]
    pub(crate) place_wanted: BTreeSet<String>,
    /// The `NoModel` wait each ticket's last pass ended in, so it is told to
    /// the operator once, not on every pass.
    #[serde(skip)]
    pub(crate) no_model: HashMap<TicketId, String>,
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
    pub(crate) fn release_held(&self, repo: &str) -> bool {
        matches!(
            self.release.get(repo),
            Some(hold::Release::Unread | hold::Release::Red(_))
        )
    }

    /// The run that holds `repo`'s merges, while its release run is red.
    pub(crate) fn release_red(&self, repo: &str) -> Option<&hold::RedRun> {
        match self.release.get(repo) {
            Some(hold::Release::Red(run)) => Some(run),
            _ => None,
        }
    }

    /// Whether launching is paused for `repo`'s tickets: the global pause,
    /// or the repo's own.
    pub(crate) fn launch_paused(&self, repo: &str) -> bool {
        self.paused || self.paused_repos.contains_key(repo) || self.access_only_repos.contains(repo)
    }

    /// The repos paused on their own as `yard status` and `/api/system`
    /// give them: `{repo, by, since, reason}` each, read only on the
    /// console (settings.md, "A pause for one repo").
    pub(crate) fn paused_repos_json(&self) -> Vec<serde_json::Value> {
        let row = |(repo, pause): (&String, &crate::store::Pause)| {
            serde_json::json!({
                "repo": repo, "by": pause.by, "since": pause.since.0, "reason": pause.reason,
            })
        };
        self.paused_repos.iter().map(row).collect()
    }

    /// Store a pause of `repo` for `by`, holding `reason`, in one
    /// transaction with `post` (`None` for a repeat that changes nothing),
    /// then update this process's copy of it. A second pause replaces who and why and keeps
    /// the first one's time.
    pub(crate) fn pause_repo_stored(
        &mut self,
        store: &Store,
        repo: &str,
        by: String,
        reason: Option<String>,
        now: crate::types::Timestamp,
        post: Option<&str>,
    ) -> Result<(), StoreError> {
        let since = self.paused_repos.get(repo).map_or(now, |held| held.since);
        let pause = crate::store::Pause { by, reason, since };
        store.joined(|| {
            if let Some(line) = post {
                store.action_post(&pause.by, None, line)?;
            }
            store.set_repo_pause(repo, &pause)
        })?;
        self.paused_repos.insert(repo.to_string(), pause);
        Ok(())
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
    pub(crate) fn pause_since(&self, now: crate::types::Timestamp) -> crate::types::Timestamp {
        self.paused_since.filter(|_| self.paused).unwrap_or(now)
    }

    /// Store a pause for `by`, holding `reason`, in one transaction with
    /// `post` (the action post saying so, `None` for a repeat that changes
    /// nothing), then pause launching: the stored pause is what a restarted
    /// `yardd` starts paused with. A failure leaves both the store and
    /// memory as they were.
    pub(crate) fn pause_stored(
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
    pub(crate) fn restore_pause(&mut self, store: &Store) -> Result<(), StoreError> {
        if let Some(pause) = store.pause()? {
            self.pause(pause.by, pause.reason, pause.since);
        }
        self.paused_repos = store.repo_pauses()?;
        Ok(())
    }
}

impl Shared {
    /// Note whether a rented host rests.
    pub(crate) fn rest(&self, host: &str, rests: bool) {
        let mut resting = self.resting.lock().unwrap_or_else(|e| e.into_inner());
        match rests {
            true => resting.insert(host.to_string()),
            false => resting.remove(host),
        };
    }

    /// The hours of a host a new ticket of `repo` is taken to need, counted
    /// again once another of its tickets has closed.
    pub(crate) fn host_hours(&self, store: &Store, repo: &str) -> Result<f64, StoreError> {
        let closed = store.last_closed(repo)?;
        let mut kept = self.host_hours.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((of, hours)) = kept.get(repo)
            && *of == closed
        {
            return Ok(*hours);
        }
        let hours = store.host_hours(&closed)?;
        kept.insert(repo.to_string(), (closed, hours));
        Ok(hours)
    }

    /// Whether a rented host rests.
    pub(crate) fn rests(&self, host: &str) -> bool {
        let resting = self.resting.lock().unwrap_or_else(|e| e.into_inner());
        resting.contains(host)
    }

    /// Add the requests counted since the last call to today's tallies; what
    /// cannot be written is kept for the next one.
    pub(crate) fn save_request_tallies(&self, store: &Store) -> Result<(), StoreError> {
        let tallies = self.requests.take_unsaved();
        store.add_request_tallies(&tallies).inspect_err(|_| {
            self.requests.keep_unsaved(tallies);
        })
    }

    /// Holds every role's account still for a start: take it before reading
    /// the config the start goes by.
    pub(crate) fn hold_accounts(&self) -> RwLockReadGuard<'_, ()> {
        self.accounts
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// [`Shared::hold_accounts`] for a start that already holds `config`:
    /// `None` when a reload has since changed a role's account or runner.
    pub(crate) fn admit_accounts(
        &self,
        config: &Config,
        live: &Live,
    ) -> Option<RwLockReadGuard<'_, ()>> {
        use crate::ports::job_runner::role::accounts;
        let held = self.hold_accounts();
        let now = live.get();
        (accounts(config) == accounts(&now) && config.role_machines() == now.role_machines())
            .then_some(held)
    }

    /// The reload's side of [`Shared::hold_accounts`].
    pub(crate) fn change_accounts(&self) -> RwLockWriteGuard<'_, ()> {
        #[cfg(test)]
        if let Err(std::sync::TryLockError::WouldBlock) = self.accounts.try_write()
            && let Some(told) = self
                .accounts_waiting
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_ref()
        {
            let _ = told.send("waiting");
        }
        self.accounts
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[cfg(test)]
    pub(crate) fn tell_when_accounts_wait(&self, told: std::sync::mpsc::Sender<&'static str>) {
        *self
            .accounts_waiting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(told);
    }

    /// Take `noting`.
    pub(crate) fn hold_notes(&self) -> std::sync::MutexGuard<'_, ()> {
        #[cfg(test)]
        if let Err(std::sync::TryLockError::WouldBlock) = self.noting.try_lock()
            && let Some(told) = self
                .noting_waits
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_ref()
        {
            let _ = told.send("waiting");
        }
        self.noting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[cfg(test)]
    pub(crate) fn tell_when_notes_wait(&self, told: std::sync::mpsc::Sender<&'static str>) {
        *self
            .noting_waits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(told);
    }

    pub fn new(build_cap: u32) -> Shared {
        let work = Arc::<work_log::WorkLog>::default();
        Shared {
            milestones_told: Default::default(),
            state: Mutex::new(State::default()),
            admission: Mutex::new(()),
            noting: Mutex::new(()),
            #[cfg(test)]
            noting_waits: Mutex::new(None),
            accounts: RwLock::new(()),
            #[cfg(test)]
            accounts_waiting: Mutex::new(None),
            starts: Starts::default(),
            slots: Mutex::new(HashMap::new()),
            holds: Mutex::new(None),
            first_cap: build_cap,
            caps: Mutex::new(()),
            disk: Mutex::new(()),
            workers: Arc::new(Workers::default()),
            sizes: slot::SlotSizes::default(),
            sweeps: Default::default(),
            waits: AtomicUsize::new(0),
            requests: requests::Requests::noting(work.clone()),
            work,
            heavy: console::heavy::Reads::default(),
            places: console::places::Places::default(),
            pages: console::pages::Figures::default(),
            tokens: TokenCache::default(),
            helpers: deploy::Helpers::default(),
            read_local_gauges: std::sync::atomic::AtomicBool::new(false),
            renting: std::sync::atomic::AtomicBool::new(machines::asks::READY),
            push: Arc::default(),
            drops: drops::Drops::default(),
            wake: Arc::new(dispatcher::Wake::default()),
            skills_wake: Arc::default(),
            resting: Mutex::default(),
            host_hours: Mutex::default(),
            tick: dispatcher::TickProgress::default(),
            backups: dispatcher::BackupRuns::default(),
            issue_turns: Mutex::new(HashMap::new()),
            issue_sync_idle: Mutex::new(HashMap::new()),
        }
    }

    /// Run `poll`, a poll of `repo`'s issues, once no import of them runs.
    /// `poll` is given what it asks before each issue: whether launching is
    /// still on for `repo`.
    pub(crate) fn polling<T>(&self, repo: &str, poll: impl FnOnce(&dyn Fn() -> bool) -> T) -> T {
        self.in_issue_turn(repo, || poll(&|| !self.lock().launch_paused(repo)))
    }

    /// Run `import`, an import of `repo`'s issues, once no poll of them runs.
    /// A pause stops a running poll at its next issue, so an import given
    /// while paused does not wait for the rest of its listing. `import` must
    /// read the config itself: the wait may outlast a change to it.
    pub(crate) fn importing<T>(&self, repo: &str, import: impl FnOnce() -> T) -> T {
        self.in_issue_turn(repo, import)
    }

    /// Whether a poll or an import of `repo` runs now.
    #[cfg(test)]
    pub(crate) fn issue_turn_held(&self, repo: &str) -> bool {
        let turns = self.issue_turns.lock().unwrap();
        turns.get(repo).is_some_and(|turn| turn.try_lock().is_err())
    }

    /// Run `tell`, which tells GitHub of `repo`'s finished milestones, with
    /// what it was last told. One runs at a time for a repo, so a pass that
    /// read the tickets earlier cannot write over a later one.
    pub fn retiring<T>(&self, repo: &str, tell: impl FnOnce(&mut crate::sync::Told) -> T) -> T {
        let told = {
            let mut repos = self
                .milestones_told
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            repos.entry(repo.to_string()).or_default().clone()
        };
        let mut told = told
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        tell(&mut told)
    }

    fn in_issue_turn<T>(&self, repo: &str, run: impl FnOnce() -> T) -> T {
        let turn = {
            let mut turns = self
                .issue_turns
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            turns.entry(repo.to_string()).or_default().clone()
        };
        let _held = turn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        run()
    }

    /// Have the dispatcher read this process's own disks and memory for each
    /// host that runs in it.
    pub(crate) fn read_local_gauges(&self) {
        self.read_local_gauges
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub(crate) fn renting(&self) -> bool {
        self.renting.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(crate) fn stop_renting(&self) {
        self.renting
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }

    pub(crate) fn reads_local_gauges(&self) -> bool {
        self.read_local_gauges
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The job under `key` stopped: it leaves `unstopped`.
    pub(crate) fn stopped(&self, key: &str) {
        let mut state = self.lock();
        state.unstopped.remove(key);
        state.stuck_stops.remove(key);
    }

    /// A stop of the job under `key` failed with `error`: it goes into
    /// `unstopped`, and `yard status` lists it from the first failure on.
    pub(crate) fn stop_failed(
        &self,
        key: String,
        ticket: TicketId,
        host: &str,
        error: &dyn std::fmt::Display,
        now: crate::types::Timestamp,
    ) {
        let mut state = self.lock();
        let since = state.stuck_stops.get(&key).map_or(now, |stuck| stuck.since);
        state.stuck_stops.insert(
            key.clone(),
            StuckStop {
                host: host.to_string(),
                error: error.to_string(),
                since,
            },
        );
        state.unstopped.insert(key, ticket);
    }

    /// The state if no one holds it now, for a test that checks the lock is
    /// held across a read.
    #[cfg(test)]
    pub(crate) fn try_lock(&self) -> Option<MutexGuard<'_, State>> {
        self.state.try_lock().ok()
    }

    /// Take `key` out of every host's build queue for good
    /// ([`gate::BuildSlots::withdraw`]); whether a slot is held under it.
    pub(crate) fn withdraw_build(&self, key: &str) -> bool {
        let slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        slots.values().fold(false, |held, slots| {
            slots.withdraw(key);
            held || slots.number(key).is_some()
        })
    }

    /// Free every slot, on any host, held for the job under `key`, which has
    /// ended ([`gate::BuildSlots::free_ended`]).
    pub(crate) fn free_ended(&self, key: &str) {
        let slots: Vec<_> = {
            let slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
            slots.values().cloned().collect()
        };
        for slots in slots {
            slots.free_ended(key);
        }
    }

    /// The build slots of `host`.
    pub fn slots(&self, host: &str) -> Arc<BuildSlots> {
        // Read before the slots' lock is taken, so no order of the two locks
        // is set: slots made for a host still awaited hold every take until
        // its holds are restored (t-1230).
        let awaited = self.lock().awaiting.contains(host);
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        let ledger = self.holds.lock().unwrap_or_else(PoisonError::into_inner);
        slots
            .entry(host.to_string())
            .or_insert_with(|| {
                let made = Arc::new(BuildSlots::new(self.first_cap));
                made.set_host(host);
                made.waking(self.wake.clone());
                made.set_restoring(awaited);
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
    pub(crate) fn admission(&self) -> MutexGuard<'_, ()> {
        self.admission
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// What the service runs passes and reads main through. The live one wires
/// the real adapters from the config; tests use the fakes.
/// The lanes' GitHub reads, for a `release:` wait.
pub(crate) struct LaneReleases<'a>(pub(crate) &'a dyn Lanes);

impl crate::conductor::Releases for LaneReleases<'_> {
    type Error = ConductorError;

    fn releases(&self, repo: &str) -> Result<Vec<crate::ports::github::Release>, ConductorError> {
        self.0.releases(repo)
    }

    fn commit_contains(&self, repo: &str, tag: &str, commit: &str) -> Result<bool, ConductorError> {
        self.0.commit_contains(repo, tag, commit)
    }
}

/// The live git and GitHub [`Lanes::move_ports`] gives.
pub(crate) type MovePorts = (Box<dyn Git>, Box<dyn crate::ports::github::GitHub>);

pub trait Lanes: Send + Sync {
    /// Scrub a job's form on its host, using its supervisor's inventory.
    fn scrub_handoff(
        &self,
        _store: &Store,
        _ticket: TicketId,
        _key: &str,
        _form: &str,
    ) -> Result<String, PortError> {
        Err(PortError::Failed {
            port: "job_runner",
            message: "the job's supervisor cannot scrub its handoff".into(),
        })
    }
    /// Run one conductor pass over the ticket on this host, through
    /// [`run_pass`].
    fn pass(&self, ticket: TicketId, shared: &Shared) -> Result<Report, ConductorError>;

    /// List all open ticket PR numbers once per repo refresh. `None` lets
    /// an adapter without a list retain its individual state reads.
    fn ticket_open_prs(
        &self,
        _repo: &str,
    ) -> Result<Option<Vec<crate::types::PrNumber>>, ConductorError> {
        Ok(None)
    }

    /// Read a ticket PR's current GitHub state, when this lane has GitHub.
    fn ticket_pr_state(
        &self,
        _repo: &str,
        _pr: crate::types::PrNumber,
    ) -> Result<Option<crate::ports::github::PrState>, ConductorError> {
        Ok(None)
    }

    /// A ticket PR's head and checks as GitHub shows them, when this lane
    /// has GitHub.
    fn ticket_pr_snapshot(
        &self,
        _repo: &str,
        _pr: crate::types::PrNumber,
    ) -> Result<Option<crate::ports::github::PrSnapshot>, ConductorError> {
        Ok(None)
    }

    /// Where main has passed since each of `shas`
    /// ([`crate::conductor::main_since`]).
    fn main_since(
        &self,
        _repo: &str,
        _shas: &[&str],
        _counted: &[String],
    ) -> Result<Vec<MainSince>, ConductorError> {
        Err(ConductorError::Port(PortError::NotImplemented {
            port: "github",
            operation: "main_since",
        }))
    }

    /// One workflow run by id, for a `run:` wait; `None` when GitHub has no
    /// such run.
    fn workflow_run(
        &self,
        _repo: &str,
        _run: i64,
    ) -> Result<Option<crate::ports::github::WorkflowRun>, ConductorError> {
        Err(ConductorError::Port(PortError::NotImplemented {
            port: "github",
            operation: "workflow_run",
        }))
    }

    /// A repo's published releases, for a `release:` wait.
    fn releases(&self, _repo: &str) -> Result<Vec<crate::ports::github::Release>, ConductorError> {
        Err(ConductorError::Port(PortError::NotImplemented {
            port: "github",
            operation: "releases",
        }))
    }

    /// Whether the tag's history holds the commit, for a `release:` wait.
    fn commit_contains(
        &self,
        _repo: &str,
        _tag: &str,
        _commit: &str,
    ) -> Result<bool, ConductorError> {
        Err(ConductorError::Port(PortError::NotImplemented {
            port: "github",
            operation: "commit_contains",
        }))
    }

    /// One main reading shared by colour, failed-check details and alerts.
    fn main_reading(&self, repo: &str) -> crate::ports::github::MainReading {
        let port = |error: ConductorError| PortError::Failed {
            port: "github",
            message: error.to_string(),
        };
        crate::ports::github::MainReading {
            head: Ok(None),
            ci: self.main_ci(repo).map_err(port),
            failed: self.main_failed(repo).map_err(port),
            finished: self.main_finished_run(repo).map_err(port),
        }
    }

    /// CI on the head of the repo's base branch.
    fn main_ci(&self, repo: &str) -> Result<BaseCi, ConductorError>;

    /// Whether the repo allows GitHub's auto-merge, as `yard review
    /// trust-on` reads it (identities.md, the amendment of 2026-12-06). An
    /// implementation that cannot read it answers an error, never "off".
    /// Main's red run for its fix ticket (pipeline.md section 5), unless
    /// `filed` says its head was. None where it cannot be read.
    /// Main's fix uses the same pinned head and failed checks, when supplied.
    /// Adapters without a shared snapshot retain their own coherent read.
    fn main_run_from(
        &self,
        repo: &str,
        counted: &[String],
        filed: &dispatcher::Filed<'_>,
        _reading: &crate::ports::github::MainReading,
    ) -> Result<Option<MainRun>, ConductorError> {
        self.main_run(repo, counted, filed)
    }

    fn main_run(
        &self,
        _: &str,
        _: &[String],
        _: &dispatcher::Filed<'_>,
    ) -> Result<Option<MainRun>, ConductorError> {
        Ok(None)
    }

    fn allows_auto_merge(&self, repo: &str) -> Result<bool, ConductorError> {
        Err(ConductorError::Port(PortError::Failed {
            port: "github",
            message: format!("cannot read whether {repo} allows auto-merge here"),
        }))
    }

    /// The newest finished push run for outside-main alerts, separately
    /// from the head-based main-colour read.
    fn main_finished_run(
        &self,
        _repo: &str,
    ) -> Result<Vec<crate::ports::github::FinishedMainRun>, ConductorError> {
        Ok(Vec::new())
    }

    /// The failed checks on the head of the repo's base branch, named in
    /// the alert of a red main. None where they cannot be read.
    fn main_failed(&self, _repo: &str) -> Result<Vec<Check>, ConductorError> {
        Ok(Vec::new())
    }

    /// Post `yard/ci` on `repo`'s open PRs no ticket owns
    /// (`crate::conductor::hand_verdicts`). Lanes with no GitHub post none.
    fn hand_verdicts(
        &self,
        _store: &Store,
        _settings: &crate::conductor::settings::Settings<'_>,
        _repo: &str,
    ) -> Result<Vec<crate::conductor::HandVerdict>, ConductorError> {
        Ok(Vec::new())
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
    /// write yard's side to GitHub. A poll takes its turn with the repo's
    /// import and stops when launching is paused ([`Shared::polling`]).
    /// Lanes with no GitHub sync nothing.
    fn sync_issues(
        &self,
        _repo: &str,
        _poll: bool,
        _shared: &Shared,
    ) -> Result<(), ConductorError> {
        Ok(())
    }

    /// Free the build slot of each check that has ended with no pass of its
    /// ticket running to read it (contracts.md, the merge step). Lanes that
    /// start no job of their own have none. Called by the dispatcher's tick,
    /// so no pass starts meanwhile.
    fn free_ended_checks(&self, _shared: &Shared) -> Result<(), ServiceError> {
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

    /// Remove `ticket`'s worktree of `repo` on `host`, which the ticket was
    /// moved off (parks.md section 3, Moved after a lane wait), or where a
    /// host check of the closed ticket left one (repos.md section 2): through the
    /// host's worker when it has one. Lanes with no worktrees have none to
    /// remove.
    fn remove_worktree(
        &self,
        _host: &str,
        _repo: &str,
        _ticket: TicketId,
    ) -> Result<(), PortError> {
        Ok(())
    }

    /// Remove `ticket`'s scratch checkout of `repo` on `host`, and nothing of
    /// its own worktree: for a returned ticket, which keeps that where it is
    /// placed (repos.md section 2).
    fn remove_scratch_checkout(
        &self,
        _host: &str,
        _repo: &str,
        _ticket: TicketId,
    ) -> Result<(), PortError> {
        Ok(())
    }

    /// Stop the ticket's job started under `key` on this host, through the
    /// runner its passes use, and return once it no longer runs:
    /// [`crate::cli::JobStop::Gone`] when the host had no such job.
    fn stop_job(&self, ticket: TicketId, key: &str) -> Result<crate::cli::JobStop, ConductorError> {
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

    /// The service host's git for edit jobs, including their finish and
    /// cleanup retries. Live adapters use the same host as activation jobs.
    fn edit_git(&self, repo: &str) -> Result<Box<dyn crate::ports::git::Git>, ConductorError> {
        self.move_ports(repo).map(|(git, _)| git)
    }

    /// Whether `host` can run no harness entry of `ticket`'s `kind` job at
    /// `tier` under the ticket's `not-harness` marks now (D-164-1), read the
    /// way a pick reads it. Lanes with no job runner refuse no harness, so
    /// there is no gap; `None` is a read that failed, which no caller takes
    /// for a fit.
    fn harness_gap(
        &self,
        _store: &Store,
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
        store: &Store,
        ticket: TicketId,
        host: &str,
        kind: crate::ports::job_runner::JobKind,
        tier: crate::types::Tier,
        quota: &crate::ports::job_runner::QuotaView,
    ) -> Option<crate::ports::job_runner::Pick> {
        self.pick(store, ticket, host, kind, tier, quota)
    }

    /// The pick `host` makes for `ticket`'s `kind` job at `tier` with the
    /// quota readings `quota`, read as the job reads it: the list, the
    /// host's harness refusals, the ticket's `not-harness` marks and quota.
    /// `None` where it cannot be read: lanes with no job runner, or one that
    /// fails.
    fn pick(
        &self,
        _store: &Store,
        _ticket: TicketId,
        _host: &str,
        _kind: crate::ports::job_runner::JobKind,
        _tier: crate::types::Tier,
        _quota: &crate::ports::job_runner::QuotaView,
    ) -> Option<crate::ports::job_runner::Pick> {
        None
    }

    /// Give a queued message its durable store send ID. Remote role adapters
    /// reconcile retries; other runners keep their existing send behaviour.
    fn send_durable(
        &self,
        ticket: Option<TicketId>,
        job: &crate::ports::job_runner::JobHandle,
        delivery: i64,
        text: &str,
    ) -> Result<harness::Sent, PortError> {
        let _ = delivery;
        self.send(ticket, job, text)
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

    /// A `yard job run --slot` helper's place on `host`
    /// (`docs/design/harness.md`, section 1): a fresh detached checkout of
    /// `commit` of `repo` named by `ticket` ([`crate::activations::slot_checkout`]),
    /// removed by [`Lanes::remove_scratch_checkout`], and `host`'s job
    /// runner. Lanes that start no job have none.
    fn slot_helper_place(
        &self,
        host: &str,
        repo: &str,
        ticket: TicketId,
        commit: &crate::types::CommitSha,
    ) -> Result<(std::path::PathBuf, Box<dyn JobRunner>), PortError> {
        let _ = (host, repo, ticket, commit);
        Err(PortError::Failed {
            port: "job_runner",
            message: "this yardd runs no jobs, so places no helper job".to_string(),
        })
    }

    /// The head of `repo`'s base branch on GitHub, which a `--slot` helper's
    /// worktree checks out. `None` for lanes with no GitHub.
    fn base_head(&self, repo: &str) -> Result<Option<crate::types::CommitSha>, PortError> {
        let _ = repo;
        Ok(None)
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

    /// Whether `head` holds `commit` in its history, asked of the service
    /// host's clone of `repo`. Lanes with no git know of none.
    fn head_holds(
        &self,
        _repo: &str,
        _commit: &crate::types::CommitSha,
        _head: &crate::types::CommitSha,
    ) -> Result<bool, ConductorError> {
        Ok(false)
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

    /// Check a stored call against the job host's Claude transcript, returning
    /// only a verified, redacted command. The service selects all arguments.
    fn recover_denial(
        &self,
        _host: &str,
        _session: &str,
        _stored: serde_json::Value,
        _rules: serde_json::Value,
    ) -> Result<serde_json::Value, ConductorError> {
        Err(ConductorError::Port(PortError::Failed {
            port: "job_runner",
            message: "this yardd cannot read the job's transcript".into(),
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

    /// The files directly in `dir` on `repo`'s base branch, read in this
    /// box's own clone after a fetch (the quarantine read, t-1228).
    fn base_dir(
        &self,
        repo: &str,
        dir: &str,
    ) -> Result<Vec<crate::ports::git::DirFile>, ConductorError> {
        let _ = (repo, dir);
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

    /// Which of `paths` differ between the commits `from` and `to` of
    /// `repo`, read in this box's own clone after a fetch
    /// (`yard deploy start`).
    fn paths_between(
        &self,
        repo: &str,
        from: &str,
        to: &str,
        paths: &[&str],
    ) -> Result<Vec<String>, ConductorError> {
        let _ = (repo, from, to, paths);
        Err(ConductorError::Port(PortError::Failed {
            port: "git",
            message: "this yardd has no git, so cannot compare two commits".to_string(),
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

#[cfg(test)]
mod tests;
