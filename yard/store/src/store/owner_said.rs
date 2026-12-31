//! Owner answers given in a role's session and recorded by that role:
//! decision kind `owner_session` (`docs/design/identities.md`, section 4a).
//! Each record carries the owner's words, the role that recorded it and when
//! the owner said it. It counts as an owner answer, with the same weight as
//! a console answer: on one subject the answer the owner gave later holds,
//! whichever way it came. A record that counts at once writes the owner no
//! post: the console lists it, where the owner can retract it. One that waits
//! to be confirmed is its confirm card: a keep-list one that anyone but its
//! recorder is to act on. A keep-list one for the recorder alone counts at
//! once, for that role and nobody else.

use rusqlite::params;
use serde::Serialize;
use serde_json::{Value, json};

use super::{
    Decision, DecisionKind, EventRow, NewPost, OwnerAnswer, Post, PostKind, Store, StoreError,
    YARDD, parsed,
};
use crate::values::event::Event;
use crate::values::ids::{TicketId, Timestamp};
use crate::values::step::ParkReason;
use crate::values::step::ParkReport;
use crate::values::step::Step;

/// The event a retraction appends to its ticket's record.
pub const DECISION_RETRACTED: &str = "decision.retracted";

/// How far ahead of yardd's clock a `--said-at` may be, so two hosts whose
/// clocks differ slightly do not refuse an answer just given.
pub const SAID_AT_SLACK_MS: i64 = 60_000;

/// An owner answer to record, as the role heard it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerSaid<'a> {
    pub ticket: Option<TicketId>,
    /// Any post in the topic it answers; stored as the topic's root.
    pub topic: Option<i64>,
    /// The owner's words, quoted, with nothing added.
    pub text: &'a str,
    pub recorded_by: &'a str,
    pub said_at: Timestamp,
}

/// The `keep_list` question an answer answers, by who asked it. The greatest
/// counts: a question another asked is acted on by another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum KeepAsk {
    /// No question answered has `keep_list` set.
    No,
    /// The recorder asked every question answered.
    ByRecorder,
    /// Another role, a job or yardd asked one of them.
    ByAnother,
}

impl KeepAsk {
    /// What one answer to `posts`, recorded by `recorder`, answers.
    fn of(posts: &[Post], recorder: &str) -> KeepAsk {
        let questions = || posts.iter().filter(|post| post.kind == PostKind::Question);
        if !questions()
            .any(|post| super::QuestionBody::parse(&post.body).is_ok_and(|q| q.keep_list))
        {
            return KeepAsk::No;
        }
        match questions().all(|post| post.sender == recorder) {
            true => KeepAsk::ByRecorder,
            false => KeepAsk::ByAnother,
        }
    }
}

/// Whether `terms` name a role other than `recorder` to act on the record.
fn for_another(terms: &super::Terms<'_>, recorder: &str) -> bool {
    terms.for_roles.iter().any(|role| role != recorder)
}

/// What the board says of a recorder-only record: not the owner's words,
/// which every role would read there.
fn wordless(recorder: &str) -> String {
    format!(
        "{recorder} recorded your answer, {}. Settings shows its words.",
        super::recorder_only_note(recorder)
    )
}

/// An owner answer recorded in session, its life, its state, and whether
/// it holds on its subject: `false` when it does not hold now, or the owner
/// gave a later answer there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionAnswer {
    #[serde(flatten)]
    pub decision: Decision,
    #[serde(flatten)]
    pub record: super::SessionRecord,
    pub state: super::LifeState,
    pub holds: bool,
}

/// The owner answers on a ticket: console answers with whether each holds,
/// and the live answers recorded in session.
pub type TicketOwnerAnswers = (Vec<OwnerAnswer>, Vec<SessionAnswer>);

/// The owner answers on a topic: console answers with whether each holds,
/// and the live answers recorded in session, each with when and in which
/// row it was recorded.
pub type TopicOwnerAnswers = (Vec<OwnerAnswer>, Vec<(SessionAnswer, (Timestamp, i64))>);

/// What a retraction did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Retraction {
    pub decision: Decision,
    /// The ticket parked again: the record had unparked it and it has not
    /// merged.
    pub reparked: Option<TicketId>,
}

/// `--said-at`: RFC 3339 with an offset (`2026-12-03T14:05:00Z`,
/// `2026-12-03T09:05:00.250-05:00`), or Unix milliseconds. A time with no
/// offset, or a relative form, is refused.
pub fn parse_said_at(text: &str) -> Result<Timestamp, String> {
    let bad = || {
        format!(
            "--said-at {text:?} is neither RFC 3339 with an offset \
             (2026-12-03T14:05:00Z) nor Unix milliseconds"
        )
    };
    if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
        return text.parse().map(Timestamp).map_err(|_| bad());
    }
    let b = text.as_bytes();
    if b.len() < 20
        || b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b'T' | b't')
        || b[13] != b':'
        || b[16] != b':'
    {
        return Err(bad());
    }
    let number = |range: std::ops::Range<usize>| -> Result<i64, String> {
        let digits = text.get(range).ok_or_else(bad)?;
        match !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            true => digits.parse().map_err(|_| bad()),
            false => Err(bad()),
        }
    };
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    let mut rest = &text[19..];
    let mut millis = 0;
    if let Some(fraction) = rest.strip_prefix('.') {
        let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return Err(bad());
        }
        let first: String = fraction[..digits]
            .chars()
            .chain("000".chars())
            .take(3)
            .collect();
        millis = first.parse::<i64>().map_err(|_| bad())?;
        rest = &fraction[digits..];
    }
    let offset_minutes = match rest {
        "Z" | "z" => 0,
        _ if rest.is_ascii()
            && rest.len() == 6
            && matches!(&rest[..1], "+" | "-")
            && &rest[3..4] == ":" =>
        {
            let sign = if rest.starts_with('-') { -1 } else { 1 };
            if !rest[1..3]
                .bytes()
                .chain(rest[4..6].bytes())
                .all(|b| b.is_ascii_digit())
            {
                return Err(bad());
            }
            let hours = rest[1..3].parse::<i64>().map_err(|_| bad())?;
            let minutes = rest[4..6].parse::<i64>().map_err(|_| bad())?;
            if hours > 23 || minutes > 59 {
                return Err(bad());
            }
            sign * (hours * 60 + minutes)
        }
        _ => return Err(bad()),
    };
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return Err(bad());
    }
    let days = super::commitments::days_from_civil(year, month, day);
    // A day past the month's end lands in the next month.
    if super::commitments::civil_from_days(days) != (year, month, day) {
        return Err(bad());
    }
    let seconds = days * 86_400 + hour * 3_600 + minute * 60 + second - offset_minutes * 60;
    Ok(Timestamp(seconds * 1_000 + millis))
}

/// The columns [`Store::select_decisions`] reads, in order.
const COLUMNS: &str = "ticket_id, topic, n, kind, text, doc, decided_by, ratified_by, ratified_at, \
                       recorded_by, said_at, retracted_at, at, ref, url";

fn row_decision(row: &rusqlite::Row<'_>) -> rusqlite::Result<Decision> {
    let time = |i| row.get::<_, Option<i64>>(i).map(|at| at.map(Timestamp));
    Ok(Decision {
        ticket: row.get::<_, Option<i64>>(0)?.map(TicketId),
        topic: row.get(1)?,
        n: row.get(2)?,
        kind: parsed(row, 3)?,
        text: row.get(4)?,
        doc: row.get(5)?,
        decided_by: row.get(6)?,
        ratified_by: row.get(7)?,
        ratified_at: time(8)?,
        recorded_by: row.get(9)?,
        said_at: time(10)?,
        retracted_at: time(11)?,
        at: Timestamp(row.get(12)?),
        reference: row.get(13)?,
        url: row.get(14)?,
    })
}

/// The headline of the alert to a role that the owner retracted an answer
/// it recorded.
pub const RETRACTED_HEADLINE: &str = "The owner took back an answer you recorded";

