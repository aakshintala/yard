//! Admission: whether a ticket may run now, lanes in use, and the events
//! that stop or place a ticket.

use super::*;

/// Admission: whether a pass over `id` may start now, and on which host,
/// for the dispatcher's launches and `yard run` alike. On `Ok(Ok(host))`
/// the ticket is counted as running on `host`; [`pass`] runs it and stops
/// counting it. On `Ok(Err(reason))` nothing starts.
///
/// A ticket runs on the host it is [`pinned`] to; one that is not runs on
/// `asked`, else `[service] host`, which must serve its repo. No pass
/// starts while launching is paused, while one over the ticket runs, while
/// a job of it has not stopped, while its host's worker is not connected or
/// has not registered since yardd started (a close there waits; a ticket
/// `yard host forget` took from its host is local, and never waits on one),
/// while a park or a spend stop has no release after it, or while it has an open
/// blocker on a ticket without a pushed head, unless a
/// close is requested. A ticket its host does not
/// hold needs a free lane on that host and no sweep sharing its repo (a
/// red main holds no start; its marked fix may take a lane over the cap,
/// under the worker's `capacity`); a held ticket that was unparked and has not run since needs a
/// free lane and no sweep sharing its repo too. A held ticket stopped by a
/// park or a spend stop, or unparked and waiting, takes no lane and keeps no
/// repo to itself until its pass starts. One waiting on GitHub's checks
/// without a lane ([`Standing::Released`]) needs neither: its pass takes the
/// lane back itself when it goes past reading ([`take_lane_back`]). The spend
/// brake may stop it here.
pub fn admit(
    store: &Store,
    config: &Config,
    lanes: &dyn Lanes,
    shared: &Shared,
    id: TicketId,
    asked: Option<&str>,
    medians: &mut Medians,
) -> Result<Result<String, String>, StoreError> {
    // `admit` is where a pass is asked for (`yard run`, `yard run --host`):
    // a ticket roles work by hand is refused here even with a close pending.
    // Only the tick's own close pass goes past the mark, through `admission`
    // (parks.md, "Tickets no lane works").
    if let Some(bar) = crate::store::run_bar(&store.ticket(id)?) {
        return Ok(Err(Refusal::RunMarked(bar).to_string()));
    }
    Ok(admission(store, config, lanes, shared, id, asked, medians)?.map_err(|why| why.to_string()))
}

