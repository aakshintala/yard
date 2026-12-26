//! Which shelf a thread's items are on (`docs/design/console-api.md`, The
//! channel's shelf, D-1508-1): its channel's, a role's Direct shelf when
//! that role's Direct view shows it, else General. The rows that move when a
//! thread is placed, and the one merge rule for a ref that shelf holds
//! already (D-1565-1). And the data step of migration
//! `202612232000_shelf_direct_fill`, which puts what Direct already held on
//! its shelves.
//!
//! Edit it for: which shelf a thread's items go to, and how rows move.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};

use super::{COLUMNS, ShelfColumns, ShelfItem, ShelfKind, ShelfPlace, row_item};
use crate::store::{OWNER, Store, StoreError, direct_by_subscribers};
use crate::types::{TicketId, Timestamp};

/// The shelf the columns of a row name.
pub(super) fn place_of((work, direct): &ShelfColumns) -> ShelfPlace<'_> {
    match (work, direct) {
        (Some(slug), _) => ShelfPlace::Work(slug),
        (None, Some(role)) => ShelfPlace::Direct(role),
        (None, None) => ShelfPlace::General,
    }
}

impl Store {
    /// The shelf of the thread of root `root`, by the place it has now.
    fn thread_shelf(&self, root: i64) -> Result<ShelfColumns, StoreError> {
        self.shelf_of(root, |name| self.had_conversation(name))
    }

    /// [`Store::thread_shelf`], with `had` telling whether a name that is no
    /// configured role had a Direct conversation.
    fn shelf_of(
        &self,
        root: i64,
        had: impl Fn(&str) -> Result<bool, StoreError>,
    ) -> Result<ShelfColumns, StoreError> {
        if let Some(work) = self.work_of(root)? {
            return Ok((Some(work.slug), None));
        }
        if let Some(role) = self.split_direct_role(root)? {
            return Ok((None, Some(role)));
        }
        let subscribers: Vec<String> = self
            .subscriptions(root)?
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        for name in subscribers.iter().filter(|name| *name != OWNER) {
            // A retired role is known by its old conversation.
            if (self.is_role(name) || had(name)?)
                && direct_by_subscribers(
                    true,
                    &subscribers,
                    self.is_triage_note(root)?,
                    &self.post(root)?.tags,
                    name,
                )
            {
                return Ok((None, Some(name.clone())));
            }
        }
        Ok((None, None))
    }

