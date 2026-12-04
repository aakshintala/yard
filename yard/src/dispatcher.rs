//! The dispatcher: the part of `yardd` that launches conductor passes.
//!
//! Each tick it makes a backup when one is due, fires the commitments whose
//! time has come, reads main's CI for every repo, then, unless launching is paused, launches a pass on its own thread
//! for each ticket that may run:
//!
//! - A ticket this host holds the claim on (in flight, last pass ended in a
//!   wait) runs again once its wait is over. It already holds a lane.
//! - A ticket on the ready list starts while the host has a free lane, its
//!   repo's main is green, and no sweep shares its repo.
//! - A ticket whose close was requested starts as a ready ticket does, even
//!   with open blockers: the close runs whatever blocks the ticket.
//!
//! None runs while a pass over it is running, while a job of it whose stop
//! failed has not stopped, while a park or a spend stop has no unpark or
//! close request after it, nor, short of a close request, while it has an
//! open blocker, held or not. [`admit`] holds
//! these checks, and `yard run` through `yardd` goes through it too.
//!
//! A pass that ends in an error is not a park: the ticket runs again after
//! the wait, and after [`MAX_ERRORS`] errors in a row it parks with
//! `pass_failed`.

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::json;

use crate::conductor::{
    ConductorError, Event, Facts, Outcome, ParkReason, ParkReport, Position, Report, Step, Wait,
    place,
};
use crate::config::Config;
use crate::ports::clock::Clock;
use crate::ports::github::BaseCi;
use crate::service::{Lanes, Shared, State, holder};
use crate::store::{
    Caps, EventRow, RepoSpends, Store, StoreError, Ticket, TicketKind, TicketState, Weighted,
};
use crate::types::{TicketId, Timestamp};

/// Event names that stop a ticket until one of [`RELEASES`] follows.
pub const STOPS: [&str; 2] = ["parked", SPEND_STOPPED];
/// Event names that release a stop: an unpark, or a close request, which
/// must run.
pub const RELEASES: [&str; 2] = [UNPARKED, "close.requested"];
/// Appended when a ticket's spend passes the brake.
pub const SPEND_STOPPED: &str = "spend.stopped";
/// Appended by `yard unpark`: the ticket may run again.
pub const UNPARKED: &str = "unparked";
/// The spend brake stops a ticket past this many times the median.
pub const SPEND_FACTOR: i64 = 3;
/// The brake needs this many merged tickets before a median means anything.
pub const MIN_MERGED: usize = 3;
/// A ticket parks with `pass_failed` after this many passes in a row end in
/// an error.
pub const MAX_ERRORS: u32 = 3;

pub struct Dispatcher {
    config: Config,
    store: Store,
    clock: Arc<dyn Clock>,
    lanes: Arc<dyn Lanes>,
    shared: Arc<Shared>,
    passes: Vec<JoinHandle<()>>,
    /// When the last backup was made, on the clock's monotonic reading.
    last_backup: Option<Duration>,
}

#[derive(Debug, thiserror::Error)]
pub enum DispatchError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("backup {path}: {source}")]
    Backup {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl Dispatcher {
    pub fn new(
        config: Config,
        clock: Arc<dyn Clock>,
        lanes: Arc<dyn Lanes>,
        shared: Arc<Shared>,
    ) -> Result<Dispatcher, StoreError> {
        let store = Store::open_configured(&config, clock.clone())?;
        Ok(Dispatcher {
            config,
            store,
            clock,
            lanes,
            shared,
            passes: Vec::new(),
            last_backup: None,
        })
    }

    /// Tick forever, `tick_secs` apart. A tick that panics is logged and
    /// the next tick runs as usual.
    pub fn run(mut self) {
        let every = Duration::from_secs(self.config.service.tick_secs);
        loop {
            match std::panic::catch_unwind(AssertUnwindSafe(|| self.tick())) {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => eprintln!("yardd: dispatcher: {error}"),
                Err(panic) => eprintln!("yardd: dispatcher: a tick panicked: {}", said(&*panic)),
            }
            std::thread::sleep(every);
        }
    }

    /// Wait for every pass this dispatcher launched to end.
    pub fn settle(&mut self) {
        for pass in self.passes.drain(..) {
            let _ = pass.join();
        }
    }

    /// One look for work. Returns the tickets it launched a pass for.
    pub fn tick(&mut self) -> Result<Vec<TicketId>, DispatchError> {
        self.passes.retain(|pass| !pass.is_finished());
        let now = self.clock.now();
        let backup = self.backup(now);
        if let Err(error) = self.store.fire_due() {
            eprintln!("yardd: firing timed commitments: {error}");
        }
        if let Err(error) = self.store.idle_close(self.config.idle_close_days()) {
            eprintln!("yardd: closing idle topics: {error}");
        }
        self.read_main();
        self.stop_again();
        let launched = self.launch();
        backup?;
        Ok(launched?)
    }

    /// Mark each repo whose main is red, and record each change between red
    /// and green in the store. A repo whose CI is pending or cannot be read
    /// keeps what it had.
    fn read_main(&self) {
        for repo in self.config.repos.keys() {
            let red = match self.lanes.main_ci(repo) {
                Ok(BaseCi::Red) => true,
                Ok(BaseCi::Green) => false,
                Ok(BaseCi::Pending) => continue,
                Err(error) => {
                    eprintln!("yardd: reading main of {repo}: {error}");
                    continue;
                }
            };
            let held = match red {
                true => {
                    self.shared.lock().red.insert(repo.clone());
                    0
                }
                false => {
                    let mut state = self.shared.lock();
                    state.red.remove(repo);
                    state.held.get(repo).map_or(0, |held| held.len())
                }
            };
            if let Err(error) = self.store.record_main(repo, red) {
                eprintln!("yardd: recording main of {repo}: {error}");
            }
            // Each read of a green main closes an open red-main thread for
            // it: the turn to green, and at startup one left open. The
            // count of held merges is forgotten only once the thread is
            // closed, so a failed close is retried with it.
            if !red {
                match self.store.close_red_main(repo, held) {
                    Ok(_) => {
                        self.shared.lock().held.remove(repo);
                    }
                    Err(error) => {
                        eprintln!("yardd: closing the red-main thread of {repo}: {error}");
                    }
                }
            }
        }
    }

    /// Try again to stop the jobs of each ticket whose stop failed, whatever
    /// the ticket's state, unless a pass over it runs. Each job keeps its
    /// build slot until its stop succeeds.
    /// Only the jobs whose stop failed are stopped again, and not while the
    /// host's worker has not registered: its reservation is still deciding
    /// which jobs hold slots.
    fn stop_again(&self) {
        let state = self.shared.lock().clone();
        if state.awaiting.contains(&self.config.service.host) {
            return;
        }
        let mut by_ticket: BTreeMap<TicketId, Vec<String>> = BTreeMap::new();
        for (key, id) in state.unstopped {
            by_ticket.entry(id).or_default().push(key);
        }
        // A ticket whose jobs could not be listed has no keys: all of them.
        for id in &state.unlisted {
            by_ticket.remove(id);
        }
        let unlisted = state.unlisted.iter().map(|id| (*id, None));
        let keyed = by_ticket
            .iter()
            .map(|(id, keys)| (*id, Some(keys.as_slice())));
        for (id, keys) in unlisted.chain(keyed) {
            if self.shared.lock().running.insert(id) {
                stop_jobs(&*self.lanes, &self.shared, id, keys);
            }
        }
    }

    fn launch(&mut self) -> Result<Vec<TicketId>, StoreError> {
        let caps = caps(&self.store, &self.config)?;
        self.shared.slots.set_cap(caps.builds);
        let state = self.shared.lock().clone();
        if state.paused {
            return Ok(Vec::new());
        }
        let held = self.store.held_by(&holder(&self.config.service.host))?;
        let ready = self.store.ready_list()?;
        // A requested close drops the claim and may have open blockers, so
        // it can be in neither list.
        let closes = self.store.close_requested()?;
        // A ticket in two lists is let in once: `admit` counts it running.
        let candidates = held.iter().copied();
        let candidates = candidates.chain(ready.iter().map(|ticket| ticket.id));
        let candidates = candidates.chain(closes);
        let mut medians = Medians::new();
        let mut launched = Vec::new();
        let now = self.clock.monotonic();
        for id in candidates {
            if state.not_before.get(&id).is_some_and(|at| *at > now) {
                continue;
            }
            let ticket = self.store.ticket(id)?;
            if ticket.state == TicketState::Closed || !self.config.repos.contains_key(&ticket.repo)
            {
                continue;
            }
            let admitted = admit(
                &self.store,
                &self.config,
                &*self.lanes,
                &self.shared,
                id,
                &mut medians,
            )?;
            if admitted.is_err() {
                continue;
            }
            if self.start(id) {
                launched.push(id);
            }
        }
        Ok(launched)
    }

    /// Start a pass over a ticket `admit` let in, on its own thread. When
    /// the thread cannot be made, the admission is undone and the ticket
    /// waits as after an error.
    fn start(&mut self, id: TicketId) -> bool {
        let (lanes, shared, clock) = (self.lanes.clone(), self.shared.clone(), self.clock.clone());
        let config = self.config.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("pass {id}"))
            .spawn(move || {
                if let Err(error) = pass(&*lanes, &shared, &clock, &config, id) {
                    eprintln!("yardd: pass over {id}: {error}");
                }
            });
        match spawned {
            Ok(pass) => {
                self.passes.push(pass);
                true
            }
            Err(error) => {
                eprintln!("yardd: starting a pass over {id}: {error}");
                let wait = Duration::from_secs(self.config.service.wait_secs);
                let again = self.clock.monotonic() + wait;
                let mut state = self.shared.lock();
                state.running.remove(&id);
                state.not_before.insert(id, again);
                false
            }
        }
    }

    /// Write a backup when none was made in this run of the service or the
    /// last is `backup_secs` old, then delete the oldest beyond
    /// `backup_keep`. The schedule runs on the monotonic clock; the name
    /// carries the wall clock, so after the wall clock steps back the new
    /// backup sorts first, and the prune never deletes it.
    fn backup(&mut self, now: Timestamp) -> Result<(), DispatchError> {
        let service = &self.config.service;
        let every = Duration::from_secs(service.backup_secs);
        let since = self.clock.monotonic();
        if self.last_backup.is_some_and(|last| since < last + every) {
            return Ok(());
        }
        let dir = &service.backup_dir;
        let error = |source| DispatchError::Backup {
            path: dir.clone(),
            source,
        };
        std::fs::create_dir_all(dir).map_err(error)?;
        // After the wall clock steps back, `now` can name a backup kept from
        // before the step, and `VACUUM INTO` refuses a file that exists.
        let mut at = now.0;
        while dir.join(format!("yard-{at}.db")).exists() {
            at += 1;
        }
        let written = dir.join(format!("yard-{at}.db"));
        self.store.backup_into(&written)?;
        self.last_backup = Some(since);
        let mut kept: Vec<(i64, PathBuf)> = std::fs::read_dir(dir)
            .map_err(error)?
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                let name = path.file_name()?.to_str()?;
                let at = name
                    .strip_prefix("yard-")?
                    .strip_suffix(".db")?
                    .parse()
                    .ok()?;
                Some((at, path))
            })
            .filter(|(_, path)| *path != written)
            .collect();
        kept.sort();
        // The one just written is kept whatever its name.
        let extra = kept
            .len()
            .saturating_sub(service.backup_keep.saturating_sub(1));
        for (_, path) in kept.into_iter().take(extra) {
            std::fs::remove_file(&path).map_err(error)?;
        }
        // The copies taken before migrating, `yard-before-<migration>-<UTC
        // time>.db`, are kept to the newest `backup_keep` of their own.
        let mut before: Vec<(Timestamp, PathBuf)> = std::fs::read_dir(dir)
            .map_err(error)?
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                let at = crate::store::pre_migration_copy_time(path.file_name()?.to_str()?)?;
                Some((at, path))
            })
            .collect();
        before.sort();
        let extra = before.len().saturating_sub(service.backup_keep);
        for (_, path) in before.into_iter().take(extra) {
            std::fs::remove_file(&path).map_err(error)?;
        }
        Ok(())
    }
}

