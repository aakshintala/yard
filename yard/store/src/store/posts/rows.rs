//! The post rows: inserting, redacting and reading posts, and cards.

use super::*;

impl Store {
    /// Record a press of a button: a `post` from `by` (`owner` for the
    /// console) to `all`, about `ticket` when the press named one, whose
    /// body is `line`, one plain line saying what the press did. It starts
    /// no thread: it is a record of the press, as an `action` post was
    /// before t-695.
    pub fn action_post(
        &self,
        by: &str,
        ticket: Option<TicketId>,
        line: &str,
    ) -> Result<Post, StoreError> {
        if line.trim().is_empty() || line.contains(['\n', '\r']) {
            return Err(StoreError::BlankPost);
        }
        check_sender(by)?;
        let tx = self.join()?;
        if let Some(ticket) = ticket {
            self.ticket(ticket)?;
        }
        let post = self.insert_row(
            Post {
                id: 0,
                at: self.now(),
                sender: by.to_string(),
                addressee: "all".to_string(),
                kind: PostKind::Post,
                ticket,
                reply_to: None,
                body: line.to_string(),
                revision: 1,
                edited: false,
                topic: None,
                tags: Vec::new(),
                fyi: Vec::new(),
                decision: None,
                detail: None,
                card: None,
                card_text: None,
                card_answer: None,
                turn: false,
            },
            false,
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(post)
    }

    /// Write `new` as a row past the board's rules, as a post written before
    /// t-695 may stand: a question inside a thread, say. For the tests of
    /// such old rows.
    #[cfg(any(test, feature = "test-support"))]
    pub fn insert_old_post(&self, new: &NewPost) -> Result<Post, StoreError> {
        let topic = match new.reply_to {
            Some(id) => Some(self.post(id)?.topic.unwrap_or(id)),
            None => None,
        };
        self.insert_row(
            Post {
                id: 0,
                at: self.now(),
                sender: new.sender.clone(),
                addressee: new.addressee.clone().unwrap_or_else(|| "all".to_string()),
                kind: new.kind,
                ticket: new.ticket,
                reply_to: new.reply_to,
                body: new.body.clone(),
                revision: 1,
                edited: false,
                topic,
                tags: Vec::new(),
                fyi: Vec::new(),
                decision: None,
                detail: None,
                card: None,
                card_text: None,
                card_answer: None,
                turn: false,
            },
            true,
        )
    }

    /// The store with `redactor` run over every post's body
    /// before it is stored.
    pub fn with_redactor(mut self, redactor: Known) -> Store {
        self.redactor = Some(redactor);
        self
    }

    /// The store with the GitHub tokens in `tokens` removed from every post
    /// too: those yardd holds now, which no config file names.
    pub fn with_held_tokens<S>(mut self, tokens: crate::values::tokens::TokenCache<S>) -> Store {
        self.held = Some(tokens.holdings);
        self
    }

    /// The store with the posts `role` writes stamped with activation `id`:
    /// set where yardd writes for a caller whose token is an activation's
    /// (D-170-1, 1). A post another writer makes in the same call, such as
    /// a `due` post from `yardd`, is not stamped.
    pub fn with_activation(mut self, id: i64, role: &str) -> Store {
        self.activation = Some((id, role.to_string()));
        self
    }

    /// The activation whose token this request carries, when one does.
    pub fn caller_activation(&self) -> Option<i64> {
        self.activation.as_ref().map(|(id, _)| *id)
    }

    /// The role of that activation.
    pub fn activation_role(&self) -> Option<&str> {
        self.activation.as_ref().map(|(_, role)| role.as_str())
    }

    /// The store with no activation's token behind its writes.
    #[cfg(any(test, feature = "test-support"))]
    pub fn without_activation(mut self) -> Store {
        self.activation = None;
        self
    }

    /// The activation whose token is writing as `role`, if one is: what a
    /// write that is not a post records, so the self-improvement run sees
    /// which activations wrote nothing (section 4).
    pub(in crate::store) fn activation_of(&self, role: &str) -> Option<i64> {
        self.activation
            .as_ref()
            .filter(|(_, name)| name == role)
            .map(|(id, _)| *id)
    }

    /// The store with its caller named: set where yardd serves a call, to
    /// the name the actor resolves to, for the pick-ups the call makes.
    pub fn with_caller(mut self, name: &str) -> Store {
        self.caller = Some(name.to_string());
        self
    }

    /// Name or clear the caller, for tests that write as a lane.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_caller(&mut self, name: Option<&str>) {
        self.caller = name.map(str::to_string);
    }

