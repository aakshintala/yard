//! What an activation's brief reads from the store beyond posts, lessons
//! and commitments (`docs/design/roles.md`, sections 3 and 6): earlier
//! activations, tickets joined by a blocker edge, decision times and the
//! factory's state.
//!
//! Holds: The facts the brief's parts are read from.
//!
//! Edit it for: A fact a brief part needs (`docs/design/roles.md`, sections 3
//! and 6).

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
    /// For the newest, when it was a resume that failed: the activation it
    /// resumed and that one's final text, which the failed resume's own
    /// does not stand for.
    pub resumed_text: Option<(i64, String)>,
}

impl Store {
    /// The ended activations of `role` on `subject` (`<kind>:<id>`) or, when
    /// `ticket` is given, on `ticket` whatever their subject (the session
    /// `Store::session_before` follows), newest first; a topic and its root
    /// post being one subject, as `Store::session_before` has it; with no subject, the
    /// role's newest. The newest carries its final text, read
    /// from its log (the brief shows only that one's); the others, and one
    /// whose log cannot be read, carry none.
    pub fn earlier_activations(
        &self,
        role: &str,
        subject: Option<&str>,
        ticket: Option<TicketId>,
    ) -> Result<Vec<EarlierActivation>, StoreError> {
        let (kind, id) = match subject {
            Some(subject) => match subject.split_once(':') {
                Some((kind, id)) => (Some(kind), Some(id)),
                None => (Some(subject), None),
            },
            None => (None, None),
        };
        let by_ticket = kind.is_some() && ticket.is_some();
        let mut statement = self.conn.prepare(
            "SELECT id, subject_kind, subject_id, end_reason, ended_at, log, resumed, resumes
             FROM activations
             WHERE role = ?1 AND state = 'ended'
               AND (?2 IS NULL
                    OR (subject_id IS ?3
                        AND (subject_kind = ?2
                             OR (subject_kind IN ('post', 'topic')
                                 AND ?2 IN ('post', 'topic'))))
                    OR (?4 AND ticket = ?5))
             ORDER BY ended_at DESC, id DESC",
        )?;
        let rows = statement.query_map(
            rusqlite::params![role, kind, id, by_ticket, ticket.map(|ticket| ticket.0)],
            |row| {
                let kind: String = row.get(1)?;
                let id: Option<String> = row.get(2)?;
                let end_reason: String = row.get(3)?;
                let resumed: bool = row.get(6)?;
                let resumes: Option<i64> = row.get(7)?;
                Ok((
                    EarlierActivation {
                        id: row.get(0)?,
                        subject: match id {
                            Some(id) => format!("{kind}:{id}"),
                            None => kind,
                        },
                        ended_at: Timestamp(row.get(4)?),
                        final_text: String::new(),
                        resumed_text: None,
                        end_reason: end_reason.clone(),
                    },
                    row.get::<_, Option<String>>(5)?,
                    resumes.filter(|_| resumed && end_reason == "failed"),
                ))
            },
        )?;
        let mut earlier: Vec<EarlierActivation> = Vec::new();
        let mut logs: Vec<(i64, Option<String>)> = Vec::new();
        let mut failed_resume = None;
        for row in rows {
            let (mut activation, log, resumes) = row?;
            if earlier.is_empty() {
                failed_resume = resumes;
                if let Some(log) = &log {
                    activation.final_text = std::fs::read_to_string(log).unwrap_or_default();
                }
            }
            logs.push((activation.id, log));
            earlier.push(activation);
        }
        // A resume that failed leaves nothing of the session's work in its
        // own text: the final text of the activation it resumed stands in.
        if let (Some(from), Some(first)) = (failed_resume, earlier.first_mut()) {
            let log = logs
                .iter()
                .find(|(id, _)| *id == from)
                .and_then(|(_, log)| log.as_ref());
            if let Some(log) = log {
                first.resumed_text = Some((from, std::fs::read_to_string(log).unwrap_or_default()));
            }
        }
        Ok(earlier)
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

    /// When each of `ticket`'s decisions was recorded, by number, with its
    /// row id: the order of writing across every ticket.
    pub fn decision_times(
        &self,
        ticket: TicketId,
    ) -> Result<BTreeMap<i64, (Timestamp, i64)>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT n, at, id FROM decisions WHERE ticket_id = ?1")?;
        let rows = statement.query_map([ticket.0], |row| {
            Ok((row.get(0)?, (Timestamp(row.get(1)?), row.get(2)?)))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The step the position fold places `ticket` at, with the kind of its
    /// unfinished job if it has one.
    pub fn step_words(&self, ticket: TicketId) -> Result<String, StoreError> {
        use crate::conductor::{Facts, Position, Shape, Step, place};
        use rusqlite::OptionalExtension;
        // An unreadable event is logged, counted and skipped, as a park
        // after failed passes does: the line is a summary, not the
        // conductor's decision.
        let events = crate::conductor::event_read::lenient(&self.events(ticket)?);
        let shape = Shape::from(&self.ticket(ticket)?);
        let step = match place(shape, &Facts::fold(&events), None).position {
            Position::Run(step) | Position::Wait { step, .. } => step,
            Position::Park(report) => report.step,
            Position::Finished => Step::AfterMerge,
        };
        let job: Option<String> = self
            .conn
            .query_row(
                "SELECT jobs.kind FROM jobs JOIN runs ON runs.id = jobs.run_id
                 WHERE runs.ticket_id = ?1 AND jobs.state IS NULL ORDER BY jobs.id DESC LIMIT 1",
                [ticket.0],
                |row| row.get(0),
            )
            .optional()?;
        let step = match job {
            Some(job) => format!("step {step}, {job} job running"),
            None => format!("step {step}"),
        };
        Ok(step)
    }

    /// What a running ticket is doing and where: its step as the position
    /// fold places it, with the kind of its unfinished job if it has one;
    /// and the host in its claim holder's name, else the host of its latest
    /// run.
    fn current_step(&self, ticket: TicketId, holder: &str) -> Result<(String, String), StoreError> {
        use rusqlite::OptionalExtension;
        let step = self.step_words(ticket)?;
        // The claim holder is where the ticket is now: a run row of an
        // earlier host is stale until the new run's row is created.
        let host = match holder.strip_prefix("run@") {
            Some(host) => host.to_string(),
            None => self
                .conn
                .query_row(
                    "SELECT host FROM runs WHERE ticket_id = ?1 ORDER BY id DESC LIMIT 1",
                    [ticket.0],
                    |row| row.get(0),
                )
                .optional()?
                .unwrap_or_else(|| holder.to_string()),
        };
        Ok((step, host))
    }

    /// The factory now, one line each, in the order of section 3, part 8:
    /// tickets running with step and host, parked tickets with reason and
    /// age, open wait conditions, each repo's main, each host's lanes and builds in use of its
    /// caps, and the blocker edges on `ticket`. A parked ticket names its
    /// taker, the addressee of its open park topic, so a moved park names
    /// the new one. Each open wait condition (parks P2) is a line with its
    /// role, tickets waiting and age; a red main names its failed checks.
    pub fn factory_lines(&self, ticket: Option<TicketId>) -> Result<Vec<String>, StoreError> {
        // One read snapshot, so a park, its taker and its stop event agree
        // while another connection parks, releases or moves a ticket. A
        // caller already in a transaction has its own snapshot.
        let snapshot = match self.conn.is_autocommit() {
            true => Some(rusqlite::Transaction::new_unchecked(
                &self.conn,
                rusqlite::TransactionBehavior::Deferred,
            )?),
            false => None,
        };
        let lines = self.factory_lines_in_snapshot(ticket)?;
        drop(snapshot);
        Ok(lines)
    }

    fn factory_lines_in_snapshot(
        &self,
        ticket: Option<TicketId>,
    ) -> Result<Vec<String>, StoreError> {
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
        let takers: BTreeMap<i64, String> = self
            .parks()?
            .into_iter()
            .map(|park| (park.ticket.0, park.taker))
            .collect();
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
            let taker = match takers.get(&id) {
                Some(taker) => format!(" for {taker}"),
                None => String::new(),
            };
            lines.push(format!("parked t-{id}: {reason}{taker}, {minutes} min"));
        }
        let conditions = self.open_conditions()?;
        for open in &conditions {
            let minutes = (now - open.since.0).max(0) / 60_000;
            let mut line = format!(
                "wait {} for {}: {} tickets, {minutes} min",
                open.name,
                open.role,
                open.tickets.len()
            );
            if let Some(detail) = &open.detail {
                line += &format!("; {detail}");
            }
            lines.push(line);
        }
        let mut mains = self.conn.prepare(
            "SELECT repo, state FROM main_states m
             WHERE seq = (SELECT max(seq) FROM main_states WHERE repo = m.repo) ORDER BY repo",
        )?;
        for row in mains.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })? {
            let (repo, state) = row?;
            // A red main names its failed checks as its condition's alert
            // does, and so when no ticket waits on it and no condition is open.
            let failed = match state == "red" {
                true => self.main_failed(&repo)?,
                false => None,
            };
            match failed {
                Some(failed) => lines.push(format!("main {repo}: {state}; {failed}")),
                None => lines.push(format!("main {repo}: {state}")),
            }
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
                "host {host}: lanes {used} of {lanes}, builds {building} of {builds}"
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::ports::clock::SystemClock;
    use crate::store::testing::ticket;

    /// A copy of the database at `template`, opened, with another connection
    /// that parks t-1 (its stop event, then its park topic) at the
    /// `fire_at`-th progress callback of the store's next statements.
    fn store_parked_at(
        template: &std::path::Path,
        copy: &std::path::Path,
        fire_at: usize,
    ) -> (Store, Arc<AtomicUsize>) {
        std::fs::copy(template, copy).unwrap();
        let mut store = Store::open(copy, Arc::new(SystemClock)).unwrap();
        let other = rusqlite::Connection::open(copy).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let _ = store.conn.progress_handler(
            1,
            Some(move || {
                if counter.fetch_add(1, Ordering::SeqCst) + 1 == fire_at {
                    other
                        .execute(
                            "INSERT INTO events (ticket_id, name, payload, at)
                             VALUES (1, 'parked', '{\"reason\":\"questions\"}', 0)",
                            [],
                        )
                        .unwrap();
                    other
                        .execute(
                            "INSERT INTO posts (at, sender, addressee, kind, ticket, body)
                             VALUES (0, 'yardd', 'surveyor', 'park', 1, '')",
                            [],
                        )
                        .unwrap();
                }
                false
            }),
        );
        (store, calls)
    }

    #[test]
    fn a_parked_line_always_names_its_taker_while_another_connection_parks() {
        let dir = crate::testing::temp_path("factory-snapshot");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let template = dir.join("template.db");
        drop({
            let store = Store::open(&template, Arc::new(SystemClock)).unwrap();
            ticket(&store, "parked meanwhile", &[]);
            store
        });
        let copy = dir.join("copy.db");
        // How many progress callbacks one call makes.
        let (store, calls) = store_parked_at(&template, &copy, usize::MAX);
        store.factory_lines(None).unwrap();
        let total = calls.load(Ordering::SeqCst);
        drop(store);
        assert!(total > 1);
        // The other connection parks the ticket at the k-th callback, for
        // every k the call reaches. A parked line must name its taker
        // whatever k is: the park, its taker and its stop event come from
        // one snapshot.
        for k in 1..=total {
            let (store, _) = store_parked_at(&template, &copy, k);
            for line in store.factory_lines(None).unwrap() {
                if line.starts_with("parked ") {
                    assert!(
                        line.contains(" for surveyor,"),
                        "no taker at call {k}: {line}"
                    );
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
