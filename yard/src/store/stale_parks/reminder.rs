//! Once-per-waiting-role reminders for open parks (parks.md section 4).

use rusqlite::params;

use super::{OWNER, Park, Store, StoreError, TicketState};
use crate::store::{NewPost, PostKind};

const TWO_HOURS: i64 = 2 * 3_600_000;

#[cfg(test)]
mod tests;

impl Store {
    pub(super) fn remind_waiting_roles(&self, parks: &[Park]) -> Result<(), StoreError> {
        for park in parks {
            // Recheck under the write lock, so a move, owner question or
            // declaration cannot race the notice and its durable receipt.
            if self.reminder_target(park)?.is_some() {
                self.joined(|| self.remind_park(park.topic))?;
            }
        }
        Ok(())
    }

    fn reminder_target(&self, park: &Park) -> Result<Option<(String, i64, i64)>, StoreError> {
        let ticket = self.ticket(park.ticket)?;
        if self.repo_access_only(&ticket.repo)
            || ticket.state == TicketState::Closed
            || park.taker == OWNER
            || self.is_held(park.ticket)?
            || self.pending_until(park.ticket)?.is_some()
            || self.owner_wait(park)?.open
        {
            return Ok(None);
        }
        let opened: i64 =
            self.conn
                .query_row("SELECT at FROM posts WHERE id = ?1", [park.topic], |row| {
                    row.get(0)
                })?;
        let mut role = park.taker.clone();
        let mut since = opened;
        let mut interval = 0;
        let mut statement = self.conn.prepare(
            "SELECT id, ended_at, declared, declared_on, end_reason FROM activations
             WHERE role = ?1 AND subject_kind = 'park' AND ticket = ?2
               AND state = 'ended' AND queued_at >= ?3 ORDER BY id",
        )?;
        let rows = statement.query_map(params![park.taker, park.ticket.0, opened], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })?;
        for row in rows {
            let (id, ended, declared, on, reason) = row?;
            let target = match (declared.as_deref(), on.as_deref(), reason.as_deref()) {
                (Some("waiting"), Some(on), Some("waiting"))
                    if on == OWNER || self.routing.roles.iter().any(|r| r == on) =>
                {
                    on
                }
                _ => &park.taker,
            };
            if target != role {
                role = target.to_string();
                since = ended.unwrap_or(opened);
                interval = id;
            }
        }
        if role == OWNER || self.now().0.saturating_sub(since) < TWO_HOURS {
            return Ok(None);
        }
        let sent: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM park_reminders WHERE park_notice = ?1 AND interval_activation = ?2)",
            params![park.topic, interval], |row| row.get(0),
        )?;
        Ok((!sent).then_some((role, interval, since)))
    }

    fn remind_park(&self, topic: i64) -> Result<(), StoreError> {
        let Some(park) = self.park_at(topic)? else {
            return Ok(());
        };
        let Some((role, interval, _)) = self.reminder_target(&park)? else {
            return Ok(());
        };
        let post = self.yardd_notice(&NewPost {
            sender: "yardd".into(),
            addressee: Some(role),
            kind: PostKind::Post,
            ticket: Some(park.ticket),
            reply_to: None,
            body: format!(
                "Reminder: {} is still stopped ({}). Please look at the park.",
                park.ticket, park.reason
            ),
        })?;
        self.conn.execute(
            "INSERT INTO park_reminders (park_notice, interval_activation, post) VALUES (?1, ?2, ?3)",
            params![topic, interval, post.id],
        )?;
        Ok(())
    }
}