/// [`admit`], with the refusal typed: its reason names why the ticket
/// waits (`docs/design/worker.md`, section 6b).
pub fn admission(
    store: &Store,
    config: &Config,
    lanes: &dyn Lanes,
    shared: &Shared,
    id: TicketId,
    asked: Option<&str>,
    medians: &mut Medians,
) -> Result<Result<String, Refusal>, StoreError> {
    // The state lock is taken only for in-memory checks: the store calls
    // below can wait seconds on SQLite, and every user of `state` would
    // wait with them. The admission lock keeps two admissions from both
    // taking the last lane.
    let _admitting = shared.admission();
    if let Some(deploy) = store.unconfirmed_deploy()? {
        return Ok(Err(Refusal::Deploying(deploy)));
    }
    if let Some(refused) = refused(&shared.lock(), config, shared, None, None, id) {
        return Ok(Err(refused));
    }
    let ticket = store.ticket(id)?;
    // A ticket roles work by hand starts no pass of work (parks.md, "Tickets
    // no lane works"); the tick's close of it goes on, as on any other. An
    // explicit run is refused in [`admit`], close or no close.
    if let Some(bar) = crate::store::run_bar(&ticket)
        && !store.close_requested()?.contains(&id)
    {
        return Ok(Err(Refusal::RunMarked(bar)));
    }
    let events = store.events(id)?;
    let host = match (pinned(&events, config), asked) {
        (Some(pinned), Some(asked)) if pinned != asked => {
            return Ok(Err(Refusal::PlacedElsewhere {
                id,
                pinned,
                asked: asked.to_string(),
            }));
        }
        (Some(pinned), _) => pinned,
        (None, asked) => {
            let host = asked.unwrap_or(&config.service.host).to_string();
            if !config.hosts.contains_key(&host) {
                return Ok(Err(Refusal::HostNotInHosts(host)));
            }
            host
        }
    };
    // A ticket `yard host forget` took from its host runs on the box's own
    // clone, whatever its pin names: no worker's presence or repo list
    // decides whether it runs, so a close completes with the worker gone.
    let local = forgotten(&events).is_some();
    // A host that was asked for, pinned or not, must list the repo.
    if !local
        && (asked.is_some() || pinned(&events, config).is_none())
        && connected(config, shared, &host)
        && !serves(config, shared, &host, &ticket.repo)
    {
        return Ok(Err(Refusal::NotListed {
            host,
            repo: ticket.repo,
        }));
    }
    let judged = (!local).then_some(host.as_str());
    if let Some(refused) = refused(
        &shared.lock(),
        config,
        shared,
        judged,
        Some(&ticket.repo),
        id,
    ) {
        return Ok(Err(refused));
    }
    // The close in force: a request neither the close's own park nor the
    // owner's Stop has followed. A close that parked and was unparked is
    // over, so the ticket is ordinary work again.
    let closing = store.close_requested()?.contains(&id);
    // The host marks bind every pass that does the ticket's work, the
    // dispatcher's, an explicit `yard run` and an asked host's alike
    // (identities.md section 3). A close starts no work. A ticket `yard host
    // forget` took from its host is judged where it would run now: marked
    // for the host it was taken from, it runs on no other.
    // A ticket this host already holds drains across the host turning
    // `only_marked`, unless a mark changed since its claim (D-162-2).
    let draining = store.held_by(&holder(&host))?.contains(&id) && store.drains(id)?;
    if !closing && let Some(bar) = mark_bars(config, shared, &ticket, &host, draining) {
        return Ok(Err(Refusal::Marked { host, bar }));
    }
    // A pending close wins over a park: the pass runs the close and starts
    // no job (parks.md, t-895). The close's own park, or the owner's Stop,
    // ends the request, so the ticket is not `closing` then.
    if !closing && let Some(stop) = stopped(&events) {
        return Ok(Err(Refusal::Stopped {
            id,
            by: stop.to_string(),
        }));
    }
    // A hold keeps ordinary work off the ticket; closing it on request goes on.
    if store.is_held(id)? && !closing {
        return Ok(Err(Refusal::Held(id)));
    }
    // A blocker keeps a ticket without a pushed head out. Once it has one,
    // its passes continue and only the merge waits. A job under way is let
    // through to be read; its pass starts no other.
    if !closing && store.blocker_stops(id)? {
        let by = store.open_blockers(id)?;
        return Ok(Err(Refusal::Blocked { id, by }));
    }
    let held = store.held_by(&holder(&host))?;
    let in_flight = in_flight(store, config, shared, Some(id))?;
    // A ticket this host does not hold, or one unparked and waiting, takes a
    // lane and its repo's share with a sweep when its pass starts. One
    // released to wait on GitHub's checks starts nothing here, so no cap,
    // hold or sweep refuses it (worker.md section 6a).
    let starting = !held.contains(&id)
        || match standing(store, id)? {
            Standing::Released => false,
            Standing::Waiting => true,
            Standing::Parked | Standing::Taking => shared.lock().harness_resumed.contains(&id),
        };
    // The lane an urgent ticket takes for its build slot, asked for once
    // nothing else refuses it: the refusal when the slot is not its, the job
    // that waited, and whether the lane is over the cap.
    let mut urgently = None;
    if starting {
        let lanes = caps(store, config, shared, &host)?.lanes;
        let used = in_flight.iter().filter(|(on, _)| *on == host).count();
        // A ticket waiting on checks without a lane whose pass is running
        // may yet take one back: until that pass returns, new work counts it.
        let waiting_checks = hosts::released(store, config, Some(id))?;
        let reading = {
            let state = shared.lock();
            let here = waiting_checks.iter().filter(|(on, _)| *on == host);
            // One waiting at merge is not counted: nearly every pass of
            // it only reads, and counting it would keep its lane from use.
            let mut reading = 0;
            for (_, other) in here {
                if state.running.contains(&other.id) && !waits_at_merge(store, other.id)? {
                    reading += 1;
                }
            }
            reading
        };
        let unsettled = used + reading;
        // A close ends the ticket's work and starts none, so a ceiling at
        // or below the lanes in use never keeps it from stopping its job.
        // The fix for a red main does not wait behind the cap a role set:
        // one per repo may start over it, while the host is under its
        // worker's `capacity` (`docs/design/order.md`, section 4).
        let released = released_workflow_edit(store, id, &events)?;
        // A ticket waiting on checks without a lane still has its repo's
        // share: a sweep sees it, and so does the rule of one fix over the
        // cap per repo.
        let mut sharing = in_flight.clone();
        sharing.extend(waiting_checks);
        let over_cap = may_pass_cap(
            config, shared, &ticket, released, &sharing, &host, used, lanes,
        );
        let mut full = (unsettled >= lanes as usize && !closing && !over_cap).then(|| {
            let host = host.clone();
            Refusal::LaneCap { host, lanes }
        });
        // The free lanes other repos hold with a ticket waiting are not this
        // repo's (repos.md section 5, "Lanes held for a repo"); what passes
        // the cap passes them too.
        if full.is_none() && !closing && !over_cap {
            let held = held_from(store, config, shared, &host, &ticket.repo, &in_flight)?;
            if held > 0 && unsettled + held as usize >= lanes as usize {
                let host = host.clone();
                full = Some(Refusal::Reserved { host, lanes, held });
            }
        }
        if let Some(why) = full {
            // A released CI pass may reclaim its lane. Let it settle before
            // admitting a slot waiter, including under the over-cap allowance.
            if reading > 0 {
                return Ok(Err(why));
            }
            let job = urgent::may_go(store, config, shared, &ticket, &host, &in_flight, lanes)?;
            let Some(job) = job else {
                return Ok(Err(why));
            };
            urgently = Some((why, job, used >= lanes as usize));
        }
        // The repo's own ceiling on any one host (repos.md section 5), which
        // keeps a lane for the other repos sharing the host.
        let ceiling = config.repos.get(&ticket.repo).and_then(|repo| repo.lanes);
        if let Some(most) = ceiling
            && repo_lanes(&in_flight, &host, &ticket.repo) >= most as usize
            && !closing
        {
            return Ok(Err(Refusal::RepoLanes {
                host,
                repo: ticket.repo,
                most,
            }));
        }
        // Open ticket PRs at the repo's lane count hold new work, so work in
        // progress drains first (order.md section 3). A started ticket, and
        // the fix for a red main (not a red release), are not held.
        if !closing && !store.started()?.contains(&id) && !fixes_main_while_red(shared, &ticket) {
            let prs = open_prs(store, config, shared, &ticket.repo)?;
            if prs.full() {
                return Ok(Err(Refusal::OpenPrs {
                    repo: ticket.repo,
                    open: prs.open,
                    limit: prs.limit,
                }));
            }
        }
        if !closing && shared.slots(&host).unread() {
            return Ok(Err(Refusal::Unread(host)));
        }
        // A host past a guard takes no new ticket; its running work goes on.
        // A ticket placed there is held by the guard's wait condition.
        if !closing && let Some((limit, why)) = shared.slots(&host).past_a_limit() {
            let placed_here = pinned(&events, config).as_deref() == Some(host.as_str());
            shared
                .slots(&host)
                .note_guarded(limit, placed_here.then_some(id));
            return Ok(Err(Refusal::Guard { host, limit, why }));
        }
        if sweep_conflict(&ticket, sharing.iter().map(|(_, other)| other)) {
            return Ok(Err(Refusal::Sweep {
                host,
                repo: ticket.repo,
            }));
        }
    }
    // The global limit holds a ticket with no job started yet, a claimed one
    // too (order.md section 3, Work in progress limits new starts).
    if !closing && let Some(why) = wip::held(store, config, shared, &ticket)? {
        return Ok(Err(why));
    }
    // A row that does not parse is an error for the ticket, not a skipped
    // row: the brake must not read a partial record (t-1090).
    let about = Facts::fold(&crate::conductor::event_read::strict(&events)?).ci_fix_note(&[]);
    if brake_noting(
        store,
        id,
        medians,
        config.limits.spend_factor,
        about.as_deref(),
    )? {
        // A pass that errored mid-job left the job running: stop it so its
        // build slot frees. The ticket counts as running meanwhile, so no
        // pass a release lets in starts beside the stop.
        {
            let mut state = shared.lock();
            state.running.insert(id);
            state.on_host.insert(id, host.clone());
        }
        stop_jobs(lanes, shared, id, None);
        return Ok(Err(Refusal::Spend { id, host }));
    }
    let mut over = false;
    let mut kept_slot = false;
    if let Some((why, job, above)) = urgently {
        match urgent::keep_slot(store, config, shared, &ticket, &host, &job)? {
            urgent::Slot::Kept => {
                kept_slot = true;
                over = above;
            }
            urgent::Slot::Refused => return Ok(Err(why)),
            urgent::Slot::JobCap => return Ok(Err(Refusal::JobCap { host })),
        }
    }
    let mut state = shared.lock();
    // Paused or a worker gone while the store was read.
    if let Some(refused) = refused(&state, config, shared, judged, Some(&ticket.repo), id) {
        drop(state);
        shared.slots(&host).drop_unstarted(id);
        shared.slots(crate::store::REVIEW_WORKER).drop_unstarted(id);
        return Ok(Err(refused));
    }
    state.running.insert(id);
    state.on_host.insert(id, host.clone());
    drop(state);
    // Kept in the record, so a restart still knows which lane is over.
    let was_over = events
        .iter()
        .rev()
        .find(|event| event.name == LANE_OVER_CAP)
        .is_some_and(|event| !event.payload["host"].is_null());
    if starting && (over || was_over) {
        let on = over.then_some(&host);
        if let Err(error) = store.append_event(id, LANE_OVER_CAP, &json!({ "host": on })) {
            // No pass will run to release an admission whose record failed.
            // The kept slot may be on the review worker instead of `host`.
            if kept_slot {
                shared.slots(&host).drop_unstarted(id);
                shared.slots(crate::store::REVIEW_WORKER).drop_unstarted(id);
            }
            let mut state = shared.lock();
            state.running.remove(&id);
            state.on_host.remove(&id);
            return Err(error);
        }
    }
    Ok(Ok(host))
}

