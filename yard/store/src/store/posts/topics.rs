//! Reading, closing, reopening and renaming topics, and the seen checks.

use super::*;
use crate::store::YARDD;
use crate::store::standup::TELLS_OWNER;
use rusqlite::OptionalExtension;

// Shared by the read and upkeep, so pruning never removes a listable root.
fn live_listable() -> String {
    let settled = |column: &str| {
        format!(
            "(SELECT c.{column} FROM posts c WHERE c.topic = r.id AND {CLOSES} ORDER BY c.id DESC LIMIT 1)"
        )
    };
    let mark = |column: &str| {
        format!("COALESCE((SELECT d.{column} FROM reads d WHERE d.topic = r.id), 0)")
    };
    let (settled_id, settled_at) = (settled("id"), settled("at"));
    let closed = question_state::settled();
    let (read_post, read_at) = (mark("post"), mark("at"));
    format!(
        "(NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND {closed})
         OR EXISTS (SELECT 1 FROM reads d CROSS JOIN posts p ON p.id = d.topic
              WHERE d.marked IS NOT NULL AND COALESCE(p.topic, p.id) = r.id)
         OR (EXISTS (SELECT 1 FROM subscriptions m WHERE m.topic = r.id AND m.name = ?1)
           AND (EXISTS (SELECT 1 FROM posts p WHERE p.topic = r.id
                  AND p.sender <> ?1 AND p.kind NOT IN ('event', 'closed')
                  AND p.id > {read_post} AND {TELLS_OWNER}
                  AND (EXISTS (SELECT 1 FROM standups s WHERE s.topic = r.id)
                    OR p.id > {settled_id}))
             OR EXISTS (SELECT 1 FROM posts p JOIN reactions x ON x.post_id = p.id
                  WHERE (p.id = r.id OR p.topic = r.id)
                  AND p.sender = ?1 AND x.\"by\" <> ?1
                  AND x.at > {read_at} AND x.at > {settled_at}))))"
    )
}

impl Store {
    /// Every topic for tests and diagnostics that explicitly need the whole
    /// board. Request paths use live sets and keyed metadata pages.
    #[cfg(any(test, feature = "test-support"))]
    pub fn all_topics(&self) -> Result<Vec<Topic>, StoreError> {
        let mut topics = Vec::new();
        self.visit_topics(|topic| {
            topics.push(topic);
            Ok(())
        })?;
        Ok(topics)
    }

