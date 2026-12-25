//! The move of each role's standing topic into ordinary threads (t-1974;
//! roles.md section 10): the data step of migration
//! `202612251200_direct_threads`, and where a post still written to the old
//! conversation lands. Post ids, what is read, what is marked unread and what
//! is open stay as they were. It writes no post, and starts no run but the
//! ones a queued or running one already owed.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rusqlite::OptionalExtension;

use super::*;
use crate::store::commitments::YARDD;
use crate::store::{OWNER, Subject, SubjectKind};

/// One top-level message and the posts of its thread, all of the old topic.
struct Moving {
    top: Post,
    replies: Vec<Post>,
}

impl Moving {
    fn posts(&self) -> impl Iterator<Item = &Post> {
        std::iter::once(&self.top).chain(&self.replies)
    }
}

/// The threads the posts of standing topic `root` become, by top-level
/// message. A post belongs with the one it replies to; any other opens a
/// thread. An event or turn message at the top level, which no list shows,
/// stays behind.
fn threads_of(root: i64, posts: Vec<Post>) -> BTreeMap<i64, Moving> {
    let mut tops: HashMap<i64, i64> = HashMap::new();
    let mut threads: BTreeMap<i64, Moving> = BTreeMap::new();
    let mut posts = posts;
    posts.sort_by_key(|post| post.id);
    let answered: BTreeSet<i64> = posts.iter().filter_map(|post| post.reply_to).collect();
    for post in posts {
        if post.id == root {
            continue;
        }
        let parent = post.reply_to.and_then(|to| tops.get(&to).copied());
        if let Some(thread) = parent.and_then(|top| threads.get_mut(&top)) {
            tops.insert(post.id, thread.top.id);
            thread.replies.push(post);
            continue;
        }
        let opens = match post.kind {
            PostKind::Event => false,
            _ => !post.turn || answered.contains(&post.id),
        };
        if opens {
            tops.insert(post.id, post.id);
            let replies = Vec::new();
            threads.insert(post.id, Moving { top: post, replies });
        }
    }
    threads
}

/// Whether `post` can be unread for the owner.
fn tells(post: &Post) -> bool {
    post.sender != OWNER && !post.turn && post.kind != PostKind::Event
}

/// The owner's looks at the old conversation: its own row, and the newest
/// post that settled it, before which nothing counts.
struct Looked {
    row: Option<(i64, i64)>,
    settled: Option<(i64, i64)>,
}

impl Store {
    /// Give every top-level message of every standing topic a topic of its
    /// own, as [`Store::split_dm_thread`] does for one, with no event. The
    /// old conversation is no standing topic any more: its root, `yardd`'s
    /// note, is hidden as a turn message is, and its session stays readable.
    /// For the migration's transaction; does nothing when run again.
    pub(crate) fn move_direct_threads(&self) -> Result<(), StoreError> {
        let standing: Vec<(String, i64)> = self
            .conn
            .prepare("SELECT role, topic FROM standing_topics ORDER BY topic")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        for (role, root) in standing {
            self.move_conversation(&role, root)?;
        }
        self.record_direct_threads()
    }

