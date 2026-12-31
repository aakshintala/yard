//! The journal: short lines a role's session writes as it goes, each stamped
//! with the role, the activation, the session, its ticket or topic and the
//! time (`docs/design/roles.md`, section 10; ticket R14). A line wakes
//! nobody, is not a post and writes no event. A later line of the same role
//! closes one with `--closes`; a closed line leaves every brief and stays
//! readable (D-205-1).
//!
//! Holds: Journal lines (`J-<n>`): add from an activation, stamped with role,
//! activation, session, ticket or topic and time, or by the chief outside one,
//! stamped with role and time; close by a later line; read by the line's own
//! role, the owner or admin.
//!
//! Edit it for: What a journal line holds and who reads it
//! (`docs/design/roles.md`, section 10).

use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;

use super::{Store, StoreError, SubjectKind};
use crate::values::ids::{TicketId, Timestamp};

/// The most bytes a line may hold.
pub(crate) const JOURNAL_TEXT_MAX: usize = 400;

/// A `journal` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct JournalLine {
    pub(crate) id: i64,
    pub(crate) role: String,
    /// None for a line the chief wrote outside any activation.
    pub(crate) activation: Option<i64>,
    /// The session it was written on: `ticket:<id>`, `topic:<root>`,
    /// `post:<id>` or `activation:<id>`; None with no activation.
    pub(crate) session_id: Option<String>,
    pub(crate) ticket: Option<TicketId>,
    pub(crate) topic: Option<i64>,
    pub(crate) text: String,
    pub(crate) at: Timestamp,
    /// The line that closed this one; None while it is open.
    pub(crate) closed_by: Option<i64>,
}

impl JournalLine {
    /// `J-<id>`.
    pub(crate) fn name(&self) -> String {
        format!("J-{}", self.id)
    }

    /// ` A-<n> <session>`, what leads to the line's source; empty for a
    /// line written outside any activation.
    pub(crate) fn source(&self) -> String {
        match (self.activation, &self.session_id) {
            (Some(activation), Some(session)) => format!(" A-{activation} {session}"),
            _ => String::new(),
        }
    }
}

/// What `yard journal list` reads.
#[derive(Debug, Clone, Default)]
pub(crate) struct JournalFilter {
    pub(crate) role: Option<String>,
    pub(crate) ticket: Option<TicketId>,
    pub(crate) session: Option<String>,
    /// Lines written at or after this time.
    pub(crate) since: Option<Timestamp>,
    /// Closed lines too.
    pub(crate) all: bool,
}

const COLUMNS: &str = "id, role, activation, session_id, ticket, topic, text, at, closed_by";

fn row_line(row: &Row<'_>) -> rusqlite::Result<JournalLine> {
    Ok(JournalLine {
        id: row.get(0)?,
        role: row.get(1)?,
        activation: row.get(2)?,
        session_id: row.get(3)?,
        ticket: row.get::<_, Option<i64>>(4)?.map(TicketId),
        topic: row.get(5)?,
        text: row.get(6)?,
        at: Timestamp(row.get(7)?),
        closed_by: row.get(8)?,
    })
}

/// The session a subject's activations share, by the table of section 10,
/// when it has one beyond the activation itself: the ticket, else the
/// topic, else the post.
pub(crate) fn session_of(
    ticket: Option<TicketId>,
    kind: SubjectKind,
    id: Option<i64>,
) -> Option<String> {
    match (ticket, kind, id) {
        (Some(ticket), _, _) => Some(format!("ticket:{}", ticket.0)),
        (None, SubjectKind::Topic, Some(id)) => Some(format!("topic:{id}")),
        (None, SubjectKind::Post, Some(id)) => Some(format!("post:{id}")),
        _ => None,
    }
}

impl Store {
    /// The store knowing which role is the chief (`chief = true`), the one
    /// caller that writes a journal line outside an activation.
    pub(crate) fn with_chief(mut self, chief: Option<&str>) -> Store {
        self.chief = chief.map(str::to_string);
        self
    }

