//! Commitments: "when <trigger> then <text>", owned by a role. `yardd`
//! fires an open commitment once, in the store call that writes what its
//! trigger names, by posting a `due` post from `yardd` to the role
//! (`docs/design/roles.md`, section 2a).

use std::fmt;

use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use super::posts::check_sender;
use super::{EventRow, Post, PostKind, Store, StoreError, TicketState, parsed, text};
use crate::conductor::ParkReason;
use crate::types::{TicketId, Timestamp};

/// The most bytes a commitment's text, or a `done` or `drop` text, may have.
pub const TEXT_MAX_BYTES: usize = 400;

/// The sender of every `due` post.
pub const YARDD: &str = "yardd";

/// The trigger forms a commitment may name, as the refusal of any other
/// lists them.
pub const TRIGGER_FORMS: &str = "ticket:<id>:closed, ticket:<id>:merged, \
     ticket:<id>:parked, ticket:<id>:parked:<reason>";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommitmentState {
    Open,
    Fired,
    Done,
    Dropped,
}

/// What a commitment waits for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trigger {
    /// `after_merge.done` on the ticket.
    Closed(TicketId),
    /// `merge.done` on the ticket.
    Merged(TicketId),
    /// The next `parked` on the ticket, with that reason when one is named.
    Parked(TicketId, Option<ParkReason>),
}

impl Trigger {
    /// Parse a trigger. The ticket is `t-<n>` or `<n>`. Any other form is
    /// refused with the list of forms.
    pub fn parse(written: &str) -> Result<Trigger, StoreError> {
        let bad = || StoreError::BadTrigger(written.to_string());
        let mut parts = written.split(':');
        if parts.next() != Some("ticket") {
            return Err(bad());
        }
        let id = parts.next().ok_or_else(bad)?;
        let ticket = id
            .parse::<TicketId>()
            .or_else(|_| format!("t-{id}").parse())
            .map_err(|_| bad())?;
        let trigger = match (parts.next(), parts.next(), parts.next()) {
            (Some("closed"), None, _) => Trigger::Closed(ticket),
            (Some("merged"), None, _) => Trigger::Merged(ticket),
            (Some("parked"), None, _) => Trigger::Parked(ticket, None),
            (Some("parked"), Some(reason), None) => {
                let reason = serde_json::from_value(serde_json::Value::String(reason.into()))
                    .map_err(|_| bad())?;
                Trigger::Parked(ticket, Some(reason))
            }
            _ => return Err(bad()),
        };
        Ok(trigger)
    }

    pub fn ticket(&self) -> TicketId {
        match self {
            Trigger::Closed(ticket) | Trigger::Merged(ticket) | Trigger::Parked(ticket, _) => {
                *ticket
            }
        }
    }

    /// Whether `event`, on this trigger's ticket, is what it waits for.
    fn matches(&self, event: &EventRow) -> bool {
        if event.ticket != self.ticket() {
            return false;
        }
        match self {
            Trigger::Closed(_) => event.name == "after_merge.done",
            Trigger::Merged(_) => event.name == "merge.done",
            Trigger::Parked(_, None) => event.name == "parked",
            Trigger::Parked(_, Some(reason)) => {
                event.name == "parked"
                    && serde_json::from_value::<ParkReason>(event.payload["reason"].clone())
                        .is_ok_and(|seen| seen == *reason)
            }
        }
    }
}

