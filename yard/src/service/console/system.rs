//! The console system table and its shared recorded-answer rows.
//! Edit this module when the system response is assembled or its rows change.

use super::*;
use crate::StoreConfig;
use crate::ports::rental::Rental;

/// Additive rental facts, computed from stored records without contacting the provider.
fn rental_details(
    store: &Store,
    config: &crate::config::Config,
    machine: &crate::store::machines::RentedMachine,
    connected: bool,
    now: i64,
) -> Result<Value, crate::store::StoreError> {
    if !matches!(machine.wanted.as_str(), "asleep" | "up") {
        return Ok(Value::Null);
    }
    let watch = store.machine_watch(machine.id)?;
    let money = super::super::machines::cost::Money::of(store, config, machine, &watch, now)?;
    let state = if !connected && watch.down_since.is_some() {
        "down"
    } else if machine.wanted == "asleep" {
        "asleep"
    } else if connected {
        "up"
    } else {
        "waking"
    };
    let disk = watch.stopped_at.and_then(|at| {
        let days = super::super::rental_for(config, &machine.service)?
            .facts()
            .disk_retention_days?;
        let days = i64::try_from(days).ok()?;
        Some(crate::store::machines::utc_date(
            at.saturating_add(days.saturating_mul(86_400_000)),
        ))
    });
    Ok(json!({
        "state": state,
        "spent_usd": if machine.hourly_price > 0.0 || machine.monthly_limit > 0.0 { Some(money.spent()) } else { None },
        "limit_usd": money.limit,
        "disk_kept_until": disk,
    }))
}

/// How far back `recorded_answers` on `GET /api/system` reaches, by when
/// each answer was recorded.
const RECORDED_ANSWERS_DAYS: i64 = 30;

impl Console {
    /// The system table of the console API, from slots, claims and memory.
    pub fn system(&self) -> Result<Value, crate::store::StoreError> {
        let config = self.config.get();
        let store = Store::open_configured(&config, self.clock.clone())?;
        timing::mark("store open");
        self.system_from_store(config, store)
    }

