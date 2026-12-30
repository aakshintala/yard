//! Waking a role (`docs/design/roles.md`, sections 3 and 5): which post,
//! event, new ticket or fired commitment queues an activation, on which
//! subject, and the record and ticket a subject stands for.
//!
//! Holds: what the store needs of a role (`Activating`), the `wake_on`
//! forms, and the queuing of an activation in the store call that writes
//! its subject event.
//!
//! Edit it for: what wakes a role, a new `wake_on` form, or what a subject's
//! record and ticket are.

use crate::store::SweepItem;
use rusqlite::{OptionalExtension, params};

use crate::store::commitments::{Trigger, YARDD};
use crate::store::lessons::{Subject, SubjectKind, Wake};
use crate::store::posts::OWNER;
use crate::store::{EventRow, Post, PostKind, Store, StoreError, Ticket, text};
use crate::types::TicketId;

/// What the store needs of a role with `activations` on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Activating {
    /// The role's `wake_on` triggers, as written.
    pub wake_on: Vec<String>,
    pub max_parallel: u32,
    pub max_tokens_per_day: Option<u64>,
    /// The self-improvement run's period in hours; 0 for none (section 4).
    pub improve_every_hours: u64,
    /// `lessons_always_max_bytes`: a lesson change applied at a stand-up's
    /// close is held to it as `yard lesson add` is (section 4).
    pub always_max_bytes: usize,
}

/// A `wake_on` trigger (section 3): a commitment trigger form, or one with
/// `*` for the ticket, or `ticket:*:new`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WakeOn {
    /// `ticket:*:new`.
    NewTicket,
    /// `ticket:*:<closed|merged|parked[:reason]>`: the same event on any
    /// ticket.
    AnyTicket(Trigger),
    /// A commitment trigger form other than `at:` and `topic:`.
    Trigger(Trigger),
}

/// The forms a `wake_on` entry may take, as its refusal lists them.
pub const WAKE_ON_FORMS: &str = "ticket:*:new, ticket:<id|*>:closed, ticket:<id|*>:merged, \
     ticket:<id|*>:parked, ticket:<id|*>:parked:<reason>, post:<kind>, post:<kind>:<ticket>";

impl WakeOn {
    pub(crate) fn parse(written: &str) -> Result<WakeOn, String> {
        let bad = || format!("wake_on \"{written}\" is not one of: {WAKE_ON_FORMS}");
        if written == "ticket:*:new" {
            return Ok(WakeOn::NewTicket);
        }
        if let Some(rest) = written.strip_prefix("ticket:*:") {
            // Any ticket: parse it as ticket 1 and match on the event alone.
            return Trigger::parse(&format!("ticket:1:{rest}"))
                .map(WakeOn::AnyTicket)
                .map_err(|_| bad());
        }
        match Trigger::parse(written) {
            Ok(
                Trigger::At(_)
                | Trigger::TopicClosed(_)
                | Trigger::MainGreen { .. }
                | Trigger::RunEnded { .. }
                | Trigger::Released { .. },
            )
            | Err(_) => Err(bad()),
            Ok(trigger) => Ok(WakeOn::Trigger(trigger)),
        }
    }

    pub(in crate::store) fn matches(
        &self,
        role: &str,
        event: Option<&EventRow>,
        post: Option<&Post>,
    ) -> bool {
        match (self, event, post) {
            (WakeOn::AnyTicket(trigger), Some(event), _) => {
                let event = EventRow {
                    ticket: TicketId(1),
                    ..event.clone()
                };
                trigger.matches(&event)
            }
            (WakeOn::Trigger(trigger), Some(event), _) => trigger.matches(event),
            (WakeOn::Trigger(trigger), _, Some(post)) => trigger.matches_post(role, post),
            _ => false,
        }
    }
}