impl Store {
    /// The decisions a `WHERE` clause (with its order) picks.
    pub(super) fn select_decisions(
        &self,
        clause: &str,
        values: impl rusqlite::Params,
    ) -> Result<Vec<Decision>, StoreError> {
        let mut statement = self
            .conn
            .prepare(&format!("SELECT {COLUMNS} FROM decisions {clause}"))?;
        let rows = statement.query_map(values, row_decision)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The decision named `D-<ticket>-<n>` or `D-P<topic>-<n>`, or the one
    /// imported with `name` as its `ref` (move.md section 3). A native name
    /// always wins, even when another decision carries it as its `ref`
    /// (ruling D-70-8). A name that otherwise matches more than one decision
    /// is refused, listing each match's own name, ticket and repo; the caller
    /// then names one as `D-<ticket>-<n>`, which is always unique, so a
    /// command never acts on the wrong decision.
    pub fn decision_named(&self, name: &str) -> Result<Decision, StoreError> {
        match self.decision_by_name(name) {
            // Only the canonical spelling is a native name: `D-02-1` parses
            // as ticket 2 but is not the text `D-2-1`.
            Ok(decision) if decision.name() == name => return Ok(decision),
            Ok(_) | Err(StoreError::OwnerSaid(_)) => {}
            Err(other) => return Err(other),
        }
        let mut found =
            self.select_decisions("WHERE ref = ?1 ORDER BY ticket_id, n", params![name])?;
        match found.len() {
            0 => Err(StoreError::OwnerSaid(format!(
                "no decision is named {name}"
            ))),
            1 => Ok(found.remove(0)),
            _ => {
                let mut matches = Vec::with_capacity(found.len());
                for decision in &found {
                    matches.push(match decision.ticket {
                        Some(ticket) => format!(
                            "{} on {ticket} in {}",
                            decision.name(),
                            self.ticket(ticket)?.repo
                        ),
                        None => format!("{} on no ticket", decision.name()),
                    });
                }
                Err(StoreError::OwnerSaid(format!(
                    "{name} names more than one decision ({}): name one as D-<ticket>-<n>",
                    matches.join("; ")
                )))
            }
        }
    }

    fn decision_by_name(&self, name: &str) -> Result<Decision, StoreError> {
        let missing = || StoreError::OwnerSaid(format!("no decision is named {name}"));
        let rest = name.strip_prefix("D-").ok_or_else(missing)?;
        let (subject, n) = rest.rsplit_once('-').ok_or_else(missing)?;
        let n: i64 = n.parse().map_err(|_| missing())?;
        let found = match subject.strip_prefix('P') {
            Some(topic) => {
                let topic: i64 = topic.parse().map_err(|_| missing())?;
                self.select_decisions(
                    "WHERE ticket_id IS NULL AND topic = ?1 AND n = ?2",
                    params![topic, n],
                )?
            }
            None => {
                let ticket: i64 = subject.parse().map_err(|_| missing())?;
                self.select_decisions("WHERE ticket_id = ?1 AND n = ?2", params![ticket, n])?
            }
        };
        found.into_iter().next().ok_or_else(missing)
    }

    /// Record `said` with `yard decision record --owner-said`, in one
    /// transaction.
    pub fn record_owner_said(&self, said: &OwnerSaid<'_>) -> Result<Decision, StoreError> {
        self.record_owner_said_with(said, &super::Terms::default())
    }

    /// [`Store::record_owner_said`] with the record's terms: what was asked,
    /// what it covers, its life, and the keep-list item and roles it names.
    /// With a title it opens a topic of its own, the record's subject, which
    /// subscribes the owner only when the record waits to be confirmed, and
    /// carries no words of a record for its recorder alone. A
    /// record that is not pending alerts each role it is for now; a
    /// pending one does when the owner confirms it.
    pub fn record_owner_said_with(
        &self,
        said: &OwnerSaid<'_>,
        terms: &super::Terms<'_>,
    ) -> Result<Decision, StoreError> {
        let tx = self.join()?;
        let titled;
        let said = match terms.title {
            Some(title) => {
                if said.ticket.is_some() || said.topic.is_some() {
                    return Err(StoreError::OwnerSaid(
                        "--title opens a topic: name no --ticket or --topic with it".into(),
                    ));
                }
                // Every role reads the board, and a recorder-only record's
                // words are for its recorder.
                let recorder_only =
                    terms.keep_list.is_some() && !for_another(terms, said.recorded_by);
                let body = match recorder_only {
                    true => wordless(said.recorded_by),
                    false => format!("The owner said: \"{}\"", said.text),
                };
                let root = self.new_post_headed(
                    &NewPost {
                        sender: said.recorded_by.to_string(),
                        addressee: Some(said.recorded_by.to_string()),
                        kind: PostKind::Post,
                        ticket: None,
                        reply_to: None,
                        body,
                    },
                    &[],
                    title,
                )?;
                titled = OwnerSaid {
                    topic: Some(root.id),
                    ..said.clone()
                };
                &titled
            }
            None => said,
        };
        let decision = self.insert_owner_said_with(said, terms, false, KeepAsk::No)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(decision)
    }

    /// `yard answer --owner-said`: as [`Store::record_answer`], but the
    /// decision is the owner's answer recorded in session, and it is marked
    /// as having unparked its ticket, so a retraction parks it again. An
    /// answer to a `keep_list` question leaves the ticket parked: one the
    /// recorder asked is for the recorder only, and any other is pending and
    /// releases the park when the owner confirms it
    /// ([`Store::confirm_decision`], D-1452-1).
    pub fn record_owner_answer(
        &self,
        said: &OwnerSaid<'_>,
        before: impl FnOnce(&[EventRow]) -> Result<Vec<(String, Value)>, String>,
        events: impl FnOnce(&Decision) -> Vec<(String, Value)>,
    ) -> Result<Decision, StoreError> {
        let ticket = said
            .ticket
            .ok_or_else(|| StoreError::OwnerSaid("an answer names its ticket".into()))?;
        let tx = self.transaction()?;
        let rows = self.events(ticket)?;
        let before = before(&rows).map_err(|reason| StoreError::Refused { ticket, reason })?;
        // The question is what was asked, and its ticket bounds the answer.
        let (asked, keep_ask) = self.question_asked(said, ticket, &rows)?;
        let covers = format!("the answer to that question, for {ticket} only");
        let terms = super::Terms {
            asked: Some(&asked),
            covers: Some(&covers),
            ..super::Terms::default()
        };
        let decision = self.insert_owner_said_with(said, &terms, true, keep_ask)?;
        if !self.recorder_only(&decision)? {
            let release: Vec<_> = before.into_iter().chain(events(&decision)).collect();
            if self.answer_state(&decision)? == super::LifeState::Pending {
                self.release_on_confirm(&decision, &rows, &release)?;
            } else {
                for (name, payload) in release {
                    self.append_event(ticket, &name, &payload)?;
                }
            }
        }
        tx.commit()?;
        Ok(decision)
    }

    /// What an answer on `ticket` answers: the question's words, and
    /// whether it has `keep_list` set and who asked. The topic's question
    /// when `said` names one (the post named when it is a question, else
    /// the topic's root); else a `question` park's job question, or the open question
    /// posts about the ticket.
    fn question_asked(
        &self,
        said: &OwnerSaid<'_>,
        ticket: TicketId,
        rows: &[EventRow],
    ) -> Result<(String, KeepAsk), StoreError> {
        let mut asked: Vec<String> = Vec::new();
        let mut questions: Vec<Post> = Vec::new();
        let mut take = |post: &Post| {
            if post.kind == PostKind::Question {
                questions.push(post.clone());
                match super::QuestionBody::parse(&post.body) {
                    Ok(question) => asked.push(question.title),
                    Err(_) => asked.push(post.body.clone()),
                }
            }
        };
        if let Some(id) = said.topic {
            let named = self.post(id)?;
            let post = match named.kind == PostKind::Question {
                true => named,
                false => self.topic_root(id)?,
            };
            take(&post);
        } else {
            let parked = crate::store::open_stop(rows)
                .map(|at| Event::from_row(&rows[at]))
                .and_then(Result::ok);
            match parked {
                Some(Event::Parked(report)) if report.reason == ParkReason::Question => {
                    if let Some(handoff) = self.newest_question(ticket)? {
                        asked.push(handoff.text("question").to_string());
                    }
                }
                _ => {
                    let mut statement = self.conn.prepare(&format!(
                        "SELECT {} FROM posts p
                         WHERE p.ticket = ?1 AND p.kind = 'question' AND p.topic IS NULL
                           AND NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = p.id AND {})
                         ORDER BY p.id",
                        super::posts::COLUMNS,
                        super::posts::CLOSES
                    ))?;
                    let open: Vec<Post> = statement
                        .query_map([ticket.0], super::posts::row_post)?
                        .collect::<Result<_, _>>()?;
                    open.iter().for_each(&mut take);
                }
            }
        }
        asked.retain(|line| !line.trim().is_empty());
        let asked = match asked.is_empty() {
            true => format!("the open question on {ticket}"),
            false => asked.join("; "),
        };
        Ok((asked, KeepAsk::of(&questions, said.recorded_by)))
    }

