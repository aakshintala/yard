//! `yard gh-token`, `yard settings` and `yard status`.

mod backup;
mod gh_record;
mod github;
#[cfg(test)]
mod owner_availability_tests;
use crate::StoreConfig;
#[cfg(test)]
mod machine_tests;
pub(super) use gh_record::gh_record;
use github::{github_status, insert_github_status};

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{Value, json};

use super::super::actor::{self};
use super::super::authz;
use super::super::gate::BuildSlots;
use super::super::{Shared, holder};
use crate::cli::{CliError, Output};
use crate::config::Config;
use crate::dispatcher::{self, LaneUse, host_lanes, parked};
use crate::ports::clock::Clock;
use crate::ports::github::live::{GhToken, TokenCache};
use crate::store::machine_asks::ASLEEP;
use crate::store::{Reason, Store, StoreError, TicketState};

/// The waits a rented machine causes (worker.md section 6b).
const MACHINE_WAITS: [Reason; 2] = [Reason::HostWaking, Reason::HostSpend];

/// `yard gh-token`: a 1-hour token of the agents App for `repo` alone, with
/// the permissions [`authz::gh_token_permissions`] gives `actor`, with
/// `workflows` added when asked and `actor` holds the grant. Its
/// GitHub calls are logged with the actor, and the request itself writes one
/// `github_calls` row with the actor, the repo and how it ended, refused or
/// not. A token whose row cannot be written is withheld. The text is the
/// bare token; the value is `{token, expires_at}`.
pub(crate) fn gh_token(
    config: &Config,
    actor: &actor::Actor,
    repo: &str,
    workflows: bool,
    read_only: bool,
    tokens: &TokenCache,
) -> Result<Output, CliError> {
    let result = issue_gh_token(config, actor, repo, workflows, read_only, tokens);
    let outcome = match &result {
        Ok(_) => "granted",
        Err((outcome, _)) => outcome,
    };
    record_gh_token(config, actor, repo, outcome)?;
    let issued = result.map_err(|(_, error)| error)?;
    Ok(Output {
        value: serde_json::to_value(&issued)?,
        text: issued.token,
        code: 0,
        raw: false,
        notes: Vec::new(),
    })
}

/// The one `github_calls` row a `gh-token` request leaves.
pub(super) fn record_gh_token(
    config: &Config,
    actor: &actor::Actor,
    repo: &str,
    outcome: &str,
) -> Result<(), CliError> {
    let store = Store::open_configured(config, Arc::new(crate::ports::clock::SystemClock))?;
    store.record_github_call_for_account(
        &crate::store::GithubCall {
            app: "agents".to_string(),
            method: "gh-token".to_string(),
            route: repo.to_string(),
            status: None,
            remaining: None,
            rate_limit: None,
            rate_reset: None,
            rate_resource: None,
            installation_token: None,
            ticket: None,
            actor: Some(actor.name()),
            outcome: Some(outcome.to_string()),
            caller: None,
        },
        repo.split_once('/')
            .map(|(owner, _)| owner)
            .filter(|owner| !owner.is_empty()),
    )?;
    Ok(())
}

/// The token [`gh_token`] hands out, or the outcome its row records and the
/// error: `unconfigured`, `refused` or `github_error`.
// `PortError::Unavailable` now carries `HeldBy` (worker.md 6b), which grows
// `CliError` to just under the lint's limit; the outcome word tips it over.
#[allow(clippy::result_large_err)]
pub(super) fn issue_gh_token(
    config: &Config,
    actor: &actor::Actor,
    repo: &str,
    workflows: bool,
    read_only: bool,
    tokens: &TokenCache,
) -> Result<GhToken, (&'static str, CliError)> {
    let name = actor.name();
    if config.github.is_none() {
        let error = CliError::Service(crate::ports::github::NOT_CONNECTED.to_string());
        return Err(("unconfigured", error));
    }
    let Some(served) = config.repos.get(repo) else {
        let error = CliError::Service(format!("{repo} is not a repo yard serves"));
        return Err(("unconfigured", error));
    };
    let permissions =
        authz::gh_token_permissions(actor, workflows, read_only, config).ok_or_else(|| {
            let error = CliError::Service(format!("{name} may not get a GitHub token"));
            ("refused", error)
        })?;
    let github_error = |error: CliError| ("github_error", error);
    let github = crate::cli::live_github(config, &served.base_branch, tokens)
        .map_err(|error| github_error(error.into()))?
        .with_actor(name);
    github
        .scoped_token(repo, &permissions)
        .map_err(|error| github_error(CliError::Service(error.to_string())))
}

/// The `RUST_TEST_THREADS` each model job on `name` gets (worker.md section
/// 6c; 0 is none): the config's for a host in this process, the worker's as
/// its `capacity` gave it for any other, `None` before that or from an
/// older worker.
pub(super) fn test_threads_of(config: &Config, shared: &Shared, name: &str) -> Option<u32> {
    if name != crate::store::REVIEW_WORKER && !config.remote(name) {
        return Some(crate::config::Host::test_threads_of(config, name));
    }
    shared
        .workers
        .get(name)
        .and_then(|connection| connection.capacity())
        .and_then(|capacity| capacity.test_threads)
}

