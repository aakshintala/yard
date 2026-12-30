//! What the status note's facts pack says was done: the repo's merged
//! tickets, and what its role did (`docs/design/roles.md`, section 3).
//!
//! Edit it for: which merges and which actions of the role the pack lists.

use std::collections::HashSet;

use rusqlite::{OptionalExtension, params};
use serde_json::Value;

use super::trim::{Kind, Line, Section, Why};
use super::{LINE_MAX, Through, one_line};
use crate::store::merge_holds::TICKET_MERGE_HOLD;
use crate::store::{Store, StoreError};
use crate::values::ids::{TicketId, Timestamp};
use crate::values::text::when;

/// Where the pack starts counting: after the last settled note's marks, or
/// for a first note a week back.
#[derive(Debug, Clone, Copy)]
pub(super) struct Since {
    pub(crate) marks: Through,
    /// Rows stamped before this are older than the last settled note.
    pub(crate) at: Timestamp,
    /// Whether there is a settled note: its marks then bound what has one.
    pub(crate) settled: bool,
}

impl Since {
    /// The time that bounds rows their mark already orders.
    fn floor(self) -> i64 {
        if self.settled { i64::MIN } else { self.at.0 }
    }
}

impl Store {
    /// Each ticket of `repo` merged since `since`, `visible` ones first and
    /// marked. No deploy record exists for most repos, so a merge since the
    /// last note stands for merged and not yet deployed.
    pub(super) fn merged_section(&self, repo: &str, since: Since) -> Result<Section, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT t.id, t.visible, COALESCE(NULLIF(t.summary, ''), t.title),
                    MAX(e.at), MAX(e.seq)
             FROM tickets t JOIN events e ON e.ticket_id = t.id
             WHERE t.repo = ?1 AND e.name = 'merge.done' AND e.seq > ?2 AND e.at > ?3
             GROUP BY t.id
             ORDER BY t.visible DESC, MAX(e.seq)",
        )?;
        let lines = statement
            .query_map(params![repo, since.marks.event, since.floor()], |row| {
                let (id, visible, summary): (i64, bool, String) =
                    (row.get(0)?, row.get(1)?, row.get(2)?);
                let (kind, mark) = if visible {
                    (Kind::Visible, " (visible)")
                } else {
                    (Kind::Merged, "")
                };
                let mut line = Line::new(
                    kind,
                    format!("- {}{mark}: {}", TicketId(id), one_line(&summary, LINE_MAX)),
                );
                line.at = (row.get(3)?, row.get(4)?);
                Ok(line)
            })?
            .collect::<Result<_, _>>()?;
        Ok(Section::new(
            "Merged since the last note (`visible` first)",
            Why::None,
            lines,
        ))
    }

    /// The text of the decision `ruling` names, or `ruling` itself.
    fn ruling_text(&self, ruling: &str) -> String {
        self.decision_named(ruling)
            .map_or_else(|_| ruling.to_string(), |decision| decision.text)
    }

    /// The text of the decision `role`'s answer at event `seq` recorded:
    /// its newest on `id` since the park the answer released. The answer's
    /// events carry no ruling of their own.
    fn answer_text(&self, id: i64, role: &str, seq: i64) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT text FROM decisions
                 WHERE ticket_id = ?1 AND (decided_by = ?2 OR recorded_by = ?2)
                   AND after_seq < ?3
                   AND after_seq >= COALESCE((SELECT MAX(seq) FROM events
                       WHERE ticket_id = ?1 AND seq < ?3
                         AND name IN ('parked', 'spend.stopped')), 0)
                 ORDER BY id DESC LIMIT 1",
                params![id, role, seq],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The unparks, answers, settles, merge holds and closes `role`
    /// recorded on `repo`'s tickets.
    fn role_events(&self, repo: &str, role: &str, since: Since) -> Result<Vec<Line>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT e.ticket_id, t.title, e.name, e.payload, e.at, e.seq
             FROM events e JOIN tickets t ON t.id = e.ticket_id
             WHERE t.repo = ?1 AND json_extract(e.payload, '$.by') = ?2
               AND e.seq > ?3 AND e.at > ?4
               AND e.name IN ('unparked', 'question.answered', 'questions.answered',
                              'findings.settled', 'close.requested', ?5)
             ORDER BY e.seq",
        )?;
        let rows = statement
            .query_map(
                params![
                    repo,
                    role,
                    since.marks.event,
                    since.floor(),
                    TICKET_MERGE_HOLD
                ],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )?
            .collect::<Result<Vec<(i64, String, String, String, i64, i64)>, _>>()?;
        // An answer is recorded just before the unpark it makes: one line
        // says both.
        let answered: HashSet<(i64, i64)> = rows
            .iter()
            .filter(|row| row.2.ends_with(".answered"))
            .map(|row| (row.0, row.5))
            .collect();
        let unparked: HashSet<(i64, i64)> = rows
            .iter()
            .filter(|row| row.2 == "unparked")
            .map(|row| (row.0, row.5))
            .collect();
        let mut lines = Vec::new();
        for (id, title, name, payload, at, seq) in rows {
            let payload: Value = serde_json::from_str(&payload).unwrap_or(Value::Null);
            let field = |name: &str| payload[name].as_str().unwrap_or_default().to_string();
            let (did, said) = match name.as_str() {
                "unparked" => {
                    let ruling = field("ruling");
                    let said = if ruling.is_empty() {
                        field("why")
                    } else {
                        self.ruling_text(&ruling)
                    };
                    if answered.contains(&(id, seq - 1)) {
                        let answer = self.answer_text(id, role, seq - 1)?;
                        ("answered and unparked", answer.unwrap_or(said))
                    } else {
                        ("unparked", said)
                    }
                }
                "question.answered" | "questions.answered" => {
                    if unparked.contains(&(id, seq + 1)) {
                        continue;
                    }
                    let answer = self.answer_text(id, role, seq)?;
                    ("answered", answer.unwrap_or_default())
                }
                "findings.settled" => ("settled findings", field("ruling")),
                "close.requested" => ("closed", field("reason")),
                _ if payload["set"].as_bool() == Some(true) => ("held the merge", field("why")),
                _ => ("lifted the merge hold", field("why")),
            };
            let said = if said.trim().is_empty() { title } else { said };
            let mut line = Line::new(
                Kind::Action,
                format!("- {} {did}: {}", TicketId(id), one_line(&said, LINE_MAX)),
            );
            line.at = (at, seq);
            lines.push(line);
        }
        Ok(lines)
    }

    /// The holds `role`'s activations set and cleared, and the tickets it
    /// filed.
    fn role_rows(&self, repo: &str, role: &str, since: Since) -> Result<Vec<Line>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT ta.ticket_id, ta.action, t.title, ta.at, ta.seq
             FROM ticket_actions ta
               JOIN activations a ON a.id = ta.activation
               JOIN tickets t ON t.id = ta.ticket_id
             WHERE t.repo = ?1 AND a.role = ?2 AND ta.at >= ?3
               AND ta.action IN ('hold set', 'hold cleared')
             UNION ALL
             SELECT id, 'filed', COALESCE(NULLIF(summary, ''), title), created_at, id
             FROM tickets
             WHERE repo = ?1 AND filed_by = ?2 AND id > ?4 AND created_at > ?5",
        )?;
        let lines = statement
            .query_map(
                params![repo, role, since.at.0, since.marks.ticket, since.floor()],
                |row| {
                    let (id, action, title): (i64, String, String) =
                        (row.get(0)?, row.get(1)?, row.get(2)?);
                    let did = match action.as_str() {
                        "hold set" => "set a hold",
                        "hold cleared" => "cleared a hold",
                        _ => "filed",
                    };
                    let mut line = Line::new(
                        Kind::Action,
                        format!("- {} {did}: {}", TicketId(id), one_line(&title, LINE_MAX)),
                    );
                    line.at = (row.get(3)?, row.get(4)?);
                    Ok(line)
                },
            )?
            .collect::<Result<_, _>>()?;
        Ok(lines)
    }

    /// `role`'s journal lines about `repo`'s tickets.
    fn role_journal(&self, repo: &str, role: &str, since: Since) -> Result<Vec<Line>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT j.ticket, j.text, j.at, j.id
             FROM journal j JOIN tickets t ON t.id = j.ticket
             WHERE t.repo = ?1 AND j.role = ?2 AND j.at >= ?3
             ORDER BY j.id",
        )?;
        let lines = statement
            .query_map(params![repo, role, since.at.0], |row| {
                let (id, text, at): (i64, String, i64) = (row.get(0)?, row.get(1)?, row.get(2)?);
                let mut line = Line::new(
                    Kind::Journal,
                    format!(
                        "- journal, {}, {}: {}",
                        when(Timestamp(at)),
                        TicketId(id),
                        one_line(&text, LINE_MAX)
                    ),
                );
                line.at = (at, row.get(3)?);
                Ok(line)
            })?
            .collect::<Result<_, _>>()?;
        Ok(lines)
    }

    /// What `role` did about `repo`'s tickets since `since`, oldest first.
    pub(super) fn role_section(
        &self,
        repo: &str,
        role: &str,
        since: Since,
    ) -> Result<Section, StoreError> {
        let mut lines = self.role_events(repo, role, since)?;
        lines.extend(self.role_rows(repo, role, since)?);
        lines.sort_by_key(|line| line.at);
        lines.extend(self.role_journal(repo, role, since)?);
        Ok(Section::new(
            format!("What {role} did since the last note"),
            Why::None,
            lines,
        ))
    }
}