    /// Insert an `owner_session` decision, inside the caller's transaction.
    /// A topic is stored as its root, and gives the ticket when none is named
    /// and its root names one. `keep_ask` is the keep-list question answered,
    /// where the topic does not show it. `unparks` says the answer unparks
    /// its ticket, which one to a keep-list question does not when written.
    fn insert_owner_said_with(
        &self,
        said: &OwnerSaid<'_>,
        terms: &super::Terms<'_>,
        unparks: bool,
        keep_ask: KeepAsk,
    ) -> Result<Decision, StoreError> {
        // The words are kept exactly as given, spaces included.
        let text = said.text;
        if text.trim().is_empty() {
            return Err(StoreError::OwnerSaid("the owner's words are blank".into()));
        }
        let now = self.now();
        if said.said_at.0 > now.0 + SAID_AT_SLACK_MS {
            return Err(StoreError::OwnerSaid(format!(
                "--said-at {} is in the future",
                said.said_at.0
            )));
        }
        let root = said
            .topic
            .map(|id| self.topic(id))
            .transpose()?
            .map(|t| t.root);
        let ticket = said.ticket.or(root.as_ref().and_then(|root| root.ticket));
        let topic = root.as_ref().map(|root| root.id);
        if ticket.is_none() && topic.is_none() {
            return Err(StoreError::OwnerSaid(
                "name the subject: --ticket <id> or --topic <post>".into(),
            ));
        }
        if let Some(ticket) = ticket {
            self.ticket(ticket)?;
        }
        if terms.ends_when.is_some() && terms.life != super::Life::Standing {
            return Err(StoreError::OwnerSaid(
                "--ends-when goes with --life standing only".into(),
            ));
        }
        let until = match (terms.life, terms.until) {
            (super::Life::Until, Some(until)) if until.0 <= now.0 => {
                return Err(StoreError::OwnerSaid(format!(
                    "--life until:{} is in the past",
                    super::shown_at(until)
                )));
            }
            (super::Life::Until, Some(until)) => Some(until.0),
            (super::Life::Until, None) => {
                return Err(StoreError::OwnerSaid("--life until names a time".into()));
            }
            _ => None,
        };
        // A record that names a keep-list item, or answers a keep-list
        // question, approves nothing until the owner confirms it when
        // another is to act on it: a role it is for, or whoever asked. Else
        // it holds at once, for its recorder only.
        // The question may be a post inside a topic, not its root.
        let mut posts: Vec<Post> = root.iter().cloned().collect();
        posts.extend(said.topic.map(|id| self.post(id)).transpose()?);
        let keep_ask = keep_ask.max(KeepAsk::of(&posts, said.recorded_by));
        let keep_list = terms.keep_list.is_some() || keep_ask != KeepAsk::No;
        let another = keep_ask == KeepAsk::ByAnother || for_another(terms, said.recorded_by);
        let needs_confirm = keep_list && another;
        let recorder_only = keep_list && !another;
        let unparked = unparks && !keep_list;
        let for_roles = serde_json::to_string(&terms.for_roles)
            .map_err(|error| StoreError::OwnerSaid(error.to_string()))?;
        let n: i64 = self.conn.query_row(
            "INSERT INTO decisions
                 (ticket_id, topic, n, kind, text, at, after_seq, recorded_by, said_at, unparked,
                  asked, covers, life, until_at, ends_when, keep_list, for_roles, needs_confirm,
                  recorder_only)
             SELECT ?1, ?2, COALESCE(MAX(n), 0) + 1, 'owner_session', ?3, ?4,
                    (SELECT MAX(seq) FROM events WHERE ticket_id = ?1), ?5, ?6, ?7,
                    ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16
             FROM decisions
             WHERE (?1 IS NOT NULL AND ticket_id = ?1)
                OR (?1 IS NULL AND ticket_id IS NULL AND topic = ?2)
             RETURNING n",
            params![
                ticket.map(|t| t.0),
                topic,
                text,
                now.0,
                said.recorded_by,
                said.said_at.0,
                unparked,
                terms.asked,
                terms.covers,
                terms.life.word(),
                until,
                terms.ends_when,
                terms.keep_list.map(|item| item.word()),
                for_roles,
                needs_confirm,
                recorder_only,
            ],
            |row| row.get(0),
        )?;
        let decision = Decision {
            ticket,
            topic,
            n,
            kind: DecisionKind::OwnerSession,
            text: text.to_string(),
            doc: None,
            decided_by: None,
            ratified_by: None,
            ratified_at: None,
            recorded_by: Some(said.recorded_by.to_string()),
            said_at: Some(said.said_at),
            retracted_at: None,
            at: now,
            reference: None,
            url: None,
        };
        // The owner subscribes to a record's own thread only when they are
        // to confirm it (D-1451-1).
        if let Some(root) = root
            .as_ref()
            .filter(|_| needs_confirm && terms.title.is_some())
        {
            self.subscribe(root.id, super::OWNER)?;
        }
        if let Some(root) = &root {
            let body = match recorder_only {
                true => wordless(said.recorded_by),
                false => format!("{} recorded your answer: \"{text}\"", said.recorded_by),
            };
            self.topic_event(root, None, body)?;
        }
        // A recorder-only record names no role but its recorder: nobody to
        // tell.
        if !needs_confirm && !recorder_only {
            let record = self.session_record(&decision)?;
            self.alert_for_roles(&decision, &record)?;
        }
        Ok(decision)
    }

