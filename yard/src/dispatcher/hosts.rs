//! Hosts' caps, connections and marks, tickets in flight, and placement.

use super::*;

/// The caps of `host`: the store's, else the config's, each lowered to
/// the host's own ceiling: its worker's `capacity`, or for a host that runs
/// inside yardd its configured `lanes` and `builds`. A connected worker
/// that has not sent its first `capacity` has no caps: zero lanes and builds.
pub fn caps(
    store: &Store,
    config: &Config,
    shared: &Shared,
    host: &str,
) -> Result<Caps, StoreError> {
    let configured = config.hosts.get(host).map(|host| Caps {
        lanes: host.lanes,
        builds: host.builds,
    });
    let mut caps = store.caps(host)?.or(configured).unwrap_or(Caps {
        lanes: 0,
        builds: 0,
    });
    // An in-process host's ceiling is its config: a raised cap never runs
    // more lanes or builds inside yardd than `[hosts.<name>]` allows.
    if let Some(configured) = configured.filter(|_| !config.remote(host)) {
        caps.lanes = caps.lanes.min(configured.lanes);
        caps.builds = caps.builds.min(configured.builds);
    }
    if let Some(connection) = shared.workers.get(host) {
        match connection.capacity() {
            Some(capacity) => {
                caps.lanes = capacity
                    .lanes
                    .map_or(caps.lanes, |lanes| caps.lanes.min(lanes));
                caps.builds = capacity
                    .builds
                    .map_or(caps.builds, |builds| caps.builds.min(builds));
            }
            // Connected, ceiling not heard yet: nothing starts or builds
            // on the configured limits, which the worker may be below.
            None => {
                caps.lanes = 0;
                caps.builds = 0;
            }
        }
    }
    Ok(caps)
}

/// A host's job caps (worker.md section 6a). `None` is no cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobCaps {
    /// The cap a role asked for: the one set with `yard caps`, else
    /// `[hosts.<name>] jobs`, else the host's lane cap in effect.
    pub asked: Option<u32>,
    /// The host's own ceiling: its worker's `capacity.jobs`, else its
    /// `capacity.lanes` (for a host in this process, `[hosts.<name>] jobs`,
    /// else its `lanes`). A connected worker that has sent no `capacity`
    /// has a ceiling of zero, as for lanes.
    pub ceiling: Option<u32>,
    /// The cap in effect: the lower of the two.
    pub cap: Option<u32>,
}

/// The job caps of `host`, whose lane cap in effect is `lanes`. The review
/// worker has no lanes and no config entry: its cap is its own
/// `capacity.jobs`, and with none it has no job cap.
pub fn job_caps(
    store: &Store,
    config: &Config,
    shared: &Shared,
    host: &str,
    lanes: u32,
) -> Result<JobCaps, StoreError> {
    let heard = shared
        .workers
        .get(host)
        .map(|connection| connection.capacity());
    let Some(configured) = config.hosts.get(host) else {
        // Connected and silent so far: its cap is not known, and holds at
        // zero until its `capacity` says (as apply_review_job_cap).
        let ceiling = match heard {
            Some(None) => Some(0),
            Some(Some(capacity)) => capacity.jobs,
            None => None,
        };
        return Ok(JobCaps {
            asked: None,
            ceiling,
            cap: ceiling,
        });
    };
    let in_process = configured.jobs.unwrap_or(configured.lanes);
    let ceiling = match (config.remote(host), heard) {
        (true, Some(Some(capacity))) => capacity.jobs.or(capacity.lanes),
        (true, Some(None)) => Some(0),
        _ => Some(in_process),
    };
    let asked = store.job_cap(host)?.or(configured.jobs).unwrap_or(lanes);
    let cap = ceiling.map_or(asked, |ceiling| asked.min(ceiling));
    Ok(JobCaps {
        asked: Some(asked),
        ceiling,
        cap: Some(cap),
    })
}

/// Set `host`'s build slots to its [`caps`] and its job slots to its
/// [`job_caps`] now. The read and the set run under one lock, so a tick, a
/// pass and a worker's new ceiling cannot leave the older read as the cap.
pub fn apply_caps(
    store: &Store,
    config: &Config,
    shared: &Shared,
    host: &str,
) -> Result<Caps, StoreError> {
    let _one_at_a_time = shared.caps_guard();
    let caps = caps(store, config, shared, host)?;
    let jobs = job_caps(store, config, shared, host, caps.lanes)?;
    store.note_build_cap(host, caps.builds)?; // slot use is measured against it
    shared.slots(host).set_cap(caps.builds);
    // A worker's host splits as one in `yardd` does (D-874-1): the hand-off
    // runs inside the gate on the same host. `test_slots = 0` is no split.
    let (test_slots, threads) = match config.hosts.get(host) {
        Some(settings) => (settings.test_slots, settings.test_slot_threads),
        None => (0, None),
    };
    shared.slots(host).set_test_caps(test_slots, threads);
    shared.slots(host).set_job_caps(jobs.cap, jobs.ceiling);
    Ok(caps)
}