    /// The ticket whose id `text` opens with, when there is one.
    fn opening_ticket(&self, text: &str) -> Result<Option<TicketId>, StoreError> {
        let digits = text.trim_start().strip_prefix("t-").map(|rest| {
            rest.split(|letter: char| !letter.is_ascii_digit())
                .next()
                .unwrap_or_default()
        });
        let Some(id) = digits.and_then(|digits| format!("t-{digits}").parse().ok()) else {
            return Ok(None);
        };
        let TicketId(number) = id;
        let known: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM tickets WHERE id = ?1)",
            [number],
            |row| row.get(0),
        )?;
        Ok(known.then_some(id))
    }

    /// Write a journal line for the activation whose token made the call
    /// ([`Store::with_activation`]), stamped from its row; or, outside any
    /// activation, for the chief calling with its role token, stamped with
    /// its role and the time. `closes` names an open line of the same role,
    /// which this line closes in the same transaction. Refused, writing
    /// nothing, for any other caller with no activation, on a blank text or
    /// one over [`JOURNAL_TEXT_MAX`] bytes, and when `closes` names a line
    /// that does not exist, is another role's or is already closed.
    pub(crate) fn add_journal(
        &self,
        text: &str,
        closes: Option<i64>,
    ) -> Result<JournalLine, StoreError> {
        let chief = self
            .chief
            .as_ref()
            .filter(|chief| self.caller.as_ref() == Some(*chief));
        let (activation, role) = match (&self.activation, chief) {
            (Some((activation, role)), _) => (Some(*activation), role.clone()),
            (None, Some(chief)) => (None, chief.clone()),
            (None, None) => {
                return Err(StoreError::Journal(
                    "yard journal add runs only from an activation: it needs the activation's own token"
                        .to_string(),
                ));
            }
        };
        if text.trim().is_empty() {
            return Err(StoreError::Journal("the text is blank".to_string()));
        }
        if text.len() > JOURNAL_TEXT_MAX {
            return Err(StoreError::Journal(format!(
                "the text is {} bytes; at most {JOURNAL_TEXT_MAX} are allowed",
                text.len()
            )));
        }
        let text = self.redacted(text)?;
        let tx = self.transaction()?;
        let (session, ticket, topic) = match activation {
            Some(activation) => {
                let row = self.activation(activation)?;
                let subject = row.subject()?;
                // The session's own key (R15); a row from before sessions has
                // the key its subject would have.
                let session = match row.session_id {
                    Some(session) => self.role_session(session)?.key,
                    None => session_of(row.ticket, subject.kind, subject.id)
                        .unwrap_or_else(|| format!("activation:{activation}")),
                };
                let topic = match subject.kind {
                    SubjectKind::Topic => subject.id,
                    _ => None,
                };
                // A preparation run is about many tickets: its line is on the
                // one it opens with, so the status note's pack holds it.
                let ticket = match subject.kind {
                    SubjectKind::StatusPrep => self.opening_ticket(&text)?,
                    _ => row.ticket,
                };
                (Some(session), ticket, topic)
            }
            None => (None, None, None),
        };
        if let Some(closed) = closes {
            let line = self
                .journal_row(closed)?
                .ok_or(StoreError::NoJournalLine(closed))?;
            if line.role != role {
                return Err(StoreError::Journal(format!(
                    "J-{closed} is {}'s line: a line closes only a line of its own role",
                    line.role
                )));
            }
            if let Some(by) = line.closed_by {
                return Err(StoreError::Journal(format!(
                    "J-{closed} is already closed by J-{by}"
                )));
            }
        }
        let id: i64 = self.conn.query_row(
            "INSERT INTO journal (role, activation, session_id, ticket, topic, text, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) RETURNING id",
            params![
                role,
                activation,
                session,
                ticket.map(|ticket| ticket.0),
                topic,
                text,
                self.now().0
            ],
            |row| row.get(0),
        )?;
        if let Some(closed) = closes {
            self.conn.execute(
                "UPDATE journal SET closed_by = ?2 WHERE id = ?1",
                params![closed, id],
            )?;
        }
        let line = self.journal_row(id)?.ok_or(StoreError::NoJournalLine(id))?;
        tx.commit()?;
        Ok(line)
    }

    fn journal_row(&self, id: i64) -> Result<Option<JournalLine>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM journal WHERE id = ?1"),
                [id],
                row_line,
            )
            .optional()?)
    }

    /// The role whose lines the caller may read only, or None for any: a
    /// role reads its own journal, the owner and admin any (section 10). A
    /// store with no caller is the CLI's own, opened by admin.
    fn journal_reader(&self) -> Option<&str> {
        self.caller
            .as_deref()
            .filter(|name| !matches!(*name, super::OWNER | "admin"))
    }

    /// One line, open or closed, held to the caller's reach.
    pub(crate) fn journal_line(&self, id: i64) -> Result<JournalLine, StoreError> {
        let line = self.journal_row(id)?.ok_or(StoreError::NoJournalLine(id))?;
        match self.journal_reader() {
            Some(reader) if reader != line.role => Err(StoreError::Journal(format!(
                "J-{id} is {}'s line: a role reads only its own journal",
                line.role
            ))),
            _ => Ok(line),
        }
    }

    /// The lines `filter` names, newest first; open ones only unless
    /// `filter.all`. A role's caller reads only its own: a filter naming
    /// another role is refused, and one naming none reads the caller's.
    pub(crate) fn journal_lines(
        &self,
        filter: &JournalFilter,
    ) -> Result<Vec<JournalLine>, StoreError> {
        let role = match (self.journal_reader(), &filter.role) {
            (Some(reader), Some(named)) if reader != named => {
                return Err(StoreError::Journal(format!(
                    "{named}'s journal: a role reads only its own journal"
                )));
            }
            (Some(reader), _) => Some(reader.to_string()),
            (None, named) => named.clone(),
        };
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM journal
             WHERE (?1 IS NULL OR role = ?1)
               AND (?2 IS NULL OR ticket = ?2)
               AND (?3 IS NULL OR session_id = ?3)
               AND (?4 IS NULL OR at >= ?4)
               AND (?5 OR closed_by IS NULL)
             ORDER BY id DESC"
        ))?;
        let lines = statement
            .query_map(
                params![
                    role,
                    filter.ticket.map(|ticket| ticket.0),
                    filter.session,
                    filter.since.map(|at| at.0),
                    filter.all
                ],
                row_line,
            )?
            .collect::<Result<_, _>>()?;
        Ok(lines)
    }

    /// The role's open lines, newest first: what a brief's journal part
    /// draws on. Held to the caller's reach like `journal_lines`: a role's
    /// brief preview of another role is refused, not shown its lines.
    pub(crate) fn open_journal(&self, role: &str) -> Result<Vec<JournalLine>, StoreError> {
        if let Some(reader) = self.journal_reader()
            && reader != role
        {
            return Err(StoreError::Journal(format!(
                "{role}'s journal: a role reads only its own journal"
            )));
        }
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM journal WHERE role = ?1 AND closed_by IS NULL ORDER BY id DESC"
        ))?;
        let lines = statement
            .query_map([role], row_line)?
            .collect::<Result<_, _>>()?;
        Ok(lines)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::store::testing::{store, ticket};

    /// An activation row of `role` on `subject`, written as the start would
    /// leave it running, with `ticket`.
    pub(crate) fn running(store: &Store, role: &str, subject: &str, ticket: Option<i64>) -> i64 {
        let (kind, id) = match subject.split_once(':') {
            Some((kind, id)) => (kind, Some(id)),
            None => (subject, None),
        };
        let activation = store
            .conn
            .query_row(
                "INSERT INTO activations (role, subject_kind, subject_id, ticket, state, queued_at)
                 VALUES (?1, ?2, ?3, ?4, 'running', 0) RETURNING id",
                params![role, kind, id, ticket],
                |row| row.get(0),
            )
            .unwrap();
        store
            .place_activation(
                activation,
                role,
                if subject == "alerts" {
                    crate::store::Subject::of(crate::store::SubjectKind::Alerts, None)
                } else {
                    crate::store::Subject::parse(subject).unwrap()
                },
            )
            .unwrap();
        activation
    }

    /// A note with no ticket: the root of a topic.
    fn root(store: &Store) -> i64 {
        store
            .new_post(&crate::store::NewPost {
                sender: "owner".to_string(),
                addressee: Some("flywheel".to_string()),
                kind: crate::store::PostKind::Post,
                ticket: None,
                reply_to: None,
                body: "x".to_string(),
            })
            .unwrap()
            .id
    }

    /// `store` writing as `role`'s activation `activation`.
    pub(crate) fn writing(store: Store, activation: i64, role: &str) -> Store {
        store.with_activation(activation, role)
    }

    #[test]
    fn a_line_is_stamped_from_its_activation_and_needs_one() {
        let (store, _) = store();
        let t = ticket(&store, "a", &[]);
        assert!(matches!(
            store.add_journal("x", None),
            Err(StoreError::Journal(why)) if why.contains("only from an activation")
        ));
        let a = running(&store, "flywheel", "park:3", Some(t.id.0));
        let store = writing(store, a, "flywheel");
        let counts = |store: &Store| -> (i64, i64, i64) {
            store
                .conn
                .query_row(
                    "SELECT (SELECT count(*) FROM posts), (SELECT count(*) FROM events),
                            (SELECT count(*) FROM activations)",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .unwrap()
        };
        let before = counts(&store);
        let line = store
            .add_journal("held: waiting on surveyor", None)
            .unwrap();
        // It wakes nobody and writes no post or event.
        assert_eq!(counts(&store), before);
        assert_eq!(line.name(), "J-1");
        assert_eq!(
            (
                line.role.as_str(),
                line.activation,
                line.session_id.as_deref()
            ),
            (
                "flywheel",
                Some(a),
                Some(format!("ticket:{}", t.id.0).as_str())
            )
        );
        assert_eq!(
            (line.ticket, line.topic, line.at),
            (Some(t.id), None, Timestamp(1_000))
        );
        let long = "x".repeat(JOURNAL_TEXT_MAX + 1);
        assert!(matches!(
            store.add_journal(&long, None),
            Err(StoreError::Journal(why)) if why.contains("401 bytes")
        ));
        assert!(
            store
                .add_journal(&"x".repeat(JOURNAL_TEXT_MAX), None)
                .is_ok()
        );
        assert!(matches!(
            store.add_journal("  ", None),
            Err(StoreError::Journal(_))
        ));
    }

    #[test]
    fn a_topic_without_a_ticket_and_a_lone_fire_are_their_own_sessions() {
        let (store, _) = store();
        let topic = root(&store);
        let a = running(&store, "flywheel", &format!("topic:{topic}"), None);
        let line = writing(store, a, "flywheel")
            .add_journal("x", None)
            .unwrap();
        assert_eq!(
            (line.session_id, line.topic),
            (Some(format!("topic:{topic}")), Some(topic))
        );
        let (store, _) = crate::store::testing::store();
        let a = running(&store, "flywheel", "due:4", None);
        let line = writing(store, a, "flywheel")
            .add_journal("x", None)
            .unwrap();
        assert_eq!(line.session_id, Some(format!("activation:{a}")));
    }

    #[test]
    fn the_chief_writes_outside_an_activation_and_no_other_role_does() {
        let (store, _) = store();
        let store = store.with_chief(Some("chief"));
        let a = running(&store, "flywheel", "due:1", None);
        let store = writing(store, a, "flywheel");
        let theirs = store.add_journal("flywheel's", None).unwrap();
        let mut store = store.without_activation();
        for caller in ["flywheel", "owner", "admin", "lane:t-1"] {
            store = store.with_caller(caller);
            assert!(matches!(
                store.add_journal("x", None),
                Err(StoreError::Journal(why)) if why.contains("only from an activation")
            ));
        }
        let store = store.with_caller("chief");
        let open = store.add_journal("held: the rollout", None).unwrap();
        assert_eq!((open.role.as_str(), open.at), ("chief", Timestamp(1_000)));
        assert_eq!(
            (open.activation, &open.session_id, open.ticket, open.topic),
            (None, &None, None, None)
        );
        assert!(matches!(
            store.add_journal(&"x".repeat(JOURNAL_TEXT_MAX + 1), None),
            Err(StoreError::Journal(why)) if why.contains("401 bytes")
        ));
        assert!(matches!(
            store.add_journal("x", Some(theirs.id)),
            Err(StoreError::Journal(why)) if why.contains("flywheel's line")
        ));
        let closing = store.add_journal("rolled out", Some(open.id)).unwrap();
        assert_eq!(
            store.journal_line(open.id).unwrap().closed_by,
            Some(closing.id)
        );
        assert_eq!(
            store.journal_lines(&JournalFilter::default()).unwrap(),
            vec![closing.clone()]
        );
        let read = store.journal_line(closing.id).unwrap();
        assert_eq!(
            (read.activation, read.session_id, read.ticket),
            (None, None, None)
        );
        assert_eq!(closing.source(), "");
    }

    #[test]
    fn closes_takes_only_an_open_line_of_the_same_role() {
        let (store, _) = store();
        let a = running(&store, "flywheel", "due:1", None);
        let b = running(&store, "surveyor", "due:2", None);
        let store = writing(store, b, "surveyor");
        let theirs = store.add_journal("surveyor's", None).unwrap();
        let store = writing(store, a, "flywheel");
        let open = store.add_journal("held open", None).unwrap();
        assert!(matches!(
            store.add_journal("x", Some(99)),
            Err(StoreError::NoJournalLine(99))
        ));
        assert!(matches!(
            store.add_journal("x", Some(theirs.id)),
            Err(StoreError::Journal(why)) if why.contains("surveyor's line")
        ));
        let closing = store.add_journal("done with it", Some(open.id)).unwrap();
        assert_eq!(
            store.journal_line(open.id).unwrap().closed_by,
            Some(closing.id)
        );
        assert!(matches!(
            store.add_journal("again", Some(open.id)),
            Err(StoreError::Journal(why)) if why.contains(&format!("already closed by J-{}", closing.id))
        ));
        // A refused close writes no line; the closing line is itself open.
        let open_lines = store.open_journal("flywheel").unwrap();
        assert_eq!(
            open_lines.iter().map(|line| line.id).collect::<Vec<_>>(),
            vec![closing.id]
        );
        let all = store
            .journal_lines(&JournalFilter {
                role: Some("flywheel".to_string()),
                all: true,
                ..JournalFilter::default()
            })
            .unwrap();
        assert_eq!(all.len(), 2);
    }

    #[test]
    fn a_role_reads_only_its_own_journal_and_the_owner_any() {
        let (store, _) = store();
        let a = running(&store, "flywheel", "due:1", None);
        let b = running(&store, "surveyor", "due:2", None);
        let store = writing(store, a, "flywheel");
        let mine = store.add_journal("mine", None).unwrap();
        let store = writing(store, b, "surveyor");
        let theirs = store.add_journal("theirs", None).unwrap();
        let store = store.with_caller("flywheel");
        let listed = store.journal_lines(&JournalFilter::default()).unwrap();
        assert_eq!(listed, vec![mine.clone()]);
        assert!(matches!(
            store.journal_lines(&JournalFilter {
                role: Some("surveyor".to_string()),
                ..JournalFilter::default()
            }),
            Err(StoreError::Journal(_))
        ));
        assert!(store.journal_line(mine.id).is_ok());
        assert!(matches!(
            store.journal_line(theirs.id),
            Err(StoreError::Journal(why)) if why.contains("only its own")
        ));
        let store = store.with_caller("owner");
        assert_eq!(
            store
                .journal_lines(&JournalFilter::default())
                .unwrap()
                .len(),
            2
        );
        assert_eq!(store.journal_line(theirs.id).unwrap(), theirs);
    }

    #[test]
    fn a_brief_preview_of_another_role_does_not_read_its_journal() {
        let (store, _) = store();
        let b = running(&store, "surveyor", "due:2", None);
        let store = writing(store, b, "surveyor");
        let theirs = store.add_journal("theirs", None).unwrap();
        let as_flywheel = store.with_caller("flywheel");
        assert!(matches!(
            as_flywheel.open_journal("surveyor"),
            Err(StoreError::Journal(why)) if why.contains("only its own")
        ));
        assert!(as_flywheel.open_journal("flywheel").unwrap().is_empty());
        let as_owner = as_flywheel.with_caller("owner");
        assert_eq!(as_owner.open_journal("surveyor").unwrap(), vec![theirs]);
    }

    #[test]
    fn list_filters_by_ticket_session_and_time() {
        let (store, clock) = store();
        let t = ticket(&store, "a", &[]);
        let a = running(&store, "flywheel", "park:1", Some(t.id.0));
        let topic = root(&store);
        let b = running(&store, "flywheel", &format!("topic:{topic}"), None);
        let store = writing(store, a, "flywheel");
        let on_ticket = store.add_journal("on the ticket", None).unwrap();
        clock.advance(std::time::Duration::from_secs(3600));
        let store = writing(store, b, "flywheel");
        let on_topic = store.add_journal("on the topic", None).unwrap();
        let read = |filter: JournalFilter| store.journal_lines(&filter).unwrap();
        assert_eq!(
            read(JournalFilter {
                ticket: Some(t.id),
                ..JournalFilter::default()
            }),
            vec![on_ticket.clone()]
        );
        assert_eq!(
            read(JournalFilter {
                session: Some(format!("topic:{topic}")),
                ..JournalFilter::default()
            }),
            vec![on_topic.clone()]
        );
        assert_eq!(
            read(JournalFilter {
                since: Some(on_topic.at),
                ..JournalFilter::default()
            }),
            vec![on_topic.clone()]
        );
        assert_eq!(read(JournalFilter::default()), vec![on_topic, on_ticket]);
    }
}
