//! One conductor pass, and the jobs yardd reserves or stops around it.

use crate::StoreConfig;
use crate::ports::github::redact::RedactorConfig;

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use crate::conductor::{Conductor, ConductorError, Report};
use crate::config::Config;
use crate::dispatcher::{self};
use crate::ports::PortError;
use crate::ports::git::Git;
use crate::ports::github::GitHub;
use crate::ports::github::redact::{Redacting, Redactor};
use crate::ports::job_runner::{
    JobHandle, JobKind, JobResult, JobRunner, JobSpec, JobState, LaneToken, Pick, SessionStop,
    Usage,
};
use crate::store::{LOST_ON_REGISTER, NOT_STARTED, Store, StoreError, UnfinishedJob};
use crate::types::TicketId;
use crate::worker::protocol::{JobDirState, JobEntry};

use gate::Gated;
mod settings;
use hold::HoldMerges;
use settings::Settings;

use super::*;

/// The ports one pass runs with.
pub struct Ports<'a> {
    pub store: &'a Store,
    pub code_host: &'a dyn GitHub,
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
    run_pass_reaching(ports, config, live, shared, host, ticket, None)
}

/// `host`'s git and job runner, for a host check run there from a pass on
/// another host; an error when `host` is not in the fleet or its worker
/// does not answer.
pub type HostPorts<'a> = &'a dyn Fn(&str) -> Result<OnHost, PortError>;

/// A host's git and job runner, as [`HostPorts`] gives them.
pub(crate) type OnHost = (Box<dyn Git>, Box<dyn JobRunner>);

/// [`run_pass_on`], with `hosts` the other hosts its repo's host checks
/// run on (repos.md section 2); `None` where the pass reaches none, and a
/// ticket a host check is due on waits for yardd.
pub fn run_pass_reaching(
    ports: Ports<'_>,
    config: &Config,
    live: Option<&crate::config::Live>,
    shared: &Shared,
    host: &str,
    ticket: TicketId,
    hosts: Option<HostPorts<'_>>,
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
        code_host: ports.code_host,
        redactor: &redactor,
        failed: &|| store.remover_failed(),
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
        code_host: &redacted,
        shared,
        wait: Duration::from_secs(config.service.wait_secs),
        pass: Some((ports.store, ticket)),
        red_main_holds: &red_main_holds,
    };
    let row = ports.store.ticket(ticket)?;
    // A direct command of another build may have marked it since the tick.
    ports.store.fill_states()?;
    let repo = row.repo.clone();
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
    let paused = || {
        let now = live.map(crate::config::Live::get);
        let access_only = now
            .as_deref()
            .unwrap_or(config)
            .repos
            .get(&repo)
            .is_some_and(|settings| settings.access_only);
        if access_only {
            Some(format!("{repo}: access_only"))
        } else {
            shared
                .lock()
                .paused_repos
                .contains_key(&repo)
                .then(|| repo.clone())
        }
    };
    let rental = check_machines::rental_of(config);
    let remote = rental
        .as_ref()
        .and_then(|rental| check_machines::Remote::of(config, &repo, rental, ports.git));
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
        paused: &paused,
        host_check: None,
        remote: remote.as_ref(),
    };
    let others = hosts.map(|ports_of| Others {
        store: ports.store,
        config,
        live,
        shared,
        held_by: &held_by,
        need: &need,
        ports_of,
        paused: &paused,
    });
    // The hosts this ticket may be marked for, as `yard ticket mark` reads
    // them, for a diagnosis that names one (review-rounds.md, section 2c).
    // They depend on which workers are connected and what each lists, which
    // change during a pass, so they are read again on every use.
    let hosts = Settings {
        config,
        live,
        shared,
        row: &row,
    };
    let read_hosts = || hosts.read();
    let started = crate::config::shared_copy(config);
    let now = Fresh::new(live, ports.store, started.clone());
    let fresh = || now.get();
    let retake = || crate::dispatcher::take_lane_back(ports.store, &now.get(), shared, ticket);
    let conductor = Conductor {
        told_main_red: Default::default(),
        store: ports.store,
        code_host: &github,
        jobs: &jobs,
        git: ports.git,
        holder: held_by.clone(),
        host: host.to_string(),
        passes: config.jobs.state.join("passes"),
        repo: repo.clone(),
        config: started.clone(),
        fresh: live.is_some().then_some(&fresh),
        hosts: Some(&read_hosts),
        others: others
            .as_ref()
            .map(|others| others as &dyn crate::conductor::OtherHosts),
        retake: Some(&retake),
    };
    conductor.run(ticket)
}