/// The stored form: `ticket:t-<n>:<event>`.
impl fmt::Display for Trigger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Trigger::Closed(ticket) => write!(f, "ticket:{ticket}:closed"),
            Trigger::Merged(ticket) => write!(f, "ticket:{ticket}:merged"),
            Trigger::Parked(ticket, None) => write!(f, "ticket:{ticket}:parked"),
            Trigger::Parked(ticket, Some(reason)) => {
                let reason = serde_json::to_value(reason).map_err(|_| fmt::Error)?;
                write!(
                    f,
                    "ticket:{ticket}:parked:{}",
                    reason.as_str().unwrap_or("")
                )
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Commitment {
    /// Shown as `C-<id>`.
    pub id: i64,
    pub role: String,
    /// The trigger in its stored form.
    pub trigger: String,
    pub ticket: Option<TicketId>,
    pub fire_at: Option<Timestamp>,
    pub text: String,
    pub state: CommitmentState,
    pub created_at: Timestamp,
    pub created_by: String,
    pub activation: Option<i64>,
    pub fired_at: Option<Timestamp>,
    pub fired_post: Option<i64>,
    pub closed_at: Option<Timestamp>,
    pub closed_by: Option<String>,
    pub closed_text: Option<String>,
}

impl Commitment {
    /// `C-<id>`.
    pub fn name(&self) -> String {
        format!("C-{}", self.id)
    }
}

const COLUMNS: &str = "id, role, trigger, ticket, fire_at, text, state, created_at, created_by, \
     activation, fired_at, fired_post, closed_at, closed_by, closed_text";

fn row_commitment(row: &Row<'_>) -> rusqlite::Result<Commitment> {
    let time = |index| -> rusqlite::Result<Option<Timestamp>> {
        Ok(row.get::<_, Option<i64>>(index)?.map(Timestamp))
    };
    Ok(Commitment {
        id: row.get(0)?,
        role: row.get(1)?,
        trigger: row.get(2)?,
        ticket: row.get::<_, Option<i64>>(3)?.map(TicketId),
        fire_at: time(4)?,
        text: row.get(5)?,
        state: parsed(row, 6)?,
        created_at: Timestamp(row.get(7)?),
        created_by: row.get(8)?,
        activation: row.get(9)?,
        fired_at: time(10)?,
        fired_post: row.get(11)?,
        closed_at: time(12)?,
        closed_by: row.get(13)?,
        closed_text: row.get(14)?,
    })
}

/// A blank text, or one over [`TEXT_MAX_BYTES`], is refused.
fn check_text(text: &str) -> Result<(), StoreError> {
    if text.trim().is_empty() {
        return Err(StoreError::BlankCommitmentText);
    }
    if text.len() > TEXT_MAX_BYTES {
        return Err(StoreError::CommitmentTextTooLong(text.len()));
    }
    Ok(())
}

impl Store {
    /// Add an open commitment for `role`: when `trigger`, then `text`.
    /// Refused, writing nothing, on a bad role name, a trigger of another
    /// form, a blank text or one over [`TEXT_MAX_BYTES`], a missing or closed
    /// ticket, and when `role` already has `cap` open commitments.
    pub fn add_commitment(
        &self,
        role: &str,
        trigger: &str,
        text: &str,
        cap: u32,
    ) -> Result<Commitment, StoreError> {
        check_sender(role)?;
        let trigger = Trigger::parse(trigger)?;
        check_text(text)?;
        let tx = self.transaction()?;
        let ticket = self.ticket(trigger.ticket())?;
        if ticket.state == TicketState::Closed {
            return Err(StoreError::Closed(ticket.id));
        }
        let open: i64 = tx.query_row(
            "SELECT count(*) FROM commitments WHERE role = ?1 AND state = ?2",
            params![role, text_of(CommitmentState::Open)?],
            |row| row.get(0),
        )?;
        if open >= i64::from(cap) {
            return Err(StoreError::CommitmentCap {
                role: role.to_string(),
                cap,
            });
        }
        let id: i64 = tx.query_row(
            "INSERT INTO commitments (role, trigger, ticket, text, state, created_at, created_by)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?1) RETURNING id",
            params![
                role,
                trigger.to_string(),
                ticket.id.0,
                text,
                text_of(CommitmentState::Open)?,
                self.now().0
            ],
            |row| row.get(0),
        )?;
        let commitment = self.commitment(id)?;
        tx.commit()?;
        Ok(commitment)
    }

    /// One commitment by id.
    pub fn commitment(&self, id: i64) -> Result<Commitment, StoreError> {
        self.conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM commitments WHERE id = ?1"),
                [id],
                row_commitment,
            )
            .optional()?
            .ok_or(StoreError::NoCommitment(id))
    }

    /// Commitments, oldest first: of `role` when given, in `states`.
    pub fn commitments(
        &self,
        role: Option<&str>,
        states: &[CommitmentState],
    ) -> Result<Vec<Commitment>, StoreError> {
        let words = states
            .iter()
            .map(|state| text_of(*state))
            .collect::<Result<Vec<_>, _>>()?;
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM commitments
             WHERE (?1 IS NULL OR role = ?1) AND state IN (SELECT value FROM json_each(?2))
             ORDER BY id"
        ))?;
        let rows = statement.query_map(
            params![role, serde_json::to_string(&words)?],
            row_commitment,
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Close an open or fired commitment as `done` or `dropped`, by its
    /// role, with `text`. Refused, writing nothing, on any other state, a
    /// blank text for a drop, and a text over [`TEXT_MAX_BYTES`].
    pub fn close_commitment(
        &self,
        id: i64,
        state: CommitmentState,
        text: Option<&str>,
    ) -> Result<Commitment, StoreError> {
        match (state, text) {
            (CommitmentState::Done, None) => {}
            (CommitmentState::Done | CommitmentState::Dropped, Some(text)) => check_text(text)?,
            _ => return Err(StoreError::BlankCommitmentText),
        }
        let tx = self.transaction()?;
        let commitment = self.commitment(id)?;
        if !matches!(
            commitment.state,
            CommitmentState::Open | CommitmentState::Fired
        ) {
            return Err(StoreError::CommitmentNotLive {
                id,
                state: text_of(commitment.state)?,
            });
        }
        tx.execute(
            "UPDATE commitments SET state = ?2, closed_at = ?3, closed_by = role, closed_text = ?4
             WHERE id = ?1",
            params![id, text_of(state)?, self.now().0, text],
        )?;
        let commitment = self.commitment(id)?;
        tx.commit()?;
        Ok(commitment)
    }

    /// Fire every open commitment on `event`'s ticket whose trigger it
    /// matches. For the caller's transaction: [`Store::append_event`] calls
    /// it after the append.
    pub(super) fn fire_on_event(&self, event: &EventRow) -> Result<(), StoreError> {
        for commitment in self.open_on(event.ticket)? {
            let Ok(trigger) = Trigger::parse(&commitment.trigger) else {
                continue;
            };
            if trigger.matches(event) {
                self.fire(&commitment, &format!("event: {}", event.name))?;
            }
        }
        Ok(())
    }

    /// Fire every open commitment on a ticket that is closing, except those
    /// waiting on `closed` when `keep_closed`: the after-merge step's
    /// `after_merge.done` fires those. For the caller's transaction.
    pub(super) fn fire_on_close(
        &self,
        ticket: TicketId,
        keep_closed: bool,
    ) -> Result<(), StoreError> {
        for commitment in self.open_on(ticket)? {
            let closed = matches!(Trigger::parse(&commitment.trigger), Ok(Trigger::Closed(_)));
            if !(keep_closed && closed) {
                let line = format!("ticket closed before {}", commitment.trigger);
                self.fire(&commitment, &line)?;
            }
        }
        Ok(())
    }

    fn open_on(&self, ticket: TicketId) -> Result<Vec<Commitment>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM commitments WHERE ticket = ?1 AND state = ?2 ORDER BY id"
        ))?;
        let rows = statement.query_map(
            params![ticket.0, text_of(CommitmentState::Open)?],
            row_commitment,
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Post the `due` post to the commitment's role and mark it fired. The
    /// body is `C-<id>: <text>`, then the trigger, then `matched`.
    fn fire(&self, commitment: &Commitment, matched: &str) -> Result<Post, StoreError> {
        let at = self.now();
        let post = self.insert_post(Post {
            id: 0,
            at,
            sender: YARDD.to_string(),
            addressee: commitment.role.clone(),
            kind: PostKind::Due,
            ticket: commitment.ticket,
            reply_to: None,
            body: format!(
                "{}: {}\ntrigger: {}\n{matched}",
                commitment.name(),
                commitment.text,
                commitment.trigger
            ),
            topic: None,
        })?;
        self.conn.execute(
            "UPDATE commitments SET state = ?2, fired_at = ?3, fired_post = ?4 WHERE id = ?1",
            params![
                commitment.id,
                text_of(CommitmentState::Fired)?,
                at.0,
                post.id
            ],
        )?;
        Ok(post)
    }
}

