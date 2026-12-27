//! `yard slot take`, `yard slot free` and `yard cache clear` in yardd: a
//! lane's `yard slot run` takes one of its host's build slots and frees it,
//! as does a reviewer job's and a `--slot` helper job's on the host it was
//! placed on (harness.md section 1), and a role removes a repo's build cache
//! on a host (repos.md section 3).

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::json;

use super::Shared;
use super::gate::{CLAIM_WITHIN, Need};
use crate::cli::{CliError, Output, SlotCommand};
use crate::config::Config;
use crate::ports::job_runner::JobKind;
use crate::ports::job_runner::slots::{self, SlotDirSize};
use crate::store::Store;
use crate::types::TicketId;
use crate::worker::protocol::{CacheCall, Message};

/// How long one `slot take` waits for a slot before it answers that it is
/// still held; `yard slot run` asks again.
pub(crate) const TAKE_WAIT: Duration = Duration::from_secs(30);

/// A take's wait: [`TAKE_WAIT`], or less when the caller names the time it has
/// left (`yard slot run`'s cap, D-646-1).
pub(crate) fn take_wait(wait_ms: Option<u64>) -> Duration {
    wait_ms.map_or(TAKE_WAIT, |ms| TAKE_WAIT.min(Duration::from_millis(ms)))
}

/// The marker between a job's key and a `slot run`'s own part in the key
/// its slot is held under.
pub(crate) const MARK: &str = ".slot.";

/// Whose job a slot is taken for, by the caller's token ([`caller`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Holder {
    /// A lane's, or a reviewer job's, by its ticket.
    Lane(TicketId),
    /// A helper job started with `yard job run --slot`, by its key: it
    /// builds on the host and repo it was placed on (harness.md section 1).
    Helper(String),
}

impl From<TicketId> for Holder {
    fn from(lane: TicketId) -> Holder {
        Holder::Lane(lane)
    }
}

fn output(value: serde_json::Value, text: String) -> Output {
    Output {
        value,
        text,
        code: 0,
        raw: false,
        notes: Vec::new(),
    }
}

/// The repo of `lane`'s running job `job`; refused when `job` is not one.
fn running_job_repo(
    store: &Store,
    lane: TicketId,
    job: &str,
) -> Result<(String, JobKind), CliError> {
    let running = store
        .jobs(lane)?
        .into_iter()
        .find(|row| row.key == job && row.state.is_none());
    let Some(running) = running else {
        return Err(CliError::Service(format!(
            "{job} is not a running job of {lane}: a slot is taken for the lane's own job"
        )));
    };
    Ok((store.ticket(lane)?.repo, running.kind))
}

/// `yard slot take`: take a slot on `lane`'s host for its job `job`,
/// waiting at most `bound`, or until `gone` says nobody reads the answer.
/// The answer names the key to claim and free it by, the slot's number and
/// what the caller fills its environment with; or, when none came free in
/// time, `held` and why.
///
/// The slot is the caller's guard's to claim: one not claimed within
/// [`CLAIM_WITHIN`], or taken for a caller that left, is given back. It is
/// taken only once its hold is kept in the store, with that deadline.
#[cfg(test)]
pub(crate) fn take(
    config: &Config,
    store: &Store,
    shared: &Shared,
    holder: impl Into<Holder>,
    job: &str,
    bound: Duration,
    gone: &mut dyn FnMut() -> bool,
) -> Result<Output, CliError> {
    take_run(config, store, shared, holder, job, None, bound, gone)
}

/// [`take`] for one `yard slot run`, named by `run`: all its asks use one
/// key, which keeps its place in the order (worker.md section 6).
#[allow(clippy::too_many_arguments)]
pub(crate) fn take_run(
    config: &Config,
    store: &Store,
    shared: &Shared,
    holder: impl Into<Holder>,
    job: &str,
    run: Option<&str>,
    bound: Duration,
    gone: &mut dyn FnMut() -> bool,
) -> Result<Output, CliError> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let (repo, host, copy_back, mut need) = match holder.into() {
        Holder::Lane(lane) => {
            let (repo, kind) = running_job_repo(store, lane, job)?;
            // A reviewer's worktree is not written (repos.md section 3,
            // slot_copy).
            let copy_back = !matches!(kind, JobKind::Review | JobKind::Behaviour | JobKind::Verify);
            // A job sent to the review worker runs there, so its build does
            // too.
            let host = match store.to_review_worker(job)? {
                true => crate::store::REVIEW_WORKER.to_string(),
                false => store
                    .job_host(job)?
                    .unwrap_or_else(|| shared.host_of(lane, config)),
            };
            let need = Need::of_ticket(config, store, &repo, lane).on_host(store, &host);
            (repo, host, copy_back, need)
        }
        Holder::Helper(own) => {
            let helper = store
                .running_slot_helper(job)?
                .filter(|_| own == job)
                .ok_or_else(|| {
                    CliError::Service(format!(
                        "{job} is not a running helper job started with --slot: a helper's \
                         token takes a slot for its own job only"
                    ))
                })?;
            // Built on the host it was placed on, for no ticket, waiting in
            // the plain order; what it builds is copied back to its own
            // worktree, which it may write.
            let need = Need {
                ticket: None,
                ..Need::of(config, &helper.repo, TicketId(1))
            };
            (helper.repo, helper.host, true, need)
        }
    };
    // Unique across restarts: a hold kept from before one keeps its key. A
    // run's name is digits and dashes, or it is named here.
    let run = run.filter(|run| {
        !run.is_empty() && run.len() <= 64 && run.chars().all(|c| c.is_ascii_digit() || c == '-')
    });
    let key = match run {
        Some(run) => format!("{job}{MARK}{run}"),
        None => format!(
            "{job}{MARK}{}-{}",
            crate::ports::job_runner::remote::now_ms(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ),
    };
    let settings = config.repos.get(&repo);
    let timeout = settings.map_or_else(
        || config.check_timeout(),
        |settings| config.repo_check_timeout(settings),
    );
    need.hold_secs = Some(timeout.as_secs()).filter(|secs| *secs > 0);
    need.claim_within = Some(CLAIM_WITHIN);
    // After a restart a worker host's holds come back only once its worker
    // registers: until then no slot is given there, or one a running build
    // still holds would go to a second build, over the cap (t-922).
    let Some(bound) = restored_within(shared, &host, bound, gone) else {
        let held = super::gate::HeldBack::Restoring;
        return Ok(output(
            json!({ "held": held.cause(), "why": held.to_string() }),
            format!("waiting for a build slot: {held}"),
        ));
    };
    let host_slots = shared.slots(&host);
    // Keep the actual pool's cap, including the review worker's, for a
    // conductor resuming after this call times out on full slots.
    store.note_build_cap(&host, host_slots.cap())?;
    let fix_now = &mut |asked: &super::gate::Need| {
        asked
            .ticket
            .is_some_and(|ticket| super::gate::fixes_red_main(store, ticket))
    };
    let marks = &mut |asked: &super::gate::Need| {
        asked.ticket.map(|_| {
            let now = asked.clone().on_host(store, &host);
            (now.marked, now.level)
        })
    };
    match host_slots.take_refreshing_marked(&key, bound, &need, &|_| {}, gone, fix_now, marks) {
        Ok(slot) if gone() => {
            host_slots.free_key_reason(&key, "caller gone");
            Ok(output(
                json!({ "held": "gone", "why": "the caller left" }),
                format!("slot {slot} given back: the caller left"),
            ))
        }
        Ok(slot) => {
            let value = json!({
                "key": key,
                "slot": slot,
                "repo": repo,
                "check_env": settings.map(|settings| config.repo_check_env(settings)),
                "job_build_dir": settings.map(|settings| settings.job_build_dir),
                "cache_max_gb": settings.and_then(|settings| settings.cache_max_gb),
                "copy_back": copy_back,
                "timeout_secs": timeout.as_secs(),
            });
            Ok(output(value, format!("slot {slot} of {host}")))
        }
        Err(held) => Ok(output(
            json!({ "held": held.cause(), "why": held.to_string() }),
            format!("waiting for a build slot: {held}"),
        )),
    }
}

/// Record a slot-run timeout under the same running-own-job check as take.
/// Helpers have no ticket to wait; their timeout needs no ticket record.
pub(crate) fn waited(
    store: &Store,
    holder: Holder,
    job: &str,
    cause: &str,
) -> Result<Output, CliError> {
    match holder {
        Holder::Lane(lane) => {
            running_job_repo(store, lane, job)?;
            store.record_slot_wait(lane, job, cause)?;
        }
        Holder::Helper(own) => {
            if own != job || store.running_slot_helper(job)?.is_none() {
                return Err(CliError::Service(format!(
                    "{job} is not a running own helper job"
                )));
            }
        }
    }
    Ok(output(json!({ "recorded": true }), String::new()))
}

/// How often a take on a host whose holds are not yet restored looks again.
const RESTORED_EVERY: Duration = Duration::from_millis(200);

/// Waits at most `bound`, or until `gone`, for `host`'s holds kept from
/// before a restart to be restored (the host leaves `awaiting`). Answers the
/// part of `bound` left, or `None` when the host is still awaited.
fn restored_within(
    shared: &Shared,
    host: &str,
    bound: Duration,
    gone: &mut dyn FnMut() -> bool,
) -> Option<Duration> {
    let deadline = std::time::Instant::now() + bound;
    loop {
        // The review worker is not in `awaiting`: its holds are restored as it
        // registers, before its connection is inserted (worker.md 6a), so it
        // is restored once a connection to it is there.
        let restored = match host == crate::store::REVIEW_WORKER {
            true => shared.workers.get(host).is_some(),
            false => !shared.lock().awaiting.contains(host),
        };
        if restored {
            return Some(deadline.saturating_duration_since(std::time::Instant::now()));
        }
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() || gone() {
            return None;
        }
        std::thread::sleep(left.min(RESTORED_EVERY));
    }
}

/// Whose job `command` is for, sent under the token of `name` whose scope is
/// `scope`: a lane's; a reviewer job's or a `--slot` helper job's for the
/// one job its token was minted for ([`own_job`]). Refused for any other
/// caller. A helper's take is refused too once its job is not running
/// ([`take`]).
pub(crate) fn caller(
    name: &str,
    scope: Option<&serde_json::Value>,
    command: &SlotCommand,
) -> Result<Holder, CliError> {
    let ticket = |prefix: &str| name.strip_prefix(prefix).and_then(|t| t.parse().ok());
    if let Some(lane) = ticket("lane:") {
        return Ok(Holder::Lane(lane));
    }
    let token_job = scope.and_then(|scope| scope.get("job")?.as_str());
    if let Some(key) = name.strip_prefix("helper:") {
        own_job(name, token_job.filter(|job| *job == key), command)?;
        return Ok(Holder::Helper(key.to_string()));
    }
    let Some(reviewer) = ticket("reviewer:") else {
        return Err(CliError::Service(format!(
            "{name} may not take a build slot: only a lane, a reviewer job or a helper job \
             started with --slot does"
        )));
    };
    own_job(name, token_job, command)?;
    Ok(Holder::Lane(reviewer))
}

/// Whether `command`, sent under a reviewer job's token `name` minted for
/// `token_job`, is for that job alone: a take names it, and a claim or free
/// names a key held for it (`docs/design/pipeline.md`, section 2).
pub(crate) fn own_job(
    name: &str,
    token_job: Option<&str>,
    command: &SlotCommand,
) -> Result<(), CliError> {
    let job = match command {
        SlotCommand::Take { job, .. } | SlotCommand::Waited { job, .. } => Some(job.as_str()),
        SlotCommand::Claim { key, .. } | SlotCommand::Free { key, .. } => {
            key.split_once(MARK).map(|(job, _)| job)
        }
        SlotCommand::Run { job, .. } => Some(job.as_str()),
    };
    match (token_job, job) {
        (Some(own), Some(job)) if own == job => Ok(()),
        _ => Err(CliError::Service(format!(
            "{name} may not take a build slot for another job: a reviewer's or a helper \
             job's token runs its own job's builds only"
        ))),
    }
}

/// The job of `key` when it holds a slot for one of `holder`'s jobs.
fn owned<'a>(store: &Store, holder: &Holder, key: &'a str) -> Result<&'a str, CliError> {
    let Some((job, _)) = key.split_once(MARK) else {
        return Err(CliError::Service(format!("{key} is not a slot run's key")));
    };
    let lane = match holder {
        Holder::Lane(lane) => *lane,
        Holder::Helper(own) if own == job => return Ok(job),
        Holder::Helper(own) => {
            return Err(CliError::Service(format!(
                "{key} is not {own}'s: a helper job frees only its own slot"
            )));
        }
    };
    if !store.jobs(lane)?.into_iter().any(|row| row.key == job) {
        return Err(CliError::Service(format!(
            "{key} is not {lane}'s: a lane frees only its own slot"
        )));
    }
    Ok(job)
}

/// The hosts whose slots may hold a key: a lane's host can have changed
/// since it took the slot, and a reviewer job's build runs on the review
/// worker when the job does.
fn hosts<'a>(config: &'a Config, recorded: &'a Option<String>) -> impl Iterator<Item = &'a str> {
    config
        .hosts
        .keys()
        .map(String::as_str)
        .chain([config.service.host.as_str(), crate::store::REVIEW_WORKER])
        .chain(recorded.as_deref().filter(|host| {
            !config.hosts.contains_key(*host)
                && *host != config.service.host
                && *host != crate::store::REVIEW_WORKER
        }))
}

/// `yard slot claim`: the guard of the slot `key`, running as `pid`, holds
/// it, for one of `holder`'s jobs; refused when the slot was given back, so the
/// guard runs nothing, or when the claim cannot be kept.
pub(crate) fn claim(
    config: &Config,
    store: &Store,
    shared: &Shared,
    holder: impl Into<Holder>,
    key: &str,
    pid: Option<u32>,
) -> Result<Output, CliError> {
    let job = owned(store, &holder.into(), key)?;
    let recorded = store.job_host(job)?;
    let mut claimed = false;
    for host in hosts(config, &recorded) {
        claimed |= shared
            .slots(host)
            .claim(key, pid)
            .map_err(|error| CliError::Service(format!("keeping the claim of {key}: {error}")))?;
    }
    if !claimed {
        return Err(CliError::Service(format!(
            "{key} was given back before its guard claimed it"
        )));
    }
    Ok(output(json!({ "key": key }), format!("claimed {key}")))
}

