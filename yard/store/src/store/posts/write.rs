//! Writing posts and replies: the rules a post passes.

use super::*;

/// The event a `yardd` notice about a ticket records, for its Activity.
const NOTICE_SENT: &str = "notice.sent";

impl Store {
    /// A hold clear must not be undone by a refused notice. Keep a failed
    /// notice's partial writes out of the caller's transaction.
    pub fn hold_clear_notice(&self, new: &NewPost) -> Result<(), StoreError> {
        self.conn.execute_batch("SAVEPOINT hold_clear_notice")?;
        if let Err(error) = self.new_post(new) {
            self.conn
                .execute_batch("ROLLBACK TO hold_clear_notice; RELEASE hold_clear_notice")?;
            eprintln!("yardd: hold clear notice was not sent: {error}");
        } else {
            self.conn.execute_batch("RELEASE hold_clear_notice")?;
        }
        Ok(())
    }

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
        // same key cannot both see no alert. A key longer than the
        // template's headline is whole only in the detail.
        let tx = self.join()?;
        let sent: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM posts WHERE sender = 'yardd'
             AND addressee = ?2 AND kind = 'alert'
             AND (instr(body, ?1) > 0 OR instr(COALESCE(detail, ''), ?1) > 0))",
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

    /// `yardd`'s notice `new` to one name, like a stop's: it opens no
    /// thread, and a role it is to is woken on it (console-api.md, What
    /// `yardd` posts). For the caller's transaction or its own.
    pub fn yardd_notice(&self, new: &NewPost) -> Result<Post, StoreError> {
        let Some(to) = new.addressee.clone() else {
            return Err(StoreError::Board("a notice is to one name".to_string()));
        };
        check_name(&to)?;
        if new.body.trim().is_empty() {
            return Err(StoreError::BlankPost);
        }
        let tx = self.join()?;
        if let Some(ticket) = new.ticket {
            self.ticket(ticket)?;
        }
        let post = self.insert_unrooted(Post {
            id: 0,
            at: self.now(),
            sender: super::super::commitments::YARDD.to_string(),
            addressee: to.clone(),
            kind: PostKind::Post,
            ticket: new.ticket,
            reply_to: None,
            body: new.body.clone(),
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
        })?;
        if let Some(ticket) = post.ticket {
            // The notice is a line on the ticket's Activity too
            // (console-api.md, Notices live on the ticket).
            let headline = post.body.lines().next().unwrap_or_default();
            self.append_event(
                ticket,
                NOTICE_SENT,
                &serde_json::json!({"to": to, "post": post.id, "headline": headline, "body": post.body}),
            )?;
        }
        self.fire_on_post(&post)?;
        if self.routing.activating.contains_key(&to) {
            self.queue_activation(
                &to,
                super::super::lessons::Subject::of(
                    super::super::lessons::SubjectKind::Post,
                    Some(post.id),
                ),
                post.ticket,
                false,
                super::super::commitments::YARDD,
            )?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(post)
    }

    /// Write a post and return it with its id: [`Store::new_post_with`]
    /// with no tags, no copies and no reach.
    pub fn new_post(&self, new: &NewPost) -> Result<Post, StoreError> {
        self.new_post_with(new, &[], (None, None), None)
    }

    /// [`Store::new_post`], with tags: [`Store::new_post_with`] with no
    /// reach.
    #[cfg(any(test, feature = "test-support"))]
    pub fn new_post_tagged(&self, new: &NewPost, tags: &[String]) -> Result<Post, StoreError> {
        self.new_post_with(new, tags, (None, None), None)
    }

    /// [`Store::new_post_tagged`], opening the topic already placed in the
    /// channel `work` names, with `key` when it has one (console-api.md,
    /// "Channels"). Fails,
    /// writing nothing, when `work` names no row or the post is no topic
    /// root, on a `key` without a stream, and on a `key` the stream holds
    /// an open thread with already.
    pub fn new_post_placed(
        &self,
        new: &NewPost,
        tags: &[String],
        work: Option<&str>,
        key: Option<&str>,
    ) -> Result<Post, StoreError> {
        self.new_post_with(new, tags, (work, key), None)
    }

    /// [`Store::new_post_tagged`] for `yardd`'s templates: the body written
    /// is `headline` fitted as its first line, then the body
    /// ([`headed`]; console-api.md, Headlines).
    pub fn new_post_headed(
        &self,
        new: &NewPost,
        tags: &[String],
        headline: &str,
    ) -> Result<Post, StoreError> {
        // Redacted before it is cut, so that a cut never leaves part of a
        // name the redactor would mask.
        let new = NewPost {
            body: headed_by(
                &new.sender,
                &self.keeping_hosts_of(&new.sender, || self.redacted(headline))?,
                &new.body,
            ),
            ..new.clone()
        };
        self.new_post_with(&new, tags, (None, None), None)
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
        self.new_post_with(new, &[], (None, None), asked)
    }

    /// Write a post that tags the names in `tags`, opens the topic placed
    /// in the channel `work` names (with `key` when it has one), and, on a decision, has the reach `asked`, and return it
    /// with its id. Fails, writing nothing, on a bad name, a blank body, a
    /// role's or lane's question title over 140 bytes
    /// ([`check_question_title`]), an unknown ticket or
    /// post, a reply, answer or question that the topic rules refuse (a
    /// reply given `--to`, a question that is not to the owner, an
    /// answer with an addressee other than its question's writer), a tag
    /// the rules refuse (contracts.md, Board), a `work` or `key`
    /// [`Store::new_post_placed`] refuses, and a reach the rules refuse. An
    /// `event` is written by `yardd` only.
    pub fn new_post_with(
        &self,
        new: &NewPost,
        tags: &[String],
        (work, key): (Option<&str>, Option<&str>),
        asked: Option<&super::super::reach::NewReach>,
    ) -> Result<Post, StoreError> {
        self.write_post_seen(new, tags, (work, key), asked, None, &[])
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
        files: &[i64],
        by: &str,
        seen: Option<i64>,
    ) -> Result<Post, StoreError> {
        self.joined(|| {
            let post = self.write_post_seen(new, tags, (None, None), None, seen, files)?;
            self.attach_files(post.id, files, by)?;
            Ok(post)
        })
    }

    /// [`Store::new_post_with`], refused with [`StoreError::Stale`] when the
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
        (work, key): (Option<&str>, Option<&str>),
        asked: Option<&super::super::reach::NewReach>,
        seen: Option<i64>,
        files: &[i64],
    ) -> Result<Post, StoreError> {
        self.write_post_fyi(new, tags, &[], (work, key), asked, seen, files)
    }

    /// [`Store::write_post_seen`] marking the roles `fyi` names (`yard post
    /// --fyi`, contracts.md, Board): each is subscribed to the thread and
    /// sent the post, and the post starts no run of them. Refused, writing
    /// nothing, on a name that is no configured role, one the post is also
    /// to, and on a post that is neither a topic root nor a reply.
    #[allow(clippy::too_many_arguments)]
    pub fn write_post_fyi(
        &self,
        new: &NewPost,
        tags: &[String],
        fyi: &[String],
        (work, key): (Option<&str>, Option<&str>),
        asked: Option<&super::super::reach::NewReach>,
        seen: Option<i64>,
        files: &[i64],
    ) -> Result<Post, StoreError> {
        self.write_post_as(new, tags, fyi, (work, key), asked, seen, files, false)
    }

    /// [`Store::write_post_fyi`] for an answer to a post that answers no
    /// question, which the CLI stores as a plain post replying to it
    /// (t-3268). The reply may name a post in no topic: it is stored with
    /// its pointer and starts no thread.
    #[allow(clippy::too_many_arguments)]
    pub fn write_converted_answer(
        &self,
        new: &NewPost,
        tags: &[String],
        fyi: &[String],
        (work, key): (Option<&str>, Option<&str>),
        asked: Option<&super::super::reach::NewReach>,
        seen: Option<i64>,
        files: &[i64],
    ) -> Result<Post, StoreError> {
        self.write_post_as(new, tags, fyi, (work, key), asked, seen, files, true)
    }

    /// The body of [`Store::write_post_fyi`]; `converted` is set only by
    /// [`Store::write_converted_answer`].
    #[allow(clippy::too_many_arguments)]
    fn write_post_as(
        &self,
        new: &NewPost,
        tags: &[String],
        fyi: &[String],
        (work, key): (Option<&str>, Option<&str>),
        asked: Option<&super::super::reach::NewReach>,
        seen: Option<i64>,
        files: &[i64],
        converted: bool,
    ) -> Result<Post, StoreError> {
        // Taken before any write this one makes of its own.
        let quoted = self.quoting.take();
        self.check_outside(new)?;
        self.check_machine_ask(new)?;
        let fyi = self.check_fyi(new, tags, fyi)?;
        check_sender(&new.sender)?;
        // Leading blank lines carry nothing: dropped, so the first
        // non-blank line is the headline (D-996-1, 2; t-1489).
        let led = without_leading_blank_lines(&new.body);
        let led = (led != new.body).then(|| NewPost {
            body: led.to_string(),
            ..new.clone()
        });
        let new = led.as_ref().unwrap_or(new);
        // One meant for a conversation whose messages are threads now goes
        // to the thread it answers (roles.md section 10).
        let moved = self.after_the_move(new, seen)?;
        let (new, seen) = match &moved {
            Some((new, seen)) => (new, *seen),
            None => (new, seen),
        };
        // A removed role's name is no addressee (roles.md, Amendment
        // 2026-12-09). A reply in a Direct thread is stored to its role
        // whatever `to` it carries, so a wrong `to` there is not checked
        // (t-1147).
        let in_direct = match (new.kind, new.reply_to) {
            (PostKind::Post, Some(id))
                if !(new.sender == super::super::commitments::YARDD && new.addressee.is_some()) =>
            {
                match self.topic_root(id) {
                    Ok(root) => self.split_direct_role(root.id)?.is_some(),
                    Err(StoreError::NotInTopic(_)) => false,
                    Err(error) => return Err(error),
                }
            }
            _ => false,
        };
        if !in_direct
            && let Some(addressee) = &new.addressee
            && addressee != "all"
            && !self.is_role(addressee)
            && self.role_was_removed(addressee)?
        {
            return Err(StoreError::Board(format!(
                "{addressee} was removed as a role: it is not a configured role"
            )));
        }
        let direct_role = self.direct_owed(new, tags)?;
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
        // A major decision with no `--to` goes to its default ratifier,
        // which `check_fyi` above could not see: it has to be started.
        if let Some(ratifier) = &new.addressee
            && fyi.contains(ratifier)
        {
            return Err(StoreError::Board(format!(
                "{ratifier} ratifies this decision, so the post is to it, and --fyi would keep \
                 it from starting: drop --fyi {ratifier}, or name another ratifier with --to"
            )));
        }
        let mut verdict = None;
        let mut tagged = tags.to_vec();
        if !in_direct
            && let Some(addressee) = &new.addressee
            && addressee != "all"
        {
            check_name(addressee)?;
        }
        for name in tags {
            check_name(name)?;
        }
        if new.body.trim().is_empty() && files.is_empty() {
            return Err(StoreError::BlankPost);
        }
        // A first line of any length is stored and fitted on read
        // (console-api.md, Headlines). A question's title is what its card
        // asks, so a role's or a lane's is held to 140 bytes.
        if new.kind == PostKind::Question
            && new.sender != super::super::commitments::YARDD
            && new.sender != OWNER
        {
            check_question_title(&new.body).map_err(StoreError::Board)?;
        }
        self.check_lane_note(new, tags)?;
        let tx = self.join()?;
        if let Some(ticket) = new.ticket {
            self.ticket(ticket)?;
        }
        // A reply in a stand-up's topic, and its first line when it objects
        // or withdraws (roles.md section 4).
        // A plain post whose `reply_to` names a post in a thread, with no
        // addressee, is a post in that thread (console-api.md, Kinds).
        // `yardd`'s post to one name that points at a post (the item a
        // reaction sends) is in no thread (console-api.md, Reactions).
        let pointer = new.sender == super::super::commitments::YARDD && new.addressee.is_some();
        let thread = match (new.kind, new.reply_to) {
            (PostKind::Post, Some(id)) if !pointer => match self.topic_root(id) {
                Ok(root) => Some(root),
                Err(StoreError::NotInTopic(_)) => None,
                Err(error) => return Err(error),
            },
            _ => None,
        };
        if let Some(root) = &thread
            && let Some(ticket) = new.ticket
            && Some(ticket) != root.ticket
        {
            let root_ticket = root
                .ticket
                .map_or_else(|| "no ticket".to_string(), |ticket| ticket.to_string());
            return Err(StoreError::Board(format!(
                "reply names ticket {ticket}, but the thread's root names {root_ticket}: \
                 drop --ticket or match the root's ticket"
            )));
        }
        let standup = match &thread {
            Some(root) => self.standup_of_topic(root.id)?,
            None => None,
        };
        // The owner's reply whose roles [`Store::owner_reply_goes_to`]
        // decides, a stand-up's aside, is tagged only where the tags and the
        // quote name no role.
        let routed = new.sender == OWNER
            && standup.is_none()
            && self.answer_follows.borrow().is_none()
            && self.closing_note.borrow().is_none()
            && thread
                .as_ref()
                .is_some_and(|root| root.kind != PostKind::Park);
        let named = match quoted {
            _ if tags.iter().any(|name| name == "all" || self.is_role(name)) => true,
            Some(id) => self.role_who_wrote(id)?.is_some(),
            None => false,
        };
        // The owner's line in a Direct thread tags its role: it is sent the
        // post, not only subscribed to it.
        if !(routed && named) {
            tagged.extend(direct_role);
        }
        // The chair's reply to the owner there: one that tags `owner` (a
        // reply's `--to` is a tag) or replies to a post of the owner's.
        let chair_to_owner = standup.is_some()
            && new.kind == PostKind::Post
            && new.sender == self.standup_chair()
            && (tags.iter().any(|name| name == OWNER)
                || match new.reply_to {
                    Some(id) => self.post(id)?.sender == OWNER,
                    None => false,
                });
        // What a stand-up turn or a session writes there counts for the
        // stand-up; an ordinary run's reply does not (D-1511-1).
        let counted = match &thread {
            Some(root) if !self.ordinary_run_on(&new.sender, root.id)? => standup,
            _ => None,
        };
        let standup_word = counted.and_then(|_| super::super::standup::standup_line(&new.body));
        // In a Direct thread the owner's post is stored as addressed to the
        // role, and the role's to the owner, whatever the client sent
        // (t-1147); another role's is to all, as in a channel.
        let dm = match &thread {
            Some(root) => match self.split_direct_role(root.id)? {
                Some(role) if new.sender == OWNER => Some(role),
                Some(role) if new.sender == role => Some(OWNER.to_string()),
                _ => None,
            },
            None => None,
        };
        // The chair's summary of a stand-up.
        let summary = match counted.filter(|_| chair_to_owner) {
            Some(standup) => self.check_summary(standup, new)?,
            None => None,
        };
        let given = work.is_some();
        let work = match work {
            Some(slug) => Some(self.work(slug)?),
            None => self.alert_work(new)?,
        };
        if let Some(key) = key {
            self.check_key(work.as_ref(), key, None)?;
        }
        let (addressee, topic) = match (new.kind, new.reply_to) {
            (PostKind::Due, _) => return Err(StoreError::DueByPost),
            (PostKind::Park, _) => return Err(StoreError::ParkByPost),
            (PostKind::Event, _) => {
                return Err(StoreError::Board(
                    "only yardd writes a post of kind event, inside a topic".into(),
                ));
            }
            (PostKind::Answer, None) => return Err(StoreError::AnswerWithoutQuestion),
            (PostKind::Answer, Some(id)) => {
                let (addressee, root) = self.answer_rules(new, id, seen)?;
                (addressee, Some(root))
            }
            // A question goes to the owner, as a root or inside the thread it
            // is about (console-api.md, Kinds).
            (PostKind::Question, reply_to) => {
                if new.addressee.as_deref() != Some(OWNER) {
                    return Err(StoreError::Board(
                        "a question is to the owner only: write --to owner; to ask a role, \
                         post to it"
                            .into(),
                    ));
                }
                let topic = match reply_to {
                    Some(id) => Some(self.question_thread(new, id, seen)?),
                    None => None,
                };
                (OWNER.to_string(), topic)
            }
            // A post in a thread goes to everyone subscribed to it: it names
            // no addressee (console-api.md, The board).
            (PostKind::Post, Some(_))
                if thread.is_some() && !in_direct && new.addressee.is_some() =>
            {
                return Err(StoreError::Board(
                    "a post in a thread goes to everyone subscribed to it: drop --to, and \
                     --tag a name to send it the post"
                        .into(),
                ));
            }
            (PostKind::Post, Some(_)) if let Some(standup) = standup => {
                let root = thread.as_ref().map_or(0, |root| root.id);
                self.given_seen(root, seen)?;
                if let Some(said) = &standup_word {
                    let said = said.clone().map_err(StoreError::Board)?;
                    self.check_standup_word(standup, &new.sender, said)?;
                }
                ("all".to_string(), Some(root))
            }
            (PostKind::Post, Some(_))
                if let Some(root) = &thread
                    // A note that closes a question approves nothing.
                    && self.closing_note.borrow().is_none()
                    && let Some(said) = super::super::major::verdict_line(&new.body) =>
            {
                let said = said.map_err(StoreError::Board)?;
                // The verdict is sent to the one who answers it, as a tag.
                let to = self.verdict_addressee(new, root, (said.0, &said.1))?;
                if !tagged.contains(&to) {
                    tagged.push(to);
                }
                // Before the reopening event: a refusal rolls it back, and
                // its id must not be offered as the retry's `--seen`.
                self.check_seen(&new.sender, Some(root.id), seen)?;
                self.reopen_for_verdict(root, &new.sender, said.0)?;
                verdict = Some(said.0);
                (
                    dm.clone().unwrap_or_else(|| "all".to_string()),
                    Some(root.id),
                )
            }
            (PostKind::Post, Some(_)) if let Some(root) = &thread => {
                self.given_seen(root.id, seen)?;
                if dm.is_none() && tagged.is_empty() && fyi.is_empty() {
                    self.check_reaches_someone(&new.sender, root)?;
                }
                // `yardd` reads nothing: the owner's post in its thread is
                // sent to a role as a tag (console-api.md Amendment 14, "A
                // reply to yardd").
                let to_reader = match routed {
                    true => !named && self.reply_pointed(root, i64::MAX)?.is_none(),
                    false => root.sender == super::super::commitments::YARDD && new.sender == OWNER,
                };
                if to_reader {
                    let reader = self.yardd_reader(root)?;
                    if !tagged.contains(&reader) {
                        tagged.push(reader);
                    }
                }
                // The note that closes a question is to its asker.
                let to = dm.clone().or_else(|| self.closing_note.borrow().clone());
                (to.unwrap_or_else(|| "all".to_string()), Some(root.id))
            }
            (_, reply_to) => {
                if let Some(id) = reply_to {
                    self.post(id)?;
                    // A post that answers another is a post in its thread:
                    // the one it answers must be in one, unless it is a
                    // converted answer (t-3268).
                    if new.kind == PostKind::Post && !pointer && !converted {
                        return Err(StoreError::NotInTopic(id));
                    }
                }
                let addressee = match &new.addressee {
                    Some(addressee) => addressee.clone(),
                    // A role's root that only informs is to nobody: nothing
                    // waits on a role it names with `--fyi` (t-1466).
                    None if new.kind == PostKind::Post
                        && !fyi.is_empty()
                        && self.is_role(&new.sender) =>
                    {
                        String::new()
                    }
                    // A minor `repo` decision is to nobody too (roles.md
                    // section 2b).
                    None if new.kind == PostKind::Decision
                        && !major
                        && asked.is_some_and(|asked| {
                            asked.reach == Some(super::super::ReachKind::Repo)
                        }) =>
                    {
                        String::new()
                    }
                    None => return Err(StoreError::NoAddressee),
                };
                (addressee, None)
            }
        };
        let tags = tagged.as_slice();
        let fyi = fyi.as_slice();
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
            fyi: fyi.to_vec(),
            decision: reach,
            detail: None,
            card: None,
            card_text: None,
            card_answer: None,
            turn: false,
            revision: 1,
            edited: false,
        })?;
        // Before anything below reads whom the post goes to.
        if let Some(quoted) = quoted {
            self.quote_post(&post, quoted)?;
        }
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
        // A question inside a thread subscribes its addressee, as a tag
        // does (`insert_post`); one with no budget is stored and starts
        // nothing.
        if let Some(root) = topic
            && post.kind == PostKind::Question
        {
            self.check_known(&post.addressee)?;
            self.subscribe(root, &post.addressee)?;
        }
        if !tags.is_empty() {
            if post.topic.is_none() && !self.is_root(&post)? {
                return Err(StoreError::Board(
                    "more than one --to, or --to on a reply, is valid only on a topic root \
                     or a reply"
                        .into(),
                ));
            }
            for name in tags {
                self.check_tag(&post, name)?;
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
        if work.is_none() {
            self.record_direct(&post)?;
        }
        if !fyi.is_empty() && post.topic.is_none() && !self.is_root(&post)? {
            return Err(StoreError::Board(
                "--fyi is valid only on a topic root or a reply".into(),
            ));
        }
        // The names this write brought in are among the post's recipients
        // (D-891-1, 2).
        self.record_recipients(&post)?;
        // An answer to the root settles that question, not another one.
        if post.kind == PostKind::Answer
            && let Some(root) = topic
            && self
                .topic(root)?
                .settled_by
                .is_some_and(|by| by.id == post.id)
        {
            self.keep_open_for_questions(&self.post(root)?, post.id)?;
        }
        self.fire_on_post(&post)?;
        self.outside_handoff(&post)?;
        self.machine_ask_handoff(&post)?;
        if post.sender == OWNER
            && matches!(
                post.kind,
                PostKind::Post | PostKind::Question | PostKind::Answer
            )
        {
            self.owner_heard(post.at.0)?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(post)
    }

    /// A post to `lane` is a note on a ticket, for the job doing its work
    /// now (`docs/design/harness.md` section 2): only a role or the owner
    /// writes one, never with a lane's token, outside any topic and with no
    /// tag.
    fn check_lane_note(&self, new: &NewPost, tags: &[String]) -> Result<(), StoreError> {
        if new.addressee.as_deref() != Some(super::super::LANE) {
            return Ok(());
        }
        let refuse = |why: &str| Err(StoreError::Board(format!("a post to lane {why}")));
        if new.kind != PostKind::Post {
            return refuse("is a plain post: --kind post");
        }
        if new.ticket.is_none() {
            return refuse("names the ticket whose job it is for: --ticket");
        }
        if new.reply_to.is_some() || !tags.is_empty() {
            return refuse("replies to nothing and tags no one");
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

    /// Whether an answer replying to post `id` answers a question, as
    /// [`Self::answer_rules`] reads it: a question in a topic, or a post in a
    /// topic whose root is a question. False for any other post, and for one
    /// in no topic. Its rules on who may answer are not checked here.
    pub fn answers_question(&self, id: i64) -> Result<bool, StoreError> {
        let target = self.post(id)?;
        let root = match self.topic_root(id) {
            Err(StoreError::NotInTopic(_)) => return Ok(false),
            root => root?,
        };
        Ok(
            (target.kind == PostKind::Question && target.topic.is_some())
                || root.kind == PostKind::Question,
        )
    }

    /// Whether post `id` is in a topic, or is one: a reply to it is a reply
    /// in a thread. False for a post in no topic (t-3268).
    pub fn in_a_topic(&self, id: i64) -> Result<bool, StoreError> {
        match self.topic_root(id) {
            Err(StoreError::NotInTopic(_)) => Ok(false),
            root => root.map(|_| true),
        }
    }

    /// The thread of post `id`, in which `new` asks the owner a question,
    /// reopened when it was settled. `seen` holds as on any reply, and the
    /// question may name a ticket where the root names none.
    fn question_thread(
        &self,
        new: &NewPost,
        id: i64,
        seen: Option<i64>,
    ) -> Result<i64, StoreError> {
        if new.sender == super::super::commitments::YARDD {
            return Err(StoreError::Board(
                "a question yardd asks is a root of its own".into(),
            ));
        }
        let root = self.topic_root(id)?;
        if let (Some(ticket), Some(of_root)) = (new.ticket, root.ticket)
            && ticket != of_root
        {
            return Err(StoreError::Board(format!(
                "question names ticket {ticket}, but the thread's root names {of_root}: \
                 drop --ticket or match the root's ticket"
            )));
        }
        // Before the reopening event: a refusal rolls it back, and its id
        // must not be offered as the retry's `--seen`.
        self.check_seen(&new.sender, Some(root.id), seen)?;
        self.reopen_for_question(&root, &new.sender)?;
        Ok(root.id)
    }

    /// The addressee and topic of an answer replying to post `id`, or why
    /// it is refused. An answer naming a question inside a topic answers
    /// that question: its addressee or the owner answers it, once. Any
    /// other answer answers the root's question, once, which settles the
    /// thread: its addressee, its writer, the owner or `yardd` gives it.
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
        self.given_seen(root.id, seen)?;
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
            if self.topic(root.id)?.question_state(&question) != QuestionState::Open {
                return Err(StoreError::QuestionSettled(question.id));
            }
            if new.sender != question.addressee && new.sender != OWNER {
                return Err(StoreError::Board(format!(
                    "{} may not answer question {}: its addressee or the owner answers it",
                    new.sender, question.id
                )));
            }
        } else {
            // A question for `all`, written before a question went to the
            // owner only (t-695), is answered by its author alone.
            if root.addressee == "all" && new.sender != root.sender {
                return Err(StoreError::NotAParty {
                    name: new.sender.clone(),
                    topic: root.id,
                });
            }
            let may = [
                root.addressee.as_str(),
                root.sender.as_str(),
                OWNER,
                super::super::commitments::YARDD,
            ]
            .contains(&new.sender.as_str());
            if !may {
                return Err(StoreError::Board(format!(
                    "{} may not answer question {}: its addressee, its writer or the owner \
                     answers it",
                    new.sender, root.id
                )));
            }
            let replies = self.topic_replies(root.id)?;
            if replies.iter().any(|post| {
                post.kind == PostKind::Answer && answered_by(post, &root, &replies) == root.id
            }) {
                return Err(StoreError::Board(format!(
                    "question {} is answered already",
                    root.id
                )));
            }
            // Its own state, never whether its thread is open: another
            // question can hold the thread of an ended root open.
            if self.topic(root.id)?.question_state(&root) != QuestionState::Open {
                return Err(StoreError::Settled(root.id));
            }
        }
        // An answer is sent to its question's writer; one to its own
        // question goes to the thread.
        let derived = match new.sender == question.sender {
            true => "all".to_string(),
            false => question.sender.clone(),
        };
        if let Some(given) = new.addressee.as_deref()
            && given != derived
        {
            return Err(StoreError::WrongAddressee {
                given: given.to_string(),
                derived,
                topic: root.id,
            });
        }
        Ok((derived, root.id))
    }

    /// The role that reads the owner's reply in a thread `yardd` started:
    /// the role that handed the card on when one did (console-api.md
    /// Amendment 15); else, for the app's report, the role it was posted
    /// to; else the taker of the open park of the thread's
    /// ticket when that is a role; else `[console] yardd_replies_to`, else
    /// `unknown_filer`.
    pub(in crate::store) fn yardd_reader(&self, root: &Post) -> Result<String, StoreError> {
        if let Some(role) = self.handed_by(root.id)? {
            return Ok(role);
        }
        if self.is_app_report(root.id)? {
            return Ok(root.addressee.clone());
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

    /// A tag of `name` on `post`: only a role or the owner tags, `name`
    /// must be a configured role or the owner, and a role's tag of a role
    /// that starts activations with no daily budget is refused
    /// (console-api.md, The board). The tag subscribes `name`
    /// (`insert_post`).
    fn check_tag(&self, post: &Post, name: &str) -> Result<(), StoreError> {
        let by = post.sender.as_str();
        if by != OWNER && !self.routing.roles.iter().any(|role| role == by) {
            return Err(StoreError::Board(format!(
                "{by} may not tag {name}: only a role or the owner may name it in --to or --ask"
            )));
        }
        self.check_known(name)?;
        if by != OWNER && self.routing.unbudgeted.iter().any(|role| role == name) {
            return Err(StoreError::Board(format!(
                "{by} may not tag {name} with --to or --ask: role {name} starts activations and has no \
                 max_tokens_per_day; set max_tokens_per_day in [roles.{name}]"
            )));
        }
        Ok(())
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
}

/// `body` from its first line that is not blank; the whole of it when every
/// line is blank.
pub(super) fn without_leading_blank_lines(body: &str) -> &str {
    let mut rest = body;
    while let Some((line, after)) = rest.split_once('\n') {
        if !line.trim().is_empty() {
            break;
        }
        rest = after;
    }
    match rest.trim().is_empty() {
        true => body,
        false => rest,
    }
}
