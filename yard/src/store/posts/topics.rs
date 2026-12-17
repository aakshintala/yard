//! Reading, closing, reopening and renaming topics, and the seen checks.

use super::*;

impl Store {
    /// Every topic, open or closed, whoever its subscribers are, oldest
    /// first.
    // debt: reads every topic with its posts; read a page in SQL once the
    // board holds thousands of topics.
    pub fn all_topics(&self) -> Result<Vec<Topic>, StoreError> {
        // One snapshot, unless the caller's transaction already is one: a
        // console write reads every topic inside its own.
        let _snapshot = match self.conn.is_autocommit() {
            true => Some(rusqlite::Transaction::new_unchecked(
                &self.conn,
                rusqlite::TransactionBehavior::Deferred,
            )?),
            false => None,
        };
        let roots: Vec<Post> = self
            .conn
            .prepare(&format!(
                "SELECT {COLUMNS} FROM posts r WHERE r.topic IS NULL
                   AND EXISTS (SELECT 1 FROM topic_roots t WHERE t.root = r.id)
                 ORDER BY r.id"
            ))?
            .query_map([], row_post)?
            .collect::<Result<_, _>>()?;
        roots
            .into_iter()
            .map(|root| self.read_topic(root))
            .collect()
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

    /// Write the `event` in the closed topic of root `from` that says the
    /// topic of root `to` continues it.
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
        self.insert_post(Post {
            id: 0,
            at: self.now(),
            sender: super::super::commitments::YARDD.to_string(),
            addressee: "all".to_string(),
            kind: PostKind::Event,
            ticket: root.ticket,
            reply_to,
            headline: Some(fit_headline(&body)),
            body,
            topic: Some(root.id),
            tags: Vec::new(),
            decision: None,
            detail: None,
            card: None,
            card_text: None,
            card_answer: None,
        })
    }