    /// The `topic` a row from post `post` records and the shelf it goes to,
    /// or `None` when the post is in no thread.
    pub(super) fn post_shelf(&self, post: i64) -> Result<Option<(i64, ShelfColumns)>, StoreError> {
        let root = match self.topic_root(post) {
            Ok(root) => root.id,
            Err(StoreError::NotInTopic(_) | StoreError::NoPost(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        Ok(Some((root, self.thread_shelf(root)?)))
    }

    /// The shelf before the Direct move, used only by shelf fill.
    fn migration_thread_shelf(&self, root: i64) -> Result<ShelfColumns, StoreError> {
        match self.migration_standing_role(root)? {
            Some(role) => Ok((None, Some(role))),
            // `moved_conversations` does not exist yet: the old table says.
            None => self.shelf_of(root, |name| self.migration_had_conversation(name)),
        }
    }

    fn migration_post_shelf(&self, post: i64) -> Result<Option<(i64, ShelfColumns)>, StoreError> {
        if let Some((root, top)) = self.migration_standing_top(post)? {
            return Ok(Some((top, self.migration_thread_shelf(root)?)));
        }
        let root = match self.topic_root(post) {
            Ok(root) => root.id,
            Err(StoreError::NotInTopic(_) | StoreError::NoPost(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        Ok(Some((root, self.migration_thread_shelf(root)?)))
    }

    /// [`Store::post_shelf`] of the post or topic that is the subject of
    /// activation `activation`, if its subject is one.
    pub(super) fn filed_from(
        &self,
        activation: i64,
    ) -> Result<Option<(i64, ShelfColumns)>, StoreError> {
        self.filed_from_layout(activation, false)
    }

    fn filed_from_layout(
        &self,
        activation: i64,
        migrating: bool,
    ) -> Result<Option<(i64, ShelfColumns)>, StoreError> {
        let subject: Option<(String, Option<String>)> = self
            .conn
            .query_row(
                "SELECT subject_kind, subject_id FROM activations WHERE id = ?1",
                [activation],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match subject {
            Some((kind, Some(id))) if kind == "post" || kind == "topic" => match id.parse() {
                Ok(post) if migrating => self.migration_post_shelf(post),
                Ok(post) => self.post_shelf(post),
                Err(_) => Ok(None),
            },
            _ => Ok(None),
        }
    }

    /// Move every row whose `topic` is `root`, from whichever shelf, to the
    /// shelf of the thread's place. For the placing's transaction.
    pub(in crate::store) fn move_topic_shelf(&self, root: i64) -> Result<(), StoreError> {
        let rows = self.rows_where("topic = ?1", [root])?;
        self.merge_onto(rows, &self.thread_shelf(root)?)
    }

    fn rows_where(
        &self,
        clause: &str,
        with: impl rusqlite::Params,
    ) -> Result<Vec<ShelfItem>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM shelf_items WHERE {clause} ORDER BY at, id"
        ))?;
        let rows = statement.query_map(with, row_item)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Put `rows`, oldest first, on the shelf `to`, one row per ref: the
    /// shelf's own row stays, or with none the oldest of `rows`, and keeps
    /// its id, `by`, `at`, `topic` and pin. With no pin it takes the
    /// earliest of the others'. The others are deleted. A row already on
    /// `to` is left as it is.
    fn merge_onto(&self, rows: Vec<ShelfItem>, to: &ShelfColumns) -> Result<(), StoreError> {
        let mut by_ref: BTreeMap<String, Vec<ShelfItem>> = BTreeMap::new();
        for row in rows {
            if (&row.work, &row.direct) != (&to.0, &to.1) {
                by_ref.entry(row.reference.clone()).or_default().push(row);
            }
        }
        for (reference, mut incoming) in by_ref {
            let own: Option<i64> = self
                .conn
                .query_row(
                    "SELECT id FROM shelf_items WHERE work IS ?1 AND direct IS ?2 AND ref = ?3",
                    params![to.0, to.1, reference],
                    |row| row.get(0),
                )
                .optional()?;
            let stays = match own {
                Some(id) => self.shelf_item(id)?,
                None => incoming.remove(0),
            };
            let pin = std::iter::once(&stays)
                .chain(incoming.iter().filter(|_| stays.pinned_at.is_none()))
                .filter_map(|row| Some((row.pinned_at?, row.pinned_by.clone())))
                .min_by_key(|(at, _)| *at);
            // First, so the unique index takes the one that stays.
            for row in &incoming {
                self.conn
                    .execute("DELETE FROM shelf_items WHERE id = ?1", [row.id])?;
            }
            let (pinned_at, pinned_by) = pin.map(|(at, by)| (at.0, by)).unzip();
            self.conn.execute(
                "UPDATE shelf_items SET work = ?2, direct = ?3, pinned_by = ?4, pinned_at = ?5
                 WHERE id = ?1",
                params![stays.id, to.0, to.1, pinned_by.flatten(), pinned_at],
            )?;
        }
        Ok(())
    }

    /// Put on each role's Direct shelf what Direct held before anything was
    /// shelved there: first the General rows of threads a Direct view shows
    /// move to it, then each file on a post in Direct and each ticket filed
    /// from one gets its row, unless the shelf has it. A retired role's too.
    /// Channel rows, and rows put by hand, which record no thread, stay.
    /// Changes nothing when run again. For the migration's transaction.
    pub(in crate::store) fn fill_direct_shelves(&self) -> Result<(), StoreError> {
        for row in self.rows_where("work IS NULL AND direct IS NULL AND topic IS NOT NULL", [])? {
            let Some(topic) = row.topic else { continue };
            let shelf = self.migration_thread_shelf(topic)?;
            if shelf.1.is_some() {
                self.merge_onto(vec![row], &shelf)?;
            }
        }
        let files: Vec<(i64, String, i64, String, i64)> = self
            .conn
            .prepare(
                "SELECT f.id, f.name, p.id, p.sender, p.at
                 FROM files f JOIN posts p ON p.id = f.post ORDER BY f.id",
            )?
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        for (file, name, post, by, at) in files {
            if let Some((topic, shelf @ (_, Some(_)))) = self.migration_post_shelf(post)? {
                self.shelve_at(
                    place_of(&shelf),
                    ShelfKind::File,
                    &file.to_string(),
                    &name,
                    (&by, Timestamp(at)),
                    Some(topic),
                )?;
            }
        }
        let filed: Vec<(i64, i64)> = self
            .conn
            .prepare("SELECT id, activation FROM tickets WHERE activation IS NOT NULL ORDER BY id")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        for (id, activation) in filed {
            if let Some((topic, shelf @ (_, Some(_)))) = self.filed_from_layout(activation, true)? {
                let ticket = self.ticket(TicketId(id))?;
                self.shelve_at(
                    place_of(&shelf),
                    ShelfKind::Ticket,
                    &ticket.id.to_string(),
                    &ticket.title,
                    (&ticket.filed_by, ticket.created_at),
                    Some(topic),
                )?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