    /// Assemble the system response using the store opened for this request.
    pub(super) fn system_from_store(
        &self,
        config: Arc<crate::config::Config>,
        store: Store,
    ) -> Result<Value, crate::store::StoreError> {
        let state = self.shared.lock().clone();
        timing::mark("state lock");
        let stalled = self
            .shared
            .tick
            .stalled(self.clock.monotonic(), config.service.tick_secs)
            .filter(|_| !state.paused);
        let run = store.yardd_run_now()?;
        let up_since = run.as_ref().map(|run| run.started_at.0);
        // A running job that started longer ago than `console.stuck_minutes`
        // in force counts as stuck.
        let stuck_minutes = crate::settings::in_force(&config, &store)?.stuck_minutes();
        let stuck_ms = i64::from(stuck_minutes) * 60 * 1000;
        // Tickets waiting on each host, by what refused them: each ticket
        // has at most one open row, so a row is a ticket.
        let mut waits_on: std::collections::BTreeMap<(String, &str), usize> =
            std::collections::BTreeMap::new();
        let mut ready_any_lane = 0usize;
        let open_waits = store.open_waits()?;
        for wait in &open_waits {
            if wait.host.is_none()
                && matches!(wait.reason.as_str(), "lane_cap" | "job_cap" | "outranked")
            {
                ready_any_lane += 1;
            }
            let resource = match wait.reason.as_str() {
                "lane_cap" => "lanes",
                "build_slot" => "builds",
                "job_cap" => "jobs",
                _ => continue,
            };
            if let Some(host) = &wait.host {
                *waits_on.entry((host.clone(), resource)).or_default() += 1;
            }
        }
        let held_on = |host: &str, resource: &str| {
            waits_on
                .get(&(host.to_string(), resource))
                .copied()
                .unwrap_or(0)
        };
        let workers = &self.shared.workers;
        let open = store.open_conditions()?;
        timing::mark("settings and waits");
        let mut hosts = Vec::new();
        let rented = store.live_rented_machines()?;
        let mut running = Vec::new();
        // Each host's build slots and slot directories, for `repo_hosts`.
        let mut host_builds = std::collections::BTreeMap::new();
        let mut host_dirs = std::collections::BTreeMap::new();
        for name in config.hosts.keys() {
            let caps = crate::dispatcher::caps(&store, &config, &self.shared, name)?;
            let jobs =
                crate::dispatcher::job_caps(&store, &config, &self.shared, name, caps.lanes)?;
            let slots = self.shared.slots(name);
            let builds_busy = slots.in_use();
            host_builds.insert(name.clone(), caps.builds);
            host_dirs.insert(
                name.clone(),
                super::super::slot::slot_dirs(&config, &self.shared, name),
            );
            let guards = slots.gauges_json();
            // Placement eligibility is gated by READY, but the console reports the
            // worker's actual connection even while renting is switched off.
            let connected = if rented.iter().any(|machine| machine.host == *name) {
                !config.remote(name) || workers.get(name).is_some()
            } else {
                crate::dispatcher::connected(&config, &self.shared, name)
            };
            // A host inside yardd is connected while yardd runs and runs
            // yardd's own version; a worker's is what it last sent.
            let (since, worker) = match config.remote(name) {
                false => (
                    up_since,
                    json!({
                        "version": crate::worker::protocol::VERSION,
                        "build": crate::worker::protocol::BUILD,
                        "refused": null,
                        "threads": crate::config::Host::test_threads_of(&config, name),
                    }),
                ),
                true => (
                    match connected {
                        true => workers.connected_since(name),
                        // After a restart of yardd the store has the last.
                        false => match workers.down_since(name) {
                            Some(at) => Some(at),
                            None => store.host_worker(name)?.and_then(|kept| kept.down_at),
                        },
                    },
                    match workers.sent(name) {
                        // The build its register named, and
                        // why yardd refused it, if it did (t-719).
                        Some(sent) => json!({
                            "version": sent.version,
                            "build": sent.build,
                            "refused": sent.refused,
                            "threads": sent.threads,
                        }),
                        // After a restart the store keeps the version alone.
                        None => store.host_worker(name)?.map_or(Value::Null, |kept| {
                            json!({
                                "version": kept.version,
                                "build": null,
                                "refused": null,
                                "threads": kept.threads,
                            })
                        }),
                    },
                ),
            };
            let lanes = host_lanes(&store, &config, &self.shared, name)?;
            // The host's CPU pressure over the window (repos.md, Amendment
            // 2026-12-12); null with no sample, as on macOS.
            let cpu_since =
                Timestamp(self.clock.now().0 - crate::store::CPU_READING_DAYS * 86_400_000);
            let cpu_pressure = store.cpu_pressure(name, cpu_since)?.map_or(
                Value::Null,
                |read| json!({"median": read.median, "p90": read.p90, "samples": read.samples}),
            );
            // What runs: each ticket taking a lane here or waiting on GitHub's
            // checks without one, parked ones left out.
            for ticket in lanes.taking.iter().chain(&lanes.released) {
                running.push(tickets::running(
                    &store,
                    *ticket,
                    name,
                    Timestamp(self.clock.now().0 - stuck_ms),
                )?);
            }
            hosts.push(json!({
                "name": name,
                "display_name": crate::config::shown_host(name),
                "lanes": caps.lanes,
                "lanes_busy": lanes.taking.len(),
                "lanes_held_parked": lanes.held_parked.len(),
                "lanes_released": lanes.released.len(),
                "lanes_at_merge": lanes.at_merge.len(),
                "builds": caps.builds,
                "builds_busy": builds_busy,
                "gauges": guards["gauges"],
                "past": guards["past"],
                "cpu_pressure": cpu_pressure,
                "connected": connected,
                "rental": match rented.iter().find(|machine| machine.host == *name) {
                    Some(machine) => rental_details(&store, &config, machine, connected, self.clock.now().0)?,
                    None => Value::Null,
                },
                "role_hold": store.role_host_hold(name)?,
                "role_members": store.role_machine_members(name)?,
                "last_seen": workers.last_ack(name),
                "role_readiness": if name != &config.service.host { "remote; see role holds and tool checks" } else { "local; see role holds and tool checks" },
                "since": since,
                "jobs": jobs.cap,
                "jobs_busy": slots.jobs_in_use(),
                "waiting": {
                    "lanes": held_on(name, "lanes"),
                    "builds": held_on(name, "builds"),
                    "jobs": held_on(name, "jobs"),
                },
                "worker": worker,
                "worker_token": match config.remote(name) {
                    true => super::super::workers::TokenState::json(super::super::workers::token_state(&store, name)?),
                    false => Value::Null,
                },
                // What its open `host:<name>:serves_none` names (D-820-1).
                "serves_none": open.iter()
                    .find(|o| o.name == crate::store::serves_none_condition(name))
                    .map(|o| o.detail.clone()),
            }));
        }
        // A review worker yardd refused is not connected, and System says why
        // (t-719). One that is connected, or never refused, is not listed.
        let review = crate::store::REVIEW_WORKER;
        if let Some(sent) = workers.sent(review).filter(|sent| sent.refused.is_some())
            && workers.get(review).is_none()
        {
            {
                hosts.push(json!({
                    "name": review,
                    "lanes": 0,
                    "lanes_busy": 0,
                    "lanes_held_parked": 0,
                    "lanes_released": 0,
                    "lanes_at_merge": 0,
                    "builds": 0,
                    "builds_busy": 0,
                    "past": [],
                    "connected": false,
                    "since": workers.down_since(review),
                    "jobs": 0,
                    "jobs_busy": 0,
                    "waiting": {"lanes": 0, "builds": 0, "jobs": 0},
                    "worker": {
                        "version": sent.version,
                        "build": sent.build,
                        "refused": sent.refused,
                        "threads": sent.threads,
                    },
                    "worker_token": null,
                }));
            }
        }
        timing::mark("hosts");
        let roles = config.role_names();
        let silent: Vec<Value> = store
            .silent(&roles, config.silent_minutes())?
            .into_iter()
            .map(|silent| json!({"role": silent.role, "since": silent.since.0}))
            .collect();
        timing::mark("silent");
        let role_machines = roles
            .iter()
            .map(|role| store.role_new_work(role))
            .collect::<Result<Vec<_>, _>>()?;
        timing::mark("role machines");
        let mains: Vec<Value> = self
            .config
            .get()
            .repos
            .iter()
            .filter(|(_, settings)| !settings.access_only)
            .map(|(repo, settings)| {
                // A red main holds merges only: work goes on. A red release
                // run holds them too (order.md, Amendment 2026-12-09). A
                // repo may keep merging through a red main (Amendment
                // 2026-12-12).
                let release = state.release_red(repo).is_some();
                let (state, note) = match (state.red.contains(repo), release) {
                    (true, false) if !settings.red_main_holds_merges => {
                        ("red", Some("main is red; merges are not held"))
                    }
                    (true, false) => ("red", Some("main is red, so merges are held")),
                    (true, true) => (
                        "red",
                        Some("main is red and the release run is red, so merges are held"),
                    ),
                    (false, true) => ("green", Some("the release run is red, so merges are held")),
                    (false, false) => ("green", None),
                };
                let name = repo.rsplit('/').next().unwrap_or(repo);
                json!({ "repo": name, "state": state, "note": note })
            })
            .collect();
        // Newest first by creation time; the id breaks a tie, so a clock that stepped back does not reorder them.
        let mut credentials = store.owner_credentials()?;
        credentials.sort_by_key(|c| std::cmp::Reverse((c.created_at.0, c.id)));
        let passkeys: Vec<Value> = credentials
            .iter()
            .map(|credential| {
                json!({
                    "id": credential.id,
                    "label": credential.label,
                    "kind": passkey::kind(&credential.passkey),
                    "created_at": credential.created_at.0,
                    "last_used_at": credential.last_used_at.map(|at| at.0),
                })
            })
            .collect();
        timing::mark("mains and passkeys");
        let since = Timestamp(self.clock.now().0 - RECORDED_ANSWERS_DAYS * 86_400_000);
        let recorded_answers: Vec<Value> = store
            .recorded_answers(since)?
            .iter()
            .map(recorded_row)
            .collect();
        timing::mark("recorded answers");
        let conditions: Vec<Value> = store
            .open_conditions()?
            .into_iter()
            .map(|open| {
                json!({
                    "name": open.name,
                    "role": open.role,
                    "since": open.since.0,
                    "tickets": open.tickets,
                    "alerted": open.alerted,
                    "detail": open.detail,
                })
            })
            .collect();
        let mut trouble: Vec<Value> = store
            .unstarted()?
            .into_iter()
            .map(|unstarted| {
                json!({
                    "kind": "unstarted",
                    "role": unstarted.role,
                    "count": unstarted.count,
                    "since": unstarted.since.0,
                    "topic": null,
                })
            })
            .collect();
        // A thread the owner started for triage, still unplaced and untagged
        // an hour on: one entry per thread, derived, so it opens nothing and
        // leaves once the thread is placed or a role is tagged (D-125-1).
        trouble.extend(store.untriaged()?.into_iter().map(|untriaged| {
            json!({
                "kind": "untriaged",
                "role": config.triage(),
                "count": 1,
                "since": untriaged.since.0,
                "topic": untriaged.topic,
            })
        }));
        // Devices whose notifications are failing: one line while any is
        // (console-api.md, Amendment 2026-12-05 (9)).
        let failing: Vec<_> = store
            .push_devices()?
            .into_iter()
            .filter_map(|device| device.failing_since)
            .collect();
        if let Some(since) = failing.iter().min() {
            trouble.push(json!({
                "kind": "push",
                "role": null,
                "count": failing.len(),
                "since": since.0,
                "topic": null,
            }));
        }
        // The nightly push: a destination whose last push failed, from that
        // failure, and no push that worked anywhere in 25 hours (contracts.md,
        // the store, "Off-host push").
        let destinations = &config.service.backup_push;
        let pushes = store.backup_pushes(destinations)?;
        let now = self.clock.now();
        let pushed = super::super::backup_push::trouble(
            &pushes,
            destinations,
            &config.service.backup_push_hourly,
            now,
        );
        if let Some((count, since)) = pushed.failing {
            trouble.push(json!({
                "kind": "backup_push",
                "role": null,
                "count": count,
                "since": since.0,
                "topic": null,
            }));
        }
        if let Some(since) = pushed.stale {
            trouble.push(json!({
                "kind": "backup_push_stale",
                "role": null,
                "count": 1,
                "since": since.0,
                "topic": null,
            }));
        }
        let nightly = super::super::backup_push::nightly(&pushes, destinations);
        timing::mark("conditions and trouble");
        // Each figure below is marked on its own, so the slow-read log names
        // the part a slow `GET /api/system` spent its time in (t-1189).
        let repo_hosts = builds::repo_hosts(&store, &host_builds, &host_dirs)?;
        timing::mark("repo hosts");
        let open = tickets::open_figures(&store, &open_waits)?;
        timing::mark("merging");
        let stuck = store.jobs_running_since(Timestamp(self.clock.now().0 - stuck_ms))?;
        let waiting = tickets::waiting(&store)?;
        timing::mark("stuck and waiting");
        let quota = fuel::quota(&store)?;
        timing::mark("quota");
        let models = rounds::models(&store)?;
        timing::mark("models");
        let roles_running = topics::roles_running(&store)?;
        timing::mark("roles running");
        let draining = match store.deploy()? {
            Some(deploy) if deploy.step == crate::store::DeployStep::Drain => {
                json!({"jobs": store.jobs_a_drain_waits_for()?})
            }
            _ => Value::Null,
        };
        timing::mark("draining");
        let backup_at = newest_backup(&config.service.backup_dir).map(|at| at.0);
        let db_bytes = store.db_bytes()?;
        timing::mark("backup and size");
        Ok(json!({
            "hosts": hosts,
            "ready_any_lane": ready_any_lane,
            "repo_hosts": repo_hosts,
            "launching": {
                "on": !state.paused,
                "paused_by": if state.paused { state.paused_by.clone() } else { None },
                "reason": state.pause_reason,
                "since": state.paused_since.map(|at| at.0),
            },
            "paused_repos": state.paused_repos_json(),
            "stalled": stalled.map(|stall| json!({"since": stall.since.0, "step": stall.step})),
            "merging": open.merging,
            "phases": open.phases,
            "stopped": open.stopped,
            "stuck": stuck,
            "waiting": waiting,
            "mains": mains,
            "conditions": conditions,
            "quota": quota,
            "models": models,
            "backup": {
                "last_at": backup_at,
                "target": "a directory on the yardd host",
                "nightly_at": nightly.at.map(|at| at.0),
                "nightly_ok": nightly.ok,
            },
            "passkeys": passkeys,
            "recorded_answers": recorded_answers,
            "trouble": trouble,
            "running": running,
            "roles_running": roles_running,
            "version": crate::worker::protocol::VERSION,
            "up_since": up_since,
            "deployed": run.map_or(Value::Null, |run| json!({"at": run.deployed_at.0})),
            "draining": draining,
            "db_bytes": db_bytes,
            "silent": silent,
            "role_machines": role_machines,
            "start_command": config.start_command(),
        }))
    }
}

