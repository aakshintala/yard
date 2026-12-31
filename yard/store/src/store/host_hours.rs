//! How long a ticket needs a lane host (`docs/design/machines.md` section 4,
//! "At the limit"): what the repo's last closed tickets took of theirs.

use std::collections::BTreeSet;

use rusqlite::params;

use super::rounds::nearest_rank;
use super::{Reason, Store, StoreError};
use crate::values::constants::PLACED;
use crate::values::ids::TicketId;

/// How many of a repo's closed tickets are read.
const LAST: usize = 50;
/// The fewest that say anything.
const FEWEST: usize = 10;
/// The hours a ticket is taken to need with fewer.
const UNKNOWN_HOURS: f64 = 4.0;

/// A repo's last closed tickets that a host had, each with its close.
pub type LastClosed = Vec<(TicketId, i64)>;

impl Store {
    /// The hours of a host a new ticket is taken to need: the 90th percentile
    /// over `closed`, its repo's [`Store::last_closed`].
    pub fn host_hours(&self, closed: &LastClosed) -> Result<f64, StoreError> {
        let mut hosted = Vec::new();
        for (ticket, closed) in closed {
            hosted.push(self.hosted_ms(*ticket, *closed)?);
        }
        if hosted.len() < FEWEST {
            return Ok(UNKNOWN_HOURS);
        }
        hosted.sort_unstable();
        Ok(nearest_rank(&hosted, 90) as f64 / 3_600_000.0)
    }

    /// The repo's last closed tickets that a host had, each with its close.
    pub fn last_closed(&self, repo: &str) -> Result<LastClosed, StoreError> {
        // Newest first, read only as far as the last ticket needed.
        let mut statement = self.conn.prepare_cached(
            "SELECT events.ticket_id, events.at FROM events INDEXED BY events_close
             CROSS JOIN tickets ON tickets.id = events.ticket_id
             WHERE events.name IN ('after_merge.done', 'close.requested')
               AND tickets.repo = ?1 AND tickets.state = 'closed'
               AND EXISTS (SELECT 1 FROM events placed
                   WHERE placed.ticket_id = events.ticket_id AND placed.name = ?2)
             ORDER BY events.at DESC",
        )?;
        let mut rows = statement.query(params![repo, PLACED])?;
        let (mut seen, mut last) = (BTreeSet::new(), Vec::new());
        while last.len() < LAST
            && let Some(row) = rows.next()?
        {
            let ticket = TicketId(row.get(0)?);
            if seen.insert(ticket) {
                last.push((ticket, row.get(1)?));
            }
        }
        Ok(last)
    }

    /// From `ticket`'s first placement to its close, less the time it needed
    /// no host: waits for checks, parks (a question to a person is one) and
    /// jobs on other hosts, such as a review.
    fn hosted_ms(&self, ticket: TicketId, closed: i64) -> Result<i64, StoreError> {
        let placed: i64 = self.conn.query_row(
            "SELECT MIN(at) FROM events WHERE ticket_id = ?1 AND name = ?2",
            params![ticket.0, PLACED],
            |row| row.get(0),
        )?;
        let mut away: Vec<(i64, i64)> = self
            .park_stretches(ticket)?
            .iter()
            .map(|park| (park.start, park.end.unwrap_or(closed)))
            .collect();
        let checks = [Reason::Ci.name(), Reason::CiQueued.name()];
        for wait in self.wait_rows(ticket)? {
            if checks.contains(&wait.reason.as_str()) {
                let ended = wait.ended_at.map_or(closed, |at| at.0);
                away.push((wait.started_at.0, ended));
            }
        }
        if let Some(host) = self.placed_on(ticket)? {
            let mut jobs = self.conn.prepare_cached(
                "SELECT jobs.started_at, jobs.ended_at FROM jobs
                 JOIN runs ON runs.id = jobs.run_id
                 WHERE runs.ticket_id = ?1 AND jobs.host <> ?2 AND jobs.ended_at IS NOT NULL",
            )?;
            for job in jobs.query_map(params![ticket.0, host], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })? {
                away.push(job?);
            }
        }
        away.sort_unstable();
        // The stretches may overlap: each moment is taken off once.
        let (mut hosted, mut from) = (0, placed);
        for (start, end) in away {
            hosted += (start.min(closed) - from).max(0);
            from = from.max(end);
        }
        Ok(hosted + (closed - from).max(0))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crate::store::testing;
    use crate::store::{Reason, Store, Waiting};
    use crate::values::clock::fake::FakeClock;

    const HOUR: Duration = Duration::from_secs(3600);

    /// A ticket closed `hours` after it was placed. It needed no host for
    /// four of them: two waiting for checks and three parked, one of them
    /// both.
    fn closed_after(store: &Store, clock: &FakeClock, hours: u32) {
        let ticket = testing::ticket(store, "Paint a widget", &[]);
        let event = |name: &str, payload| {
            store.append_event(ticket.id, name, &payload).unwrap();
        };
        event(
            crate::values::constants::PLACED,
            serde_json::json!({"host": "box"}),
        );
        clock.advance(HOUR);
        store
            .wait_set(ticket.id, &Waiting::new(Reason::Ci))
            .unwrap();
        clock.advance(HOUR);
        event("parked", serde_json::json!({"reason": "question"}));
        clock.advance(HOUR);
        store
            .wait_set(ticket.id, &Waiting::new(Reason::Tick))
            .unwrap();
        clock.advance(HOUR * 2);
        event("unparked", serde_json::json!({}));
        clock.advance(HOUR * (hours - 5));
        event("after_merge.done", serde_json::json!({}));
        testing::execute(
            store,
            "UPDATE tickets SET state = 'closed' WHERE id = ?1",
            [ticket.id.0],
        );
    }

    /// Too few hours would start a ticket the month's money cannot finish;
    /// too many would leave a machine that is paid for unused.
    #[test]
    fn a_new_ticket_needs_what_nine_in_ten_took_of_a_host() {
        let (store, clock) = testing::store();
        store.start_yardd_run_of("test").unwrap();
        store.yardd_ticked().unwrap();
        let repo = testing::ticket(&store, "Open", &[]).repo;
        for hours in 5..14 {
            closed_after(&store, &clock, hours);
        }
        let hours = || store.host_hours(&store.last_closed(&repo).unwrap());
        assert_eq!(hours().unwrap(), 4.0);
        closed_after(&store, &clock, 30);
        // Of 1, 2, … 9 and 26 hours, the ninth.
        assert_eq!(hours().unwrap(), 9.0);
    }
}
