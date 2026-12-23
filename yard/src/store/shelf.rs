//! The channel's shelf (`docs/design/console-api.md`, The channel's shelf,
//! Contract): table `shelf_items`, one row per shelf and `ref`, and the
//! rows `yardd` writes on its own: a `file` row for each file put on a post
//! in a channel's thread, in the post's transaction, and a `ticket` row for
//! a ticket an activation files from a thread, in the filing's transaction.
//! Each row carries the thread's channel (null for General) and its root as
//! `topic`. A Direct conversation (a role's standing topic) is in no
//! channel, so nothing from it is shelved on its own; nor is a post in no
//! thread.
//!
//! A shelf is a channel's (`work`), a role's Direct shelf (`direct`) or
//! General (neither): [`ShelfPlace`].
//!
//! The writes anyone makes, from the console or `yard shelf`: put a
//! ticket or a link on a shelf, pin or unpin an item, remove one.
//!
//! Edit it for: what the shelf holds, how it is read and written. The
//! console's shape of the reads is `crate::service::console::shelf`.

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

/// The shelf a read or a put names. `From<Option<&str>>` reads a slug as
/// that channel's and `None` as General.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShelfPlace<'a> {
    General,
    /// A channel or piece of work, by slug.
    Work(&'a str),
    /// A role's Direct shelf, by the role's name.
    Direct(&'a str),
}

impl<'a> ShelfPlace<'a> {
    /// The row's `work` and `direct` columns.
    fn columns(self) -> (Option<&'a str>, Option<&'a str>) {
        match self {
            ShelfPlace::General => (None, None),
            ShelfPlace::Work(slug) => (Some(slug), None),
            ShelfPlace::Direct(role) => (None, Some(role)),
        }
    }
}

impl<'a> From<Option<&'a str>> for ShelfPlace<'a> {
    fn from(work: Option<&'a str>) -> Self {
        work.map_or(ShelfPlace::General, ShelfPlace::Work)
    }
}

/// What `yard shelf put` and `POST /api/works/{slug}/shelf` put on a shelf.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShelfPut {
    /// A ticket, as written: `t-<n>`.
    Ticket(String),
    /// A link: an http or https URL and its title.
    Link { url: String, title: String },
}

fn refused(code: &'static str, reason: impl Into<String>) -> StoreError {
    StoreError::Shelf {
        code,
        reason: reason.into(),
    }
}

/// Whether `url` is an http or https URL: the scheme, then a host, and no
/// whitespace.
fn web_url(url: &str) -> bool {
    !url.chars().any(char::is_whitespace)
        && url::Url::parse(url).is_ok_and(|parsed| {
            matches!(parsed.scheme(), "http" | "https") && parsed.host().is_some()
        })
}

/// One row of `shelf_items`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShelfItem {
    pub id: i64,
    /// The channel's slug; `None` for General and a Direct shelf.
    pub work: Option<String>,
    /// The role whose Direct shelf holds it; `None` for General and a
    /// channel's shelf.
    pub direct: Option<String>,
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

/// A shelf as a row names it, `(work, direct)`: both `None` for General.
pub type ShelfColumns = (Option<String>, Option<String>);

const COLUMNS: &str = "id, work, kind, ref, title, by, at, topic, pinned_by, pinned_at, direct";