impl Store {
    /// Whether this start was caused by the owner's own post, either in
    /// the current wake or while the preceding activation was running.
    pub(in crate::store) fn owner_post_uncapped(
        &self,
        post: Option<&Post>,
        previous: Option<i64>,
    ) -> Result<bool, StoreError> {
        if self.owner_wake.get()
            || post
                .map(|p| self.owners_own(p))
                .transpose()?
                .unwrap_or(false)
        {
            return Ok(true);
        }
        match previous {
            Some(id) => Ok(self.conn.query_row(
                "SELECT owner_again FROM activations WHERE id = ?1",
                [id],
                |row| row.get(0),
            )?),
            None => Ok(false),
        }
    }

    pub(in crate::store) fn activating(&self, role: &str) -> Option<&Activating> {
        self.routing.activating.get(role)
    }

    /// Queue an activation of `role` on `subject` unless one of the role's is
    /// queued or running on it: that one is marked `again` instead, so a new
    /// event that came while it ran is not lost (section 5). Returns the new
    /// row's id. A `post` and a `topic` subject with one id are one subject:
    /// a topic's root is both. One queued only for kept helpers now has
    /// another reason to start. For the caller's transaction.
    pub(in crate::store) fn queue_activation(
        &self,
        role: &str,
        subject: Subject,
        ticket: Option<TicketId>,
        uncapped: bool,
        started_by: &str,
    ) -> Result<Option<i64>, StoreError> {
        self.queue(role, subject, ticket, uncapped, started_by, false)
    }

    /// [`Store::queue_activation`] for the end of a kept helper: a new row
    /// is marked `for_kept`, and one already queued keeps the mark it has.
    pub(in crate::store) fn queue_for_kept(
        &self,
        role: &str,
        subject: Subject,
        ticket: Option<TicketId>,
    ) -> Result<(), StoreError> {
        if let Some(id) = self.queue(role, subject, ticket, false, YARDD, true)? {
            self.conn
                .execute("UPDATE activations SET for_kept = 1 WHERE id = ?1", [id])?;
        }
        Ok(())
    }

