//! The dispatcher: the part of `yardd` that launches conductor passes.
//!
//! Each tick it makes a backup when one is due, reads main's CI for every
//! repo, then, unless launching is paused, launches a pass on its own thread
//! for each ticket that may run:
//!
//! - A ticket this host holds the claim on (in flight, last pass ended in a
//!   wait) runs again once its wait is over. It already holds a lane.
//! - A ticket on the ready list starts while the host has a free lane, its
//!   repo's main is green, and no sweep shares its repo.
//!
//! Neither runs while a pass over it is running, nor while its last record
//! is a park or a spend stop: `yard unpark` puts it back.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::json;

use crate::conductor::{Outcome, Report, Wait};
use crate::config::Config;
use crate::ports::clock::Clock;
use crate::service::{Lanes, Shared, holder};
use crate::store::{Caps, EventRow, Spend, Store, StoreError, Ticket, TicketKind, TicketState};
use crate::types::{TicketId, Timestamp};

/// Event names that stop a ticket until a later record (`unparked`) follows.
pub const STOPS: [&str; 2] = ["parked", SPEND_STOPPED];
/// Appended when a ticket's spend passes the brake.
pub const SPEND_STOPPED: &str = "spend.stopped";
/// Appended by `yard unpark`: the ticket may run again.
pub const UNPARKED: &str = "unparked";
/// The spend brake stops a ticket past this many times the median.
pub const SPEND_FACTOR: i64 = 3;
/// The brake needs this many merged tickets before a median means anything.
pub const MIN_MERGED: usize = 3;

pub struct Dispatcher {
    config: Config,
    store: Store,
    clock: Arc<dyn Clock>,
    lanes: Arc<dyn Lanes>,
    shared: Arc<Shared>,
    passes: Vec<JoinHandle<()>>,
    last_backup: Option<Timestamp>,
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
        let store = Store::open(&config.database, clock.clone())?;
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