fn row_item(row: &Row<'_>) -> rusqlite::Result<ShelfItem> {
    let kind: String = row.get(2)?;
    Ok(ShelfItem {
        id: row.get(0)?,
        work: row.get(1)?,
        direct: row.get(10)?,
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

    /// Every item on the shelf `place`, oldest first.
    pub fn shelf<'a>(
        &self,
        place: impl Into<ShelfPlace<'a>>,
    ) -> Result<Vec<ShelfItem>, StoreError> {
        let (work, direct) = place.into().columns();
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM shelf_items WHERE work IS ?1 AND direct IS ?2
             ORDER BY at, id"
        ))?;
        let rows = statement.query_map([work, direct], row_item)?;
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

    /// The shelves that hold `ticket`, in the order it was put on them.
    pub fn shelves_of_ticket(&self, ticket: TicketId) -> Result<Vec<ShelfColumns>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT work, direct FROM shelf_items WHERE kind = 'ticket' AND ref = ?1
             ORDER BY at, id",
        )?;
        let rows =
            statement.query_map([ticket.to_string()], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The item `id`; `Shelf` `missing` when no shelf holds it.
    pub fn shelf_item(&self, id: i64) -> Result<ShelfItem, StoreError> {
        self.conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM shelf_items WHERE id = ?1"),
                [id],
                row_item,
            )
            .optional()?
            .ok_or_else(|| refused("missing", format!("no shelf holds item {id}")))
    }

    /// Put a ticket or a link on the shelf `place` as `by`, with no `topic`.
    /// Whether a Direct shelf's role is configured is the caller's to check.
    /// Refused, writing nothing: `work` for a slug no piece of work or
    /// stream has; `ref` for a ticket the store does not
    /// hold or a URL that is not http or https; `title` for a link with a
    /// blank title; `duplicate` for a ticket or URL already on that shelf.
    /// A ticket row takes the ticket's title.
    pub fn put_on_shelf<'a>(
        &self,
        place: impl Into<ShelfPlace<'a>>,
        put: &ShelfPut,
        by: &str,
    ) -> Result<ShelfItem, StoreError> {
        let (work, direct) = place.into().columns();
        if let Some(slug) = work {
            match self.work(slug) {
                Ok(_) => {}
                Err(StoreError::Board(_)) => {
                    return Err(refused(
                        "work",
                        format!("no piece of work or stream has slug {slug}"),
                    ));
                }
                Err(error) => return Err(error),
            }
        }
        let (kind, reference, title) = match put {
            ShelfPut::Ticket(id) => {
                let unknown = || refused("ref", format!("no ticket {id}"));
                let id = id.parse::<TicketId>().map_err(|_| unknown())?;
                let ticket = match self.ticket(id) {
                    Ok(ticket) => ticket,
                    Err(StoreError::NoTicket(_)) => return Err(unknown()),
                    Err(error) => return Err(error),
                };
                (ShelfKind::Ticket, ticket.id.to_string(), ticket.title)
            }
            ShelfPut::Link { url, title } => {
                if title.trim().is_empty() {
                    return Err(refused("title", "a link needs a title"));
                }
                if !web_url(url) {
                    return Err(refused("ref", format!("{url} is not an http or https URL")));
                }
                (ShelfKind::Link, url.clone(), title.clone())
            }
        };
        // One statement: the unique index decides a race, not a lookup.
        let put = self.conn.execute(
            "INSERT OR IGNORE INTO shelf_items (work, kind, ref, title, by, at, direct)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                work,
                kind.word(),
                reference,
                title,
                by,
                self.now().0,
                direct
            ],
        )?;
        if put == 0 {
            let id: i64 = self.conn.query_row(
                "SELECT id FROM shelf_items WHERE work IS ?1 AND direct IS ?2 AND ref = ?3",
                params![work, direct, reference],
                |row| row.get(0),
            )?;
            return Err(refused(
                "duplicate",
                format!("{reference} is on that shelf already, as item {id}"),
            ));
        }
        self.shelf_item(self.conn.last_insert_rowid())
    }

    /// Pin item `id` as `by`, or unpin it. Pinning a pinned item keeps its
    /// first `pinned_by` and `pinned_at`; unpinning an unpinned one changes
    /// nothing. `Shelf` `missing` for an id no shelf holds.
    pub fn pin_shelf_item(&self, id: i64, pinned: bool, by: &str) -> Result<ShelfItem, StoreError> {
        // Guarded updates: a first pin is never overwritten by a racing one.
        match pinned {
            true => self.conn.execute(
                "UPDATE shelf_items SET pinned_by = ?2, pinned_at = ?3
                 WHERE id = ?1 AND pinned_at IS NULL",
                params![id, by, self.now().0],
            )?,
            false => self.conn.execute(
                "UPDATE shelf_items SET pinned_by = NULL, pinned_at = NULL
                 WHERE id = ?1 AND pinned_at IS NOT NULL",
                [id],
            )?,
        };
        self.shelf_item(id)
    }

    /// Take item `id` off its shelf; the row it was. A file stays on its
    /// post. `Shelf` `missing` for an id no shelf holds.
    pub fn remove_shelf_item(&self, id: i64) -> Result<ShelfItem, StoreError> {
        let item = self.shelf_item(id)?;
        let gone = self
            .conn
            .execute("DELETE FROM shelf_items WHERE id = ?1", [id])?;
        match gone {
            0 => Err(refused("missing", format!("no shelf holds item {id}"))),
            _ => Ok(item),
        }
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
            "SELECT id FROM shelf_items WHERE work IS ?1 AND direct IS NULL AND ref = ?2",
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
