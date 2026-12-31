//! Placement pressure and recurring machine faults, derived from the event
//! record (worker.md section 6). The fault projection consumes new events;
//! neither query loads ticket histories.

use std::collections::BTreeMap;

use rusqlite::params;

use super::{Store, StoreError};
use crate::values::ids::TicketId;

impl Store {
    /// Parked, open tickets that retain a worktree host. They affect the
    /// placement score, never the lane cap. A forgotten worktree will not return.
    pub(crate) fn placement_backlog(
        &self,
        default_host: &str,
    ) -> Result<Vec<(String, TicketId)>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT COALESCE(CASE p.name WHEN 'placed' THEN json_extract(p.payload, '$.host')
                       ELSE json_extract(p.payload, '$.to') END, ?1), t.id
             FROM tickets t
             JOIN events s ON s.seq = (SELECT MAX(seq) FROM events WHERE ticket_id = t.id
                 AND name IN ('parked', 'spend.stopped', 'unparked', 'close.requested'))
             LEFT JOIN events p ON p.seq = (SELECT MAX(seq) FROM events WHERE ticket_id = t.id
                 AND name IN ('placed', 'placement.moved'))
             WHERE t.state <> 'closed' AND s.name IN ('parked', 'spend.stopped')
               AND NOT EXISTS (SELECT 1 FROM events lost
                   WHERE lost.ticket_id = t.id AND lost.name = 'parked'
                     AND json_extract(lost.payload, '$.reason') = 'host_lost'
                     AND lost.seq > COALESCE(p.seq, 0))
               AND (p.seq IS NOT NULL OR EXISTS (SELECT 1 FROM events
                    WHERE ticket_id = t.id AND name = 'claim.done'))",
        )?;
        Ok(statement
            .query_map([default_host], |row| {
                Ok((row.get(0)?, TicketId(row.get(1)?)))
            })?
            .collect::<Result<_, _>>()?)
    }

    /// Hosts with three distinct tickets parked for one machine fault in a
    /// thirty-minute window since their last successful job or role unpark.
    /// Replaying the record keeps the hold after the window and across restarts.
    pub(crate) fn placement_faults(
        &self,
        default_host: &str,
    ) -> Result<BTreeMap<String, String>, StoreError> {
        let tx = self.join()?;
        let cursor: i64 = self.conn.query_row(
            "SELECT seq FROM placement_fault_cursor WHERE id = 1",
            [],
            |row| row.get(0),
        )?;
        let tip: i64 =
            self.conn
                .query_row("SELECT COALESCE(MAX(seq), 0) FROM events", [], |row| {
                    row.get(0)
                })?;
        if cursor == tip {
            return self.held_placement_faults();
        }
        let mut statement = self.conn.prepare(
            "SELECT e.ticket_id, e.name, e.payload, e.at,
                    COALESCE(CASE WHEN e.name = 'job.ended' THEN COALESCE(j.host, r.host) END,
                        CASE p.name WHEN 'placed' THEN json_extract(p.payload, '$.host')
                            ELSE json_extract(p.payload, '$.to') END,
                        CASE WHEN p.seq IS NULL AND EXISTS (
                            SELECT 1 FROM events c WHERE c.ticket_id = e.ticket_id
                              AND c.name = 'claim.done' AND c.seq < e.seq
                              AND NOT EXISTS (SELECT 1 FROM events lost
                                  WHERE lost.ticket_id = e.ticket_id AND lost.name = 'parked'
                                    AND json_extract(lost.payload, '$.reason') = 'host_lost'
                                    AND lost.seq > c.seq AND lost.seq < e.seq)
                        ) THEN ?1 END)
             FROM events e INDEXED BY events_placement_faults
             LEFT JOIN jobs j ON e.name = 'job.ended' AND j.id = json_extract(e.payload, '$.job')
             LEFT JOIN runs r ON r.id = j.run_id
             LEFT JOIN events p ON p.seq = (SELECT MAX(seq) FROM events
                 WHERE ticket_id = e.ticket_id AND seq < e.seq
                   AND name IN ('placed', 'placement.moved'))
                 AND NOT EXISTS (SELECT 1 FROM events lost
                     WHERE lost.ticket_id = e.ticket_id AND lost.name = 'parked'
                       AND json_extract(lost.payload, '$.reason') = 'host_lost'
                       AND lost.seq > p.seq AND lost.seq < e.seq)
             WHERE ((e.name = 'parked' AND json_extract(e.payload, '$.reason') IN ('environment', 'pass_failed'))
                OR (e.name = 'job.ended' AND json_extract(e.payload, '$.outcome') IN ('done', 'approved', 'findings'))
                OR (e.name = 'unparked' AND COALESCE(json_extract(e.payload, '$.by'), '') NOT IN ('', 'yardd')))
               AND e.seq > ?2 AND e.seq <= ?3
             ORDER BY e.seq",
        )?;
        let rows = statement.query_map(params![default_host, cursor, tip], |row| {
            Ok((
                TicketId(row.get(0)?),
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })?;
        for row in rows {
            let (ticket, name, payload, at, host) = row?;
            let Some(host) = host else { continue };
            if name != "parked" {
                self.conn.execute(
                    "DELETE FROM placement_fault_windows WHERE host = ?1",
                    [&host],
                )?;
                self.conn
                    .execute("DELETE FROM placement_fault_holds WHERE host = ?1", [&host])?;
                continue;
            }
            let payload: serde_json::Value = serde_json::from_str(&payload)?;
            let seen = payload["seen"].as_str().unwrap_or_default();
            // Evidence paths and job/model/head metadata identify a run, not a fault.
            let text = seen.split("\nhost:").next().unwrap_or(seen);
            let key = super::dispatch_stops::error_key(text);
            if key.is_empty() {
                continue;
            }
            let fault = format!("{}: {key}", payload["reason"].as_str().unwrap_or_default());
            self.conn.execute(
                "DELETE FROM placement_fault_windows WHERE host = ?1 AND at < ?2",
                params![host, at.saturating_sub(30 * 60_000)],
            )?;
            self.conn.execute(
                "INSERT INTO placement_fault_windows (host, fault, ticket, at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(host, fault, ticket) DO UPDATE SET at = excluded.at",
                params![host, fault, ticket.0, at],
            )?;
            let count: i64 = self.conn.query_row(
                "SELECT COUNT(*) FROM placement_fault_windows WHERE host = ?1 AND fault = ?2",
                params![host, fault],
                |row| row.get(0),
            )?;
            if count >= 3 {
                let detail = format!(
                    "new placement held: 3 tickets parked within 30 minutes for {fault}; a successful job or a role unpark on this host clears it"
                );
                self.conn.execute(
                    "INSERT INTO placement_fault_holds (host, detail) VALUES (?1, ?2)
                     ON CONFLICT(host) DO UPDATE SET detail = excluded.detail",
                    params![host, detail],
                )?;
            }
        }
        self.conn.execute(
            "UPDATE placement_fault_cursor SET seq = ?1 WHERE id = 1",
            [tip],
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        self.held_placement_faults()
    }

    fn held_placement_faults(&self) -> Result<BTreeMap<String, String>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT host, detail FROM placement_fault_holds")?;
        Ok(statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?)
    }
}
