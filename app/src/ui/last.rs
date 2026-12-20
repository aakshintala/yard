//! The last read of System and of Tickets that landed, by origin, kept for this run: the screen
//! opened again draws it at once while its own read is under way, and that read replaces it in
//! place (app.md, "The last good read"). A failed read leaves it as it was.

use crate::client::system::System;
use crate::client::tickets::Ticket;

#[derive(Default)]
pub(super) struct Last {
    /// System's page, with when its read was asked for.
    system: Option<(String, i64, Box<System>)>,
    tickets: Option<(String, Vec<Ticket>)>,
}

impl Last {
    /// System's last page read from `origin`, and when it was asked for.
    pub(super) fn system(&self, origin: &str) -> Option<(i64, Box<System>)> {
        let (from, at, sys) = self.system.as_ref()?;
        (from == origin).then(|| (*at, sys.clone()))
    }

    pub(super) fn keep_system(&mut self, origin: &str, at: i64, sys: &System) {
        self.system = Some((origin.to_owned(), at, Box::new(sys.clone())));
    }

    /// The last ticket list read from `origin`.
    pub(super) fn tickets(&self, origin: &str) -> Option<Vec<Ticket>> {
        let (from, list) = self.tickets.as_ref()?;
        (from == origin).then(|| list.clone())
    }

    pub(super) fn keep_tickets(&mut self, origin: &str, list: &[Ticket]) {
        self.tickets = Some((origin.to_owned(), list.to_vec()));
    }
}
