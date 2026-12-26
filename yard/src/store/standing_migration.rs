//! Read the old standing-conversation layout only while migrating a store.
//! The shelf-fill step runs before the Direct-thread move on older stores;
//! both must understand the old layout even after live paths stop using it.
//! No live routing or conversation opening belongs here.

use std::collections::HashMap;

use rusqlite::OptionalExtension;

use super::{Post, Store, StoreError};

/// For each reply in the old conversation, its top-level message. A message
/// absent from the map is top-level. Input need not be ordered.
pub(super) fn thread_tops(root: i64, posts: &[Post]) -> HashMap<i64, i64> {
    let mut sorted: Vec<&Post> = posts.iter().filter(|post| post.id != root).collect();
    sorted.sort_by_key(|post| post.id);
    let ids: std::collections::HashSet<i64> = sorted.iter().map(|post| post.id).collect();
    let mut tops = HashMap::new();
    for post in sorted {
        let Some(to) = post.reply_to.filter(|to| *to != root && ids.contains(to)) else {
            continue;
        };
        let top = tops.get(&to).copied().unwrap_or(to);
        tops.insert(post.id, top);
    }
    tops
}

impl Store {
    /// The old role lookup, for data steps that precede the Direct move.
    pub(super) fn migration_standing_role(&self, root: i64) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT role FROM standing_topics WHERE topic = ?1",
                [root],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Whether `role` had a conversation in the old layout.
    pub(super) fn migration_had_conversation(&self, role: &str) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM standing_topics WHERE role = ?1)",
            [role],
            |row| row.get(0),
        )?)
    }

    /// The old conversation and top-level message of a post, if any. This
    /// follows only replies inside that conversation, as the old split did.
    pub(super) fn migration_standing_top(&self, id: i64) -> Result<Option<(i64, i64)>, StoreError> {
        let Some(root) = self.post(id)?.topic else {
            return Ok(None);
        };
        if self.migration_standing_role(root)?.is_none() {
            return Ok(None);
        }
        let top = self.conn.query_row(
            "WITH RECURSIVE up(id) AS (
                 VALUES (?1)
                 UNION ALL
                 SELECT q.id FROM up CROSS JOIN posts c ON c.id = up.id
                 CROSS JOIN posts q ON q.id = c.reply_to
                 WHERE q.topic = c.topic AND q.kind <> 'closed' AND c.kind <> 'closed')
             SELECT min(id) FROM up",
            [id],
            |row| row.get(0),
        )?;
        Ok(Some((root, top)))
    }
}

/// Seed the pre-migration layout without bringing its opening path back into
/// live code. Tests may add messages and marks before applying the data steps.
#[cfg(test)]
pub(crate) fn legacy_standing_topic(store: &Store, role: &str) -> i64 {
    use super::commitments::YARDD;
    use super::{OWNER, PostKind};
    use rusqlite::params;

    let root = store.insert_post(Post {
        id: 0,
        at: store.now(),
        sender: YARDD.to_string(),
        addressee: role.to_string(),
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: format!(
            "The standing topic between the owner and {role} (roles.md section 10): the owner's \
             notes to {role} with no ticket land here, and a matter that grows gets a topic of its own."
        ),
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
    }).unwrap();
    store.subscribe(root.id, OWNER).unwrap();
    store
        .conn
        .execute(
            "INSERT INTO standing_topics (role, topic, at) VALUES (?1, ?2, ?3)",
            params![role, root.id, root.at.0],
        )
        .unwrap();
    root.id
}

#[cfg(test)]
impl Store {
    /// Make session `id` one an older yard opened for a conversation.
    pub(crate) fn make_dm_session(&self, id: i64) {
        let changed = self
            .conn
            .execute("UPDATE sessions SET kind = 'dm' WHERE id = ?1", [id])
            .unwrap();
        assert_eq!(changed, 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::store;
    use crate::store::{NewPost, OWNER, PostKind};

    fn reply(store: &Store, to: i64) -> Post {
        store
            .new_post(&NewPost {
                sender: OWNER.to_string(),
                addressee: None,
                kind: PostKind::Post,
                ticket: None,
                reply_to: Some(to),
                body: "A historical message.".to_string(),
            })
            .unwrap()
    }

    #[test]
    fn old_layout_lookups_find_only_the_conversation_and_its_thread() {
        let (store, _) = store();
        let root = legacy_standing_topic(&store, "flywheel");
        let first = reply(&store, root);
        let second = reply(&store, root);
        let answer = reply(&store, first.id);
        let nested = reply(&store, answer.id);
        assert_eq!(
            store.migration_standing_role(root).unwrap().as_deref(),
            Some("flywheel")
        );
        assert_eq!(store.migration_standing_top(root).unwrap(), None);
        for (post, top) in [
            (first.id, first.id),
            (second.id, second.id),
            (answer.id, first.id),
            (nested.id, first.id),
        ] {
            assert_eq!(
                store.migration_standing_top(post).unwrap(),
                Some((root, top))
            );
        }
        // The calculation does not depend on query order or count the root.
        let posts = [nested, second, store.post(root).unwrap(), answer, first];
        let tops = thread_tops(root, &posts);
        assert_eq!(tops.len(), 2);
        assert_eq!(tops[&posts[0].id], posts[4].id);
        assert_eq!(tops[&posts[3].id], posts[4].id);

        store.move_direct_threads().unwrap();
        assert_eq!(store.migration_standing_role(root).unwrap(), None);
        for post in &posts {
            assert_eq!(store.migration_standing_top(post.id).unwrap(), None);
        }
    }
}
