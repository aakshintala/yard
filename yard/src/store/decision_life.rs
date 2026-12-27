//! The life of an owner answer recorded in session (identities.md, section
//! 4a): what was asked, what it covers, how long it holds, the keep-list
//! item it approves, the roles it is for, and the events that use, end or
//! confirm it. A record's state is read, never stored: it follows from its
//! life, its events, its subject and the clock. It also holds who may act on
//! and read a recorder-only record.

use rusqlite::params;
use serde::Serialize;
use serde_json::json;

use super::{Decision, DecisionKind, NewPost, PostKind, Store, StoreError, YARDD};
use crate::types::{TicketId, Timestamp};

/// The event `yard decision use <id> --did <text>` appends on an owner answer
/// recorded in session that holds (identities.md section 4a): `{by, decision,
/// did}`; one per role per record. A `once` record is `used` when every `--for`
/// role has used it, or with no `--for` at the first. An annotation, also kept
/// in `decision_events`.
pub const DECISION_USED: &str = "decision.used";
/// The event `yard decision end <id> --why <text>` appends on a record that
/// holds or is replaced, or `POST /api/decisions/{id}/end` by the owner (`by`
/// `owner`) on one that holds: `{by, decision, why}`. It stops holding and
/// parks nothing. An annotation, also kept in `decision_events`.
pub const DECISION_ENDED: &str = "decision.ended";
/// The event the owner's confirmation of a pending record appends (`POST
/// /api/decisions/{id}/confirm`): `{by, decision}`, `by` `owner`. It approves
/// its keep-list item from then, and its `--for` roles get their alerts. An
/// annotation, also kept in `decision_events`.
pub const DECISION_CONFIRMED: &str = "decision.confirmed";

/// `[owner] once_days` when the config does not set it.
pub const ONCE_DAYS: u32 = 7;

/// What a record shows for `asked` and `covers` when it was written before
/// records had lives.
pub const BEFORE_LIVES: &str = "(recorded before lives)";

/// The headline of the alert to a role a record is for.
pub const FOR_HEADLINE: &str = "The owner answered: a record is for you";

/// The headline of the one alert listing a role's old records that hold.
pub const OLD_RECORDS_HEADLINE: &str = "Your old owner records now read as once";

/// Whether a record from before lives is still to be marked. Its condition is
/// that of the index `decisions_old_records`: every open of the store asks.
const OLD_RECORDS_PENDING: &str = "SELECT EXISTS (SELECT 1 FROM decisions
     WHERE kind = 'owner_session' AND life IS NULL)";

const DAY_MS: i64 = 86_400_000;

/// How long a record holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Life {
    /// Until it is used, its ticket closes, or `once_days` pass on a topic.
    Once,
    /// Until a time.
    Until,
    /// Until it is ended or replaced: the owner's stated rule.
    Standing,
}

impl Life {
    pub(crate) fn word(self) -> &'static str {
        match self {
            Life::Once => "once",
            Life::Until => "until",
            Life::Standing => "standing",
        }
    }

    fn parse(word: &str) -> Option<Life> {
        match word {
            "once" => Some(Life::Once),
            "until" => Some(Life::Until),
            "standing" => Some(Life::Standing),
            _ => None,
        }
    }
}

/// A keep-list item a record may approve (identities.md, section 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KeepItem {
    Credentials,
    Spend,
    Deletion,
    Permissions,
    MergeOverride,
    UserVisible,
    Persistent,
    OwnerRules,
}

impl KeepItem {
    pub(crate) const ALL: [KeepItem; 8] = [
        KeepItem::Credentials,
        KeepItem::Spend,
        KeepItem::Deletion,
        KeepItem::Permissions,
        KeepItem::MergeOverride,
        KeepItem::UserVisible,
        KeepItem::Persistent,
        KeepItem::OwnerRules,
    ];

    pub(crate) fn word(self) -> &'static str {
        match self {
            KeepItem::Credentials => "credentials",
            KeepItem::Spend => "spend",
            KeepItem::Deletion => "deletion",
            KeepItem::Permissions => "permissions",
            KeepItem::MergeOverride => "merge_override",
            KeepItem::UserVisible => "user_visible",
            KeepItem::Persistent => "persistent",
            KeepItem::OwnerRules => "owner_rules",
        }
    }

    /// One of the eight names; any other is refused.
    pub(crate) fn parse(word: &str) -> Result<KeepItem, String> {
        KeepItem::ALL
            .into_iter()
            .find(|item| item.word() == word)
            .ok_or_else(|| {
                let names: Vec<&str> = KeepItem::ALL.iter().map(|item| item.word()).collect();
                format!(
                    "{word:?} is not a keep-list item: name one of {}",
                    names.join(", ")
                )
            })
    }
}

/// A record's state, as read now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LifeState {
    /// It names a keep-list item, or answers a keep-list question, another
    /// role is to act on it, and the owner has not confirmed it: it approves
    /// nothing.
    Pending,
    Holds,
    /// A `once` record every role it is for has used.
    Used,
    /// Past its time, its ticket closed, or pending too long.
    Expired,
    Ended,
    /// A later answer on its subject holds.
    Replaced,
    Retracted,
}

impl LifeState {
    pub(crate) fn word(self) -> &'static str {
        match self {
            LifeState::Pending => "pending",
            LifeState::Holds => "holds",
            LifeState::Used => "used",
            LifeState::Expired => "expired",
            LifeState::Ended => "ended",
            LifeState::Replaced => "replaced",
            LifeState::Retracted => "retracted",
        }
    }
}

/// What an action is about: the subject a record must be on to approve it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerSubject {
    Ticket(TicketId),
    /// A topic, by its root post.
    Topic(i64),
}

/// The terms a role records with the owner's words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Terms<'a> {
    pub asked: Option<&'a str>,
    pub covers: Option<&'a str>,
    pub life: Life,
    /// The time an `until` record holds to.
    pub until: Option<Timestamp>,
    /// What ends a `standing` record, in the owner's words.
    pub ends_when: Option<&'a str>,
    pub keep_list: Option<KeepItem>,
    /// The roles that act on it; each is alerted.
    pub for_roles: Vec<String>,
    /// A title: the record opens a topic of its own.
    pub title: Option<&'a str>,
}

impl Default for Terms<'_> {
    /// `yard answer --owner-said`: `once`, nothing else.
    fn default() -> Self {
        Terms {
            asked: None,
            covers: None,
            life: Life::Once,
            until: None,
            ends_when: None,
            keep_list: None,
            for_roles: Vec::new(),
            title: None,
        }
    }
}

/// A record's life, its events, and its state now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionRecord {
    #[serde(skip)]
    pub(crate) row: i64,
    /// What the owner was asked; `None` on a record written before lives.
    pub(crate) asked: Option<String>,
    /// What the answer covers; `None` on a record written before lives.
    pub(crate) covers: Option<String>,
    pub(crate) life: Life,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) until: Option<Timestamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) ends_when: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) keep_list: Option<KeepItem>,
    pub(crate) for_roles: Vec<String>,
    pub(crate) needs_confirm: bool,
    /// A keep-list record that only the role that recorded it acts on: it
    /// gives nothing to another role, a job or yardd (D-1452-1).
    pub(crate) recorder_only: bool,
    pub(crate) confirmed: bool,
    /// The roles that used it, in order.
    pub(crate) used_by: Vec<String>,
    pub(crate) ended: bool,
}

impl SessionRecord {
    /// `asked` as a reader sees it.
    pub(crate) fn asked_line(&self) -> &str {
        self.asked.as_deref().unwrap_or(BEFORE_LIVES)
    }