/// Whether `ticket` may take a lane on `host` over the cap a role set, while
/// the host's `used` lanes are under its worker's `capacity`
/// (`docs/design/order.md`, section 4): it is the fix for its repo's red main
/// and no other marked ticket of the repo is in flight, or it is `released`
/// from a `workflow_edit` park ([`released_workflow_edit`]), whose next pass
/// publishes a head the role already pushed.
#[allow(clippy::too_many_arguments)]
pub(super) fn may_pass_cap(
    config: &Config,
    shared: &Shared,
    ticket: &Ticket,
    released: bool,
    in_flight: &[(String, Ticket)],
    host: &str,
    used: usize,
    _lanes: u32,
) -> bool {
    let fix = fixes_red_main(shared, ticket)
        && !in_flight.iter().any(|(_, other)| {
            other.id != ticket.id && other.repo == ticket.repo && other.fixes_main
        });
    (fix || released)
        && capacity(config, shared, host).is_none_or(|ceiling| used < ceiling as usize)
}

/// Whether `ticket` is marked `fixes_main` and its repo's main is red. A red
/// release run does not make main red: see [`fixes_main_while_red`].
fn fixes_red_main(shared: &Shared, ticket: &Ticket) -> bool {
    ticket.fixes_main && {
        let state = shared.lock();
        state.red.contains(&ticket.repo) || state.release_red(&ticket.repo).is_some()
    }
}

