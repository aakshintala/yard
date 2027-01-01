//! The stand-up and the ledger (`docs/design/roles.md`, section 4; ticket
//! R20). An `improve` run's lesson commands are proposed changes
//! (`lesson_changes`), applied at the stand-up's close when no objection
//! stands, or at the run's end when fewer than two roles are moved. The
//! `improve` runs queued at one tick are one stand-up; when they have all
//! ended, or 60 minutes after they were queued, `yardd` opens its topic,
//! starts each role but the chair on it, then the chair; a chair with
//! `activations = false` is a session, asked by a post in the topic and
//! alerted once when it leaves the topic open (t-1201). `OBJECTION <id>`
//! and `WITHDRAWN <id>` in the topic are recorded here, and so is the one
//! exchange an objection starts. The ledger keeps each change with the
//! figure it should move and whether it did.
//!
//! Holds: An `improve` run's lesson commands held as proposed changes
//! (`LC-<n>`), `OBJECTION` and `WITHDRAWN` and the one exchange, the close that
//! applies or drops, the ledger (`LE-<n>`) and its figures.
//!
//! Edit it for: The stand-up's and the ledger's records
//! (`docs/design/roles.md`, section 4).

use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use super::commitments::YARDD;
use super::lessons::{Scope, check_lesson_text};
use super::posts::{OWNER, check_sender};
use super::{
    Activation, Lesson, LessonKind, NewLesson, NewPost, Post, PostKind, Store, StoreError, Subject,
    SubjectKind, TEXT_MAX_BYTES, Topic, text,
};
use crate::values::ids::{TicketId, Timestamp};

const MINUTE_MS: i64 = 60 * 1000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const DAY_MS: i64 = 24 * HOUR_MS;

/// Minutes after the `improve` runs were queued that the stand-up opens
/// though some have not ended.
pub const OPEN_AFTER_MINUTES: i64 = 60;
/// The chair's summary to the owner is at most this many bytes.
pub const SUMMARY_MAX_BYTES: usize = 1500;
/// The day's figures in the root are cut at this many bytes.
pub const FIGURES_MAX_BYTES: usize = 2000;
/// A ledger entry's default `check_after`, in days.
pub const CHECK_AFTER_DAYS: i64 = 7;

/// The figures a ledger measure may name for one role (D-212-1): those
/// `yard activation cost` prints, then those its `--quality` form prints.
pub const ROLE_FIGURES: [&str; 22] = [
    "activations",
    "tokens_in",
    "cache_read",
    "cache_write",
    "tokens_out",
    "wall_ms",
    "cost",
    "unprompted_notes",
    "misses_by_self",
    "misses_by_others",
    "journal_lines",
    "journal_lines_per_activation",
    "activations_without_journal",
    "lookup_searches",
    "lookup_queries",
    "lookups_found_nothing",
    "session_shows",
    "long_sessions",
    "review_rounds_after_ruling",
    "replaced_within_7_days",
    "replaced_by_self",
    "replaced_by_owner",
];

/// Of [`ROLE_FIGURES`], those `yard activation cost` prints: the root's
/// day's figures.
const COST_FIGURES: usize = 18;

/// The figures a ledger measure may name for one repo (D-212-1).
pub const REPO_FIGURES: [&str; 3] = [
    "median_review_rounds",
    "median_claim_to_merge_hours",
    "parks_per_day",
];

/// What a lesson change does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeOp {
    Add,
    Rescope,
    Retire,
}

/// A lesson command an `improve` run gave, held as a proposal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProposedLesson {
    Add(NewLesson),
    Rescope {
        id: i64,
        scopes: Vec<String>,
        evidence: String,
    },
    Retire {
        id: i64,
        why: String,
        evidence: Option<String>,
    },
}

/// A `lesson_changes` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LessonChange {
    /// Shown as `LC-<id>`.
    pub id: i64,
    pub standup: Option<i64>,
    pub role: String,
    pub op: ChangeOp,
    /// The lesson a rescope or retire changes, or the one an add replaces.
    pub lesson: Option<i64>,
    pub args: serde_json::Value,
    pub evidence: Option<String>,
    /// `proposed`, `applied` or `dropped`.
    pub state: String,
    pub activation: i64,
    pub at: Timestamp,
    /// The lesson the apply wrote, or the one it retired.
    pub result: Option<i64>,
    pub closed_at: Option<Timestamp>,
    /// Why it was dropped.
    pub why: Option<String>,
}

impl LessonChange {
    /// `LC-<id>`.
    pub fn name(&self) -> String {
        format!("LC-{}", self.id)
    }

    /// One line: what it changes, with its evidence.
    pub fn describe(&self) -> String {
        let args = &self.args;
        let words = |key: &str| -> String {
            args[key]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.as_str())
                        .collect::<Vec<_>>()
                        .join(",")
                })
                .unwrap_or_default()
        };
        let what = match self.op {
            ChangeOp::Add => {
                let replaces = self
                    .lesson
                    .map_or(String::new(), |id| format!(", replacing L-{id}"));
                format!(
                    "add a {} lesson, scope {}{replaces}: \"{}\"",
                    args["kind"].as_str().unwrap_or_default(),
                    words("scopes"),
                    args["text"].as_str().unwrap_or_default()
                )
            }
            ChangeOp::Rescope => format!(
                "rescope L-{} to {}",
                self.lesson.unwrap_or_default(),
                words("scopes")
            ),
            ChangeOp::Retire => format!(
                "retire L-{}: \"{}\"",
                self.lesson.unwrap_or_default(),
                args["why"].as_str().unwrap_or_default()
            ),
        };
        let evidence = self
            .evidence
            .as_deref()
            .map_or(String::new(), |evidence| format!("; evidence {evidence}"));
        format!("{} {} {what}{evidence}", self.name(), self.role)
    }
}

const CHANGE_COLUMNS: &str = "id, standup, role, op, lesson, args, evidence, state, activation, \
     at, result, closed_at, why";

fn row_change(row: &Row<'_>) -> rusqlite::Result<LessonChange> {
    let op: String = row.get(3)?;
    let args: String = row.get(5)?;
    let at = |index: usize| -> rusqlite::Result<Option<Timestamp>> {
        Ok(row.get::<_, Option<i64>>(index)?.map(Timestamp))
    };
    Ok(LessonChange {
        id: row.get(0)?,
        standup: row.get(1)?,
        role: row.get(2)?,
        op: match op.as_str() {
            "add" => ChangeOp::Add,
            "rescope" => ChangeOp::Rescope,
            _ => ChangeOp::Retire,
        },
        lesson: row.get(4)?,
        args: serde_json::from_str(&args).unwrap_or_default(),
        evidence: row.get(6)?,
        state: row.get(7)?,
        activation: row.get(8)?,
        at: Timestamp(row.get(9)?),
        result: row.get(10)?,
        closed_at: at(11)?,
        why: row.get(12)?,
    })
}

/// A `ledger` row.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LedgerEntry {
    /// Shown as `LE-<id>`.
    pub id: i64,
    pub standup: i64,
    pub change: String,
    pub lesson_change: Option<i64>,
    pub by: String,
    pub evidence: Option<String>,
    pub state: String,
    pub measure: Option<String>,
    pub role: Option<String>,
    pub repo: Option<String>,
    pub reason: Option<String>,
    pub value_then: Option<f64>,
    pub events_then: Option<i64>,
    pub measured_at: Option<Timestamp>,
    /// Days.
    pub check_after: i64,
    pub due_at: Option<Timestamp>,
    pub outcome: Option<String>,
    pub outcome_at: Option<Timestamp>,
    pub note: Option<String>,
    pub at: Timestamp,
}

// A figure is read from SQLite, which stores no NaN.
impl Eq for LedgerEntry {}

impl LedgerEntry {
    /// `LE-<id>`.
    pub fn name(&self) -> String {
        format!("LE-{}", self.id)
    }

    /// What the measure is of: the figure, for whom, and the reason.
    pub fn figure_words(&self) -> String {
        let Some(measure) = &self.measure else {
            return "no measure".to_string();
        };
        let of = match (&self.repo, &self.role) {
            (Some(repo), _) => format!(" of {repo}"),
            (None, Some(role)) => format!(" of {role}"),
            _ => String::new(),
        };
        let reason = self
            .reason
            .as_deref()
            .map_or(String::new(), |reason| format!(", reason {reason}"));
        format!("{measure}{of}{reason}")
    }
}

const LEDGER_COLUMNS: &str = "id, standup, change, lesson_change, by, evidence, state, measure, \
     role, repo, reason, value_then, events_then, measured_at, check_after, due_at, outcome, \
     outcome_at, note, at";