    fn queue(
        &self,
        role: &str,
        subject: Subject,
        ticket: Option<TicketId>,
        uncapped: bool,
        started_by: &str,
        kept: bool,
    ) -> Result<Option<i64>, StoreError> {
        let (kind, id) = (text(&subject.kind)?, subject.written_id());
        // A stop with a run of its own does not wait for the sweep too.
        if subject.kind == SubjectKind::Park {
            self.conn.execute(
                "DELETE FROM stop_waits WHERE stop = ?1 AND role = ?2",
                params![subject.id, role],
            )?;
        }
        let live: Option<(i64, String)> = self
            .conn
            .query_row(
                "SELECT id, state FROM activations
                 WHERE role = ?1 AND subject_id IS ?3
                   AND (subject_kind = ?2
                        OR (subject_kind IN ('post', 'topic') AND ?2 IN ('post', 'topic')))
                   AND state IN ('queued', 'running')
                   -- A stand-up turn takes no other start: the owner's post
                   -- beside it is an ordinary run (D-1511-1).
                   AND (standup IS NULL OR subject_kind != 'topic')
                 ORDER BY id LIMIT 1",
                params![role, kind, id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((live, state)) = live {
            if self.owner_wake.get() {
                self.mark_owner_caused(live)?;
            }
            if state == "running" {
                self.conn.execute(
                    "UPDATE activations SET again = 1,
                         post_after_settled = CASE
                             WHEN ?2 AND declared = 'settled' AND subject_kind IN ('post', 'topic')
                             THEN 1 ELSE post_after_settled END,
                         post_after_settled_owner = CASE
                             WHEN ?2 AND ?3 AND declared = 'settled' AND subject_kind IN ('post', 'topic')
                             THEN 1 ELSE post_after_settled_owner END
                     WHERE id = ?1",
                    params![live, self.post_wake.get(), self.owner_wake.get()],
                )?;
            }
            if !kept {
                self.conn.execute(
                    "UPDATE activations SET for_kept = 0 WHERE id = ?1 AND for_kept = 1",
                    [live],
                )?;
            }
            if uncapped {
                self.conn.execute(
                    "UPDATE activations SET uncapped = 1 WHERE id = ?1 AND state = 'queued'",
                    [live],
                )?;
            }
            return Ok(None);
        }
        let id = self.insert_activation(role, subject, ticket, uncapped, started_by, None, None)?;
        if self.owner_wake.get() {
            self.mark_owner_caused(id)?;
        }
        Ok(Some(id))
    }

    /// Queue a new activation; `standup` is the stand-up it is a run of.
    #[allow(clippy::too_many_arguments)] // the row's columns, each named at the call
    pub(in crate::store) fn insert_activation(
        &self,
        role: &str,
        subject: Subject,
        ticket: Option<TicketId>,
        uncapped: bool,
        started_by: &str,
        retry_of: Option<i64>,
        standup: Option<i64>,
    ) -> Result<i64, StoreError> {
        let id: i64 = self.conn.query_row(
            "INSERT INTO activations
                 (role, subject_kind, subject_id, ticket, state, queued_at, uncapped, started_by, retry_of,
                  standup)
             VALUES (?1, ?2, ?3, ?4, 'queued', ?5, ?6, ?7, ?8, ?9) RETURNING id",
            params![
                role,
                text(&subject.kind)?,
                subject.written_id(),
                ticket.map(|ticket| ticket.0),
                self.now().0,
                uncapped,
                started_by,
                retry_of,
                standup
            ],
            |row| row.get(0),
        )?;
        self.place_activation(id, role, subject)?;
        // Its session, by the table of section 10, in the same transaction.
        self.assign_session(id, role, subject, ticket, standup.is_some())?;
        Ok(id)
    }

    /// Queue the activations `post` starts (section 3): a `post` subject
    /// for a `post` from `owner`, or an `alert` or `decision` outside a
    /// topic, addressed to the role, and for an `answer` or `decision` from
    /// `owner` to the role in a topic too; a `topic` subject for each role
    /// subscribed to its topic but its writer (a role's post, only for those
    /// it concerns: [`Store::post_concerns`]), unless a live session is
    /// attached to it; the park subject for a post in a parked ticket's
    /// park topic (D-169-1, 4); and a `due` subject for a `wake_on` match.
    /// For the caller's transaction.
    pub(in crate::store) fn activate_on_post(&self, post: &Post) -> Result<(), StoreError> {
        self.caused_by(post, || self.activate_on_post_caused(post))
    }

    fn activate_on_post_caused(&self, post: &Post) -> Result<(), StoreError> {
        if self.routing.activating.is_empty()
            || matches!(post.kind, PostKind::Event | PostKind::Due | PostKind::Park)
                && post.topic.is_none()
        {
            return Ok(());
        }
        // A sustained build blockage is informational: it must not start or
        // queue a role session, including from its later clearing reply.
        if post.sender == YARDD {
            let root = match post.topic {
                Some(id) => self.post(id)?,
                None => post.clone(),
            };
            if root.body.contains("Wait build-blockage:") {
                return Ok(());
            }
        }
        if let Some(root) = post.topic
            && self.standup_of_topic(root)?.is_some()
        {
            return self.activate_in_standup(root, post);
        }
        // Before any return below: what else keeps the post from starting a
        // role (no daily budget, an attached session, a park) does not keep
        // it off the role's list.
        self.record_unconcerned(post)?;
        if post.sender == YARDD
            && let Some(root) = post.topic
            && self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM alert_delivery WHERE post = ?1)",
                [root],
                |row| row.get::<_, bool>(0),
            )?
        {
            return Ok(());
        }
        if post.sender == YARDD
            && post.kind == PostKind::Alert
            && self.activating(&post.addressee).is_some()
            && post.topic.is_none()
        {
            self.track_alert_delivery(post.id, &post.addressee)?;
            return Ok(());
        }
        let subject = |kind| Subject::of(kind, Some(post.id));
        // A role with no daily budget is started only by the owner's post.
        let startable = |role: &str| {
            self.activating(role).is_some()
                && (post.sender == OWNER
                    || !self.routing.unbudgeted.iter().any(|name| name == role))
        };
        let addressed = startable(&post.addressee) && post.sender != post.addressee;
        // A post addressed to a role that starts it as a `post` subject is
        // one activation of it: its `wake_on` match adds none.
        let owner_note = post.kind == PostKind::Post && post.sender == OWNER;
        // The owner's answer or decision to a role starts it in a topic too:
        // an answer is in the question's topic, which it settles, so the
        // topic would start nothing for it (t-1153).
        let owner_reply =
            post.sender == OWNER && matches!(post.kind, PostKind::Answer | PostKind::Decision);
        let starts_addressee = addressed
            && (owner_reply
                || post.topic.is_none()
                    && (owner_note || matches!(post.kind, PostKind::Alert | PostKind::Decision)));
        // While a live session is attached to the thread, no post-triggered
        // activation starts for it, including a wake_on match.
        let attached = match post.topic {
            Some(root) => self.attached_live(root)?.is_some(),
            None => false,
        };
        self.wake_on_post(post, starts_addressee.then_some(post.addressee.as_str()))?;
        // The role an owner's note started as a `post` subject: its topic
        // starts nothing more for it, but still starts each role the note
        // tags, who owe a reply too.
        let mut started: Option<&str> = None;
        if post.topic.is_some() && starts_addressee && !attached {
            self.queue_activation(
                &post.addressee,
                subject(SubjectKind::Post),
                post.ticket,
                true,
                YARDD,
            )?;
            started = Some(&post.addressee);
        }
        if post.topic.is_none() {
            // A press of a button, and `yardd`'s item for a reaction, are
            // `post`s that start no thread.
            let root = post.kind.opens_topic() && self.is_root(post)?;
            if starts_addressee {
                if self.wait_role_post(post, &post.addressee)? {
                    return Ok(());
                }
                self.queue_activation(
                    &post.addressee,
                    subject(SubjectKind::Post),
                    post.ticket,
                    owner_note,
                    YARDD,
                )?;
                if !(owner_note && root) {
                    return Ok(());
                }
                started = Some(&post.addressee);
            } else if !root {
                return Ok(());
            }
        }
        let topic = self.topic(post.id)?;
        if post.kind == PostKind::Event {
            return Ok(());
        }
        // A settled thread still wakes its subscribers for a later post: a
        // reply that tags or follows a role is a new ask of it, busy or
        // idle (a busy role's running activation is marked to go again).
        // A settled park starts nothing (t-1153).
        if !topic.open && topic.root.kind == PostKind::Park {
            return Ok(());
        }
        // While a live session is attached, nothing starts for the topic,
        // a park's included (section 8).
        if self.attached_live(topic.root.id)?.is_some() {
            return Ok(());
        }
        if topic.root.kind == PostKind::Park {
            return self.activate_in_park(&topic.root, post);
        }
        let all = topic.root.id == post.id && post.addressee == "all";
        let extra =
            (self.routing.starting.iter()).filter(|role| all && !topic.subscribers.contains(role));
        for role in topic.subscribers.iter().chain(extra) {
            if *role != post.sender && started != Some(role.as_str()) && startable(role) {
                if post.fyi.contains(role) || !self.post_concerns(post, topic.root.id, role)? {
                    self.record_fyi_unstarted(post.id, role)?;
                    continue;
                }
                if self.wait_role_post(post, role)? {
                    continue;
                }
                self.queue_activation(
                    role,
                    Subject::of(SubjectKind::Topic, Some(topic.root.id)),
                    topic.root.ticket,
                    self.owner_post_uncapped(Some(post), None)?,
                    YARDD,
                )?;
            }
        }
        Ok(())
    }

