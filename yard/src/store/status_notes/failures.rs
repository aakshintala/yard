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
        "wip.failed" => string(payload, "error").and_then(|error| save_reason(&error)),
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

/// The cause of a failed save: what git's error says after its first
/// ` failed: `, without a first line that starts `To ` (git's push report). An
/// error with no ` failed: ` is given whole. None when no cause is left, so the
/// line says no reason rather than the command.
fn save_reason(error: &str) -> Option<String> {
    let Some((_, cause)) = error.split_once(" failed: ") else {
        return Some(error.to_string());
    };
    let mut lines = cause.lines();
    let first = lines.next().unwrap_or("");
    let kept: Vec<&str> = if first.starts_with("To ") {
        lines.collect()
    } else {
        std::iter::once(first).chain(lines).collect()
    };
    let text = kept.join("\n");
    (!text.trim().is_empty()).then_some(text)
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

/// A ticket that stopped or failed one way twice or more.
pub(super) struct Repeat {
    pub ticket: TicketId,
    title: String,
    /// The event's name, or ``parked `<reason>` ``.
    way: String,
    times: i64,
    /// The seq of the newest.
    pub newest: i64,
    /// Whether the way is a stop, not a failure.
    pub stop: bool,
    /// The owner's marks on the stop ([`Store::park_marks`]).
    pub marks: String,
    /// Why, for the newest few, newest first.
    pub reasons: Vec<Reason>,
}

impl Repeat {
    /// The ticket, its title, the way and how often.
    pub fn says(&self) -> String {
        format!(
            "{} {}: {} {} times",
            self.ticket,
            one_line(&self.title, LINE_MAX),
            self.way,
            self.times
        )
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
            let pipeline = self.pipelines.as_ref().map_or_else(
                crate::conductor::pipeline::Pipeline::default_pipeline,
                |(loaded, settings)| {
                    let setting = settings.get(&ticket.repo).and_then(Option::as_ref);
                    loaded.for_kind(setting, ticket.kind)
                },
            );
            let shape = || Shape::from(&ticket).on(pipeline);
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
    /// the newest. A save GitHub refused for want of the `workflows` permission
    /// is not one of them: the ticket goes on with it (parks.md section 3).
    /// `role` is who reads the marks.
    pub(super) fn repeats(
        &self,
        repo: &str,
        role: &str,
        since: Timestamp,
    ) -> Result<Vec<Repeat>, StoreError> {
        const WAY: &str = "CASE WHEN e.name = 'parked'
             THEN 'parked `' || COALESCE(json_extract(e.payload, '$.reason'), '') || '`'
             ELSE e.name END";
        // The refused save is the one `refused_for_workflows` (workflow_edit.rs) returns
        // Some for: the same two parts of its message, so the two stay in step.
        let mut statement = self.conn.prepare(&format!(
            "SELECT e.ticket_id, t.title, {WAY} AS way, COUNT(*) AS n, MAX(e.seq)
             FROM events e JOIN tickets t ON t.id = e.ticket_id
             WHERE t.repo = ?1 AND t.state = 'open' AND e.at >= ?2
               AND (e.name IN ('parked', 'ci.tests_failed', 'spend.stopped') OR e.name LIKE '%.failed')
               AND NOT (e.name = 'wip.failed'
                   AND instr(COALESCE(json_extract(e.payload, '$.error'), ''), 'refusing to allow') > 0
                   AND instr(COALESCE(json_extract(e.payload, '$.error'), ''), 'create or update workflow') > 0)
             GROUP BY e.ticket_id, way HAVING COUNT(*) >= ?3
             ORDER BY n DESC, e.ticket_id"
        ))?;
        let mut repeats = statement
            .query_map(params![repo, since.0, REPEATS], |row| {
                Ok(Repeat {
                    ticket: TicketId(row.get(0)?),
                    title: row.get(1)?,
                    way: row.get(2)?,
                    times: row.get(3)?,
                    newest: row.get(4)?,
                    stop: false,
                    marks: String::new(),
                    reasons: Vec::new(),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut newest = self.conn.prepare(&format!(
            "SELECT e.name, e.payload, e.at, e.seq FROM events e
             WHERE e.ticket_id = ?1 AND e.at >= ?2 AND {WAY} = ?3
               AND NOT (e.name = 'wip.failed'
                   AND instr(COALESCE(json_extract(e.payload, '$.error'), ''), 'refusing to allow') > 0
                   AND instr(COALESCE(json_extract(e.payload, '$.error'), ''), 'create or update workflow') > 0)
             ORDER BY e.seq DESC LIMIT ?4"
        ))?;
        for repeat in &mut repeats {
            let parked = repeat
                .way
                .strip_prefix("parked `")
                .and_then(|rest| rest.strip_suffix('`'));
            let spent = repeat.way == crate::dispatcher::SPEND_STOPPED;
            repeat.marks = match parked {
                Some(reason) => self.park_marks(repeat.ticket, reason, true, role)?,
                None if spent => self.park_marks(repeat.ticket, "", false, role)?,
                None => String::new(),
            };
            repeat.stop = parked.is_some() || spent;
            repeat.reasons = newest
                .query_map(
                    params![repeat.ticket.0, since.0, repeat.way, REPEAT_REASONS],
                    |row| {
                        let (name, payload): (String, String) = (row.get(0)?, row.get(1)?);
                        let payload = serde_json::from_str(&payload).unwrap_or(Value::Null);
                        Ok(Reason {
                            at: (row.get(2)?, row.get(3)?),
                            text: reason_line(event_reason(&name, &payload)),
                        })
                    },
                )?
                .collect::<Result<_, _>>()?;
        }
        Ok(repeats)
    }

    /// The pack's section of [`Store::repeats`].
    pub(super) fn repeats_section(
        &self,
        repo: &str,
        role: &str,
        since: Timestamp,
    ) -> Result<Section, StoreError> {
        let lines = self
            .repeats(repo, role, since)?
            .into_iter()
            .map(|repeat| {
                let mut line =
                    Line::new(Kind::Other, format!("- {}{}", repeat.says(), repeat.marks));
                line.reasons = repeat.reasons;
                line
            })
            .collect();
        Ok(Section::new(
            "Stopped or failed the same way twice or more (7 days)",
            Why::Repeats,
            lines,
        ))
    }
}