/// The caps of the service's host: the store's, else the config's.
pub fn caps(store: &Store, config: &Config) -> Result<Caps, StoreError> {
    let host = &config.service.host;
    let configured = config.hosts.get(host).map(|host| Caps {
        lanes: host.lanes,
        builds: host.builds,
    });
    let caps = store.caps(host)?.or(configured);
    Ok(caps.unwrap_or(Caps {
        lanes: 0,
        builds: 0,
    }))
}

/// Admission: whether a pass over `id` may start now, for the dispatcher's
/// launches and `yard run` alike. On `Ok(Ok(()))` the ticket is counted as
/// running; [`pass`] runs it and stops counting it. On `Ok(Err(reason))`
/// nothing starts.
///
/// No pass starts while launching is paused, while one over the ticket
/// runs, while the host's worker is not connected, while a park or a spend
/// stop has no release after it, or while it has an open blocker and no
/// close request, held or not. A ticket
/// this host does not hold needs a free lane, a green main and no sweep
/// sharing its repo; a held ticket that was unparked and has not run since
/// needs a free lane and no sweep sharing its repo too. A held ticket
/// stopped by a park or a spend stop, or unparked and waiting, takes no lane
/// and keeps no repo to itself until its pass starts. The spend brake may stop it here.
pub fn admit(
    store: &Store,
    config: &Config,
    lanes: &dyn Lanes,
    shared: &Shared,
    id: TicketId,
    medians: &mut Medians,
) -> Result<Result<(), String>, StoreError> {
    // The state lock is taken only for in-memory checks: the store calls
    // below can wait seconds on SQLite, and every user of `state` would
    // wait with them. The admission lock keeps two admissions from both
    // taking the last lane.
    let _admitting = shared.admission();
    if let Some(refused) = refused(&shared.lock(), config, id) {
        return Ok(Err(refused));
    }
    let host = &config.service.host;
    let worker_host = config
        .hosts
        .get(host)
        .is_some_and(|h| h.worker_token.is_some());
    if worker_host && shared.workers.get(host).is_none() {
        return Ok(Err(format!("the worker for {host} is not connected")));
    }
    let ticket = store.ticket(id)?;
    let events = store.events(id)?;
    if let Some(stop) = stopped(&events) {
        return Ok(Err(format!(
            "{id} is stopped by {stop}: yard unpark it first"
        )));
    }
    // A blocked ticket waits behind its blocker whether this host holds it
    // or not; only a close runs past its blockers (#268).
    if !events.iter().any(|event| event.name == "close.requested") {
        let blockers = store.open_blockers(id)?;
        if !blockers.is_empty() {
            let blockers: Vec<String> = blockers.iter().map(ToString::to_string).collect();
            return Ok(Err(format!(
                "{id} is blocked by {}: it runs once they close",
                blockers.join(", ")
            )));
        }
    }
    let held = store.held_by(&holder(&config.service.host))?;
    let running = shared.lock().running.clone();
    let in_flight = lanes_in_use(store, &held, &running, Some(id))?
        .taking
        .into_iter()
        .map(|other| store.ticket(other))
        .collect::<Result<Vec<Ticket>, _>>()?;
    // A ticket this host does not hold, or one unparked and waiting, takes a
    // lane and its repo's share with a sweep when its pass starts.
    let starting = !held.contains(&id) || standing(store, id)? == Standing::Waiting;
    if starting {
        let lanes = caps(store, config)?.lanes;
        if in_flight.len() >= lanes as usize {
            return Ok(Err(format!("all {lanes} lanes on this host are taken")));
        }
        if sweep_conflict(&ticket, in_flight.iter()) {
            return Ok(Err(format!("a sweep keeps {} to itself", ticket.repo)));
        }
    }
    if !held.contains(&id) {
        // Checked again under the final lock; here, so the brake below does
        // not stop a ticket that could not start anyway.
        if shared.lock().red.contains(&ticket.repo) {
            return Ok(Err(format!("main of {} is red", ticket.repo)));
        }
    }
    if brake(store, id, medians)? {
        // A pass that errored mid-job left the job running: stop it so its
        // build slot frees. The ticket counts as running meanwhile, so no
        // pass a release lets in starts beside the stop.
        shared.lock().running.insert(id);
        stop_jobs(lanes, shared, id, None);
        return Ok(Err(format!("the spend brake stopped {id}")));
    }
    let mut state = shared.lock();
    // Paused, a worker gone, or main red, while the store was read.
    if let Some(refused) = refused(&state, config, id) {
        return Ok(Err(refused));
    }
    if !held.contains(&id) && state.red.contains(&ticket.repo) {
        return Ok(Err(format!("main of {} is red", ticket.repo)));
    }
    state.running.insert(id);
    Ok(Ok(()))
}