    /// A stand-up's topic starts only what the stand-up starts (section 4):
    /// its roles once each, then the chair, and an objection's one exchange.
    /// The owner's post there also starts, as an ordinary run, the roles it
    /// tags and the role whose post it replies to, else the chair, before
    /// and after the close (D-1511-1). One with no activations reads it in
    /// its session's inbox.
    fn activate_in_standup(&self, root: i64, post: &Post) -> Result<(), StoreError> {
        if post.sender != OWNER
            || post.kind != PostKind::Post
            || self.attached_live(root)?.is_some()
        {
            return Ok(());
        }
        let replied = match post.reply_to {
            Some(id) => Some(self.post(id)?.sender),
            None => None,
        };
        let mut named: Vec<&str> = Vec::new();
        for name in post.tags.iter().chain(&replied) {
            if self.is_role(name) && !named.contains(&name.as_str()) {
                named.push(name);
            }
        }
        if named.is_empty() {
            named.push(self.standup_chair());
        }
        for role in named {
            // A role the post's `--fyi` names is not started, and no brief
            // lists the post: a stand-up's posts never are (D-1464-1).
            if self.activating(role).is_some() && !post.fyi.iter().any(|name| name == role) {
                let subject = Subject::of(SubjectKind::Topic, Some(root));
                self.queue_activation(role, subject, None, false, YARDD)?;
            }
        }
        Ok(())
    }