/// Whether `ticket` is marked `fixes_main` and its repo's main (the branch,
/// not the release run) is red: the only fix the open-PR limit lets start.
fn fixes_main_while_red(shared: &Shared, ticket: &Ticket) -> bool {
    ticket.fixes_main && shared.lock().red.contains(&ticket.repo)
}

/// Whether the ticket's last stop is a `workflow_edit` park that an unpark
/// released with the role's push recorded (`push.done` between the two), and
/// no pass has run since: the head is on the remote, and the pass that
/// follows opens the PR. It waits for no lane the cap holds back
/// (`docs/design/order.md`, section 4).
pub(super) fn released_workflow_edit(
    store: &Store,
    id: TicketId,
    events: &[EventRow],
) -> Result<bool, StoreError> {
    let Some(stop) = events
        .iter()
        .rposition(|event| STOPS.contains(&event.name.as_str()))
    else {
        return Ok(false);
    };
    let after = &events[stop + 1..];
    let Some(unpark) = after.iter().position(|event| event.name == UNPARKED) else {
        return Ok(false);
    };
    Ok(events[stop].payload["reason"] == "workflow_edit"
        && after[..unpark]
            .iter()
            .any(|event| event.name == "push.done")
        && !store.ran_after(id, after[unpark].seq)?)
}

