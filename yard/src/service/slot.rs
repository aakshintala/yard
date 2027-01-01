//! `yard slot take`, `yard slot free` and `yard cache clear` in yardd: a
//! lane's `yard slot run` takes one of its host's build slots and frees it,
//! as does a reviewer job's and a `--slot` helper job's on the host it was
//! placed on (harness.md section 1) and a placed role session's on its route's
//! host (role-machines.md section 8), and a role removes a repo's build cache
//! on a host (repos.md section 3). Edit for slot operations and worker calls;
//! expiry, size measurement and subject-specific tests live in slot/.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::json;

use super::Shared;
use super::gate::{CLAIM_WITHIN, Need};
use crate::cli::{CliError, Output, Reads, SlotCommand};
use crate::config::Config;
use crate::ports::job_runner::JobKind;
use crate::ports::job_runner::slots;
use crate::store::Store;
use crate::types::TicketId;
use crate::worker::protocol::{CacheCall, Message, RelayRoute};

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
    /// A placed role's own session, by its job key and the host its relay
    /// route is bound to: it builds there (role-machines.md section 8).
    Role { key: String, host: String },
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
    let running = store.running_job_named(lane, job)?;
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
    reads: &impl Reads,
    shared: &Shared,
    holder: impl Into<Holder>,
    job: &str,
    run: Option<&str>,
    bound: Duration,
    gone: &mut dyn FnMut() -> bool,
) -> Result<Output, CliError> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let holder = holder.into();
    let (repo, host, copy_back, mut need) = reads.read(|store| {
        Ok::<_, CliError>(match holder {
            Holder::Lane(lane) => {
                let (repo, kind) = running_job_repo(store, lane, job)?;
                // A reviewer's worktree is not written (repos.md section 3,
                // slot_copy).
                let copy_back =
                    !matches!(kind, JobKind::Review | JobKind::Behaviour | JobKind::Verify);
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
            Holder::Role { key: own, host } => {
                own_role_job(&own, job)?;
                // For no repo or ticket, on its own host only.
                let need = Need {
                    ticket: None,
                    ..Need::of(config, "", TicketId(1))
                };
                (String::new(), host, false, need)
            }
        })
    })??;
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
    reads.read(|store| store.note_build_cap(&host, host_slots.cap()))??;
    let fix_now = &mut |asked: &super::gate::Need| {
        asked.ticket.is_some_and(|ticket| {
            reads
                .read(|store| super::gate::fixes_red_main(store, ticket))
                .unwrap_or(false)
        })
    };
    let marks = &mut |asked: &super::gate::Need| {
        asked.ticket?;
        let now = reads
            .read(|store| asked.clone().on_host(store, &host))
            .ok()?;
        Some((now.marked, now.level))
    };
    match host_slots.take_refreshing_marked(&key, bound, &need, &|_| {}, gone, fix_now, marks) {
        Ok(slot) if gone() => {
            let freed = host_slots.free_unclaimed(&key);
            Ok(output(
                json!({ "held": "gone", "why": "the caller left" }),
                if freed {
                    format!("slot {slot} given back: the caller left")
                } else {
                    format!("slot {slot} remains claimed: the caller left")
                },
            ))
        }
        Ok(slot) => {
            // A role session has no repo, so no slot directory: its command
            // runs where it is called.
            let build_dir = match settings {
                Some(settings) => json!(settings.job_build_dir),
                None if repo.is_empty() => json!("worktree"),
                None => json!(null),
            };
            let value = json!({
                "key": key,
                "slot": slot,
                "repo": repo,
                "check_env": settings.map(|settings| config.repo_check_env(settings)),
                "job_build_dir": build_dir,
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
        Holder::Role { key: own, .. } => own_role_job(&own, job)?,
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

/// A role session takes a slot for itself only. That it is still running is
/// the relay token's check, made on each request.
fn own_role_job(own: &str, job: &str) -> Result<(), CliError> {
    match own == job {
        true => Ok(()),
        false => Err(CliError::Service(format!(
            "{job} is not {own}: a role session takes a slot for itself only"
        ))),
    }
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
/// one job its token was minted for ([`own_job`]); a placed role session's,
/// on its relay route's host, for itself. Refused for any other caller, a
/// local role's among them. A helper's take is refused too once its job is not running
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
    let route = scope
        .and_then(|scope| scope.get("relay"))
        .and_then(|route| serde_json::from_value::<RelayRoute>(route.clone()).ok());
    if let Some(route) = route.filter(|route| name.strip_prefix("role:") == Some(&route.role)) {
        own_job(name, token_job.filter(|job| *job == route.key), command)?;
        return Ok(Holder::Role {
            key: route.key,
            host: route.host,
        });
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
        SlotCommand::Run { job, .. } => job.as_deref(),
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
        Holder::Helper(own) | Holder::Role { key: own, .. } if own == job => return Ok(job),
        Holder::Role { key: own, .. } => {
            return Err(CliError::Service(format!(
                "{key} is not {own}'s: a role session frees only its own slot"
            )));
        }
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

/// The host `job`'s slot is recorded on: a role session's is its route's, as
/// it has no job row.
fn recorded_host(store: &Store, holder: &Holder, job: &str) -> Result<Option<String>, CliError> {
    Ok(match holder {
        Holder::Role { host, .. } => Some(host.clone()),
        _ => store.job_host(job)?,
    })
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
    let holder = holder.into();
    let job = owned(store, &holder, key)?;
    let recorded = recorded_host(store, &holder, job)?;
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
    let holder = holder.into();
    let job = owned(store, &holder, key)?;
    let recorded = recorded_host(store, &holder, job)?;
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
                "{builds} build(s) of {repo} hold a slot on {host}: clear its cache when they end",
                host = crate::config::shown_host(host)
            ))
        })?
        .map_err(|error| {
            CliError::Service(format!(
                "removing {repo}'s cache on {host}: {error}",
                host = crate::config::shown_host(host)
            ))
        })?;
    let text = match removed {
        true => format!(
            "cleared {repo}'s cache on {host}",
            host = crate::config::shown_host(host)
        ),
        false => format!(
            "{repo} has no cache on {host}",
            host = crate::config::shown_host(host)
        ),
    };
    Ok(output(
        json!({ "repo": repo, "host": host, "removed": removed }),
        text,
    ))
}

/// One cache call on `host`'s worker; the reply's value.
fn on_worker(shared: &Shared, host: &str, call: CacheCall) -> Result<serde_json::Value, String> {
    let connection = shared.workers.get(host).ok_or_else(|| {
        format!(
            "{host}'s worker is not connected",
            host = crate::config::shown_host(host)
        )
    })?;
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

mod expire;
pub(crate) use expire::guards_of;
pub use expire::{
    build_runs, deadline_passed, expire_here, expire_on_worker, guard_alive, guard_runs, runs_here,
};

mod sizes;
mod sweep;
pub(crate) use sizes::{SlotSizes, slot_dirs};
pub(crate) use sweep::{CacheSweeps, sweep_caches};

#[cfg(test)]
mod tests;