/// The `yard settings` payload and its text: per host in the config's
/// order, then the review worker while it is connected, whether it runs in
/// `yardd` or is connected, its worker's version and ceilings as its
/// `register` and latest `capacity` gave them, and its `test_threads`
/// (`docs/design/settings.md`, "Worker files"). A worker not connected has
/// no version or ceilings to show.
pub(crate) fn settings(config: &Config, shared: &Shared) -> (Value, String) {
    let count = |n: Option<u32>| n.map_or("none".to_string(), |n| n.to_string());
    let mut hosts = Vec::new();
    let mut lines = Vec::new();
    let review = crate::store::REVIEW_WORKER;
    let names = config
        .host_order()
        .into_iter()
        .map(String::as_str)
        .chain(shared.workers.get(review).map(|_| review));
    for name in names {
        let test_threads = test_threads_of(config, shared, name);
        let threads = test_threads.map_or("unknown".to_string(), |n| n.to_string());
        if name != review && !config.remote(name) {
            hosts.push(json!({
                "name": name,
                "display_name": crate::config::shown_host(name),
                "in_process": true,
                "connected": true,
                "version": crate::worker::protocol::VERSION,
                "test_threads": test_threads,
            }));
            lines.push(format!(
                "host {name}: runs in yardd, version {}; test_threads {threads}",
                crate::worker::protocol::VERSION,
                name = crate::config::shown_host(name)
            ));
            continue;
        }
        let Some(connection) = shared.workers.get(name) else {
            hosts.push(json!({
                "name": name,
                "display_name": crate::config::shown_host(name),
                "in_process": false,
                "connected": false,
                "test_threads": test_threads,
            }));
            lines.push(format!(
                "host {name}: not connected; test_threads {threads}",
                name = crate::config::shown_host(name)
            ));
            continue;
        };
        let version = connection.version();
        let capacity = connection.capacity();
        let ceilings = capacity
            .as_ref()
            .map(|c| json!({"lanes": c.lanes, "builds": c.builds, "jobs": c.jobs}));
        hosts.push(json!({
            "name": name,
            "display_name": crate::config::shown_host(name),
            "in_process": false,
            "connected": true,
            "version": version,
            "ceilings": ceilings,
            "test_threads": test_threads,
        }));
        let ceilings = match &capacity {
            Some(c) => format!(
                "ceilings lanes {}, builds {}, jobs {}",
                count(c.lanes),
                count(c.builds),
                count(c.jobs)
            ),
            None => "ceilings not yet sent".to_string(),
        };
        lines.push(format!(
            "host {name}: connected, worker version {}; {ceilings}; test_threads {threads}",
            version.as_deref().unwrap_or("unknown"),
            name = crate::config::shown_host(name)
        ));
    }
    (json!({"hosts": hosts}), lines.join("\n"))
}

/// The build a host's worker runs (t-719): yardd's own for a
/// host inside it; for a worker host, what its last `register` in this run
/// named, with why yardd refused it, if it did. `None` before any.
pub(super) fn worker_of(
    shared: &Shared,
    name: &str,
    in_process: bool,
) -> Option<crate::ports::job_runner::remote::WorkerSent> {
    use crate::worker::protocol::{BUILD, VERSION};
    match in_process {
        true => Some(crate::ports::job_runner::remote::WorkerSent {
            version: VERSION.to_string(),
            build: Some(BUILD.to_string()),
            ..Default::default()
        }),
        false => shared.workers.sent(name),
    }
}

pub(super) fn worker_json(worker: &Option<crate::ports::job_runner::remote::WorkerSent>) -> Value {
    worker.as_ref().map_or(Value::Null, |sent| {
        json!({
            "version": sent.version,
            "build": sent.build,
            "refused": sent.refused,
        })
    })
}

/// `; worker build <b>`, and `; refused: <why>` after it.
pub(super) fn worker_line(worker: &Option<crate::ports::job_runner::remote::WorkerSent>) -> String {
    let Some(sent) = worker else {
        return "; worker build unknown".to_string();
    };
    let mut line = format!(
        "; worker build {}",
        sent.build.as_deref().unwrap_or("unknown")
    );
    if let Some(why) = &sent.refused {
        line.push_str(&format!("; refused: {why}"));
    }
    line
}

/// What a worker's host serves (D-820-1): its `capacity`'s repos and
/// `only_marked`, `null` before one is heard or for a host in this process,
/// and what its open `host:<name>:serves_none` names. The text is
/// `; serves <repos>; only_marked <bool>`, then `; <what it names>`.
fn serving(
    shared: &Shared,
    conditions: &[crate::store::OpenCondition],
    name: &str,
    in_process: bool,
) -> (Value, Value, String) {
    if in_process {
        return (Value::Null, Value::Null, String::new());
    }
    let capacity = shared.workers.get(name).and_then(|c| c.capacity());
    let condition = crate::store::serves_none_condition(name);
    let none = conditions
        .iter()
        .find(|open| open.name == condition)
        .map(|open| {
            open.detail
                .clone()
                .unwrap_or_else(|| "Serves none".to_string())
        });
    let mut line = match &capacity {
        Some(capacity) => format!(
            "; serves {}; only_marked {}",
            match capacity.repos.is_empty() {
                true => "none".to_string(),
                false => capacity.repos.join(", "),
            },
            capacity.only_marked
        ),
        None => String::new(),
    };
    if let Some(none) = &none {
        line.push_str(&format!("; {none}"));
    }
    let serves = capacity.map_or(
        Value::Null,
        |capacity| json!({"repos": capacity.repos, "only_marked": capacity.only_marked}),
    );
    (serves, json!(none), line)
}

fn open_pr_status(
    config: &Config,
    store: &Store,
    shared: &Shared,
) -> Result<Vec<(String, dispatcher::OpenPrs, String)>, StoreError> {
    let effective = crate::settings::in_force(config, store)?;
    config
        .repos
        .iter()
        .filter(|(_, settings)| !settings.access_only)
        .map(|(repo, _)| {
            let prs = dispatcher::open_prs(store, &effective, shared, repo)?;
            Ok((
                repo.clone(),
                prs,
                format!("open PRs: {} of {}", prs.open, prs.limit),
            ))
        })
        .collect()
}