/// The most lanes `host` can run, whatever cap a role set: its worker's
/// `capacity` when it is remote, its `[hosts.<name>]` lanes when it runs in
/// `yardd`; `None` means a connected worker reported no lane ceiling.
/// A missing worker or its missing first report has zero capacity.
pub(super) fn capacity(config: &Config, shared: &Shared, host: &str) -> Option<u32> {
    match config.remote(host) {
        true => match shared
            .workers
            .get(host)
            .and_then(|connection| connection.capacity())
        {
            Some(capacity) => capacity.lanes,
            None => Some(0),
        },
        false => Some(config.hosts.get(host).map_or(0, |host| host.lanes)),
    }
}

/// How the lane cap counts `host`'s tickets now, for the console and `yard
/// status`: its live claims, the passes running on it (each on the host
/// `admit` let it in on, else `[service] host`), the tickets let go of a
/// harness wait and not yet admitted, and each held ticket's standing, all
/// read under one hold of the state lock, so the count is of one instant.
/// A pass takes its running mark before its claim and gives up its claim
/// before its mark, so no ticket can finish and the next start inside the
/// count, which would report two lanes where the cap was never passed. A
/// harness waiter is marked resumed before its wait is let go
/// ([`resume_with`]), and admission marks it running before it takes the
/// mark off, so within the count it is either still waiting, resumed, or
/// running: never an idle ticket taking a lane (t-336). The reads are
/// indexed queries on a WAL database, which no writer holds up. `admit`
/// does not use it: it keeps the lock off the store (see there), and a torn
/// snapshot there at worst refuses a ticket until the next tick.
pub fn host_lanes(
    store: &Store,
    config: &Config,
    shared: &Shared,
    host: &str,
) -> Result<LaneUse, StoreError> {
    host_lanes_between(store, config, shared, host, || {})
}

/// [`host_lanes`] calling `between` after each read, so a test can try to
/// change what the count reads at the points a split read would let go of
/// the state lock.
pub(super) fn host_lanes_between(
    store: &Store,
    config: &Config,
    shared: &Shared,
    host: &str,
    mut between: impl FnMut(),
) -> Result<LaneUse, StoreError> {
    let state = shared.lock();
    // A claim on this host whose pass runs on another counts there only.
    let held: Vec<TicketId> = store
        .held_by(&holder(host))?
        .into_iter()
        .filter(|id| {
            !state.running.contains(id) || state.on_host.get(id).is_none_or(|on| on == host)
        })
        .collect();
    between();
    let running = state
        .running
        .iter()
        .filter(|id| state.on_host.get(id).unwrap_or(&config.service.host) == host)
        .copied()
        .collect();
    between();
    let lanes = lanes_in_use(store, &held, &running, &state.harness_resumed, None);
    between();
    lanes
}

/// A host's tickets as the lane cap counts them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaneUse {
    /// The tickets that take a lane: running ones, and held ones neither
    /// parked nor unparked and waiting for a run, less `released`.
    pub taking: Vec<TicketId>,
    /// The held tickets that take no lane: parked, or unparked with no run
    /// started since.
    pub held_parked: Vec<TicketId>,
    /// The held tickets waiting on GitHub's checks without a lane, a pass
    /// that only reads GitHub running or not (worker.md section 6a).
    pub(crate) released: Vec<TicketId>,
    /// The held tickets waiting to merge without a lane: on a merge hold or
    /// an overlapping ticket, or for a free lane since that wait ended.
    pub(crate) at_merge: Vec<TicketId>,
}

