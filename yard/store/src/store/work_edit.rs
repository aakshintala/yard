//! Editing a channel's name, scope and answering role (console-api.md, "Channels"), the
//! event each change writes, and the rule that no two places show the same
//! name. A channel's slug never changes.

use rusqlite::params;
use serde_json::{Map, Value, json};

use super::posts::OWNER;
use super::works::{GENERAL, Work, check_line};
use super::{Store, StoreError};

/// The event one change of a channel writes to `work_events`. Its payload is
/// `{by}` and, for each field the change altered, `name`, `scope` or `answers`:
/// `{old, new}`. Historical events may also name `keeper`.
pub const WORK_EDITED: &str = "work.edited";

/// The places that are no channel and show a name.
const PLACES: [&str; 2] = ["General", "Inbox"];

/// What to change of a channel. A `None` field stays as it is.
#[derive(Debug, Clone, Default)]
pub struct WorkEdit {
    pub name: Option<String>,
    pub scope: Option<String>,
    /// None leaves the role unchanged; Some(None) clears it.
    pub answers: Option<Option<String>>,
}

/// What [`Store::edit_work`] left.
#[derive(Debug, Clone)]
pub struct Edited {
    pub work: Work,
    /// Compatibility response: edits leave no tickets specially counted.
    pub staying: u32,
}

impl Edited {
    /// What the writer is told: how many tickets stay, when any do.
    pub fn text(&self) -> String {
        format!("Channel {} saved", self.work.name)
    }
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

    /// The stored answering role, even if that role is no longer configured.
    pub fn work_answers(&self, slug: &str) -> Result<Option<String>, StoreError> {
        let work = self.work(slug)?;
        Ok(self.conn.query_row(
            "SELECT answers FROM works WHERE id = ?1",
            [work.id],
            |row| row.get(0),
        )?)
    }