/// The `yard status` payload and its text: launching, red mains, running
/// tickets, per-host `lane_cap_waiting` (open waits for a lane on that host,
/// also shown as `waiting for a lane` in text), `parked` (the ids this host holds that are stopped; the text
/// line `parked, claim kept here: <ids>`, left out when there are
/// none), `parks` (every parked ticket with its reason, taker and since
/// when, and `unparks`, the trigger a stop's `--until` left, or null; the
/// text line `parked: <n>` counts them), builds and
/// `conditions` (every open wait condition: name, role, since when, the
/// tickets waiting, whether it alerted, and what its alert names),
/// `dropped_events` (event rows a lenient read dropped since start; the text
/// line `dropped unparseable events since start: ...`, left out at zero), and
/// `stale_quarantine` (each quarantine entry on a repo's main whose first
/// line names a closed ticket, as the merge step last read main, closed as of this read: `repo`,
/// `path`, `ticket`, `since`; a `quarantine names closed <ticket>: <path>`
/// line under its repo, t-1228), and `long_tick` (`{running_secs, step}` of a
/// dispatcher tick that has run [`dispatcher::LONG_TICK_MINUTES`] or more,
/// else null; the text line `dispatcher: this tick has run <age>, now <step>`;
/// with no tick running and none finished within the limit, and yard not
/// paused, the text line `dispatcher: stopped: no tick has finished since
/// <time>`).
/// `GET /api/status` returns the same payload.
fn work_status(
    config: &Config,
    store: &Store,
    parks: &[crate::store::Park],
) -> Result<(Value, String), StoreError> {
    let mut work = store.work_in_progress(parks)?;
    let open_repos: BTreeSet<_> = store
        .open_tickets()?
        .into_iter()
        .map(|ticket| ticket.repo)
        .collect();
    work.retain(|repo, _| {
        !config
            .repos
            .get(repo)
            .is_some_and(|settings| settings.access_only)
            || open_repos.contains(repo)
    });
    for (repo, settings) in &config.repos {
        if !settings.access_only || open_repos.contains(repo) {
            work.entry(repo.clone()).or_insert(0);
        }
    }
    let total: usize = work.values().sum();
    let limit = crate::settings::in_force(config, store)?.started_limit;
    let mut text = format!(
        "\nwork in progress: {total}, limit {}",
        limit
            .map(|n| n.to_string())
            .unwrap_or_else(|| "unset".into())
    );
    for (repo, count) in &work {
        text += &format!("\n  {repo}: {count}");
    }
    Ok((json!({"total": total, "limit": limit, "repos": work}), text))
}