fn text_of(state: CommitmentState) -> Result<String, StoreError> {
    text(&state)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::store::testing::{store, ticket};
    use crate::store::{Held, PostFilter};

    const CAP: u32 = 30;

    fn parked(reason: &str) -> serde_json::Value {
        json!({"step": "build", "reason": reason, "seen": "x", "logs": []})
    }

    fn due(store: &Store, role: &str) -> Vec<Post> {
        store
            .read_posts(&PostFilter {
                addressee: role,
                after: 0,
                kind: Some(PostKind::Due),
                open_questions: false,
            })
            .unwrap()
    }

    fn count(store: &Store) -> i64 {
        store
            .conn
            .query_row("SELECT count(*) FROM commitments", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn triggers_parse_to_their_stored_form_and_any_other_form_is_refused() {
        for (written, stored) in [
            ("ticket:t-4:closed", "ticket:t-4:closed"),
            ("ticket:4:merged", "ticket:t-4:merged"),
            ("ticket:t-4:parked", "ticket:t-4:parked"),
            ("ticket:4:parked:ci_failed", "ticket:t-4:parked:ci_failed"),
        ] {
            assert_eq!(Trigger::parse(written).unwrap().to_string(), stored);
        }
        for bad in [
            "",
            "ticket",
            "ticket:t-4",
            "ticket:x:closed",
            "ticket:t-0:closed",
            "ticket:t-4:opened",
            "ticket:t-4:closed:x",
            "ticket:t-4:parked:nonsense",
            "ticket:t-4:parked:ci_failed:x",
            "ticket:*:new",
            "post:note",
            "at:2026-12-02T10:00Z",
        ] {
            let error = Trigger::parse(bad).unwrap_err();
            assert!(matches!(&error, StoreError::BadTrigger(_)), "{bad}");
            assert!(error.to_string().contains(TRIGGER_FORMS), "{bad}: {error}");
        }
    }

    /// Each trigger, with the events that must fire it and some that must
    /// not, on its own ticket and on another.
    #[test]
    fn each_trigger_fires_once_on_its_event_and_not_on_others() {
        let cases: [(&str, (&str, serde_json::Value)); 4] = [
            ("closed", ("after_merge.done", json!({"unblocked": []}))),
            ("merged", ("merge.done", json!({"pr": 1, "commit": "c"}))),
            ("parked", ("parked", parked("job_failed"))),
            ("parked:ci_failed", ("parked", parked("ci_failed"))),
        ];
        let others = [
            ("build.done", json!({})),
            ("parked", parked("merge_conflict")),
            ("after_merge.noted", json!({})),
        ];
        for (suffix, (name, payload)) in cases {
            let (store, _) = store();
            let id = ticket(&store, "one", &[]).id;
            let other = ticket(&store, "two", &[]).id;
            let added = store
                .add_commitment("surveyor", &format!("ticket:{id}:{suffix}"), "look", CAP)
                .unwrap();

            store.append_event(other, name, &payload).unwrap();
            for (other_name, other_payload) in &others {
                if !(*other_name == "parked" && suffix == "parked") {
                    store.append_event(id, other_name, other_payload).unwrap();
                }
            }
            assert!(due(&store, "surveyor").is_empty(), "{suffix} fired early");
            assert_eq!(
                store.commitment(added.id).unwrap().state,
                CommitmentState::Open
            );

            let event = store.append_event(id, name, &payload).unwrap();
            store.append_event(id, name, &payload).unwrap();
            let posts = due(&store, "surveyor");
            assert_eq!(posts.len(), 1, "{suffix}");
            let post = &posts[0];
            assert_eq!(post.sender, "yardd");
            assert_eq!(post.ticket, Some(id));
            assert_eq!(
                post.body,
                format!(
                    "C-{}: look\ntrigger: ticket:{id}:{suffix}\nevent: {name}",
                    added.id
                )
            );
            let fired = store.commitment(added.id).unwrap();
            assert_eq!(fired.state, CommitmentState::Fired);
            assert_eq!(fired.fired_at, Some(event.at));
            assert_eq!(fired.fired_post, Some(post.id));
        }
    }

    #[test]
    fn two_commitments_on_one_event_both_fire() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let a = store
            .add_commitment("surveyor", &format!("ticket:{id}:merged"), "a", CAP)
            .unwrap();
        let b = store
            .add_commitment("flywheel", &format!("ticket:{id}:merged"), "b", CAP)
            .unwrap();
        store
            .append_event(id, "merge.done", &json!({"pr": 1, "commit": "c"}))
            .unwrap();
        assert_eq!(due(&store, "surveyor").len(), 1);
        assert_eq!(due(&store, "flywheel").len(), 1);
        for c in [a, b] {
            assert_eq!(
                store.commitment(c.id).unwrap().state,
                CommitmentState::Fired
            );
        }
    }

    #[test]
    fn closing_a_ticket_fires_every_open_commitment_on_it() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        for suffix in ["merged", "parked", "parked:ci_failed", "closed"] {
            store
                .add_commitment("surveyor", &format!("ticket:{id}:{suffix}"), "x", CAP)
                .unwrap();
        }
        store.close_ticket(id).unwrap();
        let posts = due(&store, "surveyor");
        assert_eq!(posts.len(), 4);
        for (post, suffix) in posts
            .iter()
            .zip(["merged", "parked", "parked:ci_failed", "closed"])
        {
            assert!(
                post.body
                    .ends_with(&format!("ticket closed before ticket:{id}:{suffix}")),
                "{}",
                post.body
            );
        }
    }

    #[test]
    fn finishing_a_ticket_fires_closed_on_its_event_and_the_rest_by_the_close_rule() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let parked_one = store
            .add_commitment("surveyor", &format!("ticket:{id}:parked"), "p", CAP)
            .unwrap();
        let closed = store
            .add_commitment("surveyor", &format!("ticket:{id}:closed"), "c", CAP)
            .unwrap();
        let lease = Duration::from_secs(60);
        store.claim(id, "lane", lease).unwrap();
        let held = Held {
            ticket: id,
            holder: "lane",
            lease,
        };
        store
            .finish_ticket(held, |_| {
                Ok(("after_merge.done".to_string(), json!({"unblocked": []})))
            })
            .unwrap();
        let posts = due(&store, "surveyor");
        assert_eq!(posts.len(), 2);
        assert!(posts[0].body.starts_with(&parked_one.name()));
        assert!(
            posts[0]
                .body
                .ends_with("ticket closed before ticket:t-1:parked")
        );
        assert!(posts[1].body.starts_with(&closed.name()));
        assert!(posts[1].body.ends_with("event: after_merge.done"));

        // A finish whose event is another leaves no `closed` commitment open.
        let two = ticket(&store, "two", &[]).id;
        store
            .add_commitment("flywheel", &format!("ticket:{two}:closed"), "c", CAP)
            .unwrap();
        store.claim(two, "lane", lease).unwrap();
        let held = Held {
            ticket: two,
            holder: "lane",
            lease,
        };
        store
            .finish_ticket(held, |_| Ok(("other.done".to_string(), json!({}))))
            .unwrap();
        let posts = due(&store, "flywheel");
        assert_eq!(posts.len(), 1);
        assert!(
            posts[0]
                .body
                .ends_with(&format!("ticket closed before ticket:{two}:closed"))
        );
    }

    #[test]
    fn a_refused_add_writes_nothing() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let closed = ticket(&store, "two", &[]).id;
        store.close_ticket(closed).unwrap();
        let trigger = format!("ticket:{id}:merged");
        for _ in 0..2 {
            store.add_commitment("surveyor", &trigger, "x", 2).unwrap();
        }
        let refusals = [
            store.add_commitment("surveyor", &trigger, "x", 2),
            store.add_commitment("surveyor", &format!("ticket:{closed}:merged"), "x", CAP),
            store.add_commitment("surveyor", "ticket:t-99:merged", "x", CAP),
            store.add_commitment("surveyor", "post:note", "x", CAP),
            store.add_commitment("surveyor", &trigger, &"x".repeat(401), CAP),
            store.add_commitment("surveyor", &trigger, " ", CAP),
            store.add_commitment("all", &trigger, "x", CAP),
        ];
        assert!(matches!(
            &refusals[0],
            Err(StoreError::CommitmentCap { cap: 2, .. })
        ));
        assert!(matches!(&refusals[1], Err(StoreError::Closed(t)) if *t == closed));
        assert!(matches!(&refusals[2], Err(StoreError::NoTicket(_))));
        assert!(matches!(
            &refusals[4],
            Err(StoreError::CommitmentTextTooLong(401))
        ));
        assert!(refusals.iter().all(Result::is_err));
        assert_eq!(count(&store), 2);
        // 400 bytes is allowed, counted in bytes: 200 two-byte characters.
        store
            .add_commitment("flywheel", &trigger, &"é".repeat(200), CAP)
            .unwrap();
        assert!(
            store
                .add_commitment("flywheel", &trigger, &"é".repeat(201), CAP)
                .is_err()
        );
        assert_eq!(count(&store), 3);
    }

    #[test]
    fn done_and_drop_need_an_open_or_fired_commitment() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let add = |text| {
            store
                .add_commitment("surveyor", &format!("ticket:{id}:merged"), text, CAP)
                .unwrap()
        };
        let open = add("a");
        let done = store
            .close_commitment(open.id, CommitmentState::Done, None)
            .unwrap();
        assert_eq!(done.state, CommitmentState::Done);
        assert_eq!(done.closed_by.as_deref(), Some("surveyor"));
        assert!(matches!(
            store.close_commitment(open.id, CommitmentState::Dropped, Some("why")),
            Err(StoreError::CommitmentNotLive { .. })
        ));

        let fired = add("b");
        store
            .append_event(id, "merge.done", &json!({"pr": 1, "commit": "c"}))
            .unwrap();
        assert!(matches!(
            store.close_commitment(fired.id, CommitmentState::Dropped, None),
            Err(StoreError::BlankCommitmentText)
        ));
        let dropped = store
            .close_commitment(fired.id, CommitmentState::Dropped, Some("moot"))
            .unwrap();
        assert_eq!(dropped.state, CommitmentState::Dropped);
        assert_eq!(dropped.closed_text.as_deref(), Some("moot"));
        assert!(matches!(
            store.close_commitment(fired.id, CommitmentState::Done, None),
            Err(StoreError::CommitmentNotLive { .. })
        ));
        assert!(matches!(
            store.close_commitment(99, CommitmentState::Done, None),
            Err(StoreError::NoCommitment(99))
        ));
    }

    #[test]
    fn a_post_of_kind_due_is_only_yardds() {
        let (store, _) = store();
        let error = store
            .new_post(&crate::store::NewPost {
                sender: "surveyor".into(),
                addressee: Some("flywheel".into()),
                kind: PostKind::Due,
                ticket: None,
                reply_to: None,
                body: "x".into(),
            })
            .unwrap_err();
        assert!(matches!(error, StoreError::DueByPost));
    }
}