/// Set the review worker's job slots to its `capacity.jobs`: no cap when it
/// gave none, or is not connected. A worker connected that has sent no
/// `capacity` yet has a cap of zero, as a lane host has no lanes then: its
/// job cap is not known, and the jobs it holds from before a restart count
/// against it, so none is admitted until the ceiling is (worker.md section
/// 6a).
pub fn apply_review_job_cap(shared: &Shared) {
    let host = crate::store::REVIEW_WORKER;
    // The read and the set run under one lock, as in `apply_caps`, so an
    // older reading cannot overwrite a newer applied cap.
    let _one_at_a_time = shared.caps_guard();
    let cap = match shared.workers.get(host) {
        None => None,
        Some(connection) => match connection.capacity() {
            Some(capacity) => capacity.jobs,
            None => Some(0),
        },
    };
    shared.slots(host).set_job_caps(cap, cap);
}

/// Whether `host` can take calls now: a host with no `worker_token` runs in
/// this process and always can; any other needs its worker connected. A
/// rented host takes none while its machine rests. A host not in `[hosts]` never can.
pub fn connected(config: &Config, shared: &Shared, host: &str) -> bool {
    config
        .hosts
        .get(host)
        .is_some_and(|h| h.rented.is_none() || !shared.rests(host))
        && (!config.remote(host) || shared.workers.get(host).is_some())
}

/// What [`host_fit::refusals`](crate::activations::host_fit::refusals) asks
/// of `host` as it is now. `yardd` runs its own host's roles itself, so they
/// need no worker of that host connected.
pub(crate) fn role_host_now(
    store: &Store,
    config: &Config,
    shared: &Shared,
    host: &str,
) -> crate::activations::host_fit::HostNow {
    let slots = shared.slots(host);
    crate::activations::host_fit::HostNow {
        connected: host == config.service.host || connected(config, shared, host),
        unread: slots.unread(),
        memory: slots.passed(Limit::Memory),
        // Unread, the host is down from now: nothing moves off it.
        down_since: role_down_since(store, config, shared, host).unwrap_or_else(|error| {
            eprintln!("yardd: since when {host} is down: {error}");
            Some(store.now().0)
        }),
    }
}

/// How long a worker that was asked to restart has to come back before its
/// host counts as down.
const PLANNED_RESTART_MS: i64 = 10 * 60_000;

/// From when `host` counts as down for moving threads off it, in ms since the
/// epoch (role-machines.md section 5); `None` while it is not down, and for a
/// rented machine that sleeps. Later than its worker's drop by what does not
/// count: the time before this run of `yardd`, a deploy, and a restart asked
/// of its worker.
fn role_down_since(
    store: &Store,
    config: &Config,
    shared: &Shared,
    host: &str,
) -> Result<Option<i64>, StoreError> {
    if host == config.service.host || connected(config, shared, host) {
        return Ok(None);
    }
    let workers = &shared.workers;
    let dropped = match config.hosts.get(host) {
        None => return Ok(None),
        // Only the pass over rented machines can tell one that sleeps from
        // one that is down (machines.md section 3).
        Some(h) if h.rented.is_some() => match store.live_rented_machine(host)? {
            Some(machine) => store.machine_watch(machine.id)?.down_since,
            None => None,
        },
        Some(_) => workers.down_since(host).or(Some(workers.started())),
    };
    let Some(dropped) = dropped else {
        return Ok(None);
    };
    if store.deploy()?.is_some() {
        return Ok(Some(store.now().0));
    }
    let planned = workers
        .restarting_since(host)
        .map(|at| at + PLANNED_RESTART_MS);
    let deployed = store.last_deploy_end()?.map(|at| at.0);
    Ok([Some(workers.started()), planned, deployed]
        .into_iter()
        .flatten()
        .fold(dropped, i64::max)
        .into())
}

