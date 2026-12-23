//! Threads inside a role's standing topic with the owner (D-998-1;
//! console-api.md, Direct): a Direct conversation threads as a channel does,
//! computed on read with no store column. A post of the standing topic whose
//! `reply_to` is the standing root, or null, or a post outside the topic, is
//! a top-level message. Any other post belongs to the thread of the
//! top-level message its `reply_to` chain reaches. Threads are flat, one
//! level. Also the owner's seen marks per thread, kept in `reads` under the
//! thread's root message, and splitting a thread out into its own topic.

use std::collections::HashMap;

use super::topics::role_name;
use super::*;
use crate::store::commitments::YARDD;

/// For each post of the standing topic of root `root` that is in a thread,
/// the top-level message whose thread holds it. A post not named is
/// top-level. `posts` may come in any order: a post's `reply_to` is always
/// older than the post.
pub fn thread_tops(root: i64, posts: &[Post]) -> HashMap<i64, i64> {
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

/// The owner's seen marks inside one standing topic: the standing topic's
/// own, which covers its top-level messages, and each thread's, by its root
/// message.
pub struct DmMarks {
    /// The thread each post in a thread is in ([`thread_tops`]).
    pub tops: HashMap<i64, i64>,
    /// The `reads` row of each thread that has one.
    pub threads: HashMap<i64, i64>,
}

impl DmMarks {
    /// The newest post the owner has seen where `post` is: its thread's
    /// mark, else the standing topic's `standing`. A thread with no row of
    /// its own has never been marked apart from the conversation, and the
    /// first write to the conversation's mark gives it one ([`Store::mark_read`]).
    pub fn seen_for(&self, post: i64, standing: i64) -> i64 {
        match self.tops.get(&post) {
            Some(top) => self.threads.get(top).copied().unwrap_or(standing),
            None => standing,
        }
    }
}

impl Store {
    /// The thread of post `id` when `id` is a post of a standing topic other
    /// than its root: its top-level message as the root, the thread's posts
    /// as the replies, and the standing topic's subscribers. The root reads
    /// with no `reply_to`, as it continues nothing. `None` for any other post.
    pub fn dm_thread(&self, id: i64) -> Result<Option<Topic>, StoreError> {
        let Some((standing, top)) = self.dm_top(id)? else {
            return Ok(None);
        };
        let mut root = self.post(top)?;
        root.reply_to = None;
        let replies = self.thread_replies(standing, top)?;
        let titles = self.ticket_titles(root.ticket.map(|t| t.0).as_slice())?;
        let ticket_title = root.ticket.and_then(|t| titles.get(&t.0).cloned());
        let mut topic = Topic::new(root, replies, self.subscriptions(standing)?);
        topic.ticket_title = ticket_title;
        Ok(Some(topic))
    }

    /// The standing topic that holds post `id` and the top-level message of
    /// its thread, `id` itself when it is one. `None` for any other post.
    pub(in crate::store) fn dm_top(&self, id: i64) -> Result<Option<(i64, i64)>, StoreError> {
        let Some(standing) = self.post(id)?.topic else {
            return Ok(None);
        };
        if !self.is_standing_topic(standing)? {
            return Ok(None);
        }
        // Only this thread's posts are read: up `reply_to` to its top-level
        // message.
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
        Ok(Some((standing, top)))
    }

    /// Keep of `posts`, the posts of topic `root` with its root, only those
    /// where a post answering `reply_to` lands when `root` is a standing
    /// topic: `reply_to`'s thread, or the top-level messages and the root
    /// when it is top-level. Any other topic keeps every post.
    pub(super) fn dm_scope(
        &self,
        root: i64,
        reply_to: i64,
        posts: &mut Vec<Post>,
    ) -> Result<(), StoreError> {
        if !self.is_standing_topic(root)? {
            return Ok(());
        }
        let tops = thread_tops(root, posts);
        let thread = |id: i64| match tops.get(&id) {
            Some(top) => Some(*top),
            None if id == root => None,
            None => posts.iter().any(|post| post.id == id).then_some(id),
        };
        let lands = thread(reply_to);
        let place = |post: &Post| match tops.get(&post.id) {
            Some(top) => Some(*top),
            None => lands.filter(|top| *top == post.id),
        };
        let keep: Vec<bool> = posts.iter().map(|post| place(post) == lands).collect();
        let mut keep = keep.into_iter();
        posts.retain(|_| keep.next().unwrap_or(false));
        Ok(())
    }

    /// The owner's seen marks inside standing topic `root`, `None` when it
    /// is no standing topic.
    pub fn dm_marks(&self, root: i64, replies: &[Post]) -> Result<Option<DmMarks>, StoreError> {
        if !self.is_standing_topic(root)? {
            return Ok(None);
        }
        let tops = thread_tops(root, replies);
        let mut threads = HashMap::new();
        for top in std::collections::BTreeSet::from_iter(tops.values().copied()) {
            if let Some((post, _)) = self.read_of(top)? {
                threads.insert(top, post);
            }
        }
        Ok(Some(DmMarks { tops, threads }))
    }

    /// Before the owner's mark on standing topic `root` moves, give each of
    /// its threads with no row of its own a row at the mark as it was, so
    /// reading the conversation does not read a thread's replies (D-998-1).
    pub(in crate::store) fn keep_thread_marks(&self, root: i64) -> Result<(), StoreError> {
        if !self.is_standing_topic(root)? {
            return Ok(());
        }
        let held = self.read_of(root)?.unwrap_or((0, 0));
        let tops = thread_tops(root, &self.topic_replies(root)?);
        for top in std::collections::BTreeSet::from_iter(tops.values().copied()) {
            self.conn.execute(
                "INSERT INTO reads (topic, post, at) VALUES (?1, ?2, ?3)
                 ON CONFLICT (topic) DO NOTHING",
                params![top, held.0, held.1],
            )?;
        }
        Ok(())
    }

    /// Split the thread post `id` is in out of its standing topic into a
    /// topic of its own, rooted at its top-level message: that message
    /// becomes a root with the standing topic's subscribers, and the
    /// thread's posts move into it. Ids do not change. Writes an `event` in
    /// the new topic saying so, and returns its root. `None`, writing
    /// nothing, when `id` is no post of a standing topic other than its root.
    pub(in crate::store) fn split_dm_thread(
        &self,
        id: i64,
        by: &str,
    ) -> Result<Option<i64>, StoreError> {
        let Some(thread) = self.dm_thread(id)? else {
            return Ok(None);
        };
        let tx = self.join()?;
        let top = thread.root.id;
        let standing = self.post(id)?.topic.unwrap_or(top);
        let role = self.standing_role(standing)?.ok_or_else(|| {
            StoreError::Board(format!("topic {standing} is not a Direct conversation"))
        })?;
        self.conn
            .execute("UPDATE posts SET topic = NULL WHERE id = ?1", params![top])?;
        for post in &thread.replies {
            self.conn.execute(
                "UPDATE posts SET topic = ?2 WHERE id = ?1",
                params![post.id, top],
            )?;
        }
        self.conn
            .execute("INSERT INTO topic_roots (root) VALUES (?1)", [top])?;
        for post in thread.replies.iter().chain([&thread.root]) {
            self.note_names(post.id)?;
        }
        for (name, since) in self.subscriptions(standing)? {
            self.conn.execute(
                "INSERT INTO subscriptions (topic, name, since) VALUES (?1, ?2, ?3)",
                params![top, name, since.0],
            )?;
        }
        self.conn.execute(
            "INSERT INTO direct_splits (root, role) VALUES (?1, ?2)",
            params![top, role],
        )?;
        let root = self.post(top)?;
        let who = match by {
            YARDD => "yardd".to_string(),
            by => role_name(by),
        };
        self.topic_event(
            &root,
            None,
            format!("Split out of the Direct conversation by {who}"),
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(Some(top))
    }
}

#[cfg(test)]
#[path = "dm_threads_tests.rs"]
mod tests;