fn row_entry(row: &Row<'_>) -> rusqlite::Result<LedgerEntry> {
    let at = |index: usize| -> rusqlite::Result<Option<Timestamp>> {
        Ok(row.get::<_, Option<i64>>(index)?.map(Timestamp))
    };
    Ok(LedgerEntry {
        id: row.get(0)?,
        standup: row.get(1)?,
        change: row.get(2)?,
        lesson_change: row.get(3)?,
        by: row.get(4)?,
        evidence: row.get(5)?,
        state: row.get(6)?,
        measure: row.get(7)?,
        role: row.get(8)?,
        repo: row.get(9)?,
        reason: row.get(10)?,
        value_then: row.get(11)?,
        events_then: row.get(12)?,
        measured_at: at(13)?,
        check_after: row.get(14)?,
        due_at: at(15)?,
        outcome: row.get(16)?,
        outcome_at: at(17)?,
        note: row.get(18)?,
        at: Timestamp(row.get(19)?),
    })
}

/// What a figure is measured for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FigureOf {
    pub role: Option<String>,
    pub repo: Option<String>,
    /// For `parks_per_day`: one park reason; none counts every reason.
    pub reason: Option<String>,
}

/// A figure over a window, and how many events it counted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Measured {
    /// None when the window holds nothing to measure, such as a median of
    /// no tickets.
    pub value: Option<f64>,
    pub events: i64,
}

impl Measured {
    pub fn words(&self) -> String {
        let value = self.value.map_or("-".to_string(), number);
        format!("{value} ({} events)", self.events)
    }
}

/// A figure as the root and `ledger list` print it: whole numbers bare,
/// others to two places.
pub fn number(value: f64) -> String {
    match value.fract() == 0.0 && value.abs() < 1e15 {
        true => format!("{}", value as i64),
        false => format!("{value:.2}"),
    }
}

/// The outcome a chair records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Helped,
    NoChange,
    Worse,
    TooFew,
}

/// The first line of a reply in a stand-up's topic, when it is one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StandupWord {
    /// `OBJECTION <id>`.
    Objection,
    /// `WITHDRAWN <id>`.
    Withdrawn,
}

impl StandupWord {
    fn word(self) -> &'static str {
        match self {
            StandupWord::Objection => "OBJECTION",
            StandupWord::Withdrawn => "WITHDRAWN",
        }
    }
}

/// The word and change a reply's first line gives, when its first word is
/// `OBJECTION` or `WITHDRAWN`; an error when the rest is not one change id
/// (`LC-<n>` or `<n>`). `None` for any other reply.
pub fn standup_line(body: &str) -> Option<Result<(StandupWord, i64), String>> {
    let first = body
        .lines()
        .next()
        .unwrap_or_default()
        .trim_end_matches('\r');
    let (word, rest) = match first.split_once(' ') {
        Some(("OBJECTION", rest)) => (StandupWord::Objection, rest),
        Some(("WITHDRAWN", rest)) => (StandupWord::Withdrawn, rest),
        _ if first == "OBJECTION" => (StandupWord::Objection, ""),
        _ if first == "WITHDRAWN" => (StandupWord::Withdrawn, ""),
        _ => return None,
    };
    let id = rest
        .strip_prefix("LC-")
        .unwrap_or(rest)
        .parse::<i64>()
        .ok()
        .filter(|id| *id > 0 && !rest.starts_with('+'));
    Some(id.map(|id| (word, id)).ok_or_else(|| {
        format!(
            "in a stand-up a first line {} must be exactly `{} LC-<n>`, naming a proposed \
             lesson change; to say something else, start the reply with another line",
            word.word(),
            word.word()
        )
    }))
}

/// The median of `values`, the mean of the middle two when there are an
/// even number.
fn median(values: &mut [f64]) -> Option<f64> {
    values.sort_by(|a, b| a.total_cmp(b));
    let middle = values.len() / 2;
    match values.len() {
        0 => None,
        n if n % 2 == 1 => Some(values[middle]),
        _ => Some((values[middle - 1] + values[middle]) / 2.0),
    }
}

/// A stand-up's thread, as what the owner is shown and told of turns on it.
#[derive(Debug, Clone, Copy)]
pub struct StandupState {
    /// The post recorded as its summary.
    pub summary: Option<i64>,
    pub closed: bool,
}

impl StandupState {
    /// Whether `post` of `topic`, the stand-up's thread, is one the owner is
    /// told of: the summary, a post to `owner` (a reply's `--to` is a tag) or
    /// a reply to one of the owner's. The reports and the roles' discussion
    /// are not (D-1503-1). [`TELLS_OWNER`] is this rule in SQL.
    pub fn for_owner(self, topic: &Topic, post: &Post) -> bool {
        self.summary == Some(post.id)
            || post.addressee == OWNER
            || post.tags.iter().any(|name| name == OWNER)
            || post.reply_to.is_some_and(|id| {
                std::iter::once(&topic.root)
                    .chain(&topic.replies)
                    .any(|held| held.id == id && held.sender == OWNER)
            })
    }
}

/// SQL: whether post `p` of root `r` can be unread to the owner, if it is
/// not the owner's: no turn message, and in a stand-up's thread only what
/// [`StandupState::for_owner`] says.
pub(super) const TELLS_OWNER: &str = "p.turn = 0 AND (
    NOT EXISTS (SELECT 1 FROM standups s WHERE s.topic = r.id)
    OR p.id = (SELECT s.summary FROM standups s WHERE s.topic = r.id)
    OR p.addressee = 'owner'
    OR EXISTS (SELECT 1 FROM json_each(p.tags) WHERE value = 'owner')
    OR EXISTS (SELECT 1 FROM posts o WHERE o.id = p.reply_to AND o.sender = 'owner'))";

fn refused(why: impl Into<String>) -> StoreError {
    StoreError::Board(why.into())
}

impl Store {
    /// Whether a stand-up runs: at least two moved roles (section 4). With
    /// fewer a run's lesson changes apply when it ends.
    pub fn standups_on(&self) -> bool {
        self.routing.activating.len() >= 2
    }

    /// The chair: `[roles] standup_chair`.
    pub fn standup_chair(&self) -> &str {
        &self.routing.standup.chair
    }

    /// The `improve` activation this request runs under, if it is one:
    /// its lesson commands are proposals.
    pub fn improve_proposer(&self) -> Result<Option<i64>, StoreError> {
        let Some(activation) = self.activation.as_ref().map(|(id, _)| *id) else {
            return Ok(None);
        };
        let kind: Option<String> = self
            .conn
            .query_row(
                "SELECT subject_kind FROM activations WHERE id = ?1",
                [activation],
                |row| row.get(0),
            )
            .optional()?;
        Ok((kind.as_deref() == Some("improve")).then_some(activation))
    }

    /// Record a lesson command of `improve` activation `activation` as a
    /// proposed change: checked as the command is, and changing no lesson.
    pub fn propose_lesson_change(
        &self,
        activation: i64,
        proposed: &ProposedLesson,
    ) -> Result<LessonChange, StoreError> {
        let tx = self.transaction()?;
        let role = self.activation(activation)?.role;
        let own = |id: i64| -> Result<Lesson, StoreError> {
            let old = self.live_lesson(id)?;
            if old.role != role {
                return Err(StoreError::NotOwnLesson {
                    id,
                    role: role.clone(),
                    owner: old.role,
                });
            }
            Ok(old)
        };
        let (op, lesson, args, evidence) = match proposed {
            ProposedLesson::Add(new) => {
                if new.role != role {
                    return Err(refused(format!(
                        "an improve run of {role} changes only {role}'s own lessons"
                    )));
                }
                check_sender(&new.role)?;
                check_lesson_text(new.kind, &new.text)?;
                Scope::parse_all(&new.scopes)?;
                self.check_evidence(&new.evidence)?;
                if let Some(id) = new.replaces {
                    own(id)?;
                }
                let args = serde_json::json!({
                    "kind": new.kind,
                    "scopes": new.scopes,
                    "text": new.text,
                });
                (
                    ChangeOp::Add,
                    new.replaces,
                    args,
                    Some(new.evidence.clone()),
                )
            }
            ProposedLesson::Rescope {
                id,
                scopes,
                evidence,
            } => {
                Scope::parse_all(scopes)?;
                own(*id)?;
                self.check_evidence(evidence)?;
                let args = serde_json::json!({ "scopes": scopes });
                (ChangeOp::Rescope, Some(*id), args, Some(evidence.clone()))
            }
            ProposedLesson::Retire { id, why, evidence } => {
                if why.trim().is_empty() {
                    return Err(StoreError::BlankLessonText);
                }
                if why.len() > TEXT_MAX_BYTES {
                    return Err(StoreError::LessonTextTooLong(why.len()));
                }
                own(*id)?;
                if let Some(evidence) = evidence {
                    self.check_evidence(evidence)?;
                }
                let args = serde_json::json!({ "why": why });
                (ChangeOp::Retire, Some(*id), args, evidence.clone())
            }
        };
        let id: i64 = self.conn.query_row(
            "INSERT INTO lesson_changes (role, op, lesson, args, evidence, activation, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) RETURNING id",
            params![
                role,
                text(&op)?,
                lesson,
                args.to_string(),
                evidence,
                activation,
                self.now().0
            ],
            |row| row.get(0),
        )?;
        let change = self.lesson_change(id)?;
        tx.commit()?;
        Ok(change)
    }