    /// Run `redact` on text of a post by `sender`. The alerts and cards
    /// `yardd` writes name their hosts, so configured host names are kept in
    /// its posts and masked in everyone else's (console-api.md, Secrets).
    /// Text sent to GitHub is redacted again at the port.
    pub(in crate::store) fn keeping_hosts_of<T>(
        &self,
        sender: &str,
        redact: impl FnOnce() -> T,
    ) -> T {
        let was = self.keep_hosts.get();
        self.keep_hosts
            .set(was || sender == crate::store::commitments::YARDD);
        let redacted = redact();
        self.keep_hosts.set(was);
        redacted
    }

    /// `text` as the redactor leaves it, with the yard tokens this store
    /// issued and the GitHub tokens yardd holds now; unchanged when the
    /// store has no redactor. When the text cannot be cleaned it is an
    /// error, which refuses the write, and the chief is alerted.
    pub(in crate::store) fn redacted(&self, text: &str) -> Result<String, StoreError> {
        match &self.redactor {
            Some(redactor) => {
                let held = self
                    .held
                    .as_ref()
                    .map(|tokens| tokens.held(self.now()))
                    .unwrap_or_default();
                let cleaned = redactor.redact_hosts_counted(
                    text,
                    &held,
                    &|word| {
                        matches!(
                            self.token_by_hash(&crate::local_effects::hash(word)),
                            Ok(Some(_))
                        )
                    },
                    !self.keep_hosts.get(),
                );
                let (redacted, masks) = cleaned.inspect_err(|_| self.remover_failed())?;
                let mut all = self.masks.get();
                all.add(masks);
                self.masks.set(all);
                Ok(redacted)
            }
            None => Ok(text.to_string()),
        }
    }

    /// What the redactor replaced since the last call, and starts the count
    /// again. `yard post` reads it around its write to tell the sender
    /// (t-1896).
    pub fn take_masks(&self) -> crate::values::redact::Masks {
        self.masks.take()
    }

    /// A post's body as the redactor leaves it. A question's body is JSON:
    /// each text field is redacted as decoded, since a JSON escape can hide
    /// a secret in the serialized text, and a redacted path can eat its
    /// closing quote.
    pub(super) fn redacted_body(&self, kind: PostKind, body: &str) -> Result<String, StoreError> {
        if self.redactor.is_none() {
            return Ok(body.to_string());
        }
        let parsed = match kind {
            PostKind::Question => QuestionBody::parse(body).ok(),
            _ => None,
        };
        let Some(question) = parsed else {
            return self.redacted(body);
        };
        let each = |lines: &[String]| -> Result<Vec<String>, StoreError> {
            lines.iter().map(|line| self.redacted(line)).collect()
        };
        let redacted = QuestionBody {
            topic: self.redacted(&question.topic)?,
            keep_list: question.keep_list,
            title: self.redacted(&question.title)?,
            context: each(&question.context)?,
            options: question
                .options
                .iter()
                .map(|option| {
                    Ok(QuestionOption {
                        key: self.redacted(&option.key)?,
                        label: self.redacted(&option.label)?,
                        recommended: option.recommended,
                        body: each(&option.body)?,
                        for_: option.for_.as_deref().map(each).transpose()?,
                        against: option.against.as_deref().map(each).transpose()?,
                    })
                })
                .collect::<Result<_, StoreError>>()?,
            recommendation: self.redacted(&question.recommendation)?,
            diffs: question
                .diffs
                .iter()
                .map(|diff| {
                    Ok(QuestionDiff {
                        path: self.redacted(&diff.path)?,
                        text: self.redacted(&diff.text)?,
                        shown: diff.shown,
                    })
                })
                .collect::<Result<_, StoreError>>()?,
        };
        match redacted == question {
            true => Ok(body.to_string()),
            false => serde_json::to_string(&redacted).or_else(|_| self.redacted(body)),
        }
    }