    /// A post in a park topic: an event on the park subject while the
    /// ticket is parked, for the taker, from anyone but the taker and
    /// `yardd`, a role's only when it concerns the taker. The topic itself starts nothing.
    fn activate_in_park(&self, root: &Post, post: &Post) -> Result<(), StoreError> {
        let taker = &root.addressee;
        let Some(ticket) = root.ticket else {
            return Ok(());
        };
        if post.id == root.id
            || post.sender == *taker
            || post.sender == YARDD
            || self.activating(taker).is_none()
        {
            return Ok(());
        }
        let parked: Option<i64> = self.conn.query_row(
            "SELECT MAX(seq) FROM events
             WHERE ticket_id = ?1 AND name IN ('parked', 'spend.stopped')",
            [ticket.0],
            |row| row.get(0),
        )?;
        if let Some(seq) = parked
            && self.parked(ticket)?
        {
            if post.fyi.contains(taker) || !self.post_concerns(post, root.id, taker)? {
                return self.record_fyi_unstarted(post.id, taker);
            }
            if self.wait_role_post(post, taker)? {
                return Ok(());
            }
            self.queue_activation(
                taker,
                Subject::of(SubjectKind::Park, Some(seq)),
                Some(ticket),
                false,
                YARDD,
            )?;
        }
        Ok(())
    }

    /// Queue a `due` subject on `post` for each role whose `wake_on` it
    /// matches, but its writer and `started`.
    pub(in crate::store) fn wake_on_post(
        &self,
        post: &Post,
        started: Option<&str>,
    ) -> Result<(), StoreError> {
        if let Some(root) = post.topic
            && self.attached_live(root)?.is_some()
        {
            return Ok(());
        }
        for (role, activating) in &self.routing.activating {
            if post.sender == *role || started == Some(role.as_str()) {
                continue;
            }
            let woken = activating.wake_on.iter().any(|written| {
                WakeOn::parse(written).is_ok_and(|wake| wake.matches(role, None, Some(post)))
            });
            if woken {
                let root = post.topic.unwrap_or(post.id);
                if !post.fyi.contains(role)
                    && self.post_concerns(post, root, role)?
                    && self.wait_role_post(post, role)?
                {
                    continue;
                }
                let subject = Subject {
                    kind: SubjectKind::Due,
                    id: Some(post.id),
                    wake: Some(Wake::Post),
                };
                self.queue_activation(role, subject, post.ticket, false, YARDD)?;
            }
        }
        Ok(())
    }

