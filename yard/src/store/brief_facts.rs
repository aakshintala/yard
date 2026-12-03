//! What an activation's brief reads from the store beyond posts, lessons
//! and commitments (`docs/design/roles.md`, sections 3 and 6): earlier
//! activations, tickets joined by a blocker edge, decision times and the
//! factory's state.

use std::collections::BTreeMap;

use super::{Store, StoreError};
use crate::types::{TicketId, Timestamp};

/// An ended activation on the same subject or ticket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EarlierActivation {
    pub id: i64,
    pub subject: String,
    pub end_reason: String,
    pub ended_at: Timestamp,
    pub final_text: String,
}

impl Store {
    /// The ended activations of `role` on `subject` (`<kind>:<id>`) or, for
    /// a `park` or `due` subject, on `ticket`, newest first; with no
    /// subject, the role's newest. None until the `activations` table
    /// exists (ticket R5).
    pub fn earlier_activations(
        &self,
        _role: &str,
        _subject: Option<&str>,
        _ticket: Option<TicketId>,
    ) -> Result<Vec<EarlierActivation>, StoreError> {
        Ok(Vec::new())
    }

    /// The ticket of the event `seq`, if there is one.
    pub fn event_ticket(&self, seq: i64) -> Result<Option<i64>, StoreError> {
        use rusqlite::OptionalExtension;
        Ok(self
            .conn
            .query_row(
                "SELECT ticket_id FROM events WHERE seq = ?1",
                [seq],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The tickets joined to `ticket` by a blocker edge in either
    /// direction, by id.
    pub fn joined_tickets(&self, ticket: TicketId) -> Result<Vec<TicketId>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT blocked_by FROM deps WHERE ticket_id = ?1
             UNION SELECT ticket_id FROM deps WHERE blocked_by = ?1 ORDER BY 1",
        )?;
        let rows = statement.query_map([ticket.0], |row| Ok(TicketId(row.get(0)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// When each of `ticket`'s decisions was recorded, by number.
    pub fn decision_times(&self, ticket: TicketId) -> Result<BTreeMap<i64, Timestamp>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT n, at FROM decisions WHERE ticket_id = ?1")?;
        let rows =
            statement.query_map([ticket.0], |row| Ok((row.get(0)?, Timestamp(row.get(1)?))))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// What a running ticket is doing and where: the kind of its unfinished
    /// job, else whether a pass is between jobs; and the host of its latest
    /// run, else the host in its claim holder's name.
    fn current_step(&self, ticket: TicketId, holder: &str) -> Result<(String, String), StoreError> {
        use rusqlite::OptionalExtension;
        let job: Option<String> = self
            .conn
            .query_row(
                "SELECT jobs.kind FROM jobs JOIN runs ON runs.id = jobs.run_id
                 WHERE runs.ticket_id = ?1 AND jobs.state IS NULL ORDER BY jobs.id DESC LIMIT 1",
                [ticket.0],
                |row| row.get(0),
            )
            .optional()?;
        let run: Option<(String, Option<i64>)> = self
            .conn
            .query_row(
                "SELECT host, ended_at FROM runs WHERE ticket_id = ?1 ORDER BY id DESC LIMIT 1",
                [ticket.0],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let step = match (&job, &run) {
            (Some(kind), _) => format!("{kind} job"),
            (None, Some((_, None))) => "between jobs".to_string(),
            _ => "waiting for its next pass".to_string(),
        };
        let host = run
            .map(|(host, _)| host)
            .unwrap_or_else(|| holder.strip_prefix("run@").unwrap_or(holder).to_string());
        Ok((step, host))
    }

    /// The factory now, one line each, in the order of section 3, part 8:
    /// tickets running, parked tickets, each repo's main, each host's caps
    /// and lanes in use, and the blocker edges on `ticket`.
    pub fn factory_lines(&self, ticket: Option<TicketId>) -> Result<Vec<String>, StoreError> {
        let now = self.now().0;
        let mut lines = Vec::new();
        let mut claims = self.conn.prepare(
            "SELECT ticket_id, holder FROM claims WHERE expires_at > ?1 ORDER BY ticket_id",
        )?;
        let claims: Vec<(i64, String)> = claims
            .query_map([now], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        // A parked ticket keeps its claim and takes no lane (contracts.md),
        // so only a claim that takes one is running or in use.
        let mut taking = Vec::new();
        for (id, holder) in &claims {
            if crate::dispatcher::takes_lane(self, TicketId(*id))? {
                taking.push((*id, holder.clone()));
            }
        }
        for (id, holder) in &taking {
            let (step, host) = self.current_step(TicketId(*id), holder)?;
            lines.push(format!(
                "running t-{id}: {step} on {host}, held by {holder}"
            ));
        }
        let mut open = self
            .conn
            .prepare("SELECT id FROM tickets WHERE state = 'open' ORDER BY id")?;
        let open: Vec<i64> = open
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for id in open {
            let events = self.events(TicketId(id))?;
            if crate::dispatcher::stopped(&events).is_none() {
                continue;
            }
            let Some(stop) = events
                .iter()
                .rev()
                .find(|event| crate::dispatcher::STOPS.contains(&event.name.as_str()))
            else {
                continue;
            };
            let reason = stop
                .payload
                .get("reason")
                .and_then(|reason| reason.as_str())
                .unwrap_or(&stop.name);
            let minutes = (now - stop.at.0).max(0) / 60_000;
            let taker = stop
                .payload
                .get("for")
                .and_then(|taker| taker.as_str())
                .map(|taker| format!(", taker {taker}"))
                .unwrap_or_default();
            lines.push(format!("parked t-{id}: {reason}{taker}, {minutes} min"));
        }
        let mut mains = self.conn.prepare(
            "SELECT repo, state FROM main_states m
             WHERE seq = (SELECT max(seq) FROM main_states WHERE repo = m.repo) ORDER BY repo",
        )?;
        for row in mains.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })? {
            let (repo, state) = row?;
            lines.push(format!("main {repo}: {state}"));
        }
        let mut hosts = self
            .conn
            .prepare("SELECT host, lane_cap, build_cap FROM slots ORDER BY host")?;
        let hosts: Vec<(String, i64, i64)> = hosts
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?;
        for (host, lanes, builds) in hosts {
            let used = taking
                .iter()
                .filter(|(_, holder)| *holder == format!("run@{host}"))
                .count();
            let building = self
                .unfinished_jobs_on(&host)?
                .iter()
                .filter(|job| crate::service::gate::takes_a_slot(job.kind))
                .count();
            lines.push(format!(
                "host {host}: lane cap {lanes}, build cap {builds}, {used} lanes in use, {building} builds in use"
            ));
        }
        if let Some(ticket) = ticket {
            let mut statement = self.conn.prepare(
                "SELECT ticket_id, blocked_by FROM deps
                 WHERE ticket_id = ?1 OR blocked_by = ?1 ORDER BY ticket_id, blocked_by",
            )?;
            for row in statement.query_map([ticket.0], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
            })? {
                let (blocked, by) = row?;
                lines.push(format!("t-{blocked} is blocked by t-{by}"));
            }
        }
        Ok(lines)
    }
}
