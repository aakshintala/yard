//! `yard slot take`, `yard slot free` and `yard cache clear` in yardd: a
//! lane's `yard slot run` takes one of its host's build slots and frees it,
//! and a role removes a repo's build cache on a host (repos.md section 3).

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
    lane: TicketId,
    job: &str,
    bound: Duration,
    gone: &mut dyn FnMut() -> bool,
) -> Result<Output, CliError> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let (repo, kind) = running_job_repo(store, lane, job)?;
    // A reviewer's worktree is not written (repos.md section 3, slot_copy).
    let copy_back = !matches!(kind, JobKind::Review | JobKind::Behaviour | JobKind::Verify);
    // A job sent to the review worker runs there, so its build does too.
    let host = match store.to_review_worker(job)? {
        true => crate::store::REVIEW_WORKER.to_string(),
        false => shared.host_of(lane, config),
    };
    // Unique across restarts: a hold kept from before one keeps its key.
    let key = format!(
        "{job}{MARK}{}-{}",
        crate::ports::job_runner::remote::now_ms(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let settings = config.repos.get(&repo);
    let timeout = settings.map_or_else(
        || config.check_timeout(),
        |settings| config.repo_check_timeout(settings),
    );
    let mut need = Need::of_ticket(config, store, &repo, lane);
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
    let fix_now = &mut |asked: &super::gate::Need| {
        asked
            .ticket
            .is_some_and(|ticket| super::gate::fixes_red_main(store, ticket))
    };
    match host_slots.take_refreshing(&key, bound, &need, &|_| {}, gone, fix_now) {
        Ok(slot) if gone() => {
            host_slots.free_key(&key);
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

/// The ticket whose job `command` is for, sent under the token of `name`
/// whose scope is `scope`: a lane's, or a reviewer job's for the one job its
/// token was minted for ([`own_job`]). Refused for any other caller.
pub fn caller(
    name: &str,
    scope: Option<&serde_json::Value>,
    command: &SlotCommand,
) -> Result<TicketId, CliError> {
    let ticket = |prefix: &str| name.strip_prefix(prefix).and_then(|t| t.parse().ok());
    if let Some(lane) = ticket("lane:") {
        return Ok(lane);
    }
    let Some(reviewer) = ticket("reviewer:") else {
        return Err(CliError::Service(format!(
            "{name} may not take a build slot: only a lane or a reviewer job does"
        )));
    };
    let token_job = scope.and_then(|scope| scope.get("job")?.as_str());
    own_job(name, token_job, command)?;
    Ok(reviewer)
}

/// Whether `command`, sent under a reviewer job's token `name` minted for
/// `token_job`, is for that job alone: a take names it, and a claim or free
/// names a key held for it (`docs/design/pipeline.md`, section 2).
pub fn own_job(name: &str, token_job: Option<&str>, command: &SlotCommand) -> Result<(), CliError> {
    let job = match command {
        SlotCommand::Take { job, .. } => Some(job.as_str()),
        SlotCommand::Claim { key, .. } | SlotCommand::Free { key, .. } => {
            key.split_once(MARK).map(|(job, _)| job)
        }
        SlotCommand::Run { job, .. } => Some(job.as_str()),
    };
    match (token_job, job) {
        (Some(own), Some(job)) if own == job => Ok(()),
        _ => Err(CliError::Service(format!(
            "{name} may not take a build slot for another job: a reviewer job's token \
             runs its own job's builds only"
        ))),
    }
}

/// Whether `key` is a hold of one of `lane`'s jobs.
fn owned(store: &Store, lane: TicketId, key: &str) -> Result<(), CliError> {
    let Some((job, _)) = key.split_once(MARK) else {
        return Err(CliError::Service(format!("{key} is not a slot run's key")));
    };
    if !store.jobs(lane)?.into_iter().any(|row| row.key == job) {
        return Err(CliError::Service(format!(
            "{key} is not {lane}'s: a lane frees only its own slot"
        )));
    }
    Ok(())
}

/// The hosts whose slots may hold a key: a lane's host can have changed
/// since it took the slot, and a reviewer job's build runs on the review
/// worker when the job does.
fn hosts(config: &Config) -> impl Iterator<Item = &str> {
    config
        .hosts
        .keys()
        .map(String::as_str)
        .chain([config.service.host.as_str(), crate::store::REVIEW_WORKER])
}

/// `yard slot claim`: the guard of the slot `key`, running as `pid`, holds
/// it, for `lane`'s own job; refused when the slot was given back, so the
/// guard runs nothing, or when the claim cannot be kept.
pub fn claim(
    config: &Config,
    store: &Store,
    shared: &Shared,
    lane: TicketId,
    key: &str,
    pid: Option<u32>,
) -> Result<Output, CliError> {
    owned(store, lane, key)?;
    let mut claimed = false;
    for host in hosts(config) {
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

/// `yard slot free`: free the slot `key` holds, for `lane`'s own job, and
/// keep the build's peak memory, `peak_mem_mb`, when its guard measured one.
/// A key that holds none, given back already, is freed all the same.
pub fn free(
    config: &Config,
    store: &Store,
    shared: &Shared,
    lane: TicketId,
    key: &str,
    peak_mem_mb: Option<u32>,
) -> Result<Output, CliError> {
    owned(store, lane, key)?;
    for host in hosts(config) {
        shared.slots(host).free_key(key);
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

/// Whether anything of `hold`'s build is running on `host`: its guard, or the
/// command's process group, which outlives a guard that was killed. Known
/// only for a host yardd runs, where its processes can be asked after.
///
/// The guard records its own pid at its claim, and the command's group (the
/// command's pid) once the command runs, so the one recorded is checked as a
/// process and as a group.
pub fn guard_runs(config: &Config, host: &str, hold: &crate::store::SlotHold) -> bool {
    !config.remote(host) && guard_alive(hold)
}

/// Whether `hold`'s recorded guard pid runs here, as a process or a group.
pub fn guard_alive(hold: &crate::store::SlotHold) -> bool {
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
    use super::*;
    use crate::ports::job_runner::JobKind;
    use crate::service::gate::HoldLedger;
    use crate::store::SlotHold;
    use crate::store::testing::{store, ticket};
    use std::sync::{Arc, Mutex};

    fn config(worktrees: &Path) -> Config {
        let text = crate::config::testing::text("yard.db");
        let mut config = Config::parse(&text, Path::new("/tmp")).unwrap();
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
    );

    impl Kept {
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
        fn extended(&self, key: &str, until_ms: i64) {
            for hold in self.0.lock().unwrap().iter_mut() {
                if hold.key == key {
                    hold.until_ms = Some(until_ms);
                }
            }
        }
        fn runs_here(&self, _host: &str) -> bool {
            !self.2.load(std::sync::atomic::Ordering::SeqCst)
        }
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
        assert_eq!(lane.unwrap(), TicketId(530));
        let verify = caller(name, Some(&scope), &take("t-530-verify-1"));
        assert_eq!(verify.unwrap(), TicketId(530));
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
        assert_eq!(shared.slots(review).in_use(), 1);
        assert_eq!(shared.slots(&host).in_use(), 0);
        free(&config, &store, &shared, id, &key, None).unwrap();
        assert_eq!(shared.slots(review).in_use(), 0);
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

    /// Assert the waiter stays blocked, the slot stays held, and the hold's end
    /// moved to the future.
    fn assert_kept_and_extended(
        (ledger, shared, config, store, id, job, key): (
            Arc<Kept>,
            Arc<Shared>,
            Config,
            Store,
            TicketId,
            String,
            String,
        ),
        extended: bool,
    ) {
        let host = config.service.host.clone();
        let next = take(
            &config,
            &store,
            &shared,
            id,
            &job,
            Duration::from_millis(300),
            &mut never(),
        )
        .unwrap();
        assert!(next.value.get("slot").is_none(), "{:?}", next.value);
        assert_eq!(shared.slots(&host).in_use(), 1);
        assert!(shared.slots(&host).number(&key).is_some());
        let until = ledger.0.lock().unwrap()[0].until_ms.unwrap();
        let now = crate::ports::job_runner::remote::now_ms();
        assert_eq!(until > now, extended, "until {until}, now {now}");
    }

    #[test]
    fn a_claimed_hold_past_its_end_whose_guard_still_runs_is_extended_and_kept() {
        // This test process is a running pid.
        let held = expired_claim(i64::from(std::process::id()), false);
        assert_kept_and_extended(held, true);
    }

    #[test]
    fn a_claimed_hold_past_its_end_whose_command_group_survives_is_extended_and_kept() {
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
        assert_kept_and_extended(held, true);
        // SAFETY: ends the group this test started.
        unsafe { libc::kill(-(group as libc::pid_t), libc::SIGKILL) };
    }

    #[test]
    fn a_claimed_hold_past_its_end_on_a_worker_host_is_kept_as_it_was() {
        // The guard is not running, but yardd cannot ask a worker after it.
        let held = expired_claim(i64::from(i32::MAX), true);
        assert_kept_and_extended(held, false);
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
    /// past its end whose guard still runs is kept.
    #[test]
    fn a_restart_restores_an_unclaimed_hold_with_its_deadline_and_keeps_a_running_guards() {
        let config = config(Path::new("/tmp/yard-none"));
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
        };
        let unclaimed = SlotHold {
            claim_by_ms: Some(now + 30_000),
            ..hold("unclaimed", 1)
        };
        let overdue = SlotHold {
            claim_by_ms: Some(now - 1),
            ..hold("overdue", 2)
        };
        // Past its end: the guard is this very process, which runs.
        let running = SlotHold {
            until_ms: Some(1),
            guard_pid: Some(i64::from(std::process::id())),
            ..hold("running", 3)
        };
        let gone = SlotHold {
            until_ms: Some(1),
            guard_pid: Some(i64::from(i32::MAX)),
            ..hold("gone", 4)
        };
        // The command's group lives on after its leader is gone: the id
        // recorded is of a process that no longer exists.
        let mut leader = crate::testing::command("sh");
        leader.args(["-c", "sleep 300 &"]);
        std::os::unix::process::CommandExt::process_group(&mut leader, 0);
        let mut leader = leader.spawn().unwrap();
        let leader_pid = libc::pid_t::try_from(leader.id()).unwrap();
        leader.wait().unwrap();
        let group = SlotHold {
            until_ms: Some(1),
            guard_pid: Some(i64::from(leader_pid)),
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
        assert_eq!(slots.number(&group.key), Some(5));
        let left: Vec<String> = store
            .slot_holds(&host)
            .unwrap()
            .into_iter()
            .map(|held| held.key)
            .collect();
        assert_eq!(
            left,
            [
                unclaimed.key.clone(),
                running.key.clone(),
                group.key.clone()
            ]
        );
        // The running guard's hold is kept past its end for one more grace.
        let kept = store.slot_holds(&host).unwrap().remove(1);
        assert!(kept.until_ms.unwrap() > now);
        // Once the group is gone, so is the hold.
        // SAFETY: kill takes plain integers; a negative pid names the group.
        while unsafe { libc::kill(-leader_pid, libc::SIGKILL) } == 0 {
            std::thread::sleep(Duration::from_millis(10));
        }
        store.extend_slot_hold(&group.key, 1).unwrap();
        let again = Shared::new(8);
        crate::service::reserve_unfinished(&store, &config, &host, &again, &jobs, None, Some(&[]))
            .unwrap();
        assert_eq!(again.slots(&host).number(&group.key), None);
    }

    /// On a worker host the guard runs on the worker's machine, so yardd
    /// cannot ask after it: the worker names the guards it finds running, and
    /// a hold past its end is kept for one of them and dropped for none.
    #[test]
    fn a_restart_keeps_a_worker_hosts_hold_whose_guard_still_runs() {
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
        let config = Config::parse(&text, Path::new("/tmp")).unwrap();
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
        };
        let running = hold("running", 1, Some(i64::from(std::process::id())));
        let gone = hold("gone", 2, None);
        for held in [&running, &gone] {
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

    /// A worker host's ended hold is kept while its guards are unknown, and
    /// extended by the grace; the worker's register then names none running:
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
    /// when the worker's register names its guard running, and only then is
    /// its end moved on by the grace.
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
        assert!(kept[0].until_ms.is_some_and(|until| until > 1));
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
