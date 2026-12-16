//! The post rows: inserting, redacting and reading posts, and cards.

use super::*;

impl Store {
    /// Record a press of a button: an `action` post from `by` (`owner` for
    /// the console) to `all`, about `ticket` when the press named one, whose
    /// body and headline are `line`, one plain line saying what the press
    /// did.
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
        let post = self.insert_post(Post {
            id: 0,
            at: self.now(),
            sender: by.to_string(),
            addressee: "all".to_string(),
            kind: PostKind::Action,
            ticket,
            reply_to: None,
            body: line.to_string(),
            topic: None,
            tags: Vec::new(),
            cc: Vec::new(),
            decision: None,
            headline: Some(line.to_string()),
            quiet: false,
            detail: None,
            card: None,
            card_text: None,
            card_answer: None,
        })?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(post)
    }

    /// The headline stored with a post: `None` for a kind that carries none.
    pub fn post_headline(&self, id: i64) -> Result<Option<String>, StoreError> {
        let headline = self
            .conn
            .query_row("SELECT headline FROM posts WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()?;
        Ok(headline.flatten())
    }

    /// The store with `redactor` run over every post's body and headline
    /// before it is stored.
    pub fn with_redactor(mut self, redactor: Known) -> Store {
        self.redactor = Some(redactor);
        self
    }

    /// The store with the GitHub tokens in `tokens` removed from every post
    /// too: those yardd holds now, which no config file names.
    pub fn with_held_tokens(mut self, tokens: crate::ports::github::live::TokenCache) -> Store {
        self.held = Some(tokens);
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

    /// The store with no activation's token behind its writes.
    #[cfg(test)]
    pub(crate) fn without_activation(mut self) -> Store {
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
    #[cfg(test)]
    pub(crate) fn set_caller(&mut self, name: Option<&str>) {
        self.caller = name.map(str::to_string);
    }

    /// `text` as the redactor leaves it, with the yard tokens this store
    /// issued and the GitHub tokens yardd holds now; unchanged when the
    /// store has no redactor.
    pub(in crate::store) fn redacted(&self, text: &str) -> String {
        match &self.redactor {
            Some(redactor) => {
                let held = self
                    .held
                    .as_ref()
                    .map(|tokens| tokens.held(self.now()))
                    .unwrap_or_default();
                redactor.redact_hosts(
                    text,
                    &held,
                    &|word| {
                        matches!(
                            self.token_by_hash(&crate::service::actor::hash(word)),
                            Ok(Some(_))
                        )
                    },
                    !self.keep_hosts.get(),
                )
            }
            None => text.to_string(),
        }
    }

    /// A post's body as the redactor leaves it. A question's body is JSON:
    /// each text field is redacted as decoded, since a JSON escape can hide
    /// a secret in the serialized text, and a redacted path can eat its
    /// closing quote.
    fn redacted_body(&self, kind: PostKind, body: &str) -> String {
        if self.redactor.is_none() {
            return body.to_string();
        }
        let parsed = match kind {
            PostKind::Question => QuestionBody::parse(body).ok(),
            _ => None,
        };
        let Some(question) = parsed else {
            return self.redacted(body);
        };
        let each = |lines: &[String]| -> Vec<String> {
            lines.iter().map(|line| self.redacted(line)).collect()
        };
        let redacted = QuestionBody {
            topic: self.redacted(&question.topic),
            keep_list: question.keep_list,
            title: self.redacted(&question.title),
            context: each(&question.context),
            options: question
                .options
                .iter()
                .map(|option| QuestionOption {
                    key: self.redacted(&option.key),
                    label: self.redacted(&option.label),
                    recommended: option.recommended,
                    body: each(&option.body),
                    for_: option.for_.as_deref().map(each),
                    against: option.against.as_deref().map(each),
                })
                .collect(),
            recommendation: self.redacted(&question.recommendation),
            diffs: question
                .diffs
                .iter()
                .map(|diff| QuestionDiff {
                    path: self.redacted(&diff.path),
                    text: self.redacted(&diff.text),
                    shown: diff.shown,
                })
                .collect(),
        };
        match redacted == question {
            true => body.to_string(),
            false => serde_json::to_string(&redacted).unwrap_or_else(|_| self.redacted(body)),
        }
    }

    /// Insert `post`, ignoring its id, and return it with the id given. Its
    /// body and headline go through the redactor first, whoever wrote it.
    pub(in crate::store) fn insert_post(&self, post: Post) -> Result<Post, StoreError> {
        let post = Post {
            body: self.redacted_body(post.kind, &post.body),
            headline: post
                .headline
                .as_deref()
                .map(|headline| self.redacted(headline)),
            detail: post.detail.as_deref().map(|detail| self.redacted(detail)),
            ..post
        };
        let decision = post.decision.as_ref();
        let id: i64 = self.conn.query_row(
            "INSERT INTO posts (at, sender, addressee, kind, ticket, reply_to, body, topic, tags, cc,
                                headline, reach, repo, doc, doc_ticket, replaces, quiet, activation,
                                detail, lane, major)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
                     ?19, ?20, ?21)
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
                serde_json::to_string(&post.cc)?,
                post.headline,
                decision.map(|reach| reach.reach.word()),
                decision.and_then(|reach| reach.repo.as_deref()),
                decision.and_then(|reach| reach.doc.as_deref()),
                decision.and_then(|reach| reach.doc_ticket.map(|ticket| ticket.0)),
                decision.and_then(|reach| reach.replaces),
                post.quiet,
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
            ],
            |row| row.get(0),
        )?;
        // The suppression is decided now, under today's routing, and kept:
        // a later change of budget does not rewrite what happened to it.
        let post = Post { id, ..post };
        self.record_recipients(&post)?;
        for withheld in post_activations(&post, &self.routing) {
            if let PostActivation::Unbudgeted(role) = withheld {
                self.conn.execute(
                    "INSERT OR IGNORE INTO unstarted_posts (post, role) VALUES (?1, ?2)",
                    params![id, role],
                )?;
            }
        }
        // A root's first members are its author and addressee; an alert
        // to the owner is a root, and so is one from `yardd` to a role
        // (console-api.md Amendment 15).
        let root = post.topic.is_none()
            && (post.kind.opens_topic()
                || post.kind == PostKind::Decision
                || (post.kind == PostKind::Alert
                    && (post.addressee == OWNER
                        || (post.sender == super::super::commitments::YARDD
                            && post.addressee != "all"))));
        if root {
            for name in [&post.sender, &post.addressee] {
                if name != "all" {
                    self.conn.execute(
                        "INSERT OR IGNORE INTO topic_members (topic, name, since, added_by)
                         VALUES (?1, ?2, ?3, ?4)",
                        params![id, name, post.at.0, post.sender],
                    )?;
                }
            }
        }
        Ok(post)
    }

    /// Record who `post` is for, if it is to `all` (t-891): in a topic, the
    /// topic's members now and the names it tags or copies; in no topic, or
    /// a root, the configured roles and the owner. Run again once a write's
    /// own membership changes are made, so a post that brings a name in is
    /// for it; a name that joins or leaves later changes nothing. A post to
    /// a name records nothing: it is that name's.
    pub(in crate::store) fn record_recipients(&self, post: &Post) -> Result<(), StoreError> {
        if post.addressee != "all" {
            return Ok(());
        }
        let mut insert = self
            .conn
            .prepare_cached("INSERT OR IGNORE INTO post_recipients (post, name) VALUES (?1, ?2)")?;
        match post.topic {
            Some(topic) => {
                self.conn.execute(
                    "INSERT OR IGNORE INTO post_recipients (post, name)
                     SELECT ?1, name FROM topic_members WHERE topic = ?2",
                    params![post.id, topic],
                )?;
                for name in post.tags.iter().chain(&post.cc) {
                    insert.execute(params![post.id, name])?;
                }
            }
            None => {
                for name in
                    std::iter::once(OWNER).chain(self.routing.roles.iter().map(String::as_str))
                {
                    insert.execute(params![post.id, name])?;
                }
            }
        }
        Ok(())
    }

    /// One post by id, unfiltered.
    pub fn post(&self, id: i64) -> Result<Post, StoreError> {
        let post = self.conn.query_row(
            &format!("SELECT {COLUMNS} FROM posts WHERE id = ?1"),
            [id],
            row_post,
        );
        match post {
            Ok(post) => Ok(post),
            Err(rusqlite::Error::QueryReturnedNoRows) => Err(StoreError::NoPost(id)),
            Err(error) => Err(error.into()),
        }
    }

    /// The posts a filter selects, oldest first. A question is open while
    /// its topic is. A post to `all` is for the names recorded when it was
    /// written ([`Self::record_recipients`]), not for whoever is a member
    /// now. A root, and a post in no topic, to `all` is also for every name
    /// that is not a configured role or the owner, a lane's for one; one
    /// written before recipients were recorded is for every name.
    pub fn read_posts(&self, filter: &PostFilter<'_>) -> Result<Vec<Post>, StoreError> {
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
        let mut statement = self.conn.prepare(&format!(
            "SELECT p.id, p.at, p.sender, p.addressee, p.kind, p.ticket, p.reply_to, p.body, p.topic,
                    p.tags, p.cc, p.headline, p.reach, p.repo, p.doc, p.doc_ticket, p.replaces,
                    p.quiet, p.detail, p.card, p.card_text, p.card_answer, p.major
             FROM posts p
             WHERE (p.addressee = ?1
                    OR (p.addressee = 'all'
                        AND (?1 = 'all'
                             OR EXISTS (SELECT 1 FROM post_recipients r
                                        WHERE r.post = p.id AND r.name = ?1)
                             OR (p.topic IS NULL
                                 AND (NOT EXISTS (SELECT 1 FROM post_recipients r
                                                  WHERE r.post = p.id)
                                      OR (?1 <> ?6
                                          AND NOT EXISTS (SELECT 1 FROM json_each(?5)
                                                          WHERE value = ?1)))))))
               AND p.id > ?2
               AND (?3 IS NULL OR p.kind = ?3)
               AND (?4 = 0 OR (CASE WHEN p.topic IS NULL
                    THEN NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = p.id AND {CLOSES})
                    ELSE NOT EXISTS (SELECT 1 FROM posts a WHERE a.kind = 'answer' AND a.reply_to = p.id)
                         AND NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = p.topic AND {CLOSES})
                    END))
             ORDER BY p.id"
        ))?;
        let rows = statement.query_map(
            params![
                filter.addressee,
                filter.after,
                kind,
                i64::from(filter.open_questions),
                serde_json::to_string(&self.routing.roles)?,
                OWNER,
            ],
            row_post,
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The activations `post` starts: [`post_activations`] under this store's
    /// routing.
    pub fn post_activations(&self, post: &Post) -> Vec<PostActivation> {
        post_activations(post, &self.routing)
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
    /// "A silent role"): a post a role owes on, in an open topic, has waited
    /// longer than `minutes`, and the role has written no post in any topic
    /// and run no command since it (t-832). `since` is the oldest such
    /// post's time. Oldest first, then by name; a role owing nothing so old
    /// is left out.
    pub fn silent(&self, roles: &[&str], minutes: u32) -> Result<Vec<Silent>, StoreError> {
        let cut = self.now().0 - i64::from(minutes) * 60_000;
        let mut silent = Vec::new();
        for role in roles {
            let (last_post, last_command) = self.last_act(role)?;
            // A post is cleared by a later post of the role (by id, which
            // millisecond ties cannot confuse) or by a command strictly
            // later than it. A command has only a millisecond, so one in
            // the post's own millisecond does not clear it (D-832-2).
            let cleared = |post: &Post| {
                last_post.is_some_and(|id| post.id < id)
                    || last_command.is_some_and(|at| post.at < at)
            };
            let oldest = self
                .open_topics(role)?
                .iter()
                .filter_map(|topic| topic.owed_after(role, cleared).map(|post| post.at))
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
                    p.tags, p.cc, p.headline, p.reach, p.repo, p.doc, p.doc_ticket, p.replaces,
                    p.quiet, p.detail, p.card, p.card_text, p.card_answer, p.major
             FROM posts p
             WHERE (?1 IS NOT NULL AND (p.ticket = ?1
                    OR p.topic IN (SELECT id FROM posts WHERE ticket = ?1)))
                OR (?2 IS NOT NULL AND COALESCE(p.topic, p.id) = ?2)
             ORDER BY p.id DESC",
        )?;
        let rows = statement.query_map(params![ticket.map(|t| t.0), topic], row_post)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Every post with an id above `id`, oldest first.
    pub fn posts_after(&self, id: i64) -> Result<Vec<Post>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM posts WHERE id > ?1 ORDER BY id"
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
            "SELECT {COLUMNS} FROM posts WHERE at >= ?1 ORDER BY id"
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
        let stored = self.redacted_strings(card.stored(&file));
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
        let answer = self.redacted_strings(answer);
        self.conn.execute(
            "UPDATE posts SET card_answer = ?2 WHERE id = ?1",
            params![post, answer.to_string()],
        )?;
        Ok(())
    }

    /// `value` with every string in it, not its keys, through the redactor.
    fn redacted_strings(&self, value: serde_json::Value) -> serde_json::Value {
        use serde_json::Value;
        match value {
            Value::String(text) => Value::String(self.redacted(&text)),
            Value::Array(list) => {
                Value::Array(list.into_iter().map(|v| self.redacted_strings(v)).collect())
            }
            Value::Object(map) => Value::Object(
                map.into_iter()
                    .map(|(key, v)| (key, self.redacted_strings(v)))
                    .collect(),
            ),
            other => other,
        }
    }
}