/// How the lane cap counts `held` (the host's live claims) and `running`
/// (the passes running on it), less
/// `exclude`, the ticket `admit` is judging. Only a ticket that takes a lane
/// counts against the cap and shares its repo with a sweep: a parked ticket
/// gave its lane up, and an unparked one has not taken one again. A ticket in
/// `resumed` (let go of a harness wait, not yet admitted) takes no lane
/// until its pass runs, as in [`in_flight`]. One [`Standing::Released`] takes
/// none even while its pass runs, until the pass takes it back. The console and `yard status`
/// count lanes here through [`host_lanes`], which reads all of these at one
/// instant; `admit` and placement count them with [`in_flight`], which
/// judges each ticket the same way.
pub(super) fn lanes_in_use(
    store: &Store,
    held: &[TicketId],
    running: &BTreeSet<TicketId>,
    resumed: &BTreeSet<TicketId>,
    exclude: Option<TicketId>,
) -> Result<LaneUse, StoreError> {
    let mut lanes = LaneUse::default();
    for other in held.iter().chain(running) {
        if Some(*other) == exclude
            || lanes.taking.contains(other)
            || lanes.held_parked.contains(other)
            || lanes.released.contains(other)
            || lanes.at_merge.contains(other)
        {
            continue;
        }
        let standing = standing(store, *other)?;
        if standing == Standing::Released {
            if waits_at_merge(store, *other)? {
                lanes.at_merge.push(*other);
            } else {
                lanes.released.push(*other);
            }
        } else if running.contains(other)
            || (!resumed.contains(other) && standing == Standing::Taking)
        {
            lanes.taking.push(*other);
        } else if standing == Standing::Waiting
            && store.open_wait(*other)?.is_some_and(|open| {
                !open.holds_lane && open.cause.as_deref() == Some(waits::HOLD_OVER)
            })
        {
            lanes.at_merge.push(*other);
        } else {
            lanes.held_parked.push(*other);
        }
    }
    Ok(lanes)
}

/// Whether `id`'s open row is a merge wait that gives its lane up.
pub(super) fn waits_at_merge(store: &Store, id: TicketId) -> Result<bool, StoreError> {
    Ok(store
        .open_wait(id)?
        .is_some_and(|open| waits::off_lane_at_merge(&open.reason, open.cause.as_deref())))
}

/// How a held ticket stands with the lane cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Standing {
    /// It holds a lane.
    Taking,
    /// A park or a spend stop has no release after it: it keeps its claim
    /// and takes no lane.
    Parked,
    /// An unpark followed its last park or spend stop and no run has
    /// started since, whatever else was recorded after the unpark, or it
    /// holds a `quota:<step>` condition its last pass left it waiting on, or
    /// its open wait holds no lane (a `no_model` wait, models.md section 4,
    /// and the refusal that replaces it), or it waits on a
    /// `host:<name>:harness` condition: it needs a lane, and takes none until
    /// its pass starts.
    Waiting,
    /// It waits on GitHub's checks, a merge hold or an overlapping ticket
    /// and gave its lane up (worker.md section 6a): claimed, not stopped, its
    /// open row `ci`, `ci_queued`, or `merge` with cause `merge_hold` or
    /// `overlap`, with no lane. The row is the only record, so a restart counts it the same. It
    /// needs no free lane: its pass takes one back, over the cap if need be.
    Released,
}