    /// Whether the live `owner_session` decision `decision` holds on its
    /// subject: no later owner answer is there, by when the owner said it.
    /// A console answer is on its topic, and on the ticket its question
    /// names; it was said when it was posted. Between two records said at
    /// the same moment the one recorded later holds.
    pub fn owner_answer_holds(&self, decision: &Decision) -> Result<bool, StoreError> {
        let Some(said) = decision.said_at else {
            return Ok(true);
        };
        // A record that is pending, used, expired or ended holds nothing.
        if !self.answer_live(decision)? {
            return Ok(false);
        }
        let ticket = decision.ticket.map(|t| t.0);
        if !self.later_console_answers(decision)?.is_empty() {
            return Ok(false);
        }
        let own_id: i64 = self.conn.query_row(
            "SELECT id FROM decisions WHERE ticket_id IS ?1 AND topic IS ?2 AND n = ?3",
            params![ticket, decision.topic, decision.n],
            |row| row.get(0),
        )?;
        // Only a later record that is live replaces this one, or one for its
        // recorder only that the owner has not retracted: when it stops
        // doing so, this one holds again.
        let later = self.select_decisions(
            "WHERE kind = 'owner_session' AND retracted_at IS NULL AND id != ?4
               AND (said_at > ?3 OR (said_at = ?3 AND id > ?4))
               AND (ticket_id = ?1 OR topic = ?2)",
            params![ticket, decision.topic, said.0, own_id],
        )?;
        for later in later {
            if self.replaces_earlier(&later)? {
                return Ok(false);
            }
        }
        // The owner's note on a console unpark is an owner answer said when
        // it was recorded, on its ticket.
        let later_note: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM decisions
             WHERE kind = ?3 AND ?1 IS NOT NULL AND ticket_id = ?1 AND at > ?2)",
            params![ticket, said.0, super::text(&DecisionKind::Owner)?],
            |row| row.get(0),
        )?;
        Ok(!later_note)
    }

    /// The console answers the owner gave on `decision`'s subject after the
    /// time it records, and that no later live answer in session replaces:
    /// the answers that hold over it, oldest first.
    pub fn later_console_answers(&self, decision: &Decision) -> Result<Vec<Post>, StoreError> {
        let said = match (decision.said_at, decision.kind) {
            (Some(said), _) => said,
            (None, DecisionKind::Owner) => decision.at,
            _ => return Ok(Vec::new()),
        };
        let columns = super::posts::COLUMNS
            .split(", ")
            .map(|column| format!("a.{column}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut statement = self.conn.prepare(&format!(
            "SELECT {columns} FROM posts a JOIN posts q ON q.id = a.topic
             WHERE a.sender = ?4 AND a.kind = 'answer' AND a.at > ?3
               AND (a.topic = ?2 OR (?1 IS NOT NULL AND q.ticket = ?1))
             ORDER BY a.id"
        ))?;
        let posts = statement
            .query_map(
                params![
                    decision.ticket.map(|t| t.0),
                    decision.topic,
                    said.0,
                    super::OWNER
                ],
                super::posts::row_post,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        let mut holding = Vec::new();
        for post in posts {
            let replaced =
                self.live_said_after(decision.ticket.map(|t| t.0), decision.topic, post.at, false)?;
            if !replaced && self.console_answer_holds(&post)? {
                holding.push(post);
            }
        }
        Ok(holding)
    }

    /// Whether the console answer `post` holds on its subject: no later
    /// console answer, no owner note on a console unpark said after it, and
    /// no live answer in session said at or after it replaces it, on its
    /// topic or on the ticket its question names.
    pub fn console_answer_holds(&self, post: &Post) -> Result<bool, StoreError> {
        let ticket = post
            .topic
            .map(|topic| self.topic(topic))
            .transpose()?
            .and_then(|topic| topic.root.ticket)
            .map(|t| t.0);
        if self.live_said_after(ticket, post.topic, post.at, true)? {
            return Ok(false);
        }
        let replaced: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM decisions d
                 WHERE d.kind = ?6 AND ?3 IS NOT NULL AND d.ticket_id = ?3 AND d.at > ?1)
             OR EXISTS (SELECT 1 FROM posts a JOIN posts q ON q.id = a.topic
                 WHERE a.sender = ?5 AND a.kind = 'answer' AND a.id != ?4
                   AND (a.at > ?1 OR (a.at = ?1 AND a.id > ?4))
                   AND ((?2 IS NOT NULL AND a.topic = ?2)
                        OR (?3 IS NOT NULL AND q.ticket = ?3)))",
            params![
                post.at.0,
                post.topic,
                ticket,
                post.id,
                super::OWNER,
                super::text(&DecisionKind::Owner)?
            ],
            |row| row.get(0),
        )?;
        Ok(!replaced)
    }

    /// A workflow approval survives only agreeing answers to other held-push
    /// permissions questions; all other replacements retain their usual effect.
    pub(super) fn workflow_approval_holds(
        &self,
        ticket: TicketId,
        post: &Post,
    ) -> Result<bool, StoreError> {
        if self.live_said_after(Some(ticket.0), post.topic, post.at, true)? {
            return Ok(false);
        }
        let note: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM decisions WHERE kind = ?1 AND ticket_id = ?2 AND at > ?3)",
            params![super::text(&DecisionKind::Owner)?, ticket.0, post.at.0], |row| row.get(0),
        )?;
        if note {
            return Ok(false);
        }
        let questions: Vec<i64> = self
            .events_named(ticket, &[super::workflow_edits::PUSH_HELD])?
            .iter()
            .filter_map(|row| row.payload["question"].as_i64())
            .collect();
        let columns = super::posts::COLUMNS
            .split(", ")
            .map(|c| format!("a.{c}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut statement = self.conn.prepare(&format!(
            "SELECT {columns} FROM posts a JOIN posts q ON q.id = a.topic
             WHERE a.sender = ?1 AND a.kind = 'answer'
             AND (a.at > ?2 OR (a.at = ?2 AND a.id > ?3))
             AND (a.topic = ?4 OR q.ticket = ?5) ORDER BY a.id"
        ))?;
        let later = statement
            .query_map(
                params![super::OWNER, post.at.0, post.id, post.topic, ticket.0],
                super::posts::row_post,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        for other in later {
            let other_question = other.reply_to;
            let approval = self.owner_answer_of(other)?;
            if other_question == post.reply_to
                || !other_question.is_some_and(|q| questions.contains(&q))
                || !approval.approves
                || !approval
                    .post
                    .body
                    .starts_with(&format!("{}. ", super::workflow_question::APPROVE))
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The decisions of `ticket` that count: settled, and an owner answer
    /// recorded in session only while it holds. A recorder-only record is
    /// left out: it gives a job or yardd nothing (D-1452-1). With them, the console
    /// answers that replaced a session answer, so what a reader sees names
    /// the answer that holds. An id minted for a decision post is left out:
    /// the post is the line that carries it.
    pub fn holding_decisions(
        &self,
        ticket: TicketId,
    ) -> Result<(Vec<Decision>, Vec<Post>), StoreError> {
        let mut holding = Vec::new();
        let mut console: Vec<Post> = Vec::new();
        // A decision post's minted id is carried by the post (t-1231).
        let posted = self.posted_decisions(ticket)?;
        for decision in self.decisions(ticket)? {
            if !decision.settled() || posted.contains(&decision.n) {
                continue;
            }
            if matches!(
                decision.kind,
                DecisionKind::Owner | DecisionKind::OwnerSession
            ) {
                let later = self.later_console_answers(&decision)?;
                if !later.is_empty() {
                    for post in later {
                        if !console.iter().any(|seen| seen.id == post.id) {
                            console.push(post);
                        }
                    }
                    continue;
                }
                if decision.kind == DecisionKind::Owner
                    && self.live_said_after(Some(ticket.0), decision.topic, decision.at, true)?
                {
                    continue;
                }
                if decision.kind == DecisionKind::OwnerSession
                    && (self.recorder_only(&decision)? || !self.owner_answer_holds(&decision)?)
                {
                    continue;
                }
            }
            holding.push(decision);
        }
        Ok((holding, console))
    }

    /// Every owner answer on `ticket`, whichever way it came, each with
    /// whether it holds: the console answers to questions that name it, and
    /// the live answers recorded in session. What `yard read --decisions
    /// --ticket` lists beside the ticket's other decisions.
    pub fn ticket_owner_answers(&self, ticket: TicketId) -> Result<TicketOwnerAnswers, StoreError> {
        let columns = super::posts::COLUMNS
            .split(", ")
            .map(|column| format!("a.{column}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut statement = self.conn.prepare(&format!(
            "SELECT {columns} FROM posts a JOIN posts q ON q.id = a.topic
             WHERE a.sender = ?2 AND a.kind = 'answer' AND q.ticket = ?1
             ORDER BY a.id"
        ))?;
        let posts: Vec<Post> = statement
            .query_map(params![ticket.0, super::OWNER], super::posts::row_post)?
            .collect::<Result<_, _>>()?;
        let console = posts
            .into_iter()
            .map(|post| self.owner_answer_of(post))
            .collect::<Result<_, _>>()?;
        let session = self
            .decisions(ticket)?
            .into_iter()
            .filter(|decision| {
                decision.kind == DecisionKind::OwnerSession && decision.retracted_at.is_none()
            })
            .map(|decision| self.session_answer(decision))
            .collect::<Result<_, StoreError>>()?;
        Ok((console, session))
    }

    /// Every owner answer on the topic of post `post`, whoever asked and
    /// whichever role recorded it, each with whether it holds: the console
    /// answers in the topic, and the live answers recorded in session on
    /// it, each of those with when and in which row it was recorded. What
    /// `yard read --decisions --topic` lists.
    pub fn topic_owner_answers(&self, post: i64) -> Result<TopicOwnerAnswers, StoreError> {
        let root = self.topic_root(post)?.id;
        let mut statement = self.conn.prepare(&format!(
            "SELECT {} FROM posts WHERE sender = ?2 AND kind = 'answer' AND topic = ?1
             ORDER BY id",
            super::posts::COLUMNS
        ))?;
        let posts: Vec<Post> = statement
            .query_map(params![root, super::OWNER], super::posts::row_post)?
            .collect::<Result<_, _>>()?;
        let console = posts
            .into_iter()
            .map(|post| self.owner_answer_of(post))
            .collect::<Result<_, _>>()?;
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS}, id FROM decisions
             WHERE kind = 'owner_session' AND retracted_at IS NULL AND topic = ?1
             ORDER BY id"
        ))?;
        let rows: Vec<(Decision, Timestamp, i64)> = statement
            .query_map([root], |row| {
                Ok((row_decision(row)?, Timestamp(row.get(12)?), row.get(15)?))
            })?
            .collect::<Result<_, _>>()?;
        let mut session = Vec::new();
        for (decision, at, id) in rows {
            session.push((self.session_answer(decision)?, (at, id)));
        }
        Ok((console, session))
    }

    /// The live owner answers recorded in session that `name` recorded, or
    /// that answer a question `name` asked, or that are on a ticket `name`
    /// asked about or recorded a decision on, oldest said first, each with
    /// whether it holds.
    pub fn session_answers(&self, name: &str) -> Result<Vec<SessionAnswer>, StoreError> {
        let decisions = self.select_decisions(
            "WHERE kind = 'owner_session' AND retracted_at IS NULL
               AND (recorded_by = ?1
                    OR topic IN (SELECT id FROM posts WHERE sender = ?1)
                    OR ticket_id IN (SELECT ticket FROM posts
                                     WHERE sender = ?1 AND ticket IS NOT NULL)
                    OR ticket_id IN (SELECT ticket_id FROM decisions
                                     WHERE (recorded_by = ?1 OR decided_by = ?1)
                                       AND ticket_id IS NOT NULL))
             ORDER BY said_at, id",
            [name],
        )?;
        decisions
            .into_iter()
            .map(|decision| self.session_answer(decision))
            .collect()
    }

    /// `decision` with its life and its state now.
    pub fn session_answer(&self, decision: Decision) -> Result<SessionAnswer, StoreError> {
        let record = self.session_record(&decision)?;
        let state = self.state_of(&decision, &record)?;
        Ok(SessionAnswer {
            decision,
            record,
            holds: state == super::LifeState::Holds,
            state,
        })
    }

    /// The owner answers recorded in session that are `pending`: each
    /// waits for the owner to confirm it, so each counts in what needs the
    /// owner.
    pub fn pending_answers(&self) -> Result<Vec<SessionAnswer>, StoreError> {
        let waiting = self.select_decisions(
            "WHERE kind = 'owner_session' AND needs_confirm AND retracted_at IS NULL
             ORDER BY at, id",
            [],
        )?;
        let mut pending = Vec::new();
        for decision in waiting {
            let answer = self.session_answer(decision)?;
            if answer.state == super::LifeState::Pending {
                pending.push(answer);
            }
        }
        Ok(pending)
    }

    /// The console's "Answers recorded for you": every owner answer
    /// recorded in session that is `pending` or holds, whatever its age,
    /// and those recorded at or after `since` in any other state, retracted
    /// ones included; newest recorded first, with no cap: a record the
    /// owner can still act on is never left off the list.
    pub fn recorded_answers(&self, since: Timestamp) -> Result<Vec<SessionAnswer>, StoreError> {
        let all = self.select_decisions(
            "WHERE kind = 'owner_session' AND (at >= ?1 OR retracted_at IS NULL)
             ORDER BY at DESC, id DESC",
            [since.0],
        )?;
        let mut live = Vec::new();
        let mut others = Vec::new();
        for decision in all {
            let recent = decision.at.0 >= since.0;
            let answer = self.session_answer(decision)?;
            if matches!(
                answer.state,
                super::LifeState::Pending | super::LifeState::Holds
            ) {
                live.push(answer);
            } else if recent {
                others.push(answer);
            }
        }
        let mut listed: Vec<SessionAnswer> = live.into_iter().chain(others).collect();
        listed.sort_by_key(|answer| std::cmp::Reverse((answer.decision.at.0, answer.record.row)));
        Ok(listed)
    }

    /// Retract the `owner_session` decision `name` for `by` (the owner),
    /// in one transaction: mark it, append `decision.retracted` to its
    /// ticket's record and an audit row, park again with reason
    /// `questions` a ticket it unparked that has not merged and is not
    /// stopped, and alert the role that recorded it.
    pub fn retract_decision(&self, name: &str, by: &str) -> Result<Retraction, StoreError> {
        let tx = self.join()?;
        let decision = self.decision_named(name)?;
        if decision.kind != DecisionKind::OwnerSession {
            return Err(StoreError::OwnerSaid(format!(
                "{name} is not an owner answer recorded in session"
            )));
        }
        if decision.retracted_at.is_some() {
            return Err(StoreError::OwnerSaid(format!(
                "{name} is already retracted"
            )));
        }
        let now = self.now();
        let ticket = decision.ticket.map(|t| t.0);
        let unparked: bool = self.conn.query_row(
            "UPDATE decisions SET retracted_at = ?4, retracted_by = ?5
             WHERE ticket_id IS ?1 AND topic IS ?2 AND n = ?3
             RETURNING unparked",
            params![ticket, decision.topic, decision.n, now.0, by],
            |row| row.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO audit (actor, action, subject, at) VALUES (?1, ?2, ?3, ?4)",
            params![by, DECISION_RETRACTED, name, now.0],
        )?;
        let mut reparked = None;
        if let Some(ticket) = decision.ticket {
            let has_ruling: bool = self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM events INDEXED BY events_ticket_name
                 WHERE ticket_id = ?1 AND name = ?2 AND json_extract(payload, '$.ruling') = ?3)",
                params![ticket.0, crate::values::constants::UNPARKED, name],
                |row| row.get(0),
            )?;
            let unparked = unparked || has_ruling;
            let merged = self
                .events_named(ticket, &["merge.done"])?
                .iter()
                .any(|row| matches!(Event::from_row(row), Ok(Event::Merged { .. })));
            let stopped = self
                .lenient(ticket)?
                .record
                .is_some_and(|last| crate::values::constants::STOPS.contains(&last.name.as_str()));
            let open = self.ticket(ticket)?.state == super::TicketState::Open;
            self.append_event(
                ticket,
                DECISION_RETRACTED,
                &json!({ "by": by, "decision": name }),
            )?;
            if unparked && !merged && !stopped && open {
                let report = ParkReport {
                    step: Step::Questions,
                    reason: ParkReason::Questions,
                    seen: format!("the owner retracted {name}, which unparked it"),
                    logs: Vec::new(),
                };
                let repo = self.ticket(ticket)?.repo;
                let (event, park) = Event::Parked(self.hinted(&repo, report)).to_row()?;
                self.append_event(ticket, &event, &park)?;
                reparked = Some(ticket);
            }
        }
        let recorder = decision.recorded_by.clone().unwrap_or_default();
        let parked = match reparked {
            Some(ticket) => format!(" {ticket} is parked again on questions."),
            None => String::new(),
        };
        let answer = if self.recorder_only(&decision)? {
            format!("The owner retracted {name}, recorded by you. Read the record for the answer.")
        } else {
            format!(
                "The owner retracted {name}, recorded by you as their answer: \"{}\".",
                decision.text
            )
        };
        self.new_post_headed(
            &NewPost {
                sender: YARDD.to_string(),
                addressee: Some(recorder),
                kind: PostKind::Alert,
                ticket: decision.ticket,
                reply_to: None,
                body: format!(
                    "{answer} It no longer counts. What was done under it is not undone.{parked}"
                ),
            },
            &[],
            RETRACTED_HEADLINE,
        )?;
        if let Some(topic) = decision.topic {
            let root = self.post(topic)?;
            let body = format!(
                "You retracted the answer {} recorded",
                decision.recorded_by.as_deref().unwrap_or_default()
            );
            self.topic_event(&root, None, body)?;
        }
        let decision = self.decision_named(name)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(Retraction { decision, reparked })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::store::testing::{store, ticket};

    #[test]
    fn said_at_takes_rfc_3339_with_an_offset_or_unix_milliseconds() {
        let at = |text| parse_said_at(text).map(|at| at.0);
        assert_eq!(at("1970-01-01T00:00:01Z"), Ok(1_000));
        assert_eq!(at("1970-01-01T00:00:01.25z"), Ok(1_250));
        assert_eq!(at("1970-01-01T01:00:00+01:00"), Ok(0));
        assert_eq!(at("1969-12-31T19:00:00-05:00"), Ok(0));
        assert_eq!(at("2026-12-03T14:05:00Z"), Ok(1_796_306_700_000));
        assert_eq!(at("1796306700000"), Ok(1_796_306_700_000));
        for refused in [
            "2026-12-03T14:05:00",
            "2026-12-03 14:05",
            "5 minutes ago",
            "-5m",
            "now",
            "",
            "2026-13-03T14:05:00Z",
            "2026-12-03T14:05:00+5",
            "2026-12-03T14:05:00.Z",
        ] {
            assert!(parse_said_at(refused).is_err(), "{refused} was taken");
        }
    }

    fn said<'a>(ticket: Option<TicketId>, topic: Option<i64>, at: Timestamp) -> OwnerSaid<'a> {
        OwnerSaid {
            ticket,
            topic,
            text: "Yes, install it.",
            recorded_by: "surveyor",
            said_at: at,
        }
    }

    #[test]
    fn a_record_said_more_than_a_minute_ahead_is_refused_and_one_just_ahead_is_not() {
        let (store, _clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let ahead = |ms| Timestamp(store.now().0 + ms);
        let refused = store.record_owner_said(&said(Some(id), None, ahead(SAID_AT_SLACK_MS + 1)));
        assert!(matches!(refused, Err(StoreError::OwnerSaid(_))));
        assert!(store.decisions(id).unwrap().is_empty());
        let taken = store
            .record_owner_said(&said(Some(id), None, ahead(30_000)))
            .unwrap();
        assert_eq!(taken.kind, DecisionKind::OwnerSession);
        assert_eq!(taken.recorded_by.as_deref(), Some("surveyor"));
    }

    /// A record that counts at once is in Settings and on its thread's
    /// event line: it writes the owner no post, and its own thread does not
    /// subscribe them (D-1451-1).
    #[test]
    fn a_record_that_counts_at_once_gives_the_owner_no_post_or_thread() {
        let (store, _clock) = store();
        let terms = crate::store::Terms {
            title: Some("Install it"),
            ..Default::default()
        };
        let decision = store
            .record_owner_said_with(&said(None, None, store.now()), &terms)
            .unwrap();
        let root = decision.topic.unwrap();
        let to_owner: Vec<String> = store
            .posts_since(Timestamp(0))
            .unwrap()
            .into_iter()
            .filter(|p| p.kind == PostKind::Post && p.addressee == "owner")
            .map(|p| p.body)
            .collect();
        let subscribed = store.is_subscribed(root, "owner").unwrap();
        assert!(
            to_owner.is_empty() && !subscribed,
            "posts to the owner: {to_owner:?}; subscribed: {subscribed}"
        );
    }

    /// Retracting or ending a record in its own thread leaves the owner out
    /// of it; a later post that tags them subscribes and reaches them.
    #[test]
    fn an_owners_retract_or_end_subscribes_no_one_and_a_tag_does() {
        let (store, _clock) = store();
        let record = |title| {
            let terms = crate::store::Terms {
                title: Some(title),
                ..Default::default()
            };
            store
                .record_owner_said_with(&said(None, None, store.now()), &terms)
                .unwrap()
        };
        let (retracted, ended) = (record("Retracted"), record("Ended"));
        store.retract_decision(&retracted.name(), "owner").unwrap();
        store.end_decision(&ended.name(), "owner", "done").unwrap();
        for root in [retracted.topic.unwrap(), ended.topic.unwrap()] {
            assert!(!store.is_subscribed(root, "owner").unwrap());
        }
        let root = retracted.topic.unwrap();
        store
            .new_post_tagged(
                &NewPost {
                    sender: "surveyor".into(),
                    addressee: None,
                    kind: PostKind::Post,
                    ticket: None,
                    reply_to: Some(root),
                    body: "Which box?".into(),
                },
                &["owner".to_string()],
            )
            .unwrap();
        assert!(store.is_subscribed(root, "owner").unwrap());
    }

    /// A record with its own thread that waits to be confirmed subscribes
    /// the owner to it.
    #[test]
    fn a_pending_record_subscribes_the_owner_to_its_thread() {
        let (store, _clock) = store();
        let terms = crate::store::Terms {
            title: Some("Old backups"),
            keep_list: Some(crate::store::KeepItem::Deletion),
            for_roles: vec!["flywheel".into()],
            ..Default::default()
        };
        let decision = store
            .record_owner_said_with(&said(None, None, store.now()), &terms)
            .unwrap();
        assert!(
            store
                .is_subscribed(decision.topic.unwrap(), "owner")
                .unwrap()
        );
    }

    /// A record that waits to be confirmed is its confirm card in Needs
    /// you, so no report says beside it that it counts.
    #[test]
    fn a_pending_record_writes_no_report_post() {
        let (store, _clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let asked = question(&store, Some(id));
        store
            .record_owner_said(&said(Some(id), Some(asked), store.now()))
            .unwrap();
        assert_eq!(store.pending_answers().unwrap().len(), 1);
        let reports: Vec<String> = store
            .posts_since(Timestamp(0))
            .unwrap()
            .into_iter()
            .filter(|p| p.kind == PostKind::Post)
            .map(|p| p.body)
            .collect();
        assert!(reports.is_empty(), "{reports:?}");
    }

    /// A question from switchyard to the owner, on `ticket`, and its id.
    fn question(store: &Store, ticket: Option<TicketId>) -> i64 {
        let body = r#"{"topic": "t", "keep_list": true, "title": "May I?", "context": [], "options": [{"key": "A", "label": "Yes", "recommended": true, "for": [], "against": []}], "recommendation": "A."}"#;
        store
            .new_post(&NewPost {
                sender: "switchyard".into(),
                addressee: Some("owner".into()),
                kind: PostKind::Question,
                ticket,
                reply_to: None,
                body: body.into(),
            })
            .unwrap()
            .id
    }

    fn console_answer(store: &Store, question: i64) {
        store
            .new_post(&NewPost {
                sender: "owner".into(),
                addressee: None,
                kind: PostKind::Answer,
                ticket: None,
                reply_to: Some(question),
                body: "A. Yes".into(),
            })
            .unwrap();
    }

    #[test]
    fn console_answer_holding_cost_ignores_unrelated_decisions() {
        fn cost(history: i64) -> (usize, usize) {
            let (mut store, _) = store();
            let current = ticket(&store, "current", &[]).id;
            let other = ticket(&store, "other", &[]).id;
            let asked = question(&store, Some(current));
            console_answer(&store, asked);
            let post = store
                .topic(asked)
                .unwrap()
                .replies
                .into_iter()
                .find(|post| post.kind == PostKind::Answer)
                .unwrap();
            store
                .conn
                .execute(
                    "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<?1)
                 INSERT INTO decisions (ticket_id,n,kind,text,at,recorded_by,said_at,life)
                 SELECT ?2,x,'owner_session','Yes',5000,'surveyor',5000,'once' FROM n",
                    params![history, other.0],
                )
                .unwrap();
            let work = crate::store::testing::count_work(&mut store);
            assert!(store.console_answer_holds(&post).unwrap());
            work.taken()
        }
        let small = cost(1_000);
        let large = cost(10_000);
        eprintln!("console answer work: {small:?} -> {large:?}");
        assert_eq!(small.0, large.0);
        assert!(
            large.1 <= small.1 * 12 / 10 + 1,
            "small={small:?}, large={large:?}"
        );
    }

    /// Between a console answer and one recorded in session on one subject,
    /// the one the owner said later holds: a record said after the console
    /// answer holds over it, and the console answer holds over one said
    /// before it, even when that one is recorded after it.
    #[test]
    fn the_answer_the_owner_said_later_holds() {
        let (store, clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let start = store.now();
        clock.advance(Duration::from_secs(60));
        let asked = question(&store, Some(id));
        console_answer(&store, asked);
        clock.advance(Duration::from_secs(60));

        // Said before the console answer, recorded after it: replaced.
        let earlier = store
            .record_owner_said(&said(None, Some(asked), start))
            .unwrap();
        assert_eq!(
            earlier.ticket,
            Some(id),
            "the topic's question names the ticket"
        );
        assert!(!store.owner_answer_holds(&earlier).unwrap());

        // Said after the console answer, on the ticket the question names.
        let later = store
            .record_owner_said(&said(Some(id), None, store.now()))
            .unwrap();
        assert!(store.owner_answer_holds(&later).unwrap());

        let answers = store.session_answers("surveyor").unwrap();
        let holds: Vec<_> = answers
            .iter()
            .map(|a| (a.decision.name(), a.holds))
            .collect();
        assert_eq!(holds, [("D-1-1".into(), false), ("D-1-2".into(), true)]);
    }

    /// The `event` posts in the topic of `root`, as their bodies.
    fn events_in(store: &Store, root: i64) -> Vec<String> {
        let topic = store.topic(root).unwrap();
        let posts = topic.replies.into_iter();
        posts
            .filter(|post| post.kind == PostKind::Event)
            .map(|post| {
                assert_eq!((post.sender.as_str(), post.topic), (YARDD, Some(root)));
                post.body
            })
            .collect()
    }

    /// A record with a topic writes an `event` there that makes no one owe;
    /// one without a topic writes none anywhere. A retraction writes its own.
    #[test]
    fn a_record_with_a_topic_and_its_retraction_each_write_an_event_in_it() {
        let (store, _clock) = store();
        let id = ticket(&store, "one", &[]).id;
        store
            .record_owner_said(&said(Some(id), None, store.now()))
            .unwrap();
        let none = store.posts_since(Timestamp(0)).unwrap();
        assert!(
            none.iter().all(|post| post.kind != PostKind::Event),
            "{none:?}"
        );

        let asked = question(&store, Some(id));
        let waits = store
            .topic(asked)
            .unwrap()
            .needs("owner")
            .map(|post| post.id);
        let decision = store
            .record_owner_said(&said(None, Some(asked), store.now()))
            .unwrap();
        assert_eq!(
            events_in(&store, asked),
            ["surveyor recorded your answer: \"Yes, install it.\""]
        );
        assert_eq!(
            store
                .topic(asked)
                .unwrap()
                .needs("owner")
                .map(|post| post.id),
            waits
        );

        store.retract_decision(&decision.name(), "owner").unwrap();
        assert_eq!(
            events_in(&store, asked)[1..],
            ["You retracted the answer surveyor recorded"]
        );
        assert_eq!(
            store
                .topic(asked)
                .unwrap()
                .needs("owner")
                .map(|post| post.id),
            waits
        );
    }

    /// `yard answer --owner-said` with a topic writes the same `event`.
    #[test]
    fn an_answer_recorded_with_a_topic_writes_the_event_too() {
        let (store, _clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let asked = question(&store, Some(id));
        let park = json!({"step": "questions", "reason": "questions", "seen": "q", "logs": []});
        store.append_event(id, "parked", &park).unwrap();
        let mut words = said(Some(id), Some(asked), store.now());
        words.recorded_by = "flywheel";
        store
            .record_owner_answer(&words, |_| Ok(vec![]), |_| vec![])
            .unwrap();
        assert_eq!(
            events_in(&store, asked),
            ["flywheel recorded your answer: \"Yes, install it.\""]
        );
    }

    /// A record on a topic that names no ticket is named by the topic.
    #[test]
    fn a_record_on_a_topic_with_no_ticket_is_named_by_the_topic() {
        let (store, _clock) = store();
        let asked = question(&store, None);
        let decision = store
            .record_owner_said(&said(None, Some(asked), store.now()))
            .unwrap();
        assert_eq!(decision.name(), format!("D-P{asked}-1"));
        assert_eq!(store.decision_named(&decision.name()).unwrap(), decision);
        let refused = store.record_owner_said(&said(None, None, store.now()));
        assert!(matches!(refused, Err(StoreError::OwnerSaid(_))));
    }

    /// A retraction stops the record counting, drops it from the live set,
    /// appends `decision.retracted`, parks again the ticket it unparked and
    /// alerts the role that recorded it.
    #[test]
    fn a_retraction_parks_again_what_the_record_unparked_and_tells_the_role() {
        let (store, _clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let park = json!({"step": "questions", "reason": "questions", "seen": "q", "logs": []});
        store.append_event(id, "parked", &park).unwrap();
        let unparked = || vec![("unparked".to_string(), json!({ "by": "surveyor" }))];
        let decision = store
            .record_owner_answer(
                &said(Some(id), None, store.now()),
                |_| Ok(vec![]),
                |_| unparked(),
            )
            .unwrap();
        assert!(decision.settled());
        assert_eq!(store.session_answers("surveyor").unwrap().len(), 1);

        let retraction = store.retract_decision(&decision.name(), "owner").unwrap();
        assert_eq!(retraction.reparked, Some(id));
        assert!(!retraction.decision.settled());
        assert!(store.session_answers("surveyor").unwrap().is_empty());
        let names: Vec<_> = store
            .events(id)
            .unwrap()
            .into_iter()
            .map(|r| r.name)
            .collect();
        assert_eq!(names[names.len() - 2..], ["decision.retracted", "parked"]);
        let last = super::super::last_record(&store.events(id).unwrap())
            .cloned()
            .unwrap();
        assert_eq!(last.payload["reason"], "questions");
        let alert = store
            .posts_since(Timestamp(0))
            .unwrap()
            .into_iter()
            .find(|p| p.kind == PostKind::Alert)
            .unwrap();
        assert_eq!(
            (alert.sender.as_str(), alert.addressee.as_str()),
            (YARDD, "surveyor")
        );
        assert!(alert.body.contains(&decision.name()) && alert.body.contains("Yes, install it."));

        let again = store.retract_decision(&decision.name(), "owner");
        assert!(matches!(again, Err(StoreError::OwnerSaid(_))));
        let role = store
            .record_decision(id, DecisionKind::Role, "x", None, None, None)
            .unwrap();
        assert!(store.retract_decision(&role.name(), "owner").is_err());
    }

    /// The park a retraction writes is built like every park: the repo's
    /// hints whose pattern is in its text are added.
    #[test]
    fn a_retraction_park_gets_the_hints_its_text_matches() {
        let (store, _clock) = store();
        let hint = crate::values::environment_hint::EnvironmentHint {
            pattern: "retracted".to_string(),
            hint: "ask the owner what changed".to_string(),
        };
        let store = store.with_hint_inputs([("example/widgets".to_string(), vec![hint])].into());
        let id = ticket(&store, "one", &[]).id;
        let park = json!({"step": "questions", "reason": "questions", "seen": "q", "logs": []});
        store.append_event(id, "parked", &park).unwrap();
        let decision = store
            .record_owner_answer(
                &said(Some(id), None, store.now()),
                |_| Ok(vec![]),
                |_| vec![("unparked".to_string(), json!({ "by": "surveyor" }))],
            )
            .unwrap();
        store.retract_decision(&decision.name(), "owner").unwrap();
        let last = super::super::last_record(&store.events(id).unwrap())
            .cloned()
            .unwrap();
        let seen = last.payload["seen"].as_str().unwrap();
        assert!(
            seen.ends_with("which unparked it\nask the owner what changed"),
            "{seen}"
        );
    }

    /// A record that did not unpark its ticket, or whose ticket merged,
    /// parks nothing when retracted.
    #[test]
    fn a_retraction_parks_nothing_it_did_not_unpark() {
        let (store, _clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let decision = store
            .record_owner_said(&said(Some(id), None, store.now()))
            .unwrap();
        let retraction = store.retract_decision(&decision.name(), "owner").unwrap();
        assert_eq!(retraction.reparked, None);
        let last = store.events(id).unwrap().pop().unwrap();
        assert_eq!(last.name, DECISION_RETRACTED);
    }

    /// A day the month does not have is refused, not carried into the next
    /// month; a leap day is taken in a leap year only.
    #[test]
    fn said_at_refuses_a_day_the_month_does_not_have() {
        for refused in [
            "2026-02-31T00:00:00Z",
            "2026-02-29T00:00:00Z",
            "2026-04-31T00:00:00Z",
            "2100-02-29T00:00:00Z",
        ] {
            assert!(parse_said_at(refused).is_err(), "{refused} was taken");
        }
        for taken in ["2028-02-29T00:00:00Z", "2026-01-31T00:00:00Z"] {
            assert!(parse_said_at(taken).is_ok(), "{taken} was refused");
        }
    }

    /// The words are stored and listed exactly as given.
    #[test]
    fn the_owners_words_are_kept_exactly() {
        let (store, _clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let mut words = said(Some(id), None, store.now());
        words.text = "  Yes, install it.\n";
        let decision = store.record_owner_said(&words).unwrap();
        assert_eq!(decision.text, "  Yes, install it.\n");
        assert_eq!(store.decisions(id).unwrap()[0].text, decision.text);
        let listed = store.recorded_answers(Timestamp(0)).unwrap();
        assert_eq!(listed[0].decision.text, decision.text);
        words.text = " \n";
        assert!(store.record_owner_said(&words).is_err());
    }

    /// A retraction written while the ticket is already parked on its
    /// questions leaves that park the last record, so an answer is taken.
    #[test]
    fn a_retraction_leaves_an_existing_park_the_last_record() {
        let (mut store, _clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let park = json!({"step": "questions", "reason": "questions", "seen": "q", "logs": []});
        store.append_event(id, "parked", &park).unwrap();
        let decision = store
            .record_owner_said(&said(Some(id), None, store.now()))
            .unwrap();
        for _ in 0..100 {
            store.append_event(id, "ticket.notes", &json!({})).unwrap();
        }
        let operation = crate::store::testing::count_operation(&mut store);
        let retraction = store.retract_decision(&decision.name(), "owner").unwrap();
        assert!(operation.taken().event_rows < 10);
        assert_eq!(retraction.reparked, None);
        let rows = store.events(id).unwrap();
        assert_eq!(rows.last().unwrap().name, DECISION_RETRACTED);
        assert_eq!(super::super::last_record(&rows).unwrap().name, "parked");
    }

    /// A bare unpark names no retracted decision, and none an owner answer
    /// said later replaced, as its ruling.
    #[test]
    fn a_bare_unpark_names_no_retracted_or_replaced_ruling() {
        let (store, clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let park = json!({"step": "fix", "reason": "ci_failed", "seen": "", "logs": []});
        store.append_event(id, "parked", &park).unwrap();
        let start = store.now();
        clock.advance(Duration::from_secs(1));
        let kept = store
            .record_decision(
                id,
                DecisionKind::Role,
                "Keep.",
                None,
                Some("surveyor"),
                None,
            )
            .unwrap();
        let only = store
            .record_owner_said(&said(Some(id), None, start))
            .unwrap();
        store.retract_decision(&only.name(), "owner").unwrap();
        let row = store
            .unpark_why(id, "surveyor", false, Some("r"), || Ok(()))
            .unwrap();
        assert_eq!(row.payload["ruling"], kept.name().as_str());

        // An earlier record replaced by a later one: the later is the ruling.
        store.append_event(id, "parked", &park).unwrap();
        clock.advance(Duration::from_secs(1));
        let first = store
            .record_owner_said(&said(Some(id), None, store.now()))
            .unwrap();
        clock.advance(Duration::from_secs(1));
        let second = store
            .record_owner_said(&said(Some(id), None, store.now()))
            .unwrap();
        store.retract_decision(&second.name(), "owner").unwrap();
        let row = store
            .unpark_why(id, "surveyor", false, Some("r"), || Ok(()))
            .unwrap();
        assert_eq!(row.payload["ruling"], first.name().as_str());

        // A newer record said earlier than an older one is replaced by it.
        store.append_event(id, "parked", &park).unwrap();
        clock.advance(Duration::from_secs(1));
        let said_later = store
            .record_owner_said(&said(Some(id), None, store.now()))
            .unwrap();
        store
            .record_owner_said(&said(Some(id), None, start))
            .unwrap();
        let row = store
            .unpark_why(id, "surveyor", false, Some("r"), || Ok(()))
            .unwrap();
        assert_eq!(row.payload["ruling"], said_later.name().as_str());
    }

    #[test]
    fn a_later_recorder_only_answer_replaces_an_owner_note() {
        let (store, clock) = store();
        let id = ticket(&store, "one", &[]).id;
        store
            .record_decision(
                id,
                DecisionKind::Owner,
                "Approve the action",
                None,
                None,
                None,
            )
            .unwrap();
        clock.advance(Duration::from_secs(1));
        let terms = super::super::Terms {
            keep_list: Some(super::super::KeepItem::Credentials),
            ..Default::default()
        };
        let withdrawal = store
            .record_owner_said_with(&said(Some(id), None, store.now()), &terms)
            .unwrap();
        let (held, console) = store.holding_decisions(id).unwrap();
        assert!(held.is_empty(), "{held:?}");
        assert!(console.is_empty());
        store.retract_decision(&withdrawal.name(), "owner").unwrap();
        let (held, _) = store.holding_decisions(id).unwrap();
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].text, "Approve the action");
    }

    #[test]
    fn a_later_console_answer_replaces_an_owner_note() {
        let (store, clock) = store();
        let id = ticket(&store, "one", &[]).id;
        store
            .record_decision(
                id,
                DecisionKind::Owner,
                "Approve the action",
                None,
                None,
                None,
            )
            .unwrap();
        clock.advance(Duration::from_secs(60));
        let asked = question(&store, Some(id));
        console_answer(&store, asked);
        let (held, console) = store.holding_decisions(id).unwrap();
        assert!(held.is_empty(), "{held:?}");
        assert_eq!(console.len(), 1);
        assert_eq!(console[0].sender, "owner");
    }

    /// When a console answer replaces an answer in session, the amendments
    /// carry the console answer; when a later answer in session replaces
    /// the console answer, they carry that and not the console answer. The
    /// reads mark which holds.
    #[test]
    fn the_answer_that_holds_is_the_one_carried_and_marked() {
        let (store, clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let session = store
            .record_owner_said(&said(Some(id), None, store.now()))
            .unwrap();
        clock.advance(Duration::from_secs(60));
        let asked = question(&store, Some(id));
        console_answer(&store, asked);
        let (held, console) = store.holding_decisions(id).unwrap();
        assert!(held.is_empty(), "{held:?}");
        assert_eq!(console.len(), 1);
        assert!(store.console_answer_holds(&console[0]).unwrap());
        assert!(!store.owner_answer_holds(&session).unwrap());

        clock.advance(Duration::from_secs(60));
        let later = store
            .record_owner_said(&said(Some(id), None, store.now()))
            .unwrap();
        let (held, console) = store.holding_decisions(id).unwrap();
        assert_eq!(
            held.iter().map(Decision::name).collect::<Vec<_>>(),
            [later.name()]
        );
        assert!(console.is_empty());
        let answers = store.owner_answers("switchyard").unwrap();
        assert_eq!(answers.len(), 1);
        assert!(!answers[0].holds);
        assert!(!store.console_answer_holds(&answers[0].post).unwrap());
    }

    /// Two console answers that disagree on one subject, a topic or a
    /// ticket: the later holds and the earlier is replaced.
    #[test]
    fn of_two_console_answers_on_one_subject_the_later_holds() {
        let (store, clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let first_question = question(&store, Some(id));
        let second_question = question(&store, Some(id));
        console_answer(&store, second_question);
        clock.advance(Duration::from_secs(60));
        console_answer(&store, first_question);
        let (console, _) = store.ticket_owner_answers(id).unwrap();
        let holds: Vec<bool> = console.iter().map(|answer| answer.holds).collect();
        assert_eq!(holds, [false, true], "two questions on one ticket");

        // Two answers in one topic: the root question's answer, later, holds.
        let root = question(&store, None);
        // A question inside a thread, as one written before t-695 stands.
        let nested = store
            .insert_old_post(&NewPost {
                sender: "surveyor".into(),
                addressee: Some("owner".into()),
                kind: PostKind::Question,
                ticket: None,
                reply_to: Some(root),
                body: store.post(root).unwrap().body,
            })
            .unwrap()
            .id;
        console_answer(&store, nested);
        clock.advance(Duration::from_secs(60));
        console_answer(&store, root);
        let (console, _) = store.topic_owner_answers(root).unwrap();
        let holds: Vec<bool> = console.iter().map(|answer| answer.holds).collect();
        assert_eq!(holds, [false, true], "nested question and its root");
    }

    /// The owner's note on a console unpark is an owner answer said when it
    /// was recorded: it replaces an earlier answer in session on its ticket.
    #[test]
    fn an_owner_note_on_an_unpark_replaces_an_earlier_answer_in_session() {
        let (store, clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let park = json!({"step": "fix", "reason": "ci_failed", "seen": "", "logs": []});
        store.append_event(id, "parked", &park).unwrap();
        let session = store
            .record_owner_said(&said(Some(id), None, store.now()))
            .unwrap();
        assert!(store.owner_answer_holds(&session).unwrap());
        clock.advance(Duration::from_secs(60));
        store
            .unpark_with_ruling(
                id,
                DecisionKind::Owner,
                "owner",
                "No, stop.",
                None,
                None,
                false,
                None,
                || Ok(()),
            )
            .unwrap();
        assert!(!store.owner_answer_holds(&session).unwrap());
    }

    /// A role that asked about a ticket reads an answer another role
    /// recorded on it, by its own name.
    #[test]
    fn a_role_reads_a_reversal_another_role_recorded_on_its_ticket() {
        let (store, _clock) = store();
        let id = ticket(&store, "one", &[]).id;
        question(&store, Some(id));
        let mut words = said(Some(id), None, store.now());
        words.recorded_by = "flywheel";
        store.record_owner_said(&words).unwrap();
        let seen = store.session_answers("switchyard").unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].decision.recorded_by.as_deref(), Some("flywheel"));
        assert!(store.session_answers("coordinator").unwrap().is_empty());
    }
}