/// The tickets with a model job holding a job slot on any host, the review
/// worker's included.
pub fn running_jobs(config: &Config, shared: &Shared) -> BTreeSet<TicketId> {
    config
        .hosts
        .keys()
        .map(String::as_str)
        .chain([crate::store::REVIEW_WORKER])
        .flat_map(|host| shared.slots(host).job_tickets())
        .collect()
}

/// Whether `host` serves `repo`: a host in this process serves every repo
/// in the config; a worker's host the ones its `capacity` lists.
pub fn serves(config: &Config, shared: &Shared, host: &str, repo: &str) -> bool {
    match config.remote(host) {
        false => config.hosts.contains_key(host) && config.repos.contains_key(repo),
        true => shared
            .workers
            .get(host)
            .and_then(|c| c.capacity())
            .is_some_and(|capacity| capacity.repos.iter().any(|r| r == repo)),
    }
}

/// Whether `host` takes only tickets marked for it: its worker's
/// `only_marked`. A host that runs in this process never does; a worker not
/// connected, or connected with no `capacity` heard yet, is taken to.
pub fn only_marked(config: &Config, shared: &Shared, host: &str) -> bool {
    config.remote(host)
        && shared
            .workers
            .get(host)
            .and_then(|connection| connection.capacity())
            .is_none_or(|capacity| capacity.only_marked)
}

/// Why `ticket` may not be marked `host:<host>`, or `None` when it may
/// (identities.md section 3): a host not in `[hosts]`, and, for a host
/// whose worker has said what it takes, a repo it does not list or an
/// `outside` ticket for a host that takes only marked tickets. `yard ticket
/// mark` refuses on it, and so does the conductor's mark of a diagnosed
/// host (review-rounds.md, section 2c). With no `shared`, no worker has
/// been heard.
pub fn mark_refusal(
    config: &Config,
    shared: Option<&Shared>,
    host: &str,
    ticket: &Ticket,
) -> Option<String> {
    if !config.hosts.contains_key(host) {
        return Some(format!(
            "host {host} is not in yardd's [hosts]",
            host = crate::config::shown_host(host)
        ));
    }
    // A worker's repos and `only_marked` are known once it has sent its
    // `capacity`; a host in this process lists every repo.
    // An in-process host takes every ticket, marked or not.
    let (serves, only_marked) = match (config.remote(host), shared) {
        (false, _) => (config.repos.contains_key(&ticket.repo), false),
        (true, None) => return None,
        (true, Some(shared)) => {
            let heard = shared
                .workers
                .get(host)
                .and_then(|connection| connection.capacity())
                .is_some();
            if !heard {
                return None;
            }
            let serves = serves(config, shared, host, &ticket.repo);
            (serves, only_marked(config, shared, host))
        }
    };
    if !serves {
        return Some(format!(
            "{host} does not list {}",
            ticket.repo,
            host = crate::config::shown_host(host)
        ));
    }
    if ticket.outside && only_marked {
        return Some(format!(
            "{host} takes only marked tickets, and {}'s text came from outside the team",
            ticket.id,
            host = crate::config::shown_host(host)
        ));
    }
    None
}

/// Each host in `[hosts]` and why `ticket` may not be marked for it, `None`
/// when it may ([`mark_refusal`]): what the conductor reads when a
/// diagnosis names a host (review-rounds.md, section 2c).
pub fn mark_refusals(
    config: &Config,
    shared: Option<&Shared>,
    ticket: &Ticket,
) -> std::collections::BTreeMap<String, Option<String>> {
    config
        .hosts
        .keys()
        .map(|host| (host.clone(), mark_refusal(config, shared, host, ticket)))
        .collect()
}

/// Each host in `[hosts]` and its kind ([`host_kind`]): `None` for one
/// whose worker is not connected, too old to say, or of neither kind.
pub fn host_kinds(
    config: &Config,
    shared: Option<&Shared>,
) -> std::collections::BTreeMap<String, Option<crate::config::HostKind>> {
    config
        .hosts
        .keys()
        .map(|host| {
            let kind = match shared {
                Some(shared) => super::kinds::host_kind(config, shared, host),
                None => (!config.remote(host))
                    .then(|| crate::config::HostKind::of(crate::config::own_os()))
                    .flatten(),
            };
            (host.clone(), kind)
        })
        .collect()
}

/// Why `ticket` may not be claimed on `host` under the host marks
/// (identities.md section 3), or `None` when it may: a ticket marked for a
/// host runs on no other, and a host that takes only marked tickets takes
/// only those marked for it whose text came from inside the team. A ticket
/// already admitted on the host (`draining`) is not turned off by the host
/// turning `only_marked` (D-162-2).
pub fn mark_bars(
    config: &Config,
    shared: &Shared,
    ticket: &Ticket,
    host: &str,
    draining: bool,
) -> Option<String> {
    crate::store::mark_bar(ticket, host, only_marked(config, shared, host), draining)
}

