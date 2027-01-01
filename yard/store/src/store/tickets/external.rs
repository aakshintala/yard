//! Holds on another repo's GitHub issue or pull request.
//!
//! Edit it for: putting, ending or reading a ticket's external holds.

use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use super::super::{Store, StoreError};
use super::Hold;
use crate::values::github::ExternalState;
use crate::values::ids::{IssueNumber, TicketId, Timestamp};

/// An external hold as `yard ticket show` and the console give it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExternalHold {
    pub url: String,
    /// `<owner>/<repo>#<n>`.
    pub name: String,
    pub state: ExternalState,
    /// The last read that worked.
    pub checked_at: Timestamp,
}

/// An external hold about to be written, with what the read before it found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewExternalHold {
    pub repo: String,
    pub number: IssueNumber,
    pub url: String,
    pub state: ExternalState,
    pub checked_at: Timestamp,
    /// The newest comment's time and link: older comments are never news.
    pub comment: Option<(Timestamp, String)>,
}

impl Store {
    /// The ticket's external holds, by repo and number.
    pub fn external_holds(&self, id: TicketId) -> Result<Vec<ExternalHold>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT url, repo, number, state, checked_at FROM external_holds
             WHERE ticket_id = ?1 ORDER BY repo, number",
        )?;
        let holds = statement
            .query_map([id.0], |row| {
                let (repo, number): (String, i64) = (row.get(1)?, row.get(2)?);
                let state: String = row.get(3)?;
                Ok(ExternalHold {
                    url: row.get(0)?,
                    name: format!("{repo}#{number}"),
                    state: ExternalState::from_word(&state),
                    checked_at: Timestamp(row.get(4)?),
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(holds)
    }

    /// Names and recorded reasons of external holds, for confirmation before clearing.
    pub fn external_hold_reasons(
        &self,
        id: TicketId,
    ) -> Result<Vec<(String, Option<String>)>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT repo, number, why FROM external_holds WHERE ticket_id = ?1 ORDER BY repo, number",
        )?;
        let rows = statement.query_map([id.0], |row| {
            let repo: String = row.get(0)?;
            let number: i64 = row.get(1)?;
            Ok((format!("{repo}#{number}"), row.get(2)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Whether the ticket is already held on `repo`'s `number`.
    pub fn has_external_hold(
        &self,
        id: TicketId,
        repo: &str,
        number: IssueNumber,
    ) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM external_holds
                 WHERE ticket_id = ?1 AND repo = ?2 AND number = ?3",
                params![id.0, repo, number.0],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// Refuse an external hold on a closed ticket or one with a live claim
    /// unless it is parked or already held and has no unfinished job.
    pub fn external_holdable(&self, id: TicketId) -> Result<(), StoreError> {
        self.open_ticket(id)?;
        let live = self
            .conn
            .query_row(
                "SELECT holder, expires_at FROM claims WHERE ticket_id = ?1 AND expires_at > ?2",
                params![id.0, self.now().0],
                |row| Ok((row.get(0)?, Timestamp(row.get(1)?))),
            )
            .optional()?;
        let running = !self.unfinished_jobs(id)?.is_empty();
        match live {
            Some((holder, expires_at)) if (!(self.parked(id)? || self.is_held(id)?) || running) => {
                Err(StoreError::AlreadyClaimed {
                    ticket: id,
                    holder,
                    expires_at,
                })
            }
            _ if running => Err(StoreError::Refused {
                ticket: id,
                reason: format!("{id} has a job running: hold it once it stops"),
            }),
            _ => Ok(()),
        }
    }

    /// Put `holds` ([`Store::hold_why`]'s rules, with `why` on each) and
    /// `external` on a ticket, all or none. An external hold the ticket has
    /// is left as it was, reason and all.
    pub fn hold_with_external(
        &self,
        id: TicketId,
        holds: &[Hold],
        external: &[NewExternalHold],
        why: Option<&str>,
    ) -> Result<(), StoreError> {
        Self::check_why(id, why)?;
        let why = why.map(str::trim).filter(|why| !why.is_empty());
        let tx = self.transaction()?;
        for hold in holds {
            self.put_hold_why(id, hold, why)?;
        }
        self.external_holdable(id)?;
        let mut added = 0;
        for hold in external {
            added += self.conn.execute(
                "INSERT OR IGNORE INTO external_holds (ticket_id, repo, number, url, state,
                     checked_at, comment_at, comment_url, set_at, why)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    id.0,
                    hold.repo,
                    hold.number.0,
                    hold.url,
                    hold.state.word(),
                    hold.checked_at.0,
                    hold.comment.as_ref().map(|(at, _)| at.0),
                    hold.comment.as_ref().map(|(_, url)| url),
                    self.now().0,
                    why,
                ],
            )?;
        }
        if added > 0 {
            self.note_ticket_action(id, "hold set")?;
            // A held ticket waits on no limit (worker.md section 6b).
            self.end_open_wait(id)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Remove the ticket's hold on `repo`'s `number`; one it lacks changes
    /// nothing. Returns whether a hold was removed.
    pub fn clear_external_hold(
        &self,
        id: TicketId,
        repo: &str,
        number: IssueNumber,
    ) -> Result<bool, StoreError> {
        self.ticket(id)?;
        self.note_ticket_action(id, "hold cleared")?;
        let removed = self.conn.execute(
            "DELETE FROM external_holds WHERE ticket_id = ?1 AND repo = ?2 AND number = ?3",
            params![id.0, repo, number.0],
        )?;
        Ok(removed > 0)
    }
}
