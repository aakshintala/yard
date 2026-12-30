//! Read-only sweep timing of a stopped ticket, shared by status and the app.
//! The waiting record or frozen, unlaunched member is authoritative; stale
//! stops and started members have no sweep wait to display.
use crate::store::{Store, StoreError};
use crate::values::ids::TicketId;
use rusqlite::{OptionalExtension, params};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct SweepWait {
    pub since: i64,
    pub at: i64,
}

impl Store {
    pub fn stop_sweep_wait(&self, ticket: TicketId) -> Result<Option<SweepWait>, StoreError> {
        if self.routing.sweep.minutes == 0 {
            return Ok(None);
        }
        let waiting: Option<(i64, String, i64, Option<i64>)> = self
            .conn
            .query_row(
                "SELECT stop, role, waiting_since, sweep_at FROM (
             SELECT w.stop, w.role, w.waiting_since, NULL AS sweep_at FROM stop_waits w WHERE w.ticket = ?1
             UNION ALL
             SELECT m.item, b.role, m.waiting_since, b.sweep_at
             FROM role_batch_members m JOIN role_batches b ON b.id = m.batch
             JOIN events e ON e.seq = m.item
             WHERE m.kind = 'stop' AND e.ticket_id = ?1 AND m.handed = 0
               AND m.launched = 0 AND b.ended_at IS NULL)
             WHERE role = (SELECT addressee FROM posts WHERE kind = 'park' AND ticket = ?1
                           ORDER BY id DESC LIMIT 1)
             ORDER BY stop DESC, sweep_at DESC LIMIT 1",
                [ticket.0],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        let Some((stop, role, since, frozen)) = waiting else {
            return Ok(None);
        };
        if self.activating(&role).is_none() || self.current_stop(stop, &role)?.is_none() {
            return Ok(None);
        }
        let at = match frozen {
            Some(at) => at,
            None => {
                let width =
                    i64::try_from(self.routing.sweep.minutes).unwrap_or(i64::MAX / 60_000) * 60_000;
                let first = since.div_euclid(width) * width;
                let first = if first < since {
                    first.saturating_add(width)
                } else {
                    first
                };
                let last: Option<i64> = self.conn.query_row(
                    "SELECT MAX(sweep_at) FROM role_batches WHERE role = ?1",
                    params![role],
                    |row| row.get(0),
                )?;
                first.max(last.map_or(first, |last| last.saturating_add(width)))
            }
        };
        Ok(Some(SweepWait { since, at }))
    }
}