/// One recorded answer as `GET /api/system`'s and `GET /api/needs-you`'s
/// `recorded_answers` give it: what a confirm card draws.
pub(super) fn recorded_row(answer: &crate::store::SessionAnswer) -> Value {
    let (decision, record) = (&answer.decision, &answer.record);
    json!({
        "decision": decision.name(),
        "text": decision.text,
        "role": decision.recorded_by,
        "said_at": decision.said_at.map(|at| at.0),
        "recorded_at": decision.at.0,
        "topic": decision.topic,
        "retracted": decision.retracted_at.is_some(),
        "holds": answer.state == crate::store::LifeState::Holds,
        "asked": record.asked,
        "covers": record.covers,
        "life": record.life.word(),
        "until": record.until.map(|at| at.0),
        "ends_when": record.ends_when,
        "keep_list": record.keep_list.map(|item| item.word()),
        "state": answer.state.word(),
        "for": record.for_roles,
    })
}

/// The time of the newest hourly copy in `dir`, `yard-<ms>.db.zst` or one
/// from before zstd, `yard-<ms>.db.gz` or `yard-<ms>.db`.
fn newest_backup(dir: &Path) -> Option<Timestamp> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| crate::store::hourly_copy_time(entry.ok()?.file_name().to_str()?))
        .max()
        .map(Timestamp)
}
