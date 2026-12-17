//! One conductor pass, and the jobs yardd reserves or stops around it.

use std::sync::Arc;
use std::time::Duration;

use crate::conductor::{self, Conductor, ConductorError, Report};
use crate::config::Config;
use crate::dispatcher::{self};
use crate::ports::PortError;
use crate::ports::git::Git;
use crate::ports::github::GitHub;
use crate::ports::github::redact::{Redacting, Redactor};
use crate::ports::job_runner::{
    JobHandle, JobKind, JobResult, JobRunner, JobSpec, JobState, Pick, Usage,
};
use crate::store::{LOST_ON_REGISTER, NOT_STARTED, Store, StoreError, UnfinishedJob};
use crate::types::TicketId;
use crate::worker::protocol::{JobDirState, JobEntry};
use std::rc::Rc;

use gate::Gated;
use hold::HoldMerges;

use super::*;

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
    run_pass_reaching(ports, config, live, shared, host, ticket, None)
}

/// `host`'s git and job runner, for a host check run there from a pass on
/// another host; an error when `host` is not in the fleet or its worker
/// does not answer.
pub type HostPorts<'a> = &'a dyn Fn(&str) -> Result<OnHost, PortError>;

/// A host's git and job runner, as [`HostPorts`] gives them.
pub type OnHost = (Box<dyn Git>, Box<dyn JobRunner>);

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
        host_check: None,
    };
    let others = hosts.map(|ports_of| Others {
        store: ports.store,
        config,
        live,
        shared,
        held_by: &held_by,
        need: &need,
        ports_of,
    });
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
        others: others
            .as_ref()
            .map(|others| others as &dyn conductor::OtherHosts),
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
}

impl conductor::OtherHosts for Others<'_> {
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
            host_check: Some((check, host)),
        };
        run(&*git, &gated);
        Ok(())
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

/// What the conductor reads of `config` for `repo`'s pass on `host`.
pub(super) fn conductor_config(
    config: &Config,
    repo: &str,
    host: &str,
    held_by: &str,
) -> conductor::Config {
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
        fix_cancel: settings
            .map(crate::config::Repo::fix_cancel)
            .unwrap_or_default(),
        receipt_days: settings.map_or(0, |repo| repo.receipt_days),
        pipelines: config.repo_pipelines(repo),
        merge_check: settings.and_then(|repo| repo.merge_check.clone()),
        merge_method: settings.map(|repo| repo.merge_method).unwrap_or_default(),
        merge_lock_lease: config.merge_lock_lease(),
        host_checks: settings
            .map(|repo| repo.host_checks.clone())
            .unwrap_or_default(),
        rerun_failed_checks: settings.is_none_or(|repo| repo.rerun_failed_checks),
        pull_requests: settings
            .map(|repo| repo.pull_requests.clone())
            .unwrap_or_default(),
        check_timeout: settings.map_or_else(
            || config.check_timeout(),
            |repo| config.repo_check_timeout(repo),
        ),
        migrations: settings.and_then(|repo| repo.migrations.clone()),
        generated: settings
            .map(|repo| repo.generated.clone())
            .unwrap_or_default(),
        pr_template: config.templates.pr(repo).clone(),
        subjects: crate::subjects::Subjects::of(settings),
        briefs: config.briefs_for(repo),
        title_max: config.tickets.title_max,
        dispatch_stop_after: config.dispatch_stop_after,
        failed_test_pattern: settings.and_then(|repo| repo.failed_test_pattern.clone()),
        second_review: settings.and_then(|repo| repo.second_review_gate()),
        close_issue: settings.map(|repo| repo.close_issue).unwrap_or_default(),
        limits: config.limits,
        flake: settings.map(|repo| repo.flake).unwrap_or_default(),
        file_flake_tickets: settings.is_none_or(|repo| repo.file_flake_tickets),
        ci_verdict: settings.and_then(|repo| repo.ci_verdict_gate()),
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
    for job in store.unfinished_jobs_on(host)? {
        if job.to_review_worker || listed.iter().any(|entry| entry.key == job.key) {
            continue;
        }
        if job.handle.is_none() && store.is_claimed(job.ticket)? {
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
pub(super) fn spent_by(
    jobs: &dyn JobRunner,
    job: &UnfinishedJob,
) -> Result<(Option<u64>, Usage), PortError> {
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
pub(super) const STOPPED: &str = "stopped: yardd stopped the ticket; yard unpark lets it run";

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
/// The line logged when a job's stop fails.
pub(crate) fn stop_failure_line(ticket: TicketId, key: &str, error: &PortError) -> String {
    format!("yardd: stopping {ticket}'s job {key}: {error}")
}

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
    let recorded = recorded_stopped(store, ticket)?;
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
pub(super) struct FreshJobs<'a> {
    live: &'a crate::config::Live,
    build: &'a dyn Fn(&Config) -> Result<Box<dyn JobRunner>, ConductorError>,
    current: std::cell::RefCell<(Arc<Config>, Rc<dyn JobRunner>)>,
}

impl<'a> FreshJobs<'a> {
    #[allow(clippy::type_complexity)]
    pub(super) fn new(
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
