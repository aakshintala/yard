//! Slot expiry and guard liveness, local and on workers. Edit when expiry changes.

use super::*;

/// Whether anything of `hold`'s build is running on `host`: its guard, or the
/// command's process group, which outlives a guard that was killed. Known
/// only for a host yardd runs, where its processes can be asked after.
pub fn guard_runs(config: &Config, host: &str, hold: &crate::store::SlotHold) -> bool {
    !config.remote(host) && build_runs(config, hold)
}

/// Whether yardd runs `host` itself, so it can kill and set aside there.
pub fn runs_here(config: &Config, host: &str) -> bool {
    let known = host == config.service.host || config.hosts.contains_key(host);
    known && !config.remote(host)
}

/// Whether `hold`'s build runs on this host: its command's process group has
/// a member (its leader the one recorded when it started), or its guard is
/// copying the build back, which it does before it frees the slot.
///
/// The guard records its own pid at its claim, and the command's group (the
/// command's pid) once the command runs, in its `.guards` file.
pub fn build_runs(config: &Config, hold: &crate::store::SlotHold) -> bool {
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
pub fn deadline_passed(
    config: &Config,
    hold: &crate::store::SlotHold,
    now_ms: i64,
    started_now: i64,
) -> bool {
    let timeout = config.repos.get(&hold.repo).map_or_else(
        || config.check_timeout(),
        |settings| config.repo_check_timeout(settings),
    );
    let limit =
        i64::try_from((timeout + super::super::gate::HOLD_GRACE).as_millis()).unwrap_or(i64::MAX);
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
pub fn expire_here(config: &Config, hold: &crate::store::SlotHold) -> Option<slots::Expired> {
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
pub fn expire_on_worker(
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

/// The keys of the running guards that could be `hold`'s: its worker's, or,
/// for a role session's hold (no repo), its account runner's, asked over the
/// job's saved route. An error when that runner cannot say.
pub(crate) fn guards_of(
    config: &Config,
    shared: &Shared,
    hold: &crate::store::SlotHold,
) -> Result<Vec<String>, String> {
    if !hold.repo.is_empty() {
        return guards_on_worker(shared, &hold.host);
    }
    let dir = config.jobs.state.join(hold.job());
    let route = crate::ports::job_runner::role::marked_route(&dir)
        .map_err(|error| error.to_string())?
        .filter(|route| route.host == hold.host)
        .ok_or_else(|| format!("{} has no saved route", hold.job()))?;
    let worker = shared
        .workers
        .get(&route.host)
        .ok_or_else(|| "the role's host is not connected".to_string())?;
    let reply = worker.call_for("cache", |id| Message::RoleCall {
        id,
        route: Box::new(route),
        call: Box::new(Message::Cache {
            id,
            call: CacheCall::Guards,
        }),
    });
    match reply {
        Ok(Message::Reply { ok, .. }) => listed(ok, &hold.host),
        Ok(other) => Err(format!("unexpected reply: {other:?}")),
        Err(error) => Err(error.to_string()),
    }
}

fn listed(reply: serde_json::Value, host: &str) -> Result<Vec<String>, String> {
    serde_json::from_value::<Option<Vec<String>>>(reply)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("{host}'s runner cannot list its guards"))
}

/// The keys of the guards `host`'s worker finds running now; an error when it
/// is not connected or cannot say.
fn guards_on_worker(shared: &Shared, host: &str) -> Result<Vec<String>, String> {
    listed(on_worker(shared, host, CacheCall::Guards)?, host)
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
