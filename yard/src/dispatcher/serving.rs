//! `host:<name>:serves_none` (D-820-1): a connected host with free lanes
//! that serves none of the repos with ready tickets.

use super::*;
use crate::store::{SERVES_NONE_AFTER_MS, serves_none_condition};

impl Dispatcher {
    /// Keep `host:<name>:serves_none` for each worker's host: open, with its
    /// one alert, once the host is connected with free lanes and has served
    /// none of the repos with ready tickets for [`SERVES_NONE_AFTER_MS`];
    /// closed, with nothing posted, as soon as it serves one, has no free
    /// lane or is not connected. A repo counts when it has a ready ticket,
    /// whatever host it is marked for.
    pub(super) fn read_serving(&mut self) {
        let ready = match self.store.ready_ordered() {
            Ok(ready) => ready,
            Err(error) => {
                eprintln!("yardd: reading ready tickets for serves_none: {error}");
                return;
            }
        };
        let now = self.clock.now();
        let hosts: Vec<String> = self.config.hosts.keys().cloned().collect();
        for host in hosts {
            let name = serves_none_condition(&host);
            let kept = match self.serves_none(&host, &ready) {
                Ok(Some(detail)) => {
                    // Kept in the store: a restart does not restart the wait.
                    self.store.serves_none_since(&host, now).and_then(|since| {
                        match now.0 - since.0 >= SERVES_NONE_AFTER_MS {
                            true => self.store.serves_none_open(&host, &detail).map(|_| ()),
                            false => Ok(()),
                        }
                    })
                }
                Ok(None) => self
                    .store
                    .serves_none_clear(&host)
                    .and_then(|()| self.store.condition_close(&name).map(|_| ())),
                Err(error) => Err(error),
            };
            if let Err(error) = kept {
                eprintln!("yardd: the {name} condition: {error}");
            }
        }
    }

    /// What `host` serves none of, as the condition names it ("Serves none
    /// of a (no clone), b (only_marked)", or "(owner_account)" for an
    /// `outside` ticket on a host that runs as the owner's account), or `None` when it is not a
    /// connected worker's host with its capacity heard and a free lane, or
    /// serves a repo with a ready ticket, or no repo has one.
    fn serves_none(
        &self,
        host: &str,
        ready: &[(Ticket, crate::store::Effective)],
    ) -> Result<Option<String>, StoreError> {
        if !self.config.remote(host) || self.shared.lock().awaiting.contains(host) {
            return Ok(None);
        }
        let Some(capacity) = self
            .shared
            .workers
            .get(host)
            .and_then(|connection| connection.capacity())
        else {
            return Ok(None);
        };
        let lanes = caps(&self.store, &self.config, &self.shared, host)?.lanes;
        let taking = host_lanes(&self.store, &self.config, &self.shared, host)?.taking;
        if lanes as usize <= taking.len() {
            return Ok(None);
        }
        let mut missed: BTreeMap<&str, &str> = BTreeMap::new();
        for (ticket, _) in ready {
            if !capacity.repos.contains(&ticket.repo) {
                missed.insert(&ticket.repo, "no clone");
            } else if ticket.host_mark.as_deref().is_some_and(|mark| mark != host) {
                // A clone of its repo: the host serves it, whoever the
                // ticket is marked for.
                return Ok(None);
            } else if mark_bars(&self.config, &self.shared, ticket, host, false).is_some() {
                // Barred by `only_marked`, or an `outside` ticket on a host
                // that runs as the owner's account (D-1253-1).
                let owner = owner_account(&self.config, &self.shared, host);
                let why = match ticket.outside && owner {
                    true => "owner_account",
                    false => "only_marked",
                };
                missed.insert(&ticket.repo, why);
            } else {
                return Ok(None);
            }
        }
        if missed.is_empty() {
            return Ok(None);
        }
        let repos: Vec<String> = missed
            .iter()
            .map(|(repo, why)| format!("{repo} ({why})"))
            .collect();
        Ok(Some(format!("Serves none of {}", repos.join(", "))))
    }
}