/// The service host's live claims and its running passes, read together
/// under the state lock, for the console and `yard status`. A pass takes its
/// running mark before its claim and gives up its claim before its mark, so
/// with the lock held no ticket can finish and the next start between the two
/// reads. Read apart, a snapshot could hold the finished one's claim and the
/// next one's mark, and report two lanes where the cap was never passed. The
/// read is one indexed query on a WAL database, which no writer holds up.
/// `admit` does not use it: it keeps the lock off the store (see there), and
/// a torn snapshot there at worst refuses a ticket until the next tick.
pub fn held_and_running(
    store: &Store,
    shared: &Shared,
    host: &str,
) -> Result<(Vec<TicketId>, BTreeSet<TicketId>), StoreError> {
    let state = shared.lock();
    let held = store.held_by(&holder(host))?;
    Ok((held, state.running.clone()))
}

/// A host's tickets as the lane cap counts them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaneUse {
    /// The tickets that take a lane: running ones, and held ones neither
    /// parked nor unparked and waiting for a run.
    pub taking: Vec<TicketId>,
    /// The held tickets that take no lane: parked, or unparked with no run
    /// started since.
    pub held_parked: Vec<TicketId>,
}

/// How the lane cap counts `held` (the host's live claims) and `running`
/// (its running passes; empty for a host this service does not run), less
/// `exclude`, the ticket `admit` is judging. Only a ticket that takes a lane
/// counts against the cap and shares its repo with a sweep: a parked ticket
/// gave its lane up, and an unparked one has not taken one again. `admit`,
/// the console and `yard status` all count lanes here.
pub fn lanes_in_use(
    store: &Store,
    held: &[TicketId],
    running: &BTreeSet<TicketId>,
    exclude: Option<TicketId>,
) -> Result<LaneUse, StoreError> {
    let mut lanes = LaneUse::default();
    for other in held.iter().chain(running) {
        if Some(*other) == exclude
            || lanes.taking.contains(other)
            || lanes.held_parked.contains(other)
        {
            continue;
        }
        if running.contains(other) || standing(store, *other)? == Standing::Taking {
            lanes.taking.push(*other);
        } else {
            lanes.held_parked.push(*other);
        }
    }
    Ok(lanes)
}

/// How a held ticket stands with the lane cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Standing {
    /// It holds a lane.
    Taking,
    /// A park or a spend stop has no release after it: it keeps its claim
    /// and takes no lane.
    Parked,
    /// An unpark followed its last park or spend stop and no run has
    /// started since, whatever else was recorded after the unpark: it needs
    /// a lane, and takes none until its pass starts.
    Waiting,
}

fn standing(store: &Store, id: TicketId) -> Result<Standing, StoreError> {
    let events = store.events(id)?;
    if stopped(&events).is_some() {
        return Ok(Standing::Parked);
    }
    let unpark = events
        .iter()
        .rposition(|event| STOPS.contains(&event.name.as_str()))
        .and_then(|stop| {
            events[stop + 1..]
                .iter()
                .find(|event| event.name == UNPARKED)
        });
    match unpark {
        Some(unpark) if !store.ran_after(id, unpark.seq)? => Ok(Standing::Waiting),
        _ => Ok(Standing::Taking),
    }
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

/// Why `state` alone refuses a pass over `id`: launching is paused, one
/// runs, a job of it has not stopped, or the host's worker has not
/// registered.
fn refused(state: &State, config: &Config, id: TicketId) -> Option<String> {
    let host = &config.service.host;
    if state.paused {
        Some("launching is paused: yard resume lets passes start".to_string())
    } else if state.running.contains(&id) {
        Some(format!("a pass over {id} is running"))
    } else if state.unlisted.contains(&id) || state.unstopped.values().any(|ticket| *ticket == id) {
        Some(format!("a job of {id} has not stopped yet"))
    } else if state.awaiting.contains(host) {
        Some(format!(
            "the worker for {host} has not registered since yardd started"
        ))
    } else {
        None
    }
}

/// The text a panic was raised with, when it is text.
fn said(panic: &(dyn Any + Send)) -> &str {
    match (panic.downcast_ref::<&str>(), panic.downcast_ref::<String>()) {
        (Some(text), _) => text,
        (_, Some(text)) => text,
        _ => "no message",
    }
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

/// Run one pass over a ticket [`admit`] let in, then stop counting it as
/// running and note when it may run again: after the time GitHub asked for
/// on a rate limit, after the configured wait on any other wait or an
/// error, at once otherwise. The [`MAX_ERRORS`]th error in a row parks the
/// ticket with `pass_failed` and the error's text; the ticket counts as
/// running until the park is written, and the error count clears only once
/// it is. The count is the larger of this process's own and the ticket's
/// stored runs that ended in an error, so a restart does not reset it.
///
/// A panic in the conductor's pass counts as an error, kept in memory only:
/// it leaves no run with an outcome. A panic anywhere else in this function
/// also stops counting the ticket as running, and it runs again after the
/// configured wait.
pub fn pass(
    lanes: &dyn Lanes,
    shared: &Shared,
    clock: &Arc<dyn Clock>,
    config: &Config,
    id: TicketId,
) -> Result<Report, ConductorError> {
    let wait = Duration::from_secs(config.service.wait_secs);
    // Declared first, so it drops last: after any lock this pass holds.
    let _unwind = Unwind {
        shared,
        clock,
        id,
        wait,
    };
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| lanes.pass(id, shared)))
        .unwrap_or_else(|panic| Err(ConductorError::Panicked(said(&*panic).to_string())));
    let stored = match &result {
        Err(error) if uncounted(error) => None,
        Ok(_) => None,
        Err(_) => stored_errors(config, clock, id)
            .inspect_err(|error| eprintln!("yardd: reading {id}'s errors in a row: {error}"))
            .ok(),
    };
    let again = match &result {
        Ok(Report {
            outcome:
                Outcome::Wait {
                    on: Wait::RateLimited(asked),
                    ..
                },
            ..
        }) => Some(*asked),
        Ok(Report {
            outcome: Outcome::Wait { .. },
            ..
        })
        | Err(_) => Some(wait),
        Ok(_) => None,
    };
    let now = clock.monotonic();
    let mut state = shared.lock();
    if let Some(notice) = no_model_notice(&mut state.no_model, id, &result) {
        eprintln!("yardd: {notice}");
    }
    match again {
        Some(after) => state.not_before.insert(id, now + after),
        None => state.not_before.remove(&id),
    };
    let failed = match &result {
        // Another pass over the ticket is at work, or the claim went (a
        // close request drops it): neither is this pass failing.
        Err(error) if uncounted(error) => None,
        Err(error) => {
            let (since, count) = state.errors.entry(id).or_insert((0, 0));
            // An unpark since the last error starts the count again.
            if let Some((unparked, _)) = stored
                && unparked != *since
            {
                (*since, *count) = (unparked, 0);
            }
            *count = (*count + 1).max(stored.map_or(0, |(_, count)| count));
            (*count >= MAX_ERRORS).then(|| error.to_string())
        }
        Ok(_) => {
            state.errors.remove(&id);
            None
        }
    };
    // A ticket being parked still counts as running, so no pass starts
    // before the park is in the record.
    let Some(error) = failed else {
        state.running.remove(&id);
        return result;
    };
    drop(state);
    let parked = park_failed(config, clock, id, &error);
    let mut state = shared.lock();
    match parked {
        // The count clears only once the park is in: a park that failed is
        // tried again on the next error.
        Ok(()) => {
            state.errors.remove(&id);
            drop(state);
            // No pass waits on the ticket's jobs now: stop them so their
            // build slots free.
            stop_jobs(lanes, shared, id, None);
        }
        Err(park) => {
            state.running.remove(&id);
            drop(state);
            eprintln!("yardd: parking {id} after {MAX_ERRORS} errors: {park}");
        }
    }
    result
}