    /// Queue the activations `event` starts: a `park` subject for the
    /// park's taker on `parked` or `spend.stopped`, unless it waits for the
    /// taker's shared sweep ([`Store::take_stop`]), and a `due` subject for a `wake_on`
    /// match. For the caller's transaction.
    pub(in crate::store) fn activate_on_event(&self, event: &EventRow) -> Result<(), StoreError> {
        if self.routing.activating.is_empty() {
            return Ok(());
        }
        // A role's own stop starts no run of it (parks.md section 2).
        let stopper = event.payload["stopped_by"]
            .as_str()
            .filter(|_| crate::store::parks::is_stop_event(&event.name));
        if crate::store::parks::is_stop_event(&event.name)
            && let Some(taker) = event.payload["for"].as_str()
            && stopper != Some(taker)
            && self.activating(taker).is_some()
        {
            self.take_stop(taker, event.ticket, event.seq)?;
        }
        if event.name == "ticket.priority" && event.payload["level"] == "urgent" {
            self.start_waiting_stop(event.ticket)?;
        }
        // A park moved to a role: its notice is no thread's post, so the
        // move wakes the new taker, on the stop it now holds.
        if event.name == crate::store::parks::PARK_MOVED
            && let Some(taker) = event.payload["to"].as_str()
            && self.activating(taker).is_some()
        {
            let stop: Option<i64> = self.conn.query_row(
                "SELECT MAX(seq) FROM events
                 WHERE ticket_id = ?1 AND name IN ('parked', 'spend.stopped')",
                [event.ticket.0],
                |row| row.get(0),
            )?;
            if let Some(seq) = stop {
                self.take_stop(taker, event.ticket, seq)?;
            }
        }
        for (role, activating) in &self.routing.activating {
            let woken = stopper != Some(role.as_str())
                && activating.wake_on.iter().any(|written| {
                    WakeOn::parse(written).is_ok_and(|wake| wake.matches(role, Some(event), None))
                });
            if woken {
                let subject = Subject {
                    kind: SubjectKind::Due,
                    id: Some(event.seq),
                    wake: Some(Wake::Event),
                };
                self.queue_activation(role, subject, Some(event.ticket), false, YARDD)?;
            }
        }
        Ok(())
    }

    /// Queue a `due` subject for each role whose `wake_on` holds
    /// `ticket:*:new`. For the caller's transaction.
    pub(in crate::store) fn activate_on_new_ticket(
        &self,
        ticket: &Ticket,
    ) -> Result<(), StoreError> {
        for (role, activating) in &self.routing.activating {
            if activating
                .wake_on
                .iter()
                .any(|written| written == "ticket:*:new")
            {
                let subject = Subject {
                    kind: SubjectKind::Due,
                    id: Some(ticket.id.0),
                    wake: Some(Wake::Ticket),
                };
                self.queue_activation(role, subject, Some(ticket.id), false, YARDD)?;
            }
        }
        Ok(())
    }

    /// Queue the `due` activation a fired commitment starts. For the
    /// caller's transaction.
    pub(in crate::store) fn activate_on_fire(
        &self,
        role: &str,
        subject: Subject,
        ticket: Option<TicketId>,
    ) -> Result<(), StoreError> {
        if self.activating(role).is_some() {
            self.queue_activation(role, subject, ticket, false, YARDD)?;
        }
        Ok(())
    }

