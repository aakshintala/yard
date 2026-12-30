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

/// Write serial and the accepted seen post (or an explicit unread mark).
type RecentWrite = (u64, Option<(u64, bool)>);

#[derive(Default)]
pub(super) struct Last {
    /// System's page by origin, with when its read was asked for.
    system: HashMap<String, (i64, u64, Box<System>)>,
    system_started: u64,
    /// System's rounds report by origin, with when its read was asked for and whether a newer
    /// read of it failed.
    rounds: HashMap<String, (i64, bool, Box<Rounds>)>,
    tickets: HashMap<String, Vec<Ticket>>,
    recent: HashMap<String, crate::client::recent::Recent>,
    /// Recent's local read and unread writes, ordered against in-flight reads.
    recent_writes: HashMap<(String, u64), RecentWrite>,
    recent_unread: HashMap<(String, u64), u64>,
    recent_serial: u64,
    recent_inbox_serial: u64,
    recent_inbox_started: u64,
    recent_inbox_generation: u64,
    recent_inbox_landed: u64,
    /// The `owner/name` of each repository a ticket was read of, by origin.
    repos: HashMap<String, BTreeSet<String>>,
}

impl Last {
    /// System's last page read from `origin`, and when it was asked for.
    pub(super) fn system(&self, origin: &str) -> Option<(i64, Box<System>)> {
        self.system
            .get(origin)
            .map(|(at, _, sys)| (*at, sys.clone()))
    }

    /// Borrow the shared read without copying its figures during panel frames.
    pub(super) fn system_view(&self, origin: &str) -> Option<(i64, &System)> {
        self.system
            .get(origin)
            .map(|(at, _, sys)| (*at, sys.as_ref()))
    }

    /// The order of the successful read kept for this origin.
    pub(super) fn system_serial(&self, origin: &str) -> Option<u64> {
        self.system.get(origin).map(|(_, serial, _)| *serial)
    }

    /// Order reads even when two requests start in the same clock millisecond.
    pub(super) fn start_system(&mut self) -> u64 {
        self.system_started += 1;
        self.system_started
    }

    pub(super) fn keep_system(&mut self, origin: &str, at: i64, serial: u64, sys: &System) {
        if self
            .system
            .get(origin)
            .is_some_and(|(_, newer, _)| *newer > serial)
        {
            return;
        }
        self.system
            .insert(origin.to_owned(), (at, serial, Box::new(sys.clone())));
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

    pub(super) fn recent_serial(&self) -> u64 {
        self.recent_serial
    }

    pub(super) fn recent_inbox_serial(&self) -> u64 {
        self.recent_inbox_serial
    }

    pub(super) fn start_recent_inbox(&mut self) {
        self.recent_inbox_started = self.recent_serial;
        self.recent_inbox_generation += 1;
    }

    pub(super) fn finish_recent_inbox(&mut self) {
        self.recent_inbox_serial = self.recent_inbox_started;
        self.recent_inbox_landed = self.recent_inbox_generation;
    }

    pub(super) fn recent_inbox_landed(&self) -> u64 {
        self.recent_inbox_landed
    }

    pub(super) fn recent_write(&mut self, origin: &str, id: u64, mut post: Option<(u64, bool)>) {
        let key = (origin.to_owned(), id);
        // Two open copies can finish seen writes out of order. Keep the greatest post the
        // server accepted since the last explicit unread mark.
        if let (Some((current, _)), Some((_, Some((previous, _))))) =
            (&mut post, self.recent_writes.get(&key))
        {
            *current = (*current).max(*previous);
        }
        self.recent_serial += 1;
        if post.is_none() {
            self.recent_unread.insert(key.clone(), self.recent_serial);
        }
        self.recent_writes.insert(key, (self.recent_serial, post));
    }

    pub(super) fn recent_unread_version(&self, origin: &str, id: u64) -> u64 {
        self.recent_unread
            .get(&(origin.to_owned(), id))
            .copied()
            .unwrap_or(0)
    }

    #[cfg(test)]
    pub(super) fn recent_written(&self, origin: &str, id: u64) -> u64 {
        self.recent_writes
            .get(&(origin.to_owned(), id))
            .map_or(0, |v| v.0)
    }

    pub(super) fn recent_changes(
        &self,
        origin: &str,
        since: u64,
    ) -> Vec<(u64, Option<(u64, bool)>)> {
        self.recent_writes
            .iter()
            .filter_map(|((o, id), (serial, post))| {
                (o == origin && *serial > since).then_some((*id, *post))
            })
            .collect()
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
    fn older_system_answer_cannot_replace_a_newer_request_at_the_same_time() {
        let mut last = Last::default();
        let old: System = serde_json::from_str(crate::fixtures::system::SYSTEM).unwrap();
        let new: System = serde_json::from_str(crate::fixtures::system::PAUSED).unwrap();
        let first = last.start_system();
        let second = last.start_system();
        last.keep_system("a", 100, second, &new);
        last.keep_system("a", 100, first, &old);
        assert_eq!(*last.system("a").unwrap().1, new);
        assert!(last.system("b").is_none());
    }

    #[test]
    fn older_seen_answer_does_not_lower_the_known_post_or_cross_an_unread_mark() {
        let mut last = Last::default();
        last.recent_write("a", 11, Some((100, false)));
        let before = last.recent_serial();
        last.recent_write("a", 11, Some((90, false)));
        assert_eq!(
            last.recent_changes("a", before),
            vec![(11, Some((100, false)))]
        );
        assert!(last.recent_changes("b", 0).is_empty());
        last.recent_write("a", 11, None);
        let mark = last.recent_unread_version("a", 11);
        last.recent_write("a", 11, Some((91, true)));
        assert_eq!(last.recent_changes("a", mark), vec![(11, Some((91, true)))]);
    }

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
