//! Named live pages: the definitions roles keep, each owned by one role
//! (`docs/design/pages.md`, "Named pages"). The text is checked before it
//! reaches the store; no query of it is run here and no figure is
//! kept: `yardd` fills a page in memory while someone has it open.
//!
//! Edit it for: what the store keeps of a named page, or who may change one.

use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;

use super::{Store, StoreError};
use crate::values::ids::Timestamp;

/// The longest page name, in bytes.
pub const PAGE_NAME_MAX_BYTES: usize = 64;

/// The caller that may remove any role's page.
const ADMIN: &str = "admin";

/// A named page without its definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LivePage {
    pub name: String,
    /// The role that owns it.
    pub role: String,
    /// 1 when added, and one more each time it is replaced.
    pub revision: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

fn from_row(row: &Row<'_>) -> rusqlite::Result<LivePage> {
    Ok(LivePage {
        name: row.get(0)?,
        role: row.get(1)?,
        revision: row.get(2)?,
        created_at: Timestamp(row.get(3)?),
        updated_at: Timestamp(row.get(4)?),
    })
}

/// A page name is `[a-z][a-z0-9-]*`, of at most [`PAGE_NAME_MAX_BYTES`].
fn check_name(name: &str) -> Result<(), StoreError> {
    let starts = name.starts_with(|c: char| c.is_ascii_lowercase());
    let rest = name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    match starts && rest && name.len() <= PAGE_NAME_MAX_BYTES {
        true => Ok(()),
        false => Err(StoreError::LivePage(format!(
            "page name {name:?} is not [a-z][a-z0-9-]* of at most {PAGE_NAME_MAX_BYTES} bytes"
        ))),
    }
}

impl Store {
    /// Keep `page`, already checked, as `name` for the role `by`: add it, or
    /// replace it when `by` owns it. Refused, writing nothing, for a caller
    /// that is no configured role and for a name another role owns.
    pub fn put_live_page(&self, name: &str, page: &str, by: &str) -> Result<LivePage, StoreError> {
        check_name(name)?;
        if !self.is_role(by) {
            return Err(StoreError::LivePage(format!(
                "{by} may not keep a page: only a configured role may"
            )));
        }
        self.joined(|| {
            if let Some(kept) = self.live_page_row(name)?
                && kept.role != by
            {
                return Err(StoreError::LivePage(format!(
                    "page {name} belongs to {}: {by} may not replace it",
                    kept.role
                )));
            }
            let now = self.now().0;
            self.conn.execute(
                "INSERT INTO live_pages (name, role, page, revision, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 1, ?4, ?4)
                 ON CONFLICT (name) DO UPDATE SET
                     page = excluded.page,
                     revision = revision + 1,
                     updated_at = excluded.updated_at",
                params![name, by, page, now],
            )?;
            self.live_page_row(name)?.ok_or_else(|| missing(name))
        })
    }

    /// Remove the page `name`: its own role may, while configured, and admin
    /// may remove any. Returns what was removed.
    pub fn remove_live_page(&self, name: &str, by: &str) -> Result<LivePage, StoreError> {
        self.joined(|| {
            let kept = self.live_page_row(name)?.ok_or_else(|| missing(name))?;
            if by != ADMIN && !(kept.role == by && self.is_role(by)) {
                return Err(StoreError::LivePage(format!(
                    "page {name} belongs to {}: {by} may not remove it",
                    kept.role
                )));
            }
            self.conn
                .execute("DELETE FROM live_pages WHERE name = ?1", [name])?;
            Ok(kept)
        })
    }

    /// Every named page by name, without its definition.
    pub fn live_pages(&self) -> Result<Vec<LivePage>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT name, role, revision, created_at, updated_at FROM live_pages ORDER BY name",
        )?;
        let rows = statement.query_map([], from_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The definition kept as `name`, as its role sent it.
    pub fn live_page_definition(&self, name: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT page FROM live_pages WHERE name = ?1",
                [name],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The page `name` with its definition, read together, so the two are of
    /// one revision.
    pub fn live_page(&self, name: &str) -> Result<Option<(LivePage, String)>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT name, role, revision, created_at, updated_at, page
                 FROM live_pages WHERE name = ?1",
                [name],
                |row| Ok((from_row(row)?, row.get(5)?)),
            )
            .optional()?)
    }

    fn live_page_row(&self, name: &str) -> Result<Option<LivePage>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT name, role, revision, created_at, updated_at
                 FROM live_pages WHERE name = ?1",
                [name],
                from_row,
            )
            .optional()?)
    }
}

fn missing(name: &str) -> StoreError {
    StoreError::LivePage(format!("no page is named {name:?}"))
}