    /// Tick forever, `tick_secs` apart.
    pub fn run(mut self) {
        let every = Duration::from_secs(self.config.service.tick_secs);
        loop {
            if let Err(error) = self.tick() {
                eprintln!("yardd: dispatcher: {error}");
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
        self.read_main();
        let launched = self.launch(now);
        backup?;
        Ok(launched?)
    }

    fn caps(&self) -> Result<Caps, StoreError> {
        let host = &self.config.service.host;
        let configured = self.config.hosts.get(host).map(|host| Caps {
            lanes: host.lanes,
            builds: host.builds,
        });
        let caps = self.store.caps(host)?.or(configured);
        Ok(caps.unwrap_or(Caps {
            lanes: 0,
            builds: 0,
        }))
    }

    /// Mark each repo whose main is red; a repo whose CI cannot be read
    /// keeps what it had.
    fn read_main(&self) {
        for repo in self.config.repos.keys() {
            match self.lanes.main_green(repo) {
                Ok(true) => {
                    self.shared.lock().red.remove(repo);
                }
                Ok(false) => {
                    self.shared.lock().red.insert(repo.clone());
                }
                Err(error) => eprintln!("yardd: reading main of {repo}: {error}"),
            }
        }
    }

    fn launch(&mut self, now: Timestamp) -> Result<Vec<TicketId>, StoreError> {
        let caps = self.caps()?;
        self.shared.slots.set_cap(caps.builds);
        let state = self.shared.lock().clone();
        if state.paused {
            return Ok(Vec::new());
        }
        let held = self.store.held_by(&holder(&self.config.service.host))?;
        let mut in_flight: BTreeMap<TicketId, Ticket> = BTreeMap::new();
        for id in held.iter().chain(&state.running) {
            in_flight.insert(*id, self.store.ticket(*id)?);
        }
        let ready = self.store.ready_list()?;
        let candidates = held.iter().map(|id| (*id, false));
        let candidates = candidates.chain(ready.iter().map(|ticket| (ticket.id, true)));
        let mut medians = None;
        let mut launched = Vec::new();
        for (id, new) in candidates {
            let waiting = state.not_before.get(&id).is_some_and(|at| *at > now);
            if state.running.contains(&id) || waiting {
                continue;
            }
            let ticket = self.store.ticket(id)?;
            if ticket.state == TicketState::Closed || !self.config.repos.contains_key(&ticket.repo)
            {
                continue;
            }
            let events = self.store.events(id)?;
            if events
                .last()
                .is_some_and(|last| STOPS.contains(&last.name.as_str()))
            {
                continue;
            }
            if new
                && (in_flight.len() >= caps.lanes as usize
                    || state.red.contains(&ticket.repo)
                    || sweep_conflict(&ticket, in_flight.values()))
            {
                continue;
            }
            if self.brake(&ticket, &events, &mut medians)? {
                continue;
            }
            self.start(id);
            launched.push(id);
            in_flight.insert(id, ticket);
        }
        Ok(launched)
    }

    /// Stop the ticket when its spend is past [`SPEND_FACTOR`] times the
    /// median of merged tickets, in tokens or in wall clock, by appending
    /// [`SPEND_STOPPED`]. Once a role unparks a ticket the brake stopped,
    /// it does not stop that ticket again.
    fn brake(
        &self,
        ticket: &Ticket,
        events: &[EventRow],
        medians: &mut Option<Option<Spend>>,
    ) -> Result<bool, StoreError> {
        if events.iter().any(|event| event.name == SPEND_STOPPED) {
            return Ok(false);
        }
        if medians.is_none() {
            *medians = Some(median(&self.store.merged_spends()?));
        }
        let Some(Some(median)) = *medians else {
            return Ok(false);
        };
        let spend = self.store.spend(ticket.id)?;
        let over = |spent: i64, median: i64| median > 0 && spent > SPEND_FACTOR * median;
        if !over(spend.tokens, median.tokens) && !over(spend.wall_ms, median.wall_ms) {
            return Ok(false);
        }
        let payload = json!({
            "tokens": spend.tokens,
            "wall_ms": spend.wall_ms,
            "median_tokens": median.tokens,
            "median_wall_ms": median.wall_ms,
        });
        self.store
            .append_event(ticket.id, SPEND_STOPPED, &payload)?;
        Ok(true)
    }

    fn start(&mut self, id: TicketId) {
        self.shared.lock().running.insert(id);
        let (lanes, shared, clock) = (self.lanes.clone(), self.shared.clone(), self.clock.clone());
        let wait = Duration::from_secs(self.config.service.wait_secs);
        self.passes.push(std::thread::spawn(move || {
            let result = lanes.pass(id, &shared);
            if let Err(error) = &result {
                eprintln!("yardd: pass over {id}: {error}");
            }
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
            let now = clock.now();
            let mut state = shared.lock();
            state.running.remove(&id);
            match again {
                Some(after) => state.not_before.insert(id, now.plus(after)),
                None => state.not_before.remove(&id),
            };
        }));
    }

    /// Write a backup when none was made in this run of the service or the
    /// last is `backup_secs` old, then delete the oldest beyond
    /// `backup_keep`.
    fn backup(&mut self, now: Timestamp) -> Result<(), DispatchError> {
        let service = &self.config.service;
        let every = Duration::from_secs(service.backup_secs);
        if self.last_backup.is_some_and(|last| now < last.plus(every)) {
            return Ok(());
        }
        let dir = &service.backup_dir;
        let error = |source| DispatchError::Backup {
            path: dir.clone(),
            source,
        };
        std::fs::create_dir_all(dir).map_err(error)?;
        self.store
            .backup_into(&dir.join(format!("yard-{}.db", now.0)))?;
        self.last_backup = Some(now);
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
            .collect();
        kept.sort();
        let extra = kept.len().saturating_sub(service.backup_keep);
        for (_, path) in kept.into_iter().take(extra) {
            std::fs::remove_file(&path).map_err(error)?;
        }
        Ok(())
    }
}

/// A sweep keeps its repo to itself: it does not start beside another lane
/// in its repo, and nothing starts in a repo where a sweep is in flight.
/// Tickets carry no paths yet, so the repo stands for the sweep's paths.
fn sweep_conflict<'a>(ticket: &Ticket, in_flight: impl Iterator<Item = &'a Ticket>) -> bool {
    in_flight
        .filter(|other| other.repo == ticket.repo)
        .any(|other| ticket.kind == TicketKind::Sweep || other.kind == TicketKind::Sweep)
}

/// The median spend of merged tickets, measure by measure; `None` with
/// fewer than [`MIN_MERGED`].
fn median(spends: &[Spend]) -> Option<Spend> {
    if spends.len() < MIN_MERGED {
        return None;
    }
    let middle = |measure: fn(&Spend) -> i64| {
        let mut values: Vec<i64> = spends.iter().map(measure).collect();
        values.sort_unstable();
        values[values.len() / 2]
    };
    Some(Spend {
        tokens: middle(|spend| spend.tokens),
        wall_ms: middle(|spend| spend.wall_ms),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spend(tokens: i64, wall_ms: i64) -> Spend {
        Spend { tokens, wall_ms }
    }

    #[test]
    fn the_median_needs_three_merged_tickets() {
        assert_eq!(median(&[spend(1, 1), spend(2, 2)]), None);
        let spends = [spend(30, 1), spend(10, 9), spend(20, 5), spend(99, 2)];
        assert_eq!(median(&spends), Some(spend(30, 5)));
    }
}
