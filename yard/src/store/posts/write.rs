//! Writing posts and replies: the rules a post passes, and who is in a thread.

use super::*;

impl Store {
    /// Write `body` as an alert from `yardd` to `owner` unless an earlier
    /// one's body holds `key`, so a condition alerts once across restarts.
    /// Returns whether it wrote.
    pub fn alert_owner_once(
        &self,
        ticket: Option<TicketId>,
        key: &str,
        body: &str,
    ) -> Result<bool, StoreError> {
        self.alert_once(OWNER, ticket, key, body)
    }

    /// Write `body` as an alert from `yardd` to `addressee` unless an
    /// earlier one to it holds `key` in its body. Returns whether it wrote.
    pub fn alert_once(
        &self,
        addressee: &str,
        ticket: Option<TicketId>,
        key: &str,
        body: &str,
    ) -> Result<bool, StoreError> {
        // The check and the write are one transaction: two passes at the
        // same key cannot both see no alert.
        let tx = self.join()?;
        let sent: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM posts WHERE sender = 'yardd'
             AND addressee = ?2 AND kind = 'alert' AND instr(body, ?1) > 0)",
            params![key, addressee],
            |row| row.get(0),
        )?;
        if sent {
            return Ok(false);
        }
        self.new_post(&NewPost {
            sender: "yardd".to_string(),
            addressee: Some(addressee.to_string()),
            kind: PostKind::Alert,
            ticket,
            reply_to: None,
            body: body.to_string(),
        })?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(true)
    }

    /// Write a post and return it with its id: [`Store::new_post_with`]
    /// with no tags, no copies and no reach.
    pub fn new_post(&self, new: &NewPost) -> Result<Post, StoreError> {
        self.new_post_with(new, &[], &[], None, (None, None), None)
    }

    /// [`Store::new_post`], with tags and copies: [`Store::new_post_with`]
    /// with no reach.
    pub fn new_post_tagged(
        &self,
        new: &NewPost,
        tags: &[String],
        cc: &[String],
    ) -> Result<Post, StoreError> {
        self.new_post_with(new, tags, cc, None, (None, None), None)
    }

    /// [`Store::new_post_tagged`], opening the topic already placed in the
    /// piece of work or stream `work` names, with `key` when it is a
    /// stream's (console-api.md, "Pieces of work and streams"). Fails,
    /// writing nothing, when `work` names no row or the post is no topic
    /// root, on a `key` without a stream, and on a `key` the stream holds
    /// an open thread with already.
    pub fn new_post_placed(
        &self,
        new: &NewPost,
        tags: &[String],
        cc: &[String],
        work: Option<&str>,
        key: Option<&str>,
    ) -> Result<Post, StoreError> {
        self.new_post_with(new, tags, cc, None, (work, key), None)
    }

    /// [`Store::new_post_tagged`] with the headline the writer gave, held to
    /// the rules of [`post_headline`]: [`Store::new_post_with`] with no
    /// reach.
    pub fn new_post_headed(
        &self,
        new: &NewPost,
        tags: &[String],
        cc: &[String],
        headline: Option<&str>,
    ) -> Result<Post, StoreError> {
        self.new_post_with(new, tags, cc, headline, (None, None), None)
    }

    /// [`Store::new_post`], with a decision's reach (section 2b of
    /// `docs/design/roles.md`) checked and, for a `repo` decision with no
    /// document ticket, the ticket filed, all in the post's transaction.
    /// A decision given none has reach `ticket`.
    pub fn new_post_reaching(
        &self,
        new: &NewPost,
        asked: Option<&super::super::reach::NewReach>,
    ) -> Result<Post, StoreError> {
        self.new_post_with(new, &[], &[], None, (None, None), asked)
    }

    /// Write a post that tags the names in `tags`, copies in those in `cc`,
    /// has the headline the writer gave, held to the rules of
    /// [`post_headline`], opens the topic placed in the piece of work or stream
    /// `work` names (with `key` for a stream's), and, on a decision, has the reach `asked`, and
    /// return it with its id. Fails, writing nothing, on a bad
    /// name, a blank body, an unknown ticket or post, a reply, answer or
    /// question inside a topic that the topic rules refuse (one that names
    /// no post in a topic, one on a closed topic, one by a name that may not
    /// write there, one with an addressee other than the derived one), a
    /// tag or copy the rules refuse (contracts.md, Board), a headline the
    /// rules refuse, a `work` or `key` [`Store::new_post_placed`] refuses,
    /// and a reach the rules refuse. A `closed` post
    /// is written by [`Store::close_topic`] only, and an `event` by `yardd`
    /// only.
    pub fn new_post_with(
        &self,
        new: &NewPost,
        tags: &[String],
        cc: &[String],
        headline: Option<&str>,
        (work, key): (Option<&str>, Option<&str>),
        asked: Option<&super::super::reach::NewReach>,
    ) -> Result<Post, StoreError> {
        self.write_post(new, tags, cc, headline, (work, key), asked, false)
    }

    /// [`Store::new_post_with`], and with `quiet` a reply that asks nothing
    /// (`yard post --quiet`, console-api.md ticket 21): addressed to `all`
    /// whatever the member count, it makes no one owe and starts no
    /// activation. Only a configured role may write one, only as a `reply`,
    /// with no tag or copy, not to a question, and not while the topic holds an
    /// unanswered question addressed to the writer.
    #[allow(clippy::too_many_arguments)]
    pub fn write_post(
        &self,
        new: &NewPost,
        tags: &[String],
        cc: &[String],
        headline: Option<&str>,
        (work, key): (Option<&str>, Option<&str>),
        asked: Option<&super::super::reach::NewReach>,
        quiet: bool,
    ) -> Result<Post, StoreError> {
        self.write_post_seen(
            new,
            tags,
            cc,
            headline,
            (work, key),
            asked,
            quiet,
            None,
            &[],
        )
    }

    /// [`Store::new_post_tagged`] with the uploads `files` put on the post
    /// in the same transaction (console-api.md, Amendment 2026-12-06 (12)),
    /// and `seen` checked as [`Store::write_post_seen`] does. A post that
    /// carries files may have a blank body, as a reply of a screenshot alone
    /// does (D-319-1, 1); without files a blank body is refused as ever.
    pub fn new_post_files(
        &self,
        new: &NewPost,
        tags: &[String],
        cc: &[String],
        files: &[i64],
        by: &str,
        seen: Option<i64>,
    ) -> Result<Post, StoreError> {
        self.joined(|| {
            let post =
                self.write_post_seen(new, tags, cc, None, (None, None), None, false, seen, files)?;
            self.attach_files(post.id, files, by)?;
            Ok(post)
        })
    }

    /// [`Store::write_post`], refused with [`StoreError::Stale`] when the
    /// post goes into a topic that holds a post after `seen` that is not an
    /// `event` and not the writer's own (`yard post --seen`, contracts.md,
    /// Board). With no `seen`, a post from an activation is checked against
    /// what its session was shown ([`Store::activation_seen`]). A root post
    /// is never refused as stale, and `seen` on one is refused. A blank body
    /// is taken when `files` is not empty, as the caller puts them on the
    /// post.
    #[allow(clippy::too_many_arguments)]
    pub fn write_post_seen(
        &self,
        new: &NewPost,
        tags: &[String],
        cc: &[String],
        headline: Option<&str>,
        (work, key): (Option<&str>, Option<&str>),
        asked: Option<&super::super::reach::NewReach>,
        quiet: bool,
        seen: Option<i64>,
        files: &[i64],
    ) -> Result<Post, StoreError> {
        check_sender(&new.sender)?;
        // A removed role's name is no addressee (roles.md, Amendment
        // 2026-12-09); checked before the standing rewrite clears it.
        if let Some(addressee) = &new.addressee
            && addressee != "all"
            && !self.is_role(addressee)
            && self.role_was_removed(addressee)?
        {
            return Err(StoreError::Board(format!(
                "{addressee} was removed as a role: it is not a configured role"
            )));
        }
        // The owner's plain note to a role is a reply in its standing topic
        // (roles.md section 10, D-208-1).
        let standing = self.standing_post(new, tags, cc, work, quiet)?;
        let standing_role = self.standing_owed(new, tags, standing.is_some())?;
        let new = standing.as_ref().unwrap_or(new);
        if quiet {
            self.check_quiet(new, tags, cc)?;
        }
        // A decision's `Read at` line, whether it is major and who ratifies
        // it (roles.md section 2b).
        let (decided, major) = match new.kind {
            PostKind::Decision => {
                let (decided, major) = self.check_major(new, asked)?;
                (Some(decided), major)
            }
            _ => (None, false),
        };
        let new = decided.as_ref().unwrap_or(new);
        let mut verdict = None;
        let mut tagged = tags.to_vec();
        // With a third member an untagged reply owes no one: tag the role.
        tagged.extend(standing_role);
        let headline =
            post_headline(&new.sender, new.kind, &new.body, headline).map_err(StoreError::Board)?;
        if let Some(addressee) = &new.addressee
            && addressee != "all"
        {
            check_name(addressee)?;
        }
        for name in tags.iter().chain(cc) {
            check_name(name)?;
        }
        if new.body.trim().is_empty() && files.is_empty() {
            return Err(StoreError::BlankPost);
        }
        self.check_lane_note(new, tags, cc)?;
        let tx = self.join()?;
        if let Some(ticket) = new.ticket {
            self.ticket(ticket)?;
        }
        // A reply in a stand-up's topic, and its first line when it objects
        // or withdraws (roles.md section 4).
        let standup = match (new.kind, new.reply_to) {
            (PostKind::Reply, Some(id)) => match self.topic_root(id) {
                Ok(root) => self.standup_of_topic(root.id)?,
                Err(_) => None,
            },
            _ => None,
        };
        let standup_word = standup.and_then(|_| super::super::standup::standup_line(&new.body));
        // The chair's summary of a stand-up.
        let summary = self.check_summary(new)?;
        let given = work.is_some();
        let work = match work {
            Some(slug) => Some(self.work(slug)?),
            None => self.alert_work(new)?,
        };
        if let Some(key) = key {
            self.check_key(work.as_ref(), key, None)?;
        }
        let (addressee, topic) = match (new.kind, new.reply_to) {
            (PostKind::Closed, _) => return Err(StoreError::CloseByPost),
            (PostKind::Due, _) => return Err(StoreError::DueByPost),
            (PostKind::Park, _) => return Err(StoreError::ParkByPost),
            (PostKind::Event, _) => {
                return Err(StoreError::Board(
                    "only yardd writes a post of kind event, inside a topic".into(),
                ));
            }
            (PostKind::Action, _) => return Err(StoreError::ActionByPost),
            (PostKind::Permission, _) => return Err(StoreError::PermissionByPost),
            (PostKind::Answer, None) => return Err(StoreError::AnswerWithoutQuestion),
            (PostKind::Reply, None) if quiet => {
                return Err(StoreError::Board(
                    "--quiet is a reply to a post: name it with --reply-to".into(),
                ));
            }
            (PostKind::Reply, None) => return Err(StoreError::ReplyWithoutPost),
            (PostKind::Answer, Some(id)) => {
                let (addressee, root) = self.answer_rules(new, id, seen)?;
                (addressee, Some(root))
            }
            (PostKind::Reply, Some(id)) if let Some(standup) = standup => {
                let root = self.topic_root(id)?;
                self.refuse_closed_seen(root.id, seen)?;
                self.may_write(&root, &new.sender)?;
                if let Some(said) = &standup_word {
                    let said = said.clone().map_err(StoreError::Board)?;
                    self.check_standup_word(standup, &new.sender, said, quiet)?;
                }
                let derived = match quiet {
                    true => {
                        self.check_quiet_in(&root, id, &new.sender)?;
                        "all".to_string()
                    }
                    false => self.addressee_in(&root, &new.sender, tags)?,
                };
                check_given(new.addressee.as_deref(), &derived, root.id)?;
                (derived, Some(root.id))
            }
            (PostKind::Reply, Some(id))
                if let Some(said) = super::super::major::verdict_line(&new.body) =>
            {
                let said = said.map_err(StoreError::Board)?;
                let root = self.topic_root(id)?;
                let derived = self.verdict_addressee(new, &root, said, quiet)?;
                check_given(new.addressee.as_deref(), &derived, root.id)?;
                // Before the reopening event: a refusal rolls it back, and
                // its id must not be offered as the retry's `--seen`.
                self.check_seen(&new.sender, Some(root.id), seen)?;
                self.reopen_for_verdict(&root, &new.sender, said.0)?;
                verdict = Some(said.0);
                (derived, Some(root.id))
            }
            (PostKind::Reply, Some(id)) => {
                let root = self.topic_root(id)?;
                self.refuse_closed_seen(root.id, seen)?;
                self.may_write(&root, &new.sender)?;
                let derived = match quiet {
                    true => {
                        self.check_quiet_in(&root, id, &new.sender)?;
                        "all".to_string()
                    }
                    // `yardd` reads nothing: the owner's reply in its thread
                    // goes to a role, tagged so it owes an answer
                    // (console-api.md Amendment 14, "A reply to yardd").
                    false
                        if root.sender == super::super::commitments::YARDD
                            && new.sender == OWNER
                            && !self.is_standing_topic(root.id)? =>
                    {
                        let reader = self.yardd_reader(&root)?;
                        if !tagged.contains(&reader) {
                            tagged.push(reader.clone());
                        }
                        reader
                    }
                    false => self.addressee_in(&root, &new.sender, tags)?,
                };
                check_given(new.addressee.as_deref(), &derived, root.id)?;
                (derived, Some(root.id))
            }
            (PostKind::Question, Some(id)) if self.topic_root(id).is_ok() => {
                let root = self.topic_root(id)?;
                self.refuse_closed_seen(root.id, seen)?;
                self.may_write(&root, &new.sender)?;
                let addressee = new.addressee.clone().ok_or(StoreError::NoAddressee)?;
                if addressee == "all" {
                    return Err(StoreError::Board(
                        "a question in a thread names a role or owner, not all".into(),
                    ));
                }
                (addressee, Some(root.id))
            }
            (_, reply_to) => {
                if let Some(id) = reply_to {
                    self.post(id)?;
                }
                let addressee = new.addressee.clone().ok_or(StoreError::NoAddressee)?;
                (addressee, None)
            }
        };
        let tags = tagged.as_slice();
        let reach = match new.kind {
            PostKind::Decision => Some(super::super::reach::Reach {
                major,
                ..self.check_reach(new, asked)?
            }),
            _ if asked.is_some() => return Err(StoreError::ReachNotDecision),
            _ => None,
        };
        // From an activation, refused while another session recorded a
        // decision it has not read (roles.md section 5).
        if let Some(reach) = &reach {
            let repo = (reach.reach == super::super::ReachKind::Repo)
                .then_some(reach.repo.as_deref())
                .flatten();
            self.guard_decision(&new.sender, new.ticket, repo)?;
        }
        self.check_seen(&new.sender, topic, seen)?;

        let at = match new.kind {
            PostKind::Decision => self.decision_at()?,
            _ => self.now(),
        };
        let post = self.insert_post(Post {
            id: 0,
            at,
            sender: new.sender.clone(),
            addressee,
            kind: new.kind,
            ticket: new.ticket,
            reply_to: new.reply_to,
            body: new.body.clone(),
            topic,
            tags: tags.to_vec(),
            cc: cc.to_vec(),
            decision: reach,
            headline,
            quiet,
            detail: None,
            card: None,
            card_text: None,
            card_answer: None,
        })?;
        let post = self.file_doc_ticket(post)?;
        if let Some(verdict) = verdict {
            self.record_verdict(&post, verdict)?;
        }
        if let (Some(standup), Some(Ok(said))) = (standup, &standup_word) {
            self.record_standup_word(standup, &post, *said)?;
        }
        if let Some(standup) = summary {
            self.record_summary(standup, post.id)?;
        }
        if let Some(root) = topic {
            let root = self.post(root)?;
            // The owner joins any open topic, and anyone a topic for `all`,
            // by writing in it.
            if (post.sender == OWNER || root.addressee == "all")
                && !self.is_member(root.id, &post.sender)?
            {
                self.add_member(root.id, &post.sender, &post.sender)?;
            }
            // A question inside a thread brings a new addressee in; one who
            // is a member already is only asked. It is not a tag, so a role
            // with no budget may be asked: the post is stored and starts
            // nothing.
            if post.kind == PostKind::Question {
                match self.is_member(root.id, &post.addressee)? {
                    true => self.check_known(&post.addressee)?,
                    false => self.bring_in(&root, &post, &post.addressee, false)?,
                }
            }
        }
        if !tags.is_empty() || !cc.is_empty() {
            let root = match post.topic {
                Some(root) => self.post(root)?,
                None if self.is_root(&post)? => post.clone(),
                None => {
                    return Err(StoreError::Board(
                        "--tag and --cc are valid only on a topic root or a reply".into(),
                    ));
                }
            };
            for name in tags {
                self.bring_in(&root, &post, name, true)?;
            }
            for name in cc {
                self.bring_in(&root, &post, name, false)?;
            }
        }
        if let Some(work) = &work {
            match self.is_root(&post)? {
                true => self.start_in(post.id, work, key)?,
                false if given => {
                    return Err(StoreError::Board(
                        "--work is valid only on a topic root".into(),
                    ));
                }
                false => {}
            }
        }
        // The names this write brought in are among the post's recipients
        // (D-891-1, 2).
        self.record_recipients(&post)?;
        self.fire_on_post(&post)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(post)
    }

    /// A post to `lane` is a note on a ticket, for the job doing its work
    /// now (`docs/design/harness.md` section 2): only a role or the owner
    /// writes one, never with a lane's token, outside any topic and with no
    /// tag or copy.
    fn check_lane_note(
        &self,
        new: &NewPost,
        tags: &[String],
        cc: &[String],
    ) -> Result<(), StoreError> {
        if new.addressee.as_deref() != Some(super::super::LANE) {
            return Ok(());
        }
        let refuse = |why: &str| Err(StoreError::Board(format!("a post to lane {why}")));
        if new.kind != PostKind::Note {
            return refuse("is a note: --kind note");
        }
        if new.ticket.is_none() {
            return refuse("names the ticket whose job it is for: --ticket");
        }
        if new.reply_to.is_some() || !tags.is_empty() || !cc.is_empty() {
            return refuse("replies to nothing and tags or copies no one");
        }
        let by_lane = self
            .caller
            .as_deref()
            .is_some_and(|caller| caller.starts_with("lane:"));
        if by_lane || (new.sender != OWNER && !self.routing.roles.contains(&new.sender)) {
            return refuse("is written by a role or the owner, never a lane");
        }
        Ok(())
    }

    /// The addressee and topic of an answer replying to post `id`, or why
    /// it is refused. An answer naming a question inside a topic answers
    /// that question: its addressee or the owner answers it, once. Any
    /// other answer answers the root's question, and closes the topic.
    fn answer_rules(
        &self,
        new: &NewPost,
        id: i64,
        seen: Option<i64>,
    ) -> Result<(String, i64), StoreError> {
        let target = self.post(id)?;
        let root = match self.topic_root(id) {
            Err(StoreError::NotInTopic(_)) => return Err(StoreError::NotAQuestion(id)),
            root => root?,
        };
        self.refuse_closed_seen(root.id, seen)?;
        let inner = target.kind == PostKind::Question && target.topic.is_some();
        let question = match (inner, root.kind) {
            (true, _) => target,
            (false, PostKind::Question) => root.clone(),
            (false, _) => return Err(StoreError::NotAQuestion(id)),
        };
        if inner {
            let answered: bool = self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM posts WHERE kind = 'answer' AND reply_to = ?1)",
                [question.id],
                |row| row.get(0),
            )?;
            if answered {
                return Err(StoreError::Board(format!(
                    "question {} is answered already",
                    question.id
                )));
            }
            if new.sender != question.addressee && new.sender != OWNER {
                return Err(StoreError::Board(format!(
                    "{} may not answer question {}: its addressee or the owner answers it",
                    new.sender, question.id
                )));
            }
        } else {
            // An answer to the root closes the topic, so only who may close
            // it may give it.
            if root.addressee == "all" && new.sender != root.sender {
                return Err(StoreError::MayNotClose {
                    name: new.sender.clone(),
                    topic: root.id,
                });
            }
            self.may_write(&root, &new.sender)?;
            self.check_may_close(&root, &new.sender)?;
            // A reopen leaves the root question answered: it takes no second answer.
            let replies = self.topic_replies(root.id)?;
            if replies.iter().any(|post| {
                post.kind == PostKind::Answer && answered_by(post, &root, &replies) == root.id
            }) {
                return Err(StoreError::Board(format!(
                    "question {} is answered already",
                    root.id
                )));
            }
        }
        let derived = match new.sender == question.sender {
            true => self.addressee_in(&root, &new.sender, &[])?,
            false => question.sender.clone(),
        };
        check_given(new.addressee.as_deref(), &derived, root.id)?;
        Ok((derived, root.id))
    }

    /// The rules of `--quiet` that need no topic: only a configured role,
    /// only on a reply, and never with a tag or a copy: a copy adds a member,
    /// and a member count above two would take `all`'s owing away.
    fn check_quiet(&self, new: &NewPost, tags: &[String], cc: &[String]) -> Result<(), StoreError> {
        if new.kind != PostKind::Reply {
            return Err(StoreError::Board(format!(
                "--quiet is valid only with --kind reply, not on a {}",
                new.kind.word()
            )));
        }
        if !tags.is_empty() {
            return Err(StoreError::Board(
                "--quiet asks no one, so it takes no --tag".into(),
            ));
        }
        if !cc.is_empty() {
            return Err(StoreError::Board(
                "--quiet changes no one's owing, so it takes no --cc: a copy adds a member".into(),
            ));
        }
        if !self.routing.roles.contains(&new.sender) {
            return Err(StoreError::Board(format!(
                "--quiet is for a configured role, and {} is not one: a lane's post \
                 always reaches the role it reports to, and the owner's reply is never quiet",
                new.sender
            )));
        }
        Ok(())
    }

    /// The rules of `--quiet` inside the topic of `root`: the post it
    /// replies to, `reply_to`, is no question, and the topic holds no
    /// unanswered question addressed to `sender`. A role that owes an
    /// answer cannot clear its owing with a quiet line.
    fn check_quiet_in(&self, root: &Post, reply_to: i64, sender: &str) -> Result<(), StoreError> {
        if self.post(reply_to)?.kind == PostKind::Question {
            return Err(StoreError::Board(format!(
                "--quiet may not reply to question {reply_to}: a question needs an answer"
            )));
        }
        let topic = self.topic(root.id)?;
        if let Some(question) = unanswered(&topic).find(|question| question.addressee == sender) {
            return Err(StoreError::Board(format!(
                "--quiet is refused while question {} to {sender} is unanswered",
                question.id
            )));
        }
        Ok(())
    }

    /// Whether `name` may write in the topic of `root`: a member, the
    /// owner, or anyone in a topic for `all`.
    fn may_write(&self, root: &Post, name: &str) -> Result<(), StoreError> {
        if name == OWNER || root.addressee == "all" || self.is_member(root.id, name)? {
            return Ok(());
        }
        Err(StoreError::NotAParty {
            name: name.to_string(),
            topic: root.id,
        })
    }

    /// The role that reads the owner's reply in a thread `yardd` started:
    /// the role that handed the card on when one did (console-api.md
    /// Amendment 15); else the taker of the open park of the thread's
    /// ticket when that is a role; else `[console] yardd_replies_to`, else
    /// `unknown_filer`.
    fn yardd_reader(&self, root: &Post) -> Result<String, StoreError> {
        if let Some(role) = self.handed_by(root.id)? {
            return Ok(role);
        }
        if let Some(ticket) = root.ticket
            && let Some(park) = self.open_park(ticket)?
            && self.routing.roles.contains(&park.addressee)
        {
            return Ok(park.addressee);
        }
        let routing = &self.routing;
        Ok(routing
            .yardd_replies_to
            .clone()
            .unwrap_or_else(|| routing.unknown_filer.clone()))
    }

    /// Who a reply by `sender` in the topic of `root` goes to: `all` once
    /// the topic has more than two members, counting the sender and the
    /// names the reply tags in (`joining`; a copy changes no one's owing), else the
    /// other party. So a line that tags a role into a thread of two goes to
    /// `all`, and only the tagged role owes (console-api.md ticket 16).
    pub(super) fn addressee_in(
        &self,
        root: &Post,
        sender: &str,
        joining: &[String],
    ) -> Result<String, StoreError> {
        let mut names = self.members(root.id)?;
        names.push(sender.to_string());
        names.extend(joining.iter().cloned());
        names.sort();
        names.dedup();
        match names.len() > 2 {
            true => Ok("all".to_string()),
            false => match self.standing_other_party(root.id, sender)? {
                Some(other) => Ok(other),
                None => other_party(root, sender),
            },
        }
    }

    /// Bring `name` into the topic of `root` by `post`'s tag (`tag`), copy,
    /// or question: only a role or the owner may, as a member; `name` must
    /// be a configured role or the owner; and a role's tag of a role that
    /// starts activations with no daily budget is refused. A name not yet a
    /// member joins, with an `event` saying who added it.
    fn bring_in(&self, root: &Post, post: &Post, name: &str, tag: bool) -> Result<(), StoreError> {
        let by = post.sender.as_str();
        let roles = &self.routing.roles;
        let is_role = |name: &str| roles.iter().any(|role| role == name);
        let what = match (post.kind, tag) {
            (PostKind::Question, _) if post.topic.is_some() && name == post.addressee => {
                "ask a new member"
            }
            (_, true) => "tag",
            (_, false) => "copy in",
        };
        if by != OWNER && !is_role(by) {
            return Err(StoreError::Board(format!(
                "{by} may not {what} {name}: only a role or the owner may"
            )));
        }
        if !self.is_member(root.id, by)? {
            return Err(StoreError::Board(format!(
                "{by} may not {what} {name}: {by} is not a member of topic {}",
                root.id
            )));
        }
        self.check_known(name)?;
        if tag && by != OWNER && self.routing.unbudgeted.iter().any(|role| role == name) {
            return Err(StoreError::Board(format!(
                "{by} may not {what} {name}: role {name} starts activations and has no \
                 max_tokens_per_day; set max_tokens_per_day in [roles.{name}]"
            )));
        }
        if self.is_member(root.id, name)? {
            return Ok(());
        }
        self.add_member(root.id, name, by)?;
        self.insert_post(Post {
            id: 0,
            at: self.now(),
            sender: super::super::commitments::YARDD.to_string(),
            addressee: "all".to_string(),
            kind: PostKind::Event,
            ticket: root.ticket,
            reply_to: Some(post.id),
            body: format!("{name} added by {by}"),
            topic: Some(root.id),
            tags: Vec::new(),
            cc: Vec::new(),
            decision: None,
            headline: Some(fit_headline(&format!("{name} added by {by}"))),
            quiet: false,
            detail: None,
            card: None,
            card_text: None,
            card_answer: None,
        })?;
        Ok(())
    }

    /// Whether `by` may close the topic of `root`, by a `closed` post or by
    /// answering its root question: the root's author, and in a topic of two
    /// names its recipient; the owner, any topic; `yardd`, by its own rules.
    /// Here a topic the owner started is closed only by the owner or
    /// `yardd`; `close_topic` lets a member role finish one too
    /// ([`Self::check_role_may_finish`]), but not by answering its root.
    pub(super) fn check_may_close(&self, root: &Post, by: &str) -> Result<(), StoreError> {
        let two_names = root.addressee != "all" && self.members(root.id)?.len() <= 2;
        let may = by == OWNER
            || by == super::super::commitments::YARDD
            || (root.sender != OWNER && (by == root.sender || (two_names && by == root.addressee)));
        match may {
            true => Ok(()),
            false => Err(StoreError::MayNotClose {
                name: by.to_string(),
                topic: root.id,
            }),
        }
    }

    /// A member role closes a thread, the owner's or a role's, once it owes
    /// nothing in it, no question to the owner in it is unanswered, and its ticket,
    /// if any, is merged or closed. Refused naming the first that fails.
    pub(super) fn check_role_may_finish(&self, root: &Post, by: &str) -> Result<(), StoreError> {
        let topic = self.read_topic(root.clone())?;
        let reason = if topic.owed_by(by) || topic.owed_by("all") {
            Some("you owe a reply in it".to_string())
        } else if unanswered(&topic).any(|question| question.addressee == OWNER) {
            Some("a question to the owner is open".to_string())
        } else {
            match root.ticket {
                Some(ticket) if self.ticket(ticket)?.state != super::super::TicketState::Closed => {
                    Some(format!("{ticket} is not merged or closed"))
                }
                _ => None,
            }
        };
        match reason {
            None => Ok(()),
            Some(reason) => Err(StoreError::Board(format!(
                "{by} may not mark thread {} done yet: {reason}",
                root.id
            ))),
        }
    }

    /// `name` must be a configured role or the owner.
    pub(in crate::store) fn check_known(&self, name: &str) -> Result<(), StoreError> {
        match name == OWNER || self.routing.roles.iter().any(|role| role == name) {
            true => Ok(()),
            false => Err(StoreError::Board(format!(
                "{name} is not a configured role or owner"
            ))),
        }
    }

    /// The members of topic `root`, in join order, ties broken by name.
    pub fn members(&self, root: i64) -> Result<Vec<String>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT name FROM topic_members WHERE topic = ?1 ORDER BY since, name")?;
        let rows = statement.query_map([root], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Whether `name` muted the topic of root `root`.
    pub fn muted(&self, root: i64, name: &str) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT muted FROM topic_members WHERE topic = ?1 AND name = ?2",
                params![root, name],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    /// Set `name`'s mute on the topic `id` is in, making `name` a member
    /// when it is not one. A mute writes no post. Returns the root's id.
    pub fn set_muted(&self, id: i64, name: &str, muted: bool) -> Result<i64, StoreError> {
        check_name(name)?;
        let tx = self.join()?;
        let root = self.topic_root(id)?;
        self.add_member(root.id, name, name)?;
        self.conn.execute(
            "UPDATE topic_members SET muted = ?3 WHERE topic = ?1 AND name = ?2",
            params![root.id, name, muted],
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(root.id)
    }
}