#[allow(clippy::large_stack_frames)] // Status assembles its existing whole-service report; work adds one small value.
pub(crate) fn status(
    config: &Config,
    clock: &Arc<dyn Clock>,
    shared: &Shared,
) -> Result<(Value, String), StoreError> {
    let store = Store::open_configured(config, clock.clone())?;
    let mut held = Vec::new();
    for name in config.hosts.keys() {
        held.extend(store.held_by(&holder(name))?);
    }
    let parked = parked(&store, &held)?;
    let parks = store.parks()?;
    // A merge-held ticket keeps its lane only while its work is not saved or
    // a job of it runs (move.md, section 3): those that hold a claim and take
    // a lane now are the lanes merge holds take.
    let merge_held = store.merge_holds()?;
    // Tickets whose merge waits for a second review or a role's approval
    // (move.md, "A second review for named paths").
    let open_waits = store.open_waits()?;
    let second_review: Vec<_> = open_waits
        .iter()
        .filter(|open| open.cause.as_deref() == Some("second_review"))
        .collect();
    // Tickets whose merge waits on a host check, with the host, so a long
    // queue on it shows (repos.md section 2).
    let host_check: Vec<_> = open_waits
        .iter()
        .filter(|open| open.cause.as_deref() == Some("host_check"))
        .collect();
    // Tickets whose conflict waits for an overlapping ticket ahead
    // (conductor-holes.md section 4).
    let overlap: Vec<_> = open_waits
        .iter()
        .filter(|open| open.cause.as_deref() == Some(dispatcher::OVERLAP))
        .collect();
    let mut merge_held_lanes = 0;
    for (ticket, _) in &merge_held {
        if held.contains(ticket) && dispatcher::takes_lane(&store, *ticket)? {
            merge_held_lanes += 1;
        }
    }
    let conditions = store.open_conditions()?;
    let dispatch_stops = store.dispatch_stops()?;
    let lanes = host_lanes(&store, config, shared, &config.service.host)?;
    let lane_cap = dispatcher::caps(&store, config, shared, &config.service.host)?.lanes;
    let state = shared.lock().clone();
    let long_tick = shared.tick.long(clock.monotonic());
    let stopped = shared
        .tick
        .stalled(clock.monotonic(), config.service.tick_secs)
        .filter(|stall| stall.step.is_none() && !state.paused);
    // Worked out at each ask from the config and key file as they now stand,
    // as each send does, so a chmod or a reload shows at once.
    let push_off = crate::push::apns::off_or_key_refused(config);
    let slots = shared.slots(&config.service.host);
    // The lanes held with no model job running: on CI, between steps, or
    // waiting for a job slot (worker.md section 6a).
    // A job sent to the review worker runs under its slots, so a lane whose
    // review or verify job runs there is not waiting either.
    let review_running = shared.slots(crate::store::REVIEW_WORKER).job_tickets();
    let waiting = |taking: &[crate::types::TicketId], slots: &BuildSlots| {
        let running = slots.job_tickets();
        taking
            .iter()
            .filter(|id| !running.contains(id) && !review_running.contains(id))
            .count()
    };
    let jobs_text = |slots: &BuildSlots, cap: Option<u32>| match cap {
        Some(cap) => format!("{} of {cap}", slots.jobs_in_use()),
        None => slots.jobs_in_use().to_string(),
    };
    let job_cap = dispatcher::job_caps(&store, config, shared, &config.service.host, lane_cap)?.cap;
    let mut hosts = Vec::new();
    let mut host_lines = Vec::new();
    for name in config.host_order() {
        let caps = dispatcher::caps(&store, config, shared, name)?;
        let host_slots = shared.slots(name);
        let here = host_lanes(&store, config, shared, name)?;
        // On GitHub's checks with no lane (worker.md section 6a).
        let released = here.released.len();
        let at_merge = at_merge_text(here.at_merge.len());
        let taking = here.taking;
        let in_use = taking.len();
        let waiting_here = waiting(&taking, &host_slots);
        let lane_cap_waiting = open_waits
            .iter()
            .filter(|wait| wait.reason == "lane_cap" && wait.host.as_deref() == Some(name.as_str()))
            .count();
        // Tickets a rented machine keeps waiting, with why (worker.md
        // section 6b).
        let machine_waits: Vec<_> = open_waits
            .iter()
            .filter(|wait| wait.host.as_deref() == Some(name.as_str()))
            .filter(|wait| MACHINE_WAITS.iter().any(|why| why.name() == wait.reason))
            .collect();
        // The lanes held for a repo here, each with the lanes its tickets
        // take now (repos.md section 5, "Lanes held for a repo").
        let reserve = dispatcher::reserve_use(&store, config, name, &taking)?;
        let job_cap_here = dispatcher::job_caps(&store, config, shared, name, caps.lanes)?.cap;
        let in_process = !config.remote(name);
        let connected = dispatcher::connected(config, shared, name);
        let down_since = super::super::hosts::down_since(&store, config, shared, name)?;
        let now = crate::ports::job_runner::remote::now_ms();
        let alert = super::super::hosts::alerting(config, down_since, now);
        // Asleep is not down (machines.md section 3).
        let asleep = store
            .live_rented_machine(name)?
            .filter(|machine| !connected && down_since.is_none() && machine.wanted == ASLEEP)
            .map(|machine| machine.why);
        // The guarded disks' free space and, for a host whose builds run
        // here, each slot directory's size (repos.md section 3).
        let gauges = host_slots.gauges();
        let disks: Vec<String> = gauges
            .iter()
            .flat_map(|read| &read.disks)
            .map(|disk| format!("{} {} GB free", disk.path, disk.free_gb))
            .collect();
        let slot_dirs = match connected {
            true => super::super::slot::slot_dirs(config, shared, name),
            false => Vec::new(),
        };
        let mut sizes: Vec<String> = slot_dirs
            .iter()
            .map(|size| format!("{} {} {} GB", size.repo, size.dir, size.gb))
            .collect();
        if !disks.is_empty() {
            sizes.insert(0, format!("disks: {}", disks.join(", ")));
        }
        let (held_json, held_line) = held_slots(&store, name, store.now().0)?;
        let test_threads = test_threads_of(config, shared, name);
        let worker = worker_of(shared, name, in_process);
        let (serves, serves_none, serving_line) = serving(shared, &conditions, name, in_process);
        // A worker host's token, when it needs saying; yardd's own host
        // has no worker.
        let token = match in_process {
            true => None,
            false => super::super::workers::token_state(&store, name)?,
        };
        let role_members = store.role_machine_members(name)?;
        hosts.push(json!({
            "name": name,
            "display_name": crate::config::shown_host(name),
            "connected": connected,
            "role_hold": store.role_host_hold(name)?,
            "claude_sign_in": store.machine_sign_in(name)?.map(|kept| json!({
                "made": kept.made, "days": kept.days,
            })),
            "role_members": role_members,
            "last_seen": shared.workers.last_ack(name),
            "role_readiness": if name != &config.service.host { "remote; see role holds and tool checks" } else { "local; see role holds and tool checks" },
            "in_process": in_process,
            "slot_dirs": slot_dirs.iter().map(|size| json!({
                "repo": size.repo, "dir": size.dir, "slot_dir_gb": size.gb,
            })).collect::<Vec<_>>(),
            "down_since": down_since,
            "alert": alert,
            "asleep": asleep,
            "lanes": lanes_json(in_use, caps.lanes, waiting_here, released, here.at_merge.len()),
            "lane_cap_waiting": lane_cap_waiting,
            "machine_waiting": machine_waits.iter().map(|wait| json!({
                "ticket": wait.ticket, "reason": wait.reason, "cause": wait.cause,
            })).collect::<Vec<_>>(),
            "reserve": reserve.iter().map(|hold| json!({
                "repo": hold.repo, "held": hold.held, "used": hold.used,
            })).collect::<Vec<_>>(),
            "job_slots": {"in_use": host_slots.jobs_in_use(), "cap": job_cap_here},
            "builds": {"in_use": host_slots.in_use(), "cap": caps.builds},
            "test_threads": test_threads,
            "guards": host_slots.gauges_json(),
            "held": held_json,
            "kept": kept_json(&host_slots),
            "worker_token": super::super::workers::TokenState::json(token),
            "worker": worker_json(&worker),
            "serves": serves,
            "serves_none": serves_none,
        }));
        let standing = match (connected, down_since) {
            (true, _) => "connected".to_string(),
            (false, Some(at)) if alert => format!(
                "DOWN since {at} (ms since the epoch), over host_alert_secs; if it will not \
                 return, yard host forget {name}"
            ),
            (false, Some(at)) => format!("down since {at} (ms since the epoch)"),
            (false, None) => match &asleep {
                Some(why) => format!("asleep: {why}"),
                None => "never connected".to_string(),
            },
        };
        let past: Vec<String> = crate::gauges::Limit::ALL
            .into_iter()
            .filter_map(|limit| {
                host_slots
                    .passed(limit)
                    .map(|why| format!("; past its {} floor: {why}", limit.name()))
            })
            .collect();
        host_lines.push(format!(
            "\nhost {name}: {standing}; lanes {in_use} of {}; waiting {waiting_here}; jobs {}; builds {} of {}; test_threads {}{}",
            caps.lanes,
            jobs_text(&host_slots, job_cap_here),
            host_slots.in_use(),
            caps.builds,
            test_threads.map_or("unknown".to_string(), |n| n.to_string()),
            past.concat(), name = crate::config::shown_host(name)));
        for member in role_members["roles"].as_array().into_iter().flatten() {
            host_lines.push(format!(
                "; role {} A-{}: {}",
                member["role"].as_str().unwrap_or("unknown"),
                member["activation"].as_i64().unwrap_or_default(),
                member["machines"]["state"].as_str().unwrap_or("unknown")
            ));
        }
        for helper in role_members["helpers"].as_array().into_iter().flatten() {
            host_lines.push(format!(
                "; helper job {}: {}",
                helper["job"].as_i64().unwrap_or_default(),
                helper["status"].as_str().unwrap_or("unknown")
            ));
        }
        let role_hold = store.role_host_hold(name)?;
        host_lines.push(format!(
            "; role startup hold: {}; failures {}",
            role_hold["held"], role_hold["failures"]
        ));
        if let Some(remedy) = role_hold["remedy"].as_str() {
            host_lines.push(format!("; resume: {remedy}"));
        }
        host_lines.push(format!(
            "; role readiness: {}",
            if name != &config.service.host {
                "remote; see role holds and tool checks"
            } else {
                "local; see role holds and tool checks"
            }
        ));
        host_lines.push(format!("; waiting for a lane {lane_cap_waiting}"));
        for wait in &machine_waits {
            let cause = wait.cause.as_deref().map(|cause| format!(" ({cause})"));
            host_lines.push(format!(
                "; {} waits {}{}",
                wait.ticket,
                wait.reason,
                cause.unwrap_or_default()
            ));
        }
        host_lines.push(format!("; on checks without a lane {released}"));
        host_lines.push(at_merge);
        if !reserve.is_empty() {
            let holds: Vec<String> = reserve
                .iter()
                .map(|hold| format!("{} uses {} of {} held", hold.repo, hold.used, hold.held))
                .collect();
            host_lines.push(format!("; reserve: {}", holds.join(", ")));
        }
        host_lines.push(worker_line(&worker));
        host_lines.push(serving_line);
        if let Some(token) = token {
            host_lines.push(format!("; {}", token.line(name)));
        }
        if !sizes.is_empty() {
            host_lines.push(format!("\n  {}", sizes.join("; ")));
        }
        host_lines.extend(held_line);
        host_lines.extend(kept_line(&host_slots));
    }
    // The review worker registers as its own host, with job slots and no
    // lanes (worker.md section 6a); it is shown while connected, and when
    // yardd refused it, as not connected with why (t-719).
    let review = crate::store::REVIEW_WORKER;
    let review_connected = shared.workers.get(review).is_some();
    let review_refused =
        worker_of(shared, review, false).is_some_and(|sent| sent.refused.is_some());
    let (review_held, review_held_line) = held_slots(&store, review, store.now().0)?;
    // Holds a restart kept show with their host even when it is not connected.
    if review_connected || review_refused || !review_held.is_empty() {
        let review_slots = shared.slots(review);
        let cap = dispatcher::job_caps(&store, config, shared, review, 0)?.cap;
        let worker = worker_of(shared, review, false);
        hosts.push(json!({
            "name": review,
            "connected": review_connected,
            "in_process": false,
            "job_slots": {"in_use": review_slots.jobs_in_use(), "cap": cap},
            "test_threads": test_threads_of(config, shared, review),
            "held": review_held,
            "kept": kept_json(&review_slots),
            "worker": worker_json(&worker),
        }));
        host_lines.push(format!(
            "\nhost {review}: {}; jobs {}; test_threads {}{}",
            if review_connected {
                "connected"
            } else {
                "not connected"
            },
            jobs_text(&review_slots, cap),
            test_threads_of(config, shared, review)
                .map_or("unknown".to_string(), |n| n.to_string()),
            worker_line(&worker)
        ));
        host_lines.extend(review_held_line);
        host_lines.extend(kept_line(&review_slots));
    }
    let unplaced: Vec<_> = state
        .unplaced
        .iter()
        .map(|(ticket, (repo, why))| json!({"ticket": ticket, "repo": repo, "why": why}))
        .collect();
    let costless = store.jobs_without_cost()?;
    let at_zero = store.jobs_at_zero()?;
    // Each repo's release hold (order.md, Amendment 2026-12-09): the merges
    // held are the tickets waiting on `release:<repo>`.
    let releases: Vec<(String, Value, String)> = state
        .release
        .iter()
        .filter(|(repo, _)| {
            !config
                .repos
                .get(*repo)
                .is_some_and(|settings| settings.access_only)
        })
        .map(|(repo, release)| {
            let held = conditions
                .iter()
                .find(|open| open.name == crate::store::release_condition(repo))
                .map_or(0, |open| open.tickets.len());
            let (value, line) = match release {
                super::super::hold::Release::Unread => (
                    json!({"repo": repo, "state": "unread"}),
                    "release: not read yet, so merges are held".to_string(),
                ),
                super::super::hold::Release::Green => (
                    json!({"repo": repo, "state": "green"}),
                    "release: green".to_string(),
                ),
                super::super::hold::Release::Red(run) => (
                    json!({
                        "repo": repo,
                        "state": "red",
                        "since": run.since,
                        "run": run.run,
                        "url": run.url,
                        "failed": run.failed,
                        "held": held,
                    }),
                    format!(
                        "release: red since {}, run {}, {held} merges held",
                        crate::store::shown_at(run.since),
                        run.run
                    ),
                ),
            };
            (repo.clone(), value, line)
        })
        .collect();
    // Each repo's open ticket PRs against the effective limit (order.md
    // section 3). A live setting applies at its next use, including status.
    let open_prs = open_pr_status(config, &store, shared)?;
    // A red main whose repo sets `red_main_holds_merges = false` is red and
    // holds nothing (order.md, Amendment 2026-12-12).
    let (red_held, red_not_held): (Vec<String>, Vec<String>) = state
        .red
        .iter()
        .filter(|repo| {
            !config
                .repos
                .get(*repo)
                .is_some_and(|settings| settings.access_only)
        })
        .cloned()
        .partition(|repo| {
            config
                .repos
                .get(repo)
                .is_none_or(|settings| settings.red_main_holds_merges)
        });
    // Quarantine entries on main that name a closed ticket, as the merge
    // step last read main (repos.md section 2, t-1228): each is repointed at
    // an open ticket or deleted.
    let mut stale_quarantine = Vec::new();
    for entry in store.stale_quarantine()? {
        if config
            .repos
            .get(&entry.repo)
            .is_some_and(|repo| repo.access_only)
        {
            continue;
        }
        // Read now, so an entry whose ticket closed since the last merge
        // check is listed without waiting for another merge.
        match store.ticket(entry.ticket) {
            Ok(named) if named.state == TicketState::Closed => stale_quarantine.push(entry),
            Ok(_) | Err(StoreError::NoTicket(_)) => {}
            Err(error) => return Err(error),
        }
    }
    let stale_lines: Vec<(&str, String)> = stale_quarantine
        .iter()
        .map(|entry| {
            let line = format!("quarantine names closed {}: {}", entry.ticket, entry.path);
            (entry.repo.as_str(), line)
        })
        .collect();
    // What each park's stop left to unpark it, one entry for each of `parks`.
    let unparks = parks
        .iter()
        .map(|park| store.pending_until(park.ticket))
        .collect::<Result<Vec<_>, _>>()?;
    let sweep_waits = parks
        .iter()
        .map(|park| store.stop_sweep_wait(park.ticket))
        .collect::<Result<Vec<_>, _>>()?;
    let (github_usage, github_text) = github_status(&store)?;
    let outage = store.outage()?;

    let role_machines = config
        .role_names()
        .iter()
        .map(|name| Ok(json!({"role": name, "machines": store.role_machines(name)?})))
        .collect::<Result<Vec<_>, StoreError>>()?;
    let mut value = json!({
        "role_machines": &role_machines,
        "host": config.service.host,
        "paused": state.paused,
        "pause_reason": state.pause_reason,
        "paused_repos": state.paused_repos_json(),
        "access_only_repos": config.repos.iter().filter(|(_, repo)| repo.access_only).map(|(name, _)| name).collect::<Vec<_>>(),
        "red": red_held.iter().chain(&red_not_held).collect::<Vec<_>>(),
        "red_merges_not_held": red_not_held,
        "release": releases.iter().map(|(_, value, _)| value).collect::<Vec<_>>(),
        "open_prs": open_prs.iter().map(|(repo, prs, _)| json!({
            "repo": repo, "open": prs.open, "limit": prs.limit,
        })).collect::<Vec<_>>(),
        "running": state.running,
        "parked": parked,
        "parks": parks.iter().zip(&unparks).zip(&sweep_waits).map(|((park, unparks), sweep)| json!({
            "ticket": park.ticket,
            "reason": park.reason,
            "taker": park.taker,
            "since": park.since,
            "unparks": unparks,
            "sweep_wait": sweep,
        })).collect::<Vec<_>>(),
        "merge_held": merge_held.iter().map(|(ticket, hold)| json!({
            "ticket": ticket,
            "by": hold.by,
            "why": hold.why,
            "since": hold.since,
        })).collect::<Vec<_>>(),
        "merge_held_lanes": merge_held_lanes,
        "second_review": second_review.iter().map(|open| json!({
            "ticket": open.ticket,
            "detail": open.detail,
            "since": open.since.0,
        })).collect::<Vec<_>>(),
        "host_check": host_check.iter().map(|open| json!({
            "ticket": open.ticket,
            "host": open.host,
            "detail": open.detail,
            "since": open.since.0,
        })).collect::<Vec<_>>(),
        "overlap": overlap.iter().map(|open| json!({
            "ticket": open.ticket,
            "detail": open.detail,
            "since": open.since.0,
        })).collect::<Vec<_>>(),
        "conditions": conditions.iter().map(|open| json!({
            "name": open.name,
            "role": open.role,
            "since": open.since,
            "tickets": open.tickets,
            "alerted": open.alerted,
            "detail": open.detail,
        })).collect::<Vec<_>>(),
        "lanes": lanes_json(
            lanes.taking.len(),
            lane_cap,
            waiting(&lanes.taking, &slots),
            lanes.released.len(),
            lanes.at_merge.len(),
        ),
        "job_slots": {"in_use": slots.jobs_in_use(), "cap": job_cap},
        "builds": {"in_use": slots.in_use(), "cap": slots.cap()},
        "hosts": hosts,
        "unplaced": unplaced,
        "keys": state.keys,
        // `yardd`'s own, which `yard doctor` prints.
        "memory": crate::memory::own().map(|own| json!({
            "now_bytes": own.now_bytes,
            "peak_bytes": own.peak_bytes,
            "allocator": crate::memory::allocator(),
        })),
        // The newest sample's, percent of one core; null for a run's first.
        "cpu_percent": store.latest_yardd_cpu_percent()?,
        "push": {
            "off": push_off.as_ref().map(|(line, _)| line),
            "key_refused": push_off.as_ref().is_some_and(|(_, refused)| *refused),
        },
        "jobs_without_cost": costless,
        "jobs_at_zero": at_zero,
        "dispatch_stops": dispatch_stops,
        "dropped_events": crate::store::event_read::dropped_count(),
        "stale_quarantine": stale_quarantine,
        // The switch itself, which `yard-setup` reads: a down or refused
        // review worker does not say whether trust is on.
        "review_trust": store.review_trusted()?,
        "outage": outage.map(|outage| json!({
            "from": outage.from.0,
            "to": outage.to.0,
            "text": outage.text(),
        })),
        "long_tick": long_tick.map(|tick| json!({
            "running_secs": tick.ran.as_secs(),
            "step": tick.step,
        })),
    });
    insert_github_status(&mut value, github_usage);
    let mut text = match (state.paused, &state.pause_reason) {
        (true, Some(reason)) => format!("launching: paused: {reason}"),
        (true, None) => "launching: paused".to_string(),
        (false, _) => "launching: on".to_string(),
    };
    // The last gap yardd ran nothing through, for 24 hours after it came back
    // (identities.md section 3, "Sleep and restarts").
    if let Some(outage) = &outage {
        text += &format!("\n{}", outage.text());
    }
    let list = |items: Vec<String>| match items.is_empty() {
        true => "none".to_string(),
        false => items.join(", "),
    };
    // Each repo paused on its own, apart from the global pause
    // (settings.md, "A pause for one repo").
    let now = store.now();
    for (repo, pause) in state.paused_repos.iter().filter(|(repo, _)| {
        !config
            .repos
            .get(*repo)
            .is_some_and(|settings| settings.access_only)
    }) {
        let minutes = (now.0 - pause.since.0).max(0) / 60_000;
        text += &format!(
            "\nlaunching for {repo}: paused by {} {} ago",
            pause.by,
            age(minutes)
        );
        if let Some(reason) = &pause.reason {
            text += &format!(": {reason}");
        }
    }
    for (repo, _) in config
        .repos
        .iter()
        .filter(|(_, settings)| settings.access_only)
    {
        text += &format!("\n{repo}: access only");
    }
    if let Some(tick) = long_tick {
        let minutes = i64::try_from(tick.ran.as_secs() / 60).unwrap_or(i64::MAX);
        text += &format!(
            "\ndispatcher: this tick has run {}, now {}",
            age(minutes),
            tick.step
        );
    }
    if let Some(stall) = stopped {
        text += &format!(
            "\ndispatcher: stopped: no tick has finished since {}",
            crate::store::shown_at(stall.since)
        );
    }
    text += &format!("\nred main, merges held: {}", list(red_held));
    let mut repo_lines: std::collections::BTreeMap<&str, Vec<&str>> = Default::default();
    for repo in &red_not_held {
        repo_lines
            .entry(repo.as_str())
            .or_default()
            .push("main: red, merges not held");
    }
    for (repo, _, line) in &releases {
        repo_lines.entry(repo.as_str()).or_default().push(line);
    }
    for (repo, _, line) in &open_prs {
        repo_lines.entry(repo.as_str()).or_default().push(line);
    }
    for (repo, line) in &stale_lines {
        repo_lines.entry(repo).or_default().push(line);
    }
    for (repo, lines) in repo_lines {
        text += &format!("\nrepo {repo}:");
        for line in lines {
            text += &format!("\n  {line}");
        }
    }
    let mut running = Vec::new();
    for id in &state.running {
        // One entry a ticket, naming its group's running members.
        running.push(match store.members_at(&store.ticket(*id)?)? {
            Some(members) if !members.is_empty() => format!("{id} ({members})"),
            _ => id.to_string(),
        });
    }
    text += &format!("\nrunning: {}", list(running));
    text += &match parks.len() {
        0 => "\nparked: none".to_string(),
        count => format!("\nparked: {count}"),
    };
    if !parked.is_empty() {
        let held: Vec<String> = parked.iter().map(ToString::to_string).collect();
        text += &format!("\nparked, claim kept here: {}", held.join(", "));
    }
    let ids = merge_held.iter().map(|(ticket, _)| ticket.to_string());
    text += &format!("\nmerge held: {}", list(ids.collect()));
    if !merge_held.is_empty() {
        text += &format!(" ({merge_held_lanes} lanes held by merge holds)");
    }
    for open in &second_review {
        text += &format!(
            "\nmerge waits on a second review: {}: {}",
            open.ticket,
            open.detail.as_deref().unwrap_or("")
        );
    }
    for open in &host_check {
        text += &format!(
            "\nmerge waits on a host check: {} on {}: {}",
            open.ticket,
            open.host.as_deref().unwrap_or(""),
            open.detail.as_deref().unwrap_or("")
        );
    }
    for open in &overlap {
        text += &format!(
            "\nmerge waits on an overlapping ticket ahead: {}: {}",
            open.ticket,
            open.detail.as_deref().unwrap_or("")
        );
    }
    text += &format!("\nlanes: {} of {lane_cap}", lanes.taking.len());
    text += &format!("\nwaiting: {}", waiting(&lanes.taking, &slots));
    text += &format!("\njobs: {}", jobs_text(&slots, job_cap));
    text += &format!("\nbuilds: {} of {}", slots.in_use(), slots.cap());
    text += &without_lane_text(&lanes);
    if let Some(line) = crate::store::event_read::status_line() {
        text += &format!("\n{line}");
    }
    text += &github_text;
    text += &host_lines.concat();
    for role in &role_machines {
        // A role with one default machine has no line.
        if role["machines"]["hosts"].is_array()
            && let Some(words) = crate::cli::doctor::new_work(&role["machines"])
        {
            text += &format!("\nrole {}: {words}", role["role"].as_str().unwrap_or("-"));
        }
    }
    for (ticket, (repo, why)) in &state.unplaced {
        text += &format!("\nunplaced: {ticket} ({repo}): {why}");
    }
    for (step, runners) in &costless {
        for (runner, jobs) in runners {
            text += &format!(
                "\njobs_without_cost: {step}\t{runner}\t{} without cost ({} before cost_source)",
                jobs.count, jobs.before_source
            );
        }
    }
    for (step, count) in &at_zero {
        text += &format!("\njobs_at_zero: {step}\t{count}");
    }
    for ((park, unparks), sweep) in parks.iter().zip(&unparks).zip(&sweep_waits) {
        let minutes = (now.0 - park.since.0).max(0) / 60_000;
        text += &format!(
            "\npark: {}\t{}\t{}\t{}",
            park.ticket,
            park.reason,
            park.taker,
            age(minutes)
        );
        if let Some(sweep) = sweep {
            text += &format!(
                "\twaiting for sweep at {} (waiting {})",
                crate::store::shown_at(crate::types::Timestamp(sweep.at)),
                age((now.0 - sweep.since).max(0) / 60_000)
            );
        }
        if let Some(trigger) = unparks {
            let trigger = crate::store::shown_trigger(trigger);
            text += &format!("\tunparks when {trigger}");
        }
    }
    for (key, ticket) in &state.unstopped {
        text += &stuck_stop_line(&store, now, key, *ticket, state.stuck_stops.get(key))?;
    }
    for (ticket, hold) in &merge_held {
        let minutes = (now.0 - hold.since.0).max(0) / 60_000;
        text += &format!(
            "\nmerge hold: {ticket}\t{}\t{}\t{}",
            hold.by,
            age(minutes),
            hold.why
        );
    }
    for open in &conditions {
        let minutes = (now.0 - open.since.0).max(0) / 60_000;
        text += &format!(
            "\nwait: {}\t{}\t{} tickets\t{}",
            open.name,
            open.role,
            open.tickets.len(),
            age(minutes)
        );
        if let Some(detail) = &open.detail {
            text += &format!("\t{detail}");
        }
    }
    for stop in &dispatch_stops {
        text += &format!("\n{}", stop.line());
    }
    text += &backup::text(
        &store,
        &config.service.backup_push,
        &config.service.backup_push_hourly,
    )?;
    let (work_value, work_text) = work_status(config, &store, &parks)?;
    value["work_in_progress"] = work_value;
    text += &work_text;
    let owner_line = crate::owner_availability::line(&store)?;
    value["owner_availability"] = json!(owner_line);
    text += &format!("\n{owner_line}");
    Ok((value, text))
}