pub(super) fn standing(store: &Store, id: TicketId) -> Result<Standing, StoreError> {
    let events = store.events(id)?;
    if stopped(&events).is_some() {
        return Ok(Standing::Parked);
    }
    // The job ended and freed its lane while the host's build slots are
    // full. The persisted wait makes this survive a dispatcher restart,
    // even before the pass's display row has been written.
    if store
        .slot_wait(id)?
        .is_some_and(|wait| wait.since_ms.is_some())
    {
        return Ok(Standing::Waiting);
    }
    let open = store.open_wait(id)?;
    if open.as_ref().is_some_and(|open| {
        !open.holds_lane
            && (waits::on_checks(&open.reason)
                || waits::off_lane_at_merge(&open.reason, open.cause.as_deref()))
    }) && store.is_claimed(id)?
    {
        return Ok(Standing::Released);
    }
    let unpark = events
        .iter()
        .rposition(|event| STOPS.contains(&event.name.as_str()))
        .and_then(|stop| {
            events[stop + 1..]
                .iter()
                .find(|event| event.name == UNPARKED)
        });
    // A ticket that waits on a host's harness holds no lane (D-164-1): its
    // claim stays, and its pass takes a lane again when it starts.
    let harness = store
        .conditions_held(id)?
        .iter()
        .any(|name| crate::store::harness_host(name).is_some());
    // A pass that ended in a `no_model` wait gave its lane up (models.md
    // section 4), and keeps it given until admission lets the ticket in: a
    // refusal that replaces the row (`lane_cap`, `paused`) writes it
    // without a lane too. The stored row says so, so a restart of yardd, a
    // status and the console count it as admission does. Every row of a
    // ticket that takes a lane holds one.
    let no_model = open.is_some_and(|open| !open.holds_lane);
    match unpark {
        _ if harness || no_model => Ok(Standing::Waiting),
        Some(unpark) if !store.ran_after(id, unpark.seq)? => Ok(Standing::Waiting),
        // A pass that waited on `quota:<step>` gave its lane up with it: the
        // ticket takes one again through admission when its pass starts
        // (`docs/design/models.md`, section 4). Holding the condition ends
        // when a pass goes past the wait.
        _ if store
            .conditions_held(id)?
            .iter()
            .any(|name| name.starts_with("quota:")) =>
        {
            Ok(Standing::Waiting)
        }
        _ => Ok(Standing::Taking),
    }
}

/// Whether `id`, a held ticket, takes a lane now: it is not stopped, and
/// not waiting on a run after its unpark.
pub fn takes_lane(store: &Store, id: TicketId) -> Result<bool, StoreError> {
    Ok(standing(store, id)? == Standing::Taking)
}

/// The tickets in `held` that are stopped by a park or a spend stop: they
/// keep their claims but take no lane.
pub fn parked(store: &Store, held: &[TicketId]) -> Result<Vec<TicketId>, StoreError> {
    let mut parked = Vec::new();
    for id in held {
        if standing(store, *id)? == Standing::Parked {
            parked.push(*id);
        }
    }
    Ok(parked)
}

/// Why `state` refuses a pass over `id`: launching is paused, globally or
/// for its `repo` when that is known, one runs, a
/// job of it has not stopped, `host` is not in `[hosts]`, or `host`'s worker
/// is not connected or has not registered.
fn refused(
    state: &State,
    config: &Config,
    shared: &Shared,
    host: Option<&str>,
    repo: Option<&str>,
    id: TicketId,
) -> Option<Refusal> {
    if state.paused {
        Some(Refusal::Paused)
    } else if let Some(repo) = repo.filter(|repo| {
        state.paused_repos.contains_key(*repo)
            || config
                .repos
                .get(*repo)
                .is_some_and(|settings| settings.access_only)
    }) {
        Some(Refusal::RepoPaused(repo.to_string()))
    } else if state.running.contains(&id) {
        Some(Refusal::PassRunning(id))
    } else if state.unlisted.contains(&id) || state.unstopped.values().any(|ticket| *ticket == id) {
        Some(Refusal::JobNotStopped(id))
    } else if let Some(host) = host.filter(|host| !config.hosts.contains_key(*host)) {
        Some(Refusal::NotInHosts {
            id,
            host: host.to_string(),
        })
    } else if let Some(host) = host.filter(|host| state.awaiting.contains(*host)) {
        Some(Refusal::Unregistered(host.to_string()))
    } else {
        host.filter(|host| !connected(config, shared, host))
            .map(|host| Refusal::Disconnected(host.to_string()))
    }
}

