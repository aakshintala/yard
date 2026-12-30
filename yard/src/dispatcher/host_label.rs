//! A `host:<name>` label marks its ticket for that host
//! (`docs/design/identities.md`, section 3), with the refusals of `yard
//! ticket mark`.
//!
//! Edit it for: when a label marks, and what the ticket says when it does not.

use super::{Dispatcher, mark_refusal, pinned};
use crate::store::{HostAsk, StoreError, Ticket, YARDD};

impl Dispatcher {
    /// Mark each open, unmarked ticket whose host label asks for it, or say on
    /// the ticket why not. One ticket's failure does not stop the rest.
    pub(super) fn mark_asked(&self) {
        let asks = match self
            .store
            .host_asks(|name| self.config.grants(name).is_some())
        {
            Ok(asks) => asks,
            Err(error) => {
                eprintln!("yardd: reading what tickets ask of hosts: {error}");
                return;
            }
        };
        for ask in asks {
            if self
                .config
                .repos
                .get(&ask.ticket.repo)
                .is_some_and(|repo| repo.access_only)
            {
                continue;
            }
            let id = ask.ticket.id;
            if let Err(error) = self.answer(ask) {
                eprintln!("yardd: marking {id} for its host: {error}");
            }
        }
    }

    /// Mark the ticket `ask` names, or say on it why not. The list `ask` came
    /// from may be stale by now, so the ticket is read again as it is written.
    pub(super) fn answer(&self, ask: HostAsk) -> Result<(), StoreError> {
        let id = ask.ticket.id;
        let role = |name: &str| self.config.grants(name).is_some();
        let answered = self
            .store
            .answer_host_ask(id, role, |HostAsk { ticket, host }| {
                let host = match host {
                    Ok(host) => host,
                    Err(why) => return Ok(Some(why)),
                };
                match mark_refusal(&self.config, Some(&self.shared), &host, &ticket) {
                    Some(why) => Ok(Some(why)),
                    None => self.mark_for(&ticket, &host).map(|()| None),
                }
            });
        // A mark the store refused is rolled back whole, and then said.
        if let Err(error) = answered {
            let why = error.to_string();
            self.store.answer_host_ask(id, role, |_| Ok(Some(why)))?;
        }
        Ok(())
    }

    /// The mark `yard ticket mark` would set: a ticket placed elsewhere moves.
    fn mark_for(&self, ticket: &Ticket, host: &str) -> Result<(), StoreError> {
        let placed = pinned(&self.store.lane_records(ticket.id)?, &self.config)
            .filter(|placed| placed != host);
        match placed {
            Some(from) => self
                .store
                .move_placement(ticket.id, &from, host, YARDD, false),
            None => self.store.set_host_mark(ticket.id, Some(host), YARDD),
        }?;
        Ok(())
    }
}
