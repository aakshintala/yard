//! The note a ticket's filer gets when the question pass finds its body
//! does not say what goes wrong today or what is different after
//! (`docs/design/descriptions.md`, section 3). The note is written with the
//! pass's `questions.done`, in one transaction, and parks nothing.

use rusqlite::params;
use serde_json::Value;

use super::commitments::YARDD;
use super::{Held, NewPost, ParkRouting, Post, PostKind, Store, StoreError};
use crate::types::Timestamp;

impl ParkRouting {
    /// Who the missing-part note of a ticket `filed_by` filed goes to: the
    /// filer when it is a configured role, else `[tickets] unknown_filer`.
    /// `None` for a ticket `yardd` filed: its body is the failure itself.
    pub fn note_to(&self, filed_by: &str) -> Option<String> {
        match filed_by {
            YARDD => None,
            // A role may be named `unknown`; the filer `unknown` is still
            // the stored word for "not known". A post goes only to a name
            // that starts with a letter.
            "unknown" => Some(self.unknown_filer.clone()),
            filer
                if filer.starts_with(|c: char| c.is_ascii_lowercase())
                    && self.roles.iter().any(|role| role == filer) =>
            {
                Some(filer.to_string())
            }
            _ => Some(self.unknown_filer.clone()),
        }
    }
}

impl Store {
    /// [`Store::append_held_all`], and in the same transaction, when `note`
    /// is given, one `note` post from `yardd` holding it, to the ticket's
    /// filer as [`ParkRouting::note_to`] gives. Returns the note written:
    /// none for a ticket `yardd` filed.
    pub fn append_held_noting(
        &self,
        held: Held<'_>,
        events: &[(String, Value)],
        note: Option<&str>,
    ) -> Result<Option<Post>, StoreError> {
        self.while_held(held, || {
            for (name, payload) in events {
                self.append_event(held.ticket, name, payload)?;
            }
            let filer = self.ticket(held.ticket)?.filed_by;
            let (Some(body), Some(to)) = (note, self.routing.note_to(&filer)) else {
                return Ok(None);
            };
            let post = self.new_post(&NewPost {
                sender: YARDD.to_string(),
                addressee: Some(to),
                kind: PostKind::Note,
                ticket: Some(held.ticket),
                reply_to: None,
                body: body.to_string(),
            })?;
            Ok(Some(post))
        })
    }

    /// The missing-part notes sent since `since`, counted per filer as the
    /// ticket stores it (not per addressee), most first: the rounds report's
    /// figure. A `questions.done` that names a missing part on a ticket
    /// `yardd` did not file is one note.
    pub fn description_notes(&self, since: Timestamp) -> Result<Vec<(String, u32)>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT coalesce(t.filed_by, 'unknown'), count(*) FROM events e
             JOIN tickets t ON t.id = e.ticket_id
             WHERE e.name = 'questions.done' AND e.at >= ?1
               AND coalesce(json_extract(e.payload, '$.description'), 'ok') <> 'ok'
               AND coalesce(t.filed_by, 'unknown') <> ?2
             GROUP BY 1 ORDER BY 2 DESC, 1",
        )?;
        let rows = statement
            .query_map(params![since.0, YARDD], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::{new_ticket, store};

    #[test]
    fn a_note_goes_to_a_filer_that_is_a_role_else_to_the_unknown_filer_and_never_for_yardd() {
        let routing = ParkRouting {
            unknown_filer: "switchyard".to_string(),
            roles: ["flywheel", "unknown", "1st", "switchyard"]
                .map(String::from)
                .to_vec(),
            ..ParkRouting::default()
        };
        assert_eq!(routing.note_to("flywheel").as_deref(), Some("flywheel"));
        // A role named `unknown` or `1st` is not written to as a filer:
        // the word is the stored "not known", and a post needs a name that
        // starts with a letter.
        for filer in ["unknown", "1st", "owner", "admin", "designer"] {
            assert_eq!(
                routing.note_to(filer).as_deref(),
                Some("switchyard"),
                "{filer}"
            );
        }
        assert_eq!(routing.note_to("yardd"), None);
    }

    #[test]
    fn a_ticket_records_its_filer_and_one_yardd_files_is_filed_by_yardd() {
        let (store, _) = store();
        let by = store
            .new_ticket_by(Some("surveyor"), &new_ticket("by", &[]))
            .unwrap();
        assert_eq!(store.ticket(by.id).unwrap().filed_by, "surveyor");
        let none = store.new_ticket(&new_ticket("none", &[])).unwrap();
        assert_eq!(none.filed_by, "unknown");
        let filed = store
            .atomically(|| {
                store.file_each(
                    by.id,
                    "flake.filed",
                    "test",
                    &[("t1", new_ticket("flake", &[]))],
                )
            })
            .unwrap();
        assert_eq!(store.ticket(filed[0]).unwrap().filed_by, YARDD);
    }

    #[test]
    fn the_migration_gives_a_ticket_with_no_filer_unknown() {
        use crate::ports::clock::fake::FakeClock;
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        let store = Store {
            conn,
            instance: crate::store::next_instance(),
            clock: std::sync::Arc::new(FakeClock::new(Timestamp(1_000))),
            ending: Default::default(),
            runner_up: std::cell::Cell::new(true),
            keep_hosts: std::cell::Cell::new(false),
            routing: Default::default(),
            hints: Default::default(),
            forms: Default::default(),
            redactor: None,
            held: None,
            only_marked: Default::default(),
            branch_heads: None,
            tools_repo: None,
            last_settings: Default::default(),
            activation: None,
            caller: None,
            caller_job: None,
            once_days: 7,
        };
        let all = super::super::MIGRATIONS;
        let upto = all
            .iter()
            .position(|(name, _)| name.ends_with("_filed_by_unknown"))
            .unwrap();
        store.migrate_with(&all[..upto]).unwrap();
        store
            .conn
            .execute_batch(
                "INSERT INTO tickets (repo, title, body, state, kind, internal, created_at, tier, filed_by) VALUES
                   ('r', 'old', '', 'open', 'task', 0, 1, 'normal', NULL),
                   ('r', 'new', '', 'open', 'task', 0, 1, 'normal', 'flywheel');",
            )
            .unwrap();
        store.migrate().unwrap();
        let filers: Vec<String> = store
            .list_tickets()
            .unwrap()
            .into_iter()
            .map(|t| t.filed_by)
            .collect();
        assert_eq!(filers, ["unknown", "flywheel"]);
    }
}