/// `yard slot free`: free the slot `key` holds, for one of `holder`'s jobs, and
/// keep the build's peak memory, `peak_mem_mb`, when its guard measured one.
/// A key that holds none, given back already, is freed all the same.
pub(crate) fn free(
    config: &Config,
    store: &Store,
    shared: &Shared,
    holder: impl Into<Holder>,
    key: &str,
    peak_mem_mb: Option<u32>,
) -> Result<Output, CliError> {
    let job = owned(store, &holder.into(), key)?;
    let recorded = store.job_host(job)?;
    for host in hosts(config, &recorded) {
        shared.slots(host).free_key_reason(key, "guard asked");
    }
    let measure = crate::ports::job_runner::BuildMeasure {
        peak_mem_mb,
        ..Default::default()
    };
    if let Err(error) = store.note_build_measure(key, &measure) {
        eprintln!("yardd: keeping the peak memory of {key}: {error}");
    }
    Ok(output(json!({ "key": key }), format!("freed {key}")))
}

/// `yard cache clear`: remove `repo`'s whole `{cache}` on `host`, refused
/// while a build of the repo holds a slot there. On a host that runs through
/// a worker the runner removes it, with no build of the repo taking a slot
/// meanwhile.
pub(crate) fn clear_cache(
    config: &Config,
    shared: &Shared,
    repo: &str,
    host: Option<&str>,
) -> Result<Output, CliError> {
    if !config.repos.contains_key(repo) {
        return Err(CliError::Service(format!(
            "{repo} is not a repo yard serves"
        )));
    }
    let host = host.unwrap_or(&config.service.host);
    if !config.hosts.contains_key(host) {
        return Err(CliError::Service(format!(
            "host {host} is not in yardd's [hosts]"
        )));
    }
    let remote = config.remote(host);
    let removed = shared
        .slots(host)
        .while_no_build_of(repo, || -> Result<bool, String> {
            match remote {
                false => slots::clear_cache(&config.worktrees, Path::new(repo))
                    .map_err(|error| error.to_string()),
                true => on_worker(
                    shared,
                    host,
                    CacheCall::Clear {
                        repo: repo.to_string(),
                    },
                )
                .and_then(|ok| serde_json::from_value(ok).map_err(|error| error.to_string())),
            }
        })
        .map_err(|builds| {
            CliError::Service(format!(
                "{builds} build(s) of {repo} hold a slot on {host}: clear its cache when they end"
            ))
        })?
        .map_err(|error| {
            CliError::Service(format!("removing {repo}'s cache on {host}: {error}"))
        })?;
    let text = match removed {
        true => format!("cleared {repo}'s cache on {host}"),
        false => format!("{repo} has no cache on {host}"),
    };
    Ok(output(
        json!({ "repo": repo, "host": host, "removed": removed }),
        text,
    ))
}

/// One cache call on `host`'s worker; the reply's value.
fn on_worker(shared: &Shared, host: &str, call: CacheCall) -> Result<serde_json::Value, String> {
    let connection = shared
        .workers
        .get(host)
        .ok_or_else(|| format!("{host}'s worker is not connected"))?;
    call_worker(&connection, call)
}

fn call_worker(
    connection: &crate::ports::job_runner::remote::Connection,
    call: CacheCall,
) -> Result<serde_json::Value, String> {
    match connection.call_for("cache", |id| Message::Cache { id, call }) {
        Ok(Message::Reply { ok, .. }) => Ok(ok),
        Ok(other) => Err(format!("unexpected reply: {other:?}")),
        Err(error) => Err(error.to_string()),
    }
}

/// Whether anything of `hold`'s build is running on `host`: its guard, or the
/// command's process group, which outlives a guard that was killed. Known
/// only for a host yardd runs, where its processes can be asked after.
pub(crate) fn guard_runs(config: &Config, host: &str, hold: &crate::store::SlotHold) -> bool {
    !config.remote(host) && build_runs(config, hold)
}

/// Whether yardd runs `host` itself, so it can kill and set aside there.
pub(crate) fn runs_here(config: &Config, host: &str) -> bool {
    let known = host == config.service.host || config.hosts.contains_key(host);
    known && !config.remote(host)
}

/// Whether `hold`'s build runs on this host: its command's process group has
/// a member (its leader the one recorded when it started), or its guard is
/// copying the build back, which it does before it frees the slot.
///
/// The guard records its own pid at its claim, and the command's group (the
/// command's pid) once the command runs, in its `.guards` file.
pub(crate) fn build_runs(config: &Config, hold: &crate::store::SlotHold) -> bool {
    // The guard file says it: the command's group has a member, or the guard
    // is copying back. A live guard whose command is gone does not keep the
    // hold (D-848-4). A hold with no guard file, or whose file names no start
    // time, is never kept by a pid or group alone (D-848-5): the guard writes
    // the file, with its own start time, before it claims the slot.
    slots::guard_state(&config.worktrees, &hold.key).unwrap_or(false)
}

/// Whether `hold`, a run's, is past its deadline: its `until_ms`, or the
/// command's start plus its repo's check timeout and the kill grace, whichever
/// comes first. The second bounds a hold kept by an earlier release, whose
/// `until_ms` was moved on, by when its command started (D-848-1). `now_ms` is
/// wall time, `started_now` the store's.
pub(crate) fn deadline_passed(
    config: &Config,
    hold: &crate::store::SlotHold,
    now_ms: i64,
    started_now: i64,
) -> bool {
    let timeout = config.repos.get(&hold.repo).map_or_else(
        || config.check_timeout(),
        |settings| config.repo_check_timeout(settings),
    );
    let limit = i64::try_from((timeout + super::gate::HOLD_GRACE).as_millis()).unwrap_or(i64::MAX);
    hold.until_ms.is_some_and(|until| until < now_ms)
        || hold.until_ms.is_some()
            && hold
                .started_ms
                .is_some_and(|started| started_now > started.saturating_add(limit))
}

/// Expire `hold`, past its deadline on yardd's own host (D-848-1): kill its
/// command's group and, when a process outlives that, set its build
/// directory aside, so the slot's next build starts in a fresh one. `None`
/// when the directory could not be set aside: the hold is kept and expired
/// again at the next tick (D-848-5).
pub(crate) fn expire_here(
    config: &Config,
    hold: &crate::store::SlotHold,
) -> Option<slots::Expired> {
    let paths = slots::SlotPaths::new(&config.worktrees, Path::new(&hold.repo), hold.slot);
    let group = hold.guard_pid.and_then(|pid| u32::try_from(pid).ok());
    let held = Some(slots::Held {
        group,
        job: hold.job(),
        started_ms: hold.started_ms,
    });
    slots::expire_slot(&paths.cache, hold.slot, held, true, slots::EXPIRE_LOCK_WAIT)
        .inspect_err(|error| {
            eprintln!(
                "yardd: setting aside {} of the expired hold {}: {error}",
                paths.slot_dir.display(),
                hold.key
            );
        })
        .ok()
}

/// Expire `hold` on `host`'s worker, as [`expire_here`] does: what it left,
/// or `None` when the worker is not connected or does not answer. Waits for the
/// worker's reply, so never from the thread that reads its connection.
pub(crate) fn expire_on_worker(
    shared: &Shared,
    host: &str,
    hold: &crate::store::SlotHold,
) -> Option<slots::Expired> {
    let call = CacheCall::Expire {
        repo: hold.repo.clone(),
        slot: hold.slot,
        group: hold.guard_pid.and_then(|pid| u32::try_from(pid).ok()),
        job: hold.job().to_string(),
        started_ms: hold.started_ms,
    };
    on_worker(shared, host, call)
        .and_then(|ok| serde_json::from_value(ok).map_err(|error| error.to_string()))
        .inspect_err(|error| eprintln!("yardd: expiring {} on {host}: {error}", hold.key))
        .ok()
}

/// The keys of the guards `host`'s worker finds running now; an error when it
/// is not connected or cannot say.
pub(crate) fn guards_on_worker(shared: &Shared, host: &str) -> Result<Vec<String>, String> {
    let listed = on_worker(shared, host, CacheCall::Guards)?;
    serde_json::from_value::<Option<Vec<String>>>(listed)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("{host}'s worker cannot list its guards"))
}

/// Whether `hold`'s recorded guard pid runs here, as a process or a group.
pub(crate) fn guard_alive(hold: &crate::store::SlotHold) -> bool {
    let Some(pid) = hold
        .guard_pid
        .and_then(|pid| libc::pid_t::try_from(pid).ok())
    else {
        return false;
    };
    let found = |target: libc::pid_t| {
        // SAFETY: signal 0 only asks whether the process or group exists.
        let sent = unsafe { libc::kill(target, 0) };
        sent == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    };
    pid > 0 && (found(pid) || found(-pid))
}

/// How long a reading of a host's slot directories is used before the next
/// `yard status` asks again.
const SIZES_FRESH: Duration = Duration::from_secs(60);

/// How long the first `yard status` of a host waits for its slot
/// directories to be read, which walks every build directory: past it, the
/// status goes without them, and the next one shows what the read found.
const SIZES_WAIT: Duration = Duration::from_millis(1500);

/// The slot directories of each host, as last read, and whether a read of
/// one is going. A read walks directories of tens of GB, and on a worker host
/// asks the worker's runner, so `yard status` never waits long for one.
#[derive(Default)]
pub(crate) struct SlotSizes {
    hosts: std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<Reading>>>,
}

#[derive(Default)]
struct Reading {
    state: std::sync::Mutex<ReadState>,
    done: std::sync::Condvar,
}

#[derive(Default)]
struct ReadState {
    dirs: Vec<SlotDirSize>,
    at: Option<std::time::Instant>,
    busy: bool,
}

/// Each slot directory on `host` and its size, as last read: from this
/// process's disk for a host that runs in it, from the worker's runner for
/// one that does not; empty for a worker that is not connected or does not
/// answer. A reading older than a minute is read again in the background.
pub(crate) fn slot_dirs(config: &Config, shared: &Shared, host: &str) -> Vec<SlotDirSize> {
    let read: Box<dyn FnOnce() -> Vec<SlotDirSize> + Send> = if config.remote(host) {
        let Some(connection) = shared.workers.get(host) else {
            return Vec::new();
        };
        let host = host.to_string();
        Box::new(move || {
            call_worker(&connection, CacheCall::SlotDirs)
                .and_then(|ok| serde_json::from_value(ok).map_err(|error| error.to_string()))
                .unwrap_or_else(|error| {
                    eprintln!("yardd: reading {host}'s slot directories: {error}");
                    Vec::new()
                })
        })
    } else {
        let worktrees = config.worktrees.clone();
        Box::new(move || slots::slot_dirs(&worktrees))
    };
    shared.sizes.of(host, read)
}