/// The hosts a pass reaches for its host checks, each check job under that
/// host's build slots and caps, ahead of builds (worker.md section 6).
struct Others<'a> {
    store: &'a Store,
    config: &'a Config,
    live: Option<&'a crate::config::Live>,
    shared: &'a Shared,
    held_by: &'a str,
    need: &'a dyn Fn(TicketId) -> gate::Need,
    ports_of: HostPorts<'a>,
    paused: &'a dyn Fn() -> Option<String>,
}

impl crate::conductor::OtherHosts for Others<'_> {
    /// The dispatcher noted the ticket, it has no job to finish, and its
    /// move would give no work up.
    fn yields(&self, ticket: TicketId) -> Result<bool, StoreError> {
        if !self.shared.lock().yielding.contains(&ticket)
            || !self.store.unfinished_jobs(ticket)?.is_empty()
        {
            return Ok(false);
        }
        let Some(from) = self.store.placed_on(ticket)? else {
            return Ok(false);
        };
        let saved = self.store.lane_move_saved(ticket, &from)?;
        Ok(matches!(saved, crate::store::LaneMove::Ready))
    }

    fn hold_notes(&self) -> Option<std::sync::MutexGuard<'_, ()>> {
        Some(self.shared.hold_notes())
    }

    fn in_fleet(&self, host: &str) -> bool {
        self.config.hosts.contains_key(host)
    }

    fn on_host(
        &self,
        host: &str,
        check: &str,
        run: &mut dyn FnMut(&dyn Git, &dyn JobRunner),
    ) -> Result<(), PortError> {
        let (git, jobs) = (self.ports_of)(host)?;
        let slots = self.shared.slots(host);
        let apply_caps = || admit_caps(self.store, self.live, self.config, self.shared, host);
        let clear_one = |ticket: TicketId, paths: Option<&[String]>| {
            let repo = self.store.ticket(ticket).map_err(|e| e.to_string())?.repo;
            git.clear_build(&repo, ticket, paths)
                .map_err(|e| e.to_string())
        };
        let clear = || {
            dispatcher::builds::Clearing {
                store: self.store,
                config: self.config,
                shared: self.shared,
                clear: &clear_one,
            }
            .low_disk(host);
        };
        let gated = Gated {
            jobs: &*jobs,
            slots: &slots,
            review_slots: None,
            starts: &self.shared.starts,
            apply_caps: &apply_caps,
            clear: &clear,
            need: self.need,
            store: self.store,
            holder: self.held_by,
            lease: self.config.lease(),
            queue: self.config.lease() / 2,
            retry: Duration::from_secs(self.config.service.wait_secs),
            spend_factor: self.config.limits.spend_factor,
            paused: self.paused,
            host_check: Some((check, host)),
            remote: None,
        };
        run(&*git, &gated);
        Ok(())
    }
}

/// The config in force now, for a pass that reads it fresh: the file as
/// last loaded with the stored `yard set` values over it, made again only
/// when either changed. With no live file, or when the store cannot say,
/// the config the pass started on.
pub(crate) struct Fresh<'a> {
    live: Option<&'a crate::config::Live>,
    store: &'a Store,
    started: Arc<Config>,
    seen: std::cell::RefCell<Option<Seen>>,
}

type Seen = (Arc<Config>, Vec<crate::store::SettingRow>, Arc<Config>);

impl<'a> Fresh<'a> {
    pub(crate) fn new(
        live: Option<&'a crate::config::Live>,
        store: &'a Store,
        started: Arc<Config>,
    ) -> Fresh<'a> {
        Fresh {
            live,
            store,
            started,
            seen: std::cell::RefCell::default(),
        }
    }

    pub(crate) fn get(&self) -> Arc<Config> {
        let Some(live) = self.live else {
            return self.started.clone();
        };
        let file = live.get();
        let made = || {
            crate::conductor::settings::in_force(&file, self.store)
                .unwrap_or_else(|_| self.started.clone())
        };
        let Ok(rows) = self.store.settings() else {
            return made();
        };
        let mut seen = self.seen.borrow_mut();
        match seen.as_ref() {
            Some((was, read, held)) if Arc::ptr_eq(was, &file) && *read == rows => held.clone(),
            _ => {
                let now = made();
                *seen = Some((file.clone(), rows, now.clone()));
                now
            }
        }
    }
}

