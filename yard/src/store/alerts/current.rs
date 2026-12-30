//! Rechecking an alert's stored cause before its activation starts.
//! Event causes are record ids, never parsed from the card's prose.

use rusqlite::{OptionalExtension, params};

use super::super::{EventRow, PostKind, Store, StoreError, Subject, SubjectKind};
use crate::types::TicketId;

#[cfg(test)]
mod tests;

impl Store {
    /// A ruling or `yard note` acknowledges the churn already seen, not
    /// subsequent churn. `after_seq` orders writes even in one millisecond.
    #[cfg(test)]
    pub(crate) fn churn_acknowledged(
        &self,
        ticket: TicketId,
        events: &[EventRow],
    ) -> Result<bool, StoreError> {
        let green = events
            .iter()
            .rev()
            .find(|e| e.name == "wait_ci.done")
            .map_or(0, |e| e.seq);
        let last = events
            .iter()
            .rev()
            .find(|e| {
                matches!(
                    e.name.as_str(),
                    "parked"
                        | "wait_ci.merged_main"
                        | "wait_ci.merged_main_before_rerun"
                        | "merge.repair_started"
                )
            })
            .map_or(0, |e| e.seq);
        self.churn_acknowledged_through(ticket, green, last)
    }

    /// Whether a ruling acknowledges the green head and every counted cause.
    pub(crate) fn churn_acknowledged_through(
        &self,
        ticket: TicketId,
        green: i64,
        last: i64,
    ) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM decisions WHERE ticket_id = ?1
             AND retracted_at IS NULL AND NOT recorder_only
             AND after_seq >= ?2 AND after_seq >= ?3)
             OR EXISTS (SELECT 1 FROM ticket_note_sequences n JOIN posts p ON p.id = n.post
             WHERE p.ticket = ?1 AND p.sender NOT IN ('owner', 'yardd')
             AND n.after_seq >= ?2 AND n.after_seq >= ?3
             AND NOT EXISTS (SELECT 1 FROM posts newer WHERE newer.replaces = p.id))
             OR EXISTS (SELECT 1 FROM posts p WHERE p.ticket = ?1 AND p.kind = 'decision'
             AND p.sender NOT IN ('owner', 'yardd')
             AND NOT EXISTS (SELECT 1 FROM ticket_note_sequences n WHERE n.post = p.id)
             AND p.at > COALESCE((SELECT at FROM events WHERE seq = ?2), 0)
             AND p.at > COALESCE((SELECT at FROM events WHERE seq = ?3), 0)
             AND NOT EXISTS (SELECT 1 FROM posts newer WHERE newer.replaces = p.id))",
            params![ticket.0, green, last],
            |row| row.get(0),
        )?)
    }

    /// Bind a notice to the record it reports, in the writer's transaction.
    /// Several findings may underlie one alert: any still open keeps it live.
    pub(crate) fn alert_record(
        &self,
        post: i64,
        kind: &str,
        record: i64,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT OR IGNORE INTO alert_records (post, kind, record) VALUES (?1, ?2, ?3)",
            params![post, kind, record],
        )?;
        Ok(())
    }

    /// Persist the causes of a park card in the event writer's transaction.
    pub(crate) fn record_park_alert(&self, post: i64, row: &EventRow) -> Result<(), StoreError> {
        self.alert_record(post, "park", row.seq)?;
        match row.payload["reason"].as_str() {
            Some("job_failed") => {
                if let Some(job) = self.jobs(row.ticket)?.last() {
                    self.alert_record(post, "job", job.id.0)?;
                }
            }
            Some("spec_gap" | "finding_stuck" | "round_limit" | "surveyor") => {
                for finding in self.open_findings(row.ticket)? {
                    if row.payload["reason"].as_str() != Some("spec_gap")
                        || finding.cause == super::super::Cause::SpecGap
                    {
                        self.alert_record(post, "finding", finding.id.0)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// A park activation carries its stop's seq, not just the ticket id.
    fn park_alert_current(&self, seq: i64) -> Result<bool, StoreError> {
        let event = self
            .conn
            .query_row(
                "SELECT ticket_id, json_extract(payload, '$.reason') FROM events
             WHERE seq = ?1 AND name IN ('parked', 'spend.stopped')",
                [seq],
                |row| Ok((TicketId(row.get(0)?), row.get::<_, Option<String>>(1)?)),
            )
            .optional()?;
        let Some((ticket, reason)) = event else {
            return Ok(false);
        };
        let ticket_repo = self.ticket(ticket)?.repo;
        if self
            .split_config
            .as_ref()
            .and_then(|config| config.repos.get(&ticket_repo))
            .is_some_and(|repo| repo.access_only)
        {
            return Ok(false);
        }
        if !self.park_still_parked(ticket, seq)? {
            return Ok(false);
        }
        let replaced: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM events newer JOIN events original ON original.seq = ?2
             WHERE newer.ticket_id = ?1 AND newer.seq > ?2
             AND newer.name IN ('parked', 'spend.stopped')
             AND (newer.name != original.name OR json_extract(newer.payload, '$.reason') IS NOT json_extract(original.payload, '$.reason')))",
            params![ticket.0, seq], |row| row.get(0),
        )?;
        // Repeated reports of the same stop keep the same park notice.
        // A release or a different stop replaces that park, not a repeat.
        if replaced {
            return Ok(false);
        }
        if reason.as_deref() == Some("job_failed") {
            let newer: bool = self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM events WHERE ticket_id = ?1 AND seq > ?2
                 AND name IN ('job.started', 'job.queued', 'job.model_picked'))",
                params![ticket.0, seq],
                |row| row.get(0),
            )?;
            if newer {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// All alert kinds share the resolved-thread check. Condition writers
    /// close their threads on clear; the dispatcher refreshes live watch
    /// conditions immediately before calling the activation engine.
    pub(crate) fn alert_current(&self, subject: Subject) -> Result<bool, StoreError> {
        let Some(id) = subject.id else {
            return Ok(true);
        };
        if subject.kind == SubjectKind::Alerts {
            return Ok(!self.current_alert_batch_members(id)?.is_empty());
        }
        if subject.kind == SubjectKind::Park {
            let current = self.park_alert_current(id)?;
            let ticket = self
                .conn
                .query_row("SELECT ticket_id FROM events WHERE seq = ?1", [id], |row| {
                    Ok(TicketId(row.get(0)?))
                })
                .optional()?;
            let Some(ticket) = ticket else {
                return Ok(false);
            };
            let Some(post) = self.open_park(ticket)? else {
                return Ok(false);
            };
            if !current {
                let same: bool = self.conn.query_row(
                    "SELECT EXISTS (SELECT 1 FROM alert_records WHERE post = ?1 AND kind = 'park' AND record = ?2)",
                    params![post.id, id], |row| row.get(0),
                )?;
                if same {
                    self.close_if_open(
                        post.id,
                        "The record this alert reported is no longer current.",
                    )?;
                }
                return Ok(false);
            }
            return self.alert_current(Subject::of(SubjectKind::Post, Some(post.id)));
        }
        if subject.kind == SubjectKind::Due && subject.wake == Some(super::super::Wake::Event) {
            let stop: bool = self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM events WHERE seq = ?1 AND name IN ('parked', 'spend.stopped'))",
                [id], |row| row.get(0),
            )?;
            if stop {
                return self.alert_current(Subject::of(SubjectKind::Park, Some(id)));
            }
        }
        let post = match subject.kind {
            SubjectKind::Topic | SubjectKind::Post => Some(self.post(id)?),
            SubjectKind::Due if subject.wake == Some(super::super::Wake::Post) => {
                Some(self.post(id)?)
            }
            _ => None,
        };
        let Some(post) = post else { return Ok(true) };
        let root = self.post(post.topic.unwrap_or(post.id))?;
        if !matches!(root.kind, PostKind::Alert | PostKind::Park) {
            return Ok(true);
        }
        if let Some(ticket) = root.ticket {
            let repo = self.ticket(ticket)?.repo;
            if self
                .split_config
                .as_ref()
                .and_then(|config| config.repos.get(&repo))
                .is_some_and(|repo| repo.access_only)
            {
                self.close_if_open(root.id, "The repo is access_only.")?;
                return Ok(false);
            }
        }
        match self.refuse_settled(root.id) {
            Ok(()) => {}
            Err(StoreError::Settled(_)) => return Ok(false),
            // Current park notices are not threads; their event record is
            // their lifetime. Older park topics still use the settled check.
            Err(StoreError::NotInTopic(_)) if root.kind == PostKind::Park => {}
            Err(error) => return Err(error),
        }
        if self
            .alert_of_post(root.id)?
            .is_some_and(|a| a.ended_at.is_some())
        {
            return Ok(false);
        }
        let mut stmt = self
            .conn
            .prepare("SELECT kind, record FROM alert_records WHERE post = ?1")?;
        let records = stmt
            .query_map([root.id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        if records.is_empty() {
            return Ok(true);
        }
        let mut kinds = std::collections::BTreeMap::<String, bool>::new();
        for (kind, record) in records {
            let current = match (kind.as_str(), root.ticket) {
                ("park", _) => self.park_alert_current(record)?,
                ("job", Some(ticket)) => self.conn.query_row(
                    "SELECT id = ?2 FROM jobs WHERE run_id IN (SELECT id FROM runs WHERE ticket_id = ?1) ORDER BY id DESC LIMIT 1",
                    params![ticket.0, record], |row| row.get::<_, bool>(0),
                ).optional()?.unwrap_or(false),
                ("finding", _) => self.conn.query_row(
                    "SELECT state = 'open' FROM findings WHERE id = ?1", [record], |row| row.get(0),
                ).optional()?.unwrap_or(false),
                _ => false,
            };
            *kinds.entry(kind).or_default() |= current;
        }
        let current = kinds.values().all(|current| *current);
        if !current {
            self.close_if_open(
                root.id,
                "The record this alert reported is no longer current.",
            )?;
        }
        Ok(current)
    }
}