    /// The park topic of the park `event` belongs to: the first `park` post
    /// on its ticket at or after the run of stops with its reason began,
    /// when that post opened a thread. A park writes its notice in no thread
    /// (console-api.md, "A stop's notice"), so only a park of old has one.
    /// The same reason again keeps the topic it opened (parks.md), so the
    /// topic may be older than `event`.
    pub(crate) fn park_topic(&self, event: &EventRow) -> Result<Option<i64>, StoreError> {
        let since = match crate::store::parks::stop_reason(&event.name, &event.payload) {
            Some(reason) => {
                let events = self.events_named(event.ticket, &crate::store::parks::STOP_RECORDS)?;
                crate::store::parks::run_since(&events, event, &reason)
            }
            None => event.at,
        };
        let first: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM posts WHERE kind = 'park' AND ticket = ?1 AND at >= ?2
                 ORDER BY id LIMIT 1",
                params![event.ticket.0, since.0],
                |row| row.get(0),
            )
            .optional()?;
        Ok(match first {
            Some(id) => self
                .conn
                .query_row(
                    "SELECT root FROM topic_roots WHERE root = ?1",
                    [id],
                    |row| row.get(0),
                )
                .optional()?,
            None => None,
        })
    }

    /// The ticket and text of the record a `wake_on` trigger matched.
    pub(crate) fn woken_by(
        &self,
        subject: Subject,
    ) -> Result<(Option<TicketId>, String), StoreError> {
        let id = subject
            .id
            .ok_or_else(|| StoreError::BadSubject(subject.to_string()))?;
        match subject.wake {
            Some(Wake::Event) => {
                let event: Option<(i64, String, String)> = self
                    .conn
                    .query_row(
                        "SELECT ticket_id, name, payload FROM events WHERE seq = ?1",
                        [id],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()?;
                let (ticket, name, payload) =
                    event.ok_or_else(|| StoreError::BadSubject(subject.to_string()))?;
                Ok((
                    Some(TicketId(ticket)),
                    format!("event E-{id} on t-{ticket}: {name} {payload}"),
                ))
            }
            Some(Wake::Post) => {
                let post = self.post(id)?;
                Ok((post.ticket, post.brief_body().into_owned()))
            }
            Some(Wake::Ticket) => {
                let ticket = self.ticket(TicketId(id))?;
                Ok((
                    Some(ticket.id),
                    format!(
                        "new ticket {}: {}\n{}",
                        ticket.id, ticket.title, ticket.body
                    ),
                ))
            }
            Some(Wake::Fire) => {
                let post = self.post(id)?;
                Ok((post.ticket, post.body))
            }
            Some(Wake::Sweep) => {
                let mut said = Vec::new();
                for item in self.current_sweep_items(id)? {
                    said.push(match item {
                        SweepItem::Reminder(one) => format!("{}\n{}", one.trigger, one.text),
                        SweepItem::Fire(post, _)
                        | SweepItem::Alert(post)
                        | SweepItem::Post(post) => self.post(post)?.body,
                        SweepItem::Stop { seq, ticket, .. } => {
                            let ticket = self.ticket(ticket)?;
                            let stop = self.stop_event(seq)?.ok_or(StoreError::NoParkEvent(seq))?;
                            format!("{}\n{}\n{}", ticket.title, ticket.body, stop.payload)
                        }
                    });
                }
                Ok((None, said.join("\n")))
            }
            // A sweep's batch is about no one ticket.
            Some(Wake::Reminders) => Ok((
                None,
                self.current_reminders(id)?
                    .iter()
                    .map(|one| format!("{}\n{}", one.trigger, one.text))
                    .collect::<Vec<_>>()
                    .join("\n"),
            )),
            None => Err(StoreError::BadSubject(subject.to_string())),
        }
    }

    /// The ticket of `subject` (section 3's table).
    pub(crate) fn subject_ticket(&self, subject: Subject) -> Result<Option<TicketId>, StoreError> {
        let bad = || StoreError::BadSubject(subject.to_string());
        Ok(match (subject.kind, subject.id) {
            (SubjectKind::Topic, Some(id)) => self.topic(id)?.root.ticket,
            (SubjectKind::Post, Some(id)) => self.post(id)?.ticket,
            (SubjectKind::Park, Some(seq)) => Some(TicketId(
                self.event_ticket(seq)?
                    .ok_or(StoreError::NoParkEvent(seq))?,
            )),
            (SubjectKind::Due, Some(_)) if subject.wake.is_some() => self.woken_by(subject)?.0,
            (SubjectKind::Due, Some(id)) => {
                let commitment = self.commitment(id)?;
                self.commitment_ticket(&commitment)?
            }
            (SubjectKind::Alerts, Some(_)) | (SubjectKind::Improve, None) => None,
            // A status note is about a repo, not a ticket (t-1181).
            (SubjectKind::Status, Some(id)) => {
                self.status_note(id)?;
                None
            }
            (SubjectKind::StatusPrep, Some(id)) => {
                self.status_prep(id)?;
                None
            }
            _ => return Err(bad()),
        })
    }
}