    /// Visit the full board for test-only reference reads, retaining only
    /// the visitor's current topic and its selected page.
    #[cfg(any(test, feature = "test-support"))]
    pub fn visit_topics(
        &self,
        mut visit: impl FnMut(Topic) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        // A snapshot, or the test reference mark-all-read's write.
        let _snapshot = match self.conn.is_autocommit() {
            true => Some(rusqlite::Transaction::new_unchecked(
                &self.conn,
                rusqlite::TransactionBehavior::Deferred,
            )?),
            false => None,
        };
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM posts r WHERE r.topic IS NULL
               AND EXISTS (SELECT 1 FROM topic_roots t WHERE t.root = r.id)
             ORDER BY r.id"
        ))?;
        for root in statement.query_map([], row_post)? {
            visit(self.read_topic(root?)?)?;
        }
        Ok(())
    }

    /// The roots of the topics that continue the topic of root `root`:
    /// each root whose `reply_to` is a post of that topic, oldest first.
    pub fn continued_in(&self, root: i64) -> Result<Vec<i64>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT r.id FROM posts r WHERE r.topic IS NULL
               AND EXISTS (SELECT 1 FROM topic_roots t WHERE t.root = r.id)
               AND r.reply_to IN (SELECT id FROM posts WHERE id = ?1 OR topic = ?1)
             ORDER BY r.id",
        )?;
        let rows = statement.query_map([root], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Point root `to` at the thread of root `from` it continues: its
    /// `reply_to`, the plain pointer a root may carry (console-api.md,
    /// `POST /api/topics`). A post in a thread names no addressee, so a
    /// root is written with none and pointed here after.
    pub fn point_continues(&self, to: i64, from: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE posts SET reply_to = ?2 WHERE id = ?1 AND topic IS NULL AND reply_to IS NULL",
            params![to, from],
        )?;
        Ok(())
    }

    /// Write the `event` in the thread of root `from` that says the thread
    /// of root `to` continues it.
    pub fn note_continued(&self, from: i64, to: i64) -> Result<Post, StoreError> {
        let root = self.post(from)?;
        self.topic_event(&root, Some(to), format!("Continues in #{to}"))
    }

    /// Write an `event` from `yardd` in the topic of `root`, open or closed:
    /// one plain sentence that makes no one owe and starts nothing.
    pub(in crate::store) fn topic_event(
        &self,
        root: &Post,
        reply_to: Option<i64>,
        body: String,
    ) -> Result<Post, StoreError> {
        self.thread_event(root, YARDD, reply_to, body, None)
    }

    /// Write an `event` from `sender` in the topic of `root`, `detail` the
    /// words that tell what it settles.
    pub(super) fn thread_event(
        &self,
        root: &Post,
        sender: &str,
        reply_to: Option<i64>,
        body: String,
        detail: Option<String>,
    ) -> Result<Post, StoreError> {
        self.insert_post(Post {
            id: 0,
            at: self.now(),
            sender: sender.to_string(),
            addressee: "all".to_string(),
            kind: PostKind::Event,
            ticket: root.ticket,
            reply_to,
            body,
            topic: Some(root.id),
            tags: Vec::new(),
            fyi: Vec::new(),
            decision: None,
            detail,
            card: None,
            card_text: None,
            card_answer: None,
            turn: false,
            revision: 1,
            edited: false,
        })
    }

    /// The owner dismisses the alerts and questions `ids`: roots, or
    /// questions inside a thread, each named by its own id
    /// (console-api.md, Needs you, Dismiss). An alert gets one `event` from
    /// `owner` in its thread, which takes it out of Needs you and leaves it
    /// unresolved. A question is withdrawn: `yardd` resolves its thread with
    /// the card-resolved event "Dismissed by the owner", so it leaves Needs
    /// you, an answer to it is refused as settled, nothing is recorded as an
    /// answer, and the event starts no activation. The owner's read mark
    /// moves to the event, so the thread is not unread by anything before
    /// it, opened or not (t-1143); a later reply is unread as before. All or
    /// nothing: `Board` when `ids` is empty or names a post that is not an
    /// alert root or a question addressed to `owner`, and then nothing is
    /// written. A question inside a thread is settled alone
    /// ([`Store::settle_question`]): its thread, the thread's read mark and
    /// every other question stay as they are. One already dismissed,
    /// answered, resolved or closed changes nothing. Returns how many roots
    /// and how many questions inside a thread were dismissed.
    pub fn dismiss_waiting(&self, ids: &[i64]) -> Result<usize, StoreError> {
        if ids.is_empty() {
            return Err(StoreError::Board(
                "name at least one alert or question".to_string(),
            ));
        }
        self.joined(|| {
            let (mut topics, mut inside) = (Vec::new(), Vec::new());
            for &id in ids {
                let post = match self.post(id) {
                    Ok(post) => post,
                    Err(StoreError::NoPost(_)) => return Err(not_dismissable(id)),
                    Err(error) => return Err(error),
                };
                let waiting = matches!(post.kind, PostKind::Alert | PostKind::Question)
                    && post.addressee == OWNER;
                if waiting && post.kind == PostKind::Question && post.topic.is_some() {
                    inside.push(post);
                    continue;
                }
                if !waiting || !self.is_root(&post)? {
                    return Err(not_dismissable(id));
                }
                topics.push(self.topic(id)?);
            }
            let mut dismissed = 0;
            for question in inside {
                match self.settle_question(&question, QuestionState::Dismissed, DISMISSED) {
                    Ok(_) => dismissed += 1,
                    Err(StoreError::QuestionSettled(_)) => {}
                    Err(error) => return Err(error),
                }
            }
            let mut done = std::collections::HashSet::new();
            for topic in topics {
                let root = topic.root.id;
                if !done.insert(root) || topic.owed(OWNER).all(|post| post.id != root) {
                    continue;
                }
                let event = if topic.root.kind == PostKind::Question {
                    self.resolve_topic_waking(topic.root.id, YARDD, Some(DISMISSED), None, false)?
                } else {
                    let body = "You dismissed this alert".to_string();
                    self.thread_event(
                        &topic.root,
                        OWNER,
                        Some(topic.root.id),
                        body,
                        Some(super::DISMISSED_DETAIL.to_string()),
                    )?
                };
                // Seen: dismissed from the list, it is not unread (t-1143).
                // Another question that waits in the thread may be.
                if self.topic(root)?.needs(OWNER).is_none() {
                    self.mark_read(root, event.id)?;
                }
                dismissed += 1;
            }
            Ok(dismissed)
        })
    }

    /// Whether `name` is subscribed to the thread of root `root`.
    pub fn is_subscribed(&self, root: i64, name: &str) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM subscriptions WHERE topic = ?1 AND name = ?2)",
            params![root, name],
            |row| row.get(0),
        )?)
    }

    /// Subscribe `name` to the thread of root `root`; a name already
    /// subscribed keeps its time. Writes no post.
    pub(in crate::store) fn subscribe(&self, root: i64, name: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT OR IGNORE INTO subscriptions (topic, name, since) VALUES (?1, ?2, ?3)",
            params![root, name, self.now().0],
        )?;
        Ok(())
    }

    /// The subscribers of the thread of root `root`, with when each
    /// subscribed, in that order, ties broken by name.
    pub(in crate::store) fn subscriptions(
        &self,
        root: i64,
    ) -> Result<Vec<(String, Timestamp)>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT name, since FROM subscriptions WHERE topic = ?1 ORDER BY since, name",
        )?;
        let rows = statement.query_map([root], |row| Ok((row.get(0)?, Timestamp(row.get(1)?))))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The subscribers of the thread of root `root`, in the order they
    /// subscribed, ties broken by name.
    pub fn subscribers(&self, root: i64) -> Result<Vec<String>, StoreError> {
        Ok(self
            .subscriptions(root)?
            .into_iter()
            .map(|(name, _)| name)
            .collect())
    }

    /// `yard topic subscribe`: subscribe `name`, a configured role or the
    /// owner, to the thread `id` is in (console-api.md, The board,
    /// Subscriptions). Subscribing again changes nothing. Returns the
    /// root's id.
    pub fn subscribe_topic(&self, id: i64, name: &str) -> Result<i64, StoreError> {
        self.check_subscriber(name)?;
        let tx = self.join()?;
        let root = self.topic_root(id)?;
        self.subscribe(root.id, name)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(root.id)
    }

    /// `yard topic unsubscribe`: `name` stops getting the posts of the
    /// thread `id` is in. Unsubscribing a thread `name` is not subscribed
    /// to changes nothing. Returns the root's id.
    pub fn unsubscribe_topic(&self, id: i64, name: &str) -> Result<i64, StoreError> {
        self.check_subscriber(name)?;
        let tx = self.join()?;
        let root = self.topic_root(id)?;
        self.conn.execute(
            "DELETE FROM subscriptions WHERE topic = ?1 AND name = ?2",
            params![root.id, name],
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(root.id)
    }

    /// A name that may subscribe: the owner or a configured role.
    fn check_subscriber(&self, name: &str) -> Result<(), StoreError> {
        check_name(name)?;
        match name == OWNER || self.routing.roles.iter().any(|role| role == name) {
            true => Ok(()),
            false => Err(StoreError::Board(format!(
                "{name} may not subscribe: only a configured role or the owner may"
            ))),
        }
    }

    /// Whether `post`, in no topic, is a root: a question, or a post, decision, alert or park recorded as a root when
    /// written (an alert to the owner written since topics had members, one
    /// from `yardd` to a role written since Amendment 15, a park written
    /// before a park's notice went in no thread). A post recording a press
    /// of a button is no root, and nor is a park's notice since then.
    pub fn is_root(&self, post: &Post) -> Result<bool, StoreError> {
        Ok(post.topic.is_none()
            && match post.kind {
                PostKind::Question => true,
                // A decision written since R19 (roles.md section 2b) is a
                // root: its ratification and objections reply in it.
                PostKind::Post | PostKind::Decision | PostKind::Alert | PostKind::Park => {
                    self.conn.query_row(
                        "SELECT EXISTS (SELECT 1 FROM topic_roots WHERE root = ?1)",
                        [post.id],
                        |row| row.get(0),
                    )?
                }
                _ => false,
            })
    }

    /// Whether `post` records a press of a button ([`Store::action_post`]):
    /// a `post` to `all` in no thread that is no root.
    pub fn is_press(&self, post: &Post) -> Result<bool, StoreError> {
        Ok(post.kind == PostKind::Post
            && post.topic.is_none()
            && post.addressee == "all"
            && !self.is_root(post)?)
    }

    /// Resolve the thread `id` is in: `yardd`'s `event` with detail
    /// [`RESOLVED_DETAIL`] and `text` (when given) as its clearing line,
    /// replying to `id`. A thread is never closed (console-api.md, The
    /// board): this settles it, so its park or alert
    /// leaves Needs you and the thread reads as resolved, and posts into it
    /// go on. `yardd` resolves by its own rules when a cause ends. Beside
    /// it, a stand-up's chair (and the owner) resolves the stand-up, which
    /// applies its changes (roles.md section 4), and a role resolves an
    /// alert to it whose cause `yardd` does not see. Every other resolution
    /// is refused, and so is one of a thread already settled, writing
    /// nothing.
    pub fn resolve_topic(&self, id: i64, by: &str, text: Option<&str>) -> Result<Post, StoreError> {
        self.resolve_topic_seen(id, by, text, None)
    }

    /// [`Store::resolve_topic`], refused with [`StoreError::Stale`] when the
    /// topic holds a post after `seen` that is not an `event` and not
    /// `by`'s own. With no `seen`, an activation's resolution is checked
    /// against what its session has read ([`Store::activation_seen`]).
    pub fn resolve_topic_seen(
        &self,
        id: i64,
        by: &str,
        text: Option<&str>,
        seen: Option<i64>,
    ) -> Result<Post, StoreError> {
        self.resolve_topic_waking(id, by, text, seen, true)
    }

    /// [`Store::resolve_topic_seen`]. With `wake` false, a commitment the
    /// resolution fires (`topic:<id>:closed`) still writes its `due` post
    /// and is marked fired, but starts no activation for its role.
    pub(in crate::store) fn resolve_topic_waking(
        &self,
        id: i64,
        by: &str,
        text: Option<&str>,
        seen: Option<i64>,
        wake: bool,
    ) -> Result<Post, StoreError> {
        check_sender(by)?;
        let tx = self.join()?;
        let root = self.topic_root(id)?;
        self.given_seen(root.id, seen)?;
        self.refuse_settled(root.id)?;
        let yardd = by == YARDD;
        let standup = self.standup_of_topic(root.id)?;
        if !yardd {
            match standup {
                Some(_) => self.check_standup_close(by)?,
                None => self.check_may_resolve(&root, by)?,
            }
            // An activation resolves only what it has read, as it replies.
            self.check_seen(by, Some(root.id), seen)?;
        }
        let text = text.map(str::trim).filter(|text| !text.is_empty());
        if !yardd && by != OWNER && text.is_none() {
            self.check_reason_given(&root)?;
        }
        let body = match (yardd, text) {
            (true, Some(text)) => text.to_string(),
            (true, None) => "Resolved".to_string(),
            (false, Some(text)) => format!("{} resolved this: {text}", role_name(by)),
            (false, None) => format!("{} resolved this", role_name(by)),
        };
        let body = self.keeping_hosts_of(YARDD, || self.redacted(&body))?;
        let event = self.insert_post(Post {
            id: 0,
            at: self.now(),
            sender: YARDD.to_string(),
            addressee: "all".to_string(),
            kind: PostKind::Event,
            ticket: root.ticket,
            reply_to: Some(id),
            body,
            topic: Some(root.id),
            tags: Vec::new(),
            fyi: Vec::new(),
            decision: None,
            detail: Some(RESOLVED_DETAIL.to_string()),
            card: None,
            card_text: None,
            card_answer: None,
            turn: false,
            revision: 1,
            edited: false,
        })?;
        self.detach_closed(root.id)?;
        // The resolution applies the unobjected changes and drops the rest,
        // in this transaction.
        if let Some(standup) = standup {
            self.close_standup(standup)?;
        }
        self.keep_open_for_questions(&root, event.id)?;
        self.alert_closed(&root, by, text)?;
        self.fire_on_post_waking(&event, wake)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(event)
    }

    /// Who besides `yardd` may resolve the thread of `root`, outside a
    /// stand-up: the role an alert at its root is sent to, while `yardd`
    /// does not see the alert's cause ([`Store::check_alert_close`]).
    fn check_may_resolve(&self, root: &Post, by: &str) -> Result<(), StoreError> {
        let own_alert = root.kind == PostKind::Alert
            && root.sender == YARDD
            && root.addressee == by
            && by != OWNER;
        if !own_alert {
            return Err(StoreError::Board(format!(
                "thread {} is not resolved by {by}: a thread never closes; yardd resolves it \
                 when its cause ends, a stand-up's chair resolves the stand-up, and a role \
                 resolves an alert sent to it",
                root.id
            )));
        }
        self.check_alert_close(root, by)
    }

    /// Rename the thread `id` is in: store `title` on its root, trimmed,
    /// and append an `event` naming who renamed it and the old title. The
    /// owner renames any thread; a role, one it is subscribed to. Posts stay
    /// as written. Fails, writing nothing, on a title [`check_title`]
    /// refuses.
    pub fn rename_topic(&self, id: i64, by: &str, title: &str) -> Result<Post, StoreError> {
        let title = self.redacted(&check_title(title).map_err(StoreError::Board)?)?;
        if by != OWNER && !self.routing.roles.iter().any(|role| role == by) {
            return Err(StoreError::Board(format!(
                "{by} may not rename a thread: only a configured role or the owner may"
            )));
        }
        let tx = self.join()?;
        let topic = self.topic(id)?;
        let root = &topic.root;
        if by != OWNER && !self.is_subscribed(root.id, by)? {
            return Err(StoreError::NotAParty {
                name: by.to_string(),
                topic: root.id,
            });
        }
        self.conn.execute(
            "UPDATE posts SET title = ?2 WHERE id = ?1",
            params![root.id, title],
        )?;
        let who = role_name(by);
        let body = format!("{who} renamed this thread from {}", topic.title());
        let event = self.topic_event(root, Some(root.id), body)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(event)
    }

    /// The tickets filed by an activation that a thread started
    /// (console-api.md, `refs[]`, `made_here`), ascending: one whose subject
    /// is a post or topic among `posts`, or a park event of ticket `parked`
    /// (each with the seq, for the caller to match to its park thread).
    pub fn tickets_filed_from(
        &self,
        posts: &[i64],
        parked: Option<TicketId>,
    ) -> Result<Vec<(TicketId, Option<i64>)>, StoreError> {
        // `subject_id` is text: `4`, or `E-9` for a `due` subject.
        let posts: Vec<String> = posts.iter().map(ToString::to_string).collect();
        let posts = serde_json::to_string(&posts)?;
        // Search subjects first, then their tickets, rather than scanning tickets.
        let rows = self
            .conn
            .prepare(
                "SELECT t.id, CASE a.subject_kind WHEN 'park' THEN CAST(a.subject_id AS INTEGER) END
                 FROM activations a CROSS JOIN tickets t ON a.id = t.activation
                 WHERE (a.subject_kind IN ('post', 'topic')
                        AND a.subject_id IN (SELECT value FROM json_each(?1)))
                    OR (a.subject_kind = 'park' AND ?2 IS NOT NULL
                        AND a.subject_id IN (SELECT CAST(seq AS TEXT) FROM events WHERE ticket_id = ?2))
                 ORDER BY t.id",
            )?
            .query_map(params![posts, parked.map(|t| t.0)], |row| {
                Ok((TicketId(row.get(0)?), row.get(1)?))
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// The title a rename stored on thread root `root`; `""` when none.
    pub fn stored_title(&self, root: i64) -> Result<String, StoreError> {
        let title: Option<String> =
            self.conn
                .query_row("SELECT title FROM posts WHERE id = ?1", [root], |row| {
                    row.get(0)
                })?;
        Ok(title.unwrap_or_default())
    }

    /// The topic any of its posts is in.
    pub fn topic(&self, id: i64) -> Result<Topic, StoreError> {
        let root = self.topic_root(id)?;
        self.read_topic(root)
    }

    /// The topic of root `root`: its replies, subscribers and stored title.
    pub(super) fn read_topic(&self, root: Post) -> Result<Topic, StoreError> {
        let replies = self.topic_replies(root.id)?;
        self.topic_with(root, replies)
    }

    /// Read just the replies after a cursor, retaining the current thread state
    /// and newest visible post even when neither is in the returned slice.
    pub fn topic_after(&self, id: i64, after: i64) -> Result<(Topic, i64), StoreError> {
        self.reading(|| self.topic_after_in_snapshot(id, after))
    }

    /// The post that settled the root of the open thread `root`, when the
    /// thread was reopened since.
    fn settled_before_reopening(&self, root: i64) -> Result<Option<i64>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT c.id FROM posts c WHERE c.topic = ?1
                       AND EXISTS (SELECT 1 FROM posts o WHERE o.topic = ?1 AND {})
                       AND {CLOSES}
                     ORDER BY c.id DESC LIMIT 1",
                    question_state::REOPENS
                ),
                [root],
                |row| row.get(0),
            )
            .optional()?)
    }

    fn topic_after_in_snapshot(&self, id: i64, after: i64) -> Result<(Topic, i64), StoreError> {
        let root = self.topic_root(id)?;
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM posts WHERE topic = ?1 AND id > ?2 AND kind <> 'closed' ORDER BY id"
        ))?;
        let replies = statement
            .query_map(rusqlite::params![root.id, after], row_post)?
            .collect::<Result<Vec<_>, _>>()?;
        let (newest, closed): (i64, Option<i64>) = self.conn.query_row(
            "SELECT MAX(?1, COALESCE((SELECT id FROM posts WHERE topic = ?1 AND kind <> 'closed' ORDER BY id DESC LIMIT 1), ?1)), closed_id FROM topic_last WHERE root = ?1",
            [root.id], |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let mut topic = self.topic_with(root, replies)?;
        topic.open = closed.is_none();
        // What settled it may be before `after`, and the root's state is read from it.
        // A thread reopened since keeps it, and only then is it looked for.
        let settled = match closed {
            Some(id) => Some(id),
            None => self.settled_before_reopening(topic.root.id)?,
        };
        topic.settled_by = settled.map(|id| self.post(id)).transpose()?;
        Ok((topic, newest))
    }

    /// The topic of root `root` with no replies read, for its title, root
    /// and subscribers only: it reads as open whatever its replies did.
    pub fn topic_head(&self, root: i64) -> Result<Topic, StoreError> {
        self.topic_with(self.post(root)?, Vec::new())
    }

    fn topic_with(&self, root: Post, replies: Vec<Post>) -> Result<Topic, StoreError> {
        let subscriptions = self.subscriptions(root.id)?;
        let (title, ticket_title) = self.conn.query_row(
            "SELECT p.title, t.title FROM posts p
             LEFT JOIN tickets t ON t.id = p.ticket WHERE p.id = ?1",
            [root.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let mut topic = Topic::new(root, replies, subscriptions);
        topic.stored_title = title;
        topic.ticket_title = ticket_title;
        Ok(topic)
    }

    /// The id before the first post written at or after `at`, or the newest
    /// post's: a lower bound for reading the posts of a recent window by
    /// key, not by a scan of every post.
    pub fn post_id_before(&self, at: Timestamp) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COALESCE((SELECT MIN(id) FROM posts WHERE at >= ?1) - 1,
                             (SELECT COALESCE(MAX(id), 0) FROM posts))",
            [at.0],
            |row| row.get(0),
        )?)
    }

    /// The open topics `name` is subscribed to, oldest first.
    pub fn open_topics(&self, name: &str) -> Result<Vec<Topic>, StoreError> {
        self.topics_of(name, true)
    }

    /// The settled topics `name` is subscribed to: a root question
    /// answered, or resolved by `yardd`; oldest first.
    #[cfg(any(test, feature = "test-support"))]
    pub fn settled_topics(&self, name: &str) -> Result<Vec<Topic>, StoreError> {
        self.topics_of(name, false)
    }

    fn topics_of(&self, name: &str, open: bool) -> Result<Vec<Topic>, StoreError> {
        check_name(name)?;
        // One snapshot for the roots and their replies, so a resolution that
        // lands between the two reads cannot leave a settled topic in the list; the
        // caller's own transaction when one is open.
        let _snapshot = match self.conn.is_autocommit() {
            true => Some(rusqlite::Transaction::new_unchecked(
                &self.conn,
                rusqlite::TransactionBehavior::Deferred,
            )?),
            false => None,
        };
        let columns = COLUMNS
            .split(", ")
            .map(|column| format!("r.{column}"))
            .collect::<Vec<_>>()
            .join(", ");
        // The open ones are among `live_roots` (a root leaves it only when
        // settled or not listable): the read costs no closed topic (t-1189).
        let from = match open {
            true => "live_roots l CROSS JOIN posts r ON r.id = l.root",
            false => "posts r",
        };
        let roots: Vec<Post> = self
            .conn
            .prepare(&format!(
                "SELECT {columns}
                 FROM {from} JOIN subscriptions m ON m.topic = r.id AND m.name = ?1
                 WHERE r.topic IS NULL
                   AND ?2 = NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND {})
                 ORDER BY r.id",
                question_state::settled()
            ))?
            .query_map(params![name, open], row_post)?
            .collect::<Result<_, _>>()?;
        roots
            .into_iter()
            .map(|root| self.read_topic(root))
            .collect()
    }

    /// The topics the owner's badge reads can show (nav, needs-you, inbox):
    /// every open topic, whoever its subscribers are;
    /// a closed one the owner is subscribed to that holds a post not the
    /// owner's, or a reaction to the owner's post, after its settling and
    /// after the owner's mark; and every thread marked unread. A superset of what those reads
    /// list, for the console to apply its exact rules to: their cost is set
    /// by what they show, not by how many topics have closed (t-1189).
    /// Oldest first.
    pub fn live_topics(&self) -> Result<Vec<Topic>, StoreError> {
        self.live_topics_for(None)
    }

    /// Direct only needs live topics recorded for that role.
    pub fn live_direct_topics(&self, role: &str) -> Result<Vec<Topic>, StoreError> {
        self.live_topics_for(Some(role))
    }

    fn live_topics_for(&self, role: Option<&str>) -> Result<Vec<Topic>, StoreError> {
        let snapshot = match self.conn.is_autocommit() {
            true => Some(rusqlite::Transaction::new_unchecked(
                &self.conn,
                rusqlite::TransactionBehavior::Deferred,
            )?),
            false => None,
        };
        // A read still applies the exact test to the superset.
        let listable = live_listable();
        let roots: Vec<Post> = self
            .conn
            .prepare(&format!(
                "SELECT {COLUMNS} FROM live_roots l CROSS JOIN posts r ON r.id = l.root
                 WHERE r.topic IS NULL AND {listable}
                   AND (?2 IS NULL OR EXISTS (SELECT 1 FROM topic_last t WHERE t.root = r.id AND t.direct_role = ?2))
                 ORDER BY r.id"
            ))?
            .query_map(params![OWNER, role], row_post)?
            .collect::<Result<_, _>>()?;
        let topics = roots
            .into_iter()
            .map(|root| self.read_topic(root))
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(snapshot) = snapshot {
            snapshot.commit()?;
        }
        Ok(topics)
    }

    /// Remove stale candidates during dispatcher upkeep, never while serving a read.
    pub fn prune_live_roots(&self) -> Result<usize, StoreError> {
        let listable = live_listable();
        Ok(self.conn.execute(
            &format!(
                "DELETE FROM live_roots WHERE root IN
                (SELECT r.id FROM live_roots l CROSS JOIN posts r ON r.id = l.root
                 WHERE NOT (r.topic IS NULL AND {listable}))"
            ),
            [OWNER],
        )?)
    }

    /// When the newest post of channel `work` was written, closed topics
    /// included: none with no topic in it. From `topic_last`, so it costs
    /// no more with more closed topics (t-1189).
    pub fn work_last(&self, work: i64) -> Result<Option<i64>, StoreError> {
        Ok(self.conn.query_row(
            "SELECT MAX(last_at) FROM topic_last WHERE work = ?1",
            [work],
            |row| row.get(0),
        )?)
    }

    /// When the newest post of a Direct thread with `role` was written.
    pub fn direct_last(&self, role: &str) -> Result<Option<i64>, StoreError> {
        Ok(self.conn.query_row(
            "SELECT MAX(last_at) FROM topic_last WHERE direct_role = ?1",
            [role],
            |row| row.get(0),
        )?)
    }

    /// When the newest post of a thread of the owner's with no channel that
    /// is Direct with none of `roles` was written.
    pub fn general_last(&self, roles: &[&str]) -> Result<Option<i64>, StoreError> {
        // Eligibility is maintained when a topic or its posts change.
        let mut newest: Option<i64> = self
            .conn
            .query_row(
                "SELECT last_at FROM console_general_last ORDER BY last_at DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        // The Direct threads with a name that is no configured role: hop
        // from one such name to the next on the index.
        let mut after = String::new();
        loop {
            let next: Option<String> = self.conn.query_row(
                "SELECT MIN(direct_role) FROM topic_last WHERE direct_role > ?1",
                [&after],
                |row| row.get(0),
            )?;
            let Some(name) = next else {
                return Ok(newest);
            };
            if !roles.contains(&name.as_str()) {
                let last: Option<i64> = self.conn.query_row(
                    "SELECT MAX(l.last_at) FROM topic_last l
                     WHERE l.direct_role = ?1 AND NOT EXISTS (SELECT 1 FROM direct_splits s WHERE s.root = l.root)",
                    [&name],
                    |row| row.get(0),
                )?;
                newest = newest.max(last);
            }
            after = name;
        }
    }

    /// The root of the topic `id` is in: the post itself when it is a root,
    /// else the one its `topic` names.
    pub(in crate::store) fn topic_root(&self, id: i64) -> Result<Post, StoreError> {
        let post = self.post(id)?;
        match post.topic {
            Some(root) => self.post(root),
            None if self.is_root(&post)? => Ok(post),
            None => Err(StoreError::NotInTopic(id)),
        }
    }

    pub(in crate::store) fn topic_replies(&self, root: i64) -> Result<Vec<Post>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM posts WHERE topic = ?1 AND kind <> 'closed' ORDER BY id"
        ))?;
        let rows = statement.query_map([root], row_post)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The `--seen` given for a post into the topic of root `root`, or why it
    /// is refused: it names no post, or a post of another topic.
    pub(super) fn given_seen(
        &self,
        root: i64,
        seen: Option<i64>,
    ) -> Result<Option<i64>, StoreError> {
        let Some(id) = seen else {
            return Ok(None);
        };
        let post = self.post(id).map_err(|error| match error {
            StoreError::NoPost(_) => StoreError::BadSeen(format!("--seen {id} names no post")),
            error => error,
        })?;
        if post.id != root && post.topic != Some(root) {
            return Err(StoreError::BadSeen(format!(
                "--seen {id} is not a post in topic {root}"
            )));
        }
        Ok(Some(id))
    }

    /// Refuse a post by `sender` into the topic of root `topic` when the
    /// topic holds a post after `seen` that is not an `event` and not
    /// `sender`'s own. With no `seen`, an activation's post is checked
    /// against [`Store::activation_seen`], and any other is not checked. A
    /// `seen` on a root post, or naming no post of the topic, is refused.
    pub(super) fn check_seen(
        &self,
        sender: &str,
        topic: Option<i64>,
        seen: Option<i64>,
    ) -> Result<(), StoreError> {
        let Some(root) = topic else {
            return match seen {
                Some(_) => Err(StoreError::BadSeen(
                    "--seen is for a post into a thread: a reply, an answer or a question \
                     in one; a new topic is never stale"
                        .into(),
                )),
                None => Ok(()),
            };
        };
        let seen = match self.given_seen(root, seen)? {
            Some(id) => id,
            None => match self.activation_seen(sender, root)? {
                Some(id) => id,
                None => return Ok(()),
            },
        };
        // The root counts when the session was not shown it.
        let mut newer = self.topic_replies(root)?;
        newer.insert(0, self.post(root)?);
        newer.retain(|post| post.id > seen);
        if newer
            .iter()
            .any(|post| post.kind != PostKind::Event && post.sender != sender)
        {
            let newest = newer.last().map_or(seen, |post| post.id);
            return Err(StoreError::Stale {
                seen,
                newest,
                newer,
            });
        }
        Ok(())
    }

    /// The newest post of topic `root` that the session of `role`'s
    /// activation, when this store writes for one, has read: the larger of
    /// the newest written at or before the session's `shown_seq`
    /// (roles.md section 10) and the newest with a `message.delivered` for
    /// the session (harness.md section 2), or 0 when it has neither: a topic
    /// the session was never shown counts its root and every reply as unread.
    /// `None` outside an activation: only then is nothing checked.
    pub(in crate::store) fn activation_seen(
        &self,
        role: &str,
        root: i64,
    ) -> Result<Option<i64>, StoreError> {
        let Some(activation) = self.activation_of(role) else {
            return Ok(None);
        };
        let shown: Option<i64> = self.conn.query_row(
            "SELECT MAX(p.id) FROM posts AS p
             JOIN writes AS w ON w.kind = 'post' AND w.ref = p.id
             WHERE (p.id = ?2 OR p.topic = ?2)
               AND w.seq <= (SELECT s.shown_seq FROM sessions AS s
                             JOIN activations AS a ON a.session_id = s.id
                             WHERE a.id = ?1)",
            params![activation, root],
            |row| row.get(0),
        )?;
        // A delivery names the job it went to: the key of any activation of
        // this session.
        let delivered: Option<i64> = self.conn.query_row(
            "SELECT MAX(p.id) FROM events AS e
             JOIN posts AS p ON p.id = json_extract(e.payload, '$.post')
             WHERE e.name = 'message.delivered'
               AND (p.id = ?2 OR p.topic = ?2)
               AND json_extract(e.payload, '$.job') IN (
                   SELECT 't-0-activation-' || b.queued_at || '-' || b.id
                   FROM activations AS a
                   JOIN activations AS b ON b.session_id = a.session_id
                   WHERE a.id = ?1)",
            params![activation, root],
            |row| row.get(0),
        )?;
        // An activation without a ticket has no event: its delivery is the
        // `sent` or `held` row of `sends` (answer_send), for any activation
        // of the session.
        let sent: Option<i64> = self.conn.query_row(
            "SELECT MAX(p.id) FROM sends AS s
             JOIN posts AS p ON s.item = 'P-' || p.id
             WHERE s.kind = 'post' AND s.state IN ('sent', 'held')
               AND (p.id = ?2 OR p.topic = ?2)
               AND s.activation IN (
                   SELECT b.id FROM activations AS a
                   JOIN activations AS b ON b.session_id = a.session_id
                   WHERE a.id = ?1)",
            params![activation, root],
            |row| row.get(0),
        )?;
        Ok(Some(
            shown
                .unwrap_or(0)
                .max(delivered.unwrap_or(0))
                .max(sent.unwrap_or(0)),
        ))
    }

    /// Run `write` with the post it writes quoting `quoted`, saved before
    /// anything reads whom the post goes to.
    pub fn with_quote<T>(&self, quoted: Option<i64>, write: impl FnOnce() -> T) -> T {
        let was = self.quoting.replace(quoted);
        let out = write();
        self.quoting.set(was);
        out
    }

    /// Record that `post` quotes `quoted` (console-cards.md, A quoted post):
    /// the writer chose it, with `yard post --quote` or the owner's Reply
    /// control. Refused, writing nothing, when `post` is in no thread, or
    /// `quoted` is `post` itself or no earlier post of its thread. Call it in
    /// the transaction that wrote `post`, so a refusal leaves no post either.
    pub fn quote_post(&self, post: &Post, quoted: i64) -> Result<(), StoreError> {
        let Some(root) = post.topic else {
            return Err(StoreError::Board(format!(
                "--quote names a post of the reply's thread; post {} opens a thread, so it \
                 quotes nothing",
                post.id
            )));
        };
        let same = match self.topic_root(quoted) {
            Ok(found) => found.id == root && quoted < post.id,
            Err(StoreError::NoPost(_) | StoreError::NotInTopic(_)) => false,
            Err(error) => return Err(error),
        };
        if !same {
            return Err(StoreError::Board(format!(
                "--quote {quoted} is not an earlier post of thread {root}: a post quotes only \
                 one of its own thread"
            )));
        }
        self.conn.execute(
            "UPDATE posts SET quote = ?2 WHERE id = ?1",
            params![post.id, quoted],
        )?;
        Ok(())
    }

    /// Withdraw, as `yardd`, every question to the owner on `ticket` that is
    /// still waiting for an answer, `keep_list` ones included. A root's thread
    /// is resolved with `yardd`'s card-resolved event,
    /// `text` its line, so it leaves Needs you, an answer to it is refused as
    /// settled, and nothing is recorded as an answer (console-api.md, Kinds,
    /// `question`). One inside a thread is settled alone
    /// ([`Store::settle_question`]). An `event` starts no activation, and
    /// every other question stays as it is. Returns the questions withdrawn.
    pub fn withdraw_questions(&self, ticket: TicketId, text: &str) -> Result<Vec<i64>, StoreError> {
        let questions: Vec<i64> = self
            .conn
            .prepare(
                "SELECT id FROM posts
                 WHERE kind = 'question' AND addressee = ?1 AND ticket = ?2
                 ORDER BY 1",
            )?
            .query_map(params![OWNER, ticket.0], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut withdrawn = Vec::new();
        for id in questions {
            let topic = self.topic(id)?;
            let Some(question) = topic.owed(OWNER).find(|post| post.id == id) else {
                continue;
            };
            match question.topic {
                None => self.resolve_topic_waking(id, YARDD, Some(text), None, false)?,
                Some(_) => self.settle_question(question, QuestionState::Withdrawn, text)?,
            };
            withdrawn.push(id);
        }
        Ok(withdrawn)
    }

    /// The role `by` withdraws its own question to the owner, which has
    /// stopped mattering (`yard card withdraw`, console-api.md, Kinds,
    /// `question`): `yardd` resolves the thread with the card-resolved event
    /// "Withdrawn by <by>: <why>". It leaves Needs you, an answer to it is
    /// refused as settled, nothing is recorded as an answer, and the event
    /// starts no activation. `id` is the question or any other post in its
    /// thread. When `id` is a question inside a thread, that question alone
    /// is withdrawn ([`Store::settle_question`]).
    /// `Board` when the question is not a question to the owner that `by`
    /// asked, or `why` is empty; [`StoreError::Settled`], or
    /// [`StoreError::QuestionSettled`] for one inside a thread, when it is
    /// already answered or withdrawn.
    pub fn withdraw_question(&self, id: i64, by: &str, why: &str) -> Result<Post, StoreError> {
        check_sender(by)?;
        let why = why.trim();
        if why.is_empty() {
            return Err(StoreError::Board(
                "--why gives the line saying why the question no longer matters".to_string(),
            ));
        }
        self.joined(|| {
            let named = self.post(id)?;
            let inside = named.kind == PostKind::Question && named.topic.is_some();
            let question = match inside {
                true => named,
                false => self.topic_root(id)?,
            };
            if question.kind != PostKind::Question
                || question.addressee != OWNER
                || question.sender != by
            {
                return Err(StoreError::Board(format!(
                    "post {} is not a question to the owner that {by} asked: a role withdraws \
                     only its own",
                    question.id
                )));
            }
            let line = format!("Withdrawn by {by}: {why}");
            if inside {
                return self.settle_question(&question, QuestionState::Withdrawn, &line);
            }
            self.resolve_topic_waking(question.id, YARDD, Some(&line), None, false)
        })
    }

    /// The posts of the thread of root `root` that quote one, each with the
    /// post it quotes.
    pub fn quotes_in(&self, root: i64) -> Result<HashMap<i64, i64>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT id, quote FROM posts WHERE (id = ?1 OR topic = ?1) AND quote IS NOT NULL",
        )?;
        let rows = statement.query_map([root], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Refused with [`StoreError::Settled`] when the thread of root `root`
    /// is settled: its root question answered, or resolved by `yardd`.
    pub(in crate::store) fn refuse_settled(&self, root: i64) -> Result<(), StoreError> {
        let settled: bool = self.conn.query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM posts c WHERE c.topic = ?1 AND {CLOSES})"),
            [root],
            |row| row.get(0),
        )?;
        match settled {
            true => Err(StoreError::Settled(root)),
            false => Ok(()),
        }
    }
}

/// The refusal of a dismiss that names `id`, which is no alert or question
/// to the owner.
fn not_dismissable(id: i64) -> StoreError {
    StoreError::Board(format!(
        "post {id} is not an alert or a question to the owner: only those leave Needs you by a \
         dismiss"
    ))
}

/// `by` as a thread's event names it: "The owner", or the role's name
/// with its first letter upper case.
pub(in crate::store) fn role_name(by: &str) -> String {
    match by {
        OWNER => "The owner".to_string(),
        role => {
            let mut chars = role.chars();
            chars.next().map_or(String::new(), |first| {
                first.to_uppercase().chain(chars).collect()
            })
        }
    }
}