/// The line for a job yardd is still trying to stop (t-888): job, ticket,
/// host, how long its stop has failed and the last error.
fn stuck_stop_line(
    store: &Store,
    now: crate::types::Timestamp,
    key: &str,
    ticket: crate::types::TicketId,
    stuck: Option<&crate::service::StuckStop>,
) -> Result<String, StoreError> {
    let job = store
        .jobs(ticket)?
        .into_iter()
        .find(|job| job.key == key)
        .map_or_else(|| key.to_string(), |job| job.id.to_string());
    Ok(match stuck {
        Some(stuck) => format!(
            "\nstopping: job {job}\t{ticket}\t{}\t{}\t{}",
            stuck.host,
            age((now.0 - stuck.since.0).max(0) / 60_000),
            stuck.error
        ),
        None => format!("\nstopping: job {job}\t{ticket}"),
    })
}

/// An age in whole minutes, as `45m`, `3h 5m` or `2d 4h`.
pub(super) fn age(minutes: i64) -> String {
    match minutes {
        m if m < 60 => format!("{m}m"),
        m if m < 24 * 60 => format!("{}h {}m", m / 60, m % 60),
        m => format!("{}d {}h", m / (24 * 60), m / 60 % 24),
    }
}

/// A `lanes` object: a host's, or all hosts'.
fn lanes_json(
    in_use: usize,
    cap: impl serde::Serialize,
    waiting: impl serde::Serialize,
    released: usize,
    at_merge: usize,
) -> Value {
    json!({
        "in_use": in_use, "cap": cap, "waiting": waiting,
        "released": released, "at_merge": at_merge,
    })
}

