//! A ticket's comment thread (console-api.md, Comments on a ticket): which
//! Direct thread is the ticket's, one per ticket. Edited for how that thread
//! is recorded, addressed and counted.

use rusqlite::{OptionalExtension, params};

use super::posts::TITLE_MAX;
use super::{Store, StoreError};
use crate::values::ids::TicketId;

impl Store {
    /// The role of `repo`, the config's `[repos.<name>] role`: whom a
    /// comment on its tickets goes to. None for a repo that is not
    /// configured.
    pub fn comment_role(&self, repo: &str) -> Option<&str> {
        self.routing.repo_roles.get(repo).map(String::as_str)
    }

    /// The root of `ticket`'s comment thread, once a comment has opened it.
    pub fn comment_thread(&self, ticket: TicketId) -> Result<Option<i64>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT root FROM ticket_comments WHERE ticket = ?1",
                [ticket.0],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Record the root post `root` as `ticket`'s comment thread: a Direct
    /// thread with `role`, titled `t-<n>: <ticket title>`. For the
    /// transaction that wrote `root`.
    pub fn open_comment_thread(
        &self,
        ticket: TicketId,
        root: i64,
        role: &str,
    ) -> Result<(), StoreError> {
        let mut title = format!("{ticket}: {}", self.ticket(ticket)?.title);
        title = self.redacted(&title)?;
        let mut end = title.len().min(TITLE_MAX);
        while !title.is_char_boundary(end) {
            end -= 1;
        }
        title.truncate(end);
        self.conn.execute(
            "INSERT INTO ticket_comments (ticket, root) VALUES (?1, ?2)",
            params![ticket.0, root],
        )?;
        self.conn.execute(
            "UPDATE posts SET title = ?2 WHERE id = ?1",
            params![root, title],
        )?;
        self.address_comment_thread(root, role)
    }

    /// Make the comment thread `root` one with `role`. A role it was with
    /// before, the repo's role until it changed, is unsubscribed, so a later
    /// comment does not start it. For the caller's transaction.
    pub fn address_comment_thread(&self, root: i64, role: &str) -> Result<(), StoreError> {
        let was: Option<String> = self
            .conn
            .query_row(
                "SELECT role FROM direct_splits WHERE root = ?1",
                [root],
                |row| row.get(0),
            )
            .optional()?;
        if was.as_deref() == Some(role) {
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO direct_splits (root, role) VALUES (?1, ?2)
             ON CONFLICT (root) DO UPDATE SET role = excluded.role",
            params![root, role],
        )?;
        // A thread moved to a channel is in no Direct list.
        self.conn.execute(
            "UPDATE topic_last SET direct_role = ?2 WHERE root = ?1 AND work IS NULL",
            params![root, role],
        )?;
        if let Some(was) = was {
            if self.is_role(&was) {
                self.unsubscribe_topic(root, &was)?;
            }
            self.subscribe_topic(root, role)?;
        }
        Ok(())
    }

    /// How many posts the thread `root` holds, `yardd`'s events aside.
    pub fn comment_count(&self, root: i64) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM posts WHERE (id = ?1 OR topic = ?1) AND kind <> 'event'",
            [root],
            |row| row.get(0),
        )?)
    }
}
