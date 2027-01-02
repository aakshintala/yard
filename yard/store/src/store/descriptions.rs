//! The note a ticket's filer gets when the question pass finds its body
//! does not say what goes wrong today or what is different after
//! (`docs/design/descriptions.md`, section 3). The note is written with the
//! pass's `questions.done`, in one transaction, and parks nothing.

use rusqlite::{OptionalExtension, params};
use serde_json::Value;

use super::commitments::YARDD;
use super::{Held, NewPost, ParkRouting, Post, PostKind, Store, StoreError};
use crate::values::ids::{JobId, TicketId, Timestamp};
use crate::values::runner::Slice;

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
    /// is given, `yardd`'s notice holding it to the ticket's filer as
    /// [`ParkRouting::note_to`] gives: it asks the filer to mend the ticket,
    /// so it is a notice in no thread, like a stop's (console-api.md, What
    /// `yardd` posts). Returns the note written: none for a ticket `yardd`
    /// filed.
    pub fn append_held_noting(
        &self,
        held: Held<'_>,
        events: &[(String, Value)],
        note: Option<&str>,
    ) -> Result<Option<Post>, StoreError> {
        self.while_held(held, || self.note_questions(held.ticket, events, note))
    }

    fn note_questions(
        &self,
        ticket: TicketId,
        events: &[(String, Value)],
        note: Option<&str>,
    ) -> Result<Option<Post>, StoreError> {
        for (name, payload) in events {
            self.append_event(ticket, name, payload)?;
        }
        let filer = self.ticket(ticket)?.filed_by;
        let (Some(body), Some(to)) = (note, self.routing.note_to(&filer)) else {
            return Ok(None);
        };
        self.yardd_notice(&NewPost {
            sender: YARDD.to_string(),
            addressee: Some(to),
            kind: PostKind::Post,
            ticket: Some(ticket),
            reply_to: None,
            body: body.to_string(),
        })
        .map(Some)
    }

    /// Accept a questions result only if its start revision still matches.
    /// The comparison, its effects and the pending job end share the claim's
    /// write transaction, so an edit cannot land between the check and write.
    pub fn finish_questions(
        &self,
        held: Held<'_>,
        job: JobId,
        events: &[(String, Value)],
        note: Option<&str>,
        proposal: (&[Slice], u32),
        close: impl FnOnce(&[TicketId]) -> Vec<(String, Value)>,
    ) -> Result<bool, StoreError> {
        self.while_held(held, || {
            let revision: Option<i64> = self
                .conn
                .query_row(
                    "SELECT coalesce(json_extract(payload, '$.revision'), 1) FROM events
                 WHERE ticket_id = ?1 AND json_extract(payload, '$.job') = ?2
                 AND name IN ('job.started', 'job.model_picked') ORDER BY seq DESC LIMIT 1",
                    params![held.ticket.0, job.0],
                    |row| row.get(0),
                )
                .optional()?;
            if revision.unwrap_or(1) < self.ticket(held.ticket)?.revision {
                return Ok(false);
            }
            if proposal.0.is_empty() {
                self.note_questions(held.ticket, events, note)?;
            } else {
                self.file_slices(held.ticket, events, proposal.0, proposal.1, close)?;
            }
            Ok(true)
        })
    }

    /// The missing-part notes sent since `since`, counted per filer as the
    /// ticket stores it (not per addressee), most first: the rounds report's
    /// figure. A `questions.done` that names a missing part on a ticket
    /// `yardd` did not file is one note.
    pub fn description_notes(&self, since: Timestamp) -> Result<Vec<(String, u32)>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT coalesce(t.filed_by, 'unknown'), count(*) FROM events e
             INDEXED BY events_questions_done
             CROSS JOIN tickets t ON t.id = e.ticket_id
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
    fn an_obsolete_questions_split_cannot_close_or_split_the_edited_ticket() {
        use crate::store::TicketEdit;
        use crate::values::runner::{JobKind, JobState, Slice, Usage};
        use std::time::Duration;
        let (store, _) = store();
        let ticket = store.new_ticket(&new_ticket("parent", &[])).unwrap().id;
        let lease = Duration::from_secs(60);
        store.claim(ticket, "lane", lease).unwrap();
        let run = store.start_run(ticket, "test").unwrap();
        let job = store.new_job(run, ticket, JobKind::Questions).unwrap();
        store
            .append_event(
                ticket,
                "job.started",
                &serde_json::json!({"job":job.id,"revision":1}),
            )
            .unwrap();
        store
            .edit_ticket(
                ticket,
                &TicketEdit {
                    at: Some(1),
                    title: Some("new"),
                    body: None,
                    by: "owner",
                    running: false,
                },
            )
            .unwrap();
        store.end_job_with_next_write(
            ticket,
            job.id,
            JobState::Succeeded,
            "done",
            (None, Usage::default()),
        );
        let split = [Slice {
            title: "obsolete slice".into(),
            body: "obsolete".into(),
            leaves: "green".into(),
        }];
        let held = Held {
            ticket,
            holder: "lane",
            lease,
        };
        let accepted = store
            .finish_questions(
                held,
                job.id,
                &[("questions.done".into(), serde_json::json!({}))],
                Some("obsolete note"),
                (&split, 2000),
                |_| vec![("close.requested".into(), serde_json::json!({}))],
            )
            .unwrap();
        assert!(!accepted);
        assert!(!store.is_split_work(ticket).unwrap());
        assert!(!store.close_requested().unwrap().contains(&ticket));
        assert!(
            store
                .last_event_named(ticket, "questions.done")
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store.jobs(ticket).unwrap()[0].state,
            Some(JobState::Succeeded)
        );
    }

    #[test]
    fn a_note_goes_to_a_filer_that_is_a_role_else_to_the_unknown_filer_and_never_for_yardd() {
        let routing = ParkRouting {
            unknown_filer: "switchyard".to_string(),
            roles: ["flywheel", "unknown", "1st", "switchyard"]
                .map(String::from)
                .to_vec(),
            ..crate::store::testing::team()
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
}