/// The host line's part for `count` tickets waiting at merge without a lane;
/// empty when there is none.
fn at_merge_text(count: usize) -> String {
    if count == 0 {
        return String::new();
    }
    format!("; waiting to merge without a lane {count}")
}

/// The global lines for the tickets without a lane (worker.md section 6a).
fn without_lane_text(lanes: &LaneUse) -> String {
    let at_merge = lanes.at_merge.len();
    let mut text = format!("\non checks without a lane: {}", lanes.released.len());
    if at_merge > 0 {
        text += &format!("\nwaiting to merge without a lane: {at_merge}");
    }
    text
}

/// The build slot kept for a ticket that waited for one, with the seconds
/// left once its job started (worker.md section 6); null when none is.
fn kept_json(slots: &BuildSlots) -> Value {
    match slots.kept() {
        Some((ticket, left)) => json!({"ticket": ticket, "left_secs": left}),
        None => Value::Null,
    }
}

/// [`kept_json`] as a text line.
fn kept_line(slots: &BuildSlots) -> Option<String> {
    let (ticket, left) = slots.kept()?;
    Some(match left {
        Some(left) => format!("\n  kept: a build slot for {ticket}, {left}s left"),
        None => format!("\n  kept: a build slot for {ticket}, whose job is starting"),
    })
}