    /// `covers` as a reader sees it.
    pub(crate) fn covers_line(&self) -> &str {
        self.covers.as_deref().unwrap_or(BEFORE_LIVES)
    }

    /// The life as a reader sees it: `once`, `until <time>`, `standing`.
    pub(crate) fn life_line(&self) -> String {
        let mut line = match (self.life, self.until) {
            (Life::Until, Some(at)) => format!("until {}", super::shown_at(at)),
            (life, _) => life.word().to_string(),
        };
        if let Some(ends) = &self.ends_when {
            line.push_str(&format!(" (ends when {ends})"));
        }
        if !self.for_roles.is_empty() {
            line.push_str(&format!(", for {}", self.for_roles.join(", ")));
        }
        if let Some(item) = self.keep_list {
            line.push_str(&format!(", keep-list {}", item.word()));
        }
        line
    }

    fn used_up(&self) -> bool {
        match self.for_roles.is_empty() {
            true => !self.used_by.is_empty(),
            false => self
                .for_roles
                .iter()
                .all(|role| self.used_by.contains(role)),
        }
    }
}

/// Why nobody but `recorder` acts on a recorder-only record: the words of
/// every refusal, and of the line that stands for the record in a read.
pub fn recorder_only_note(recorder: &str) -> String {
    format!("for {recorder} only; another role needs a confirmed record")
}

/// What a caller that may not act on a recorder-only record reads of it, in
/// every form of a read: no words (D-1452-1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Withheld {
    pub(crate) id: String,
    pub(crate) recorded_by: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) ticket: Option<TicketId>,
    /// The root of the topic it answers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) topic: Option<i64>,
    /// [`recorder_only_note`].
    pub(crate) note: String,
}

impl Withheld {
    pub(crate) fn of(decision: &Decision) -> Withheld {
        let recorded_by = decision.recorded_by.clone().unwrap_or_default();
        Withheld {
            id: decision.name(),
            ticket: decision.ticket,
            topic: decision.topic,
            note: recorder_only_note(&recorded_by),
            recorded_by,
        }
    }

    /// `- <id> recorded by <role>, on <ticket or topic>: <note>`.
    pub(crate) fn line(&self) -> String {
        let subject = match (self.ticket, self.topic) {
            (Some(ticket), _) => ticket.to_string(),
            (None, topic) => format!("topic {}", topic.unwrap_or_default()),
        };
        format!(
            "- {} recorded by {}, on {subject}: {}",
            self.id, self.recorded_by, self.note
        )
    }
}

/// What `use`, `end` or `confirm` did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LifeEvent {
    pub(crate) decision: String,
    pub(crate) state: LifeState,
}

impl Store {
    /// `[owner] once_days` from the config.
    pub(crate) fn with_once_days(mut self, days: u32) -> Self {
        self.once_days = i64::from(days);
        self
    }

