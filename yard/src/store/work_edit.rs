//! Editing a channel (console-api.md, "Channels"): its name, scope and
//! keeper, the event each change writes, and the rule that no two places
//! show the same name. A channel's slug never changes.

use rusqlite::params;
use serde_json::{Map, Value, json};

use super::posts::OWNER;
use super::works::{GENERAL, Work, check_line};
use super::{Store, StoreError};

/// The event one change of a channel writes to `work_events`. Its payload is
/// `{by}` and, for each field the change altered, `name`, `scope` or
/// `keeper`: `{old, new}`. A keeper that is not there is `null`.
pub const WORK_EDITED: &str = "work.edited";

/// The places that are no channel and show a name.
const PLACES: [&str; 2] = ["General", "Inbox"];

/// What to change of a channel. A `None` field stays as it is; a keeper of
/// `Some(None)` removes the keeper.
#[derive(Debug, Clone, Default)]
pub struct WorkEdit {
    pub name: Option<String>,
    pub scope: Option<String>,
    pub keeper: Option<Option<String>>,
}

/// What [`Store::edit_work`] left.
#[derive(Debug, Clone)]
pub struct Edited {
    pub work: Work,
    /// The tickets in a channel this edit gave its first keeper: they stay.
    pub staying: u32,
}

/// A row of `work_events`.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkEvent {
    pub slug: String,
    pub name: String,
    pub payload: Value,
}

/// A shown name as two are compared: case and outer spaces aside, a run of
/// spaces as one.
fn fold(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

impl Store {
    /// Refuse `name` when General, Inbox or a channel other than `own`,
    /// hidden ones included, shows it. For the transaction of the write that
    /// gives the name.
    pub(super) fn check_shown_name(&self, name: &str, own: Option<i64>) -> Result<(), StoreError> {
        let folded = fold(name);
        let name = name.trim();
        if PLACES.iter().any(|place| fold(place) == folded) {
            return Err(StoreError::Taken(format!(
                "{name} is already a place in Yard"
            )));
        }
        let taken = self
            .works()?
            .iter()
            .any(|work| own != Some(work.id) && fold(&work.name) == folded);
        match taken {
            true => Err(StoreError::Taken(format!("{name} is already a channel"))),
            false => Ok(()),
        }
    }

    /// Change the channel `slug`. Only the owner, or admin, may. Writes one
    /// [`WORK_EDITED`] event when anything changed, and posts nothing. Fails,
    /// writing nothing, on General, a slug no channel has, a bad name or
    /// scope, a keeper that is no configured role, and a name another place
    /// shows.
    pub fn edit_work(&self, slug: &str, edit: &WorkEdit, by: &str) -> Result<Edited, StoreError> {
        if by != OWNER && by != super::ADMIN {
            return Err(StoreError::Board(format!(
                "{by} may not edit a channel: only the owner may"
            )));
        }
        if slug == GENERAL {
            return Err(StoreError::Board("General cannot be edited".into()));
        }
        if let Some(name) = &edit.name {
            check_line("name", name)?;
        }
        if let Some(scope) = &edit.scope {
            check_line("scope", scope)?;
        }
        if let Some(Some(keeper)) = &edit.keeper
            && !self.is_role(keeper)
        {
            return Err(StoreError::Board(format!(
                "keeper {keeper} is not a configured role"
            )));
        }
        let tx = self.join()?;
        let old = self.work(slug)?;
        let name = edit.name.as_deref().map_or(old.name.as_str(), str::trim);
        let scope = edit.scope.as_deref().map_or(old.scope.as_str(), str::trim);
        let keeper = edit.keeper.clone().unwrap_or_else(|| old.keeper.clone());
        // A channel's own name in another case or spacing is its to keep.
        if fold(name) != fold(&old.name) {
            self.check_shown_name(name, Some(old.id))?;
        }
        let mut changed = Map::new();
        if name != old.name {
            changed.insert("name".into(), json!({ "old": old.name, "new": name }));
        }
        if scope != old.scope {
            changed.insert("scope".into(), json!({ "old": old.scope, "new": scope }));
        }
        if keeper != old.keeper {
            changed.insert("keeper".into(), json!({ "old": old.keeper, "new": keeper }));
        }
        let mut staying = 0;
        if !changed.is_empty() {
            self.conn.execute(
                "UPDATE works SET name = ?2, scope = ?3, keeper = ?4 WHERE id = ?1",
                params![old.id, name, scope, keeper],
            )?;
            changed.insert("by".into(), by.into());
            self.conn.execute(
                "INSERT INTO work_events (work, name, payload, at) VALUES (?1, ?2, ?3, ?4)",
                params![
                    old.id,
                    WORK_EDITED,
                    Value::Object(changed).to_string(),
                    self.now().0
                ],
            )?;
            if old.keeper.is_none() && keeper.is_some() {
                staying = self.conn.query_row(
                    "SELECT COUNT(*) FROM tickets WHERE work = ?1",
                    [old.id],
                    |row| row.get(0),
                )?;
            }
        }
        let work = self.work(slug)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(Edited { work, staying })
    }

    /// Every channel change recorded, oldest first.
    pub fn work_events(&self) -> Result<Vec<WorkEvent>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT w.slug, e.name, e.payload FROM work_events e
             JOIN works w ON w.id = e.work ORDER BY e.seq",
        )?;
        let rows = statement.query_map([], |row| {
            let payload: String = row.get(2)?;
            Ok((row.get(0)?, row.get(1)?, payload))
        })?;
        rows.map(|row| {
            let (slug, name, payload) = row?;
            Ok(WorkEvent {
                slug,
                name,
                payload: serde_json::from_str(&payload).unwrap_or(Value::Null),
            })
        })
        .collect()
    }
}