/// Each slot `host`'s builds hold, with its holder: ticket, job, when its
/// command started and its age, so a stuck hold shows without reading the
/// store (t-848). The JSON rows, and a text line when any is held.
fn held_slots(
    store: &Store,
    host: &str,
    now_ms: i64,
) -> Result<(Vec<Value>, Option<String>), StoreError> {
    let holds = store.slot_holds(host)?;
    let mut rows = Vec::new();
    let mut parts = Vec::new();
    for hold in &holds {
        let job = hold
            .key
            .split_once(crate::service::slot::MARK)
            .map_or(hold.key.as_str(), |(job, _)| job);
        let age_secs = hold.started_ms.map(|at| (now_ms - at).max(0) / 1000);
        rows.push(json!({
            "repo": hold.repo, "slot": hold.slot, "ticket": hold.ticket, "job": job,
            "started_ms": hold.started_ms, "age_secs": age_secs,
        }));
        let ticket = hold
            .ticket
            .map_or("no ticket".to_string(), |t| format!("t-{t}"));
        let since = match (hold.started_ms, age_secs) {
            (Some(at), Some(age)) => format!("started {at} (ms since the epoch), age {age}s"),
            _ => "not started".to_string(),
        };
        parts.push(format!(
            "slot {} of {} by {ticket} job {job}, {since}",
            hold.slot, hold.repo
        ));
    }
    let line = (!parts.is_empty()).then(|| format!("\n  held: {}", parts.join("; ")));
    Ok((rows, line))
}
