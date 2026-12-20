//! The last read of System and of Tickets that landed, by origin, kept for this run: the screen
//! opened again draws it at once while its own read is under way, and that read replaces it in
//! place (app.md, "The last good read"). A failed read leaves it as it was.

use std::collections::HashMap;

use crate::client::system::System;
use crate::client::tickets::Ticket;

#[derive(Default)]
pub(super) struct Last {
    /// System's page by origin, with when its read was asked for.
    system: HashMap<String, (i64, Box<System>)>,
    tickets: HashMap<String, Vec<Ticket>>,
}

impl Last {
    /// System's last page read from `origin`, and when it was asked for.
    pub(super) fn system(&self, origin: &str) -> Option<(i64, Box<System>)> {
        self.system.get(origin).map(|(at, sys)| (*at, sys.clone()))
    }

    pub(super) fn keep_system(&mut self, origin: &str, at: i64, sys: &System) {
        self.system
            .insert(origin.to_owned(), (at, Box::new(sys.clone())));
    }

    /// The last ticket list read from `origin`.
    pub(super) fn tickets(&self, origin: &str) -> Option<Vec<Ticket>> {
        self.tickets.get(origin).cloned()
    }

    pub(super) fn keep_tickets(&mut self, origin: &str, list: &[Ticket]) {
        self.tickets.insert(origin.to_owned(), list.to_vec());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_of_one_origin_does_not_replace_another_origins() {
        let mut last = Last::default();
        last.keep_tickets("a", &[]);
        last.keep_tickets("b", &[]);
        assert!(last.tickets("a").is_some() && last.tickets("b").is_some());
        assert!(last.tickets("c").is_none());
        assert!(last.system("a").is_none());
    }
}
