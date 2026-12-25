//! What the status note's facts pack says went wrong: the running tickets
//! with their failed rounds, and the tickets that stopped or failed the same
//! way again (`docs/design/roles.md`, section 3).
//!
//! Edit it for: what a failed round is, and the reason the pack reads from a
//! failure's event.

use rusqlite::params;
use serde_json::Value;

use super::trim::{Kind, Line, Reason, Section, Why};
use super::{LINE_MAX, REPEATS, one_line};
use crate::conductor::{Event, Facts, Shape, log_failures};
use crate::service::console::{doing_of, step_of};
use crate::store::flakes::TICKET_REOPENED;
use crate::store::{EventRow, Store, StoreError, TicketState, last_record};
use crate::types::{TicketId, Timestamp};

const NO_REASON: &str = "no reason recorded";
/// How many of a repeat's newest stops or failures carry their reason.
const REPEAT_REASONS: i64 = 3;

/// The strings of `payload`'s list `field`, joined.
fn list(payload: &Value, field: &str) -> Option<String> {
    let items: Vec<&str> = payload
        .get(field)?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    (!items.is_empty()).then(|| items.join(", "))
}

fn string(payload: &Value, field: &str) -> Option<String> {
    let text = payload.get(field)?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// What the check's log, at the path the event holds, names as failed: the
/// compiler errors, format diffs, lints and scans of a failure with no test.
fn named_in_log(payload: &Value) -> Option<String> {
    let log = std::fs::read(string(payload, "log")?).ok()?;
    let names = log_failures(&String::from_utf8_lossy(&log));
    (!names.is_empty()).then(|| names.join(", "))
}

/// What a `*.failed` or park event holds of why, if anything.
fn event_reason(name: &str, payload: &Value) -> Option<String> {
    match name {
        "parked" => string(payload, "seen"),
        "check.failed" => list(payload, "tests")
            .or_else(|| list(payload, "running"))
            .or_else(|| named_in_log(payload)),
        "ci.tests_failed" => list(payload, "tests"),
        "wait_ci.failed" => list(payload, "new").or_else(|| list(payload, "checks")),
        "command.failed" => list(payload, "files"),
        // The end of the merge's output is where it says what broke.
        "merge_check.failed" => string(payload, "output").map(|output| {
            let mut last: Vec<&str> = output
                .lines()
                .rev()
                .filter(|line| !line.trim().is_empty())
                .take(3)
                .collect();
            last.reverse();
            last.join(" ")
        }),
        _ => ["error", "reason", "why", "seen"]
            .iter()
            .find_map(|field| string(payload, field)),
    }
}

fn reason_line(reason: Option<String>) -> String {
    reason.map_or_else(|| NO_REASON.to_string(), |text| one_line(&text, LINE_MAX))
}

/// `ms` as a reader says a duration.
fn span(ms: i64) -> String {
    let minutes = ms.max(0) / 60_000;
    match (minutes / 1440, minutes % 1440 / 60, minutes % 60) {
        (0, 0, m) => format!("{m}m"),
        (0, h, m) => format!("{h}h {m}m"),
        (d, h, _) => format!("{d}d {h}h"),
    }
}

impl Store {
    /// The first lines of the findings a `review.done` or `verify.done`
    /// left open, or `None` when it left none.
    fn round_findings(&self, ids: &Value) -> Result<Option<String>, StoreError> {
        let Some(ids) = ids.as_array().filter(|ids| !ids.is_empty()) else {
            return Ok(None);
        };
        let mut statement = self
            .conn
            .prepare("SELECT body FROM findings WHERE id = ?1")?;
        let mut lines = Vec::new();
        for id in ids.iter().filter_map(Value::as_i64) {
            let mut rows = statement.query([id])?;
            if let Some(row) = rows.next()? {
                let body: String = row.get(0)?;
                lines.extend(
                    body.lines()
                        .find(|line| !line.trim().is_empty())
                        .map(|line| line.trim().to_string()),
                );
            }
        }
        Ok(Some(lines.join("; ")))
    }

    /// The failed rounds among `rows`, each with its step and reason. They
    /// count from the ticket's start, or from the last `merge.done` it was
    /// reopened after.
    fn failed_rounds(&self, rows: &[EventRow]) -> Result<Vec<Reason>, StoreError> {
        let start = rows
            .iter()
            .rposition(|row| row.name == TICKET_REOPENED)
            .and_then(|at| rows[..at].iter().rposition(|row| row.name == "merge.done"))
            .map_or(0, |merged| merged + 1);
        let mut rounds = Vec::new();
        for row in &rows[start..] {
            let (step, reason) = match row.name.as_str() {
                "check.failed" => ("local check", event_reason(&row.name, &row.payload)),
                "ci.tests_failed" | "wait_ci.failed" => {
                    ("CI", event_reason(&row.name, &row.payload))
                }
                "merge_check.failed" => ("merge check", event_reason(&row.name, &row.payload)),
                "review.done" | "verify.done" => {
                    let (step, field) = if row.name == "review.done" {
                        ("review", "findings")
                    } else {
                        ("verify", "open")
                    };
                    match self.round_findings(&row.payload[field])? {
                        Some(lines) => (step, Some(lines).filter(|lines| !lines.is_empty())),
                        None => continue,
                    }
                }
                _ => continue,
            };
            rounds.push(Reason {
                at: (row.at.0, row.seq),
                text: format!("{step}: {}", reason_line(reason)),
            });
        }
        Ok(rounds)
    }

    /// Each running ticket of `repo`: open, claimed and not parked, with its
    /// step, the time in it and its failed rounds.
    pub(super) fn running_section(&self, repo: &str) -> Result<Section, StoreError> {
        let ids: Vec<i64> = self
            .conn
            .prepare("SELECT id FROM tickets WHERE repo = ?1 AND state = ?2 ORDER BY id")?
            .query_map(
                params![repo, crate::store::text(&TicketState::Open)?],
                |row| row.get(0),
            )?
            .collect::<Result<_, _>>()?;
        let now = self.now().0;
        let mut lines = Vec::new();
        for id in ids.into_iter().map(TicketId) {
            if !self.is_claimed(id)? {
                continue;
            }
            let ticket = self.ticket(id)?;
            let rows = self.events(id)?;
            if last_record(&rows)
                .is_some_and(|row| matches!(row.name.as_str(), "parked" | "spend.stopped"))
            {
                continue;
            }
            let events: Vec<Event> = rows
                .iter()
                .map(|row| {
                    Event::from_row(row).unwrap_or_else(|_| Event::Other {
                        name: row.name.clone(),
                        payload: row.payload.clone(),
                    })
                })
                .collect();
            let shape = || Shape::from(&ticket);
            let facts = Facts::fold(&events);
            let step = step_of(shape(), &facts);
            // Back over the record to the event that moved it into the step.
            let mut first = events.len();
            while first > 0 && step_of(shape(), &Facts::fold(&events[..first - 1])) == step {
                first -= 1;
            }
            let since = rows
                .get(first.saturating_sub(1))
                .map_or(ticket.created_at, |row| row.at);
            let reasons = self.failed_rounds(&rows)?;
            let mut line = Line::new(
                Kind::Other,
                format!(
                    "- {id} {}: {}, for {}; failed rounds: {}",
                    one_line(&ticket.title, LINE_MAX),
                    doing_of(shape(), &facts),
                    span(now - since.0),
                    reasons.len()
                ),
            );
            line.reasons = reasons;
            lines.push(line);
        }
        Ok(Section::new("Running now", Why::Rounds, lines))
    }

    /// Each open ticket of `repo` that since `since` parked with one reason,
    /// or wrote one `*.failed` event, two or more times, with the reasons of
    /// the newest.
    pub(super) fn repeats_section(
        &self,
        repo: &str,
        role: &str,
        since: Timestamp,
    ) -> Result<Section, StoreError> {
        const WAY: &str = "CASE WHEN e.name = 'parked'
             THEN 'parked `' || COALESCE(json_extract(e.payload, '$.reason'), '') || '`'
             ELSE e.name END";
        let mut statement = self.conn.prepare(&format!(
            "SELECT e.ticket_id, t.title, {WAY} AS way, COUNT(*) AS n
             FROM events e JOIN tickets t ON t.id = e.ticket_id
             WHERE t.repo = ?1 AND t.state = 'open' AND e.at >= ?2
               AND (e.name IN ('parked', 'ci.tests_failed', 'spend.stopped') OR e.name LIKE '%.failed')
             GROUP BY e.ticket_id, way HAVING COUNT(*) >= ?3
             ORDER BY n DESC, e.ticket_id"
        ))?;
        let groups = statement
            .query_map(params![repo, since.0, REPEATS], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<Result<Vec<(i64, String, String, i64)>, _>>()?;
        let mut newest = self.conn.prepare(&format!(
            "SELECT e.name, e.payload, e.at, e.seq FROM events e
             WHERE e.ticket_id = ?1 AND e.at >= ?2 AND {WAY} = ?3
             ORDER BY e.seq DESC LIMIT ?4"
        ))?;
        let mut lines = Vec::new();
        for (id, title, way, n) in groups {
            let parked = way
                .strip_prefix("parked `")
                .and_then(|rest| rest.strip_suffix('`'));
            let marks = match parked {
                Some(reason) => self.park_marks(TicketId(id), reason, true, role)?,
                None if way == "spend.stopped" => self.park_marks(TicketId(id), "", false, role)?,
                None => String::new(),
            };
            let mut line = Line::new(
                Kind::Other,
                format!(
                    "- {} {}: {way} {n} times{marks}",
                    TicketId(id),
                    one_line(&title, LINE_MAX)
                ),
            );
            line.reasons = newest
                .query_map(params![id, since.0, way, REPEAT_REASONS], |row| {
                    let (name, payload): (String, String) = (row.get(0)?, row.get(1)?);
                    let payload = serde_json::from_str(&payload).unwrap_or(Value::Null);
                    Ok(Reason {
                        at: (row.get(2)?, row.get(3)?),
                        text: reason_line(event_reason(&name, &payload)),
                    })
                })?
                .collect::<Result<_, _>>()?;
            lines.push(line);
        }
        Ok(Section::new(
            "Stopped or failed the same way twice or more (7 days)",
            Why::Repeats,
            lines,
        ))
    }
}
