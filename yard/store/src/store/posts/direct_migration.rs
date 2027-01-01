//! The conversations that moved into ordinary threads (t-1974; roles.md
//! section 10): where a post still written to an old conversation lands, and
//! which role it was with.

use rusqlite::OptionalExtension;

use super::*;
use crate::store::OWNER;
use crate::store::commitments::YARDD;

impl Store {
    /// `new` and its `seen` as they are written when they name a Direct
    /// conversation that has moved into threads: an activation running since
    /// before, and an app not yet updated, still name its root. `None` when
    /// they stand as given.
    ///
    /// The owner's post there opens a thread. A role's goes to the thread its
    /// activation is on, else to that of the owner's newest post. A `seen`
    /// from another thread of the conversation reads as the newest post of
    /// the thread it lands in that is no newer.
    pub(super) fn after_the_move(
        &self,
        new: &NewPost,
        seen: Option<i64>,
    ) -> Result<Option<(NewPost, Option<i64>)>, StoreError> {
        let Some(to) = new.reply_to.filter(|_| new.sender != YARDD) else {
            return Ok(None);
        };
        let root = match self.topic_root(to) {
            Ok(root) => root.id,
            Err(StoreError::NotInTopic(_) | StoreError::NoPost(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut out = new.clone();
        let mut lands = root;
        let role = match self.moved_role(root)? {
            Some(role) => {
                let thread = match new.sender == OWNER {
                    true => None,
                    false => self.thread_answered(&new.sender, &role)?,
                };
                let Some(thread) = thread else {
                    out.reply_to = None;
                    // A question is to the owner, whoever asks it there.
                    let to_owner = new.sender == role || new.kind == PostKind::Question;
                    out.addressee = Some(match to_owner {
                        true => OWNER.to_string(),
                        false => role,
                    });
                    return Ok(Some((out, None)));
                };
                out.reply_to = Some(thread);
                lands = thread;
                role
            }
            None => match self.split_direct_role(root)? {
                Some(role) => role,
                None => return Ok(None),
            },
        };
        let mut seen = seen;
        if let (Some(id), Some(moved)) = (seen, self.moved_at(&role)?)
            && self.seen_elsewhere(id, lands, &role, moved)?
        {
            seen = self.conn.query_row(
                "SELECT MAX(id) FROM posts WHERE (id = ?1 OR topic = ?1) AND id <= ?2",
                params![lands, id],
                |row| row.get(0),
            )?;
        }
        Ok(Some((out, seen)))
    }

    /// Whether post `id`, written before the move at `moved`, was in the
    /// conversation with `role` and is not in thread `lands`.
    fn seen_elsewhere(
        &self,
        id: i64,
        lands: i64,
        role: &str,
        moved: i64,
    ) -> Result<bool, StoreError> {
        let post = match self.post(id) {
            Ok(post) => post,
            Err(StoreError::NoPost(_)) => return Ok(false),
            Err(error) => return Err(error),
        };
        let root = post.topic.unwrap_or(post.id);
        Ok(root != lands
            && post.at.0 <= moved
            && self.split_direct_role(root)?.as_deref() == Some(role))
    }

    /// When the conversation with `role` moved into threads, if it has.
    fn moved_at(&self, role: &str) -> Result<Option<i64>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT at FROM moved_conversations WHERE role = ?1",
                [role],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The role whose old conversation, now moved into threads, had root
    /// `topic`, if it was one.
    pub fn moved_role(&self, topic: i64) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT role FROM moved_conversations WHERE topic = ?1",
                [topic],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Whether post `id` is in a thread that is Direct with `role`.
    pub fn in_direct_with(&self, id: i64, role: &str) -> Result<bool, StoreError> {
        let root = match self.post(id) {
            Ok(post) => post.topic.unwrap_or(post.id),
            Err(StoreError::NoPost(_)) => return Ok(false),
            Err(error) => return Err(error),
        };
        Ok(self.split_direct_role(root)?.as_deref() == Some(role))
    }

    /// Whether `role` has or had one Direct conversation with the owner: how
    /// a retired role is known by its name.
    pub fn had_conversation(&self, role: &str) -> Result<bool, StoreError> {
        Ok(self.moved_at(role)?.is_some())
    }

    /// The thread, Direct with `role`, that a post by `sender` to the old
    /// conversation answers.
    fn thread_answered(&self, sender: &str, role: &str) -> Result<Option<i64>, StoreError> {
        if let Some(activation) = self.activation_of(sender) {
            let on: Option<i64> = self
                .conn
                .query_row(
                    "SELECT s.root FROM activations a JOIN direct_splits s
                       ON s.root = CAST(a.subject_id AS INTEGER) AND s.role = ?2
                     WHERE a.id = ?1 AND a.subject_kind IN ('topic', 'post')",
                    params![activation, role],
                    |row| row.get(0),
                )
                .optional()?;
            if on.is_some() {
                return Ok(on);
            }
        }
        Ok(self.conn.query_row(
            "SELECT (SELECT COALESCE(p.topic, p.id) FROM posts p
                     JOIN direct_splits s ON s.root = COALESCE(p.topic, p.id)
                     WHERE s.role = ?1 AND p.sender = ?2 ORDER BY p.id DESC LIMIT 1)",
            params![role, OWNER],
            |row| row.get(0),
        )?)
    }
}

#[cfg(test)]
#[path = "direct_migration_tests.rs"]
mod tests;

/// A role's old conversation as the move left it: a root no list shows, and
/// the record of the role it was with.
#[cfg(any(test, feature = "test-support"))]
#[allow(clippy::unwrap_used, clippy::expect_used)]
pub fn moved_conversation(store: &Store, role: &str) -> i64 {
    let root = store
        .insert_post(Post {
            id: 0,
            at: store.now(),
            sender: YARDD.to_string(),
            addressee: role.to_string(),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: format!("The old conversation with {role}."),
            topic: None,
            tags: Vec::new(),
            fyi: Vec::new(),
            decision: None,
            detail: None,
            card: None,
            card_text: None,
            card_answer: None,
            turn: false,
            revision: 1,
            edited: false,
        })
        .unwrap()
        .id;
    store.subscribe(root, crate::store::OWNER).unwrap();
    store
        .conn
        .execute(
            "INSERT INTO moved_conversations (role, topic, at) VALUES (?1, ?2, ?3)",
            params![role, root, store.now().0],
        )
        .unwrap();
    for hide in [
        "UPDATE posts SET turn = 1 WHERE id = ?1",
        "DELETE FROM topic_last WHERE root = ?1",
        "DELETE FROM live_roots WHERE root = ?1",
    ] {
        store.conn.execute(hide, [root]).unwrap();
    }
    root
}

/// A test's role session turned into the old conversation's kind.
#[cfg(any(test, feature = "test-support"))]
#[allow(clippy::unwrap_used, clippy::expect_used)]
impl crate::store::Store {
    pub fn make_dm_session(&self, id: i64) {
        let changed = self
            .conn
            .execute("UPDATE sessions SET kind = 'dm' WHERE id = ?1", [id])
            .unwrap();
        assert_eq!(changed, 1);
    }
}