    /// Insert `post`, ignoring its id, and return it with the id given. Its
    /// body goes through the redactor first, whoever wrote it.
    pub(in crate::store) fn insert_post(&self, post: Post) -> Result<Post, StoreError> {
        self.insert_row(post, true)
    }

    /// [`Store::insert_post`] for a post that opens no thread whatever its
    /// kind.
    pub(in crate::store) fn insert_unrooted(&self, post: Post) -> Result<Post, StoreError> {
        self.insert_row(post, false)
    }

    /// [`Store::insert_post`]; a post of a kind that opens a thread opens
    /// one only when `roots`.
    fn insert_row(&self, post: Post, roots: bool) -> Result<Post, StoreError> {
        let machine_question = post.kind == PostKind::Question
            && super::super::machine_asks::machine_question(&post.body);
        let (body, detail) = self.keeping_hosts_of(&post.sender, || {
            let was = self.keep_hosts.get();
            self.keep_hosts.set(was || machine_question);
            let body = self.redacted_body(post.kind, &post.body);
            self.keep_hosts.set(was);
            Ok::<_, StoreError>((
                body?,
                post.detail
                    .as_deref()
                    .map(|detail| self.redacted(detail))
                    .transpose()?,
            ))
        })?;
        if machine_question {
            super::super::machine_asks::check_redacted_machine_question(&post.body, &body)?;
        }
        self.insert_clean(
            Post {
                body,
                detail,
                ..post
            },
            roots,
        )
    }