/// What to tell the operator when a pass ended in [`Wait::NoModel`]: the
/// step and that no entry is usable, once per distinct reason. `told` holds
/// the last reason told per ticket and clears when the ticket's pass ends any
/// other way.
fn no_model_notice(
    told: &mut HashMap<TicketId, String>,
    id: TicketId,
    result: &Result<Report, ConductorError>,
) -> Option<String> {
    let Ok(Report {
        outcome: Outcome::Wait {
            step,
            on: Wait::NoModel(why),
        },
        ..
    }) = result
    else {
        told.remove(&id);
        return None;
    };
    (told.insert(id, why.clone()).as_ref() != Some(why))
        .then(|| format!("ticket {id} waits at {step}: no model entry is usable: {why}"))
}

/// Stop the jobs of a ticket yardd has just stopped, or only those under
/// `keys`, which counts as running until this returns, so no pass a release
/// lets in starts beside the stop. A job whose stop fails stays in
/// `unstopped`, for the next tick to try again; a stop of all the ticket's
/// jobs that fails before they are listed leaves the ticket in `unlisted`.
fn stop_jobs(lanes: &dyn Lanes, shared: &Shared, id: TicketId, keys: Option<&[String]>) {
    let stopped = lanes.stop_jobs(id, keys, shared);
    let mut state = shared.lock();
    if let Err(error) = &stopped {
        eprintln!("yardd: stopping {id}'s jobs: {error}");
    }
    if keys.is_none() {
        match stopped {
            Ok(()) => state.unlisted.remove(&id),
            Err(_) => state.unlisted.insert(id),
        };
    }
    state.running.remove(&id);
}

/// Errors that neither count toward [`MAX_ERRORS`] nor reset the count:
/// another pass over the ticket is running, or the pass lost its claim, as a
/// close request makes it.
fn uncounted(error: &ConductorError) -> bool {
    matches!(error, ConductorError::PassRunning(_)) || error.claim_lost()
}

/// Undoes a pass's admission when the pass unwinds from a panic: on a
/// normal return [`pass`] does it.
struct Unwind<'a> {
    shared: &'a Shared,
    clock: &'a Arc<dyn Clock>,
    id: TicketId,
    wait: Duration,
}

impl Drop for Unwind<'_> {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            return;
        }
        let again = self.clock.monotonic() + self.wait;
        let mut state = self.shared.lock();
        state.running.remove(&self.id);
        state.not_before.insert(self.id, again);
    }
}

/// The seq of the ticket's latest `unparked` (0 if none), and how many of its
/// stored runs in a row ended in an error since.
fn stored_errors(
    config: &Config,
    clock: &Arc<dyn Clock>,
    id: TicketId,
) -> Result<(i64, u32), StoreError> {
    let store = Store::open_configured(config, clock.clone())?;
    let since = store
        .events(id)?
        .into_iter()
        .rev()
        .find(|event| event.name == UNPARKED)
        .map_or(0, |event| event.seq);
    Ok((since, store.errors_in_a_row(id, since)?))
}

/// Park the ticket with `pass_failed`, at the step its record puts it at.
/// Appended by `yardd`, which holds no claim: the pass that failed may have
/// lost it, and the park is a record either way.
fn park_failed(
    config: &Config,
    clock: &Arc<dyn Clock>,
    id: TicketId,
    error: &str,
) -> Result<(), StoreError> {
    let store = Store::open_configured(config, clock.clone())?;
    let ticket = store.ticket(id)?;
    // An unreadable event is no reason not to park: it may be the error.
    let events: Vec<Event> = store
        .events(id)?
        .iter()
        .filter_map(|row| Event::from_row(row).ok())
        .collect();
    let step = match place(ticket.kind, &Facts::fold(&events), None).position {
        Position::Run(step) | Position::Wait { step, .. } => step,
        Position::Park(report) => report.step,
        Position::Finished => Step::AfterMerge,
    };
    let report = ParkReport {
        step,
        reason: ParkReason::PassFailed,
        seen: format!("{MAX_ERRORS} passes in a row ended in an error; the last: {error}"),
        logs: Vec::new(),
    };
    let (name, payload) = Event::Parked(store.hinted(&ticket.repo, report)).to_row()?;
    store.append_event(id, &name, &payload)?;
    Ok(())
}

/// What each repo's tickets spent, as one pass reads it.
pub type Medians = HashMap<String, RepoSpends>;

/// The spend brake: stop the ticket when its weighted tokens pass
/// [`SPEND_FACTOR`] times the median of its repo's merged tickets, by
/// appending [`SPEND_STOPPED`]. Both sides count each job's tokens times its
/// entry's weight, and a job that reported none at its kind's estimate
/// ([`Weighted`]). Checked at launch and before each job starts. Wall time is
/// not spend and is not braked on. Once a role unparks a ticket the brake
/// stopped, it does not stop that ticket again.
pub fn brake(store: &Store, ticket: TicketId, medians: &mut Medians) -> Result<bool, StoreError> {
    if store
        .events(ticket)?
        .iter()
        .any(|event| event.name == SPEND_STOPPED)
    {
        return Ok(false);
    }
    let repo = store.ticket(ticket)?.repo;
    if !medians.contains_key(&repo) {
        medians.insert(repo.clone(), store.repo_spends(&repo)?);
    }
    let spends = &medians[&repo];
    let spent = |id: &TicketId| spends.tickets.get(id).copied().unwrap_or_default();
    let merged: Vec<Weighted> = spends.merged.iter().map(spent).collect();
    let Some(median) = median(&merged) else {
        return Ok(false);
    };
    let spend = spent(&ticket);
    if median.weighted <= 0 || spend.weighted <= SPEND_FACTOR * median.weighted {
        return Ok(false);
    }
    let payload = json!({
        "tokens": spend.tokens,
        "median_tokens": median.tokens,
        "weighted_tokens": spend.weighted,
        "median_weighted_tokens": median.weighted,
        "estimated_jobs": spend.estimated,
    });
    store.append_event(ticket, SPEND_STOPPED, &payload)?;
    Ok(true)
}

/// A sweep keeps its repo to itself: it does not start beside another lane
/// in its repo, and nothing starts in a repo where a sweep is in flight.
/// Tickets carry no paths yet, so the repo stands for the sweep's paths.
fn sweep_conflict<'a>(ticket: &Ticket, in_flight: impl Iterator<Item = &'a Ticket>) -> bool {
    in_flight
        .filter(|other| other.repo == ticket.repo)
        .any(|other| ticket.kind == TicketKind::Sweep || other.kind == TicketKind::Sweep)
}

