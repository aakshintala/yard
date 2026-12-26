//! The last read of System, of its rounds report and of Tickets that landed, by origin, kept for this run: the screen
//! opened again draws it at once while its own read is under way, and that read replaces it in
//! place (app.md, "The last good read"). A failed read leaves what was read as it was; the rounds
//! report also keeps that its newest read failed, so it is drawn "as of" its read at once.
//! It also holds the repositories of every ticket read, which the Tickets switch offers until
//! the app quits (t-1706).

use std::collections::{BTreeSet, HashMap};

use crate::client::rounds::Rounds;
use crate::client::system::System;
use crate::client::tickets::Ticket;

#[derive(Default)]
pub(super) struct Last {
    /// System's page by origin, with when its read was asked for.
    system: HashMap<String, (i64, Box<System>)>,
    /// System's rounds report by origin, with when its read was asked for and whether a newer
    /// read of it failed.
    rounds: HashMap<String, (i64, bool, Box<Rounds>)>,
    tickets: HashMap<String, Vec<Ticket>>,
    recent: HashMap<String, crate::client::recent::Recent>,
    /// The `owner/name` of each repository a ticket was read of, by origin.
    repos: HashMap<String, BTreeSet<String>>,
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

    /// System's last rounds report read from `origin`, when it was asked for, and whether a
    /// newer read of it failed.
    pub(super) fn rounds(&self, origin: &str) -> Option<(i64, bool, Box<Rounds>)> {
        self.rounds
            .get(origin)
            .map(|(at, failed, r)| (*at, *failed, r.clone()))
    }

    pub(super) fn keep_rounds(&mut self, origin: &str, at: i64, report: Rounds) {
        self.rounds
            .insert(origin.to_owned(), (at, false, Box::new(report)));
    }

    /// Whether the newest read of the report kept for `origin` failed. With none kept there is
    /// nothing to mark.
    pub(super) fn mark_rounds(&mut self, origin: &str, failed: bool) {
        if let Some(kept) = self.rounds.get_mut(origin) {
            kept.1 = failed;
        }
    }

    pub(super) fn recent(&self, origin: &str) -> Option<crate::client::recent::Recent> {
        self.recent.get(origin).cloned()
    }

    pub(super) fn keep_recent(&mut self, origin: &str, page: &crate::client::recent::Recent) {
        self.recent.insert(origin.to_owned(), page.clone());
    }

    /// The last ticket list read from `origin`.
    pub(super) fn tickets(&self, origin: &str) -> Option<Vec<Ticket>> {
        self.tickets.get(origin).cloned()
    }

    /// The repositories of the tickets read from `origin`, by `owner/name`.
    pub(super) fn repos(&self, origin: &str) -> Vec<String> {
        let seen = self.repos.get(origin).into_iter().flatten();
        seen.cloned().collect()
    }

    /// Adds the repositories of `list`, a read from `origin`; none is ever taken away.
    pub(super) fn see_repos(&mut self, origin: &str, list: &[Ticket]) {
        let seen = self.repos.entry(origin.to_owned()).or_default();
        for x in list {
            if !x.repo_full.is_empty() && !seen.contains(&x.repo_full) {
                seen.insert(x.repo_full.clone());
            }
        }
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
