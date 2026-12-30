//! Topics attached to a session (`docs/design/roles.md`, section 8): the
//! live session that holds a topic, so nothing else starts for its thread.
//!
//! Holds: attaching, detaching and whether an attached session is live.
//!
//! Edit it for: `yard topic attach`, `detach`, what counts as a live
//! session, or what an attach drops from the queue.

use rusqlite::{OptionalExtension, params};

use super::{ATTACH_STALE_SECS, Activation};
use crate::store::lessons::{Subject, SubjectKind, Wake};
use crate::store::{NewPost, Post, PostKind, Store, StoreError};
use crate::values::ids::TicketId;

impl Store {
    /// The role attached to topic `id` with a fresh heartbeat, if any.
    pub(in crate::store) fn attached_live(&self, id: i64) -> Result<Option<String>, StoreError> {
        let attached: Option<(String, i64)> = self
            .conn
            .query_row(
                "SELECT role, heartbeat_at FROM topics_attached WHERE topic_id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(attached.and_then(|(role, heartbeat)| {
            let stale = self
                .routing
                .attach_stale_secs
                .get(&role)
                .copied()
                .unwrap_or(ATTACH_STALE_SECS);
            (self.now().0 - heartbeat < stale as i64 * 1000).then_some(role)
        }))
    }

    /// Whether a live session is attached to the thread `row` is about: its
    /// topic, the topic of its post, or a park topic of its ticket.
    pub(super) fn thread_attached(&self, row: &Activation) -> Result<bool, StoreError> {
        self.subject_attached(&row.role, row.subject()?, row.ticket)
    }

    /// Whether a live session is attached to the thread `subject` of `role`
    /// is about.
    pub(in crate::store) fn subject_attached(
        &self,
        role: &str,
        subject: Subject,
        ticket: Option<TicketId>,
    ) -> Result<bool, StoreError> {
        for root in self.subject_roots(role, subject, ticket)? {
            if self.attached_live(root)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Threads belonging to a subject, not other threads the run visited.
    pub(super) fn subject_roots(
        &self,
        role: &str,
        subject: Subject,
        ticket: Option<TicketId>,
    ) -> Result<Vec<i64>, StoreError> {
        Ok(match (subject.kind, subject.id) {
            (SubjectKind::Topic, Some(id)) => vec![id],
            (SubjectKind::Post, Some(id)) | (SubjectKind::Due, Some(id))
                if subject.kind == SubjectKind::Post || subject.wake == Some(Wake::Post) =>
            {
                let post = self.post(id)?;
                vec![post.topic.unwrap_or(post.id)]
            }
            (SubjectKind::Park, Some(_)) => match ticket {
                Some(ticket) => {
                    let mut statement = self.conn.prepare(
                        "SELECT id FROM posts WHERE kind = 'park' AND ticket = ?1 AND addressee = ?2",
                    )?;
                    statement
                        .query_map(params![ticket.0, role], |row| row.get(0))?
                        .collect::<Result<_, _>>()?
                }
                None => Vec::new(),
            },
            _ => Vec::new(),
        })
    }

    /// Attach `role`'s live session to the topic `id` is in (section 8), or,
    /// when it is attached already, renew its heartbeat. Refused, naming
    /// the holder, while another role's heartbeat is fresh, and on a closed
    /// topic. Returns the topic's root id.
    pub(crate) fn attach_topic(&self, id: i64, role: &str) -> Result<i64, StoreError> {
        let tx = self.join()?;
        let topic = self.topic(id)?;
        if !topic.open {
            return Err(StoreError::Activation(format!(
                "topic {} is closed",
                topic.root.id
            )));
        }
        if let Some(holder) = self.attached_live(topic.root.id)?
            && holder != role
        {
            return Err(StoreError::Activation(format!(
                "topic {} is attached to {holder}'s session; one session per topic",
                topic.root.id
            )));
        }
        let now = self.now().0;
        self.conn.execute(
            "INSERT INTO topics_attached (topic_id, role, since, heartbeat_at) VALUES (?1, ?2, ?3, ?3)
             ON CONFLICT (topic_id) DO UPDATE SET
                 since = CASE WHEN role = excluded.role THEN since ELSE excluded.since END,
                 role = excluded.role, heartbeat_at = excluded.heartbeat_at",
            params![topic.root.id, role, now],
        )?;
        // While attached, nothing starts for the thread: a queued activation
        // of the topic, of a post in it (an owner's note is one) or, for a
        // park topic, of its park is dropped; a running one ends as it would.
        let park = (topic.root.kind == PostKind::Park)
            .then_some(topic.root.ticket)
            .flatten();
        self.conn.execute(
            "DELETE FROM activations
             WHERE state = 'queued' AND (
                 (subject_kind = 'topic' AND subject_id = ?1)
                 OR (subject_kind = 'post'
                     AND CAST(subject_id AS INTEGER) IN
                         (SELECT id FROM posts WHERE id = ?2 OR topic = ?2))
                 OR (subject_kind = 'due' AND subject_id IN
                         (SELECT 'P-' || id FROM posts WHERE id = ?2 OR topic = ?2))
                 OR (subject_kind = 'park' AND ticket = ?3 AND role = ?4))",
            params![
                topic.root.id.to_string(),
                topic.root.id,
                park.map(|ticket| ticket.0),
                topic.root.addressee
            ],
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(topic.root.id)
    }

    /// Detach `role`'s session from the topic `id` is in. Refused when
    /// another role holds it.
    pub(crate) fn detach_topic(&self, id: i64, role: &str) -> Result<i64, StoreError> {
        let tx = self.join()?;
        let root = self.topic_root(id)?.id;
        let holder: Option<String> = self
            .conn
            .query_row(
                "SELECT role FROM topics_attached WHERE topic_id = ?1",
                [root],
                |row| row.get(0),
            )
            .optional()?;
        match holder {
            Some(holder) if holder != role => {
                return Err(StoreError::Activation(format!(
                    "topic {root} is attached to {holder}, not {role}"
                )));
            }
            _ => {
                self.conn
                    .execute("DELETE FROM topics_attached WHERE topic_id = ?1", [root])?;
            }
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(root)
    }

    /// Open a topic with `new` and attach `new.sender`'s session to it, in
    /// one transaction (`yard topic attach --new`).
    pub(crate) fn open_attached(&self, new: &NewPost) -> Result<Post, StoreError> {
        let tx = self.transaction()?;
        if !new.kind.opens_topic() {
            return Err(StoreError::Activation(format!(
                "a {} post opens no topic: give --kind post, or question to the owner",
                new.kind.word()
            )));
        }
        let post = self.new_post(new)?;
        self.attach_topic(post.id, &new.sender)?;
        tx.commit()?;
        Ok(post)
    }

    /// Closing a topic detaches it. For the caller's transaction.
    pub(in crate::store) fn detach_closed(&self, root: i64) -> Result<(), StoreError> {
        self.conn
            .execute("DELETE FROM topics_attached WHERE topic_id = ?1", [root])?;
        Ok(())
    }
}