/// The upper median spend of merged tickets, measure by measure; `None`
/// with fewer than [`MIN_MERGED`].
fn median(spends: &[Weighted]) -> Option<Weighted> {
    if spends.len() < MIN_MERGED {
        return None;
    }
    let middle = |measure: fn(&Weighted) -> i64| {
        let mut values: Vec<i64> = spends.iter().map(measure).collect();
        values.sort_unstable();
        values[values.len() / 2]
    };
    Some(Weighted {
        tokens: middle(|spend| spend.tokens),
        weighted: middle(|spend| spend.weighted),
        estimated: middle(|spend| spend.estimated),
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Mutex;

    use super::*;
    use crate::ports::PortError;
    use crate::store::testing::{new_ticket, ticket};

    /// Every pass ends in an error before reaching the conductor.
    struct Failing;

    impl Lanes for Failing {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            Err(ConductorError::Port(PortError::Failed {
                port: "git",
                message: "cannot lock ref".to_string(),
            }))
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    /// A clock that notes, each time it is read, whether the ticket counts
    /// as running: the store reads it as it appends the park.
    struct Watching {
        shared: Arc<Shared>,
        ticket: TicketId,
        running: Mutex<Vec<bool>>,
    }

    impl Clock for Watching {
        fn now(&self) -> Timestamp {
            let running = self.shared.lock().running.contains(&self.ticket);
            self.running.lock().unwrap().push(running);
            Timestamp(1_000_000)
        }
    }

    fn config(name: &str) -> Config {
        let dir = std::env::temp_dir().join(format!("yard-disp-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Config::parse(&crate::config::testing::text("yard.db"), Path::new(&dir)).unwrap()
    }

    /// With a cap of one, ticket A finishing and ticket B starting never
    /// shows two lanes in use: the claims and the running set are read
    /// together.
    #[test]
    fn lanes_in_use_never_counts_a_finished_ticket_and_the_one_that_replaced_it() {
        let config = config("lanes-handover");
        let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let tickets = [ticket(&store, "a", &[]).id, ticket(&store, "b", &[]).id];
        let host = holder(&config.service.host);
        let shared = Arc::new(Shared::new(1));
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let handover = {
            let (shared, done, host) = (shared.clone(), done.clone(), host.clone());
            let (database, clock) = (config.database.clone(), clock.clone());
            std::thread::spawn(move || {
                let store = Store::open(&database, clock).unwrap();
                let lease = Duration::from_secs(60);
                for round in 0..2000 {
                    let this = tickets[round % 2];
                    // A pass is marked running, then claims; it releases its
                    // claim, then loses the mark.
                    shared.lock().running.insert(this);
                    store.claim(this, &host, lease).unwrap();
                    store.release_claim(this, &host).unwrap();
                    shared.lock().running.remove(&this);
                }
                done.store(true, std::sync::atomic::Ordering::SeqCst);
            })
        };
        let mut most = 0;
        while !done.load(std::sync::atomic::Ordering::SeqCst) {
            let (held, running) = held_and_running(&store, &shared, &config.service.host).unwrap();
            let lanes = lanes_in_use(&store, &held, &running, None).unwrap();
            most = most.max(lanes.taking.len());
        }
        handover.join().unwrap();
        assert!(most <= 1, "{most} lanes in use at once, with a cap of one");
    }

    /// Run passes that error until the error count reaches [`MAX_ERRORS`].
    fn fail_out(config: &Config, shared: &Shared, clock: &Arc<dyn Clock>, id: TicketId) {
        for _ in 0..MAX_ERRORS {
            shared.lock().running.insert(id);
            assert!(pass(&Failing, shared, clock, config, id).is_err());
        }
    }

    #[test]
    fn a_ticket_counts_as_running_until_its_pass_failed_park_is_written() {
        let config = config("running");
        let shared = Arc::new(Shared::new(1));
        let watching = Arc::new(Watching {
            shared: shared.clone(),
            ticket: TicketId(1),
            running: Mutex::new(Vec::new()),
        });
        let clock: Arc<dyn Clock> = watching.clone();
        let id = ticket(
            &Store::open(&config.database, clock.clone()).unwrap(),
            "a",
            &[],
        )
        .id;
        watching.running.lock().unwrap().clear();

        fail_out(&config, &shared, &clock, id);

        let store = Store::open(&config.database, clock.clone()).unwrap();
        assert_eq!(store.events(id).unwrap().last().unwrap().name, "parked");
        // The last read is the park's append.
        assert_eq!(watching.running.lock().unwrap().last(), Some(&true));
        assert!(!shared.lock().running.contains(&id));
        assert!(!shared.lock().errors.contains_key(&id));
    }

    #[test]
    fn a_pass_failed_park_gets_the_hints_its_text_matches() {
        let mut config = config("pass-failed-hint");
        config
            .repos
            .get_mut("example/widgets")
            .unwrap()
            .environment_hints = vec![
            crate::config::EnvironmentHint {
                pattern: "cannot lock ref".to_string(),
                hint: "clear the stale lock file".to_string(),
            },
            crate::config::EnvironmentHint {
                pattern: "no such text".to_string(),
                hint: "not added".to_string(),
            },
        ];
        let shared = Shared::new(1);
        let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;

        fail_out(&config, &shared, &clock, id);

        let park = store.events(id).unwrap().pop().unwrap();
        assert_eq!(park.name, "parked");
        let seen = park.payload["seen"].as_str().unwrap();
        assert!(
            seen.ends_with("cannot lock ref\nclear the stale lock file"),
            "{seen}"
        );
        assert!(!seen.contains("not added"), "{seen}");
    }

    #[test]
    fn a_park_that_fails_keeps_the_count_so_the_next_error_parks_again() {
        let config = config("park-fails");
        let shared = Shared::new(1);
        let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        // No such ticket in the store: the park cannot be written.
        let missing = TicketId(1);
        Store::open(&config.database, clock.clone()).unwrap();

        fail_out(&config, &shared, &clock, missing);
        assert_eq!(
            shared.lock().errors.get(&missing).map(|(_, count)| *count),
            Some(MAX_ERRORS)
        );
        assert!(!shared.lock().running.contains(&missing));

        // The ticket appears; the next error parks it.
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = store.new_ticket(&new_ticket("a", &[])).unwrap().id;
        assert_eq!(id, missing);
        shared.lock().running.insert(id);
        assert!(pass(&Failing, &shared, &clock, &config, id).is_err());
        assert_eq!(store.events(id).unwrap().last().unwrap().name, "parked");
        assert!(!shared.lock().errors.contains_key(&id));
    }

    /// Every pass ends in the error `0` makes: a lost claim, as a pass
    /// waiting on a job sees once a close request drops it, or another pass
    /// over the ticket at work.
    struct Losing(fn(TicketId) -> ConductorError);

    impl Lanes for Losing {
        fn pass(&self, id: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            Err(self.0(id))
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    #[test]
    fn a_lost_claim_after_a_close_request_neither_counts_nor_parks() {
        let lost: [fn(TicketId) -> ConductorError; 2] = [
            // The conductor's renewal in a job wait.
            |ticket| {
                ConductorError::Store(StoreError::ClaimLost {
                    ticket,
                    holder: "run@h".to_string(),
                })
            },
            // The gate's check before a queued start.
            |_| {
                ConductorError::Port(PortError::ClaimLost {
                    port: "yardd",
                    message: "lost".to_string(),
                })
            },
        ];
        for (n, lost) in lost.into_iter().enumerate() {
            let config = config(&format!("claim-lost-{n}"));
            let shared = Shared::new(1);
            let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(
                Timestamp(1_000_000),
            ));
            let store = Store::open(&config.database, clock.clone()).unwrap();
            let id = ticket(&store, "a", &[]).id;
            let close = json!({"reason": "duplicate", "by": "flywheel"});
            store.append_event(id, "close.requested", &close).unwrap();

            for _ in 0..MAX_ERRORS {
                shared.lock().running.insert(id);
                assert!(pass(&Losing(lost), &shared, &clock, &config, id).is_err());
            }
            let last = store.events(id).unwrap().pop().unwrap();
            assert_eq!(last.name, "close.requested", "case {n}");
            assert!(!shared.lock().errors.contains_key(&id), "case {n}");
            assert!(!shared.lock().running.contains(&id), "case {n}");
        }
    }

    #[test]
    fn pass_running_errors_neither_count_nor_park() {
        let config = config("pass-running");
        let shared = Shared::new(1);
        let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;

        for _ in 0..MAX_ERRORS {
            shared.lock().running.insert(id);
            assert!(matches!(
                pass(
                    &Losing(ConductorError::PassRunning),
                    &shared,
                    &clock,
                    &config,
                    id
                ),
                Err(ConductorError::PassRunning(_))
            ));
        }
        assert!(reasons(&store, id).is_empty());
        assert!(!shared.lock().errors.contains_key(&id));
    }

    #[test]
    fn admission_refuses_a_ticket_whose_pass_is_running() {
        let config = config("admit-running");
        let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        let shared = Shared::new(1);
        shared.lock().running.insert(id);

        let admitted = admit(
            &store,
            &config,
            &Failing,
            &shared,
            id,
            &mut Default::default(),
        );
        assert_eq!(
            admitted.unwrap(),
            Err(format!("a pass over {id} is running"))
        );
        assert!(shared.lock().running.contains(&id));
    }

    /// Every pass waits on a GitHub rate limit that asked for this long.
    struct Limited(Duration);

    impl Lanes for Limited {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            let outcome = Outcome::Wait {
                step: Step::WaitCi,
                on: Wait::RateLimited(self.0),
            };
            Ok(Report {
                outcome,
                alerts: Vec::new(),
            })
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    #[test]
    fn a_rate_limited_ticket_waits_as_long_as_github_asked() {
        let config = config("rate-limited");
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let id = ticket(
            &Store::open(&config.database, clock.clone()).unwrap(),
            "a",
            &[],
        )
        .id;
        let wait = Duration::from_secs(config.service.wait_secs);
        let asked = wait * 10;
        let shared = Arc::new(Shared::new(1));
        let mut dispatcher =
            Dispatcher::new(config.clone(), clock, Arc::new(Limited(asked)), shared).unwrap();

        assert_eq!(dispatcher.tick().unwrap(), [id]);
        dispatcher.settle();
        fake.advance(wait);
        assert_eq!(dispatcher.tick().unwrap(), []);
        fake.advance(asked - wait);
        assert_eq!(dispatcher.tick().unwrap(), [id]);
        dispatcher.settle();
    }

    /// Every pass ends in a `NoModel` wait for the same reason.
    struct NoEntry(&'static str);

    impl Lanes for NoEntry {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            Ok(Report {
                outcome: Outcome::Wait {
                    step: Step::Review,
                    on: Wait::NoModel(self.0.to_string()),
                },
                alerts: Vec::new(),
            })
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    /// The dispatcher's own pass keeps a successful `NoModel` report: it
    /// notes the reason it told the operator, and retries after the wait.
    #[test]
    fn a_pass_that_waits_on_no_model_is_told_to_the_operator_and_retried_later() {
        let config = config("no-model-pass");
        let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        let shared = Shared::new(1);
        shared.lock().running.insert(id);

        let lanes = NoEntry("a-2 (family a wrote the change)");
        let result = pass(&lanes, &shared, &clock, &config, id).unwrap();
        assert!(matches!(
            result.outcome,
            Outcome::Wait {
                step: Step::Review,
                on: Wait::NoModel(_)
            }
        ));
        let state = shared.lock();
        assert_eq!(
            state.no_model.get(&id).map(String::as_str),
            Some("a-2 (family a wrote the change)")
        );
        assert!(state.not_before.contains_key(&id));
        assert!(!state.running.contains(&id));
    }

    #[test]
    fn a_no_model_wait_is_told_once_naming_the_step_and_that_no_entry_is_usable() {
        let wait = |why: &str| {
            Ok(Report {
                outcome: Outcome::Wait {
                    step: Step::Review,
                    on: Wait::NoModel(why.to_string()),
                },
                alerts: Vec::new(),
            })
        };
        let id = TicketId(7);
        let mut told = HashMap::new();
        let first = no_model_notice(&mut told, id, &wait("a-1 (family a wrote the change)"));
        let first = first.unwrap();
        assert!(first.contains(&id.to_string()), "{first}");
        assert!(first.contains(&Step::Review.to_string()), "{first}");
        assert!(first.contains("no model entry is usable"), "{first}");
        assert!(first.contains("a-1 (family a wrote the change)"), "{first}");
        // The same reason on the next pass is not told again; a new one is.
        assert_eq!(
            no_model_notice(&mut told, id, &wait("a-1 (family a wrote the change)")),
            None
        );
        assert!(no_model_notice(&mut told, id, &wait("b-1 (depleted)")).is_some());
        // A pass that ends otherwise clears it, so the next wait is told.
        let done = Ok(Report {
            outcome: Outcome::Done,
            alerts: Vec::new(),
        });
        assert_eq!(no_model_notice(&mut told, id, &done), None);
        assert!(no_model_notice(&mut told, id, &wait("b-1 (depleted)")).is_some());
    }

    /// A held ticket unparked after a block waits behind its blocker and goes
    /// on once the blocker closes; a close request runs past its blocker.
    #[test]
    fn a_held_unparked_ticket_waits_on_its_open_blocker() {
        let config = config("held-blocked");
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let held = ticket(&store, "held", &[]).id;
        let blocker = ticket(&store, "blocker", &[]).id;
        let closing = ticket(&store, "closing", &[blocker]).id;
        store
            .claim(
                held,
                &holder(&config.service.host),
                Duration::from_secs(3600),
            )
            .unwrap();
        let park = json!({"reason": "nothing_built", "step": "build"});
        store.append_event(held, "parked", &park).unwrap();
        store.block(held, blocker).unwrap();
        store
            .append_event(held, UNPARKED, &json!({ "by": "yard unpark" }))
            .unwrap();
        let close = json!({"reason": "duplicate", "by": "flywheel"});
        store
            .append_event(closing, "close.requested", &close)
            .unwrap();
        let wait = Duration::from_secs(config.service.wait_secs);
        let shared = Arc::new(Shared::new(1));
        let mut dispatcher = Dispatcher::new(
            config.clone(),
            clock,
            Arc::new(Limited(wait)),
            shared.clone(),
        )
        .unwrap();

        assert_eq!(dispatcher.tick().unwrap(), [blocker, closing]);
        dispatcher.settle();
        let refused = admit(
            &store,
            &config,
            &Failing,
            &shared,
            held,
            &mut Default::default(),
        );
        assert_eq!(
            refused.unwrap(),
            Err(format!(
                "{held} is blocked by {blocker}: it runs once they close"
            ))
        );

        store.close_ticket(blocker).unwrap();
        assert_eq!(dispatcher.tick().unwrap(), [held]);
        dispatcher.settle();
    }

    /// Each pass ends with the next scripted error and records its run with
    /// the outcome the conductor stores for it.
    struct Scripted {
        database: PathBuf,
        clock: Arc<crate::ports::clock::fake::FakeClock>,
        errors: Mutex<Vec<ConductorError>>,
    }

    impl Lanes for Scripted {
        fn pass(&self, id: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            let store = Store::open(&self.database, self.clock.clone()).unwrap();
            let run = store.start_run(id, "test-host").unwrap();
            let result = Err(self.errors.lock().unwrap().remove(0));
            store
                .end_run(run, crate::conductor::run_outcome(&result))
                .unwrap();
            self.clock.advance(Duration::from_millis(1));
            result
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    /// An error, a claim lost to a close request, a restart, then an error
    /// while closing: two errors, so no park, and the close can run again.
    #[test]
    fn a_lost_claim_between_errors_does_not_count_toward_a_park_across_a_restart() {
        let config = config("claim-lost-restart");
        let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        let failed = || {
            ConductorError::Port(PortError::Failed {
                port: "git",
                message: "cannot lock ref".to_string(),
            })
        };
        let lost = ConductorError::Store(StoreError::ClaimLost {
            ticket: id,
            holder: "run@h".to_string(),
        });
        let lanes = Scripted {
            database: config.database.clone(),
            clock: clock.clone(),
            errors: Mutex::new(vec![failed(), lost, failed()]),
        };
        let dyn_clock: Arc<dyn Clock> = clock.clone();
        let run = |shared: &Shared| {
            shared.lock().running.insert(id);
            assert!(pass(&lanes, shared, &dyn_clock, &config, id).is_err());
        };

        let before = Shared::new(1);
        run(&before);
        let close = json!({"reason": "duplicate", "by": "flywheel"});
        store.append_event(id, "close.requested", &close).unwrap();
        run(&before);
        // yardd restarts: its count is gone, the stored runs are not.
        let after = Shared::new(1);
        run(&after);

        assert!(reasons(&store, id).is_empty());
        assert_eq!(
            store.events(id).unwrap().pop().unwrap().name,
            "close.requested"
        );
        let outcomes: Vec<_> = store
            .runs(id)
            .unwrap()
            .into_iter()
            .map(|run| run.outcome.unwrap())
            .collect();
        assert_eq!(outcomes, ["error", "claim_lost", "error"]);
    }

    /// Every pass records a run that ends in an error, as the conductor does.
    struct Erring {
        database: PathBuf,
        clock: Arc<crate::ports::clock::fake::FakeClock>,
        /// How far the clock moves after each run.
        step: Duration,
    }

    impl Lanes for Erring {
        fn pass(&self, id: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            let store = Store::open(&self.database, self.clock.clone()).unwrap();
            let run = store.start_run(id, "test-host").unwrap();
            store.end_run(run, "error").unwrap();
            self.clock.advance(self.step);
            Failing.pass(id, &Shared::new(1))
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    /// One erring pass over the ticket on `shared`.
    fn err(lanes: &Erring, shared: &Shared, config: &Config, id: TicketId) {
        let clock: Arc<dyn Clock> = lanes.clock.clone();
        shared.lock().running.insert(id);
        assert!(pass(lanes, shared, &clock, config, id).is_err());
    }

    fn reasons(store: &Store, id: TicketId) -> Vec<String> {
        store
            .events(id)
            .unwrap()
            .iter()
            .filter(|event| event.name == "parked")
            .map(|event| event.payload["reason"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn errors_before_a_restart_count_toward_the_pass_failed_park() {
        let config = config("restart");
        let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        let lanes = Erring {
            database: config.database.clone(),
            clock,
            step: Duration::from_millis(1),
        };

        let before = Shared::new(1);
        err(&lanes, &before, &config, id);
        err(&lanes, &before, &config, id);
        assert!(reasons(&store, id).is_empty());

        // yardd restarts: its memory is gone, the runs are not.
        let after = Shared::new(1);
        err(&lanes, &after, &config, id);
        assert_eq!(reasons(&store, id), ["pass_failed"]);
    }

    #[test]
    fn an_unpark_starts_the_count_again_after_a_restart() {
        let config = config("unpark");
        let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        let lanes = Erring {
            database: config.database.clone(),
            clock: clock.clone(),
            step: Duration::from_millis(1),
        };
        let before = Shared::new(1);
        for _ in 0..MAX_ERRORS {
            err(&lanes, &before, &config, id);
        }
        assert_eq!(reasons(&store, id), ["pass_failed"]);

        clock.advance(Duration::from_millis(1));
        store
            .append_event(id, UNPARKED, &json!({ "by": "yard unpark" }))
            .unwrap();
        let after = Shared::new(1);
        err(&lanes, &after, &config, id);
        err(&lanes, &after, &config, id);
        assert_eq!(reasons(&store, id), ["pass_failed"]);
        err(&lanes, &after, &config, id);
        assert_eq!(reasons(&store, id), ["pass_failed", "pass_failed"]);
    }

    #[test]
    fn an_unpark_starts_the_count_again_without_a_restart() {
        let config = config("unpark-memory");
        let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        let lanes = Erring {
            database: config.database.clone(),
            clock: clock.clone(),
            step: Duration::from_millis(1),
        };
        let shared = Shared::new(1);
        let dyn_clock: Arc<dyn Clock> = clock.clone();
        // Two errors that wrote no run, then the ticket is stopped and
        // unparked by other means.
        for _ in 0..2 {
            shared.lock().running.insert(id);
            assert!(pass(&Failing, &shared, &dyn_clock, &config, id).is_err());
        }
        clock.advance(Duration::from_millis(1));
        store
            .append_event(id, UNPARKED, &json!({ "by": "yard unpark" }))
            .unwrap();

        err(&lanes, &shared, &config, id);
        assert!(reasons(&store, id).is_empty());
    }

    #[test]
    fn runs_and_an_unpark_in_one_millisecond_are_ordered_by_the_record() {
        let config = config("unpark-same-ms");
        let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        // The clock never moves.
        let lanes = Erring {
            database: config.database.clone(),
            clock,
            step: Duration::ZERO,
        };
        err(&lanes, &Shared::new(1), &config, id);
        err(&lanes, &Shared::new(1), &config, id);
        store
            .append_event(id, UNPARKED, &json!({ "by": "yard unpark" }))
            .unwrap();

        // Each pass on a fresh `Shared`, as after a restart.
        err(&lanes, &Shared::new(1), &config, id);
        err(&lanes, &Shared::new(1), &config, id);
        assert!(reasons(&store, id).is_empty());
        err(&lanes, &Shared::new(1), &config, id);
        assert_eq!(reasons(&store, id), ["pass_failed"]);
    }

    /// Main reads as `ci` says; no pass is ever launched.
    struct Main {
        ci: Mutex<BaseCi>,
    }

    impl Lanes for Main {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            unreachable!("no ticket to launch")
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(*self.ci.lock().unwrap())
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    /// A dispatcher over `config` whose main reads as `main` says, and the
    /// state it marks red.
    fn on_main(
        config: &Config,
        clock: &Arc<dyn Clock>,
        main: &Arc<Main>,
    ) -> (Dispatcher, Arc<Shared>) {
        let shared = Arc::new(Shared::new(1));
        let dispatcher =
            Dispatcher::new(config.clone(), clock.clone(), main.clone(), shared.clone());
        (dispatcher.unwrap(), shared)
    }

    /// Every change of a main in `store`: whether red, and when.
    fn changes(store: &Store) -> Vec<(bool, i64)> {
        let all = store.main_changes_since(Timestamp(0)).unwrap();
        all.iter().map(|change| (change.red, change.at.0)).collect()
    }

    #[test]
    fn a_red_main_is_recorded_once_and_its_record_survives_a_restart() {
        let config = config("red-main");
        let repo = config.repos.keys().next().unwrap().clone();
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let main = Arc::new(Main {
            ci: Mutex::new(BaseCi::Red),
        });
        let (mut dispatcher, shared) = on_main(&config, &clock, &main);
        dispatcher.tick().unwrap();
        fake.advance(Duration::from_secs(1));
        dispatcher.tick().unwrap();
        assert!(shared.lock().red.contains(&repo));
        drop(dispatcher);

        // A restart forgets the red state in memory, not the record.
        let (mut dispatcher, shared) = on_main(&config, &clock, &main);
        assert!(shared.lock().red.is_empty());
        let store = Store::open(&config.database, clock.clone()).unwrap();
        assert_eq!(changes(&store), [(true, 1_000)]);
        fake.advance(Duration::from_secs(1));
        dispatcher.tick().unwrap();
        assert_eq!(changes(&store), [(true, 1_000)], "red read again");
        *main.ci.lock().unwrap() = BaseCi::Green;
        fake.advance(Duration::from_secs(1));
        dispatcher.tick().unwrap();
        assert!(shared.lock().red.is_empty());
        assert_eq!(changes(&store), [(true, 1_000), (false, 4_000)]);
    }

    #[test]
    fn a_pending_main_keeps_the_state_it_had_and_records_nothing() {
        let config = config("pending-main");
        let repo = config.repos.keys().next().unwrap().clone();
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let main = Arc::new(Main {
            ci: Mutex::new(BaseCi::Pending),
        });
        let set = |ci| *main.ci.lock().unwrap() = ci;
        let (mut dispatcher, shared) = on_main(&config, &clock, &main);
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let red = || shared.lock().red.contains(&repo);

        // Green on first sight.
        dispatcher.tick().unwrap();
        assert!(!red());
        assert_eq!(changes(&store), []);

        // A finished failure turns it red; pending after it stays red.
        set(BaseCi::Red);
        fake.advance(Duration::from_secs(1));
        dispatcher.tick().unwrap();
        set(BaseCi::Pending);
        fake.advance(Duration::from_secs(1));
        dispatcher.tick().unwrap();
        assert!(red());
        assert_eq!(changes(&store), [(true, 2_000)]);

        // An all-passed commit turns it green; pending after it stays green.
        set(BaseCi::Green);
        fake.advance(Duration::from_secs(1));
        dispatcher.tick().unwrap();
        set(BaseCi::Pending);
        fake.advance(Duration::from_secs(1));
        dispatcher.tick().unwrap();
        assert!(!red());
        assert_eq!(changes(&store), [(true, 2_000), (false, 4_000)]);
    }

    #[test]
    fn a_failed_red_main_close_is_retried_with_the_count_of_held_merges() {
        let config = config("red-main-retry");
        let repo = config.repos.keys().next().unwrap().clone();
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let root = store
            .new_post(&crate::store::NewPost {
                sender: "yardd".to_string(),
                addressee: Some("owner".to_string()),
                kind: crate::store::PostKind::Alert,
                ticket: None,
                reply_to: None,
                body: crate::store::red_main_title(&repo),
            })
            .unwrap()
            .id;
        let main = Arc::new(Main {
            ci: Mutex::new(BaseCi::Red),
        });
        let (mut dispatcher, shared) = on_main(&config, &clock, &main);
        dispatcher.tick().unwrap();
        for pr in [1, 2] {
            shared
                .lock()
                .held
                .entry(repo.clone())
                .or_default()
                .insert(crate::types::PrNumber(pr));
        }

        // The close fails once: a trigger refuses the thread's green post.
        let other = rusqlite::Connection::open(&config.database).unwrap();
        other
            .execute_batch(
                "CREATE TRIGGER no_green BEFORE INSERT ON posts
                 WHEN NEW.body LIKE 'Main is green%'
                 BEGIN SELECT RAISE(ABORT, 'refused'); END;",
            )
            .unwrap();
        *main.ci.lock().unwrap() = BaseCi::Green;
        fake.advance(Duration::from_secs(1));
        dispatcher.tick().unwrap();
        assert!(store.topic(root).unwrap().open);

        other.execute_batch("DROP TRIGGER no_green;").unwrap();
        fake.advance(Duration::from_secs(1));
        dispatcher.tick().unwrap();
        let topic = store.topic(root).unwrap();
        assert!(!topic.open);
        assert_eq!(
            topic.replies[0].body,
            "Main is green again; 2 merges were held"
        );
        assert!(shared.lock().held.is_empty());
    }

    /// Every pass panics; main is green.
    struct Panicking;

    impl Lanes for Panicking {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            panic!("a pass that panics");
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    #[test]
    fn a_pass_that_panics_stops_counting_its_ticket_as_running() {
        let config = config("pass-panics");
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let id = ticket(
            &Store::open(&config.database, clock.clone()).unwrap(),
            "a",
            &[],
        )
        .id;
        let shared = Arc::new(Shared::new(1));
        let mut dispatcher =
            Dispatcher::new(config.clone(), clock, Arc::new(Panicking), shared.clone()).unwrap();

        assert_eq!(dispatcher.tick().unwrap(), [id]);
        dispatcher.settle();

        let state = shared.lock();
        assert!(!state.running.contains(&id));
        let wait = Duration::from_secs(config.service.wait_secs);
        assert_eq!(state.not_before.get(&id), Some(&wait));
    }

    #[test]
    fn a_pass_that_panics_every_time_parks_after_three() {
        let config = config("panics-park");
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        let shared = Shared::new(1);
        for _ in 0..MAX_ERRORS {
            shared.lock().running.insert(id);
            assert!(matches!(
                pass(&Panicking, &shared, &clock, &config, id),
                Err(ConductorError::Panicked(_))
            ));
        }
        let parks = store.events(id).unwrap();
        let park = parks.last().unwrap();
        assert_eq!(park.name, "parked");
        assert_eq!(park.payload["reason"], "pass_failed");
        let seen = park.payload["seen"].as_str().unwrap();
        assert!(seen.contains("a pass that panics"), "seen: {seen}");
        assert!(!shared.lock().running.contains(&id));
    }

    /// A clock that, once armed, blocks each read until the test lets it
    /// go: a store call that waits on SQLite.
    struct Stalling {
        armed: std::sync::atomic::AtomicBool,
        entered: Mutex<std::sync::mpsc::Sender<()>>,
        go: Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl Clock for Stalling {
        fn now(&self) -> Timestamp {
            if self.armed.swap(false, std::sync::atomic::Ordering::SeqCst) {
                let _ = self.entered.lock().unwrap().send(());
                let _ = self.go.lock().unwrap().recv();
            }
            Timestamp(1_000)
        }
    }

    #[test]
    fn admit_leaves_the_state_lock_free_while_it_waits_on_the_store() {
        let config = config("admit-lock");
        let (entered, stalled) = std::sync::mpsc::channel();
        let (go, wait) = std::sync::mpsc::channel();
        let stalling = Arc::new(Stalling {
            armed: false.into(),
            entered: Mutex::new(entered),
            go: Mutex::new(wait),
        });
        let clock: Arc<dyn Clock> = stalling.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        let shared = Arc::new(Shared::new(1));

        stalling
            .armed
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let admitting = {
            let (config, shared, clock) = (config.clone(), shared.clone(), clock.clone());
            std::thread::spawn(move || {
                let store = Store::open(&config.database, clock).unwrap();
                admit(
                    &store,
                    &config,
                    &Failing,
                    &shared,
                    id,
                    &mut Default::default(),
                )
                .unwrap()
            })
        };
        stalled.recv_timeout(Duration::from_secs(10)).unwrap();

        let (locked, got) = std::sync::mpsc::channel();
        let locker = shared.clone();
        std::thread::spawn(move || {
            drop(locker.lock());
            let _ = locked.send(());
        });
        let free = got.recv_timeout(Duration::from_millis(100));
        go.send(()).unwrap();
        assert!(free.is_ok(), "the state lock was held while admit waited");
        assert_eq!(admitting.join().unwrap(), Ok(()));
        assert!(shared.lock().running.contains(&id));
    }

    #[test]
    fn main_turning_red_while_admit_reads_the_store_refuses_the_ticket() {
        let config = config("admit-red");
        let (entered, stalled) = std::sync::mpsc::channel();
        let (go, wait) = std::sync::mpsc::channel();
        let stalling = Arc::new(Stalling {
            armed: false.into(),
            entered: Mutex::new(entered),
            go: Mutex::new(wait),
        });
        let clock: Arc<dyn Clock> = stalling.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let ticket = ticket(&store, "a", &[]);
        let shared = Arc::new(Shared::new(1));

        stalling
            .armed
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let admitting = {
            let (config, shared) = (config.clone(), shared.clone());
            std::thread::spawn(move || {
                let store = Store::open(&config.database, clock).unwrap();
                admit(
                    &store,
                    &config,
                    &Failing,
                    &shared,
                    ticket.id,
                    &mut Default::default(),
                )
                .unwrap()
            })
        };
        stalled.recv_timeout(Duration::from_secs(10)).unwrap();
        shared.lock().red.insert(ticket.repo.clone());
        go.send(()).unwrap();

        let refused = admitting.join().unwrap().unwrap_err();
        assert!(refused.contains("is red"), "{refused}");
        assert!(!shared.lock().running.contains(&ticket.id));
    }

    /// Main's first read panics, the second is green; later reads block, so
    /// the dispatcher stops ticking once the test has what it needs.
    struct PanicsOnce {
        reads: std::sync::atomic::AtomicUsize,
        second: Mutex<std::sync::mpsc::Sender<()>>,
    }

    impl Lanes for PanicsOnce {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            unreachable!("no ticket to launch")
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            match self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
                0 => panic!("main's first read panics"),
                1 => {
                    self.second.lock().unwrap().send(()).unwrap();
                    Ok(BaseCi::Green)
                }
                _ => loop {
                    std::thread::park();
                },
            }
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    #[test]
    fn a_tick_that_panics_does_not_end_the_dispatcher() {
        let mut config = config("tick-panics");
        config.service.tick_secs = 0;
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let (second, read_again) = std::sync::mpsc::channel();
        let lanes = Arc::new(PanicsOnce {
            reads: 0.into(),
            second: Mutex::new(second),
        });
        let shared = Arc::new(Shared::new(1));
        let dispatcher = Dispatcher::new(config, clock, lanes, shared).unwrap();

        let running = std::thread::spawn(move || dispatcher.run());

        read_again
            .recv_timeout(Duration::from_secs(10))
            .expect("main read again after the panic");
        assert!(!running.is_finished());
    }

    fn spend(tokens: i64, weighted: i64) -> Weighted {
        Weighted {
            tokens,
            weighted,
            estimated: 0,
        }
    }

    #[test]
    fn the_median_needs_three_merged_tickets() {
        assert_eq!(median(&[spend(1, 1), spend(2, 2)]), None);
        let spends = [spend(30, 1), spend(10, 9), spend(20, 5), spend(99, 2)];
        assert_eq!(median(&spends), Some(spend(30, 5)));
    }
}