    pub fn lesson_change(&self, id: i64) -> Result<LessonChange, StoreError> {
        self.conn
            .query_row(
                &format!("SELECT {CHANGE_COLUMNS} FROM lesson_changes WHERE id = ?1"),
                [id],
                row_change,
            )
            .optional()?
            .ok_or_else(|| refused(format!("LC-{id} is not a lesson change")))
    }

    fn changes_where(
        &self,
        clause: &str,
        args: impl rusqlite::Params,
    ) -> Result<Vec<LessonChange>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {CHANGE_COLUMNS} FROM lesson_changes WHERE {clause} ORDER BY id"
        ))?;
        let rows = statement.query_map(args, row_change)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The lesson changes of stand-up `standup`, oldest first.
    pub fn standup_changes(&self, standup: i64) -> Result<Vec<LessonChange>, StoreError> {
        self.changes_where("standup = ?1", [standup])
    }

    /// The changes of `role` dropped from `since` on, each one line, for
    /// its next `improve` brief (section 4, step 6).
    pub fn dropped_changes(&self, role: &str, since: Timestamp) -> Result<Vec<String>, StoreError> {
        let dropped = self.changes_where(
            "role = ?1 AND state = 'dropped' AND closed_at >= ?2",
            params![role, since.0],
        )?;
        Ok(dropped
            .iter()
            .map(|change| {
                let at = change.standup.map_or(String::new(), |id| {
                    format!(" at stand-up {}", standup_name(id))
                });
                format!(
                    "- Dropped{at}: {}. Why: {}. You may bring it back, changed, at the next \
                     stand-up.\n",
                    change.describe(),
                    change.why.as_deref().unwrap_or("-")
                )
            })
            .collect())
    }

    /// Apply `change`, or drop it with why when the apply is refused, in
    /// the caller's transaction: a refused apply leaves nothing of itself.
    fn apply_change(&self, change: &LessonChange) -> Result<(), StoreError> {
        self.conn.execute_batch("SAVEPOINT lesson_change")?;
        match self.write_change(change) {
            Ok(result) => {
                self.conn.execute_batch("RELEASE lesson_change")?;
                self.close_change(change.id, "applied", Some(result), None)
            }
            Err(StoreError::Sqlite(error)) => {
                self.conn
                    .execute_batch("ROLLBACK TO lesson_change; RELEASE lesson_change")?;
                Err(StoreError::Sqlite(error))
            }
            Err(error) => {
                self.conn
                    .execute_batch("ROLLBACK TO lesson_change; RELEASE lesson_change")?;
                self.close_change(change.id, "dropped", None, Some(&error.to_string()))
            }
        }
    }

    /// The lesson write `change` stands for, stamped with the activation
    /// that proposed it. Returns the lesson written, or the one retired.
    fn write_change(&self, change: &LessonChange) -> Result<i64, StoreError> {
        let budget = self
            .routing
            .activating
            .get(&change.role)
            .map_or(8000, |role| role.always_max_bytes);
        let args = &change.args;
        let scopes: Vec<String> = args["scopes"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let evidence = change.evidence.clone().unwrap_or_default();
        let (written, retired) = match change.op {
            ChangeOp::Add => {
                let kind: LessonKind = serde_json::from_value(args["kind"].clone())?;
                let new = NewLesson {
                    role: change.role.clone(),
                    kind,
                    scopes: scopes.clone(),
                    evidence,
                    text: args["text"].as_str().unwrap_or_default().to_string(),
                    replaces: change.lesson,
                };
                let replaced = match change.lesson {
                    Some(id) => Some(self.live_lesson(id)?),
                    None => None,
                };
                let parsed = Scope::parse_all(&scopes)?;
                let lesson = self.write_lesson(&new, &parsed, replaced.as_ref(), budget)?;
                (lesson.id, change.lesson)
            }
            ChangeOp::Rescope => {
                let old = self.live_lesson(change.lesson.unwrap_or_default())?;
                let new = NewLesson {
                    role: old.role.clone(),
                    kind: old.kind,
                    scopes: scopes.clone(),
                    evidence,
                    text: old.text.clone(),
                    replaces: Some(old.id),
                };
                let parsed = Scope::parse_all(&scopes)?;
                let lesson = self.write_lesson(&new, &parsed, Some(&old), budget)?;
                (lesson.id, Some(old.id))
            }
            ChangeOp::Retire => {
                let old = self.live_lesson(change.lesson.unwrap_or_default())?;
                self.retire(
                    &old,
                    args["why"].as_str().unwrap_or_default(),
                    change.evidence.as_deref(),
                )?;
                (old.id, Some(old.id))
            }
        };
        if change.op != ChangeOp::Retire {
            self.conn.execute(
                "UPDATE lessons SET activation = ?2 WHERE id = ?1",
                params![written, change.activation],
            )?;
        }
        if let Some(retired) = retired {
            self.conn.execute(
                "UPDATE lessons SET retired_activation = ?2 WHERE id = ?1",
                params![retired, change.activation],
            )?;
        }
        Ok(written)
    }

    fn close_change(
        &self,
        id: i64,
        state: &str,
        result: Option<i64>,
        why: Option<&str>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE lesson_changes SET state = ?2, result = ?3, why = ?4, closed_at = ?5
             WHERE id = ?1 AND state = 'proposed'",
            params![id, state, result, why, self.now().0],
        )?;
        self.conn.execute(
            "UPDATE ledger SET state = ?2 WHERE lesson_change = ?1",
            params![id, state],
        )?;
        Ok(())
    }

    /// At an activation's end, in its transaction: an `improve` run's
    /// changes apply now when no stand-up runs; a stand-up activation an
    /// objection's exchange waits on starts the next turn of it.
    pub(super) fn standup_activation_ended(&self, row: &Activation) -> Result<(), StoreError> {
        if row.subject == "improve" && !self.standups_on() {
            for change in self.changes_where(
                "activation = ?1 AND state = 'proposed' AND standup IS NULL",
                [row.id],
            )? {
                self.apply_change(&change)?;
            }
            return Ok(());
        }
        let Some(standup) = row.standup else {
            return Ok(());
        };
        if row.subject == "improve" || self.standup_closed(standup)? {
            return Ok(());
        }
        // The proposer has answered: the objector gets one turn to withdraw
        // or hold. There is no third.
        let mut statement = self.conn.prepare(
            "SELECT id, role FROM standup_objections
             WHERE answer_activation = ?1 AND hold_activation IS NULL",
        )?;
        let waiting: Vec<(i64, String)> = statement
            .query_map([row.id], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        drop(statement);
        for (objection, objector) in waiting {
            let hold = self.queue_standup_turn(standup, &objector)?;
            self.conn.execute(
                "UPDATE standup_objections SET hold_activation = ?2 WHERE id = ?1",
                params![objection, hold],
            )?;
        }
        Ok(())
    }

    /// A stand-up activation of `role` in stand-up `standup`: one queued
    /// already, or a new one, held behind a running one on the same topic.
    /// None when the role is not moved.
    fn queue_standup_turn(&self, standup: i64, role: &str) -> Result<Option<i64>, StoreError> {
        if !self.routing.activating.contains_key(role) {
            return Ok(None);
        }
        let queued: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM activations WHERE role = ?1 AND standup = ?2
                   AND subject_kind = 'topic' AND state = 'queued' ORDER BY id LIMIT 1",
                params![role, standup],
                |row| row.get(0),
            )
            .optional()?;
        if queued.is_some() {
            return Ok(queued);
        }
        let topic = self
            .standup_topic(standup)?
            .ok_or_else(|| refused(format!("stand-up {} is not open", standup_name(standup))))?;
        let id = self.insert_activation(
            role,
            Subject::of(SubjectKind::Topic, Some(topic)),
            None,
            false,
            YARDD,
            None,
            Some(standup),
        )?;
        Ok(Some(id))
    }

    /// Stamp activation `id` as one of stand-up `standup`'s.
    pub(super) fn set_standup(&self, id: i64, standup: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE activations SET standup = ?2 WHERE id = ?1",
            params![id, standup],
        )?;
        Ok(())
    }

    /// A new stand-up for the `improve` runs `runs` queued at this tick,
    /// in the caller's transaction. None when no stand-up runs.
    pub(super) fn start_standup(&self, runs: &[i64]) -> Result<Option<i64>, StoreError> {
        if runs.is_empty() || !self.standups_on() {
            return Ok(None);
        }
        // A round still waiting to open takes these runs too: the roles'
        // runs are read together, whichever tick queued each.
        let waiting: Option<i64> = self
            .conn
            .query_row(
                "SELECT MAX(id) FROM standups WHERE opened_at IS NULL",
                [],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        let id: i64 = match waiting {
            Some(id) => id,
            None => self.conn.query_row(
                "INSERT INTO standups (started_at) VALUES (?1) RETURNING id",
                [self.now().0],
                |row| row.get(0),
            )?,
        };
        for run in runs {
            self.set_standup(*run, id)?;
        }
        Ok(Some(id))
    }

    /// `role`'s newest ended `improve` run of stand-up `standup`, the
    /// conversation its stand-up turn may go on from (section 4).
    pub fn standup_improve_run(
        &self,
        standup: i64,
        role: &str,
    ) -> Result<Option<Activation>, StoreError> {
        let id: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM activations WHERE standup = ?1 AND role = ?2
                   AND subject_kind = 'improve' AND state = 'ended' ORDER BY id DESC LIMIT 1",
                params![standup, role],
                |row| row.get(0),
            )
            .optional()?;
        id.map(|id| self.activation(id)).transpose()
    }

    /// A turn message as its writers store one, for a test: a root to `to`,
    /// or a reply to `root`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn turn_message(&self, root: Option<i64>, to: &str) -> Result<Post, StoreError> {
        self.insert_post(Post {
            fyi: Vec::new(),
            id: 0,
            at: self.now(),
            sender: YARDD.to_string(),
            addressee: to.to_string(),
            kind: PostKind::Post,
            ticket: None,
            reply_to: root,
            body: "Your turn, zebra.".to_string(),
            topic: root,
            tags: Vec::new(),
            decision: None,
            detail: None,
            card: None,
            card_text: None,
            card_answer: None,
            turn: true,
            revision: 1,
            edited: false,
        })
    }

    /// The stand-up whose thread has root `root`, `None` off a stand-up.
    pub fn standup_state(&self, root: i64) -> Result<Option<StandupState>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT summary, closed_at IS NOT NULL FROM standups WHERE topic = ?1",
                [root],
                |row| {
                    Ok(StandupState {
                        summary: row.get(0)?,
                        closed: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    /// The stand-up whose topic `root` is, if any.
    pub fn standup_of_topic(&self, root: i64) -> Result<Option<i64>, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT id FROM standups WHERE topic = ?1", [root], |row| {
                row.get(0)
            })
            .optional()?)
    }

    /// The root of the stand-up topic `subject` is, if it is one.
    pub(super) fn standup_root_of(&self, subject: Subject) -> Result<Option<i64>, StoreError> {
        let Some(root) = subject.id.filter(|_| subject.kind == SubjectKind::Topic) else {
            return Ok(None);
        };
        Ok(self.standup_of_topic(root)?.map(|_| root))
    }

    /// The root of stand-up `standup`'s topic, once it opened.
    pub fn standup_topic(&self, standup: i64) -> Result<Option<i64>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT topic FROM standups WHERE id = ?1",
                [standup],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    fn standup_closed(&self, standup: i64) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT closed_at IS NOT NULL FROM standups WHERE id = ?1",
            [standup],
            |row| row.get(0),
        )?)
    }

    /// The dispatcher's tick: open each stand-up whose `improve` runs have
    /// all ended, or that started 60 minutes ago; queue the chair of each
    /// open one whose other activations have all ended, or that opened
    /// `standup_wait_minutes` ago. Returns the stand-ups it opened.
    pub fn standup_tick(&self) -> Result<Vec<i64>, StoreError> {
        if !self.standups_on() {
            return Ok(Vec::new());
        }
        let now = self.now().0;
        // Figure reads can be expensive on a large store. Take them before
        // the write lock, and only for stand-ups already due at this tick.
        let mut statement = self.conn.prepare(
            "SELECT s.id FROM standups s
             WHERE s.opened_at IS NULL
               AND (s.started_at + ?1 <= ?2
                    OR NOT EXISTS (SELECT 1 FROM activations a WHERE a.standup = s.id
                                   AND a.subject_kind = 'improve' AND a.state != 'ended'))
             ORDER BY s.id",
        )?;
        let candidates: Vec<i64> = statement
            .query_map(params![OPEN_AFTER_MINUTES * MINUTE_MS, now], |row| {
                row.get(0)
            })?
            .collect::<Result<_, _>>()?;
        drop(statement);
        let figures = if candidates.is_empty() {
            None
        } else {
            let due = self.ledger(true, None)?;
            let mut lines = String::new();
            if due.is_empty() {
                lines.push_str("None.\n");
            }
            for entry in &due {
                lines += &format!("- {}\n", self.due_line(entry)?);
            }
            Some((
                lines,
                self.day_figures(Timestamp(now))?,
                self.standup_empty_figures(Timestamp(now))?,
            ))
        };
        let tx = self.transaction()?;
        let mut statement = self.conn.prepare(
            "SELECT s.id FROM standups s
             WHERE s.opened_at IS NULL
               AND (s.started_at + ?1 <= ?2
                    OR NOT EXISTS (SELECT 1 FROM activations a WHERE a.standup = s.id
                                   AND a.subject_kind = 'improve' AND a.state != 'ended'))
             ORDER BY s.id",
        )?;
        let due: Vec<i64> = statement
            .query_map(params![OPEN_AFTER_MINUTES * MINUTE_MS, now], |row| {
                row.get(0)
            })?
            .collect::<Result<Vec<i64>, _>>()?
            .into_iter()
            .filter(|id| candidates.contains(id))
            .collect();
        drop(statement);
        if let Some(figures) = &figures {
            for standup in &due {
                self.open_standup(*standup, figures)?;
            }
        }
        let chair = self.standup_chair().to_string();
        let wait = self.routing.standup.wait_minutes as i64 * MINUTE_MS;
        let mut statement = self.conn.prepare(
            "SELECT s.id FROM standups s
             WHERE s.opened_at IS NOT NULL AND s.closed_at IS NULL AND s.chair_queued_at IS NULL
               AND (s.opened_at + ?1 <= ?2
                    OR NOT EXISTS (SELECT 1 FROM activations a WHERE a.standup = s.id
                                   AND a.subject_kind = 'topic' AND a.role != ?3
                                   AND a.state != 'ended'))
             ORDER BY s.id",
        )?;
        let ready: Vec<i64> = statement
            .query_map(params![wait, now, chair], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        drop(statement);
        for standup in ready {
            let turn = self.queue_standup_turn(standup, &chair)?;
            self.conn.execute(
                "UPDATE standups SET chair_queued_at = ?2 WHERE id = ?1",
                params![standup, now],
            )?;
            // A chair with a table and activations off is a session: yardd
            // asks it in the topic, and it does step 5 through the CLI
            // (t-1201). Any other chair that is no moved role never runs:
            // yardd closes the stand-up where its turn would start, so the
            // changes do not wait for ever.
            if turn.is_none()
                && let Some(root) = self.standup_topic(standup)?
            {
                match self.is_role(&chair) {
                    true => self.ask_session_chair(standup, root, &chair)?,
                    false => {
                        let why =
                            format!("{chair}, the chair, has no activations: yardd closed it");
                        self.resolve_topic(root, YARDD, Some(&why))?;
                    }
                }
            }
        }
        self.alert_session_chair(&chair, wait, now)?;
        tx.commit()?;
        Ok(due)
    }

    /// Ask session chair `chair` for stand-up `standup`'s step 5 (t-1201):
    /// a post from `yardd` to the chair in its topic `root`, which the chair
    /// is subscribed to, so it reaches the chair's session through its inbox
    /// like any post. The
    /// topic starts nothing, so no activation starts for it.
    fn ask_session_chair(&self, standup: i64, root: i64, chair: &str) -> Result<(), StoreError> {
        let name = standup_name(standup);
        let body = format!(
            "{chair}, you chair stand-up {name}: the others have had their turn. From your \
             session, read the topic (`yard read --topic P-{root}`), then name what spans roles, \
             set a measure on the new ledger entries (`yard ledger measure`), record the outcome \
             of those due (`yard ledger outcome`), post the summary as your first reply to \
             owner in the topic (`yard post --from {chair} --to owner --kind post --reply-to \
             {root} --text-file <file>`, at most {SUMMARY_MAX_BYTES} bytes; a reply to one of the \
             owner's posts is one, tagged or not) and close it with \
             `yard resolve P-{root} --by {chair}`. The summary says what changed and why it \
             matters to the owner, what was dropped and why, what each problem cost and who is \
             on it, and what to expect by the next stand-up; it uses no ids and explains any \
             term the owner has not used. At the close each change with no standing objection applies."
        );
        self.insert_post(Post {
            id: 0,
            at: self.now(),
            sender: YARDD.to_string(),
            addressee: chair.to_string(),
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(root),
            body: super::headed(&format!("Stand-up {name}: your turn as chair"), &body),
            topic: Some(root),
            tags: Vec::new(),
            fyi: Vec::new(),
            decision: None,
            detail: None,
            card: None,
            card_text: None,
            card_answer: None,
            turn: true,
            revision: 1,
            edited: false,
        })?;
        Ok(())
    }

    /// One alert to session chair `chair` for each stand-up it was asked to
    /// close `wait` ms or more ago and has not (t-1201): to the chair, not
    /// the owner, and once. For the caller's transaction.
    fn alert_session_chair(&self, chair: &str, wait: i64, now: i64) -> Result<(), StoreError> {
        if chair.is_empty() || self.routing.activating.contains_key(chair) || !self.is_role(chair) {
            return Ok(());
        }
        let mut statement = self.conn.prepare(
            "SELECT id, topic FROM standups
             WHERE chair_queued_at IS NOT NULL AND closed_at IS NULL AND chair_alert IS NULL
               AND topic IS NOT NULL AND chair_queued_at + ?1 <= ?2
             ORDER BY id",
        )?;
        let late: Vec<(i64, i64)> = statement
            .query_map(params![wait, now], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        drop(statement);
        for (standup, root) in late {
            let name = standup_name(standup);
            let card = super::cards::Card {
                first: format!("Stand-up {name} is not closed"),
                means: format!(
                    "Its proposed changes wait until you, the chair, close it (P-{root})."
                ),
                act: vec![format!(
                    "Do the chair's turn and run `yard resolve P-{root} --by {chair}`."
                )],
                controls: Vec::new(),
                evidence: vec![format!(
                    "Asked {} minutes ago.",
                    self.routing.standup.wait_minutes
                )],
                detail: None,
                key: Some(format!("standup {name}")),
            };
            let post = self.write_card(PostKind::Alert, chair, None, None, &card)?;
            self.conn.execute(
                "UPDATE standups SET chair_alert = ?2 WHERE id = ?1",
                params![standup, post.id],
            )?;
        }
        Ok(())
    }

    /// Open stand-up `standup`, in the caller's transaction: take each
    /// proposed change of an ended run that waits for one, add the ledger's
    /// rows, write the root and start each role but the chair.
    fn open_standup(
        &self,
        standup: i64,
        figures: &(String, String, String),
    ) -> Result<(), StoreError> {
        let now = self.now();
        let started_at: i64 = self.conn.query_row(
            "SELECT started_at FROM standups WHERE id = ?1",
            [standup],
            |row| row.get(0),
        )?;
        // The last stand-up's open, or a week before this one started.
        let since: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(opened_at), ?2) FROM standups WHERE id != ?1",
            params![standup, started_at - 7 * DAY_MS],
            |row| row.get(0),
        )?;
        // Each run's role, whether it has ended (a restart included), and
        // its newest report.
        let mut statement = self.conn.prepare(
            "SELECT role, MIN(state = 'ended') FROM activations
             WHERE standup = ?1 AND subject_kind = 'improve' GROUP BY role ORDER BY role",
        )?;
        let runs: Vec<(String, bool)> = statement
            .query_map([standup], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        drop(statement);
        let missing: Vec<String> = runs
            .iter()
            .filter(|(_, ended)| !ended)
            .map(|(role, _)| role.clone())
            .collect();
        let mut reports = Vec::new();
        for (role, ended) in &runs {
            if !ended {
                continue;
            }
            let report: Option<i64> = self
                .conn
                .query_row(
                    "SELECT MAX(p.id) FROM posts p JOIN activations a ON a.id = p.activation
                     WHERE a.standup = ?1 AND a.role = ?2 AND p.kind = 'post'
                       AND p.sender = ?2",
                    params![standup, role],
                    |row| row.get(0),
                )
                .optional()?
                .flatten();
            reports.push((role.clone(), report.map(|id| self.post(id)).transpose()?));
        }
        // Every proposed change of an ended run waiting for a stand-up: a
        // missing role's from an earlier one too.
        self.conn.execute(
            "UPDATE lesson_changes SET standup = ?1
             WHERE standup IS NULL AND state = 'proposed'
               AND activation IN (SELECT id FROM activations WHERE state = 'ended')
               AND role NOT IN (SELECT role FROM activations
                                WHERE standup = ?1 AND subject_kind = 'improve'
                                  AND state != 'ended')",
            [standup],
        )?;
        let changes = self.standup_changes(standup)?;
        let mut opened = Vec::new();
        for change in &changes {
            opened.push(self.add_ledger(
                standup,
                &format!("{}: {}", change.name(), change.describe()),
                Some(change.id),
                &change.role,
                change.evidence.as_deref(),
                "proposed",
            )?);
        }
        for (post, role) in self.charter_edits_since(since)? {
            opened.push(self.add_ledger(
                standup,
                &format!("P-{post}: charter edit by {role}, applied"),
                None,
                &role,
                Some(&format!("P-{post}")),
                "applied",
            )?);
        }
        for (ticket, title, role) in self.filed_since(since)? {
            opened.push(self.add_ledger(
                standup,
                &format!("{ticket}: ticket \"{title}\""),
                None,
                &role,
                None,
                "applied",
            )?);
        }
        let body = self.standup_root(
            standup,
            &reports,
            &missing,
            &changes,
            &opened,
            (now, figures),
        )?;
        let root = self.insert_post(Post {
            id: 0,
            at: now,
            sender: YARDD.to_string(),
            addressee: "all".to_string(),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: super::headed(
                &format!(
                    "Stand-up {}: read the reports, object to a change or say nothing",
                    standup_name(standup)
                ),
                &body,
            ),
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
        let roles: Vec<String> = self.routing.activating.keys().cloned().collect();
        for role in &roles {
            self.subscribe(root.id, role)?;
        }
        // A session chair reads along from the open (t-1201).
        let chair = self.standup_chair().to_string();
        if !chair.is_empty() && !roles.contains(&chair) && self.is_role(&chair) {
            self.subscribe(root.id, &chair)?;
        }
        self.conn.execute(
            "UPDATE standups SET opened_at = ?2, topic = ?3, missing = ?4 WHERE id = ?1",
            params![standup, now.0, root.id, serde_json::to_string(&missing)?],
        )?;
        for role in roles.iter().filter(|role| **role != chair) {
            self.queue_standup_turn(standup, role)?;
        }
        Ok(())
    }

    /// The root of stand-up `standup`: each role's report whole, the
    /// missing roles, each proposed change, the ledger rows it opened and
    /// those due, the day's figures and the figures a measure may use.
    fn standup_root(
        &self,
        standup: i64,
        reports: &[(String, Option<Post>)],
        missing: &[String],
        changes: &[LessonChange],
        opened: &[i64],
        figures: (Timestamp, &(String, String, String)),
    ) -> Result<String, StoreError> {
        let (now, figures) = figures;
        let mut body = format!(
            "Stand-up {} of {}. Read the reports. Reply only when you have something: \
             `OBJECTION LC-<n>` to a change, a pattern you also saw, or a proposal for another \
             role's area. {} chairs it and closes it; at the close each change with no \
             standing objection applies and each objected one is dropped.\n",
            standup_name(standup),
            self.date_of(now),
            self.standup_chair()
        );
        body += "\n## Reports\n";
        if reports.is_empty() {
            body += "None.\n";
        }
        for (role, report) in reports {
            match report {
                Some(post) => {
                    body += &format!("\n### {role}, P-{}\n{}\n", post.id, post.body.trim_end())
                }
                None => body += &format!("\n### {role}\nNo report.\n"),
            }
        }
        for role in missing {
            body += &format!(
                "\nMissing: {role}, whose run has not ended; its changes wait for the next \
                 stand-up.\n"
            );
        }
        body += "\n## Proposed lesson changes\n";
        if changes.is_empty() {
            body += "None.\n";
        }
        for change in changes {
            body += &format!("- {}\n", change.describe());
        }
        body += "\n## Ledger: entries this stand-up opened\n";
        if opened.is_empty() {
            body += "None.\n";
        }
        for id in opened {
            let entry = self.ledger_entry(*id)?;
            body += &format!("- {} {} by {}\n", entry.name(), entry.change, entry.by);
        }
        body += "\n## Ledger: entries due, with the figure then and now\n";
        body += &figures.0;
        body += &format!("\n## Figures, the last 24 hours\n{}", figures.1);
        body += &format!("\n{}", figures.2);
        body += &format!(
            "\n## Figures a measure may use\nPer role (`--role`, default the entry's): {}.\n\
             Per repo (`--repo`): {} (`--reason <park reason>`, default every reason).\n",
            ROLE_FIGURES.join(", "),
            REPO_FIGURES.join(", ")
        );
        Ok(body)
    }

    /// A due entry with its figure then and now.
    pub fn due_line(&self, entry: &LedgerEntry) -> Result<String, StoreError> {
        let now = self.now().0;
        let window = entry.check_after * DAY_MS;
        let of = FigureOf {
            role: entry.role.clone(),
            repo: entry.repo.clone(),
            reason: entry.reason.clone(),
        };
        let measure = entry.measure.clone().unwrap_or_default();
        let then = Measured {
            value: entry.value_then,
            events: entry.events_then.unwrap_or(0),
        };
        let current = self.figure(&measure, &of, now - window, now)?;
        Ok(format!(
            "{} {} by {}: {} then {}, now {}",
            entry.name(),
            entry.change,
            entry.by,
            entry.figure_words(),
            then.words(),
            current.words()
        ))
    }

    #[cfg(feature = "test-support")]
    pub fn test_standup_day_figures(&self) -> Result<String, StoreError> {
        self.day_figures(self.now())
    }

    /// Each moved role's cost figures over the last 24 hours, one line
    /// each, whole lines to [`FIGURES_MAX_BYTES`].
    fn day_figures(&self, now: Timestamp) -> Result<String, StoreError> {
        let mut lines = Vec::new();
        for role in self.routing.activating.keys() {
            let of = FigureOf {
                role: Some(role.clone()),
                ..FigureOf::default()
            };
            let mut parts = Vec::new();
            for name in &ROLE_FIGURES[..COST_FIGURES] {
                let measured = self.figure(name, &of, now.0 - DAY_MS, now.0)?;
                let value = measured.value.map_or("-".to_string(), number);
                parts.push(format!("{name} {value}"));
            }
            lines.push(format!("{role}: {}\n", parts.join(", ")));
        }
        let mut text = String::new();
        for (at, line) in lines.iter().enumerate() {
            let rest = lines.len() - at;
            let tail = format!("{rest} lines left out; `yard activation cost --days 1`\n");
            if text.len() + line.len() + if rest > 1 { tail.len() } else { 0 } > FIGURES_MAX_BYTES {
                text += &tail;
                break;
            }
            text += line;
        }
        if text.is_empty() {
            text = "None.\n".to_string();
        }
        Ok(text)
    }

    /// The charter edits applied since `since`: each `charter.changed`
    /// record `yard role charter apply` appended to `audit` (roles.md
    /// section 1), with the author of the decision it applied. A ratified
    /// diff nobody has applied is not an edit, and one applied after a
    /// stand-up opened is listed by the next, whenever it was ratified.
    fn charter_edits_since(&self, since: i64) -> Result<Vec<(i64, String)>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT p.id, p.sender FROM audit e
             JOIN posts p ON p.id = json_extract(e.subject, '$.decision')
             WHERE e.action = 'charter.changed' AND e.at >= ?1
               AND NOT EXISTS (SELECT 1 FROM ledger l
                               WHERE l.change LIKE 'P-' || p.id || ': charter edit%')
             ORDER BY p.id",
        )?;
        let rows = statement.query_map([since], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The tickets an `improve` run or a stand-up activation filed since
    /// `since`, with the role that filed each.
    fn filed_since(&self, since: i64) -> Result<Vec<(TicketId, String, String)>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT t.id, t.title, a.role FROM tickets t JOIN activations a ON a.id = t.activation
             WHERE (a.subject_kind = 'improve' OR a.standup IS NOT NULL)
               AND t.created_at >= ?1
               AND NOT EXISTS (SELECT 1 FROM ledger l WHERE l.change LIKE 't-' || t.id || ':%')
             ORDER BY t.id",
        )?;
        let rows = statement.query_map([since], |row| {
            Ok((TicketId(row.get(0)?), row.get(1)?, row.get(2)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    fn add_ledger(
        &self,
        standup: i64,
        change: &str,
        lesson_change: Option<i64>,
        by: &str,
        evidence: Option<&str>,
        state: &str,
    ) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "INSERT INTO ledger (standup, change, lesson_change, by, evidence, state, check_after, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) RETURNING id",
            params![
                standup,
                change,
                lesson_change,
                by,
                evidence,
                state,
                CHECK_AFTER_DAYS,
                self.now().0
            ],
            |row| row.get(0),
        )?)
    }

    /// A reply in a stand-up's topic whose first line is `OBJECTION <id>`
    /// or `WITHDRAWN <id>`: why it is refused, if it is. An objection comes
    /// from a configured role other than the proposer, once per change;
    /// a withdrawal from a role whose objection to it stands. Either names
    /// a change of this stand-up that is still proposed.
    pub(super) fn check_standup_word(
        &self,
        standup: i64,
        sender: &str,
        (word, id): (StandupWord, i64),
    ) -> Result<(), StoreError> {
        let refuse = |why: String| Err(refused(format!("{} LC-{id} refused: {why}", word.word())));
        let Ok(change) = self.lesson_change(id) else {
            return refuse(format!("LC-{id} is not a lesson change"));
        };
        if change.standup != Some(standup) {
            return refuse("it is not a change of this stand-up".to_string());
        }
        if change.state != "proposed" {
            return refuse(format!("it is {} already", change.state));
        }
        if !self.is_role(sender) {
            return refuse(format!("{sender} is not a configured role"));
        }
        let standing: Option<bool> = self
            .conn
            .query_row(
                "SELECT withdrawn_post IS NULL FROM standup_objections
                 WHERE change = ?1 AND role = ?2",
                params![id, sender],
                |row| row.get(0),
            )
            .optional()?;
        match (word, standing) {
            (StandupWord::Objection, _) if sender == change.role => refuse(format!(
                "{sender} proposed it; withdraw a change by not bringing it back"
            )),
            (StandupWord::Objection, Some(_)) => refuse(format!("{sender} objected to it already")),
            (StandupWord::Objection, None) => Ok(()),
            (StandupWord::Withdrawn, Some(true)) => Ok(()),
            (StandupWord::Withdrawn, _) => {
                refuse(format!("{sender} has no standing objection to it"))
            }
        }
    }

    /// Record `post`, a reply checked by [`Store::check_standup_word`]: an
    /// objection starts the proposer once to answer; a withdrawal lifts the
    /// objection. In the post's transaction.
    pub(super) fn record_standup_word(
        &self,
        standup: i64,
        post: &Post,
        (word, id): (StandupWord, i64),
    ) -> Result<(), StoreError> {
        match word {
            StandupWord::Objection => {
                let change = self.lesson_change(id)?;
                let answer = self.queue_standup_turn(standup, &change.role)?;
                self.conn.execute(
                    "INSERT INTO standup_objections (change, role, post, at, answer_activation)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![id, post.sender, post.id, post.at.0, answer],
                )?;
            }
            StandupWord::Withdrawn => {
                self.conn.execute(
                    "UPDATE standup_objections SET withdrawn_post = ?3
                     WHERE change = ?1 AND role = ?2 AND withdrawn_post IS NULL",
                    params![id, post.sender, post.id],
                )?;
            }
        }
        Ok(())
    }

    /// Whether this write is from an ordinary run of `sender` on topic
    /// `root`, one the owner's post started (D-1511-1): no stand-up turn.
    pub(super) fn ordinary_run_on(&self, sender: &str, root: i64) -> Result<bool, StoreError> {
        let Some(activation) = self.activation_of(sender) else {
            return Ok(false);
        };
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM activations WHERE id = ?1
                 AND subject_kind = 'topic' AND subject_id = ?2 AND standup IS NULL)",
            params![activation, root],
            |row| row.get(0),
        )?)
    }

    /// The chair's reply to `owner`, by tag or to a post of the owner's, in
    /// stand-up `standup`'s topic, from its turn or its session: the first
    /// is the summary, at most [`SUMMARY_MAX_BYTES`], and a later one an
    /// ordinary reply. Returns the stand-up whose summary `new` is.
    pub(super) fn check_summary(
        &self,
        standup: i64,
        new: &NewPost,
    ) -> Result<Option<i64>, StoreError> {
        let posted: Option<i64> = self.conn.query_row(
            "SELECT summary FROM standups WHERE id = ?1",
            [standup],
            |row| row.get(0),
        )?;
        if posted.is_some() {
            return Ok(None);
        }
        if new.body.len() > SUMMARY_MAX_BYTES {
            return Err(refused(format!(
                "the stand-up's summary is at most {SUMMARY_MAX_BYTES} bytes; this one is {}",
                new.body.len()
            )));
        }
        Ok(Some(standup))
    }

    /// The post recorded as stand-up `standup`'s summary.
    #[cfg(any(test, feature = "test-support"))]
    pub fn summary_of(&self, standup: i64) -> Result<Option<i64>, StoreError> {
        Ok(self.conn.query_row(
            "SELECT summary FROM standups WHERE id = ?1",
            [standup],
            |row| row.get(0),
        )?)
    }

    pub(super) fn record_summary(&self, standup: i64, post: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE standups SET summary = ?2 WHERE id = ?1",
            params![standup, post],
        )?;
        Ok(())
    }

    /// Who may close stand-up `standup`'s topic: its chair, the owner and
    /// `yardd`.
    pub(super) fn check_standup_close(&self, by: &str) -> Result<(), StoreError> {
        let chair = self.standup_chair();
        if by == chair || by == OWNER || by == YARDD {
            return Ok(());
        }
        Err(refused(format!(
            "only the chair, {chair}, closes a stand-up"
        )))
    }

    /// The close, in its transaction (section 4, step 6): each proposed
    /// change with no standing objection applies, each objected one is
    /// dropped, and so is one whose apply the lesson rules refuse.
    pub(super) fn close_standup(&self, standup: i64) -> Result<(), StoreError> {
        for change in self.changes_where("standup = ?1 AND state = 'proposed'", [standup])? {
            let objections: Vec<(i64, String)> = {
                let mut statement = self.conn.prepare(
                    "SELECT post, role FROM standup_objections
                     WHERE change = ?1 AND withdrawn_post IS NULL ORDER BY id",
                )?;
                let rows =
                    statement.query_map([change.id], |row| Ok((row.get(0)?, row.get(1)?)))?;
                rows.collect::<Result<_, _>>()?
            };
            match objections.is_empty() {
                true => self.apply_change(&change)?,
                false => {
                    let why = objections
                        .iter()
                        .map(|(post, role)| format!("{role} objected, P-{post}"))
                        .collect::<Vec<_>>()
                        .join("; ");
                    self.close_change(change.id, "dropped", None, Some(&why))?;
                }
            }
        }
        self.conn.execute(
            "UPDATE standups SET closed_at = ?2 WHERE id = ?1",
            params![standup, self.now().0],
        )?;
        // The late-close alert to a session chair ends with the stand-up.
        let alert: Option<i64> = self.conn.query_row(
            "SELECT chair_alert FROM standups WHERE id = ?1",
            [standup],
            |row| row.get(0),
        )?;
        if let Some(alert) = alert {
            self.close_if_open(alert, "The stand-up is closed")?;
        }
        Ok(())
    }

    pub fn ledger_entry(&self, id: i64) -> Result<LedgerEntry, StoreError> {
        self.conn
            .query_row(
                &format!("SELECT {LEDGER_COLUMNS} FROM ledger WHERE id = ?1"),
                [id],
                row_entry,
            )
            .optional()?
            .ok_or_else(|| refused(format!("LE-{id} is not a ledger entry")))
    }

    /// Ledger entries, oldest first: with `due` only those past their
    /// `check_after` with no outcome yet, or due again after `--too-few`;
    /// with `role` only those it made.
    pub fn ledger(&self, due: bool, role: Option<&str>) -> Result<Vec<LedgerEntry>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {LEDGER_COLUMNS} FROM ledger
             WHERE (?1 IS NULL OR by = ?1)
               AND (NOT ?2 OR (state = 'applied' AND measure IS NOT NULL AND due_at <= ?3
                               AND (outcome IS NULL OR outcome = 'too_few')))
             ORDER BY id"
        ))?;
        let rows = statement.query_map(params![role, due, self.now().0], row_entry)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    fn check_chair(&self, by: &str, what: &str) -> Result<(), StoreError> {
        let chair = self.standup_chair();
        match by == chair {
            true => Ok(()),
            false => Err(refused(format!(
                "only the stand-up's chair, {chair}, {what}"
            ))),
        }
    }

    /// `yard ledger measure`: name the figure entry `id` should move and
    /// store its value now, over the `check_after` days before now. Only
    /// the chair. Refused on a dropped entry, a figure not in the list, a
    /// repo figure with no repo and a role figure with one.
    pub fn ledger_measure(
        &self,
        id: i64,
        by: &str,
        figure: &str,
        of: &FigureOf,
        check_after: Option<i64>,
    ) -> Result<LedgerEntry, StoreError> {
        self.check_chair(by, "sets a measure")?;
        let repo_figure = REPO_FIGURES.contains(&figure);
        if !repo_figure && !ROLE_FIGURES.contains(&figure) {
            return Err(refused(format!(
                "`{figure}` is not a figure; one of: {}, {}",
                ROLE_FIGURES.join(", "),
                REPO_FIGURES.join(", ")
            )));
        }
        if repo_figure != of.repo.is_some() {
            return Err(refused(match repo_figure {
                true => format!("{figure} is a repo's figure: give --repo <owner/name>"),
                false => format!("{figure} is a role's figure: --repo is for the repo figures"),
            }));
        }
        if of.reason.is_some() && figure != "parks_per_day" {
            return Err(refused("--reason is for parks_per_day only"));
        }
        let days = check_after.unwrap_or(CHECK_AFTER_DAYS);
        if days < 1 {
            return Err(refused("--check-after is at least 1d"));
        }
        let tx = self.transaction()?;
        let entry = self.ledger_entry(id)?;
        if entry.state == "dropped" {
            return Err(refused(format!(
                "{} was dropped: nothing to measure",
                entry.name()
            )));
        }
        let of = FigureOf {
            role: match repo_figure {
                true => None,
                false => Some(of.role.clone().unwrap_or_else(|| entry.by.clone())),
            },
            ..of.clone()
        };
        let now = self.now().0;
        let measured = self.figure(figure, &of, now - days * DAY_MS, now)?;
        self.conn.execute(
            "UPDATE ledger SET measure = ?2, role = ?3, repo = ?4, reason = ?5, value_then = ?6,
                 events_then = ?7, measured_at = ?8, check_after = ?9, due_at = ?10,
                 outcome = NULL, outcome_at = NULL
             WHERE id = ?1",
            params![
                id,
                figure,
                of.role,
                of.repo,
                of.reason,
                measured.value,
                measured.events,
                now,
                days,
                now + days * DAY_MS
            ],
        )?;
        let entry = self.ledger_entry(id)?;
        tx.commit()?;
        Ok(entry)
    }

    /// `yard ledger outcome`: record what entry `id`'s change did, once it
    /// is due. Only the chair. `too_few` puts it due again after another
    /// `check_after`.
    pub fn ledger_outcome(
        &self,
        id: i64,
        by: &str,
        outcome: Outcome,
        note: &str,
    ) -> Result<LedgerEntry, StoreError> {
        self.check_chair(by, "records an outcome")?;
        if note.trim().is_empty() {
            return Err(refused("an outcome needs --text: what the figure showed"));
        }
        let tx = self.transaction()?;
        let entry = self.ledger_entry(id)?;
        let now = self.now().0;
        if entry.measure.is_none() {
            return Err(refused(format!(
                "{} has no measure: set one with `yard ledger measure`",
                entry.name()
            )));
        }
        if entry.state != "applied" {
            return Err(refused(format!(
                "{} is {}, not applied",
                entry.name(),
                entry.state
            )));
        }
        match entry.due_at {
            Some(due) if due.0 <= now => {}
            due => {
                return Err(refused(format!(
                    "{} is not due until {}",
                    entry.name(),
                    due.map_or("-".to_string(), super::shown_at)
                )));
            }
        }
        let due_at = match outcome {
            Outcome::TooFew => now + entry.check_after * DAY_MS,
            _ => entry.due_at.map_or(now, |due| due.0),
        };
        self.conn.execute(
            "UPDATE ledger SET outcome = ?2, outcome_at = ?3, note = ?4, due_at = ?5 WHERE id = ?1",
            params![id, text(&outcome)?, now, note, due_at],
        )?;
        let entry = self.ledger_entry(id)?;
        // A change that did not help is put to the role that made it, to
        // reverse or keep with a reason (section 4).
        if matches!(outcome, Outcome::NoChange | Outcome::Worse)
            && self.routing.activating.contains_key(&entry.by)
        {
            let word = match outcome {
                Outcome::Worse => "made it worse",
                _ => "changed nothing",
            };
            self.insert_post(Post {
                id: 0,
                at: self.now(),
                sender: YARDD.to_string(),
                addressee: entry.by.clone(),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: super::headed(
                    &format!(
                        "{} {word}: reverse it or keep it with a reason",
                        entry.name()
                    ),
                    &format!(
                        "{} {} {word}: {} ({}). Reverse it, or keep it and say why, in your \
                         next `improve` run or at the next stand-up.\n\n{note}",
                        entry.name(),
                        entry.change,
                        entry.figure_words(),
                        text(&outcome)?,
                    ),
                ),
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
        }
        tx.commit()?;
        Ok(entry)
    }

    /// Figure `name` over `[from, to)` for `of`.
    pub fn figure(
        &self,
        name: &str,
        of: &FigureOf,
        from: i64,
        to: i64,
    ) -> Result<Measured, StoreError> {
        if REPO_FIGURES.contains(&name) {
            return self.repo_figure(name, of, from, to);
        }
        let role = of.role.as_deref().unwrap_or_default();
        let count = |sql: &str| -> Result<i64, StoreError> {
            Ok(self
                .conn
                .query_row(sql, params![role, from, to], |row| row.get(0))?)
        };
        let ended = "FROM activations a WHERE a.role = ?1 AND a.state = 'ended'
                     AND a.ended_at >= ?2 AND a.ended_at < ?3";
        let activations = count(&format!("SELECT count(*) {ended}"))?;
        let sum = |column: &str| -> Result<Measured, StoreError> {
            let value: Option<i64> = self.conn.query_row(
                &format!("SELECT SUM(a.{column}) {ended}"),
                params![role, from, to],
                |row| row.get(0),
            )?;
            Ok(Measured {
                value: value.map(|value| value as f64),
                events: activations,
            })
        };
        let counted = |n: i64| Measured {
            value: Some(n as f64),
            events: n,
        };
        let journal_lines = || {
            count(&format!(
                "SELECT count(*) FROM journal j WHERE j.activation IN (SELECT a.id {ended})"
            ))
        };
        let lookups = |kind: &str| {
            count(&format!(
                "SELECT count(*) FROM lookups WHERE role = ?1 AND at >= ?2 AND at < ?3 AND {kind}"
            ))
        };
        let quality = matches!(
            name,
            "review_rounds_after_ruling"
                | "replaced_within_7_days"
                | "replaced_by_self"
                | "replaced_by_owner"
        );
        if quality {
            return self.quality_figure(name, role, from, to);
        }
        Ok(match name {
            "activations" => counted(activations),
            "tokens_in" | "cache_read" | "cache_write" | "tokens_out" | "wall_ms" => sum(name)?,
            "cost" => {
                let mut statement = self.conn.prepare(&format!(
                    "SELECT a.cost_usd, coalesce(a.cost_per_session, 0) = 1 AND a.resumed = 1,
                            a.resumes {ended}"
                ))?;
                let rows: Vec<(Option<f64>, bool, Option<i64>)> = statement
                    .query_map(params![role, from, to], |row| {
                        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                    })?
                    .collect::<Result<_, _>>()?;
                drop(statement);
                let mut total = None;
                for (cost, cumulative, resumes) in rows {
                    let Some(cost) = cost else { continue };
                    let earlier = match cumulative {
                        true => self.cost_before(resumes)?,
                        false => 0.0,
                    };
                    total = Some(total.unwrap_or(0.0) + cost - earlier);
                }
                Measured {
                    value: total,
                    events: activations,
                }
            }
            "unprompted_notes" => counted(count(
                "SELECT count(*) FROM posts p JOIN activations a ON a.id = p.activation
                 WHERE a.role = ?1 AND p.kind = 'post' AND p.reply_to IS NULL
                   AND p.at >= ?2 AND p.at < ?3",
            )?),
            "misses_by_self" | "misses_by_others" => {
                let by = match name {
                    "misses_by_self" => "m.by = p.sender",
                    _ => "m.by != p.sender",
                };
                counted(count(&format!(
                    "SELECT count(*) FROM misses m JOIN posts p ON p.id = m.post_id
                     WHERE p.sender = ?1 AND m.at >= ?2 AND m.at < ?3 AND {by}"
                ))?)
            }
            "journal_lines" => counted(journal_lines()?),
            "journal_lines_per_activation" => Measured {
                value: (activations > 0)
                    .then(|| journal_lines().map(|n| n as f64 / activations as f64))
                    .transpose()?,
                events: activations,
            },
            "activations_without_journal" => counted(count(&format!(
                "SELECT count(*) {ended}
                   AND NOT EXISTS (SELECT 1 FROM journal j WHERE j.activation = a.id)"
            ))?),
            "lookup_searches" => counted(lookups("kind = 'search'")?),
            "lookup_queries" => counted(lookups("kind = 'query'")?),
            "lookups_found_nothing" => {
                counted(lookups("kind IN ('search', 'query') AND rows = 0")?)
            }
            "session_shows" => counted(lookups("kind = 'session_show'")?),
            "long_sessions" => counted(count(
                "SELECT count(*) FROM session_days WHERE role = ?1
                   AND day >= zone_date(?2)
                   AND day <= zone_date(?3 - 1)",
            )?),
            _ => {
                return Err(refused(format!("`{name}` is not a figure")));
            }
        })
    }

    /// The cost recorded by the nearest run from `run` back along its
    /// session's resumes, as `yard activation cost` reads it.
    pub(super) fn cost_before(&self, mut run: Option<i64>) -> Result<f64, StoreError> {
        while let Some(id) = run {
            let (cost, resumed, earlier): (Option<f64>, bool, Option<i64>) = self.conn.query_row(
                "SELECT cost_usd, resumed, resumes FROM activations WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
            if let Some(cost) = cost {
                return Ok(cost);
            }
            run = if resumed { earlier } else { None };
        }
        Ok(0.0)
    }

    /// A `--quality` figure of `role` over the days `[from, to)` touches.
    fn quality_figure(
        &self,
        name: &str,
        role: &str,
        from: i64,
        to: i64,
    ) -> Result<Measured, StoreError> {
        let mut days = Vec::new();
        let mut day = self.day_of(Timestamp(from));
        while day.start.0 < to {
            days.push(day.date());
            day = self.day_numbered(day.number + 1);
        }
        let known: Vec<&str> = self.routing.roles.iter().map(String::as_str).collect();
        let rows = self.quality_days(&[role], &known, &days)?;
        Ok(match name {
            "review_rounds_after_ruling" => {
                let mut counts: Vec<f64> = rows
                    .iter()
                    .flat_map(|day| day.rounds.iter().map(|ruling| ruling.rounds as f64))
                    .collect();
                let events = counts.len() as i64;
                Measured {
                    value: median(&mut counts),
                    events,
                }
            }
            _ => {
                let n: usize = rows
                    .iter()
                    .map(|day| match name {
                        "replaced_within_7_days" => day.replaced.len(),
                        "replaced_by_self" => day.corrected.len(),
                        _ => day.overridden.len(),
                    })
                    .sum();
                Measured {
                    value: Some(n as f64),
                    events: n as i64,
                }
            }
        })
    }

    /// A repo figure over `[from, to)`: the median review rounds and the
    /// median hours from first claim to merge of the tickets merged in it,
    /// or the parks per day (of one reason, when given).
    fn repo_figure(
        &self,
        name: &str,
        of: &FigureOf,
        from: i64,
        to: i64,
    ) -> Result<Measured, StoreError> {
        let repo = of.repo.as_deref().unwrap_or_default();
        if name == "parks_per_day" {
            let parks: i64 = self.conn.query_row(
                "SELECT count(*) FROM events e JOIN tickets t ON t.id = e.ticket_id
                 WHERE t.repo = ?1 AND e.name = 'parked' AND e.at >= ?2 AND e.at < ?3
                   AND (?4 IS NULL OR json_extract(e.payload, '$.reason') = ?4)",
                params![repo, from, to, of.reason],
                |row| row.get(0),
            )?;
            let days = ((to - from) as f64 / DAY_MS as f64).max(1.0 / 24.0);
            return Ok(Measured {
                value: Some(parks as f64 / days),
                events: parks,
            });
        }
        let mut statement = self.conn.prepare(
            "SELECT t.id, MIN(m.at),
                    (SELECT count(*) FROM events r WHERE r.ticket_id = t.id
                       AND r.name = 'review.done' AND r.at <= MIN(m.at)),
                    (SELECT MIN(c.at) FROM events c WHERE c.ticket_id = t.id
                       AND c.name = 'claim.done')
             FROM tickets t JOIN events m ON m.ticket_id = t.id AND m.name = 'merge.done'
             WHERE t.repo = ?1 GROUP BY t.id
             HAVING MIN(m.at) >= ?2 AND MIN(m.at) < ?3",
        )?;
        let rows: Vec<(i64, i64, i64, Option<i64>)> = statement
            .query_map(params![repo, from, to], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<Result<_, _>>()?;
        let mut values: Vec<f64> = match name {
            "median_review_rounds" => rows.iter().map(|row| row.2 as f64).collect(),
            _ => rows
                .iter()
                .filter_map(|(_, merged, _, claimed)| {
                    claimed.map(|claimed| (merged - claimed) as f64 / HOUR_MS as f64)
                })
                .collect(),
        };
        let events = values.len() as i64;
        Ok(Measured {
            value: median(&mut values),
            events,
        })
    }
}

/// A stand-up's name: `SU-<id>`.
pub fn standup_name(id: i64) -> String {
    format!("SU-{id}")
}
