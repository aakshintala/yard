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
            let id = ask.ticket.id;
            if let Err(error) = self.answer(ask) {
                eprintln!("yardd: marking {id} for its host: {error}");
            }
        }
    }

    fn answer(&self, HostAsk { ticket, host }: HostAsk) -> Result<(), StoreError> {
        let why = match host {
            Ok(host) => match mark_refusal(&self.config, Some(&self.shared), &host, &ticket) {
                Some(why) => Some(why),
                None => self.mark_for(&ticket, &host).err().map(|e| e.to_string()),
            },
            Err(why) => Some(why),
        };
        // A mark that was set has already cleared what the ticket said.
        if why.is_some() && why != self.store.host_labels(ticket.id)?.why {
            self.store.set_host_label_why(ticket.id, why.as_deref())?;
        }
        Ok(())
    }

    /// The mark `yard ticket mark` would set: a ticket placed elsewhere moves.
    fn mark_for(&self, ticket: &Ticket, host: &str) -> Result<(), StoreError> {
        let placed =
            pinned(&self.store.events(ticket.id)?, &self.config).filter(|placed| placed != host);
        match placed {
            Some(from) => self
                .store
                .move_placement(ticket.id, &from, host, YARDD, false),
            None => self.store.set_host_mark(ticket.id, Some(host), YARDD),
        }?;
        Ok(())
    }
}