    /// [`Store::insert_row`] for a post whose text is clean already: through
    /// the redactor, or fixed words of yard's own.
    pub(in crate::store) fn insert_clean(
        &self,
        post: Post,
        roots: bool,
    ) -> Result<Post, StoreError> {
        let post = fitted(post);
        let decision = post.decision.as_ref();
        let id: i64 = self.conn.query_row(
            "INSERT INTO posts (at, sender, addressee, kind, ticket, reply_to, body, topic, tags, cc,
                                reach, repo, doc, doc_ticket, replaces, quiet, activation,
                                detail, lane, major, turn, fyi)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
                     ?19, ?20, ?21, ?22)
             RETURNING id",
            params![
                post.at.0,
                post.sender,
                post.addressee,
                post.kind.word(),
                post.ticket.map(|ticket| ticket.0),
                post.reply_to,
                post.body,
                post.topic,
                serde_json::to_string(&post.tags)?,
                // `cc` and `quiet` are kept for posts written before t-696.
                "[]",
                decision.map(|reach| reach.reach.word()),
                decision.and_then(|reach| reach.repo.as_deref()),
                decision.and_then(|reach| reach.doc.as_deref()),
                decision.and_then(|reach| reach.doc_ticket.map(|ticket| ticket.0)),
                decision.and_then(|reach| reach.replaces),
                false,
                self.activation
                    .as_ref()
                    .filter(|(_, role)| *role == post.sender)
                    .map(|(id, _)| *id),
                post.detail,
                // Written with a lane's token: never sent to a running session
                // (`docs/design/harness.md` section 2).
                self.caller
                    .as_deref()
                    .is_some_and(|caller| caller.starts_with("lane:")),
                decision.map(|reach| reach.major),
                post.turn,
                serde_json::to_string(&post.fyi)?,
            ],
            |row| row.get(0),
        )?;
        let post = Post { id, ..post };
        // A root's first subscribers are its author and addressee; an alert
        // to the owner is a root, and so is one from `yardd` to a role
        // (console-api.md Amendment 15). A root to `all` subscribes only its
        // writer, and `yardd`, which reads nothing, is never subscribed.
        let root = roots
            && post.topic.is_none()
            && (post.kind != PostKind::Post || post.reply_to.is_none())
            && (post.kind.opens_topic()
                || post.kind == PostKind::Decision
                || (post.kind == PostKind::Alert
                    && (post.addressee == OWNER
                        || (post.sender == super::super::commitments::YARDD
                            && post.addressee != "all"))));
        if root {
            self.conn
                .execute("INSERT INTO topic_roots (root) VALUES (?1)", [id])?;
            for name in [&post.sender, &post.addressee] {
                // A role's root that only informs is to nobody.
                if !name.is_empty() && name != "all" && name != super::super::commitments::YARDD {
                    self.subscribe(id, name)?;
                }
            }
        }
        self.note_names(id)?;
        // Posting in a thread subscribes its writer, and a tag the name it
        // tags (console-api.md, The board, Subscriptions). An `event` and
        // `yardd`'s own replies subscribe no one: resolving a thread is not
        // joining it.
        let thread = post.topic.or(root.then_some(id));
        if let Some(thread) = thread {
            let writes =
                post.kind != PostKind::Event && post.sender != super::super::commitments::YARDD;
            if writes {
                self.subscribe(thread, &post.sender)?;
            }
            for name in post.tags.iter().chain(&post.fyi) {
                self.subscribe(thread, name)?;
            }
        }
        self.record_recipients(&post)?;
        // The suppression is decided now, under today's routing, and kept:
        // a later change of budget does not rewrite what happened to it.
        for withheld in self.post_activations(&post)? {
            if let PostActivation::Unbudgeted(role) = withheld {
                self.conn.execute(
                    "INSERT OR IGNORE INTO unstarted_posts (post, role) VALUES (?1, ?2)",
                    params![id, role],
                )?;
            }
        }
        Ok(post)
    }

    /// Record who `post` is for (t-891): in a thread, or a root, the
    /// thread's subscribers now and the names it tags or marks `fyi`; if it is to `all` in
    /// no thread, a root too, the configured roles and the owner. Run again
    /// once a write's own subscriptions are made, so a post that brings a
    /// name in is for it; a name that subscribes or unsubscribes later
    /// changes nothing. A post in no thread to a name
    /// records nothing: it is that name's.
    pub(in crate::store) fn record_recipients(&self, post: &Post) -> Result<(), StoreError> {
        let mut insert = self
            .conn
            .prepare_cached("INSERT OR IGNORE INTO post_recipients (post, name) VALUES (?1, ?2)")?;
        let thread = match post.topic {
            Some(thread) => Some(thread),
            None => self.is_root(post)?.then_some(post.id),
        };
        if let Some(thread) = thread {
            self.conn.execute(
                "INSERT OR IGNORE INTO post_recipients (post, name)
                 SELECT ?1, name FROM subscriptions WHERE topic = ?2",
                params![post.id, thread],
            )?;
            for name in post.tags.iter().chain(&post.fyi) {
                insert.execute(params![post.id, name])?;
                // A reply that names a new name brings it into the thread: the
                // root is the context it needs, so the root is its too.
                if post.topic.is_some() {
                    insert.execute(params![thread, name])?;
                }
            }
        }
        if post.topic.is_none() && post.addressee == "all" {
            for name in std::iter::once(OWNER).chain(self.routing.roles.iter().map(String::as_str))
            {
                insert.execute(params![post.id, name])?;
            }
        }
        Ok(())
    }

    /// One post by id, unfiltered.
    pub fn post(&self, id: i64) -> Result<Post, StoreError> {
        let post = self.conn.query_row(
            &format!("SELECT {COLUMNS} FROM posts WHERE id = ?1 AND kind <> 'closed'"),
            [id],
            row_post,
        );
        match post {
            Ok(post) => Ok(post),
            Err(rusqlite::Error::QueryReturnedNoRows) => Err(StoreError::NoPost(id)),
            Err(error) => Err(error.into()),
        }
    }

    /// The posts a filter selects, oldest first, leaving out the `closed`
    /// rows threads had before t-695. An open question is one to the owner
    /// that is not answered and whose thread `yardd` has not resolved. A name
    /// gets a post it did not write when (console-api.md, The board, "Who
    /// gets a post"): it is in a thread and the name is among the recipients
    /// recorded when it was written ([`Self::record_recipients`]), not
    /// whoever is subscribed now; or it is in no thread and addressed to the
    /// name or to `all`. A post to `all` in no thread is also for every name
    /// that is not a configured role or the owner, a lane's for one. A post
    /// with no recipients recorded, written before they were, is judged by
    /// the current subscriptions. `all` reads the posts addressed to `all`.
    pub fn read_posts(&self, filter: &PostFilter<'_>) -> Result<Vec<Post>, StoreError> {
        self.read_posts_since(filter, None)
    }

    /// A board read whose time window is applied before payloads are
    /// decoded, for the console's recent alerts.
    pub fn read_posts_since(
        &self,
        filter: &PostFilter<'_>,
        since: Option<Timestamp>,
    ) -> Result<Vec<Post>, StoreError> {
        if filter.addressee != "all" {
            check_name(filter.addressee)?;
        }
        if filter.open_questions && filter.kind.is_some_and(|kind| kind != PostKind::Question) {
            return Err(StoreError::OpenNotQuestion);
        }
        let kind = match filter.open_questions {
            true => Some(PostKind::Question.word()),
            false => filter.kind.map(PostKind::word),
        };
        // A given kind is looked up on `posts_kind`, not by a scan of every post.
        let kind_clause = match kind {
            Some(_) => "p.kind = ?3",
            None => "?3 IS NULL",
        };
        let mut statement = self.conn.prepare(&format!(
            "SELECT p.id, p.at, p.sender, p.addressee, p.kind, p.ticket, p.reply_to, p.body, p.topic,
                    p.tags, p.cc, p.reach, p.repo, p.doc, p.doc_ticket, p.replaces,
                    p.quiet, p.detail, p.card, p.card_text, p.card_answer, p.major, p.revision, p.turn, p.fyi
             FROM posts p
             WHERE (CASE WHEN ?1 = 'all' THEN p.addressee = 'all'
                    WHEN p.sender = ?1 THEN 0
                    WHEN EXISTS (SELECT 1 FROM post_recipients r WHERE r.post = p.id)
                    THEN EXISTS (SELECT 1 FROM post_recipients r
                                 WHERE r.post = p.id AND r.name = ?1)
                         OR (p.topic IS NULL AND p.addressee = 'all'
                             AND ?1 <> ?6
                             AND NOT EXISTS (SELECT 1 FROM json_each(?5) WHERE value = ?1))
                    WHEN p.topic IS NOT NULL
                    THEN EXISTS (SELECT 1 FROM subscriptions s
                                 WHERE s.topic = p.topic AND s.name = ?1
                                   AND s.since <= p.at)
                    WHEN EXISTS (SELECT 1 FROM topic_roots t WHERE t.root = p.id)
                    THEN p.addressee = 'all'
                         OR EXISTS (SELECT 1 FROM subscriptions s
                                    WHERE s.topic = p.id AND s.name = ?1)
                    ELSE p.addressee IN (?1, 'all')
                    END)
               AND p.id > ?2
               AND (?7 IS NULL OR p.at >= ?7)
               AND p.kind <> 'closed'
               AND {kind_clause}
               AND (?4 = 0 OR (p.addressee = 'owner' AND {}))
             ORDER BY p.id",
            question_state::waits()
        ))?;
        let rows = statement.query_map(
            params![
                filter.addressee,
                filter.after,
                kind,
                i64::from(filter.open_questions),
                serde_json::to_string(&self.routing.roles)?,
                OWNER,
                since.map(|at| at.0),
            ],
            row_post,
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The activations `post` starts: [`post_activations`] under this store's
    /// routing, with those of its thread's subscribers, as they are now,
    /// that the post concerns ([`Store::post_concerns`]).
    pub fn post_activations(&self, post: &Post) -> Result<Vec<PostActivation>, StoreError> {
        if self.outside_silent(post)? {
            return Ok(Vec::new());
        }
        let thread = match post.topic {
            Some(root) => Some(root),
            None => self.is_root(post)?.then_some(post.id),
        };
        let mut subscribers = match thread {
            Some(root) => self.subscribers(root)?,
            None => Vec::new(),
        };
        // A root to `all` reaches every name, so it starts every role that
        // activates, as `activate_on_post` does.
        if post.topic.is_none() && post.addressee == "all" && thread.is_some() {
            for role in &self.routing.starting {
                if !subscribers.contains(role) {
                    subscribers.push(role.clone());
                }
            }
        }
        // The owner's reply starts the roles it goes to and no other, the
        // role a Direct thread stores it to included.
        if let Some(to) = self.owner_reply_goes_to(post)? {
            let post = Post {
                addressee: String::new(),
                tags: Vec::new(),
                ..post.clone()
            };
            return Ok(post_activations(&post, &self.routing, &to));
        }
        if let Some(root) = thread {
            let mut concerned = Vec::new();
            for name in subscribers {
                if self.post_concerns(post, root, &name)? {
                    concerned.push(name);
                }
            }
            subscribers = concerned;
        }
        Ok(post_activations(post, &self.routing, &subscribers))
    }

    /// For each role with `activations` on and no `max_tokens_per_day`, the
    /// posts to it that started nothing for want of a budget when they were
    /// written ([`PostActivation::Unbudgeted`], kept in `unstarted_posts`) and
    /// that it has not written after in the same topic: `trouble[]` on
    /// `GET /api/system`. A role with none is left out.
    pub fn unstarted(&self) -> Result<Vec<Unstarted>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT p.at FROM unstarted_posts u JOIN posts p ON p.id = u.post
             WHERE u.role = ?1
               AND NOT EXISTS (SELECT 1 FROM posts l
                               WHERE l.sender = ?1 AND l.id > p.id
                                 AND coalesce(l.topic, l.id) = coalesce(p.topic, p.id))
             ORDER BY p.id",
        )?;
        let mut unstarted = Vec::new();
        for role in &self.routing.unbudgeted {
            let times: Vec<i64> = statement
                .query_map([role], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            if let Some(first) = times.first() {
                unstarted.push(Unstarted {
                    role: role.clone(),
                    count: times.len(),
                    since: Timestamp(*first),
                });
            }
        }
        Ok(unstarted)
    }

    /// The roles of `roles` that are silent (console-api.md Amendment 23,
    /// "A silent role"): a post sent to a role ([`Topic::waiting_on`]), in
    /// an open thread it is subscribed to, has waited longer than `minutes`,
    /// and the role has written no post in any thread and run no command
    /// since it (t-832). `since` is the oldest such post's time. Oldest
    /// first, then by name; a role with none so old is left out.
    pub fn silent(&self, roles: &[&str], minutes: u32) -> Result<Vec<Silent>, StoreError> {
        let cut = self.now().0 - i64::from(minutes) * 60_000;
        let mut silent = Vec::new();
        for role in roles {
            let (last_post, last_command) = self.last_act(role)?;
            // A post is cleared by a later post of the role (by id, which
            // millisecond ties cannot confuse) or by a command strictly
            // later than it. A command has only a millisecond, so one in
            // the post's own millisecond does not clear it (D-832-2).
            // The owner's reply that did not go to the role is not waited
            // for either (t-3019).
            let passed: std::collections::HashSet<i64> = self
                .conn
                .prepare_cached(
                    "SELECT f.post FROM fyi_unstarted f JOIN posts p ON p.id = f.post
                     WHERE f.role = ?1 AND p.sender = ?2",
                )?
                .query_map([role, &OWNER], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            let cleared = |post: &Post| {
                last_post.is_some_and(|id| post.id < id)
                    || last_command.is_some_and(|at| post.at < at)
                    || passed.contains(&post.id)
            };
            let oldest = self
                .open_topics(role)?
                .iter()
                .filter_map(|topic| topic.waiting_after(role, cleared).map(|post| post.at))
                .min();
            if let Some(since) = oldest.filter(|since| since.0 < cut) {
                silent.push(Silent {
                    role: role.to_string(),
                    since,
                });
            }
        }
        silent.sort_by(|a, b| (a.since, &a.role).cmp(&(b.since, &b.role)));
        Ok(silent)
    }

    /// When `role` last acted: the id of its newest post in any topic, and
    /// the last use of one of its tokens, a command it ran over the socket.
    fn last_act(&self, role: &str) -> Result<(Option<i64>, Option<Timestamp>), StoreError> {
        let post: Option<i64> = self.conn.query_row(
            "SELECT MAX(id) FROM posts WHERE sender = ?1",
            [role],
            |row| row.get(0),
        )?;
        let command: Option<i64> = self.conn.query_row(
            "SELECT MAX(last_used_at) FROM tokens
             WHERE identity = ?1 OR identity = 'role:' || ?1",
            [role],
            |row| row.get(0),
        )?;
        Ok((post, command.map(Timestamp)))
    }

    /// The posts of a subject, newest first (`docs/design/roles.md`,
    /// section 10, After a compaction): each post on `ticket` or in a topic
    /// opened on it, and each post of the topic rooted at `topic`.
    pub fn subject_posts(
        &self,
        ticket: Option<TicketId>,
        topic: Option<i64>,
    ) -> Result<Vec<Post>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT p.id, p.at, p.sender, p.addressee, p.kind, p.ticket, p.reply_to, p.body, p.topic,
                    p.tags, p.cc, p.reach, p.repo, p.doc, p.doc_ticket, p.replaces,
                    p.quiet, p.detail, p.card, p.card_text, p.card_answer, p.major, p.revision, p.turn, p.fyi
             FROM posts p
             WHERE ((?1 IS NOT NULL AND (p.ticket = ?1
                    OR p.topic IN (SELECT id FROM posts WHERE ticket = ?1)))
                OR (?2 IS NOT NULL AND COALESCE(p.topic, p.id) = ?2))
               AND p.kind <> 'closed'
             ORDER BY p.id DESC",
        )?;
        let rows = statement.query_map(params![ticket.map(|t| t.0), topic], row_post)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Every post with an id above `id`, oldest first.
    pub fn posts_after(&self, id: i64) -> Result<Vec<Post>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM posts WHERE id > ?1 AND kind <> 'closed' ORDER BY id"
        ))?;
        let rows = statement.query_map([id], row_post)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The newest post's id; 0 on an empty board.
    pub fn last_post_id(&self) -> Result<i64, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT COALESCE(MAX(id), 0) FROM posts", [], |row| {
                row.get(0)
            })?)
    }

    /// Every post from `since` on, whoever it is for, oldest first.
    pub fn posts_since(&self, since: Timestamp) -> Result<Vec<Post>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM posts WHERE at >= ?1 AND kind <> 'closed' ORDER BY id"
        ))?;
        let rows = statement.query_map([since.0], row_post)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Put the card in `file` on `post`, a question just written, in the
    /// caller's transaction, and return the post with it (console-cards.md,
    /// Who may post one). Refused unless `post` is a configured role's
    /// question to `owner` written with no lane's token, and unless the card
    /// passes every rule of the format. Its strings go through the redactor
    /// as a body does; the text form is derived from what is stored.
    pub fn put_card(&self, post: Post, file: &str) -> Result<Post, StoreError> {
        let refuse = |why: String| Err(StoreError::Board(format!("--card: {why}")));
        if super::super::outside::outside_question(&post.body) {
            return refuse(
                "an outside draft has immutable Post it / Don't post options, not a card".into(),
            );
        }
        if super::super::machine_asks::machine_question(&post.body) {
            return refuse(
                "a question about a rented machine has fixed options, not a card".into(),
            );
        }
        let by_lane = self
            .caller
            .as_deref()
            .is_some_and(|caller| caller.starts_with("lane:"));
        if by_lane {
            return refuse(
                "a lane's post takes no card: its questions reach the owner through a park".into(),
            );
        }
        if !self.routing.roles.contains(&post.sender) {
            return refuse(format!(
                "only a configured role posts a card, not {}",
                post.sender
            ));
        }
        if post.kind != PostKind::Question {
            return refuse(format!(
                "a card goes on a question, not a {}",
                post.kind.word()
            ));
        }
        if post.addressee != OWNER {
            return refuse(format!(
                "a card goes to owner, not {}: a role reads text",
                post.addressee
            ));
        }
        let card = super::super::QuestionCard::parse_file(file)
            .map_err(|why| StoreError::Board(format!("--card: {why}")))?;
        let file: serde_json::Value = serde_json::from_str(file)?;
        let stored = self.redacted_strings(card.stored(&file))?;
        let text = super::super::QuestionCard::parse_stored(&stored)
            .map_err(|why| StoreError::Board(format!("--card: once redacted, {why}")))?
            .text_form();
        self.conn.execute(
            "UPDATE posts SET card = ?2, card_text = ?3 WHERE id = ?1",
            params![post.id, stored.to_string(), text],
        )?;
        Ok(Post {
            card: Some(stored),
            card_text: Some(text),
            ..post
        })
    }

    /// Put `answer`, the `card_answer` of the owner's press, on answer
    /// `post` just written, in the caller's transaction.
    pub fn put_card_answer(&self, post: i64, answer: serde_json::Value) -> Result<(), StoreError> {
        let answer = self.redacted_strings(answer)?;
        self.conn.execute(
            "UPDATE posts SET card_answer = ?2 WHERE id = ?1",
            params![post, answer.to_string()],
        )?;
        Ok(())
    }

    /// `value` with every string in it, not its keys, through the redactor.
    pub(super) fn redacted_strings(
        &self,
        value: serde_json::Value,
    ) -> Result<serde_json::Value, StoreError> {
        use serde_json::Value;
        Ok(match value {
            Value::String(text) => Value::String(self.redacted(&text)?),
            Value::Array(list) => Value::Array(
                list.into_iter()
                    .map(|v| self.redacted_strings(v))
                    .collect::<Result<_, _>>()?,
            ),
            Value::Object(map) => Value::Object(
                map.into_iter()
                    .map(|(key, v)| Ok((key, self.redacted_strings(v)?)))
                    .collect::<Result<_, StoreError>>()?,
            ),
            other => other,
        })
    }
}

/// Whether `post` is one of `yardd`'s alerts, parks or dues that opens no
/// thread: its text is held to the one template (console-api.md, "One
/// template for every post `yardd` writes").
fn templated(post: &Post) -> bool {
    post.sender == super::super::commitments::YARDD
        && matches!(post.kind, PostKind::Alert | PostKind::Park | PostKind::Due)
        && post.topic.is_none()
}

/// `post` with its text fitted to the template when [`templated`]: what
/// does not fit goes first in its detail, before what the detail held.
fn fitted(post: Post) -> Post {
    if !templated(&post) {
        return post;
    }
    let (body, over) = super::fit_text(&post.body);
    let detail = match (over.is_empty(), post.detail) {
        (true, detail) => detail,
        (false, None) => Some(over),
        (false, Some(detail)) if detail.trim().is_empty() => Some(over),
        (false, Some(detail)) => Some(format!("{over}\n\n{detail}")),
    };
    Post {
        body,
        detail,
        ..post
    }
}