/// What each admission of a pass does first: set `host`'s caps from the
/// config in force now (`live`), or from `started` where there is none, so
/// a reload that lowers a ceiling is not undone by a pass that began before
/// it.
pub(super) fn admit_caps(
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
    let kept = restore_run_holds(store, config, host, slots, guards)?;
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
    for job in store.unfinished_jobs_placed_on(host)? {
        // A job sent to the review worker is its, not this host's: the pass
        // that waits on it finds it there. One started here before trust is
        // recovered here, and the pass discards it.
        if job.to_review_worker {
            continue;
        }
        // One on a check machine holds no slot here, and the ticket's pass
        // goes on with it. A stopped ticket has no pass: the sweep of failed
        // stops ends its run.
        if store.check_machine_run(&job.key)?.is_some() {
            if store.kept_stop(job.ticket)?.is_some() {
                let error = PortError::Failed {
                    port: "check machine",
                    message: "its ticket stopped while its check ran on a machine".into(),
                };
                shared.stop_failed(job.key, job.ticket, host, &error, store.now());
            }
            continue;
        }
        let ended = if store.kept_stop(job.ticket)?.is_some() {
            STOPPED
        } else if lost(&job.key)
            || (listed.is_none()
                && (jobs.supervisor_gone(&job.key)
                    || jobs.recorded_lost(&JobHandle(job.key.clone()))))
        {
            // The worker confirmed that its supervisor is gone. Stop under
            // the key to clean up its descendants before releasing the slot.
            match slots.stop(jobs, &job.key) {
                Ok(()) => {
                    store.end_job_unfenced(
                        &job.key,
                        crate::store::LOST_UNREAD,
                        (None, Usage::default()),
                    )?;
                    shared.stopped(&job.key);
                }
                Err(error) => {
                    if gate::takes_a_slot(job.kind) {
                        slots.reserve_numbered(&job.key, None, need(&job)?, slot(&job));
                    }
                    if gate::takes_a_job(job.kind) {
                        slots.reserve_job(&job.key, None, ask(&job)?);
                    }
                    shared.stop_failed(job.key, job.ticket, host, &error, store.now());
                }
            }
            continue;
        } else if let Some(handle) = find(&job.key)? {
            if job.kind == JobKind::Check
                && let Some(number) = jobs.test_slot_of(&handle)
            {
                // Its build slot was freed when its build passed: it holds
                // a test slot, and the promise it made for it.
                slots.restore_test(&handle, &job.key, number, need(&job)?);
            } else if job.kind == JobKind::Check && jobs.awaits_test(&handle) {
                // Its build passed and its tests wait for a test slot.
                slots.mark_split(&handle, &job.key, need(&job)?);
            } else if gate::takes_a_slot(job.kind) {
                slots.reserve_numbered(&job.key, Some(&handle), need(&job)?, slot(&job));
            }
            if gate::takes_a_job(job.kind) {
                slots.reserve_job(&job.key, Some(&handle), ask(&job)?);
            }
            continue;
        } else if job.handle.is_some() {
            crate::store::LOST_UNREAD
        } else {
            &restarted
        };
        match slots.stop(jobs, &job.key).and_then(|()| {
            if ended == crate::store::LOST_UNREAD {
                Ok((None, Usage::default()))
            } else {
                store.heed_remover(spent_by(jobs, &job))
            }
        }) {
            Ok(spent) => {
                store.end_job_unfenced(&job.key, ended, spent)?;
                shared.stopped(&job.key);
            }
            Err(error) => {
                eprintln!("yardd: stopping {}'s job {}: {error}", job.ticket, job.key);
                if gate::takes_a_slot(job.kind) {
                    slots.reserve_numbered(&job.key, None, need(&job)?, slot(&job));
                }
                if gate::takes_a_job(job.kind) {
                    slots.reserve_job(&job.key, None, ask(&job)?);
                }
                shared.stop_failed(job.key, job.ticket, host, &error, store.now());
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
    // Every hold from before the restart is reserved: takes on the host may
    // be given slots now (t-1230).
    slots.set_restoring(false);
    Ok(())
}

/// `end_lost_jobs` on a registration of `host` after its first, telling
/// each job it ended. A failure is returned, so the registration is
/// refused and the worker registers again: a job left running would loop its
/// ticket for as long as the worker stays connected.
pub(super) fn end_lost(
    config: &Config,
    host: &str,
    shared: &Shared,
    listed: &[JobEntry],
) -> Result<(), StoreError> {
    if shared.lock().awaiting.contains(host) {
        return Ok(());
    }
    let clock = Arc::new(crate::ports::clock::SystemClock);
    let store = Store::open_configured(config, clock)?;
    for key in end_lost_jobs(&store, host, shared, listed)? {
        eprintln!("yardd: {host} registered without job {key}: ended as lost");
    }
    Ok(())
}

/// On a worker host's registration after its first since yardd started,
/// listing `listed`: end as lost each job the store has unfinished there
/// that the worker no longer has, so the ticket's next pass starts a new
/// one with no park and no fix round (worker.md section 5). One with no
/// handle on a claimed ticket is left: a pass may be launching it now.
fn end_lost_jobs(
    store: &Store,
    host: &str,
    shared: &Shared,
    listed: &[JobEntry],
) -> Result<Vec<String>, StoreError> {
    let mut ended = Vec::new();
    for job in store.unfinished_jobs_placed_on(host)? {
        if job.to_review_worker || listed.iter().any(|entry| entry.key == job.key) {
            continue;
        }
        if job.handle.is_none() && store.is_claimed(job.ticket)? {
            continue;
        }
        if store.check_machine_run(&job.key)?.is_some() {
            continue;
        }
        shared.slots(host).free_key(&job.key);
        store.end_job_unfenced(&job.key, LOST_ON_REGISTER, (None, Usage::default()))?;
        shared.stopped(&job.key);
        ended.push(job.key);
    }
    Ok(ended)
}

/// Take up again the slot holds the store kept for `host`, as `slots`' pool
/// holds them, and return them all (repos.md section 3). Shared by a lane
/// host's restart and the review worker's registration.
pub(super) fn restore_run_holds(
    store: &Store,
    config: &Config,
    host: &str,
    slots: &gate::BuildSlots,
    guards: Option<&[String]>,
) -> Result<Vec<crate::store::SlotHold>, StoreError> {
    // The slots the store kept for this host (repos.md section 3). A `yard
    // slot run`'s hold comes back as it was, for as long as its guard may
    // still be running the command: yardd's restart does not free its slot.
    // A check keeps the number it was given, so it keeps its checkout. A hold
    // whose guard has not claimed it keeps its deadline. One past its
    // deadline or its end is dropped unless its guard is still running (one
    // found by its key in `guards`, or, on a host yardd runs, by the pid it
    // claimed with) or, past its end, it recorded its command's group
    // (below). An unclaimed hold whose guard is found running stays
    // unclaimed: the guard has not started its command, so the 30 seconds
    // between build starts run from its real claim, which checks the CPU
    // guard as any first claim does (repos.md section 5). One whose deadline
    // passed while yardd was down gets a fresh one, as the guard is alive.
    // A claimed hold whose command is gone, or past its end with its guard
    // running, is freed by the first tick's sweep (t-848). One past its end
    // that recorded its command's group is expired on its host, which sets
    // its directory aside if a process of the group is left: now on a host
    // yardd runs, by the gate's sweep on a worker's (D-848-5).
    let kept = store.slot_holds(host)?;
    let now_ms = crate::ports::job_runner::remote::now_ms();
    for hold in kept.iter().filter(|hold| hold.key.contains(slot::MARK)) {
        let mut unclaimed_for = hold.claim_by_ms.map(|by| by - now_ms);
        let overdue = unclaimed_for.is_some_and(|left| left <= 0);
        let ended = slot::deadline_passed(config, hold, now_ms, store.now().0);
        if overdue || ended || unclaimed_for.is_some() {
            let seen = guards.is_some_and(|guards| guards.contains(&hold.key))
                || slot::guard_runs(config, host, hold);
            let runs = seen || guards.is_none();
            if !runs && (overdue || ended) {
                // A claimed hold that names its command's group may have left
                // a process of it that its guard file cannot vouch for (an
                // earlier release's, with no identity): its host sets the
                // directory aside before the slot is given again (D-848-5).
                // Here yardd does that now; a worker host's hold is kept with
                // its end for the gate's sweep, which asks the worker and
                // keeps the hold until it confirms.
                let named = ended && hold.claim_by_ms.is_none() && hold.guard_pid.is_some();
                if !named {
                    // Nothing of it runs, so nothing is left to kill: one past
                    // its deadline is recorded as expired, as the sweep does.
                    match ended {
                        true => store.slot_expired(hold, Some(&[]), None)?,
                        false => store.drop_slot_hold(&hold.key)?,
                    }
                    continue;
                }
                let here = slot::runs_here(config, host);
                if let Some(left) = here
                    .then(|| slot::expire_here(config, hold))
                    .flatten()
                    .filter(|left| !left.busy)
                {
                    let aside = left
                        .set_aside
                        .as_ref()
                        .map(|path| path.display().to_string());
                    store.slot_expired(hold, Some(&left.survivors), aside.as_deref())?;
                    continue;
                }
            }
            if runs && overdue {
                let within = i64::try_from(gate::CLAIM_WITHIN.as_millis()).unwrap_or(i64::MAX);
                store.renew_slot_claim(&hold.key, now_ms.saturating_add(within))?;
                unclaimed_for = Some(within);
            }
        }
        // One past its end whose guard runs keeps its end: the first tick
        // expires it (D-848-1), and a restart never moves a deadline on.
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
            test_mem_mb: 0,
            test_disk_gb: 0,
            ..gate::Need::default()
        };
        slots.reserve_numbered(&hold.key, None, need, Some(hold.slot));
        if let Some(left) = unclaimed_for {
            slots.lend(
                &hold.key,
                Duration::from_millis(u64::try_from(left).unwrap_or(0)),
            );
        }
    }
    Ok(kept)
}

/// The review worker's slots as it registers, listing `listed`: a slot for
/// each unfinished job sent to it that it lists, and each kept `yard slot
/// run` hold whose guard may still run, under its number, so yardd's restart
/// gives no other build that slot's directory. A hold nothing took up again
/// is dropped.
pub(super) fn hold_review_jobs(
    store: &Store,
    config: &Config,
    slots: &gate::BuildSlots,
    listed: &[JobEntry],
    guards: Option<&[String]>,
) -> Result<(), ServiceError> {
    let kept = restore_run_holds(store, config, crate::store::REVIEW_WORKER, slots, guards)?;
    for hold in kept.iter().filter(|hold| hold.key.contains(slot::MARK)) {
        if slots.number(&hold.key).is_none() {
            store.drop_slot_hold(&hold.key)?;
        }
    }
    let pending = |entry: &JobEntry| entry.state == JobDirState::Pending;
    for job in store.unfinished_review_jobs()? {
        let Some(entry) = listed.iter().find(|entry| entry.key == job.key) else {
            continue;
        };
        if !gate::takes_a_job(job.kind) || entry.state == JobDirState::Lost {
            continue;
        }
        let handle = (!pending(entry)).then(|| JobHandle(job.key.clone()));
        slots.reserve_job(
            &job.key,
            handle.as_ref(),
            gate::job_ask_of(store, job.ticket)?,
        );
    }
    Ok(())
}

/// What yardd does for each host before it serves: a host whose jobs run in a
/// worker is awaited until its worker registers; any other host has its
/// unfinished jobs reserved or ended by [`reserve_unfinished`]. `local_jobs`
/// gives the runner for the local hosts, and is called only for one. While a
/// deploy is not confirmed a local host is awaited too, until
/// [`reserve_confirmed`].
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
    let deferred = store.unconfirmed_deploy()?.is_some();
    for host in config.hosts.keys() {
        match config.remote(host) || deferred {
            true => {
                shared.lock().awaiting.insert(host.clone());
                // Slots made before this hold every take too, until the
                // worker registers and its holds are restored (t-1230).
                shared.slots(host).set_restoring(true);
            }
            false => reserve_local(config, store, shared, host, &*local_jobs()?)?,
        }
    }
    Ok(())
}

/// Reserve or end the unfinished jobs of `host`, which runs them as yardd's
/// own children.
fn reserve_local(
    config: &Config,
    store: &Store,
    shared: &Shared,
    host: &str,
    jobs: &dyn JobRunner,
) -> Result<(), ServiceError> {
    let guards = crate::ports::job_runner::slots::running_guards(&config.worktrees)
        .inspect_err(|error| eprintln!("yardd: listing the slot guards: {error}"))
        .ok();
    reserve_unfinished(store, config, host, shared, jobs, None, guards.as_deref())
}

/// Do for each local host still awaited what [`reserve_at_start`] left while
/// a deploy was not confirmed, and let passes launch there. `false`, with
/// nothing done, while the deploy still is not (docs/design/worker.md,
/// section 9a).
pub(super) fn reserve_confirmed<J>(
    config: &Config,
    store: &Store,
    shared: &Shared,
    local_jobs: &dyn Fn() -> Result<J, ServiceError>,
) -> Result<bool, ServiceError>
where
    J: std::ops::Deref,
    J::Target: JobRunner + Sized,
{
    if store.unconfirmed_deploy()?.is_some() {
        return Ok(false);
    }
    for host in config.hosts.keys().filter(|host| !config.remote(host)) {
        if !shared.lock().awaiting.contains(host) {
            continue;
        }
        reserve_local(config, store, shared, host, &*local_jobs()?)?;
        shared.lock().awaiting.remove(host);
    }
    Ok(true)
}

/// What a job's record gave once yardd stopped it: nothing known when the
/// runner has no job under its key. An error reading the record (a worker
/// that dropped, say) is returned, not taken for "nothing known": the caller
/// leaves the job unfinished and tries again, since an ended job is never
/// read again and its usage would be lost.
pub(super) fn spent_by(
    jobs: &dyn JobRunner,
    job: &UnfinishedJob,
) -> Result<(Option<u64>, Usage), PortError> {
    let handle = match &job.handle {
        Some(handle) => Some(JobHandle(handle.clone())),
        None => jobs.find(&job.key)?,
    };
    match handle {
        Some(handle) => match jobs.result(&handle) {
            Ok(result) => Ok((result.tokens, result.usage)),
            Err(error) => match jobs.find(&job.key)? {
                None => Ok((None, Usage::default())),
                Some(_) => Err(error),
            },
        },
        None => Ok((None, Usage::default())),
    }
}

/// The log of a job yardd stopped because its ticket was stopped.
pub(super) const STOPPED: &str = "stopped: yardd stopped the ticket; yard unpark lets it run";

/// The log of a check `yard job stop` ended while it waited for a slot.
const STOPPED_QUEUED: &str = "stopped: `yard job stop` stopped it before it had a build slot";

/// Take each of `ticket`'s jobs `yard job stop` recorded stopped out of the
/// build queue, and end a check that never started: it has no handle and no
/// slot, so no runner will end it. Called under the ticket's stop fence
/// ([`gate::Starts::stop`]), so no start of one is under way.
pub(super) fn dequeue_stopped(
    store: &Store,
    shared: &Shared,
    ticket: TicketId,
) -> Result<(), StoreError> {
    for id in store.stopped_job_ids(ticket)? {
        let Some((job, owner, _)) = store.job_placed(id)? else {
            continue;
        };
        if owner != ticket {
            continue;
        }
        let held = shared.withdraw_build(&job.key);
        if job.state.is_none() && job.kind == JobKind::Check && job.handle.is_none() && !held {
            let none = (None, crate::ports::job_runner::Usage::default());
            store.end_job_unfenced(&job.key, STOPPED_QUEUED, none)?;
        }
    }
    Ok(())
}

/// Free every slot held for those of `jobs` the store now has as ended: no
/// pass may be waiting on one `yard job stop` ended, to free them (t-1969).
/// One whose stop failed has not ended and keeps its slots.
pub(super) fn free_ended(
    store: &Store,
    shared: &Shared,
    jobs: &[crate::store::Job],
) -> Result<(), StoreError> {
    let keys: Vec<String> = jobs.iter().map(|job| job.key.clone()).collect();
    for (key, _) in store.ended_jobs(&keys)? {
        shared.free_ended(&key);
    }
    Ok(())
}

/// The line logged when a job's stop fails.
pub(crate) fn stop_failure_line(ticket: TicketId, key: &str, error: &PortError) -> String {
    format!("yardd: stopping {ticket}'s job {key}: {error}")
}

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
/// `unstopped` and its slot freed. A job a `job.stopped` already names was
/// stopped by `yard job stop`: one whose stop fails now ends lost at once
/// and leaves `unstopped`, and is never tried again (t-888).
pub fn stop_jobs(
    store: &Store,
    host: &str,
    shared: &Shared,
    jobs: &dyn JobRunner,
    ticket: TicketId,
    keys: Option<&[String]>,
) -> Result<(), ServiceError> {
    let listed = store.unfinished_jobs_on(host)?;
    stop_listed(store, host, shared, jobs, ticket, listed, keys)
}

/// [`stop_jobs`] over the jobs `listed` as `host`'s.
pub(super) fn stop_listed(
    store: &Store,
    host: &str,
    shared: &Shared,
    jobs: &dyn JobRunner,
    ticket: TicketId,
    listed: Vec<UnfinishedJob>,
    keys: Option<&[String]>,
) -> Result<(), ServiceError> {
    let wanted = |key: &String| keys.is_none_or(|keys| keys.contains(key));
    let slots = shared.slots(host);
    let review_slots = shared.slots(crate::store::REVIEW_WORKER);
    let mut seen = Vec::new();
    let recorded = recorded_stopped(store, ticket)?;
    for job in listed {
        if job.ticket != ticket || !wanted(&job.key) {
            continue;
        }
        seen.push(job.key.clone());
        // `Lanes::stop_jobs` ends these with the rental.
        if store.check_machine_run(&job.key)?.is_some() {
            continue;
        }
        match slots
            .stop(jobs, &job.key)
            .and_then(|()| store.heed_remover(spent_by(jobs, &job)))
        {
            Ok(spent) => {
                store.end_job_unfenced(&job.key, STOPPED, spent)?;
                // A job sent to the review worker counts under its slots.
                review_slots.free_key_reason(&job.key, "stop");
                shared.stopped(&job.key);
            }
            // A job `yard job stop` already recorded stopped was stopped
            // then: a stop that fails now (its dir or `exit` is gone on the
            // host) can never get through, so it ends lost and is not
            // tried again (t-888).
            Err(error)
                if recorded.contains(&job.key)
                    && (jobs.find(&job.key).is_ok_and(|found| found.is_none())
                        || jobs.supervisor_gone(&job.key)) =>
            {
                eprintln!(
                    "{}; it is recorded stopped, so it ends lost",
                    stop_failure_line(ticket, &job.key, &error)
                );
                let none = (None, crate::ports::job_runner::Usage::default());
                store.end_job_unfenced(&job.key, &format!("lost: {error}"), none)?;
                slots.free_key(&job.key);
                review_slots.free_key(&job.key);
                shared.stopped(&job.key);
            }
            Err(error) => {
                eprintln!("{}", stop_failure_line(ticket, &job.key, &error));
                shared.stop_failed(job.key, ticket, host, &error, store.now());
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
        shared.stopped(key);
    }
    Ok(())
}

/// The keys of `ticket`'s jobs that a `job.stopped` names.
fn recorded_stopped(store: &Store, ticket: TicketId) -> Result<Vec<String>, ServiceError> {
    let stopped = store.stopped_job_ids(ticket)?;
    Ok(store
        .jobs(ticket)?
        .into_iter()
        .filter(|job| stopped.contains(&job.id))
        .map(|job| job.key)
        .collect())
}

pub(super) fn failed(message: String) -> PortError {
    PortError::Failed {
        port: "yardd",
        message,
    }
}

/// A pass's job runner that is made again from the config in force when a
/// job or check starts, so a reload between two of a pass's jobs is seen by
/// the second. The runner a job started on goes on serving it.
#[allow(clippy::type_complexity)]
pub(crate) struct FreshJobs<'a> {
    live: &'a crate::config::Live,
    build: &'a dyn Fn(&Config) -> Result<Box<dyn JobRunner>, ConductorError>,
    current: std::cell::RefCell<(Arc<Config>, Rc<dyn JobRunner>)>,
    /// Raised when a wait sees a job end, in this process or on a worker
    /// (pipeline.md, "Tick cadence"); `None` raises nothing.
    wake: Option<&'a crate::dispatcher::Wake>,
}

impl<'a> FreshJobs<'a> {
    #[allow(clippy::type_complexity)]
    pub(crate) fn new(
        live: &'a crate::config::Live,
        build: &'a dyn Fn(&Config) -> Result<Box<dyn JobRunner>, ConductorError>,
        config: Arc<Config>,
    ) -> Result<FreshJobs<'a>, ConductorError> {
        let runner: Rc<dyn JobRunner> = Rc::from(build(&config)?);
        Ok(FreshJobs {
            live,
            build,
            current: std::cell::RefCell::new((config, runner)),
            wake: None,
        })
    }

    /// Raise `wake` whenever a wait sees a job end.
    pub(crate) fn waking(self, wake: &'a crate::dispatcher::Wake) -> FreshJobs<'a> {
        FreshJobs {
            wake: Some(wake),
            ..self
        }
    }

    fn ended(&self) {
        if let Some(wake) = self.wake {
            wake.raise();
        }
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
    fn scrub_handoff(&self, key: &str, form: &str) -> Result<String, PortError> {
        self.held().scrub_handoff(key, form)
    }
    fn ended_session_events(
        &self,
        key: &str,
        from: u64,
    ) -> Result<Option<(Vec<serde_json::Value>, bool)>, PortError> {
        self.held().ended_session_events(key, from)
    }
    fn await_stop(&self, ticket: TicketId) {
        self.held().await_stop(ticket);
    }

    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        self.fresh().ok()?.pick(spec)
    }
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        self.fresh()?.start(key, spec)
    }
    fn rerun_check(
        &self,
        key: &str,
        spec: &JobSpec,
        first: &crate::ports::job_runner::CheckRerun,
    ) -> Result<JobHandle, PortError> {
        self.fresh()?.rerun_check(key, spec, first)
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
        let state = self.held().wait(job)?;
        self.ended();
        Ok(state)
    }
    fn wait_for(&self, job: &JobHandle, timeout: Duration) -> Result<Option<JobState>, PortError> {
        let state = self.held().wait_for(job, timeout)?;
        if state.is_some() {
            self.ended();
        }
        Ok(state)
    }
    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.held().result(job)
    }
    fn reported_tokens(&self, job: &JobHandle) -> Result<Option<u64>, PortError> {
        self.held().reported_tokens(job)
    }
    fn hub_answers(&self, job: &JobHandle, within: Duration) -> Result<bool, PortError> {
        self.held().hub_answers(job, within)
    }

    fn stop_session(
        &self,
        job: &JobHandle,
        session: &str,
        within: Duration,
    ) -> Result<SessionStop, PortError> {
        self.held().stop_session(job, session, within)
    }
    fn send_durable(
        &self,
        job: &JobHandle,
        delivery: i64,
        text: &str,
    ) -> Result<harness::Sent, PortError> {
        self.held().send_durable(job, delivery, text)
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
    fn splits_checks(&self) -> bool {
        // Asked of the config in force, as the start that follows reads it,
        // without making it the pass's runner.
        (self.build)(&self.live.get()).is_ok_and(|runner| runner.splits_checks())
    }
    fn awaits_test(&self, job: &JobHandle) -> bool {
        self.held().awaits_test(job)
    }
    fn test_slot_of(&self, job: &JobHandle) -> Option<u32> {
        self.held().test_slot_of(job)
    }
    fn start_test(
        &self,
        job: &JobHandle,
        slot: u32,
        threads: Option<u32>,
    ) -> Result<(), PortError> {
        self.held().start_test(job, slot, threads)
    }
    fn needs_token(&self, job: &JobHandle) -> bool {
        self.held().needs_token(job)
    }
    fn give_token(&self, job: &JobHandle, token: LaneToken) -> Result<(), PortError> {
        self.held().give_token(job, token)
    }
    fn ends_through_tool(&self, kind: JobKind) -> bool {
        self.held().ends_through_tool(kind)
    }
    fn can_resume(&self, job: &JobHandle) -> bool {
        self.held().can_resume(job)
    }
    fn recorded_lost(&self, job: &JobHandle) -> bool {
        self.held().recorded_lost(job)
    }
    fn supervisor_gone(&self, key: &str) -> bool {
        self.held().supervisor_gone(key)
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

#[cfg(test)]
mod access_only_tests;
#[cfg(test)]
mod tests;
