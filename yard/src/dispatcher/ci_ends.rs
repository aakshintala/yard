//! The ends no pass sees, read on the PR refresh: the `ticket:<id>:ci_ended`
//! commitments on tickets yard is not waiting on, and the checks of tickets
//! whose rented host sleeps.

use crate::ports::github::reader::reading;
use std::sync::Arc;

use super::{Dispatcher, rented_need, waits};
use crate::store::machine_asks::UP;
use crate::store::{OpenWait, Reason, StoreError};
use crate::types::{PrNumber, TicketId};
use crate::values::github::PrSnapshot;

impl Dispatcher {
    /// Fire what has ended on a head no pass is judging.
    pub(super) fn end_unwaited_ci(&self) {
        let waits = match self.store.ci_waits() {
            Ok(waits) => waits,
            Err(error) => {
                eprintln!("yardd: reading the ci_ended commitments: {error}");
                return;
            }
        };
        if waits.is_empty() {
            return;
        }
        let config = Arc::new(self.config.clone());
        for ticket in waits {
            let read = |repo: &str, pr| self.read_pr(ticket, repo, pr);
            if let Err(error) =
                crate::conductor::end_unwaited_ci(&self.store, &config, ticket, read)
            {
                eprintln!("yardd: firing ci_ended on {ticket}: {error}");
            }
        }
    }

    fn read_pr(&self, ticket: TicketId, repo: &str, pr: PrNumber) -> Option<PrSnapshot> {
        let settings = self.config.repos.get(repo);
        if settings.is_some_and(|settings| settings.access_only) {
            return None;
        }
        let _reading = reading("dispatcher::ci_ends");
        self.lanes
            .ticket_pr_snapshot(repo, pr)
            .unwrap_or_else(|error| {
                eprintln!("yardd: reading the PR of {ticket}: {error}");
                None
            })
    }

    /// Ask a sleeping machine up for each ticket on it whose checks ended
    /// (machines.md section 3): no pass runs there to see it.
    pub(super) fn wake_for_ended_ci(&self) {
        let waits = match self.store.open_waits() {
            Ok(waits) => waits,
            Err(error) => {
                eprintln!("yardd: reading the waits of sleeping hosts: {error}");
                return;
            }
        };
        for open in waits {
            if let Err(error) = self.wake_if_ended(&open) {
                eprintln!("yardd: reading what {} waits on: {error}", open.ticket);
            }
        }
    }

    fn wake_if_ended(&self, open: &OpenWait) -> Result<(), StoreError> {
        let is = |reason: Reason| open.reason == reason.name();
        let github = is(Reason::Github);
        if !github && !is(Reason::Ci) && !is(Reason::CiQueued) {
            return Ok(());
        }
        let ticket = open.ticket;
        let asleep = || -> Result<Option<String>, StoreError> {
            let Some(host) = self.store.placed_on(ticket)? else {
                return Ok(None);
            };
            let machine = self.store.live_rented_machine(&host)?;
            Ok(machine
                .is_some_and(|machine| machine.wanted != UP)
                .then_some(host))
        };
        if asleep()?.is_none() {
            return Ok(());
        }
        let config = Arc::new(self.config.clone());
        let read = |repo: &str, pr| self.read_pr(ticket, repo, pr);
        if !crate::conductor::github_wait_over(&self.store, &config, ticket, github, read)? {
            return Ok(());
        }
        // The wait and the machine may have changed during the read.
        self.store.joined(|| {
            let same = self.store.open_wait(ticket)?.as_ref() == Some(open);
            if same && let Some(host) = asleep()? {
                let row = rented_need::waking(&host, waits::STARTING).holding(true);
                self.store.wait_set(ticket, &row)?;
            }
            Ok(())
        })
    }
}