/// The hosts that take only marked tickets ([`only_marked`]), for a store
/// that claims for them ([`Store::with_only_marked`]).
pub fn only_marked_hosts(config: &Config, shared: &Shared) -> BTreeSet<String> {
    config
        .hosts
        .keys()
        .filter(|host| only_marked(config, shared, host))
        .cloned()
        .collect()
}

/// The host an unplaced capacity wait can be charged to. Availability and
/// free lanes do not restrict a ticket: only its mark and admission rules do.
pub(super) fn sole_host(config: &Config, shared: &Shared, ticket: &Ticket) -> Option<String> {
    if let Some(host) = &ticket.host_mark {
        return Some(host.clone());
    }
    let rule = kind_rule(config, ticket);
    let mut eligible = config.host_order().into_iter().filter(|host| {
        serves(config, shared, host, &ticket.repo)
            && rule.admits(kinds::host_kind(config, shared, host))
            && mark_bars(config, shared, ticket, host, false).is_none()
    });
    let host = eligible.next()?.clone();
    eligible.next().is_none().then_some(host)
}

/// Why a ticket marked for `marked` is not placed there, as `yard status`
/// and `yard ticket show` print it: "held for host <name>: <reason>".
fn held_for(
    config: &Config,
    shared: &Shared,
    awaiting: &BTreeSet<String>,
    ticket: &Ticket,
    marked: &str,
) -> Unplaced {
    let why = if !config.hosts.contains_key(marked) {
        HeldFor::NotInHosts
    } else if !connected(config, shared, marked) || awaiting.contains(marked) {
        HeldFor::Down
    } else if !serves(config, shared, marked, &ticket.repo) {
        HeldFor::NotListed(ticket.repo.clone())
    } else {
        mark_bars(config, shared, ticket, marked, false).map_or(HeldFor::NoLane, HeldFor::Bar)
    };
    Unplaced::HeldFor {
        marked: marked.to_string(),
        why,
    }
}

/// The host a ticket is pinned to: the one its `placed` names, else
/// `[service] host` once it has a worktree (it started before placement
/// was recorded). `None` while it can still go anywhere.
pub fn pinned(events: &[EventRow], config: &Config) -> Option<String> {
    if let Some(host) = placed(events) {
        return Some(host.to_string());
    }
    events
        .iter()
        .any(|event| event.name == "claim.done")
        .then(|| config.service.host.clone())
}

/// Let `id` go of the harness wait `name` and mark it `harness_resumed`: it
/// takes no lane until `admit` lets it in. The mark goes on before the
/// release, so a lane count under the state lock ([`host_lanes`]) that sees
/// the condition gone always finds the ticket there, or running once
/// admitted (t-336). A release that fails takes the mark off.
pub(super) fn resume_harness_wait(
    store: &Store,
    shared: &Shared,
    name: &str,
    id: TicketId,
) -> Result<(), StoreError> {
    resume_with(shared, id, || store.condition_release(name, id))
}

/// [`resume_harness_wait`] with `release` letting the wait go, so a test can
/// count lanes at each step of the transition.
pub(super) fn resume_with(
    shared: &Shared,
    id: TicketId,
    release: impl FnOnce() -> Result<bool, StoreError>,
) -> Result<(), StoreError> {
    let marked = shared.lock().harness_resumed.insert(id);
    let released = release();
    if released.is_err() && marked {
        shared.lock().harness_resumed.remove(&id);
    }
    released.map(|_| ())
}

