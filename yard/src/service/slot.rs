//! `yard slot take`, `yard slot free` and `yard cache clear` in yardd: a
//! lane's `yard slot run` takes one of its host's build slots and frees it,
//! as does a reviewer job's and a `--slot` helper job's on the host it was
//! placed on (harness.md section 1), and a role removes a repo's build cache
//! on a host (repos.md section 3). Expiry and subject-specific tests live in slot/.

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
pub const TAKE_WAIT: Duration = Duration::from_secs(30);

/// A take's wait: [`TAKE_WAIT`], or less when the caller names the time it has
/// left (`yard slot run`'s cap, D-646-1).
pub fn take_wait(wait_ms: Option<u64>) -> Duration {
    wait_ms.map_or(TAKE_WAIT, |ms| TAKE_WAIT.min(Duration::from_millis(ms)))
}

/// The marker between a job's key and a `slot run`'s own part in the key
/// its slot is held under.
pub const MARK: &str = ".slot.";

/// Whose job a slot is taken for, by the caller's token ([`caller`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Holder {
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
pub fn take(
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
pub fn take_run(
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
pub fn waited(store: &Store, holder: Holder, job: &str, cause: &str) -> Result<Output, CliError> {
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
pub fn caller(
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
pub fn own_job(name: &str, token_job: Option<&str>, command: &SlotCommand) -> Result<(), CliError> {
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
pub fn claim(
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
pub fn free(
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
pub fn clear_cache(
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

mod expire;
pub use expire::{
    build_runs, deadline_passed, expire_here, expire_on_worker, guard_alive, guard_runs,
    guards_on_worker, runs_here,
};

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
pub struct SlotSizes {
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
pub fn slot_dirs(config: &Config, shared: &Shared, host: &str) -> Vec<SlotDirSize> {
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
    mod expire;
    mod restart;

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
    fn a_disconnected_retry_does_not_free_a_claimed_slot() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let shared = Shared::new(1);
        let (id, job) = lane(&store, &config.service.host);
        let first = take_run(
            &config,
            &store,
            &shared,
            id,
            &job,
            Some("1-1"),
            Duration::ZERO,
            &mut never(),
        )
        .unwrap();
        let key = first.value["key"].as_str().unwrap();
        claim(&config, &store, &shared, id, key, None).unwrap();
        let gone = take_run(
            &config,
            &store,
            &shared,
            id,
            &job,
            Some("1-1"),
            Duration::ZERO,
            &mut || true,
        )
        .unwrap();
        assert_eq!(gone.value["held"], "gone");
        let other = take_run(
            &config,
            &store,
            &shared,
            id,
            &job,
            Some("1-2"),
            Duration::ZERO,
            &mut never(),
        )
        .unwrap();
        assert_eq!(other.value["held"], "full");
        free(&config, &store, &shared, id, key, None).unwrap();
    }

    /// All asks of one run use one key.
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
}