    /// The owner dismisses the alerts whose roots are `roots`
    /// (console-api.md, Needs you, Dismiss): one `event` from `owner` in each
    /// thread still owed by the owner, which takes it out of Needs you and
    /// leaves it unresolved. All or nothing: `Board` when `roots` is empty or
    /// names a post that is not an alert root addressed to `owner`, and then
    /// nothing is written. One already dismissed, resolved or closed changes
    /// nothing. Returns how many left Needs you.
    pub fn dismiss_alerts(&self, roots: &[i64]) -> Result<usize, StoreError> {
        if roots.is_empty() {
            return Err(StoreError::Board("name at least one alert".to_string()));
        }
        self.joined(|| {
            let mut topics = Vec::new();
            for &id in roots {
                let post = match self.post(id) {
                    Ok(post) => post,
                    Err(StoreError::NoPost(_)) => return Err(not_alert(id)),
                    Err(error) => return Err(error),
                };
                let alert = post.kind == PostKind::Alert && post.addressee == OWNER;
                if !alert || !self.is_root(&post)? {
                    return Err(not_alert(id));
                }
                topics.push(self.topic(id)?);
            }
            let mut dismissed = 0;
            let mut done = std::collections::HashSet::new();
            for topic in topics {
                if !done.insert(topic.root.id)
                    || !topic.open
                    || topic.resolved
                    || topic.dismissed
                    || topic.needs(OWNER).is_none()
                {
                    continue;
                }
                let body = "You dismissed this alert".to_string();
                self.insert_post(Post {
                    id: 0,
                    at: self.now(),
                    sender: OWNER.to_string(),
                    addressee: "all".to_string(),
                    kind: PostKind::Event,
                    ticket: topic.root.ticket,
                    reply_to: Some(topic.root.id),
                    headline: Some(fit_headline(&body)),
                    body,
                    topic: Some(topic.root.id),
                    tags: Vec::new(),
                    decision: None,
                    detail: Some(super::DISMISSED_DETAIL.to_string()),
                    card: None,
                    card_text: None,
                    card_answer: None,
                })?;
                // Count only a thread that left: one still owed through
                // another obligation (an open question) stays in Needs you.
                if self.topic(topic.root.id)?.needs(OWNER).is_none() {
                    dismissed += 1;
                }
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

    /// Whether `post`, in no topic, is a root: a question, a note or a
    /// park, or a decision or alert recorded as a root when written (an
    /// alert to the owner written since topics had members, or one from
    /// `yardd` to a role written since Amendment 15).
    pub fn is_root(&self, post: &Post) -> Result<bool, StoreError> {
        Ok(post.topic.is_none()
            && match post.kind {
                kind if kind.opens_topic() => true,
                // A decision written since R19 (roles.md section 2b) is a
                // root: its ratification and objections reply in it.
                PostKind::Decision | PostKind::Alert => self.conn.query_row(
                    "SELECT EXISTS (SELECT 1 FROM topic_roots WHERE root = ?1)",
                    [post.id],
                    |row| row.get(0),
                )?,
                _ => false,
            })
    }

    /// Close the topic `id` is in, by appending a `closed` post with `text`
    /// (empty when none) that replies to `id` and carries the root's ticket.
    /// The root's author closes a topic; in a topic of two names its
    /// recipient may too. The owner may close any topic, and `yardd` closes
    /// by its own rules. A subscribed role closes a topic once its work there is
    /// finished ([`Self::check_role_may_finish`]), which
    /// appends the event "<Role> marked this thread done". Fails, writing nothing, on a closed topic and on a
    /// post in no topic.
    pub fn close_topic(&self, id: i64, by: &str, text: Option<&str>) -> Result<Post, StoreError> {
        self.close_topic_seen(id, by, text, None)
    }

    /// [`Store::close_topic`], refused with [`StoreError::Stale`] when the
    /// topic holds a post after `seen` that is not an `event` and not
    /// `by`'s own. With no `seen`, an activation's close is checked against
    /// what its session has read ([`Store::activation_seen`]).
    pub fn close_topic_seen(
        &self,
        id: i64,
        by: &str,
        text: Option<&str>,
        seen: Option<i64>,
    ) -> Result<Post, StoreError> {
        check_sender(by)?;
        let tx = self.join()?;
        let root = self.topic_root(id)?;
        self.refuse_closed_seen(root.id, seen)?;
        self.refuse_standing_close(root.id)?;
        let yardd = by == super::super::commitments::YARDD;
        // A park's topic lives as long as the park: only `yardd` closes it.
        if root.kind == PostKind::Park && !yardd {
            return Err(StoreError::ParkClosedByHand(root.id));
        }
        // A stand-up is closed by its chair (roles.md section 4).
        let standup = self.standup_of_topic(root.id)?;
        // A subscribed role finishes a thread the owner started (console-api.md,
        // Amendment 2026-12-08 (22), "Who closes").
        // `yardd`'s own roots (alerts) keep their close rules.
        let finishes = standup.is_none()
            && root.sender != "yardd"
            && self.routing.roles.iter().any(|role| role == by)
            && self.is_subscribed(root.id, by)?;
        match standup {
            Some(_) => self.check_standup_close(by)?,
            None if finishes => self.check_role_may_finish(&root, by)?,
            None => self.check_may_close(&root, by)?,
        }
        self.check_alert_close(&root, by)?;
        // An activation closes only what it has read, as it replies.
        self.check_seen(by, Some(root.id), seen)?;
        let post = self.insert_post(Post {
            id: 0,
            at: self.now(),
            sender: by.to_string(),
            addressee: "all".to_string(),
            kind: PostKind::Closed,
            ticket: root.ticket,
            reply_to: Some(id),
            body: text.unwrap_or_default().to_string(),
            topic: Some(root.id),
            tags: Vec::new(),
            decision: None,
            headline: Some(closed_headline(by, text)),
            detail: None,
            card: None,
            card_text: None,
            card_answer: None,
        })?;
        if finishes {
            let body = format!("{} marked this thread done", role_name(by));
            self.topic_event(&root, Some(post.id), body)?;
        }
        self.detach_closed(root.id)?;
        // The close applies the unobjected changes and drops the rest, in
        // this transaction.
        if let Some(standup) = standup {
            self.close_standup(standup)?;
        }
        self.alert_closed(&root, by, text)?;
        self.fire_on_post(&post)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(post)
    }

    /// Reopen the closed topic `id` is in, by appending an `event` from
    /// `yardd` whose `reply_to` is the post that closed it. Every post and
    /// subscriber stays; the event starts nothing, and an unanswered
    /// question is open again (console-api.md, Amendment 2026-12-05 (3)). The owner reopens any topic, with no why;
    /// a configured role reopens one it is subscribed to and says why. Fails,
    /// writing nothing, on an open topic and on a keyed thread whose key its
    /// stream holds open in another thread.
    pub fn reopen_topic(&self, id: i64, by: &str, why: Option<&str>) -> Result<Post, StoreError> {
        check_sender(by)?;
        let tx = self.join()?;
        let topic = self.topic(id)?;
        let root = &topic.root;
        if topic.open {
            return Err(StoreError::TopicOpen(root.id));
        }
        // A closed stand-up applied or dropped its changes: it stays closed.
        if self.standup_of_topic(root.id)?.is_some() {
            return Err(StoreError::Board(
                "a stand-up is not reopened: its close applied or dropped its changes".into(),
            ));
        }
        let body = match by {
            OWNER => OWNER_REOPENED.to_string(),
            role => {
                if !self.routing.roles.iter().any(|known| known == role) {
                    return Err(StoreError::Board(format!(
                        "{role} may not reopen a thread: only a configured role or the owner may"
                    )));
                }
                if !self.is_subscribed(root.id, role)? {
                    return Err(StoreError::NotAParty {
                        name: role.to_string(),
                        topic: root.id,
                    });
                }
                let why = why.map(str::trim).unwrap_or_default();
                if why.is_empty() {
                    return Err(StoreError::BlankWhy);
                }
                let mut name = role.chars();
                let name: String = name
                    .next()
                    .map(|first| first.to_uppercase().chain(name).collect())
                    .unwrap_or_default();
                format!("{name} reopened this thread: {why}")
            }
        };
        let close = topic
            .replies
            .iter()
            .rev()
            .find(|post| closes(post, root, &topic.replies))
            .ok_or(StoreError::TopicOpen(root.id))?;
        let key: Option<String> =
            self.conn
                .query_row("SELECT key FROM posts WHERE id = ?1", [root.id], |row| {
                    row.get(0)
                })?;
        if let (Some(key), Some(work)) = (key, self.work_of(root.id)?) {
            self.check_key(Some(&work), &key, Some(root.id))?;
        }
        let event = self.topic_event(root, Some(close.id), body)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(event)
    }

    /// Rename the thread `id` is in: store `title` on its root, trimmed,
    /// and append an `event` naming who renamed it and the old title. The
    /// owner renames any thread; a role, one it is subscribed to. Posts stay
    /// as written. Fails, writing nothing, on a title [`check_title`]
    /// refuses and on a closed topic.
    pub fn rename_topic(&self, id: i64, by: &str, title: &str) -> Result<Post, StoreError> {
        let title = self.redacted(&check_title(title).map_err(StoreError::Board)?);
        if by != OWNER && !self.routing.roles.iter().any(|role| role == by) {
            return Err(StoreError::Board(format!(
                "{by} may not rename a thread: only a configured role or the owner may"
            )));
        }
        let tx = self.join()?;
        let topic = self.topic(id)?;
        let root = &topic.root;
        self.refuse_closed(root.id)?;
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
        let who = match by {
            OWNER => "The owner".to_string(),
            role => {
                let mut chars = role.chars();
                chars.next().map_or(String::new(), |first| {
                    first.to_uppercase().chain(chars).collect()
                })
            }
        };
        let body = format!("{who} renamed this thread from {}", topic.title());
        let event = self.topic_event(root, Some(root.id), body)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(event)
    }

    /// The roots of the topics holding a post whose text names `ticket` as
    /// `t-<n>` (console-api.md, Amendment 22, "Channels are not tied to
    /// tickets"), oldest first. `t-45` in a post does not name `t-451`.
    pub fn topics_naming(&self, ticket: TicketId) -> Result<Vec<i64>, StoreError> {
        let name = ticket.to_string();
        let rows: Vec<(i64, String)> = self
            .conn
            .prepare("SELECT id, body FROM posts WHERE instr(body, ?1) > 0 ORDER BY id")?
            .query_map([&name], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut roots: Vec<i64> = Vec::new();
        for (id, body) in rows {
            if !names_ticket(&body, &name) {
                continue;
            }
            // An action and a standalone report are in no thread.
            let root = match self.topic_root(id) {
                Ok(root) => root.id,
                Err(StoreError::NotInTopic(_)) => continue,
                Err(error) => return Err(error),
            };
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
        roots.sort_unstable();
        Ok(roots)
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
        let rows = self
            .conn
            .prepare(
                "SELECT t.id, CASE a.subject_kind WHEN 'park' THEN CAST(a.subject_id AS INTEGER) END
                 FROM tickets t JOIN activations a ON a.id = t.activation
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

    /// The topic any of its posts is in.
    pub fn topic(&self, id: i64) -> Result<Topic, StoreError> {
        let root = self.topic_root(id)?;
        self.read_topic(root)
    }

    /// The topic of root `root`: its replies, subscribers and stored title.
    pub(super) fn read_topic(&self, root: Post) -> Result<Topic, StoreError> {
        let replies = self.topic_replies(root.id)?;
        let subscriptions = self.subscriptions(root.id)?;
        let title =
            self.conn
                .query_row("SELECT title FROM posts WHERE id = ?1", [root.id], |row| {
                    row.get(0)
                })?;
        let mut topic = Topic::new(root, replies, subscriptions);
        topic.stored_title = title;
        Ok(topic)
    }

    /// The open topics `name` is subscribed to, oldest first.
    pub fn open_topics(&self, name: &str) -> Result<Vec<Topic>, StoreError> {
        self.topics_of(name, true)
    }

    /// The closed topics `name` is subscribed to, oldest first.
    pub fn closed_topics(&self, name: &str) -> Result<Vec<Topic>, StoreError> {
        self.topics_of(name, false)
    }

    fn topics_of(&self, name: &str, open: bool) -> Result<Vec<Topic>, StoreError> {
        check_name(name)?;
        // One snapshot for the roots and their replies, so a close that lands
        // between the two reads cannot leave a closed topic in the list; the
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
        let roots: Vec<Post> = self
            .conn
            .prepare(&format!(
                "SELECT {columns}
                 FROM posts r JOIN subscriptions m ON m.topic = r.id AND m.name = ?1
                 WHERE r.topic IS NULL
                   AND ?2 = NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND {CLOSES})
                 ORDER BY r.id"
            ))?
            .query_map(params![name, open], row_post)?
            .collect::<Result<_, _>>()?;
        roots
            .into_iter()
            .map(|root| self.read_topic(root))
            .collect()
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
            "SELECT {COLUMNS} FROM posts WHERE topic = ?1 ORDER BY id"
        ))?;
        let rows = statement.query_map([root], row_post)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The `--seen` given for a post into the topic of root `root`, or why it
    /// is refused: it names no post, or a post of another topic.
    fn given_seen(&self, root: i64, seen: Option<i64>) -> Result<Option<i64>, StoreError> {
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

    /// [`Store::refuse_closed`], after a bad `seen` is refused: a usage
    /// error is the same on a closed topic as on an open one.
    pub(super) fn refuse_closed_seen(
        &self,
        root: i64,
        seen: Option<i64>,
    ) -> Result<(), StoreError> {
        self.given_seen(root, seen)?;
        self.refuse_closed(root)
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

    /// The posts of the thread of root `root` that quote one, each with the
    /// post it quotes.
    pub fn quotes_in(&self, root: i64) -> Result<HashMap<i64, i64>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT id, quote FROM posts WHERE (id = ?1 OR topic = ?1) AND quote IS NOT NULL",
        )?;
        let rows = statement.query_map([root], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub(in crate::store) fn refuse_closed(&self, root: i64) -> Result<(), StoreError> {
        let closed: bool = self.conn.query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM posts c WHERE c.topic = ?1 AND {CLOSES})"),
            [root],
            |row| row.get(0),
        )?;
        match closed {
            true => Err(StoreError::TopicClosed(root)),
            false => Ok(()),
        }
    }
}

/// Whether `body` names the ticket `name` (`t-<n>`) as a word: not as
/// the start of a longer number, nor inside another word.
fn names_ticket(body: &str, name: &str) -> bool {
    body.match_indices(name).any(|(at, _)| {
        let before = body[..at].chars().next_back();
        let after = body[at + name.len()..].chars().next();
        !before.is_some_and(|c| c.is_alphanumeric() || c == '-' || c == '_')
            && !after.is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

/// The refusal of a dismiss that names `id`, which is no alert to the owner.
fn not_alert(id: i64) -> StoreError {
    StoreError::Board(format!(
        "post {id} is not an alert to the owner: only an alert leaves Needs you by a dismiss"
    ))
}