/// The tickets taking a lane now, each with its host: held ones that are
/// not stopped or waiting on an unpark, and every running pass but one of a
/// ticket waiting on GitHub's checks without a lane ([`released`]), which
/// counts once its pass takes the lane back ([`take_lane_back`]).
pub fn in_flight(
    store: &Store,
    config: &Config,
    shared: &Shared,
    except: Option<TicketId>,
) -> Result<Vec<(String, Ticket)>, StoreError> {
    let (running, on_host) = {
        let state = shared.lock();
        (state.running.clone(), state.on_host.clone())
    };
    let mut held = Vec::new();
    for host in config.hosts.keys() {
        for id in store.held_by(&holder(host))? {
            held.push((host.clone(), id));
        }
    }
    // A running pass counts on the host it runs on, whichever host holds the
    // claim; one with no recorded host counts where it is held, else on
    // `[service] host`.
    let running = running.iter().map(|id| {
        let host = on_host.get(id).cloned().unwrap_or_else(|| {
            held.iter()
                .find(|(_, claimed)| claimed == id)
                .map_or_else(|| config.service.host.clone(), |(host, _)| host.clone())
        });
        (host, *id)
    });
    let running: Vec<(String, TicketId)> = running.collect();
    let mut in_flight: Vec<(String, Ticket)> = Vec::new();
    for (host, other) in running.into_iter().chain(held) {
        if Some(other) == except || in_flight.iter().any(|(_, known)| known.id == other) {
            continue;
        }
        // Only a ticket that takes a lane counts against the cap and shares
        // its repo with a sweep: a parked ticket gave its lane up, and an
        // unparked one has not taken one again.
        // A ticket let go of a harness wait has not started: it takes no
        // lane until `admit` lets it in, so two such tickets do not each
        // count the other against a one-lane host.
        let (started, resumed) = {
            let state = shared.lock();
            (
                state.running.contains(&other),
                state.harness_resumed.contains(&other),
            )
        };
        let takes = match standing(store, other)? {
            Standing::Released => false,
            Standing::Taking => started || !resumed,
            Standing::Parked | Standing::Waiting => started,
        };
        if !takes {
            continue;
        }
        in_flight.push((host, store.ticket(other)?));
    }
    Ok(in_flight)
}

/// The tickets waiting on GitHub's checks without a lane, each with the host
/// it is held on. [`in_flight`] leaves them out, and a sweep must still see
/// them: each keeps its worktree and its repo's share (worker.md section 6a).
pub(super) fn released(
    store: &Store,
    config: &Config,
    except: Option<TicketId>,
) -> Result<Vec<(String, Ticket)>, StoreError> {
    let mut released = Vec::new();
    for host in config.hosts.keys() {
        for id in store.held_by(&holder(host))? {
            if Some(id) != except && standing(store, id)? == Standing::Released {
                released.push((host.clone(), store.ticket(id)?));
            }
        }
    }
    Ok(released)
}

/// The builds waiting on a host's slots, ordered by how many wait per slot.
/// A host with no slot is longer than any with one.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct SlotQueue {
    pub(super) waiting: usize,
    slots: u32,
}

impl Ord for SlotQueue {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let per = |queue: &Self, by: &Self| queue.waiting as u64 * u64::from(by.slots);
        (self.slots == 0)
            .cmp(&(other.slots == 0))
            .then_with(|| per(self, other).cmp(&per(other, self)))
    }
}