impl SlotSizes {
    fn of(
        &self,
        host: &str,
        read: Box<dyn FnOnce() -> Vec<SlotDirSize> + Send>,
    ) -> Vec<SlotDirSize> {
        let reading = self
            .hosts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(host.to_string())
            .or_default()
            .clone();
        let mut state = reading
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let stale = state.at.is_none_or(|at| at.elapsed() > SIZES_FRESH);
        if stale && !state.busy {
            state.busy = true;
            let again = reading.clone();
            std::thread::spawn(move || {
                let dirs = read();
                let mut state = again
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                state.dirs = dirs;
                state.at = Some(std::time::Instant::now());
                state.busy = false;
                again.done.notify_all();
            });
            // Only a read with nothing yet to show is waited for.
            if state.at.is_none() {
                let (waited, _) = reading
                    .done
                    .wait_timeout_while(state, SIZES_WAIT, |state| state.busy)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                return waited.dirs.clone();
            }
        }
        state.dirs.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::job_runner::JobKind;
    use crate::service::gate::HoldLedger;
    use crate::store::SlotHold;
    use crate::store::testing::{store, ticket};
    use std::sync::{Arc, Mutex};

    fn config(worktrees: &Path) -> Config {
        let text = crate::config::testing::full("yard.db");
        let mut config = Config::parse(&text, &crate::testing::temp_path("slot-config")).unwrap();
        config.worktrees = worktrees.to_path_buf();
        config
    }

    /// A lane with a running build job; returns its ticket and the job's key.
    fn lane(store: &Store, host: &str) -> (TicketId, String) {
        let id = ticket(store, "t", &[]).id;
        let run = store.start_run(id, host).unwrap();
        let job = store.new_job(run, id, JobKind::Build).unwrap();
        (id, job.key)
    }

    #[test]
    fn a_wait_record_is_only_for_a_running_own_job() {
        let (store, _) = store();
        let (id, job) = lane(&store, "host");
        let (other, _) = lane(&store, "host");
        waited(&store, Holder::Lane(id), &job, "full").unwrap();
        assert!(waited(&store, Holder::Lane(other), &job, "full").is_err());
        assert!(waited(&store, Holder::Lane(id), "missing", "full").is_err());
        let command = SlotCommand::Waited {
            job: job.clone(),
            cause: "full".into(),
        };
        assert!(own_job("reviewer", Some(&job), &command).is_ok());
        assert!(own_job("reviewer", Some("other"), &command).is_err());
    }

    /// Registers a worker connection for `host`, as its register leaves one.
    fn connect(shared: &Shared, host: &str) -> std::net::TcpStream {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let peer = listener.accept().unwrap().0;
        let connection = Arc::new(crate::ports::job_runner::remote::Connection::new(
            host, stream,
        ));
        assert!(shared.workers.insert(connection));
        peer
    }

    fn never() -> impl FnMut() -> bool {
        || false
    }

    /// A ledger that keeps its rows in memory.
    #[derive(Default)]
    struct Kept(
        Mutex<Vec<SlotHold>>,
        std::sync::atomic::AtomicBool,
        std::sync::atomic::AtomicBool,
        Mutex<Vec<String>>,
        // Whether expiry cannot be recorded, and whether a guard (copying
        // files back) is still running though its command is gone.
        std::sync::atomic::AtomicBool,
        std::sync::atomic::AtomicBool,
        // The holds a sweep asked their worker about.
        Mutex<Vec<String>>,
        // The keys of the jobs the store has as ended.
        Mutex<Vec<String>>,
    );

    impl Kept {
        /// Make recording an expiry fail: the hold stays.
        fn refuse_expiry(&self, refuse: bool) {
            self.4.store(refuse, std::sync::atomic::Ordering::SeqCst);
        }

        /// Make a guard run on after its command's group is gone.
        fn copying_back(&self, copying: bool) {
            self.5.store(copying, std::sync::atomic::Ordering::SeqCst);
        }

        /// Make the host one yardd does not run, as a worker is.
        fn remote(&self) {
            self.2.store(true, std::sync::atomic::Ordering::SeqCst);
        }

        /// Make every write fail, as a full disk does.
        fn refuse(&self, refuse: bool) {
            self.1.store(refuse, std::sync::atomic::Ordering::SeqCst);
        }

        fn refusing(&self) -> Result<(), String> {
            match self.1.load(std::sync::atomic::Ordering::SeqCst) {
                true => Err("database or disk is full".to_string()),
                false => Ok(()),
            }
        }
    }

    impl HoldLedger for Kept {
        fn kept(&self, hold: &SlotHold) -> Result<(), String> {
            self.refusing()?;
            self.0.lock().unwrap().push(hold.clone());
            Ok(())
        }
        fn claimed(&self, key: &str, pid: Option<u32>) -> Result<(), String> {
            self.refusing()?;
            for hold in self
                .0
                .lock()
                .unwrap()
                .iter_mut()
                .filter(|hold| hold.key == key)
            {
                hold.claim_by_ms = None;
                hold.guard_pid = pid.map(i64::from);
            }
            Ok(())
        }
        fn dropped(&self, key: &str) {
            self.0.lock().unwrap().retain(|hold| hold.key != key);
        }
        fn holds(&self, host: &str) -> Vec<SlotHold> {
            let kept = self.0.lock().unwrap();
            kept.iter()
                .filter(|hold| hold.host == host)
                .cloned()
                .collect()
        }
        fn expired(&self, hold: &SlotHold) -> bool {
            if self.4.load(std::sync::atomic::Ordering::SeqCst) {
                return false;
            }
            self.3.lock().unwrap().push(hold.key.clone());
            self.dropped(&hold.key);
            true
        }
        fn runs(&self, hold: &SlotHold) -> bool {
            self.5.load(std::sync::atomic::Ordering::SeqCst) || guard_alive(hold)
        }
        fn runs_here(&self, _host: &str) -> bool {
            !self.2.load(std::sync::atomic::Ordering::SeqCst)
        }
        fn check_on_worker(&self, hold: &SlotHold) {
            self.6.lock().unwrap().push(hold.key.clone());
        }
        fn ended(&self, keys: &[String]) -> Vec<String> {
            let ended = self.7.lock().unwrap();
            keys.iter()
                .filter(|key| ended.contains(key))
                .cloned()
                .collect()
        }
    }

    #[test]
    fn a_lost_check_without_a_waiting_pass_releases_its_slot() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let host = config.service.host.clone();
        let id = ticket(&store, "t", &[]).id;
        let run = store.start_run(id, &host).unwrap();
        let job = store.new_job(run, id, JobKind::Check).unwrap();
        let shared = Shared::new(1);
        let ledger = Arc::new(Kept::default());
        shared.keep_holds(ledger.clone());
        let slots = shared.slots(&host);
        let need = Need::default();
        assert_eq!(slots.take(&job.key, Duration::ZERO, &need), Ok(1));
        assert_eq!(ledger.0.lock().unwrap().len(), 1);
        crate::cli::stop_jobs(
            &store,
            id,
            &Some("owner".into()),
            "stop the check",
            crate::cli::UntilArg::default(),
            None,
            &|_| Ok(crate::cli::JobStop::Gone("host has no such job".into())),
        )
        .unwrap();
        assert!(store.unfinished_jobs(id).unwrap().is_empty());
        // The ledger answers what the store does, as yardd's own reads it.
        let ended = store.ended_jobs(std::slice::from_ref(&job.key)).unwrap();
        *ledger.7.lock().unwrap() = ended.into_iter().map(|(key, _)| key).collect();
        slots.sweep_holds_now();
        assert_eq!(slots.take("next-check", Duration::ZERO, &need), Ok(1));
        assert!(
            ledger
                .0
                .lock()
                .unwrap()
                .iter()
                .all(|hold| hold.key != job.key)
        );
    }

    /// A reviewer job's token takes, claims and frees a slot for the job it
    /// was minted for, and for no other (pipeline.md, section 2).
    #[test]
    fn a_reviewer_job_s_token_runs_builds_for_its_own_job_only() {
        let name = "reviewer:t-530";
        let own = Some("t-530-verify-1");
        let take = |job: &str| SlotCommand::Take {
            job: job.to_string(),
            wait_ms: None,
            run: None,
        };
        let free = |key: &str| SlotCommand::Free {
            key: key.to_string(),
            peak_mem_mb: None,
        };
        let claim = |key: &str| SlotCommand::Claim {
            key: key.to_string(),
            pid: None,
        };
        let mine = format!("t-530-verify-1{MARK}1-1");
        let theirs = format!("t-530-build-1{MARK}1-1");
        assert!(own_job(name, own, &take("t-530-verify-1")).is_ok());
        assert!(own_job(name, own, &claim(&mine)).is_ok());
        assert!(own_job(name, own, &free(&mine)).is_ok());
        assert!(own_job(name, own, &take("t-530-build-1")).is_err());
        assert!(own_job(name, own, &claim(&theirs)).is_err());
        assert!(own_job(name, own, &free(&theirs)).is_err());
        assert!(own_job(name, own, &free("no-mark")).is_err());
        // A token that names no job takes nothing.
        assert!(own_job(name, None, &take("t-530-verify-1")).is_err());
        // By the caller's token: a lane for any job of its own (yardd checks
        // the job is the lane's), a reviewer for its token's job only.
        let scope = serde_json::json!({ "job": "t-530-verify-1" });
        let lane = caller("lane:t-530", None, &take("t-530-build-1"));
        assert_eq!(lane.unwrap(), Holder::Lane(TicketId(530)));
        let verify = caller(name, Some(&scope), &take("t-530-verify-1"));
        assert_eq!(verify.unwrap(), Holder::Lane(TicketId(530)));
        assert!(caller(name, Some(&scope), &take("t-530-build-1")).is_err());
        assert!(caller(name, None, &take("t-530-verify-1")).is_err());
        assert!(caller("worker:box", None, &take("t-530-build-1")).is_err());
    }