/// Why a ticket placed on a host that left `[hosts]` waits.
pub(super) fn not_in_hosts(id: TicketId, host: &str) -> String {
    format!(
        "{id} is placed on {host}, which is not in [hosts]: it waits until it is",
        host = crate::config::shown_host(host)
    )
}

/// The text a panic was raised with, when it is text.
pub(super) fn said(panic: &(dyn Any + Send)) -> &str {
    match (panic.downcast_ref::<&str>(), panic.downcast_ref::<String>()) {
        (Some(text), _) => text,
        (_, Some(text)) => text,
        _ => "no message",
    }
}

/// The host the ticket's latest `placed` or `placement.moved` names, if
/// any and if `yard host forget` has not taken the ticket from it since.
pub fn placed(events: &[EventRow]) -> Option<&str> {
    match forgotten(events) {
        Some(_) => None,
        None => last_placed(events).map(|(_, host)| host),
    }
}

/// The host `yard host forget` took the ticket from: the last `placed`
/// one, when a `host_lost` park follows it. Such a ticket is placed nowhere,
/// so its passes and its git run on the service host.
pub fn forgotten(events: &[EventRow]) -> Option<&str> {
    let (at, host) = last_placed(events)?;
    events[at + 1..]
        .iter()
        .any(|event| event.name == "parked" && event.payload["reason"] == HOST_LOST)
        .then_some(host)
}

/// The reason `yard host forget` parks a ticket with.
pub const HOST_LOST: &str = "host_lost";

/// Whether the ticket's newest `placement.moved` gave its saved work up
/// (`--from-branch`, `saved: "branch"`) and no `wip.saved` has come since:
/// the new host then starts from the branch's head, not the wip ref
/// (parks.md section 3). A later move with no save between records `branch`
/// again, so the boundary holds across moves.
pub fn saved_given_up(events: &[EventRow]) -> bool {
    let Some(at) = events
        .iter()
        .rposition(|event| event.name == PLACEMENT_MOVED)
    else {
        return false;
    };
    events[at].payload["saved"] == "branch"
        && !events[at..]
            .iter()
            .any(|event| event.name == crate::store::WIP_SAVED)
}

/// The ticket's newest `placement.moved`, when no `worktree.rerooted` has
/// followed it: the new host has not yet made its worktree for the ticket,
/// so one it holds is left from an earlier stay and is not current
/// (parks.md section 3, "The old host").
pub fn unrooted_move(events: &[EventRow]) -> Option<&EventRow> {
    let at = events
        .iter()
        .rposition(|event| event.name == PLACEMENT_MOVED)?;
    (!events[at..]
        .iter()
        .any(|event| event.name == "worktree.rerooted"))
    .then(|| &events[at])
}

fn last_placed(events: &[EventRow]) -> Option<(usize, &str)> {
    let at = events
        .iter()
        .rposition(|event| event.name == PLACED || event.name == PLACEMENT_MOVED)?;
    let field = match events[at].name.as_str() {
        PLACED => "host",
        _ => "to",
    };
    events[at].payload[field].as_str().map(|host| (at, host))
}

/// Since when a placed ticket has waited to resume: its last unpark, else
/// its last placement (worker.md section 6a). A ticket with neither, placed
/// before placement was recorded, has waited since its first claim's
/// worktree.
pub(super) fn waited_since(events: &[EventRow]) -> Timestamp {
    let named = |name: &str| events.iter().rev().find(|event| event.name == name);
    named(UNPARKED)
        .or_else(|| named(PLACED))
        .or_else(|| events.iter().find(|event| event.name == "claim.done"))
        .map_or(Timestamp(0), |event| event.at)
}

/// The name of the last stop in `events` when no release follows it: any
/// other record after a park (a tier change, an ack, a settle) leaves the
/// ticket stopped.
pub fn stopped(events: &[EventRow]) -> Option<&str> {
    let at = events
        .iter()
        .rposition(|event| STOPS.contains(&event.name.as_str()))?;
    let released = events[at + 1..]
        .iter()
        .any(|event| RELEASES.contains(&event.name.as_str()));
    (!released).then(|| events[at].name.as_str())
}