    /// Change the channel `slug`. The owner, or admin, changes any; a
    /// configured role changes the name and scope of one it opened. Writes
    /// one [`WORK_EDITED`] event when anything changed, and posts nothing.
    /// Fails for another writer, General, a missing slug, invalid name or
    /// scope, or a name another place shows.
    pub fn edit_work(&self, slug: &str, edit: &WorkEdit, by: &str) -> Result<Edited, StoreError> {
        let owner = by == OWNER || by == super::ADMIN;
        if !owner && !self.is_role(by) {
            return Err(StoreError::Board(format!(
                "{by} may not edit a channel: only the owner, or a role that opened it, may"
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
        if let Some(Some(role)) = &edit.answers
            && !self.is_role(role)
        {
            return Err(StoreError::Board(format!("no role is named {role}")));
        }
        let tx = self.join()?;
        let old = self.work(slug)?;
        if !owner && old.opened_by != by {
            return Err(StoreError::Board(format!(
                "{by} may not edit {slug}: only the owner or {}, who opened it, may",
                old.opened_by
            )));
        }
        let name = edit.name.as_deref().map_or(old.name.as_str(), str::trim);
        let scope = edit.scope.as_deref().map_or(old.scope.as_str(), str::trim);
        // A channel's own name in another case or spacing is its to keep.
        if fold(name) != fold(&old.name) {
            self.check_shown_name(name, Some(old.id))?;
        }
        let old_answers = self.work_answers(slug)?;
        let answers = edit.answers.as_ref().unwrap_or(&old_answers);
        let mut changed = Map::new();
        if answers != &old_answers {
            changed.insert(
                "answers".into(),
                json!({ "old": old_answers, "new": answers }),
            );
        }
        if name != old.name {
            changed.insert("name".into(), json!({ "old": old.name, "new": name }));
        }
        if scope != old.scope {
            changed.insert("scope".into(), json!({ "old": old.scope, "new": scope }));
        }
        if !changed.is_empty() {
            self.conn.execute(
                "UPDATE works SET name = ?2, scope = ?3, answers = ?4 WHERE id = ?1",
                params![old.id, name, scope, answers],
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
        }
        let work = self.work(slug)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(Edited { work, staying: 0 })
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

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::sync::{Arc, mpsc};

    use super::*;
    use crate::store::NewWork;
    use crate::values::clock::fake::FakeClock;
    use crate::values::ids::Timestamp;

    fn new(slug: &str, name: &str) -> NewWork {
        NewWork {
            slug: slug.to_string(),
            name: name.to_string(),
            scope: "Any.".to_string(),
            keeper: None,
            by: OWNER.to_string(),
        }
    }

    fn named(name: &str) -> WorkEdit {
        WorkEdit {
            name: Some(name.to_string()),
            ..WorkEdit::default()
        }
    }

    thread_local! {
        /// Of a racing writer's thread: tells that it waits for the write
        /// lock, and hears when the lock is free.
        static AT_THE_LOCK: RefCell<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>> =
            const { RefCell::new(None) };
    }

    /// SQLite calls this only when the connection finds the write lock taken.
    fn wait_at_the_lock(_: i32) -> bool {
        AT_THE_LOCK.with_borrow(|ends| {
            let (waiting, freed) = ends.as_ref().unwrap();
            let _ = waiting.send(());
            // Ends when the first connection has committed, or its test failed.
            let _ = freed.recv();
        });
        true
    }

    /// `second` runs on its own connection while the first connection holds
    /// an uncommitted edit giving `kiln` the name "Ovens". A check made
    /// before `second` has the write lock reads the store without that name
    /// and lets it through. The first commits only once `second` waits for
    /// the lock, so no sleep orders the two.
    fn refused_while_ovens_is_given(
        test: &str,
        second: impl FnOnce(&Store) -> Result<(), StoreError> + Send + 'static,
    ) {
        let dir = crate::store::testing::TempDir::new("work-edit", test);
        let path = dir.join("yard.db");
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&path, clock.clone()).unwrap();
        store.open_work(&new("kiln", "Kiln")).unwrap();
        store.open_work(&new("attic", "Attic")).unwrap();
        let mut other = Store::open(&path, clock).unwrap();
        let tx = store.transaction().unwrap();
        store.edit_work("kiln", &named("Ovens"), OWNER).unwrap();
        other.conn.busy_handler(Some(wait_at_the_lock)).unwrap();
        let (waiting, at_the_lock) = mpsc::channel();
        let (free, freed) = mpsc::channel();
        let racing = std::thread::spawn(move || {
            AT_THE_LOCK.set(Some((waiting, freed)));
            second(&other)
        });
        at_the_lock
            .recv()
            .expect("the second write did not wait for the first");
        tx.commit().unwrap();
        drop(free);
        let error = racing.join().unwrap().unwrap_err();
        assert!(
            matches!(&error, StoreError::Taken(why) if why == "ovens is already a channel"),
            "{error}"
        );
        let names: Vec<_> = store.works().unwrap().into_iter().map(|w| w.name).collect();
        assert_eq!(names, ["Ovens", "Attic"]);
        assert_eq!(store.work_events().unwrap().len(), 1);
    }

    #[test]
    fn answering_role_edits_are_authorized_recorded_and_omission_preserves_them() {
        let (store, _) = crate::store::testing::store();
        let mut channel = new("kiln", "Kiln");
        channel.by = "flywheel".into();
        store.open_work(&channel).unwrap();
        let set = WorkEdit {
            answers: Some(Some("surveyor".into())),
            ..WorkEdit::default()
        };
        assert!(store.edit_work("kiln", &set, "switchyard").is_err());
        assert!(store.edit_work("kiln", &set, "lane").is_err());
        assert!(
            store
                .edit_work(
                    "kiln",
                    &WorkEdit {
                        answers: Some(Some("unknown".into())),
                        ..WorkEdit::default()
                    },
                    OWNER
                )
                .is_err()
        );
        store.edit_work("kiln", &set, "flywheel").unwrap();
        store.edit_work("kiln", &named("Ovens"), OWNER).unwrap();
        assert_eq!(
            store.work_answers("kiln").unwrap().as_deref(),
            Some("surveyor")
        );
        let events = store.work_events().unwrap();
        assert_eq!(
            events[0].payload["answers"],
            json!({"old": null, "new": "surveyor"})
        );
        store
            .edit_work(
                "kiln",
                &WorkEdit {
                    answers: Some(None),
                    ..WorkEdit::default()
                },
                OWNER,
            )
            .unwrap();
        assert_eq!(store.work_answers("kiln").unwrap(), None);
        assert_eq!(
            store.work_events().unwrap()[2].payload["answers"],
            json!({"old": "surveyor", "new": null})
        );
    }

    #[test]
    fn of_two_edits_at_once_to_one_name_the_second_is_refused() {
        refused_while_ovens_is_given("edits", |store| {
            store.edit_work("attic", &named("ovens"), OWNER).map(drop)
        });
    }

    #[test]
    fn a_channel_opened_during_an_edit_to_its_name_is_refused() {
        refused_while_ovens_is_given("open", |store| {
            store.open_work(&new("fresh", "ovens")).map(drop)
        });
    }
}