    /// The life and events of the `owner_session` record `decision`.
    pub(crate) fn session_record(&self, decision: &Decision) -> Result<SessionRecord, StoreError> {
        let row = self.conn.query_row(
            "SELECT id, asked, covers, life, until_at, ends_when, keep_list, for_roles,
                    needs_confirm, recorder_only
             FROM decisions WHERE ticket_id IS ?1 AND topic IS ?2 AND n = ?3",
            params![decision.ticket.map(|t| t.0), decision.topic, decision.n],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, bool>(8)?,
                    row.get::<_, bool>(9)?,
                ))
            },
        )?;
        let (
            id,
            asked,
            covers,
            life,
            until,
            ends_when,
            keep_list,
            for_roles,
            needs_confirm,
            recorder_only,
        ) = row;
        let mut statement = self
            .conn
            .prepare("SELECT name, actor FROM decision_events WHERE decision = ?1 ORDER BY id")?;
        let events: Vec<(String, String)> = statement
            .query_map([id], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        Ok(SessionRecord {
            row: id,
            asked,
            covers,
            // A record written before lives reads as `once`.
            life: life.as_deref().and_then(Life::parse).unwrap_or(Life::Once),
            until: until.map(Timestamp),
            ends_when,
            keep_list: keep_list.and_then(|word| KeepItem::parse(&word).ok()),
            for_roles: serde_json::from_str(&for_roles).unwrap_or_default(),
            needs_confirm,
            recorder_only,
            confirmed: events.iter().any(|(name, _)| name == DECISION_CONFIRMED),
            used_by: events
                .iter()
                .filter(|(name, _)| name == DECISION_USED)
                .map(|(_, actor)| actor.clone())
                .collect(),
            ended: events.iter().any(|(name, _)| name == DECISION_ENDED),
        })
    }

    /// The state of a record that does not hang on other answers: `None`
    /// when it is live, and so holds unless a later answer replaces it.
    fn own_state(
        &self,
        decision: &Decision,
        record: &SessionRecord,
    ) -> Result<Option<LifeState>, StoreError> {
        if decision.retracted_at.is_some() {
            return Ok(Some(LifeState::Retracted));
        }
        if record.ended {
            return Ok(Some(LifeState::Ended));
        }
        let now = self.now();
        // Time counts from when the record was written, not from when the
        // owner said it.
        let past_once_days = now.0 - decision.at.0 > self.once_days * DAY_MS;
        // The life's own end comes first: a record that is pending when its
        // life runs out is expired, not still waiting to be confirmed.
        match record.life {
            Life::Once => {
                if record.used_up() {
                    return Ok(Some(LifeState::Used));
                }
                let expired = match decision.ticket {
                    Some(ticket) => self.ticket(ticket)?.state == super::TicketState::Closed,
                    None => past_once_days,
                };
                if expired {
                    return Ok(Some(LifeState::Expired));
                }
            }
            Life::Until => {
                if record.until.is_some_and(|until| now.0 > until.0) {
                    return Ok(Some(LifeState::Expired));
                }
            }
            Life::Standing => {}
        }
        if record.needs_confirm && !record.confirmed {
            return Ok(Some(match past_once_days {
                true => LifeState::Expired,
                false => LifeState::Pending,
            }));
        }
        Ok(None)
    }

    /// Whether `decision` is an owner answer that can hold: recorded in
    /// session, and not retracted, ended, pending, used or expired.
    pub(crate) fn answer_live(&self, decision: &Decision) -> Result<bool, StoreError> {
        if decision.kind != DecisionKind::OwnerSession {
            return Ok(true);
        }
        let record = self.session_record(decision)?;
        Ok(self.own_state(decision, &record)?.is_none())
    }

    /// Whether the later record `decision` stops the earlier answers on its
    /// subject: while it is live, and a recorder-only one until the owner
    /// retracts it, so no earlier answer comes back when it is used, ended
    /// or expired (D-1452-1).
    pub(super) fn replaces_earlier(&self, decision: &Decision) -> Result<bool, StoreError> {
        let stays = decision.retracted_at.is_none() && self.recorder_only(decision)?;
        Ok(stays || self.answer_live(decision)?)
    }

    /// Whether `decision` is a keep-list record for its recorder alone.
    pub(crate) fn recorder_only(&self, decision: &Decision) -> Result<bool, StoreError> {
        Ok(decision.kind == DecisionKind::OwnerSession
            && self.session_record(decision)?.recorder_only)
    }

    /// Why no ticket moves on `decision`, when it is a recorder-only record:
    /// jobs and yardd are not its recorder (D-1452-1).
    pub(crate) fn not_for_a_ticket(
        &self,
        decision: &Decision,
    ) -> Result<Option<String>, StoreError> {
        if !self.recorder_only(decision)? {
            return Ok(None);
        }
        Ok(Some(format!(
            "{} is {}",
            decision.name(),
            recorder_only_note(decision.recorded_by.as_deref().unwrap_or_default())
        )))
    }

    /// Whether the caller reads the whole of a recorder-only record that
    /// `recorder` wrote: its recorder, the owner and admin do. A store with
    /// no caller is the CLI's own, opened by admin.
    fn reads_whole(&self, recorder: Option<&str>) -> bool {
        match self.caller.as_deref() {
            None | Some(super::OWNER | super::ADMIN) => true,
            caller => caller == recorder,
        }
    }

    /// What the caller reads of `answer` in place of it, when it is a
    /// recorder-only record another role wrote.
    pub(crate) fn withheld(&self, answer: &super::SessionAnswer) -> Option<Withheld> {
        let hidden = answer.record.recorder_only
            && !self.reads_whole(answer.decision.recorded_by.as_deref());
        hidden.then(|| Withheld::of(&answer.decision))
    }

    /// The state of the `owner_session` record `decision` now.
    pub(crate) fn answer_state(&self, decision: &Decision) -> Result<LifeState, StoreError> {
        let record = self.session_record(decision)?;
        self.state_of(decision, &record)
    }

    pub(super) fn state_of(
        &self,
        decision: &Decision,
        record: &SessionRecord,
    ) -> Result<LifeState, StoreError> {
        if let Some(state) = self.own_state(decision, record)? {
            return Ok(state);
        }
        Ok(match self.owner_answer_holds(decision)? {
            true => LifeState::Holds,
            false => LifeState::Replaced,
        })
    }

    /// Whether an owner answer recorded in session on the subject (`ticket`
    /// or `topic`) that replaces earlier ones was said after `at`, or at it when
    /// `inclusive`.
    pub(super) fn live_said_after(
        &self,
        ticket: Option<i64>,
        topic: Option<i64>,
        at: Timestamp,
        inclusive: bool,
    ) -> Result<bool, StoreError> {
        let later = self.select_decisions(
            "WHERE kind = 'owner_session' AND retracted_at IS NULL
               AND (said_at > ?3 OR (?4 AND said_at = ?3))
               AND ((?1 IS NOT NULL AND ticket_id = ?1) OR (?2 IS NOT NULL AND topic = ?2))",
            params![ticket, topic, at.0, inclusive],
        )?;
        for decision in later {
            if self.replaces_earlier(&decision)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether a record approves an action on `subject` that needs the
    /// keep-list `item`: it holds, is confirmed, names `item`, and is on
    /// `subject`. A recorder-only record approves nothing: a consumer is
    /// not its recorder. Every consumer asks here; none reads a record's
    /// words.
    pub(crate) fn approves(
        &self,
        subject: AnswerSubject,
        item: KeepItem,
    ) -> Result<bool, StoreError> {
        let (clause, value) = match subject {
            AnswerSubject::Ticket(ticket) => ("ticket_id = ?1", ticket.0),
            AnswerSubject::Topic(root) => ("topic = ?1", root),
        };
        let found = self.select_decisions(
            &format!(
                "WHERE kind = 'owner_session' AND retracted_at IS NULL AND keep_list = ?2
                   AND {clause}"
            ),
            params![value, item.word()],
        )?;
        for decision in found {
            let record = self.session_record(&decision)?;
            if record.keep_list == Some(item)
                && !record.recorder_only
                && (!record.needs_confirm || record.confirmed)
                && self.state_of(&decision, &record)? == LifeState::Holds
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The `owner_session` record `name`, refused for any other decision.
    fn session_named(&self, name: &str) -> Result<(Decision, SessionRecord), StoreError> {
        let decision = self.decision_named(name)?;
        if decision.kind != DecisionKind::OwnerSession {
            return Err(StoreError::OwnerSaid(format!(
                "{name} is not an owner answer recorded in session"
            )));
        }
        let record = self.session_record(&decision)?;
        Ok((decision, record))
    }

    /// Append a life event: its row, an audit row, and an annotation on the
    /// record's ticket. The record's words are not changed.
    fn life_event(
        &self,
        decision: &Decision,
        record: &SessionRecord,
        event: &str,
        actor: &str,
        payload: serde_json::Value,
    ) -> Result<(), StoreError> {
        let now = self.now();
        let name = decision.name();
        self.conn.execute(
            "INSERT INTO decision_events (decision, name, actor, payload, at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![record.row, event, actor, payload.to_string(), now.0],
        )?;
        self.conn.execute(
            "INSERT INTO audit (actor, action, subject, at) VALUES (?1, ?2, ?3, ?4)",
            params![actor, event, name, now.0],
        )?;
        if let Some(ticket) = decision.ticket {
            let mut payload = payload;
            payload["by"] = json!(actor);
            payload["decision"] = json!(name);
            self.append_event(ticket, event, &payload)?;
        }
        Ok(())
    }

    /// `yard decision use <id> --did <text>`: `role` ran the `once` record
    /// `name`. Refused for another life, for a role it is not for when it
    /// names roles, for any role but the recorder of a recorder-only record,
    /// for a second use by one role, and for a record that does not hold.
    pub(crate) fn use_decision(
        &self,
        name: &str,
        role: &str,
        did: &str,
    ) -> Result<LifeEvent, StoreError> {
        if did.trim().is_empty() {
            return Err(StoreError::OwnerSaid("say what you did, with --did".into()));
        }
        let tx = self.join()?;
        let (decision, record) = self.session_named(name)?;
        if record.recorder_only && decision.recorded_by.as_deref() != Some(role) {
            let recorder = decision.recorded_by.as_deref().unwrap_or_default();
            return Err(StoreError::OwnerSaid(format!(
                "{name} is {}",
                recorder_only_note(recorder)
            )));
        }
        // Then the state: a record that does not hold is refused as what it
        // is, whatever its life.
        let state = self.state_of(&decision, &record)?;
        if state != LifeState::Holds {
            return Err(StoreError::OwnerSaid(format!(
                "{name} is {}: only a record that holds is used",
                state.word()
            )));
        }
        if record.life != Life::Once {
            return Err(StoreError::OwnerSaid(format!(
                "{name} is {}: only a once record is used",
                record.life.word()
            )));
        }
        if !record.for_roles.is_empty() && !record.for_roles.iter().any(|r| r == role) {
            return Err(StoreError::OwnerSaid(format!(
                "{name} is for {}, not {role}",
                record.for_roles.join(", ")
            )));
        }
        if record.used_by.iter().any(|r| r == role) {
            return Err(StoreError::OwnerSaid(format!("{role} already used {name}")));
        }
        self.life_event(
            &decision,
            &record,
            DECISION_USED,
            role,
            json!({ "did": did }),
        )?;
        let state = self.answer_state(&decision)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(LifeEvent {
            decision: name.to_string(),
            state,
        })
    }

    /// `yard decision end <id> --why <text>`: any role ends a record that
    /// holds or is replaced.
    pub(crate) fn end_decision(
        &self,
        name: &str,
        by: &str,
        why: &str,
    ) -> Result<LifeEvent, StoreError> {
        if why.trim().is_empty() {
            return Err(StoreError::BlankWhy);
        }
        let tx = self.join()?;
        let (decision, record) = self.session_named(name)?;
        let state = self.state_of(&decision, &record)?;
        if !matches!(state, LifeState::Holds | LifeState::Replaced) {
            return Err(StoreError::OwnerSaid(format!(
                "{name} is {}: only a record that holds or is replaced is ended",
                state.word()
            )));
        }
        self.life_event(
            &decision,
            &record,
            DECISION_ENDED,
            by,
            json!({ "why": why }),
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(LifeEvent {
            decision: name.to_string(),
            state: LifeState::Ended,
        })
    }

    /// `POST /api/decisions/{id}/confirm`: the owner confirms the pending
    /// record `name`, which then approves what it names, and each role it
    /// is for is alerted. An answer that holds then releases the park it
    /// answered, when the ticket is still on it.
    pub fn confirm_decision(&self, name: &str, by: &str) -> Result<LifeEvent, StoreError> {
        let tx = self.join()?;
        let (decision, record) = self.session_named(name)?;
        let state = self.state_of(&decision, &record)?;
        if state != LifeState::Pending {
            return Err(StoreError::OwnerSaid(format!(
                "{name} is {}: only a pending record is confirmed",
                state.word()
            )));
        }
        self.life_event(&decision, &record, DECISION_CONFIRMED, by, json!({}))?;
        self.alert_for_roles(&decision, &record)?;
        let state = self.answer_state(&decision)?;
        if state == LifeState::Holds {
            self.release_confirmed(&decision, &record)?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(LifeEvent {
            decision: name.to_string(),
            state,
        })
    }

    /// Keep with the pending answer `decision` the `release` events that
    /// free the open park of its ticket's `rows`, for its confirmation.
    pub(super) fn release_on_confirm(
        &self,
        decision: &Decision,
        rows: &[super::EventRow],
        release: &[(String, serde_json::Value)],
    ) -> Result<(), StoreError> {
        let Some(at) = super::open_stop(rows) else {
            return Ok(());
        };
        let kept = json!({ "park": rows[at].seq, "events": release }).to_string();
        self.conn.execute(
            "UPDATE decisions SET on_confirm = ?2 WHERE id = ?1",
            params![self.session_record(decision)?.row, kept],
        )?;
        Ok(())
    }

    /// Append what [`Store::release_on_confirm`] kept with `decision`, and
    /// mark it as having unparked its ticket. Nothing when the ticket has
    /// left that park since: a later park asks something else.
    fn release_confirmed(
        &self,
        decision: &Decision,
        record: &SessionRecord,
    ) -> Result<(), StoreError> {
        let kept: Option<String> = self.conn.query_row(
            "SELECT on_confirm FROM decisions WHERE id = ?1",
            [record.row],
            |row| row.get(0),
        )?;
        let (Some(kept), Some(ticket)) = (kept, decision.ticket) else {
            return Ok(());
        };
        let unread = |error: serde_json::Error| StoreError::OwnerSaid(error.to_string());
        let mut kept: serde_json::Value = serde_json::from_str(&kept).map_err(unread)?;
        let rows = self.events(ticket)?;
        let open = super::open_stop(&rows).map(|at| json!(rows[at].seq));
        if open.as_ref() != Some(&kept["park"]) {
            return Ok(());
        }
        let release: Vec<(String, serde_json::Value)> =
            serde_json::from_value(kept["events"].take()).map_err(unread)?;
        for (name, payload) in release {
            self.append_event(ticket, &name, &payload)?;
        }
        self.conn.execute(
            "UPDATE decisions SET unparked = 1 WHERE id = ?1",
            [record.row],
        )?;
        Ok(())
    }

    /// One alert from `yardd` to each role the record is for.
    pub(super) fn alert_for_roles(
        &self,
        decision: &Decision,
        record: &SessionRecord,
    ) -> Result<(), StoreError> {
        for role in &record.for_roles {
            self.new_post_headed(
                &NewPost {
                    sender: YARDD.to_string(),
                    addressee: Some(role.clone()),
                    kind: PostKind::Alert,
                    ticket: decision.ticket,
                    reply_to: None,
                    body: format!(
                        "{} recorded {} for you. Asked: {}. The owner said: \"{}\". It covers: \
                         {}. Life: {}. Read it before acting; when you have acted on a once \
                         record, run yard decision use {} --did <what you did>.",
                        decision.recorded_by.as_deref().unwrap_or_default(),
                        decision.name(),
                        record.asked_line(),
                        decision.text,
                        record.covers_line(),
                        record.life_line(),
                        decision.name(),
                    ),
                },
                &[],
                FOR_HEADLINE,
            )?;
        }
        Ok(())
    }

    /// Once, after records gained lives: alert each role that recorded an
    /// answer before then with its old records that still hold, then mark
    /// every old record `once`, which is how it reads. A record whose
    /// words state a rule is recorded again with `--life standing`.
    pub(super) fn alert_old_records(&self) -> Result<(), StoreError> {
        let pending: bool = self
            .conn
            .query_row(OLD_RECORDS_PENDING, [], |row| row.get(0))?;
        if !pending {
            return Ok(());
        }
        let tx = self.transaction()?;
        let old = self.select_decisions(
            "WHERE kind = 'owner_session' AND life IS NULL ORDER BY id",
            [],
        )?;
        let mut by_role: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        for decision in old {
            if self.answer_state(&decision)? != LifeState::Holds {
                continue;
            }
            let Some(role) = decision.recorded_by.clone() else {
                continue;
            };
            by_role.entry(role).or_default().push(format!(
                "- {}: \"{}\"",
                decision.name(),
                decision.text
            ));
        }
        for (role, lines) in by_role {
            self.new_post_headed(
                &NewPost {
                    sender: YARDD.to_string(),
                    addressee: Some(role),
                    kind: PostKind::Alert,
                    ticket: None,
                    reply_to: None,
                    body: format!(
                        "Owner answers you recorded before lives now read as once: a ticket's \
                         until it closes, a topic's for {} days from when it was written. These \
                         still hold:\n{}\nWhere the owner's words state a rule, record it again \
                         with yard decision record --owner-said --life standing.",
                        self.once_days,
                        lines.join("\n")
                    ),
                },
                &[],
                OLD_RECORDS_HEADLINE,
            )?;
        }
        self.conn.execute(
            "UPDATE decisions SET life = 'once' WHERE kind = 'owner_session' AND life IS NULL",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::store::OwnerSaid;
    use crate::store::testing::{store, ticket};
    use serde_json::json;

    const DAY: Duration = Duration::from_secs(86_400);

    fn said<'a>(ticket: Option<TicketId>, at: Timestamp) -> OwnerSaid<'a> {
        OwnerSaid {
            ticket,
            topic: None,
            text: "Yes, push it.",
            recorded_by: "surveyor",
            said_at: at,
        }
    }

    fn terms<'a>(life: Life) -> Terms<'a> {
        Terms {
            asked: Some("May I push the workflow change?"),
            covers: Some("the one push"),
            life,
            ..Terms::default()
        }
    }

    fn record(store: &Store, ticket: TicketId, terms: &Terms<'_>) -> Decision {
        store
            .record_owner_said_with(&said(Some(ticket), store.now()), terms)
            .unwrap()
    }

    fn state(store: &Store, decision: &Decision) -> LifeState {
        store.answer_state(decision).unwrap()
    }

    /// The alerts from yardd under `headline`, as (addressee, body).
    fn alerts(store: &Store, headline: &str) -> Vec<(String, String)> {
        store
            .posts_since(Timestamp(0))
            .unwrap()
            .into_iter()
            .filter(|post| post.kind == PostKind::Alert && post.headline() == headline)
            // What passes the template's three lines is in the detail.
            .map(|post| {
                let whole = format!("{}\n{}", post.body, post.detail.unwrap_or_default());
                (post.addressee, whole)
            })
            .collect()
    }

    #[test]
    fn a_keep_list_item_is_one_of_eight_names() {
        for item in KeepItem::ALL {
            assert_eq!(KeepItem::parse(item.word()), Ok(item));
        }
        let refused = KeepItem::parse("sudo").unwrap_err();
        assert!(refused.contains("merge_override"), "{refused}");
    }

    /// A pending record approves nothing; confirmed, it approves the item it
    /// names on its own ticket only. A record naming no item approves none.
    #[test]
    fn a_pending_record_approves_nothing_and_a_confirmed_one_its_item_on_its_ticket() {
        let (store, _clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let other = ticket(&store, "two", &[]).id;
        let plain = record(&store, id, &terms(Life::Once));
        assert_eq!(state(&store, &plain), LifeState::Holds);
        let subject = AnswerSubject::Ticket(id);
        assert!(!store.approves(subject, KeepItem::Permissions).unwrap());

        let named = record(
            &store,
            id,
            &Terms {
                keep_list: Some(KeepItem::Permissions),
                for_roles: vec!["flywheel".into()],
                ..terms(Life::Once)
            },
        );
        assert_eq!(state(&store, &named), LifeState::Pending);
        assert!(!store.approves(subject, KeepItem::Permissions).unwrap());
        // A pending record is neither used nor ended.
        let refused = store.use_decision(&named.name(), "surveyor", "pushed");
        assert!(matches!(refused, Err(StoreError::OwnerSaid(ref r)) if r.contains("pending")));
        let refused = store.end_decision(&named.name(), "surveyor", "done");
        assert!(matches!(refused, Err(StoreError::OwnerSaid(ref r)) if r.contains("pending")));

        store.confirm_decision(&named.name(), "owner").unwrap();
        assert_eq!(state(&store, &named), LifeState::Holds);
        assert!(store.approves(subject, KeepItem::Permissions).unwrap());
        assert!(!store.approves(subject, KeepItem::Spend).unwrap());
        assert!(
            !store
                .approves(AnswerSubject::Ticket(other), KeepItem::Permissions)
                .unwrap()
        );
        // A second confirmation is refused, naming the state.
        let again = store.confirm_decision(&named.name(), "owner");
        assert!(matches!(again, Err(StoreError::OwnerSaid(ref r)) if r.contains("holds")));
    }

    /// An answer to a keep-list question is pending too, and expires
    /// unconfirmed after `once_days` from when it was written.
    #[test]
    fn an_answer_to_a_keep_list_question_is_pending_and_expires_unconfirmed() {
        let (store, clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let body = r#"{"topic": "t", "keep_list": true, "title": "May I?", "context": [], "options": [{"key": "A", "label": "Yes", "recommended": true, "for": [], "against": []}], "recommendation": "A."}"#;
        let asked = store
            .new_post(&NewPost {
                sender: "flywheel".into(),
                addressee: Some("owner".into()),
                kind: PostKind::Question,
                ticket: Some(id),
                reply_to: None,
                body: body.into(),
            })
            .unwrap()
            .id;
        let answer = store
            .record_owner_said(&OwnerSaid {
                topic: Some(asked),
                ..said(None, store.now())
            })
            .unwrap();
        assert_eq!(state(&store, &answer), LifeState::Pending);
        assert!(!store.owner_answer_holds(&answer).unwrap());
        clock.advance(DAY * 8);
        assert_eq!(state(&store, &answer), LifeState::Expired);
        assert!(store.confirm_decision(&answer.name(), "owner").is_err());
    }

    #[test]
    fn a_used_once_record_no_longer_approves() {
        let (store, _clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let named = record(
            &store,
            id,
            &Terms {
                keep_list: Some(KeepItem::Permissions),
                for_roles: vec!["flywheel".into()],
                ..terms(Life::Once)
            },
        );
        store.confirm_decision(&named.name(), "owner").unwrap();
        let used = store
            .use_decision(&named.name(), "flywheel", "pushed the workflow change")
            .unwrap();
        assert_eq!(used.state, LifeState::Used);
        assert!(
            !store
                .approves(AnswerSubject::Ticket(id), KeepItem::Permissions)
                .unwrap()
        );
        // A record that does not hold is used no more, and not ended.
        let again = store.use_decision(&named.name(), "flywheel", "again");
        assert!(matches!(again, Err(StoreError::OwnerSaid(ref r)) if r.contains("used")));
        let end = store.end_decision(&named.name(), "flywheel", "done");
        assert!(matches!(end, Err(StoreError::OwnerSaid(ref r)) if r.contains("used")));
        // Use and end change no row's words.
        let row = store.decision_named(&named.name()).unwrap();
        assert_eq!(row.text, named.text);
    }

    /// With two roles named, the record is used only when the second has run
    /// it; a role not named, and a second use by one role, are refused.
    #[test]
    fn a_record_for_two_roles_is_used_after_the_second() {
        let (store, _clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let both = record(
            &store,
            id,
            &Terms {
                for_roles: vec!["flywheel".into(), "switchyard".into()],
                ..terms(Life::Once)
            },
        );
        let name = both.name();
        let first = store.use_decision(&name, "flywheel", "merged it").unwrap();
        assert_eq!(first.state, LifeState::Holds);
        let not_named = store.use_decision(&name, "surveyor", "x");
        assert!(
            matches!(not_named, Err(StoreError::OwnerSaid(ref r)) if r.contains("not surveyor"))
        );
        let twice = store.use_decision(&name, "flywheel", "again");
        assert!(matches!(twice, Err(StoreError::OwnerSaid(ref r)) if r.contains("already")));
        let second = store
            .use_decision(&name, "switchyard", "deployed it")
            .unwrap();
        assert_eq!(second.state, LifeState::Used);
        let events: Vec<String> = store
            .events(id)
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(
            events.iter().filter(|name| *name == DECISION_USED).count(),
            2
        );
    }

    #[test]
    fn only_a_once_record_is_used() {
        let (store, _clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let rule = record(&store, id, &terms(Life::Standing));
        let refused = store.use_decision(&rule.name(), "surveyor", "x");
        assert!(matches!(refused, Err(StoreError::OwnerSaid(ref r)) if r.contains("standing")));
    }

    /// A topic's `once` record holds `once_days` from when it was written,
    /// not from when the owner said it.
    #[test]
    fn a_topic_record_holds_at_6_days_and_is_expired_at_8() {
        let (store, clock) = store();
        let said_at = store.now();
        clock.advance(DAY * 3);
        let decision = store
            .record_owner_said_with(
                &said(None, said_at),
                &Terms {
                    title: Some("Laptop installs"),
                    ..terms(Life::Once)
                },
            )
            .unwrap();
        assert!(decision.ticket.is_none() && decision.topic.is_some());
        clock.advance(DAY * 6);
        assert_eq!(state(&store, &decision), LifeState::Holds);
        clock.advance(DAY * 2);
        assert_eq!(state(&store, &decision), LifeState::Expired);
    }

    #[test]
    fn a_title_opens_a_topic_and_is_refused_with_a_subject() {
        let (store, _clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let refused = store.record_owner_said_with(
            &said(Some(id), store.now()),
            &Terms {
                title: Some("x"),
                ..terms(Life::Once)
            },
        );
        assert!(matches!(refused, Err(StoreError::OwnerSaid(_))));
        let decision = store
            .record_owner_said_with(
                &said(None, store.now()),
                &Terms {
                    title: Some("Laptop installs"),
                    ..terms(Life::Standing)
                },
            )
            .unwrap();
        let root = store.post(decision.topic.unwrap()).unwrap();
        assert_eq!(root.headline(), "Laptop installs");
        assert_eq!(decision.name(), format!("D-P{}-1", root.id));
    }

    #[test]
    fn a_ticket_record_is_expired_when_its_ticket_closes() {
        let (store, _clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let decision = record(&store, id, &terms(Life::Once));
        assert_eq!(state(&store, &decision), LifeState::Holds);
        store.close_ticket(id).unwrap();
        assert_eq!(state(&store, &decision), LifeState::Expired);
        assert!(store.holding_decisions(id).unwrap().0.is_empty());
    }

    #[test]
    fn an_until_record_holds_to_its_time_and_not_after() {
        let (store, clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let until = Timestamp(store.now().0 + 3_600_000);
        let decision = record(
            &store,
            id,
            &Terms {
                until: Some(until),
                ..terms(Life::Until)
            },
        );
        clock.advance(Duration::from_secs(3_599));
        assert_eq!(state(&store, &decision), LifeState::Holds);
        clock.advance(Duration::from_secs(2));
        assert_eq!(state(&store, &decision), LifeState::Expired);
        // A time already past is refused.
        let past = store.record_owner_said_with(
            &said(Some(id), store.now()),
            &Terms {
                until: Some(until),
                ..terms(Life::Until)
            },
        );
        assert!(matches!(past, Err(StoreError::OwnerSaid(ref r)) if r.contains("past")));
    }

    #[test]
    fn ends_when_goes_with_standing_only() {
        let (store, _clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let refused = store.record_owner_said_with(
            &said(Some(id), store.now()),
            &Terms {
                ends_when: Some("the beta ends"),
                ..terms(Life::Once)
            },
        );
        assert!(matches!(refused, Err(StoreError::OwnerSaid(_))));
    }

    /// Ending a record parks nothing: its event is an annotation, and the
    /// ticket's last record is what it was.
    #[test]
    fn an_ended_record_parks_nothing() {
        let (store, _clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let decision = record(&store, id, &terms(Life::Standing));
        let before = store.events(id).unwrap();
        let last = crate::store::last_record(&before).map(|row| row.seq);
        let ended = store
            .end_decision(&decision.name(), "flywheel", "the owner changed course")
            .unwrap();
        assert_eq!(ended.state, LifeState::Ended);
        assert_eq!(state(&store, &decision), LifeState::Ended);
        let after = store.events(id).unwrap();
        assert_eq!(after.last().unwrap().name, DECISION_ENDED);
        assert_eq!(crate::store::last_record(&after).map(|row| row.seq), last);
        assert!(crate::store::open_stop(&after).is_none());
        assert!(store.holding_decisions(id).unwrap().0.is_empty());
        let again = store.end_decision(&decision.name(), "flywheel", "again");
        assert!(matches!(again, Err(StoreError::OwnerSaid(ref r)) if r.contains("ended")));
    }

    /// A later `once` record replaces a `standing` one while it holds; once
    /// it is used, the standing one holds again.
    #[test]
    fn a_standing_record_holds_again_after_a_later_once_is_used() {
        let (store, clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let rule = record(&store, id, &terms(Life::Standing));
        clock.advance(Duration::from_secs(60));
        let once = record(&store, id, &terms(Life::Once));
        assert_eq!(state(&store, &rule), LifeState::Replaced);
        assert_eq!(state(&store, &once), LifeState::Holds);
        let names = |store: &Store| -> Vec<String> {
            let (holding, _) = store.holding_decisions(id).unwrap();
            holding.iter().map(Decision::name).collect()
        };
        assert_eq!(names(&store), [once.name()]);
        store
            .use_decision(&once.name(), "surveyor", "did it")
            .unwrap();
        assert_eq!(state(&store, &rule), LifeState::Holds);
        assert_eq!(names(&store), [rule.name()]);
    }

    /// Each role a record is for gets one alert: when it is written, or,
    /// for a pending record, when the owner confirms it.
    #[test]
    fn each_role_a_record_is_for_gets_one_alert() {
        let (store, _clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let for_both = Terms {
            for_roles: vec!["flywheel".into(), "switchyard".into()],
            ..terms(Life::Once)
        };
        record(&store, id, &for_both);
        let sent = alerts(&store, FOR_HEADLINE);
        let to: Vec<&str> = sent.iter().map(|(to, _)| to.as_str()).collect();
        assert_eq!(to, ["flywheel", "switchyard"]);
        assert!(
            sent[0].1.contains("May I push the workflow change?"),
            "{}",
            sent[0].1
        );

        let pending = record(
            &store,
            id,
            &Terms {
                keep_list: Some(KeepItem::Permissions),
                ..for_both
            },
        );
        assert_eq!(alerts(&store, FOR_HEADLINE).len(), 2);
        store.confirm_decision(&pending.name(), "owner").unwrap();
        let sent = alerts(&store, FOR_HEADLINE);
        let to: Vec<&str> = sent.iter().map(|(to, _)| to.as_str()).collect();
        assert_eq!(to, ["flywheel", "switchyard", "flywheel", "switchyard"]);
    }

    /// A record written before lives reads as `once`, with what was asked
    /// and what it covers shown as recorded before lives; its recorder gets
    /// one alert listing the old records that still hold, sent once.
    #[test]
    fn old_records_read_as_once_and_their_recorder_is_alerted_once() {
        let (store, _clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let other = ticket(&store, "two", &[]).id;
        let holds = store
            .record_owner_said(&said(Some(id), store.now()))
            .unwrap();
        let gone = store
            .record_owner_said(&said(Some(other), store.now()))
            .unwrap();
        store.close_ticket(other).unwrap();
        store
            .conn
            .execute(
                "UPDATE decisions SET life = NULL, asked = NULL, covers = NULL",
                [],
            )
            .unwrap();
        let answer = store.session_answer(holds.clone()).unwrap();
        assert_eq!(answer.record.life, Life::Once);
        assert_eq!(answer.record.asked_line(), BEFORE_LIVES);
        assert_eq!(answer.record.covers_line(), BEFORE_LIVES);

        store.alert_old_records().unwrap();
        store.alert_old_records().unwrap();
        let sent = alerts(&store, OLD_RECORDS_HEADLINE);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0].0, "surveyor");
        assert!(sent[0].1.contains(&holds.name()), "{}", sent[0].1);
        assert!(!sent[0].1.contains(&gone.name()), "{}", sent[0].1);
        assert!(sent[0].1.contains("--life standing"), "{}", sent[0].1);
    }

    /// Every open of the store asks whether an old record is left: the
    /// records that have a life cost it nothing (t-1989).
    #[test]
    fn asking_for_old_records_reads_no_record_that_has_a_life() {
        let (mut store, _clock) = store();
        crate::store::testing::seed_settled_rows(&store, 2_000);
        let work = crate::store::testing::count_work(&mut store);
        store.alert_old_records().unwrap();
        let steps = work.taken().1;
        assert!(steps < 2, "{steps}k steps with no old record");
        let plan = crate::store::testing::query_plan(&store, OLD_RECORDS_PENDING);
        assert!(
            plan.iter()
                .any(|line| line.contains("decisions_old_records")),
            "{plan:?}"
        );
    }

    /// A record whose life runs out before it is confirmed is `expired`, not
    /// `pending`: an `until` one past its time, a `once` one on a ticket
    /// that closed. Neither can be confirmed, so no alert goes out.
    #[test]
    fn a_pending_record_whose_life_ran_out_is_expired_and_cannot_be_confirmed() {
        let (store, clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let until = Timestamp(store.now().0 + 3_600_000);
        let named = |life, until| Terms {
            keep_list: Some(KeepItem::Permissions),
            until,
            for_roles: vec!["flywheel".to_string()],
            ..terms(life)
        };
        let timed = record(&store, id, &named(Life::Until, Some(until)));
        assert_eq!(state(&store, &timed), LifeState::Pending);
        clock.advance(Duration::from_secs(2 * 3_600));
        assert_eq!(state(&store, &timed), LifeState::Expired);
        let refused = store.confirm_decision(&timed.name(), "owner");
        assert!(matches!(refused, Err(StoreError::OwnerSaid(ref r)) if r.contains("expired")));

        let once = record(&store, id, &named(Life::Once, None));
        assert_eq!(state(&store, &once), LifeState::Pending);
        store.close_ticket(id).unwrap();
        assert_eq!(state(&store, &once), LifeState::Expired);
        let refused = store.confirm_decision(&once.name(), "owner");
        assert!(matches!(refused, Err(StoreError::OwnerSaid(ref r)) if r.contains("expired")));
        assert!(alerts(&store, FOR_HEADLINE).is_empty());
    }

    /// `use` and `end` name the state of a record that does not hold, whatever
    /// its life: a pending `standing` or `until` record is `pending`, not
    /// "standing".
    #[test]
    fn use_names_the_state_of_a_record_that_does_not_hold_before_its_life() {
        let (store, _clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let until = Timestamp(store.now().0 + 3_600_000);
        let pending = |life, until| {
            record(
                &store,
                id,
                &Terms {
                    keep_list: Some(KeepItem::Spend),
                    for_roles: vec!["flywheel".into()],
                    until,
                    ..terms(life)
                },
            )
        };
        for decision in [
            pending(Life::Standing, None),
            pending(Life::Until, Some(until)),
        ] {
            let refused = store.use_decision(&decision.name(), "surveyor", "did it");
            assert!(
                matches!(refused, Err(StoreError::OwnerSaid(ref r)) if r.contains("is pending")),
                "{refused:?}"
            );
            let refused = store.end_decision(&decision.name(), "surveyor", "done");
            assert!(
                matches!(refused, Err(StoreError::OwnerSaid(ref r)) if r.contains("is pending")),
                "{refused:?}"
            );
        }
        let ended = record(&store, id, &terms(Life::Standing));
        store
            .end_decision(&ended.name(), "surveyor", "over")
            .unwrap();
        let refused = store.use_decision(&ended.name(), "surveyor", "did it");
        assert!(
            matches!(refused, Err(StoreError::OwnerSaid(ref r)) if r.contains("is ended")),
            "{refused:?}"
        );
        // A record that holds and is not `once` is refused for its life.
        let standing = record(&store, id, &terms(Life::Standing));
        let refused = store.use_decision(&standing.name(), "surveyor", "did it");
        assert!(
            matches!(refused, Err(StoreError::OwnerSaid(ref r)) if r.contains("only a once")),
            "{refused:?}"
        );
    }

    /// `yard answer --owner-said` carries what was asked and its bound, read
    /// from the question, and an answer to a keep-list question is pending.
    #[test]
    fn an_answer_recorded_with_yard_answer_carries_the_question_and_its_bound() {
        let (store, _clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let body = r#"{"topic": "t", "keep_list": true, "title": "May I lift the cap?", "context": [], "options": [], "recommendation": "A."}"#;
        store
            .new_post(&NewPost {
                sender: "flywheel".into(),
                addressee: Some("owner".into()),
                kind: PostKind::Question,
                ticket: Some(id),
                reply_to: None,
                body: body.into(),
            })
            .unwrap();
        // The park is a `questions` one here: the open question post is read.
        let park = json!({"step": "questions", "reason": "questions", "seen": "q", "logs": []});
        store.append_event(id, "parked", &park).unwrap();
        let decision = store
            .record_owner_answer(&said(Some(id), store.now()), |_| Ok(vec![]), |_| vec![])
            .unwrap();
        let record = store.session_record(&decision).unwrap();
        assert_eq!(record.asked.as_deref(), Some("May I lift the cap?"));
        assert!(
            record
                .covers
                .as_deref()
                .is_some_and(|c| c.contains(&id.to_string())),
            "{:?}",
            record.covers
        );
        assert_eq!(state(&store, &decision), LifeState::Pending);
    }

    /// A keep-list question posted inside an existing topic, answered with
    /// `--topic` naming that question, makes the record pending though the
    /// topic's root is a note.
    #[test]
    fn a_keep_list_question_inside_a_topic_makes_the_answer_pending() {
        let (store, _clock) = store();
        let root = store
            .new_post(&NewPost {
                sender: "surveyor".into(),
                addressee: Some("owner".into()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: "About the workflow".into(),
            })
            .unwrap();
        let body = r#"{"topic": "t", "keep_list": true, "title": "May I?", "context": [], "options": [], "recommendation": "A."}"#;
        // A question inside a thread, as one written before t-695 stands.
        let inner = store
            .insert_old_post(&NewPost {
                sender: "flywheel".into(),
                addressee: Some("owner".into()),
                kind: PostKind::Question,
                ticket: None,
                reply_to: Some(root.id),
                body: body.into(),
            })
            .unwrap();
        let answer = |topic| {
            store
                .record_owner_said(&OwnerSaid {
                    topic: Some(topic),
                    ..said(None, store.now())
                })
                .unwrap()
        };
        assert_eq!(state(&store, &answer(inner.id)), LifeState::Pending);
        // The same words on the note itself are not an answer to it.
        assert_eq!(state(&store, &answer(root.id)), LifeState::Holds);
    }

    /// A keep-list record on `ticket`, for `roles`.
    fn keep(store: &Store, ticket: TicketId, life: Life, roles: &[&str]) -> Decision {
        let terms = Terms {
            keep_list: Some(KeepItem::Permissions),
            for_roles: roles.iter().map(|role| role.to_string()).collect(),
            ..terms(life)
        };
        record(store, ticket, &terms)
    }

    /// t-1452: a keep-list record waits for the owner only when `--for`
    /// names a role other than its recorder.
    #[test]
    fn a_keep_list_record_is_pending_only_when_another_role_acts_on_it() {
        let (store, _clock) = store();
        let cases: [(&[&str], LifeState); 4] = [
            (&[], LifeState::Holds),
            (&["surveyor"], LifeState::Holds),
            (&["flywheel"], LifeState::Pending),
            (&["surveyor", "flywheel"], LifeState::Pending),
        ];
        for (roles, expected) in cases {
            let id = ticket(&store, "one", &[]).id;
            let named = keep(&store, id, Life::Once, roles);
            assert_eq!(state(&store, &named), expected, "{roles:?}");
            let alone = expected == LifeState::Holds;
            assert_eq!(store.recorder_only(&named).unwrap(), alone, "{roles:?}");
            // Neither approves anything for yardd, and only a pending one is
            // a card in Needs you; Settings lists both.
            let subject = AnswerSubject::Ticket(id);
            assert!(!store.approves(subject, KeepItem::Permissions).unwrap());
            let listed = |answers: Vec<crate::store::SessionAnswer>| {
                answers.iter().any(|a| a.decision.name() == named.name())
            };
            assert_eq!(listed(store.pending_answers().unwrap()), !alone);
            assert!(listed(store.recorded_answers(Timestamp(0)).unwrap()));
            // A job's brief takes its decisions from here.
            assert!(store.holding_decisions(id).unwrap().0.is_empty());
            // A recorder-only record tells nobody.
            assert!(alerts(&store, FOR_HEADLINE).is_empty(), "{roles:?}");
        }
    }

    /// Another role is refused a recorder-only record; its recorder uses it.
    #[test]
    fn only_its_recorder_uses_a_recorder_only_record() {
        let (store, _clock) = store();
        for roles in [&[][..], &["surveyor"]] {
            let id = ticket(&store, "one", &[]).id;
            let name = keep(&store, id, Life::Once, roles).name();
            let refused = store.use_decision(&name, "flywheel", "pushed");
            let why = format!("{name} is for surveyor only; another role needs a confirmed record");
            assert!(
                matches!(refused, Err(StoreError::OwnerSaid(ref r)) if *r == why),
                "{refused:?}"
            );
            let used = store.use_decision(&name, "surveyor", "pushed").unwrap();
            assert_eq!(used.state, LifeState::Used);
        }
    }

    /// D-1452-1, point 3: a recorder-only record stops the earlier answer for
    /// good when it is used or ended, and gives it back only when the owner
    /// retracts it.
    #[test]
    fn a_recorder_only_record_gives_the_earlier_answer_back_only_when_retracted() {
        let (store, clock) = store();
        let pair = || {
            let id = ticket(&store, "one", &[]).id;
            let earlier = keep(&store, id, Life::Standing, &["flywheel"]);
            store.confirm_decision(&earlier.name(), "owner").unwrap();
            clock.advance(Duration::from_secs(60));
            let later = keep(&store, id, Life::Once, &[]);
            assert_eq!(state(&store, &earlier), LifeState::Replaced);
            (AnswerSubject::Ticket(id), earlier, later.name())
        };
        let approved = |subject| store.approves(subject, KeepItem::Permissions).unwrap();

        let (subject, earlier, later) = pair();
        store.use_decision(&later, "surveyor", "pushed").unwrap();
        assert_eq!(state(&store, &earlier), LifeState::Replaced);
        assert!(!approved(subject));

        let (subject, earlier, later) = pair();
        store.end_decision(&later, "owner", "over").unwrap();
        assert_eq!(state(&store, &earlier), LifeState::Replaced);
        assert!(!approved(subject));
        assert!(
            store
                .owner_rulings(true)
                .unwrap()
                .iter()
                .any(|r| r.id == earlier.name() && r.state == LifeState::Replaced)
        );

        let (subject, earlier, later) = pair();
        store.retract_decision(&later, "owner").unwrap();
        assert_eq!(
            state(&store, &store.decision_named(&later).unwrap()),
            LifeState::Retracted
        );
        assert_eq!(state(&store, &earlier), LifeState::Holds);
        assert!(approved(subject));
        // The recorder may no longer act on it either.
        assert!(store.use_decision(&later, "surveyor", "pushed").is_err());
    }

    /// A record written `pending` before t-1452, with no other role named,
    /// still waits for the owner and approves its item once confirmed.
    #[test]
    fn a_record_already_pending_stays_pending() {
        let (store, _clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let old = keep(&store, id, Life::Once, &[]);
        store
            .conn
            .execute(
                "UPDATE decisions SET needs_confirm = 1, recorder_only = 0",
                [],
            )
            .unwrap();
        assert_eq!(state(&store, &old), LifeState::Pending);
        store.confirm_decision(&old.name(), "owner").unwrap();
        let subject = AnswerSubject::Ticket(id);
        assert!(store.approves(subject, KeepItem::Permissions).unwrap());
    }

    /// A ticket parked on a keep-list question `sender` asked the owner, and
    /// the answer surveyor recorded to it.
    fn answered(sender: &str) -> (Store, TicketId, Decision) {
        let (store, _clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let body = r#"{"topic": "t", "keep_list": true, "title": "May I?", "context": [], "options": [], "recommendation": "A."}"#;
        store
            .new_post(&NewPost {
                sender: sender.into(),
                addressee: Some("owner".into()),
                kind: PostKind::Question,
                ticket: Some(id),
                reply_to: None,
                body: body.into(),
            })
            .unwrap();
        park(&store, id);
        let decision = store
            .record_owner_answer(
                &said(Some(id), store.now()),
                |_| Ok(vec![]),
                |_| {
                    vec![
                        ("questions.done".to_string(), json!({"by": "surveyor"})),
                        ("unparked".to_string(), json!({"by": "surveyor"})),
                    ]
                },
            )
            .unwrap();
        (store, id, decision)
    }

    fn park(store: &Store, id: TicketId) {
        let park = json!({"step": "questions", "reason": "questions", "seen": "q", "logs": []});
        store.append_event(id, "parked", &park).unwrap();
    }

    /// The names of the ticket's events that answer or release its park.
    fn releases(store: &Store, id: TicketId) -> Vec<String> {
        let rows = store.events(id).unwrap();
        rows.into_iter()
            .map(|row| row.name)
            .filter(|name| ["questions.done", "unparked"].contains(&name.as_str()))
            .collect()
    }

    /// `yard answer --owner-said` on a keep-list question: pending when
    /// anyone but the recorder asked it, a job or yardd included, and the
    /// ticket stays parked until the owner confirms it; else for the recorder
    /// only, and the ticket stays parked for good.
    #[test]
    fn an_answer_to_a_keep_list_question_unparks_only_once_confirmed() {
        for (sender, expected) in [
            ("surveyor", LifeState::Holds),
            ("flywheel", LifeState::Pending),
            (YARDD, LifeState::Pending),
        ] {
            let (store, id, decision) = answered(sender);
            assert_eq!(state(&store, &decision), expected, "{sender}");
            let alone = expected == LifeState::Holds;
            assert_eq!(store.recorder_only(&decision).unwrap(), alone, "{sender}");
            assert!(releases(&store, id).is_empty(), "{sender}");
            let rows = store.events(id).unwrap();
            assert!(super::super::open_stop(&rows).is_some(), "{sender}");
            let confirmed = store.confirm_decision(&decision.name(), "owner");
            if alone {
                assert!(confirmed.is_err());
                assert!(releases(&store, id).is_empty());
                continue;
            }
            assert_eq!(confirmed.unwrap().state, LifeState::Holds, "{sender}");
            assert_eq!(releases(&store, id), ["questions.done", "unparked"]);
            let rows = store.events(id).unwrap();
            assert!(super::super::open_stop(&rows).is_none(), "{sender}");
            // It unparked the ticket, so its retraction parks it again.
            let retraction = store.retract_decision(&decision.name(), "owner").unwrap();
            assert_eq!(retraction.reparked, Some(id), "{sender}");
        }
    }

    /// "Not what I said" on a pending answer releases nothing, and a
    /// confirmation frees only the park the answer was given on.
    #[test]
    fn a_pending_answer_releases_no_other_park() {
        let (store, id, decision) = answered("flywheel");
        let retraction = store.retract_decision(&decision.name(), "owner").unwrap();
        assert_eq!(retraction.reparked, None);
        assert!(releases(&store, id).is_empty());

        let (store, id, decision) = answered("flywheel");
        let by = json!({"by": "design"});
        store.append_event(id, "unparked", &by).unwrap();
        park(&store, id);
        let confirmed = store.confirm_decision(&decision.name(), "owner").unwrap();
        assert_eq!(confirmed.state, LifeState::Holds);
        assert_eq!(releases(&store, id), ["unparked"]);
        let retraction = store.retract_decision(&decision.name(), "owner").unwrap();
        assert_eq!(retraction.reparked, None);
    }

    /// No unpark goes through on a recorder-only record, in its reason or in
    /// its ruling: the job's brief would lack it.
    #[test]
    fn an_unpark_that_cites_a_recorder_only_record_is_refused() {
        let (store, _clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let park = json!({"step": "check", "reason": "job_failed", "seen": "s", "logs": []});
        store.append_event(id, "parked", &park).unwrap();
        let name = keep(&store, id, Life::Once, &[]).name();
        let words = format!("The owner said yes ({name}).");
        let bare = store.unpark_why(id, "surveyor", false, Some(&words), || Ok(()));
        let ruled = store.unpark_with_ruling(
            id,
            DecisionKind::Role,
            "surveyor",
            &words,
            None,
            None,
            false,
            None,
            || Ok(()),
        );
        for refused in [bare.map(|_| ()), ruled.map(|_| ())] {
            assert!(
                matches!(refused, Err(StoreError::Refused { ref reason, .. })
                    if reason.contains("for surveyor only")),
                "{refused:?}"
            );
        }
        store
            .unpark_why(id, "surveyor", false, Some("CI was down"), || Ok(()))
            .unwrap();
    }
}