    fn move_conversation(&self, role: &str, root: i64) -> Result<(), StoreError> {
        let replies = self.topic_replies(root)?;
        let marks: HashMap<i64, i64> = self
            .dm_marks(root, &replies)?
            .map_or_else(HashMap::new, |marks| marks.tops);
        let subscribers = self.subscriptions(root)?;
        let topic = Topic::new(self.post(root)?, replies.clone(), subscribers.clone());
        let looked = Looked {
            row: self.read_of(root)?,
            settled: topic.settled_by.as_ref().map(|post| (post.id, post.at.0)),
        };
        let followed = topic.subscribers.iter().any(|name| name == OWNER);
        let threads = threads_of(root, replies);
        let live = self.live_on(root)?;
        let mut shown = HashMap::new();
        for run in &live {
            shown.insert(run.id, self.owner_posts_shown(root, run.id)?);
        }
        for (top, thread) in &threads {
            self.conn
                .execute("UPDATE posts SET topic = NULL WHERE id = ?1", [top])?;
            for post in &thread.replies {
                self.conn.execute(
                    "UPDATE posts SET topic = ?2 WHERE id = ?1",
                    params![post.id, top],
                )?;
            }
            self.conn
                .execute("INSERT INTO topic_roots (root) VALUES (?1)", [top])?;
            for post in thread.posts() {
                self.note_names(post.id)?;
            }
            for (name, since) in &subscribers {
                self.conn.execute(
                    "INSERT INTO subscriptions (topic, name, since) VALUES (?1, ?2, ?3)",
                    params![top, name, since.0],
                )?;
            }
            self.conn.execute(
                "INSERT INTO direct_splits (root, role) VALUES (?1, ?2)",
                params![top, role],
            )?;
            self.keep_read(thread, &marks, &looked, followed)?;
        }
        // A thread that opens the conversation no longer continues it, one
        // split out earlier included.
        self.conn.execute(
            "UPDATE posts SET reply_to = NULL
             WHERE reply_to = ?1 AND topic IS NULL AND id IN (SELECT root FROM direct_splits)",
            [root],
        )?;
        // A file's shelf row names the thread its post is in now.
        self.conn.execute(
            "UPDATE shelf_items SET topic = COALESCE(
                 (SELECT COALESCE(p.topic, p.id) FROM files f JOIN posts p ON p.id = f.post
                  WHERE CAST(f.id AS TEXT) = shelf_items.ref), topic)
             WHERE topic = ?1 AND kind = 'file'",
            [root],
        )?;
        self.conn.execute(
            "INSERT INTO moved_conversations (role, topic, at) VALUES (?1, ?2, ?3)",
            params![role, root, self.now().0],
        )?;
        for hide in [
            "DELETE FROM standing_topics WHERE topic = ?1",
            "UPDATE posts SET turn = 1 WHERE id = ?1",
            "DELETE FROM topic_last WHERE root = ?1",
            "DELETE FROM live_roots WHERE root = ?1",
        ] {
            self.conn.execute(hide, [root])?;
        }
        for run in live {
            let shown = &shown[&run.id];
            self.move_run(role, &run, &threads, shown)?;
        }
        Ok(())
    }

    /// Give the thread the `reads` row that leaves each of its posts as read
    /// or unread as it was in the conversation, where a top-level message
    /// went by the conversation's row and a reply by its thread's. When one
    /// row can't say it, as when the owner read the replies and not the
    /// message, the thread is marked unread.
    fn keep_read(
        &self,
        thread: &Moving,
        tops: &HashMap<i64, i64>,
        looked: &Looked,
        followed: bool,
    ) -> Result<(), StoreError> {
        let top = thread.top.id;
        // A reply to an event was in the event's thread.
        let threaded = tops.get(&top);
        let own = self.read_of(threaded.copied().unwrap_or(top))?;
        let conversation = looked.row.map_or(0, |(post, _)| post);
        let settled = looked.settled.map_or(0, |(post, _)| post);
        let in_thread = own.map_or(conversation, |(post, _)| post);
        let mut post = in_thread.max(settled);
        if threaded.is_none() && conversation >= top {
            post = post.max(top);
        }
        // Only a reaction goes by the time, and it went by the
        // conversation's.
        let at = looked
            .row
            .map_or(0, |(_, at)| at)
            .max(looked.settled.map_or(0, |(_, at)| at));
        if own.is_some() || post > 0 || at > 0 {
            self.conn.execute(
                "INSERT INTO reads (topic, post, at) VALUES (?1, ?2, ?3)
                 ON CONFLICT (topic) DO UPDATE SET post = excluded.post, at = excluded.at",
                params![top, post, at],
            )?;
        }
        if !followed {
            return Ok(());
        }
        // What the thread now hides: all up to its row and its own settling.
        let hidden = Topic::new(thread.top.clone(), thread.replies.clone(), Vec::new())
            .settled_by
            .map_or(post, |by| post.max(by.id));
        let was_unread = |post: &Post| {
            let seen = match tops.contains_key(&post.id) {
                true => in_thread,
                false => conversation,
            };
            tells(post) && post.id > seen.max(settled)
        };
        if thread
            .posts()
            .any(|post| was_unread(post) && post.id <= hidden)
        {
            self.mark_unread(top, None)?;
        }
        Ok(())
    }

    /// Record the ordinary threads that are Direct by their subscribers, so
    /// each stays Direct when another role is tagged into it.
    fn record_direct_threads(&self) -> Result<(), StoreError> {
        let threads: Vec<(i64, String)> = self
            .conn
            .prepare(
                "SELECT l.root, l.direct_role FROM topic_last l JOIN posts p ON p.id = l.root
                 WHERE l.direct_role IS NOT NULL AND l.work IS NULL AND p.ticket IS NULL
                   AND p.kind IN ('post', 'question')
                   AND NOT EXISTS (SELECT 1 FROM standing_topics s WHERE s.topic = l.root)
                   AND NOT EXISTS (SELECT 1 FROM direct_splits s WHERE s.root = l.root)",
            )?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        for (root, role) in threads {
            if self.is_role(&role) {
                self.conn.execute(
                    "INSERT INTO direct_splits (root, role) VALUES (?1, ?2)",
                    params![root, role],
                )?;
            }
        }
        Ok(())
    }

    /// The queued and running activations on standing topic `root`.
    fn live_on(&self, root: i64) -> Result<Vec<Run>, StoreError> {
        Ok(self
            .conn
            .prepare(
                "SELECT id, role, state = 'running', uncapped, started_by FROM activations
                 WHERE state IN ('queued', 'running') AND subject_kind IN ('topic', 'post')
                   AND subject_id = ?1 AND ticket IS NULL AND standup IS NULL ORDER BY id",
            )?
            .query_map([root.to_string()], |row| {
                Ok(Run {
                    id: row.get(0)?,
                    role: row.get(1)?,
                    running: row.get(2)?,
                    uncapped: row.get(3)?,
                    started_by: row.get(4)?,
                })
            })?
            .collect::<Result<_, _>>()?)
    }

    /// The owner's posts in standing topic `root` that the session of
    /// activation `run` was given: written by the time it was last shown the
    /// conversation, or sent to it since.
    fn owner_posts_shown(&self, root: i64, run: i64) -> Result<BTreeSet<i64>, StoreError> {
        Ok(self
            .conn
            .prepare(
                "SELECT p.id FROM posts p WHERE p.topic = ?1 AND p.sender = ?3 AND (
                     EXISTS (SELECT 1 FROM writes w WHERE w.kind = 'post' AND w.ref = p.id
                         AND w.seq <= (SELECT s.shown_seq FROM sessions s
                             JOIN activations a ON a.session_id = s.id WHERE a.id = ?2))
                     OR EXISTS (SELECT 1 FROM sends s WHERE s.kind = 'post'
                         AND s.item = 'P-' || p.id AND s.state IN ('sent', 'held')
                         AND s.activation IN (SELECT b.id FROM activations a
                             JOIN activations b ON b.session_id = a.session_id WHERE a.id = ?2)))",
            )?
            .query_map(params![root, run, OWNER], |row| row.get(0))?
            .collect::<Result<_, _>>()?)
    }

    /// Point `run` at the thread it is about: a running one at the newest of
    /// the owner's posts it was shown, keeping its session, and a queued one
    /// at the oldest that waits, in a session of its own. One run answered
    /// the whole conversation, so each other thread that waits for `role`
    /// gets a queued run in its place.
    fn move_run(
        &self,
        role: &str,
        run: &Run,
        threads: &BTreeMap<i64, Moving>,
        shown: &BTreeSet<i64>,
    ) -> Result<(), StoreError> {
        // By the owner's newest post in each thread that has one.
        let newest = |shown_only: bool| {
            threads
                .iter()
                .flat_map(|(top, thread)| thread.posts().map(move |post| (post, *top)))
                .filter(|(post, _)| post.sender == OWNER)
                .filter(|(post, _)| !shown_only || shown.contains(&post.id))
                .max_by_key(|(post, _)| post.id)
                .map(|(_, top)| top)
        };
        let Some(latest) = newest(false).or_else(|| threads.keys().next_back().copied()) else {
            return Ok(());
        };
        let waits = |thread: &Moving| {
            let asked = thread
                .posts()
                .filter(|post| post.sender == OWNER && !shown.contains(&post.id))
                .map(|post| post.id)
                .max();
            let said = thread
                .posts()
                .filter(|post| post.sender == run.role)
                .map(|post| post.id)
                .max();
            asked.is_some_and(|asked| said.is_none_or(|said| said < asked))
        };
        let mut waiting: Vec<i64> = match run.role == role {
            true => threads
                .iter()
                .filter(|(_, thread)| waits(thread))
                .map(|(top, _)| *top)
                .collect(),
            false => Vec::new(),
        };
        let on = match run.running {
            true => newest(true).unwrap_or(latest),
            false => waiting.first().copied().unwrap_or(latest),
        };
        self.conn.execute(
            "UPDATE activations SET subject_kind = 'topic', subject_id = ?2 WHERE id = ?1",
            params![run.id, on.to_string()],
        )?;
        let topic = |root| Subject::of(SubjectKind::Topic, Some(root));
        if run.running {
            // It goes again only for what waits in its own thread.
            if !waiting.is_empty() && !waiting.contains(&on) {
                self.conn
                    .execute("UPDATE activations SET again = 0 WHERE id = ?1", [run.id])?;
            }
        } else {
            self.assign_session(run.id, &run.role, topic(on), None, false)?;
        }
        waiting.retain(|top| *top != on);
        for top in waiting {
            self.insert_activation(
                &run.role,
                topic(top),
                None,
                run.uncapped,
                &run.started_by,
                None,
                None,
            )?;
        }
        Ok(())
    }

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
                    out.addressee = Some(match new.sender == role {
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
            && self.direct_thread_role(root)?.as_deref() == Some(role))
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
        Ok(self.direct_thread_role(root)?.as_deref() == Some(role))
    }

    /// Whether `role` has or had one Direct conversation with the owner: how
    /// a retired role is known by its name.
    pub fn had_conversation(&self, role: &str) -> Result<bool, StoreError> {
        Ok(self.moved_at(role)?.is_some() || self.standing_topic(role)?.is_some())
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

/// A live activation on a standing topic.
struct Run {
    id: i64,
    role: String,
    running: bool,
    uncapped: bool,
    started_by: String,
}

#[cfg(test)]
#[path = "direct_migration_tests.rs"]
mod tests;