    /// A verify sent to the review worker takes its build slot there, where
    /// it runs, and frees it there.
    #[test]
    fn a_job_sent_to_the_review_worker_takes_its_slot_there() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let shared = Shared::new(1);
        let host = config.service.host.clone();
        let id = ticket(&store, "t", &[]).id;
        let run = store.start_run(id, &host).unwrap();
        let job = store.new_job(run, id, JobKind::Verify).unwrap().key;
        store
            .order_review(&job, &crate::types::CommitSha("a".repeat(40)))
            .unwrap();
        let review = crate::store::REVIEW_WORKER;
        shared.slots(review).set_cap(1);
        let _peer = connect(&shared, review);
        let taken = take(
            &config,
            &store,
            &shared,
            id,
            &job,
            Duration::ZERO,
            &mut never(),
        )
        .unwrap();
        let key = taken.value["key"].as_str().unwrap().to_string();
        assert!(taken.text.ends_with(review), "{}", taken.text);
        assert_eq!(store.effective_build_cap(review).unwrap(), Some(1));
        assert_eq!(shared.slots(review).in_use(), 1);
        assert_eq!(shared.slots(&host).in_use(), 0);
        free(&config, &store, &shared, id, &key, None).unwrap();
        assert_eq!(shared.slots(review).in_use(), 0);
    }

    #[test]
    fn a_job_without_an_admitted_pass_takes_its_recorded_hosts_slot() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let shared = Shared::new(1);
        let host = "box";
        assert_ne!(config.service.host, host);
        let (id, job) = lane(&store, host);
        let row = store
            .jobs(id)
            .unwrap()
            .into_iter()
            .find(|row| row.key == job)
            .unwrap();
        store.set_job_host(row.id, host).unwrap();
        shared.slots(host).set_cap(1);
        shared.slots(&config.service.host).set_cap(1);
        let taken = take(
            &config,
            &store,
            &shared,
            id,
            &job,
            Duration::ZERO,
            &mut never(),
        )
        .unwrap();
        assert_eq!(shared.slots(host).in_use(), 1, "{}", taken.text);
        assert_eq!(shared.slots(&config.service.host).in_use(), 0);
        let key = taken.value["key"].as_str().unwrap();
        free(&config, &store, &shared, id, key, None).unwrap();
        assert_eq!(shared.slots(host).in_use(), 0);
    }

    #[test]
    fn a_slot_run_waits_while_every_slot_is_held_and_takes_one_when_it_frees() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let shared = Shared::new(1);
        let host = config.service.host.clone();
        shared.slots(&host).set_cap(1);
        let (id, job) = lane(&store, &host);
        let first = take(
            &config,
            &store,
            &shared,
            id,
            &job,
            Duration::ZERO,
            &mut never(),
        )
        .unwrap();
        assert_eq!(first.value["slot"], 1);
        let key = first.value["key"].as_str().unwrap().to_string();
        // Every slot is held: the second is told to wait, and holds none.
        let held = take(
            &config,
            &store,
            &shared,
            id,
            &job,
            Duration::from_millis(50),
            &mut never(),
        )
        .unwrap();
        assert_eq!(held.value["held"], "full");
        assert_eq!(shared.slots(&host).in_use(), 1);
        // A wait that the free ends takes the slot. The free comes only once
        // the take is queued.
        let waited = std::thread::scope(|scope| {
            scope.spawn(|| {
                shared.slots(&host).until_queued(1);
                shared.slots(&host).free_key(&key);
            });
            take(
                &config,
                &store,
                &shared,
                id,
                &job,
                Duration::from_secs(30),
                &mut never(),
            )
            .unwrap()
        });
        assert_eq!(waited.value["slot"], 1);
    }

    /// Every ask of one `yard slot run` uses one key, so it keeps one place
    /// in the order (t-1509); a name that is not digits and dashes is named
    /// by yardd.
    #[test]
    fn all_asks_of_one_run_use_one_key() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let shared = Shared::new(4);
        let (id, job) = lane(&store, &config.service.host);
        let ask = |run: &str| {
            take_run(
                &config,
                &store,
                &shared,
                id,
                &job,
                Some(run),
                Duration::ZERO,
                &mut never(),
            )
            .unwrap()
        };
        let first = ask("17-4");
        assert_eq!(first.value["key"], format!("{job}{MARK}17-4"));
        assert_eq!(ask("17-4").value["slot"], first.value["slot"]);
        assert_ne!(ask("a b").value["key"], format!("{job}{MARK}a b"));
    }

    /// A run can end at its cap on an ask of the full length whose answer
    /// was delivered, and say nothing: a rerun at once has its job's place.
    #[test]
    fn a_rerun_at_once_after_a_full_length_last_ask_keeps_the_jobs_place() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let shared = Shared::new(1);
        let (id, job) = lane(&store, &config.service.host);
        let slots = shared.slots(&config.service.host);
        slots.reserve("x", None);
        let ask = |run: &str, bound: Duration, gone: &mut dyn FnMut() -> bool| {
            take_run(&config, &store, &shared, id, &job, Some(run), bound, gone)
                .unwrap()
                .value
        };
        // One yes ends the wait where its bound would, without the 30 s; the
        // caller is there for the answer.
        let mut ends = [true].into_iter();
        let last = ask("1-1", TAKE_WAIT, &mut || ends.next().unwrap_or(false));
        assert_eq!(last["held"], "full");
        let check = Need {
            retry_secs: 60,
            ..Need::default()
        };
        assert!(slots.take("check", Duration::ZERO, &check).is_err());
        slots.free_key("x");
        let again = ask("2-1", Duration::ZERO, &mut never());
        assert_eq!(again["slot"], 1, "{again}");
    }

    /// The reproduction of t-1224: `yard slot run -- true` from a helper
    /// job an activation started with `yard job run --slot`. Its token
    /// takes a slot for its own job on the host it was placed on, waits
    /// while every slot there is held, and frees it; it takes none for
    /// another job, for a helper started without `--slot`, or once it ended
    /// (harness.md section 1).
    #[test]
    fn a_slot_helper_takes_waits_for_and_frees_a_slot_for_its_own_job_only() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = crate::store::testing::as_running_activation(store().0, "coordinator");
        let shared = Shared::new(1);
        let host = config.service.host.clone();
        shared.slots(&host).set_cap(1);
        let helper = store.new_helper("model-a").unwrap();
        store
            .place_helper(helper.id, "example/widgets", &host)
            .unwrap();
        let plain = store.new_helper("model-a").unwrap();
        let name = format!("helper:{}", helper.key);
        let scope = serde_json::json!({ "job": helper.key });
        let take_of = |job: &str| SlotCommand::Take {
            job: job.to_string(),
            wait_ms: None,
            run: None,
        };
        // By its token: its own job only, and only with the token's scope.
        let holder = caller(&name, Some(&scope), &take_of(&helper.key)).unwrap();
        assert_eq!(holder, Holder::Helper(helper.key.clone()));
        assert!(caller(&name, Some(&scope), &take_of(&plain.key)).is_err());
        assert!(caller(&name, None, &take_of(&helper.key)).is_err());
        let theirs = serde_json::json!({ "job": plain.key });
        assert!(caller(&name, Some(&theirs), &take_of(&plain.key)).is_err());
        let zero = Duration::ZERO;
        // A helper without --slot takes no slot, nor one for another key.
        let plain_holder = Holder::Helper(plain.key.clone());
        assert!(
            take(
                &config,
                &store,
                &shared,
                plain_holder,
                &plain.key,
                zero,
                &mut never()
            )
            .is_err()
        );
        assert!(
            take(
                &config,
                &store,
                &shared,
                holder.clone(),
                &plain.key,
                zero,
                &mut never()
            )
            .is_err()
        );
        assert_eq!(shared.slots(&host).in_use(), 0);
        // Every slot is held by a lane: the helper waits and holds none.
        let (id, job) = lane(&store, &host);
        let first = take(&config, &store, &shared, id, &job, zero, &mut never()).unwrap();
        let lane_key = first.value["key"].as_str().unwrap().to_string();
        let held = take(
            &config,
            &store,
            &shared,
            holder.clone(),
            &helper.key,
            Duration::from_millis(50),
            &mut never(),
        )
        .unwrap();
        assert_eq!(held.value["held"], "full");
        assert_eq!(shared.slots(&host).in_use(), 1);
        // When the lane's frees, the waiting helper takes it.
        let waited = std::thread::scope(|scope| {
            scope.spawn(|| {
                shared.slots(&host).until_queued(1);
                shared.slots(&host).free_key(&lane_key);
            });
            take(
                &config,
                &store,
                &shared,
                holder.clone(),
                &helper.key,
                Duration::from_secs(30),
                &mut never(),
            )
            .unwrap()
        });
        assert_eq!(waited.value["slot"], 1);
        let key = waited.value["key"].as_str().unwrap().to_string();
        assert!(key.starts_with(&format!("{}{MARK}", helper.key)), "{key}");
        // Another helper frees it not; its own does.
        let plain_holder = Holder::Helper(plain.key.clone());
        assert!(free(&config, &store, &shared, plain_holder, &key, None).is_err());
        assert_eq!(shared.slots(&host).in_use(), 1);
        free(&config, &store, &shared, holder.clone(), &key, None).unwrap();
        assert_eq!(shared.slots(&host).in_use(), 0);
        // Once it ended it takes none.
        store
            .finish_helper(
                helper.id,
                crate::ports::job_runner::JobState::Succeeded,
                "",
                (None, &crate::ports::job_runner::Usage::default()),
                None,
            )
            .unwrap();
        assert!(
            take(
                &config,
                &store,
                &shared,
                holder,
                &helper.key,
                zero,
                &mut never()
            )
            .is_err()
        );
        assert_eq!(shared.slots(&host).in_use(), 0);
    }

    #[test]
    fn a_lane_takes_and_frees_slots_for_its_own_running_job_only() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let shared = Shared::new(1);
        let host = config.service.host.clone();
        let (id, job) = lane(&store, &host);
        let (other, other_job) = lane(&store, &host);
        let zero = Duration::ZERO;
        assert!(take(&config, &store, &shared, id, &other_job, zero, &mut never()).is_err());
        let taken = take(
            &config,
            &store,
            &shared,
            other,
            &other_job,
            zero,
            &mut never(),
        )
        .unwrap();
        let key = taken.value["key"].as_str().unwrap();
        assert!(free(&config, &store, &shared, id, key, None).is_err());
        assert!(free(&config, &store, &shared, id, &job, None).is_err());
        assert_eq!(shared.slots(&host).in_use(), 1);
    }

    #[test]
    fn a_take_whose_caller_left_while_it_waited_takes_no_slot_when_one_frees() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let shared = Shared::new(1);
        let host = config.service.host.clone();
        shared.slots(&host).set_cap(1);
        let (id, job) = lane(&store, &host);
        let first = take(
            &config,
            &store,
            &shared,
            id,
            &job,
            Duration::ZERO,
            &mut never(),
        )
        .unwrap();
        let key = first.value["key"].as_str().unwrap().to_string();
        let gone = std::sync::atomic::AtomicBool::new(false);
        let abandoned = std::thread::scope(|scope| {
            scope.spawn(|| {
                shared.slots(&host).until_queued(1);
                // The caller leaves, and the slot frees: the abandoned take
                // must not be the one to take it.
                gone.store(true, std::sync::atomic::Ordering::SeqCst);
                shared.slots(&host).free_key(&key);
            });
            take(
                &config,
                &store,
                &shared,
                id,
                &job,
                Duration::from_secs(30),
                &mut || gone.load(std::sync::atomic::Ordering::SeqCst),
            )
            .unwrap()
        });
        assert_eq!(abandoned.value["held"].as_str().map(|_| ()), Some(()));
        assert_eq!(shared.slots(&host).in_use(), 0, "{abandoned:?}");
    }

    #[test]
    fn a_slot_taken_for_a_caller_that_left_before_the_answer_is_given_back() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let shared = Shared::new(1);
        let host = config.service.host.clone();
        let (id, job) = lane(&store, &host);
        let answered = take(
            &config,
            &store,
            &shared,
            id,
            &job,
            Duration::ZERO,
            &mut || true,
        )
        .unwrap();
        assert_eq!(answered.value["held"], "gone");
        assert_eq!(shared.slots(&host).in_use(), 0);
    }

    #[test]
    fn a_slot_no_guard_claimed_is_given_back_and_a_claimed_one_is_kept() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let shared = Shared::new(1);
        let host = config.service.host.clone();
        shared.slots(&host).set_cap(2);
        let (id, job) = lane(&store, &host);
        let zero = Duration::ZERO;
        let kept = take(&config, &store, &shared, id, &job, zero, &mut never()).unwrap();
        let lost = take(&config, &store, &shared, id, &job, zero, &mut never()).unwrap();
        let kept = kept.value["key"].as_str().unwrap().to_string();
        let lost = lost.value["key"].as_str().unwrap().to_string();
        claim(&config, &store, &shared, id, &kept, None).unwrap();
        // Both claims fall due: the unclaimed slot goes, the claimed stays.
        shared.slots(&host).lend(&lost, Duration::ZERO);
        let refused = claim(&config, &store, &shared, id, &lost, None).unwrap_err();
        assert!(refused.to_string().contains("given back"), "{refused}");
        assert_eq!(shared.slots(&host).in_use(), 1);
        assert!(shared.slots(&host).number(&kept).is_some());
        // Freeing what is already free is not an error: a guard's retry
        // after its first free went through must end.
        free(&config, &store, &shared, id, &kept, None).unwrap();
        free(&config, &store, &shared, id, &kept, None).unwrap();
        assert_eq!(shared.slots(&host).in_use(), 0);
    }

    /// t-1350: `yard slot run` takes again when a take's answer is lost. The
    /// slot that answer granted is claimed by no guard, so it is held no
    /// longer than its claim deadline.
    #[test]
    fn a_slot_granted_in_a_lost_answer_goes_to_the_next_take_past_its_claim_deadline() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let shared = Shared::new(1);
        let host = config.service.host.clone();
        let (id, job) = lane(&store, &host);
        let zero = Duration::ZERO;
        let again = || take(&config, &store, &shared, id, &job, zero, &mut never()).unwrap();
        let lost = again();
        let lost = lost.value["key"].as_str().unwrap();
        assert!(again().value["held"].is_string(), "held until the deadline");
        // The claim deadline falls due.
        shared.slots(&host).lend(lost, Duration::ZERO);
        let next = again();
        assert!(next.value["key"].is_string(), "{:?}", next.value);
        assert_eq!(shared.slots(&host).in_use(), 1);
    }

    #[test]
    fn a_hold_is_kept_as_taken_and_dropped_as_freed() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let shared = Shared::new(2);
        let ledger = Arc::new(Kept::default());
        shared.keep_holds(ledger.clone());
        let host = config.service.host.clone();
        let (id, job) = lane(&store, &host);
        let taken = take(
            &config,
            &store,
            &shared,
            id,
            &job,
            Duration::ZERO,
            &mut never(),
        )
        .unwrap();
        let key = taken.value["key"].as_str().unwrap().to_string();
        {
            let kept = ledger.0.lock().unwrap();
            assert_eq!(kept.len(), 1, "{kept:?}");
            assert_eq!((kept[0].key.as_str(), kept[0].slot), (key.as_str(), 1));
            assert_eq!(kept[0].host, host);
            assert!(kept[0].until_ms.is_some());
            // Kept with the deadline for its guard's claim.
            assert!(kept[0].claim_by_ms.is_some());
        }
        // A claim that cannot be kept leaves the slot unclaimed.
        ledger.refuse(true);
        let refused = claim(&config, &store, &shared, id, &key, Some(7)).unwrap_err();
        assert!(refused.to_string().contains("disk is full"), "{refused}");
        assert!(shared.slots(&host).is_unclaimed(&key));
        ledger.refuse(false);
        claim(&config, &store, &shared, id, &key, Some(7)).unwrap();
        {
            let kept = ledger.0.lock().unwrap();
            assert_eq!((kept[0].claim_by_ms, kept[0].guard_pid), (None, Some(7)));
        }
        // The guard names the command's group once it runs: kept over its own.
        claim(&config, &store, &shared, id, &key, Some(9)).unwrap();
        assert_eq!(ledger.0.lock().unwrap()[0].guard_pid, Some(9));
        free(&config, &store, &shared, id, &key, None).unwrap();
        assert!(ledger.0.lock().unwrap().is_empty());
    }

    /// The peak memory a guard reports when it frees its slot lands on the
    /// build that hold began (repos.md section 6), and the build counts as a
    /// job build because the guard claimed it.
    #[test]
    fn a_free_with_a_peak_records_it_on_the_build_of_the_hold() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let shared = Shared::new(1);
        let ledger = Arc::new(Kept::default());
        shared.keep_holds(ledger.clone());
        let host = config.service.host.clone();
        let (id, job) = lane(&store, &host);
        let taken = take(
            &config,
            &store,
            &shared,
            id,
            &job,
            Duration::ZERO,
            &mut never(),
        )
        .unwrap();
        let key = taken.value["key"].as_str().unwrap().to_string();
        let hold = ledger.0.lock().unwrap()[0].clone();
        store.keep_slot_hold(&hold).unwrap();
        claim(&config, &store, &shared, id, &key, Some(7)).unwrap();
        // The ledger the daemon keeps writes this claim to the store.
        store.claim_slot_hold(&key, Some(7)).unwrap();
        free(&config, &store, &shared, id, &key, Some(3072)).unwrap();
        store.drop_slot_hold(&key).unwrap();

        let figures = store.repo_host_builds(&Default::default()).unwrap();
        assert_eq!(figures.len(), 1);
        assert_eq!(figures[0].job_builds, 1);
        assert_eq!(
            figures[0].peak_mem_mb,
            Some(crate::store::Pair {
                mid: 3072,
                high: 3072
            })
        );
    }

    /// A guard killed outright leaves its hold claimed, past its end, with no
    /// process: the next waiter must get the slot with no yardd restart.
    #[test]
    fn a_claimed_hold_past_its_end_whose_guard_died_is_given_to_the_next_waiter_without_a_restart()
    {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let shared = Shared::new(1);
        let ledger = Arc::new(Kept::default());
        shared.keep_holds(ledger.clone());
        let host = config.service.host.clone();
        shared.slots(&host).set_cap(1);
        let (id, job) = lane(&store, &host);
        let first = take(
            &config,
            &store,
            &shared,
            id,
            &job,
            Duration::ZERO,
            &mut never(),
        )
        .unwrap();
        let key = first.value["key"].as_str().unwrap().to_string();
        // The guard claims with a pid that is not running, then is killed.
        claim(&config, &store, &shared, id, &key, Some(i32::MAX as u32)).unwrap();
        // Its end passes.
        ledger.0.lock().unwrap()[0].until_ms = Some(1);
        let next = take(
            &config,
            &store,
            &shared,
            id,
            &job,
            Duration::from_millis(500),
            &mut never(),
        )
        .unwrap();
        assert_eq!(next.value["slot"], 1, "{:?}", next.value);
    }

    /// Take the one slot, claim it for `guard`, and let its end pass; the
    /// ledger, the shared state, and the key.
    fn expired_claim(
        guard: i64,
        remote: bool,
    ) -> (
        Arc<Kept>,
        Arc<Shared>,
        Config,
        Store,
        TicketId,
        String,
        String,
    ) {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let shared = Arc::new(Shared::new(1));
        let ledger = Arc::new(Kept::default());
        if remote {
            ledger.remote();
        }
        shared.keep_holds(ledger.clone());
        let host = config.service.host.clone();
        shared.slots(&host).set_cap(1);
        let (id, job) = lane(&store, &host);
        let zero = Duration::ZERO;
        let first = take(&config, &store, &shared, id, &job, zero, &mut never()).unwrap();
        let key = first.value["key"].as_str().unwrap().to_string();
        claim(&config, &store, &shared, id, &key, Some(guard as u32)).unwrap();
        ledger.0.lock().unwrap()[0].until_ms = Some(1);
        (ledger, shared, config, store, id, job, key)
    }

    /// Assert the waiter gets the slot, as the hold past its deadline was
    /// freed and recorded as expired (D-848-1).
    fn assert_expired_and_freed(
        (ledger, shared, config, store, id, job, key): (
            Arc<Kept>,
            Arc<Shared>,
            Config,
            Store,
            TicketId,
            String,
            String,
        ),
    ) {
        let host = config.service.host.clone();
        let next = take(
            &config,
            &store,
            &shared,
            id,
            &job,
            Duration::from_millis(500),
            &mut never(),
        )
        .unwrap();
        assert_eq!(next.value["slot"], 1, "{:?}", next.value);
        assert!(shared.slots(&host).number(&key).is_none());
        assert_eq!(*ledger.3.lock().unwrap(), vec![key.clone()]);
        assert!(ledger.0.lock().unwrap().iter().all(|hold| hold.key != key));
    }

    #[test]
    fn a_claimed_hold_past_its_deadline_whose_guard_still_runs_is_freed() {
        // This test process is a running pid.
        let held = expired_claim(i64::from(std::process::id()), false);
        assert_expired_and_freed(held);
    }

    #[test]
    fn a_claimed_hold_past_its_deadline_whose_command_group_survives_is_freed() {
        use std::os::unix::process::CommandExt;
        // A group leader that exits at once leaves a member running in its group.
        let mut leader = crate::testing::command("sh")
            .args(["-c", "sleep 30 &"])
            .process_group(0)
            .spawn()
            .unwrap();
        let group = i64::from(leader.id());
        leader.wait().unwrap();
        let held = expired_claim(group, false);
        assert_expired_and_freed(held);
        // SAFETY: ends the group this test started.
        unsafe { libc::kill(-(group as libc::pid_t), libc::SIGKILL) };
    }

    #[test]
    fn a_claimed_hold_past_its_deadline_on_a_worker_host_is_freed() {
        // yardd cannot ask a worker after its guard; the deadline holds anyway.
        let held = expired_claim(i64::from(std::process::id()), true);
        assert_expired_and_freed(held);
    }

    /// A claimed hold within its deadline whose guard and command group are
    /// gone, as after a restart, is freed at the next sweep, not recorded as
    /// expired (t-848).
    #[test]
    fn a_claimed_hold_whose_command_is_gone_is_freed_at_the_next_sweep() {
        let (ledger, shared, config, _store, _id, _job, key) =
            expired_claim(i64::from(i32::MAX), false);
        ledger.0.lock().unwrap()[0].until_ms = Some(i64::MAX);
        let host = config.service.host.clone();
        shared.slots(&host).sweep_holds();
        assert!(shared.slots(&host).number(&key).is_none());
        assert_eq!(shared.slots(&host).in_use(), 0);
        assert!(ledger.3.lock().unwrap().is_empty());
        assert!(ledger.0.lock().unwrap().is_empty());
    }

    /// A claimed hold on a worker host, within its deadline, is put to its
    /// worker at each sweep, which names the guards running now; one on a host
    /// yardd runs is judged here, and the worker is not asked (t-848).
    #[test]
    fn a_claimed_hold_on_a_worker_host_is_checked_with_its_worker_at_each_sweep() {
        let (ledger, shared, config, _store, _id, _job, key) =
            expired_claim(i64::from(i32::MAX), true);
        ledger.0.lock().unwrap()[0].until_ms = Some(i64::MAX);
        let host = config.service.host.clone();
        shared.slots(&host).sweep_holds_now();
        shared.slots(&host).sweep_holds_now();
        assert_eq!(*ledger.6.lock().unwrap(), vec![key.clone(), key.clone()]);
        // Not freed here: the worker's answer frees it.
        assert_eq!(shared.slots(&host).number(&key), Some(1));

        let (here, shared, config, _store, _id, _job, _key) =
            expired_claim(i64::from(std::process::id()), false);
        here.0.lock().unwrap()[0].until_ms = Some(i64::MAX);
        shared.slots(&config.service.host).sweep_holds_now();
        assert!(here.6.lock().unwrap().is_empty());
    }

    /// A hold whose command is gone while its guard copies files back is kept:
    /// freeing it would let the next build prepare the directory the guard
    /// reads (t-848).
    #[test]
    fn a_hold_whose_guard_is_copying_back_is_kept_until_it_is_done() {
        let (ledger, shared, config, _store, _id, _job, key) =
            expired_claim(i64::from(i32::MAX), false);
        ledger.0.lock().unwrap()[0].until_ms = Some(i64::MAX);
        ledger.copying_back(true);
        let host = config.service.host.clone();
        shared.slots(&host).sweep_holds();
        assert_eq!(shared.slots(&host).number(&key), Some(1));
        assert_eq!(ledger.0.lock().unwrap().len(), 1);
        ledger.copying_back(false);
        shared.slots(&host).sweep_holds_now();
        assert!(shared.slots(&host).number(&key).is_none());
        assert!(ledger.0.lock().unwrap().is_empty());
    }

    /// An expiry that cannot be recorded leaves the hold held and its slot
    /// taken, so the next sweep tries again rather than lose the event.
    #[test]
    fn a_hold_whose_expiry_cannot_be_recorded_stays_held_and_is_retried() {
        let (ledger, shared, config, _store, _id, _job, key) =
            expired_claim(i64::from(i32::MAX), false);
        ledger.refuse_expiry(true);
        let host = config.service.host.clone();
        shared.slots(&host).sweep_holds();
        assert_eq!(shared.slots(&host).number(&key), Some(1));
        assert_eq!(ledger.0.lock().unwrap().len(), 1);
        ledger.refuse_expiry(false);
        shared.slots(&host).sweep_holds_now();
        assert!(shared.slots(&host).number(&key).is_none());
        assert_eq!(*ledger.3.lock().unwrap(), vec![key]);
    }

    fn hold_of(config: &Config, tag: &str, guard: Option<i64>) -> SlotHold {
        SlotHold {
            key: format!("t-1-build-1{MARK}{tag}"),
            host: config.service.host.clone(),
            ticket: Some(1),
            repo: "example/widgets".to_string(),
            slot: 1,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: Some(i64::MAX),
            claim_by_ms: None,
            guard_pid: guard,
            started_ms: Some(1),
        }
    }

    /// A hold an earlier release extended past its command's start plus the
    /// check timeout and the kill grace is past its deadline all the same
    /// (t-848): the deadline is rebuilt from the recorded start.
    #[test]
    fn a_hold_extended_past_its_start_and_timeout_is_past_its_deadline() {
        let config = config(Path::new("/tmp/yard-none"));
        let hold = hold_of(&config, "x", None);
        let limit =
            i64::try_from((config.check_timeout() + crate::service::gate::HOLD_GRACE).as_millis())
                .unwrap();
        assert!(!deadline_passed(&config, &hold, 5, 1 + limit));
        assert!(deadline_passed(&config, &hold, 5, 1 + limit + 1));
        // One whose command has not started has only its `until_ms`.
        let unstarted = SlotHold {
            started_ms: None,
            ..hold.clone()
        };
        assert!(!deadline_passed(&config, &unstarted, 5, i64::MAX));
        let ended = SlotHold {
            until_ms: Some(4),
            ..hold
        };
        assert!(deadline_passed(&config, &ended, 5, 1));
    }

    /// Before its command starts, its live guard keeps a hold; with the guard
    /// gone too it is not running (t-848).
    #[test]
    fn a_hold_is_running_while_its_guard_file_names_a_live_guard() {
        let root = crate::testing::TempDir::new("slot", "build-runs");
        let config = config(&root);
        // The command's group is the pid the claim recorded, and is gone.
        let hold = hold_of(&config, "x", Some(i64::from(i32::MAX)));
        assert!(!build_runs(&config, &hold));
        slots::mark_guard(&root, &hold.key, &[std::process::id()]).unwrap();
        assert!(build_runs(&config, &hold));
        slots::unmark_guard(&root, &hold.key);
        assert!(!build_runs(&config, &hold));
    }

    /// A guard hung after its command and copy-back are over (its guard file
    /// is removed), even one whose command line names the hold, is not
    /// evidence the build runs: the hold is released at the next tick rather
    /// than at its deadline (t-848).
    #[test]
    fn a_hung_guard_whose_command_and_copy_back_are_over_does_not_keep_the_hold() {
        let root = crate::testing::TempDir::new("slot", "hung-guard");
        let config = config(&root);
        let hold = hold_of(&config, "x", Some(i64::from(i32::MAX)));
        let mut hung = crate::testing::command("sh")
            .args(["-c", "sleep 30", "yard", "slot-guard", &hold.key])
            .spawn()
            .unwrap();
        assert!(!build_runs(&config, &hold));
        assert!(!guard_runs(&config, &hold.host, &hold));
        let _ = hung.kill();
        let _ = hung.wait();
    }

    /// The command is the hold's liveness, never its guard (D-848-4): a
    /// guard hung after its command exited, its file still there, does not
    /// keep the hold, so the next tick frees it; one copying the build back
    /// does, and a command whose group is alive does, whatever its guard.
    #[test]
    fn a_hung_guard_with_a_marked_file_and_an_exited_command_does_not_keep_the_hold() {
        use std::os::unix::process::CommandExt;
        let root = crate::testing::TempDir::new("slot", "hung-marked");
        let config = config(&root);
        let me = std::process::id();
        let mut command = crate::testing::command("sh")
            .args(["-c", "exec cat > /dev/null"])
            .stdin(std::process::Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let group = command.id();
        let hold = hold_of(&config, "x", Some(i64::from(group)));
        // The guard (this process) lives; the command runs.
        slots::mark_guard(&root, &hold.key, &[me, group]).unwrap();
        assert!(build_runs(&config, &hold));
        assert!(guard_runs(&config, &hold.host, &hold));
        // The guard is dead and the command runs on.
        slots::mark_guard(&root, &hold.key, &[999_999_999, group]).unwrap();
        assert!(build_runs(&config, &hold));
        // The command exits; its hung guard is alive, marked, not copying.
        slots::mark_guard(&root, &hold.key, &[me, group]).unwrap();
        drop(command.stdin.take());
        command.wait().unwrap();
        assert!(!build_runs(&config, &hold));
        assert!(!guard_runs(&config, &hold.host, &hold));
        // Copying back, it keeps the hold.
        slots::mark_guard_copying(&root, &hold.key, &[me, group]).unwrap();
        assert!(build_runs(&config, &hold));
    }

    /// A hold whose command started but whose guard file is gone (a file
    /// removed, or a hold of an earlier release) is not kept by whatever
    /// process now has the pid the claim recorded: a recycled pid is no
    /// evidence the command runs, so the next tick frees it (D-848-4). One
    /// whose command has not started is in its claim window, which the
    /// recorded pid covers.
    #[test]
    fn a_started_hold_without_a_guard_file_is_not_kept_by_a_recycled_pid() {
        let root = crate::testing::TempDir::new("slot", "recycled");
        let config = config(&root);
        // This process stands for the unrelated holder of the recycled pid.
        let started = hold_of(&config, "x", Some(i64::from(std::process::id())));
        assert!(started.started_ms.is_some());
        assert!(!build_runs(&config, &started));
        assert!(!guard_runs(&config, &started.host, &started));
        let claiming = SlotHold {
            started_ms: None,
            ..started
        };
        // The guard writes its file before it claims: a pid alone is no
        // evidence either (D-848-5).
        assert!(!build_runs(&config, &claiming));
    }

    /// At its deadline a survivor that cannot be killed (here a zombie, whose
    /// parent has not waited for it) leaves the slot's directory set aside
    /// with its pid named, the next build gets a fresh one, and the old one
    /// goes once the survivor is reaped (D-848-1).
    #[test]
    fn a_survivor_at_the_deadline_has_the_directory_set_aside_and_then_removed() {
        use std::os::unix::process::CommandExt;
        let root = crate::testing::TempDir::new("slot", "expire-survivor");
        let config = config(&root);
        let mut paths = slots::SlotPaths::new(&root, Path::new("example/widgets"), 1);
        paths.make(None).unwrap();
        std::fs::write(paths.slot_dir.join("old"), "built").unwrap();
        let mut leader = crate::testing::command("true")
            .process_group(0)
            .spawn()
            .unwrap();
        let group = leader.id();
        slots::mark_group(&paths.slot_dir, group, "t-1-build-1").unwrap();
        // Exited, not yet waited for: still in its group, and SIGKILL-proof.
        let limit = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            let state = crate::testing::command("ps")
                .args(["-o", "stat=", "-p", &group.to_string()])
                .output()
                .unwrap();
            if String::from_utf8_lossy(&state.stdout)
                .trim()
                .starts_with('Z')
            {
                break;
            }
            assert!(std::time::Instant::now() < limit, "the leader never exited");
            std::thread::sleep(Duration::from_millis(10));
        }
        let hold = hold_of(&config, "x", Some(i64::from(group)));

        let left = expire_here(&config, &hold);
        let aside = paths
            .cache
            .join(format!("slot-1.expired-t-1-build-1-{group}"));
        assert_eq!(left.as_ref().unwrap().set_aside, Some(aside.clone()));
        assert!(
            left.as_ref().unwrap().survivors.contains(&i64::from(group)),
            "{left:?}"
        );
        assert!(aside.join("old").exists());
        // The next build starts cold in a fresh directory.
        paths.make(None).unwrap();
        assert!(!paths.slot_dir.join("old").exists());
        assert!(slots::sweep_set_aside(&root).is_empty());

        leader.wait().unwrap();
        assert_eq!(slots::sweep_set_aside(&root), vec![aside.clone()]);
        assert!(!aside.exists());
        assert!(paths.slot_dir.is_dir());
    }

    /// Wait until the process `pid` has exited and is not yet waited for.
    fn wait_for_zombie(pid: u32) {
        let limit = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            let state = crate::testing::command("ps")
                .args(["-o", "stat=", "-p", &pid.to_string()])
                .output()
                .unwrap();
            if String::from_utf8_lossy(&state.stdout)
                .trim()
                .starts_with('Z')
            {
                return;
            }
            assert!(std::time::Instant::now() < limit, "{pid} never exited");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The whole path, through the gate's sweep and the ledger yardd runs
    /// on: a held slot past its deadline with a surviving process is freed,
    /// `slot.expired` names the host, slot, job, survivors and set-aside
    /// path, the coordinator gets an alert, the next build starts in a fresh
    /// directory, and the old one goes when the survivor exits (D-848-1).
    #[test]
    fn a_held_slot_past_its_deadline_with_a_survivor_is_expired_end_to_end() {
        use std::os::unix::process::CommandExt;
        let root = crate::testing::TempDir::new("slot", "expire-e2e");
        let mut config = Config::parse(&crate::config::testing::full("yard.db"), &root).unwrap();
        config.worktrees = root.join("worktrees");
        let store =
            Store::open_configured(&config, Arc::new(crate::ports::clock::SystemClock)).unwrap();
        let shared = crate::service::started(&config, &store, Vec::new()).unwrap();
        let host = config.service.host.clone();
        shared.slots(&host).set_cap(1);
        let (id, job) = lane(&store, &host);
        let zero = Duration::ZERO;
        let first = take(&config, &store, &shared, id, &job, zero, &mut never()).unwrap();
        let key = first.value["key"].as_str().unwrap().to_string();
        let (repo, slot) = (
            first.value["repo"].as_str().unwrap().to_string(),
            first.value["slot"].as_u64().unwrap() as u32,
        );
        // The command: its group's leader has exited but is not waited for,
        // so it stays a survivor SIGKILL cannot remove.
        let mut leader = crate::testing::command("true")
            .process_group(0)
            .spawn()
            .unwrap();
        let group = leader.id();
        claim(&config, &store, &shared, id, &key, Some(group)).unwrap();
        let mut paths = slots::SlotPaths::new(&config.worktrees, Path::new(&repo), slot);
        paths.make(None).unwrap();
        std::fs::write(paths.slot_dir.join("old"), "built").unwrap();
        slots::mark_group(&paths.slot_dir, group, &job).unwrap();
        wait_for_zombie(group);
        store.extend_slot_hold(&key, 1).unwrap();

        shared.slots(&host).sweep_holds_now();

        assert_eq!(shared.slots(&host).number(&key), None);
        assert!(store.slot_holds(&host).unwrap().is_empty());
        let aside = paths
            .cache
            .join(format!("slot-{slot}.expired-{job}-{group}"));
        let events: Vec<_> = store
            .events(id)
            .unwrap()
            .into_iter()
            .filter(|event| event.name == "slot.expired")
            .collect();
        assert_eq!(events.len(), 1, "{events:?}");
        let payload = &events[0].payload;
        assert_eq!(payload["host"], host.as_str());
        assert_eq!(payload["slot"], slot);
        assert_eq!(payload["job"], job.as_str());
        assert_eq!(payload["survivors"], json!([group]));
        assert_eq!(payload["set_aside"], aside.display().to_string());
        let alert = store
            .posts_since(crate::types::Timestamp(0))
            .unwrap()
            .into_iter()
            .rfind(|post| post.kind == crate::store::PostKind::Alert)
            .expect("an alert to the coordinator");
        let whole = format!(
            "{}\n{}",
            alert.body,
            alert.detail.clone().unwrap_or_default()
        );
        assert!(whole.contains(&host), "{whole}");
        assert!(whole.contains(&group.to_string()), "{whole}");
        // The next build gets the slot, in a fresh directory.
        let (next_id, next_job) = lane(&store, &host);
        let next = take(
            &config,
            &store,
            &shared,
            next_id,
            &next_job,
            zero,
            &mut never(),
        )
        .unwrap();
        assert_eq!(next.value["slot"], slot);
        paths.make(None).unwrap();
        assert!(!paths.slot_dir.join("old").exists());
        assert!(aside.join("old").exists());
        // The survivor exits: the set-aside directory goes.
        leader.wait().unwrap();
        assert_eq!(
            slots::sweep_set_aside(&config.worktrees),
            vec![aside.clone()]
        );
        assert!(!aside.exists());
    }

    /// At its deadline a hold on a host yardd runs has its command's
    /// process group killed; with none left, no directory is set aside
    /// (t-848).
    #[test]
    fn expiring_a_hold_here_kills_its_command_group() {
        use std::os::unix::process::CommandExt;
        let root = crate::testing::TempDir::new("slot", "expire-kill");
        let config = config(&root);
        let child = crate::testing::command("sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap();
        let group = i64::from(child.id());
        let child_group = child.id();
        let started = crate::ports::job_runner::remote::now_ms();
        // Reap it as its guard would, so the killed sleeper leaves no zombie.
        let reaped = std::thread::spawn(move || {
            let mut child = child;
            child.wait()
        });
        let hold = SlotHold {
            key: format!("t-1-build-1{MARK}x"),
            host: config.service.host.clone(),
            ticket: Some(1),
            repo: "example/widgets".to_string(),
            slot: 1,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: Some(1),
            claim_by_ms: None,
            guard_pid: Some(group),
            started_ms: Some(started),
        };
        // The guard recorded the leader's identity when the command started;
        // without it nothing is signalled (D-848-4).
        let paths = slots::SlotPaths::new(&config.worktrees, Path::new(&hold.repo), hold.slot);
        std::fs::create_dir_all(&paths.cache).unwrap();
        slots::mark_group(&paths.slot_dir, child_group, hold.job()).unwrap();
        let expired = expire_here(&config, &hold);
        let status = reaped.join().unwrap().unwrap();
        assert!(!status.success(), "the sleeper ran to its end");
        assert!(
            expired.as_ref().unwrap().survivors.is_empty(),
            "{expired:?}"
        );
        assert_eq!(expired.as_ref().unwrap().set_aside, None);
    }

    #[test]
    fn a_take_whose_hold_cannot_be_kept_gives_no_slot_until_it_can() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let shared = Shared::new(2);
        let ledger = Arc::new(Kept::default());
        shared.keep_holds(ledger.clone());
        let host = config.service.host.clone();
        let (id, job) = lane(&store, &host);
        ledger.refuse(true);
        let held = take(
            &config,
            &store,
            &shared,
            id,
            &job,
            Duration::ZERO,
            &mut never(),
        )
        .unwrap();
        assert_eq!(held.value["held"], "unkept");
        assert_eq!(shared.slots(&host).in_use(), 0);
        ledger.refuse(false);
        let taken = take(
            &config,
            &store,
            &shared,
            id,
            &job,
            Duration::ZERO,
            &mut never(),
        )
        .unwrap();
        assert_eq!(taken.value["slot"], 1);
    }

    /// After a restart a worker host's holds are restored only when its worker
    /// registers; a take before then must not be given a slot (t-922).
    #[test]
    fn a_take_on_a_host_whose_holds_are_not_yet_restored_gets_no_slot() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let host = config.service.host.clone();
        let (id, job) = lane(&store, &host);
        let shared = Shared::new(2);
        shared.lock().awaiting.insert(host.clone());
        let taken = take(
            &config,
            &store,
            &shared,
            id,
            &job,
            Duration::ZERO,
            &mut never(),
        )
        .unwrap();
        assert!(taken.value.get("slot").is_none(), "{:?}", taken.value);
        assert_eq!(shared.slots(&host).in_use(), 0);
    }

    /// After a restart the review worker's holds are restored as it registers;
    /// a take before then gets no slot (t-922), and one after does.
    #[test]
    fn a_take_on_the_review_worker_before_it_registers_gets_no_slot() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let shared = Shared::new(1);
        let host = config.service.host.clone();
        let id = ticket(&store, "t", &[]).id;
        let run = store.start_run(id, &host).unwrap();
        let job = store.new_job(run, id, JobKind::Verify).unwrap().key;
        store
            .order_review(&job, &crate::types::CommitSha("a".repeat(40)))
            .unwrap();
        let review = crate::store::REVIEW_WORKER;
        shared.slots(review).set_cap(1);
        let ask = || {
            take(
                &config,
                &store,
                &shared,
                id,
                &job,
                Duration::ZERO,
                &mut never(),
            )
        };
        let before = ask().unwrap();
        assert!(before.value.get("slot").is_none(), "{:?}", before.value);
        assert_eq!(shared.slots(review).in_use(), 0);
        let _peer = connect(&shared, review);
        assert_eq!(ask().unwrap().value["slot"], 1);
    }

    /// A kept hold of a slot run, as a restart finds it.
    fn kept(store: &Store, host: &str, id: TicketId, key: &str, slot: u32) {
        let far = crate::ports::job_runner::remote::now_ms() + 3_600_000;
        store
            .keep_slot_hold(&SlotHold {
                key: key.to_string(),
                host: host.to_string(),
                ticket: Some(id.0),
                repo: "example/widgets".to_string(),
                slot,
                builds: None,
                mem_mb: 0,
                disk_gb: 0,
                until_ms: Some(far),
                claim_by_ms: None,
                guard_pid: None,
                started_ms: None,
            })
            .unwrap();
    }

    /// The restore a worker's registration runs: its kept holds reserved,
    /// and the host no longer awaited.
    fn restore(config: &Config, store: &Store, shared: &Shared, host: &str) {
        let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
        crate::service::reserve_unfinished(store, config, host, shared, &jobs, None, Some(&[]))
            .unwrap();
        shared.lock().awaiting.remove(host);
    }

    /// Startup recovery must look at the check's execution host, not its lane.
    #[test]
    fn restart_recovers_a_cross_host_check_on_its_execution_host() {
        for listed in [true, false] {
            let config = config(Path::new("/tmp/yard-none"));
            let (store, _) = store();
            let id = ticket(&store, "t", &[]).id;
            let run = store.start_run(id, "lane-host").unwrap();
            let check = store.new_job(run, id, JobKind::Check).unwrap();
            store.set_job_host(check.id, "check-host").unwrap();
            store.set_job_handle(check.id, &check.key).unwrap();
            let shared = Shared::new(1);
            let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
            crate::service::reserve_unfinished(
                &store,
                &config,
                "lane-host",
                &shared,
                &jobs,
                Some(&[]),
                Some(&[]),
            )
            .unwrap();
            assert!(store.jobs(id).unwrap()[0].ended_at.is_none());
            assert_eq!(shared.slots("lane-host").in_use(), 0);

            let entries = [crate::worker::protocol::JobEntry {
                key: check.key.clone(),
                state: crate::worker::protocol::JobDirState::Running,
                tools: None,
            }];
            let reported: &[crate::worker::protocol::JobEntry] =
                if listed { &entries } else { &[] };
            crate::service::reserve_unfinished(
                &store,
                &config,
                "check-host",
                &shared,
                &jobs,
                Some(reported),
                Some(&[]),
            )
            .unwrap();
            let recovered = &store.jobs(id).unwrap()[0];
            if listed {
                assert!(recovered.ended_at.is_none());
                assert_eq!(shared.slots("check-host").in_use(), 1);
            } else {
                assert!(recovered.ended_at.is_some());
                assert_eq!(recovered.log.as_deref(), Some(crate::store::LOST_UNREAD));
            }
        }
    }

    /// A worker's first registration reports a dead supervisor even when no
    /// ticket pass is available to collect the job.
    #[test]
    fn restart_ends_a_job_reported_lost_without_a_waiting_pass() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let host = config.service.host.clone();
        let (id, key) = lane(&store, &host);
        let shared = Shared::new(1);
        let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
        let entries = [crate::worker::protocol::JobEntry {
            key: key.clone(),
            state: crate::worker::protocol::JobDirState::Lost,
            tools: None,
        }];
        crate::service::reserve_unfinished(
            &store,
            &config,
            &host,
            &shared,
            &jobs,
            Some(&entries),
            Some(&[]),
        )
        .unwrap();
        let job = store
            .jobs(id)
            .unwrap()
            .into_iter()
            .find(|job| job.key == key)
            .unwrap();
        assert_eq!(job.log.as_deref(), Some(crate::store::LOST_UNREAD));
        assert!(job.ended_at.is_some());
        assert_eq!(jobs.stopped(), [key]);
        assert_eq!(shared.slots(&host).in_use(), 0);
    }

    /// A local job with a recorded handle and no supervisor is lost, not a
    /// launch that never started, even when its result cannot be read.
    #[test]
    fn restart_ends_a_local_job_whose_supervisor_is_gone() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let host = config.service.host.clone();
        let (id, key) = lane(&store, &host);
        let id_of_job = store.jobs(id).unwrap()[0].id;
        store.set_job_handle(id_of_job, "missing-handle").unwrap();
        let shared = Shared::new(1);
        let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
        crate::service::reserve_unfinished(&store, &config, &host, &shared, &jobs, None, Some(&[]))
            .unwrap();
        let job = store
            .jobs(id)
            .unwrap()
            .into_iter()
            .find(|job| job.key == key)
            .unwrap();
        assert_eq!(job.log.as_deref(), Some(crate::store::LOST_UNREAD));
        assert_eq!(jobs.stopped(), [key]);
    }

    /// While a deploy is not confirmed a restored store would not know that
    /// yardd ended a local job, so none is ended and none launches until it is
    /// (docs/design/worker.md, section 9a).
    #[test]
    fn a_start_in_a_deploy_ends_a_local_job_only_once_it_is_confirmed() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let host = config.service.host.clone();
        let (id, key) = lane(&store, &host);
        let deploy = store.begin_deploy("abc123", &[]).unwrap().unwrap();
        store
            .deploy_step(deploy.id, crate::store::DeployStep::Workers)
            .unwrap();
        let shared = Shared::new(1);
        let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
        let ended = || store.jobs(id).unwrap()[0].ended_at.is_some();

        crate::service::reserve_at_start(&config, &store, &shared, &|| Ok(&jobs)).unwrap();
        let reserve =
            || crate::service::pass::reserve_confirmed(&config, &store, &shared, &|| Ok(&jobs));
        assert!(!reserve().unwrap());
        assert!(!ended());
        assert_eq!(jobs.stopped(), Vec::<String>::new());
        assert!(shared.lock().awaiting.contains(&host));

        store.confirm_deploy(deploy.id).unwrap();
        assert!(reserve().unwrap());
        assert!(ended(), "{key}");
        assert!(!shared.lock().awaiting.contains(&host));
    }

    /// t-922: a slot run's command that still runs across a restart keeps
    /// its slot. A take before the worker registers waits, and one after is
    /// given another free slot, never the running command's.
    #[test]
    fn a_live_hold_from_before_a_restart_is_not_given_to_another_build() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let host = config.service.host.clone();
        let (id, job) = lane(&store, &host);
        let live = format!("{job}{MARK}1-1");
        kept(&store, &host, id, &live, 1);
        let shared = Shared::new(2);
        shared.lock().awaiting.insert(host.clone());
        let take_now = |bound| take(&config, &store, &shared, id, &job, bound, &mut never());
        let held = take_now(Duration::ZERO).unwrap();
        assert_eq!(held.value["held"], "restoring", "{:?}", held.value);
        assert_eq!(shared.slots(&host).in_use(), 0);
        restore(&config, &store, &shared, &host);
        assert_eq!(shared.slots(&host).number(&live), Some(1));
        // The fake runner has no job, so the restore ended the first lane's:
        // the next build is another lane's.
        let (next, next_job) = lane(&store, &host);
        let taken = take(
            &config,
            &store,
            &shared,
            next,
            &next_job,
            Duration::ZERO,
            &mut never(),
        )
        .unwrap();
        assert_eq!(taken.value["slot"], 2, "{:?}", taken.value);
    }

    /// t-922: holds at the host's cap before a restart keep it at the cap
    /// after: a new build waits.
    #[test]
    fn holds_at_the_cap_before_a_restart_hold_a_new_build_after_it() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let host = config.service.host.clone();
        let (id, job) = lane(&store, &host);
        kept(&store, &host, id, &format!("{job}{MARK}1-1"), 1);
        kept(&store, &host, id, &format!("{job}{MARK}1-2"), 2);
        let shared = Shared::new(2);
        shared.lock().awaiting.insert(host.clone());
        let take_now = |bound| take(&config, &store, &shared, id, &job, bound, &mut never());
        assert_eq!(take_now(Duration::ZERO).unwrap().value["held"], "restoring");
        restore(&config, &store, &shared, &host);
        assert_eq!(shared.slots(&host).in_use(), 2);
        let (next, next_job) = lane(&store, &host);
        let held = take(
            &config,
            &store,
            &shared,
            next,
            &next_job,
            Duration::ZERO,
            &mut never(),
        )
        .unwrap();
        assert_eq!(held.value["held"], "full", "{:?}", held.value);
        assert_eq!(shared.slots(&host).in_use(), 2);
    }

    /// A take that waits on a host being restored is given its slot once
    /// the worker registers, within its wait.
    #[test]
    fn a_waiting_take_gets_its_slot_once_the_hosts_holds_are_restored() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let host = config.service.host.clone();
        let (id, job) = lane(&store, &host);
        let shared = Shared::new(2);
        shared.lock().awaiting.insert(host.clone());
        let bound = Duration::from_secs(20);
        let taken = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                shared.lock().awaiting.remove(&host);
            });
            take(&config, &store, &shared, id, &job, bound, &mut never()).unwrap()
        });
        assert_eq!(taken.value["slot"], 1, "{:?}", taken.value);
    }

    #[test]
    fn a_slot_runs_hold_comes_back_after_a_restart_with_its_number() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let host = config.service.host.clone();
        let (id, job) = lane(&store, &host);
        // yardd took slot 2 for a slot run, and died with it running.
        let key = format!("{job}{MARK}1-1");
        let hold = |key: &str, slot: u32, until_ms: Option<i64>| SlotHold {
            key: key.to_string(),
            host: host.clone(),
            ticket: Some(id.0),
            repo: "example/widgets".to_string(),
            slot,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms,
            claim_by_ms: None,
            guard_pid: None,
            started_ms: None,
        };
        let far = crate::ports::job_runner::remote::now_ms() + 3_600_000;
        store.keep_slot_hold(&hold(&key, 2, Some(far))).unwrap();
        // A hold whose guard must have ended it long ago is dropped.
        let old = format!("{job}{MARK}0-9");
        store.keep_slot_hold(&hold(&old, 1, Some(1))).unwrap();
        let shared = Shared::new(2);
        let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
        crate::service::reserve_unfinished(&store, &config, &host, &shared, &jobs, None, Some(&[]))
            .unwrap();
        let slots = shared.slots(&host);
        assert_eq!(slots.number(&key), Some(2));
        assert_eq!(slots.number(&old), None);
        assert_eq!(store.slot_holds(&host).unwrap().len(), 1);
        // Claimed before the restart: it comes back claimed.
        assert!(!slots.is_unclaimed(&key));
        // The next build is not given the restarted command's slot.
        let need = Need::of(&config, "example/widgets", id);
        assert_eq!(slots.take("next", Duration::ZERO, &need), Ok(1));
        assert!(slots.take("later", Duration::ZERO, &need).is_err());
    }

    /// A build that started just before yardd restarted still holds its
    /// slot: on a host that reads its CPU pressure the next build waits out
    /// the rest of the 30 seconds since that start, not a fresh 30 or none
    /// (repos.md, Amendment 2026-12-12). A start before the migration, with
    /// no time kept, spaces nothing.
    #[test]
    fn a_restart_keeps_the_spacing_after_the_build_that_started_last() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, clock) = store();
        let host = config.service.host.clone();
        let (id, job) = lane(&store, &host);
        let key = format!("{job}{MARK}1-1");
        store
            .keep_slot_hold(&SlotHold {
                key: key.clone(),
                host: host.clone(),
                ticket: Some(id.0),
                repo: "example/widgets".to_string(),
                slot: 1,
                builds: None,
                mem_mb: 0,
                disk_gb: 0,
                until_ms: Some(i64::MAX),
                claim_by_ms: None,
                guard_pid: None,
                started_ms: None,
            })
            .unwrap();
        assert!(store.latest_slot_start(&host).unwrap().is_some());
        clock.advance(Duration::from_secs(12));
        let shared = Shared::new(4);
        let slots = shared.slots(&host);
        slots.set_clock(clock.clone());
        slots.set_gauges(Some(crate::gauges::Gauges {
            cpu_pressure: Some(5),
            ..Default::default()
        }));
        let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
        crate::service::reserve_unfinished(&store, &config, &host, &shared, &jobs, None, Some(&[]))
            .unwrap();
        assert_eq!(slots.number(&key), Some(1));
        let need = Need::of(&config, "example/widgets", id);
        assert_eq!(
            slots.take("next", Duration::ZERO, &need),
            Err(crate::service::gate::HeldBack::Spacing { left_secs: 18 })
        );
    }

    /// A guard running at a restart that has not claimed its slot leaves the
    /// hold unclaimed: nothing else starts beside it, and the 30 seconds
    /// between build starts run from the guard's real claim, ten seconds
    /// later here (repos.md section 5).
    #[test]
    fn a_restart_leaves_a_running_guards_unclaimed_hold_and_spaces_from_its_claim() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, clock) = store();
        let host = config.service.host.clone();
        let (id, job) = lane(&store, &host);
        let key = format!("{job}{MARK}1-1");
        store
            .keep_slot_hold(&SlotHold {
                key: key.clone(),
                host: host.clone(),
                ticket: Some(id.0),
                repo: "example/widgets".to_string(),
                slot: 1,
                builds: None,
                mem_mb: 0,
                disk_gb: 0,
                until_ms: Some(i64::MAX),
                claim_by_ms: Some(crate::ports::job_runner::remote::now_ms() + 50_000),
                guard_pid: None,
                started_ms: None,
            })
            .unwrap();
        let shared = Shared::new(4);
        let slots = shared.slots(&host);
        slots.set_clock(clock.clone());
        slots.set_gauges(Some(crate::gauges::Gauges {
            cpu_pressure: Some(5),
            ..Default::default()
        }));
        let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
        let found = [key.clone()];
        crate::service::reserve_unfinished(
            &store,
            &config,
            &host,
            &shared,
            &jobs,
            None,
            Some(&found),
        )
        .unwrap();
        assert!(slots.is_unclaimed(&key));
        let need = Need::of(&config, "example/widgets", id);
        let held = crate::service::gate::HeldBack::Spacing { left_secs: 30 };
        assert_eq!(slots.take("next", Duration::ZERO, &need), Err(held.clone()));
        clock.advance(Duration::from_secs(10));
        assert_eq!(slots.claim(&key, Some(7)), Ok(true));
        assert_eq!(slots.take("next", Duration::ZERO, &need), Err(held));
        clock.advance(Duration::from_secs(29));
        assert!(slots.take("next", Duration::ZERO, &need).is_err());
        clock.advance(Duration::from_secs(1));
        assert_eq!(slots.take("next", Duration::ZERO, &need), Ok(2));
    }

    /// A restart finds a split check in its test half: it holds its test
    /// slot again, with what it was promised, and no build slot, so no other
    /// check takes its checkout. One whose build passed and waits for tests
    /// holds neither, and asks for a test slot with its repo's needs.
    #[test]
    fn a_restart_keeps_a_surviving_test_half_in_its_test_slot() {
        let mut config = config(Path::new("/tmp/yard-none"));
        let (store, _clock) = store();
        let host = config.service.host.clone();
        let id = ticket(&store, "t", &[]).id;
        let repo = store.ticket(id).unwrap().repo;
        config.repos.get_mut(&repo).unwrap().test_mem_gb = 6;
        let run = store.start_run(id, &host).unwrap();
        let testing = store.new_job(run, id, JobKind::Check).unwrap().key;
        let shared = Shared::new(2);
        let slots = shared.slots(&host);
        slots.set_test_caps(1, None);
        slots.set_gauges(Some(crate::gauges::Gauges {
            memory: Some(crate::gauges::Memory {
                total_mb: 30_000,
                avail_mb: 12_000,
            }),
            min_avail_mem_pct: 10,
            ..Default::default()
        }));
        let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
        jobs.know(&testing);
        jobs.test_half("job-1", 1);
        crate::service::reserve_unfinished(&store, &config, &host, &shared, &jobs, None, Some(&[]))
            .unwrap();
        assert_eq!(slots.test_number(&testing), Some(1));
        assert_eq!(slots.number(&testing), None, "no build slot is held");
        // The test slot is taken: no other check is given its checkout.
        let other = Need::of(&config, &repo, id);
        let none = |_: &crate::service::gate::HeldBack| {};
        assert_eq!(
            slots.take_test("other", &other, Duration::ZERO, &none),
            Err(crate::service::gate::HeldBack::TestsFull { cap: 1 })
        );
        // Its promise counts against a build that would otherwise fit.
        let build = Need {
            mem_mb: 6_000,
            ..Need::default()
        };
        let held = slots.take("build", Duration::ZERO, &build);
        assert!(
            matches!(held, Err(crate::service::gate::HeldBack::Memory { .. })),
            "{held:?}"
        );

        // A check whose build passed and waits for a test slot asks with its
        // repo's needs, not with nothing.
        let waiting = store.new_job(run, id, JobKind::Check).unwrap().key;
        let shared = Shared::new(2);
        let slots = shared.slots(&host);
        let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
        jobs.know(&waiting);
        jobs.awaits_tests("job-1");
        crate::service::reserve_unfinished(&store, &config, &host, &shared, &jobs, None, Some(&[]))
            .unwrap();
        assert_eq!(slots.number(&waiting), None);
        let (key, need) = slots.split_of(&crate::ports::job_runner::JobHandle("job-1".into()));
        assert_eq!((key, need.test_mem_mb), (waiting, 6_000));
    }

    /// The first claim of a guard a restart found running checks the CPU
    /// guard as any first claim does: past the ceiling it is refused.
    #[test]
    fn a_recovered_guards_first_claim_is_refused_past_the_cpu_ceiling() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _clock) = store();
        let host = config.service.host.clone();
        let (id, job) = lane(&store, &host);
        let key = format!("{job}{MARK}1-1");
        store
            .keep_slot_hold(&SlotHold {
                key: key.clone(),
                host: host.clone(),
                ticket: Some(id.0),
                repo: "example/widgets".to_string(),
                slot: 1,
                builds: None,
                mem_mb: 0,
                disk_gb: 0,
                until_ms: Some(i64::MAX),
                claim_by_ms: Some(crate::ports::job_runner::remote::now_ms() + 50_000),
                guard_pid: None,
                started_ms: None,
            })
            .unwrap();
        let shared = Shared::new(4);
        let slots = shared.slots(&host);
        slots.set_gauges(Some(crate::gauges::Gauges {
            cpu_pressure: Some(80),
            max_cpu_pressure: Some(40),
            ..Default::default()
        }));
        let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
        let found = [key.clone()];
        crate::service::reserve_unfinished(
            &store,
            &config,
            &host,
            &shared,
            &jobs,
            None,
            Some(&found),
        )
        .unwrap();
        let refused = slots.claim(&key, Some(7)).unwrap_err();
        assert!(refused.contains("CPU"), "{refused}");
        // The slot stays held for the guard, which claims once the host is
        // back within the ceiling.
        assert_eq!(slots.number(&key), Some(1));
        slots.set_gauges(Some(crate::gauges::Gauges {
            cpu_pressure: Some(20),
            max_cpu_pressure: Some(40),
            ..Default::default()
        }));
        assert_eq!(slots.claim(&key, Some(7)), Ok(true));
    }

    /// A hold taken before a restart and not yet claimed by its guard keeps
    /// its deadline, so a guard that died is given up on as before; one past
    /// its deadline, or past its end with its guard gone, is dropped, and one
    /// past its end whose guard still runs is kept with its end.
    #[test]
    fn a_restart_restores_an_unclaimed_hold_with_its_deadline_and_keeps_a_running_guards() {
        let root = crate::testing::TempDir::new("slot", "restart-restores");
        let config = config(&root);
        let (store, _) = store();
        let host = config.service.host.clone();
        let (id, job) = lane(&store, &host);
        let now = crate::ports::job_runner::remote::now_ms();
        let hold = |tag: &str, slot: u32| SlotHold {
            key: format!("{job}{MARK}{tag}"),
            host: host.clone(),
            ticket: Some(id.0),
            repo: "example/widgets".to_string(),
            slot,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: Some(now + 3_600_000),
            claim_by_ms: None,
            guard_pid: None,
            started_ms: None,
        };
        let unclaimed = SlotHold {
            claim_by_ms: Some(now + 30_000),
            ..hold("unclaimed", 1)
        };
        let overdue = SlotHold {
            claim_by_ms: Some(now - 1),
            ..hold("overdue", 2)
        };
        // Past its end: its guard file names a command that runs (below).
        let running = SlotHold {
            until_ms: Some(1),
            guard_pid: Some(i64::from(std::process::id())),
            started_ms: None,
            ..hold("running", 3)
        };
        let gone = SlotHold {
            until_ms: Some(1),
            guard_pid: Some(i64::from(i32::MAX)),
            started_ms: None,
            ..hold("gone", 4)
        };
        // The command whose guard file says it runs: a leader in its group.
        let mut command = crate::testing::command("sleep");
        command.arg("300");
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut command = command.spawn().unwrap();
        let command_pid = command.id();
        slots::mark_guard(
            &config.worktrees,
            &running.key,
            &[std::process::id(), command_pid],
        )
        .unwrap();
        // The command's group lives on after its leader is gone, and nothing
        // recorded its leader: it is not the command (D-848-4).
        let mut leader = crate::testing::command("sh");
        leader.args(["-c", "sleep 300 &"]);
        std::os::unix::process::CommandExt::process_group(&mut leader, 0);
        let mut leader = leader.spawn().unwrap();
        let leader_pid = libc::pid_t::try_from(leader.id()).unwrap();
        leader.wait().unwrap();
        let group = SlotHold {
            until_ms: Some(1),
            guard_pid: Some(i64::from(leader_pid)),
            started_ms: None,
            ..hold("group", 5)
        };
        for held in [&unclaimed, &overdue, &running, &gone, &group] {
            store.keep_slot_hold(held).unwrap();
        }
        let shared = Shared::new(8);
        let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
        crate::service::reserve_unfinished(&store, &config, &host, &shared, &jobs, None, Some(&[]))
            .unwrap();
        let slots = shared.slots(&host);
        assert_eq!(slots.number(&unclaimed.key), Some(1));
        assert!(slots.is_unclaimed(&unclaimed.key));
        assert_eq!(slots.number(&overdue.key), None);
        assert_eq!(slots.number(&running.key), Some(3));
        assert!(!slots.is_unclaimed(&running.key));
        assert_eq!(slots.number(&gone.key), None);
        assert_eq!(slots.number(&group.key), None);
        let left: Vec<String> = store
            .slot_holds(&host)
            .unwrap()
            .into_iter()
            .map(|held| held.key)
            .collect();
        assert_eq!(left, [unclaimed.key.clone(), running.key.clone()]);
        // The hold past its end with nothing running is recorded as expired,
        // naming the job, as the gate's sweep records one; the overdue
        // unclaimed one is only dropped.
        let expired: Vec<_> = store
            .events(id)
            .unwrap()
            .into_iter()
            .filter(|event| event.name == "slot.expired")
            .collect();
        assert_eq!(expired.len(), 2, "{expired:?}");
        assert_eq!(expired[0].payload["job"], job.as_str());
        assert_eq!(expired[0].payload["slot"], 4);
        assert_eq!(expired[1].payload["slot"], 5);
        // The group nothing recorded a leader for still has a member: its
        // host expired it at the restart, naming the survivor, and was not
        // left to drop it unseen (D-848-5).
        assert!(
            expired[1].payload["survivors"]
                .as_array()
                .is_some_and(|pids| !pids.is_empty()),
            "{:?}",
            expired[1].payload
        );
        // The running guard's hold is kept with its end, for the first tick
        // to expire: a restart never moves a deadline on (t-848).
        let kept = store.slot_holds(&host).unwrap().remove(1);
        assert_eq!(kept.until_ms, Some(1));
        // Once its command is gone, so is the hold.
        command.kill().unwrap();
        command.wait().unwrap();
        // SAFETY: kill takes plain integers; a negative pid names the group.
        while unsafe { libc::kill(-leader_pid, libc::SIGKILL) } == 0 {
            std::thread::sleep(Duration::from_millis(10));
        }
        let again = Shared::new(8);
        crate::service::reserve_unfinished(&store, &config, &host, &again, &jobs, None, Some(&[]))
            .unwrap();
        assert_eq!(again.slots(&host).number(&running.key), None);
    }

    /// On a worker host the guard runs on the worker's machine, so yardd
    /// cannot ask after it: the worker names the guards it finds running, and
    /// a hold past its end is kept for one of them and dropped for none,
    /// unless it recorded its command's group: that one is kept for the
    /// gate's sweep to expire on the worker.
    #[test]
    fn a_restart_keeps_a_worker_hosts_hold_whose_guard_still_runs() {
        let text = crate::config::testing::full("yard.db")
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
        let config = Config::parse(&text, &crate::testing::temp_path("slot-config")).unwrap();
        let host = "far-host".to_string();
        assert!(config.remote(&host));
        let (store, _) = store();
        let (id, job) = lane(&store, &host);
        let hold = |tag: &str, slot: u32, guard_pid: Option<i64>| SlotHold {
            key: format!("{job}{MARK}{tag}"),
            host: host.clone(),
            ticket: Some(id.0),
            repo: "example/widgets".to_string(),
            slot,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: Some(1),
            claim_by_ms: None,
            guard_pid,
            started_ms: None,
        };
        let running = hold("running", 1, Some(i64::from(std::process::id())));
        let gone = hold("gone", 2, None);
        // A command group is recorded but its guard is not named: what is
        // left of it, if anything, is the worker's to set aside, so the hold
        // stays, with its end, for the gate's sweep to expire on the worker
        // (D-848-5).
        let legacy = hold("legacy", 3, Some(4_000_000));
        for held in [&running, &gone, &legacy] {
            store.keep_slot_hold(held).unwrap();
        }
        let shared = Shared::new(8);
        let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
        let reported = [running.key.clone()];
        crate::service::reserve_unfinished(
            &store,
            &config,
            &host,
            &shared,
            &jobs,
            Some(&[]),
            Some(&reported),
        )
        .unwrap();
        let slots = shared.slots(&host);
        assert_eq!(slots.number(&gone.key), None);
        assert_eq!(slots.number(&running.key), Some(1));
        assert_eq!(slots.number(&legacy.key), Some(3));
        let kept = store.slot_holds(&host).unwrap();
        let kept_legacy = kept.iter().find(|held| held.key == legacy.key).unwrap();
        assert_eq!(
            kept_legacy.until_ms,
            Some(1),
            "a restart moved a deadline on"
        );
        let expired = store
            .events(id)
            .unwrap()
            .into_iter()
            .filter(|event| event.name == "slot.expired" && event.payload["key"] == legacy.key)
            .count();
        assert_eq!(expired, 0, "expired without asking the worker");
    }

    /// A hold whose guard is found running is kept as claimed, with no
    /// deadline to give it back at: a guard stuck before its claim for longer
    /// than any deadline still has its slot. The same for a hold not yet past
    /// its deadline, which a restart just before it would otherwise hand a
    /// fresh one. A hold with no guard found is dropped past its deadline and
    /// keeps its own before it.
    #[test]
    fn a_restart_keeps_an_unclaimed_hold_whose_guard_runs_as_claimed() {
        let config = config(Path::new("/tmp/yard-none"));
        let host = config.service.host.clone();
        let (store, _) = store();
        let (id, job) = lane(&store, &host);
        let now = crate::ports::job_runner::remote::now_ms();
        let hold = |tag: &str, slot: u32, claim_by_ms: i64| SlotHold {
            key: format!("{job}{MARK}{tag}"),
            host: host.clone(),
            ticket: Some(id.0),
            repo: "example/widgets".to_string(),
            slot,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: Some(i64::MAX),
            claim_by_ms: Some(claim_by_ms),
            guard_pid: None,
            started_ms: None,
        };
        let overdue = hold("overdue", 1, 1);
        let soon = hold("soon", 2, now + 5_000);
        let gone = hold("gone", 3, 1);
        let waiting = hold("waiting", 4, now + 30_000);
        for held in [&overdue, &soon, &gone, &waiting] {
            store.keep_slot_hold(held).unwrap();
        }
        let shared = Shared::new(8);
        let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
        let found = [overdue.key.clone(), soon.key.clone()];
        crate::service::reserve_unfinished(
            &store,
            &config,
            &host,
            &shared,
            &jobs,
            None,
            Some(&found),
        )
        .unwrap();
        let slots = shared.slots(&host);
        assert_eq!(slots.number(&gone.key), None);
        for running in [&overdue, &soon] {
            assert_eq!(slots.number(&running.key), Some(running.slot));
            assert!(slots.is_unclaimed(&running.key), "{}", running.key);
        }
        assert!(slots.is_unclaimed(&waiting.key));
        let kept = store.slot_holds(&host).unwrap();
        let claim_by = |key: &str| {
            kept.iter()
                .find(|hold| hold.key == key)
                .map(|hold| hold.claim_by_ms)
        };
        // A guard found running has not claimed yet: its hold stays
        // unclaimed, the overdue one with a fresh deadline.
        assert!(claim_by(&overdue.key).flatten().is_some_and(|by| by > now));
        assert_eq!(claim_by(&soon.key), Some(Some(now + 5_000)));
        assert_eq!(claim_by(&gone.key), None);
        assert!(claim_by(&waiting.key).flatten().is_some());
        // The guard that gets to its claim later still finds its slot.
        assert_eq!(slots.claim(&overdue.key, Some(7)), Ok(true));
    }

    /// A worker that does not report its guards cannot say which run: no hold
    /// of its host is dropped for want of one.
    #[test]
    fn a_restart_drops_no_hold_when_the_guards_cannot_be_told() {
        let config = config(Path::new("/tmp/yard-none"));
        let host = config.service.host.clone();
        let (store, _) = store();
        let (id, job) = lane(&store, &host);
        let hold =
            |tag: &str, slot: u32, until_ms: Option<i64>, claim_by_ms: Option<i64>| SlotHold {
                key: format!("{job}{MARK}{tag}"),
                host: host.clone(),
                ticket: Some(id.0),
                repo: "example/widgets".to_string(),
                slot,
                builds: None,
                mem_mb: 0,
                disk_gb: 0,
                until_ms,
                claim_by_ms,
                guard_pid: None,
                started_ms: None,
            };
        let ended = hold("ended", 1, Some(1), None);
        let unclaimed = hold("unclaimed", 2, Some(i64::MAX), Some(1));
        for held in [&ended, &unclaimed] {
            store.keep_slot_hold(held).unwrap();
        }
        let shared = Shared::new(8);
        let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
        crate::service::reserve_unfinished(&store, &config, &host, &shared, &jobs, None, None)
            .unwrap();
        let slots = shared.slots(&host);
        assert_eq!(slots.number(&ended.key), Some(1));
        assert_eq!(slots.number(&unclaimed.key), Some(2));
    }

    /// A worker host's ended hold is kept while its guards are unknown; the
    /// worker's register then names none running:
    /// the hold must go, as a reload on a host yardd runs drops it.
    #[test]
    fn a_hold_kept_before_the_worker_registered_is_dropped_when_it_registers_with_no_guards() {
        let config = config(Path::new("/tmp/yard-none"));
        let host = config.service.host.clone();
        let (store, _) = store();
        let (id, job) = lane(&store, &host);
        let ended = SlotHold {
            key: format!("{job}{MARK}ended"),
            host: host.clone(),
            ticket: Some(id.0),
            repo: "example/widgets".to_string(),
            slot: 1,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: Some(1),
            claim_by_ms: None,
            guard_pid: None,
            started_ms: None,
        };
        store.keep_slot_hold(&ended).unwrap();
        let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
        let first = Shared::new(8);
        crate::service::reserve_unfinished(&store, &config, &host, &first, &jobs, None, None)
            .unwrap();
        assert_eq!(first.slots(&host).number(&ended.key), Some(1));
        let registered = Shared::new(8);
        crate::service::reserve_unfinished(
            &store,
            &config,
            &host,
            &registered,
            &jobs,
            Some(&[]),
            Some(&[]),
        )
        .unwrap();
        assert_eq!(registered.slots(&host).number(&ended.key), None);
        assert!(store.slot_holds(&host).unwrap().is_empty());
    }

    /// The same ended hold, kept while the guards are unknown, is kept again
    /// when the worker's register names its guard running, with its end
    /// unchanged: the next sweep expires it (t-848).
    #[test]
    fn a_hold_kept_before_the_worker_registered_stays_when_it_registers_with_its_guard() {
        let config = config(Path::new("/tmp/yard-none"));
        let host = config.service.host.clone();
        let (store, _) = store();
        let (id, job) = lane(&store, &host);
        let ended = SlotHold {
            key: format!("{job}{MARK}ended"),
            host: host.clone(),
            ticket: Some(id.0),
            repo: "example/widgets".to_string(),
            slot: 1,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: Some(1),
            claim_by_ms: None,
            guard_pid: None,
            started_ms: None,
        };
        store.keep_slot_hold(&ended).unwrap();
        let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
        let first = Shared::new(8);
        crate::service::reserve_unfinished(&store, &config, &host, &first, &jobs, None, None)
            .unwrap();
        assert_eq!(store.slot_holds(&host).unwrap()[0].until_ms, Some(1));
        let registered = Shared::new(8);
        let running = [ended.key.clone()];
        crate::service::reserve_unfinished(
            &store,
            &config,
            &host,
            &registered,
            &jobs,
            Some(&[]),
            Some(&running),
        )
        .unwrap();
        assert_eq!(registered.slots(&host).number(&ended.key), Some(1));
        let kept = store.slot_holds(&host).unwrap();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].until_ms, Some(1), "a restart moved a deadline on");
    }

    #[test]
    fn cache_clear_is_refused_while_a_build_of_the_repo_runs_and_removes_the_cache_after() {
        let root = crate::testing::TempDir::new("slot", "cache-clear");
        let config = config(&root);
        let (store, _) = store();
        let shared = Shared::new(1);
        let host = config.service.host.clone();
        let repo = "example/widgets";
        let cache = slots::cache_of(&root, Path::new(repo));
        std::fs::create_dir_all(cache.join("slot-1/target")).unwrap();
        let (id, job) = lane(&store, &host);
        let taken = take(
            &config,
            &store,
            &shared,
            id,
            &job,
            Duration::ZERO,
            &mut never(),
        )
        .unwrap();
        let refused = clear_cache(&config, &shared, repo, None).unwrap_err();
        assert!(refused.to_string().contains("hold a slot"), "{refused}");
        assert!(cache.exists());
        free(
            &config,
            &store,
            &shared,
            id,
            taken.value["key"].as_str().unwrap(),
            None,
        )
        .unwrap();
        clear_cache(&config, &shared, repo, None).unwrap();
        assert!(!cache.exists());
    }

    /// t-1230: a split check asking for a test slot while the host's holds
    /// are not restored is held with `restoring` and launches no tests; once
    /// the restore is done it gets the slot.
    #[test]
    fn a_split_checks_tests_wait_for_the_restore_then_get_a_test_slot() {
        use crate::service::gate::HeldBack;
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let host = config.service.host.clone();
        let id = ticket(&store, "t", &[]).id;
        let repo = store.ticket(id).unwrap().repo;
        let shared = Shared::new(1);
        let slots = shared.slots(&host);
        slots.set_test_caps(1, None);
        slots.set_restoring(true);
        let need = Need::of(&config, &repo, id);
        let none = |_: &HeldBack| {};
        assert_eq!(
            slots.take_test("split", &need, Duration::ZERO, &none),
            Err(HeldBack::Test {
                why: Box::new(HeldBack::Restoring)
            })
        );
        assert_eq!(slots.test_number("split"), None, "no test slot is held");
        slots.set_restoring(false);
        assert_eq!(
            slots.take_test("split", &need, Duration::ZERO, &none),
            Ok(1)
        );
    }

    /// t-1230: a check the gate starts on a worker host before the worker's
    /// holds are restored takes a slot a running `yard slot run` still holds,
    /// so the host runs more builds than its cap once they are restored.
    #[test]
    fn a_check_started_before_the_hosts_holds_are_restored_does_not_pass_the_cap() {
        use crate::service::gate::{Gated, Starts};
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let host = config.service.host.clone();
        let (id, job) = lane(&store, &host);
        kept(&store, &host, id, &format!("{job}{MARK}1-1"), 1);
        let shared = Shared::new(1);
        shared.lock().awaiting.insert(host.clone());
        store.claim(id, "run@h", Duration::from_secs(3600)).unwrap();
        let runner = crate::ports::job_runner::fake::FakeJobRunner::new();
        let slots = shared.slots(&host);
        let starts = Starts::default();
        let gate = Gated {
            jobs: &runner,
            slots: &slots,
            review_slots: None,
            starts: &starts,
            apply_caps: &|| Ok(()),
            clear: &|| {},
            need: &|_| Need::default(),
            store: &store,
            holder: "run@h",
            lease: Duration::from_secs(3600),
            queue: Duration::ZERO,
            retry: Duration::from_secs(60),
            spend_factor: crate::config::Limits::DEFAULT.spend_factor,
            host_check: None,
            paused: &|| None,
        };
        let spec = crate::ports::job_runner::JobSpec {
            edit: false,
            models: None,
            command: None,
            quota: Default::default(),
            not_harness: Vec::new(),
            head: None,
            builds: None,
            token: None,
            ticket: id,
            ticket_kind: crate::store::TicketKind::Task,
            kind: JobKind::Check,
            worktree: std::path::PathBuf::from("w"),
            brief: String::new(),
            revision: 1,
            findings: Vec::new(),
            authors: Vec::new(),
            family_preference: None,
            builder: None,
            tier: crate::types::Tier::Normal,
            repair: None,
            check_log: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            lane: Default::default(),
            token_limit: None,
            slot: None,
            build_only: false,
            failed_first: Vec::new(),
            compare_base: false,
        };
        let started = crate::ports::job_runner::JobRunner::start(&gate, "check-1", &spec);
        restore(&config, &store, &shared, &host);
        assert!(
            slots.in_use() <= 1,
            "cap 1, {} holders after the restore; the check start was {started:?}",
            slots.in_use()
        );
    }
}
