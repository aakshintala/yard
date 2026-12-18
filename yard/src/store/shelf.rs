//! The channel's shelf (`docs/design/console-api.md`, The channel's shelf,
//! Contract): table `shelf_items`, one row per `work` and `ref`, and the
//! rows `yardd` writes on its own: a `file` row for each file put on a post
//! in a channel's thread, in the post's transaction, and a `ticket` row for
//! a ticket an activation files from a thread, in the filing's transaction.
//! Each row carries the thread's channel (null for General) and its root as
//! `topic`. A Direct conversation (a role's standing topic) is in no
//! channel, so nothing from it is shelved; nor is a post in no thread.
//!
//! Edit it for: what the shelf holds and how it is read. The console's
//! shape of the reads is `crate::service::console::shelf`.

use rusqlite::{OptionalExtension, Row, params};

use super::{Store, StoreError, Ticket};
use crate::types::{TicketId, Timestamp};

/// The kind of a shelf item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShelfKind {
    File,
    Ticket,
    Link,
}

impl ShelfKind {
    pub fn word(self) -> &'static str {
        match self {
            ShelfKind::File => "file",
            ShelfKind::Ticket => "ticket",
            ShelfKind::Link => "link",
        }
    }

    fn parse(word: &str) -> Option<ShelfKind> {
        match word {
            "file" => Some(ShelfKind::File),
            "ticket" => Some(ShelfKind::Ticket),
            "link" => Some(ShelfKind::Link),
            _ => None,
        }
    }
}

/// One row of `shelf_items`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShelfItem {
    pub id: i64,
    /// The channel's slug; `None` for General.
    pub work: Option<String>,
    pub kind: ShelfKind,
    /// The file id, the ticket id (`t-<n>`) or the URL.
    pub reference: String,
    pub title: String,
    pub by: String,
    pub at: Timestamp,
    /// The root of the thread it came from.
    pub topic: Option<i64>,
    pub pinned_by: Option<String>,
    pub pinned_at: Option<Timestamp>,
}

const COLUMNS: &str = "id, work, kind, ref, title, by, at, topic, pinned_by, pinned_at";

fn row_item(row: &Row<'_>) -> rusqlite::Result<ShelfItem> {
    let kind: String = row.get(2)?;
    Ok(ShelfItem {
        id: row.get(0)?,
        work: row.get(1)?,
        kind: ShelfKind::parse(&kind).ok_or_else(|| {
            rusqlite::Error::FromSqlConversionFailure(
                2,
                rusqlite::types::Type::Text,
                format!("unknown shelf kind {kind}").into(),
            )
        })?,
        reference: row.get(3)?,
        title: row.get(4)?,
        by: row.get(5)?,
        at: Timestamp(row.get(6)?),
        topic: row.get(7)?,
        pinned_by: row.get(8)?,
        pinned_at: row.get::<_, Option<i64>>(9)?.map(Timestamp),
    })
}

impl Store {
    /// The thread `post` is in and that thread's channel (`None` for
    /// General), or `None` when the post is in no thread or in a Direct
    /// conversation, which no shelf takes from.
    fn shelf_place(&self, post: i64) -> Result<Option<(i64, Option<String>)>, StoreError> {
        let root = match self.topic_root(post) {
            Ok(root) => root.id,
            Err(StoreError::NotInTopic(_) | StoreError::NoPost(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        if self.is_standing_topic(root)? {
            return Ok(None);
        }
        let work = self.work_of(root)?.map(|work| work.slug);
        Ok(Some((root, work)))
    }

    /// Put a row on the shelf of `work`, unless one with `reference` is
    /// there already. For the caller's transaction.
    fn shelve(
        &self,
        work: Option<&str>,
        kind: ShelfKind,
        reference: &str,
        title: &str,
        by: &str,
        topic: Option<i64>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT OR IGNORE INTO shelf_items (work, kind, ref, title, by, at, topic)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![work, kind.word(), reference, title, by, self.now().0, topic],
        )?;
        Ok(())
    }

    /// The `file` row for file `file`, named `name`, that `by` put on post
    /// `post`: on the shelf of the post's thread's channel. For the post's
    /// transaction.
    pub(super) fn shelve_file(
        &self,
        post: i64,
        file: i64,
        name: &str,
        by: &str,
    ) -> Result<(), StoreError> {
        let Some((root, work)) = self.shelf_place(post)? else {
            return Ok(());
        };
        self.shelve(
            work.as_deref(),
            ShelfKind::File,
            &file.to_string(),
            name,
            by,
            Some(root),
        )
    }

    /// The `ticket` row for `ticket`, filed by activation `activation`, when
    /// that activation's subject is a post or topic in a channel's thread.
    /// For the filing's transaction.
    pub(super) fn shelve_filed_ticket(
        &self,
        ticket: &Ticket,
        activation: i64,
    ) -> Result<(), StoreError> {
        let subject: Option<(String, Option<String>)> = self
            .conn
            .query_row(
                "SELECT subject_kind, subject_id FROM activations WHERE id = ?1",
                [activation],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let post = match subject {
            Some((kind, Some(id))) if kind == "post" || kind == "topic" => id.parse::<i64>().ok(),
            _ => None,
        };
        let Some(post) = post else {
            return Ok(());
        };
        let Some((root, work)) = self.shelf_place(post)? else {
            return Ok(());
        };
        self.shelve(
            work.as_deref(),
            ShelfKind::Ticket,
            &ticket.id.to_string(),
            &ticket.title,
            &ticket.filed_by,
            Some(root),
        )
    }

    /// Every item on the shelf of `work` (`None` for General), oldest
    /// first.
    pub fn shelf(&self, work: Option<&str>) -> Result<Vec<ShelfItem>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM shelf_items WHERE work IS ?1 ORDER BY at, id"
        ))?;
        let rows = statement.query_map([work], row_item)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The items that came from the thread of root `root`, oldest first.
    pub fn shelf_of_topic(&self, root: i64) -> Result<Vec<ShelfItem>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM shelf_items WHERE topic = ?1 ORDER BY at, id"
        ))?;
        let rows = statement.query_map([root], row_item)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The channels whose shelves hold `ticket` (`None` for General), in
    /// the order it was put on them.
    pub fn shelves_of_ticket(&self, ticket: TicketId) -> Result<Vec<Option<String>>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT work FROM shelf_items WHERE kind = 'ticket' AND ref = ?1 ORDER BY at, id",
        )?;
        let rows = statement.query_map([ticket.to_string()], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// For tests until the shelf writes land (t-1041's second slice): an
    /// item put on the shelf of `work` by `by`, pinned by `by` when `pinned`.
    /// Its id.
    #[cfg(test)]
    pub(crate) fn shelve_for_test(
        &self,
        work: Option<&str>,
        (kind, reference, title): (ShelfKind, &str, &str),
        by: &str,
        pinned: bool,
    ) -> Result<i64, StoreError> {
        self.shelve(work, kind, reference, title, by, None)?;
        let id = self.conn.query_row(
            "SELECT id FROM shelf_items WHERE work IS ?1 AND ref = ?2",
            params![work, reference],
            |row| row.get(0),
        )?;
        if pinned {
            self.conn.execute(
                "UPDATE shelf_items SET pinned_by = ?2, pinned_at = ?3 WHERE id = ?1",
                params![id, by, self.now().0],
            )?;
        }
        Ok(id)
    }
}

#[cfg(test)]
#[path = "shelf/tests.rs"]
mod tests;