impl PartialOrd for SlotQueue {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for SlotQueue {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for SlotQueue {}

/// `host`'s build-slot queue, `except` left out.
pub(super) fn slot_queue(
    store: &Store,
    config: &Config,
    shared: &Shared,
    host: &str,
    except: TicketId,
) -> Result<SlotQueue, StoreError> {
    let slots = store
        .effective_build_cap(host)?
        .or(store.caps(host)?.map(|caps| caps.builds))
        .or_else(|| config.hosts.get(host).map(|host| host.builds));
    let (mut tickets, others) = shared.slots(host).waiting_tickets();
    // A wait outlives yardd's memory of its place: read the store's too.
    for id in store.active_slot_waits()? {
        if !tickets.contains(&id) && waits_on(store, id, host)? {
            tickets.insert(id);
        }
    }
    tickets.remove(&except);
    Ok(SlotQueue {
        waiting: tickets.len() + others,
        slots: slots.unwrap_or(0),
    })
}

/// Give each active build-slot wait that has no place in its host's slot
/// order one of its stored age: a restart of yardd forgets the places.
pub(super) fn restore_slot_places(store: &Store, shared: &Shared) -> Result<(), StoreError> {
    for id in store.active_slot_waits()? {
        let Some(host) = store.placed_on(id)? else {
            continue;
        };
        let slots = shared.slots(&host);
        if slots.ticket_wait_age(id).is_some() || !waits_on(store, id, &host)? {
            continue;
        }
        if let Some(age) = urgent::wait_age(store, Some(shared), id, &host)? {
            slots.carry_ticket_place(id, age);
        }
    }
    Ok(())
}

/// Whether `id`, in an active build-slot wait, waits for `host`'s slots.
fn waits_on(store: &Store, id: TicketId, host: &str) -> Result<bool, StoreError> {
    if store.ticket(id)?.state != TicketState::Open
        || store.placed_on(id)?.as_deref() != Some(host)
        || stands_down(store, id, false)?
    {
        return Ok(false);
    }
    let Some(wait) = store.slot_wait(id)? else {
        return Ok(false);
    };
    Ok(
        match store.jobs(id)?.iter().find(|job| job.key == wait.job) {
            Some(job) => !store.job_to_review_worker(job.id)?,
            None => true,
        },
    )
}

/// The host a ready `ticket` goes to: of the connected hosts that serve its
/// repo with a lane free, the one with the shortest build-slot queue per slot,
/// then the most free lanes, ties in config order. A host with
/// none free where the ticket, the fix for a red main, may start over the cap
/// ([`may_pass_cap`]) ranks above one where it may not. A host the host
/// marks bar ([`mark_bars`]) is never chosen. `Err` says why none does: for
/// a marked ticket, why its host does not take it.
pub fn place_ready(
    store: &Store,
    config: &Config,
    shared: &Shared,
    ticket: &Ticket,
) -> Result<Result<String, String>, StoreError> {
    Ok(
        placement(store, config, shared, ticket, &mut |_| Fit::Fits)?
            .map_err(|why| why.to_string()),
    )
}

/// [`place_ready`], with why no host takes the ticket typed.
///
/// `unfit` says whether a host can run an entry of every step of the
/// ticket's pipeline (models.md M6): a host that cannot, or whose fit cannot
/// be read, is offered nothing.
pub fn placement(
    store: &Store,
    config: &Config,
    shared: &Shared,
    ticket: &Ticket,
    unfit: &mut dyn FnMut(&str) -> Fit,
) -> Result<Result<String, Unplaced>, StoreError> {
    let repo = ticket.repo.as_str();
    let in_flight = in_flight(store, config, shared, Some(ticket.id))?;
    let awaiting = shared.lock().awaiting.clone();
    let backlog = store.placement_backlog(&config.service.host)?;
    let fault_holds = placement_pressure::fault_holds(store, config)?;
    let parked_on = |host: &str| {
        backlog
            .iter()
            .filter(|(on, id)| {
                on == host
                    && *id != ticket.id
                    && !in_flight.iter().any(|(_, running)| running.id == *id)
            })
            .count()
    };
    // Where the ticket is placed already: a guard that holds it there holds
    // this ticket, which the condition counts.
    let events = store.lane_records(ticket.id)?;
    let placed_on = pinned(&events, config);
    let released = released_workflow_edit(store, ticket.id, &events)?;
    // The repo's `host_for_label` (worker.md section 6): a labelled ticket
    // only on a host of its kind, an unlabelled one on a named kind only when
    // no other host has a lane free.
    let rule = kinds::kind_rule(config, ticket);
    if let KindRule::Both(kinds) = &rule {
        return Ok(Err(Unplaced::KindHeld {
            kinds: kinds.clone(),
        }));
    }
    let mut choices = Vec::new();
    let mut barred = false;
    let mut own_work = Vec::new();
    // The best of the hosts past a guard, which are offered no ticket.
    let mut guarded: Option<(i64, String, Limit, String)> = None;
    // A connected worker that has sent no reading of its host yet.
    let mut unread: Option<&String> = None;
    // The hosts that would take the ticket but cannot run a step of it, each
    // with the first step it cannot.
    let mut unfits: Vec<(String, JobKind)> = Vec::new();
    // A connected host whose fit could not be read.
    let mut fit_unread: Option<&String> = None;
    // The hosts that would take the ticket but where a dispatch stop keeps
    // every entry of a step out, each with that step.
    let mut stops: Vec<(String, JobKind)> = Vec::new();
    // A rented host that would take it but has no money for a new ticket.
    let mut no_money: Option<Unplaced> = None;
    for host in config.host_order() {
        if !connected(config, shared, host)
            || awaiting.contains(host)
            || !serves(config, shared, host, repo)
        {
            continue;
        }
        let kind = kinds::host_kind(config, shared, host);
        if !rule.admits(kind) {
            continue;
        }
        if mark_bars(config, shared, ticket, host, false).is_some() {
            barred = true;
            continue;
        }
        match unfit(host) {
            Fit::Fits => {}
            Fit::Gap(step) => {
                unfits.push((host.clone(), step));
                continue;
            }
            Fit::Unread => {
                fit_unread.get_or_insert(host);
                continue;
            }
            Fit::Stopped(step) => {
                stops.push((host.clone(), step));
                continue;
            }
        }
        if shared.slots(host).unread() {
            unread.get_or_insert(host);
            continue;
        }
        let used = in_flight.iter().filter(|(on, _)| on == host).count();
        let lanes = caps(store, config, shared, host)?.lanes;
        // Lanes other repos hold with a ticket waiting are not free to this
        // one (repos.md section 5, "Lanes held for a repo").
        let held = held_from(store, config, shared, host, repo, &in_flight)?;
        let mut free = i64::from(lanes) - used as i64 - i64::from(held);
        // The repo's own ceiling on the host, under the host's cap: not one
        // the marked fix passes.
        let mut repo_full = false;
        if let Some(most) = config.repos.get(repo).and_then(|settings| settings.lanes) {
            let room = i64::from(most) - repo_lanes(&in_flight, host, repo) as i64;
            repo_full = room <= 0;
            free = free.min(room);
        }
        // A host the marked fix may start on over its cap beats one at its
        // cap that it may not, but not one with a lane free.
        let score = match free <= 0
            && !repo_full
            && may_pass_cap(
                config, shared, ticket, released, &in_flight, host, used, lanes,
            ) {
            true => 1,
            false => free * 2,
        };
        if let Some((limit, why)) = shared.slots(host).past_a_limit() {
            if guarded.as_ref().is_none_or(|(most, ..)| score > *most) {
                guarded = Some((score, host.clone(), limit, why));
            }
            continue;
        }
        if placed_on.is_none()
            && score > 0
            && super::own_work::has_own_work(store, config, shared, ticket, host)?
        {
            own_work.push(host.clone());
            continue;
        }
        // Read now: a yes to delete may have landed since the tick began.
        if placed_on.is_none() && super::sleeping::rests_now(store, config, host)? {
            continue;
        }
        if placed_on.is_none()
            && score > 0
            && let Some(cause) = super::sleeping::connected_held(store, config, shared, host, repo)?
        {
            let host = host.clone();
            no_money.get_or_insert(Unplaced::HostSpend { host, cause });
            continue;
        }
        let queue = slot_queue(store, config, shared, host, ticket.id)?;
        choices.push((score, host.clone(), rule.spares(kind), queue));
    }
    let (mut best, spared) = placement_pressure::choose(
        choices,
        &fault_holds,
        placed_on.is_some() || ticket.host_mark.is_some(),
        &parked_on,
    );
    // A spared host takes the ticket when no other host that would has a
    // lane free (a score under 2): none past a guard counts.
    if let Some(((_, _, score), _)) = &spared
        && best
            .as_ref()
            .is_none_or(|((.., most), _)| *most < 2 && score > most)
    {
        best = spared;
    }
    // A connected host always comes before waking one, and so does one whose
    // state is about to be read.
    if best.as_ref().is_none_or(|((.., score), _)| *score <= 0)
        && unread.is_none()
        && fit_unread.is_none()
    {
        // Its worktree is on that disk: no other host is offered it.
        let asleep = match &placed_on {
            Some(host) => (super::sleeping::rented(config, host)
                && !connected(config, shared, host))
            .then(|| Ok(host.clone())),
            None => super::sleeping::sleeping_host(store, config, shared, ticket, &rule)?,
        };
        match asleep {
            Some(Ok(host)) => return Ok(Ok(host)),
            Some(Err(held)) => {
                no_money.get_or_insert(held);
            }
            None => {}
        }
    }
    if !own_work.is_empty() && best.as_ref().is_none_or(|((.., score), _)| *score <= 0) {
        return Ok(Err(Unplaced::OwnWork { hosts: own_work }));
    }
    let guarded_any = guarded.is_some();
    // A host past a guard that would have taken the ticket, where no other
    // host can, holds it: the guard's wait condition opens. A ticket not yet
    // placed there is not one of the condition's tickets.
    if let Some((score, host, limit, why)) = guarded
        && score > 0
        && best.as_ref().is_none_or(|((.., most), _)| *most <= 0)
    {
        shared.slots(&host).note_guarded(
            limit,
            (placed_on.as_deref() == Some(host.as_str())).then_some(ticket.id),
        );
        if best.is_none() {
            return Ok(Err(Unplaced::Guard { host, limit, why }));
        }
    }
    // Only the limit or the price keeps it from a lane there is.
    if best.as_ref().is_none_or(|((.., score), _)| *score <= 0)
        && unread.is_none()
        && fit_unread.is_none()
        && let Some(held) = no_money
    {
        return Ok(Err(held));
    }
    // No host fits: the ticket stays ready. Not while a host that fits is
    // only kept from it by an unread gauge or fit, or a guard: that is the
    // wait to name.
    // A host a dispatch stop keeps the ticket from would fit once resumed:
    // the ticket waits on the stop, and opens no `fit:` alert of its own.
    if best.is_none()
        && !stops.is_empty()
        && unread.is_none()
        && fit_unread.is_none()
        && !guarded_any
    {
        return Ok(Err(Unplaced::Stopped { hosts: stops }));
    }
    if best.is_none()
        && !unfits.is_empty()
        && unread.is_none()
        && fit_unread.is_none()
        && !guarded_any
    {
        return Ok(Err(Unplaced::NoFit { hosts: unfits }));
    }
    Ok(best
        .map(|(_, host)| host)
        .ok_or_else(|| match &ticket.host_mark {
            Some(marked) => held_for(config, shared, &awaiting, ticket, marked),
            None if barred => Unplaced::OnlyMarked {
                repo: repo.to_string(),
            },
            None => match (unread, fit_unread) {
                (Some(host), _) => Unplaced::Unread(host.clone()),
                (None, Some(host)) => Unplaced::FitUnread(host.clone()),
                (None, None) => match rule {
                    KindRule::Needs { kind, label } => Unplaced::KindWait {
                        kind,
                        label,
                        repo: repo.to_string(),
                    },
                    _ => Unplaced::NoHost {
                        repo: repo.to_string(),
                    },
                },
            },
        }))
}

/// The model steps a ticket's pipeline can reach, in pipeline order.
pub(super) const PIPELINE: [JobKind; 9] = [
    JobKind::Questions,
    JobKind::Diagnose,
    JobKind::Plan,
    JobKind::PlanVerify,
    JobKind::Build,
    JobKind::Review,
    JobKind::Behaviour,
    JobKind::Fix,
    JobKind::Verify,
];

pub(super) fn pipeline_rank(kind: JobKind) -> usize {
    PIPELINE
        .iter()
        .position(|step| *step == kind)
        .unwrap_or(PIPELINE.len())
}

/// The tiers a ticket's steps read: the ticket's, and the diagnosis's,
/// which is `deep` when a role ran it again.
#[derive(Debug, Clone, Copy)]
pub(super) struct Tiers {
    pub(super) set: crate::types::Tier,
    pub(super) raised: Option<crate::types::Tier>,
    pub(super) diagnose_deep: bool,
}

impl Tiers {
    pub(super) fn of(self, kind: JobKind) -> crate::types::Tier {
        Facts {
            raised: self.raised,
            diagnose_deep: self.diagnose_deep,
            ..Default::default()
        }
        .job_tier(self.set, kind)
    }
}

/// Whether a host can run an entry of every step of a ticket's pipeline
/// (models.md M6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    Fits,
    /// It can run no entry of this step, the first it cannot.
    Gap(JobKind),
    /// The job runner could not say.
    Unread,
    /// Dispatch stops on the host keep every entry of this step out
    /// (models.md, amendment 2026-12-11).
    Stopped(JobKind),
}

/// How many of `in_flight` on `host` are of `repo`.
pub(super) fn repo_lanes(in_flight: &[(String, Ticket)], host: &str, repo: &str) -> usize {
    in_flight
        .iter()
        .filter(|(on, other)| on == host && other.repo == repo)
        .count()
}

/// A repo's open ticket pull requests and its limit, the lane count: the
/// sum of the lane caps of the connected hosts that serve it, read now, so
/// a host gone lowers it at once (order.md section 3, Open pull requests
/// limit new starts).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenPrs {
    pub(crate) open: usize,
    pub(crate) limit: u32,
}

impl OpenPrs {
    /// Whether no unstarted ticket of the repo may start.
    pub(crate) fn full(self) -> bool {
        self.open >= self.limit as usize
    }
}

/// [`OpenPrs`] of `repo` now.
pub fn open_prs(
    store: &Store,
    config: &Config,
    shared: &Shared,
    repo: &str,
) -> Result<OpenPrs, StoreError> {
    let mut limit = 0;
    for host in config.hosts.keys() {
        if connected(config, shared, host) && serves(config, shared, host, repo) {
            limit += caps(store, config, shared, host)?.lanes;
        }
    }
    // Lanes of a sleeping host count: new work there wakes it.
    limit += super::sleeping::lanes_asleep(store, config, shared, repo)?;
    if let Some(cap) = config.repos.get(repo).and_then(|repo| repo.open_pr_limit) {
        limit = limit.min(cap);
    }
    Ok(OpenPrs {
        open: store.open_ticket_prs(repo)?,
        limit,
    })
}
