//! Lessons: short operational facts a role learned, each under a scope that
//! says which activations' briefs it reaches (`docs/design/roles.md`,
//! section 2c). A lesson is never edited: `--replaces` and `rescope` write a
//! new row and retire the old one in one transaction.
//!
//! Holds: Lessons (`L-<n>`) with their scopes, the lessons matching a subject
//! and the cut.
//!
//! Edit it for: `yard lesson` (`docs/design/roles.md`).

use std::fmt;

use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use super::posts::check_sender;
use super::{Store, StoreError, SweepItem, TEXT_MAX_BYTES, parsed, text};
use crate::values::ids::{TicketId, Timestamp};

/// The scope forms a lesson may name, as the refusal of any other lists
/// them.
pub const SCOPE_FORMS: &str = "always, repo:<owner/name>, tool:<name>, \
     kind:topic|post|park|due|alerts|improve|status|status_prep, park:<reason>, ticket:<id>";

/// The reasons a `park:<reason>` scope takes: every reason a `parked` event
/// can carry, and `spend.stopped` (parks.md, section 2).
pub fn park_reasons() -> Vec<String> {
    crate::values::step::ParkReason::ALL
        .iter()
        .filter_map(|reason| text(reason).ok())
        .chain([crate::values::constants::SPEND_STOPPED.to_string()])
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LessonKind {
    /// An exact command form to copy, in one code span.
    Command,
    /// How a tool, shell, guard or model name behaves.
    Quirk,
    /// Anything else.
    Fact,
}

/// What an activation is about (section 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubjectKind {
    Topic,
    Post,
    Park,
    Due,
    /// A frozen ten-minute alert sweep, keyed by batch id.
    Alerts,
    Improve,
    /// A repo's status note (section 3, "The status note"; t-1181): the
    /// id is the `status_notes` row naming the repo.
    Status,
    /// The run before a repo's status note (t-1772): the id is the
    /// `status_preps` row.
    StatusPrep,
}

impl SubjectKind {
    /// Whether an activation of this kind has its own brief, built from
    /// its inputs, in place of the subject brief of section 3: the
    /// self-improvement run and the status note.
    pub(crate) fn own_brief(self) -> bool {
        matches!(self, SubjectKind::Improve | SubjectKind::Status)
    }
}

/// A subject, written `<kind>:<id>`, or `improve` alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Subject {
    pub(crate) kind: SubjectKind,
    /// The root post, the post, the `parked` event's seq or the commitment;
    /// None for `improve`. For a `due` subject a `wake_on` trigger started,
    /// the record it matched, which `wake` names.
    pub(crate) id: Option<i64>,
    /// For a `due` subject: the record a `wake_on` trigger matched, written
    /// `due:E-<seq>`, `due:P-<id>` or `due:F-<id>`, or a sweep's reminder
    /// batch, `due:R-<id>`, or the shared sweep's, `due:S-<id>`. None for one commitment and for
    /// every other kind.
    pub(crate) wake: Option<Wake>,
}

/// The kind of record a `wake_on` trigger matched (section 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wake {
    Event,
    Post,
    /// A new ticket, for `ticket:*:new`.
    Ticket,
    /// A `due` post a repeating commitment's fire wrote, written `F-<id>`:
    /// each match of a repeating trigger is its own subject, so two matches
    /// before the first starts are two activations.
    Fire,
    /// A sweep's batch of timed reminders, written `R-<id>`.
    Reminders,
    /// One part of the shared sweep's batch of stops, reminders and alerts, written
    /// `S-<id>` (roles.md section 2a).
    Sweep,
}

impl Subject {
    /// A subject of `kind` on `id`, with no `wake_on` record.
    pub(crate) fn of(kind: SubjectKind, id: Option<i64>) -> Subject {
        Subject {
            kind,
            id,
            wake: None,
        }
    }

    /// The id as written after the kind: `4`, `E-9` or `P-4`; None for
    /// `improve`.
    pub(crate) fn written_id(&self) -> Option<String> {
        let id = self.id?;
        Some(match self.wake {
            Some(Wake::Event) => format!("E-{id}"),
            Some(Wake::Post) => format!("P-{id}"),
            Some(Wake::Ticket) => format!("t-{id}"),
            Some(Wake::Fire) => format!("F-{id}"),
            Some(Wake::Reminders) => format!("R-{id}"),
            Some(Wake::Sweep) => format!("S-{id}"),
            None => id.to_string(),
        })
    }
}

impl Subject {
    pub fn parse(written: &str) -> Result<Subject, StoreError> {
        let bad = || StoreError::BadSubject(written.to_string());
        let (kind, id) = match written.split_once(':') {
            Some((kind, id)) => (kind, Some(id)),
            None => (written, None),
        };
        let kind: SubjectKind =
            serde_json::from_value(serde_json::Value::String(kind.into())).map_err(|_| bad())?;
        let mut wake = None;
        let id = match (kind, id) {
            (SubjectKind::Improve, None) => None,
            (SubjectKind::Improve, Some(_)) | (_, None) => return Err(bad()),
            (_, Some(id)) => {
                let (prefix, digits) = ["P-", "E-", "C-", "t-", "F-", "R-", "S-"]
                    .iter()
                    .find_map(|prefix| id.strip_prefix(prefix).map(|digits| (*prefix, digits)))
                    .unwrap_or(("", id));
                if kind == SubjectKind::Due {
                    wake = match prefix {
                        "E-" => Some(Wake::Event),
                        "P-" => Some(Wake::Post),
                        "t-" => Some(Wake::Ticket),
                        "F-" => Some(Wake::Fire),
                        "R-" => Some(Wake::Reminders),
                        "S-" => Some(Wake::Sweep),
                        _ => None,
                    };
                }
                Some(
                    digits
                        .parse::<i64>()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or_else(bad)?,
                )
            }
        };
        Ok(Subject { kind, id, wake })
    }
}

impl fmt::Display for Subject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = text(&self.kind).map_err(|_| fmt::Error)?;
        match self.written_id() {
            Some(id) => write!(f, "{kind}:{id}"),
            None => write!(f, "{kind}"),
        }
    }
}

/// Where a lesson applies. Stored in its written form, `Display`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Scope {
    Always,
    Repo(String),
    Tool(String),
    Kind(SubjectKind),
    /// A park with this reason, as `park_reasons` names it.
    Park(String),
    Ticket(TicketId),
}

impl Scope {
    /// Parse a scope. Any other form is refused with the list of forms.
    pub(crate) fn parse(written: &str) -> Result<Scope, StoreError> {
        let bad = || StoreError::BadScope(written.to_string());
        if written == "always" {
            return Ok(Scope::Always);
        }
        let (form, value) = written.split_once(':').ok_or_else(bad)?;
        let word = |text: &str| {
            !text.is_empty()
                && text
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        };
        match form {
            "repo" => match value.split_once('/') {
                Some((owner, name)) if word(owner) && word(name) => {
                    Ok(Scope::Repo(value.to_string()))
                }
                _ => Err(bad()),
            },
            "tool" if word(value) => Ok(Scope::Tool(value.to_string())),
            "kind" => serde_json::from_value(serde_json::Value::String(value.into()))
                .map(Scope::Kind)
                .map_err(|_| bad()),
            "park" if park_reasons().iter().any(|reason| reason == value) => {
                Ok(Scope::Park(value.to_string()))
            }
            "park" => Err(StoreError::BadParkReason(value.to_string())),
            "ticket" => value
                .parse::<TicketId>()
                .or_else(|_| format!("t-{value}").parse())
                .map(Scope::Ticket)
                .map_err(|_| bad()),
            _ => Err(bad()),
        }
    }

    /// Parse every scope, refusing none, an unknown form, and `always` with
    /// another scope. Repeats collapse; the result is sorted.
    pub(crate) fn parse_all(written: &[String]) -> Result<Vec<Scope>, StoreError> {
        let mut scopes = written
            .iter()
            .map(|scope| Scope::parse(scope))
            .collect::<Result<Vec<_>, _>>()?;
        scopes.sort();
        scopes.dedup();
        match scopes.as_slice() {
            [] => Err(StoreError::NoScope),
            [Scope::Always] => Ok(scopes),
            _ if scopes.contains(&Scope::Always) => Err(StoreError::AlwaysWithOthers),
            _ => Ok(scopes),
        }
    }

    fn matches(&self, facts: &SubjectFacts) -> bool {
        match self {
            Scope::Always => true,
            Scope::Repo(repo) => facts.repo.as_deref() == Some(repo.as_str()),
            Scope::Tool(name) => whole_word(&facts.text, name),
            Scope::Kind(kind) => facts.kind == *kind,
            Scope::Park(reason) => facts.park_reasons.contains(reason),
            Scope::Ticket(ticket) => facts.ticket == Some(*ticket),
        }
    }
}

impl fmt::Display for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Scope::Always => write!(f, "always"),
            Scope::Repo(repo) => write!(f, "repo:{repo}"),
            Scope::Tool(name) => write!(f, "tool:{name}"),
            Scope::Kind(kind) => write!(f, "kind:{}", text(kind).map_err(|_| fmt::Error)?),
            Scope::Park(reason) => write!(f, "park:{reason}"),
            Scope::Ticket(ticket) => write!(f, "ticket:{ticket}"),
        }
    }
}

/// Whether `word` appears in `text` with no letter, digit, `_`, `-` or `.`
/// joined to either side: `gh` is in "run gh pr view" and not in "gh-ci".
pub(crate) fn whole_word(text: &str, word: &str) -> bool {
    let joins = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || "_-.".contains(c));
    text.match_indices(word).any(|(at, _)| {
        !joins(text[..at].chars().next_back()) && !joins(text[at + word.len()..].chars().next())
    })
}

/// What a lesson was learned from: a post, an event or a miss.
fn parse_evidence(written: &str) -> Result<(&'static str, i64), StoreError> {
    let bad = || StoreError::BadEvidence(written.to_string());
    let (table, id) = [
        ("P-", "posts"),
        ("E-", "events"),
        ("M-", "misses"),
        ("A-", "activations"),
        ("J-", "journal"),
        ("R-", "refusals"),
    ]
    .iter()
    .find_map(|(prefix, table)| Some((*table, written.strip_prefix(prefix)?)))
    .ok_or_else(bad)?;
    let id = id
        .parse::<i64>()
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(bad)?;
    Ok((table, id))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Lesson {
    /// Shown as `L-<id>`.
    pub(crate) id: i64,
    pub(crate) role: String,
    pub(crate) kind: LessonKind,
    /// Its scopes in written form, sorted.
    pub(crate) scopes: Vec<String>,
    pub(crate) text: String,
    pub(crate) evidence: String,
    pub(crate) created_at: Timestamp,
    pub(crate) created_by: String,
    pub(crate) activation: Option<i64>,
    pub(crate) last_applied_at: Option<Timestamp>,
    pub(crate) last_applied_activation: Option<i64>,
    pub(crate) replaces: Option<i64>,
    pub(crate) retired_at: Option<Timestamp>,
    pub(crate) retired_by: Option<String>,
    pub(crate) retired_why: Option<String>,
    pub(crate) retired_evidence: Option<String>,
}

impl Lesson {
    /// `L-<id>`.
    pub(crate) fn name(&self) -> String {
        format!("L-{}", self.id)
    }

    pub(crate) fn always(&self) -> bool {
        self.scopes.iter().any(|scope| scope == "always")
    }

    /// The line a brief renders it as: `- L-<id>: <text>`.
    pub(crate) fn line(&self) -> String {
        format!("- {}: {}\n", self.name(), self.text)
    }
}

/// The `always` lessons as a brief renders them (part 3): a heading per
/// kind, `command`, `quirk`, `fact`, and the lessons by id within each.
pub fn render_always(lessons: &[Lesson]) -> String {
    let mut sorted: Vec<&Lesson> = lessons.iter().collect();
    sorted.sort_by_key(|lesson| (lesson.kind, lesson.id));
    let mut rendered = String::new();
    let mut heading = None;
    for lesson in sorted {
        if heading != Some(lesson.kind) {
            heading = Some(lesson.kind);
            let kind = text(&lesson.kind).unwrap_or_default();
            rendered += &format!("### {kind}\n");
        }
        rendered += &lesson.line();
    }
    rendered
}

/// Part 3's heading, as the brief renders it.
pub const ALWAYS_HEADING: &str = "## Lessons, always\n\n";

/// The bytes part 3 takes in a brief for `lessons`: its heading, the
/// lessons and the closing newline. `lessons_always_max_bytes` bounds this.
pub fn always_part_len(lessons: &[Lesson]) -> usize {
    ALWAYS_HEADING.len() + render_always(lessons).len() + 1
}

/// A new lesson, or the replacement of one with `replaces`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewLesson {
    pub(crate) role: String,
    pub(crate) kind: LessonKind,
    pub(crate) scopes: Vec<String>,
    pub(crate) evidence: String,
    pub(crate) text: String,
    pub(crate) replaces: Option<i64>,
}

/// The lessons whose scope matches a subject, other than `always` ones, in
/// the order of section 2c, split where `lessons_matched_max_bytes` cuts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Matched {
    pub(crate) kept: Vec<Lesson>,
    pub(crate) left_out: Vec<Lesson>,
    /// The rendered bytes of the kept lessons.
    pub(crate) bytes: usize,
    pub(crate) budget: usize,
}

/// What a scope is matched against.
struct SubjectFacts {
    kind: SubjectKind,
    ticket: Option<TicketId>,
    repo: Option<String>,
    /// The subject's text, for `tool:` scopes.
    text: String,
    /// The reason of each stop the subject is or holds, for `park:` scopes.
    park_reasons: Vec<String>,
}

const COLUMNS: &str = "id, role, kind, text, evidence, created_at, created_by, activation, \
     last_applied_at, last_applied_activation, replaces, retired_at, retired_by, retired_why, \
     retired_evidence";

fn row_lesson(row: &Row<'_>) -> rusqlite::Result<Lesson> {
    let time = |index| -> rusqlite::Result<Option<Timestamp>> {
        Ok(row.get::<_, Option<i64>>(index)?.map(Timestamp))
    };
    Ok(Lesson {
        id: row.get(0)?,
        role: row.get(1)?,
        kind: parsed(row, 2)?,
        scopes: Vec::new(),
        text: row.get(3)?,
        evidence: row.get(4)?,
        created_at: Timestamp(row.get(5)?),
        created_by: row.get(6)?,
        activation: row.get(7)?,
        last_applied_at: time(8)?,
        last_applied_activation: row.get(9)?,
        replaces: row.get(10)?,
        retired_at: time(11)?,
        retired_by: row.get(12)?,
        retired_why: row.get(13)?,
        retired_evidence: row.get(14)?,
    })
}

/// A blank text, one over [`TEXT_MAX_BYTES`], more than one line, and a
/// `command` lesson with no code span are refused.
pub(super) fn check_lesson_text(kind: LessonKind, text: &str) -> Result<(), StoreError> {
    if text.trim().is_empty() {
        return Err(StoreError::BlankLessonText);
    }
    if text.len() > TEXT_MAX_BYTES {
        return Err(StoreError::LessonTextTooLong(text.len()));
    }
    if text.contains('\n') || text.contains('\r') {
        return Err(StoreError::LessonTextLines);
    }
    if kind == LessonKind::Command && !has_code_span(text) {
        return Err(StoreError::NoCodeSpan);
    }
    Ok(())
}

/// Whether `text` holds a code span: a backtick, then at least one
/// character, then a backtick.
fn has_code_span(text: &str) -> bool {
    let parts: Vec<&str> = text.split('`').collect();
    (1..parts.len().saturating_sub(1))
        .step_by(2)
        .any(|inside| !parts[inside].is_empty())
}

impl Store {
    /// Add a lesson, or with `replaces` replace one: the new row and the old
    /// one's retirement in one transaction. Refused, writing nothing, on a
    /// bad role, text or scope, evidence that does not exist, a replaced
    /// lesson that is not live or not the role's own, and an `always`
    /// lesson that would take the rendered `always` set past
    /// `always_max_bytes`.
    pub(crate) fn add_lesson(
        &self,
        new: &NewLesson,
        always_max_bytes: usize,
    ) -> Result<Lesson, StoreError> {
        check_sender(&new.role)?;
        check_lesson_text(new.kind, &new.text)?;
        let scopes = Scope::parse_all(&new.scopes)?;
        let tx = self.transaction()?;
        let replaced = match new.replaces {
            Some(id) => {
                let old = self.live_lesson(id)?;
                if old.role != new.role {
                    return Err(StoreError::NotOwnLesson {
                        id,
                        role: new.role.clone(),
                        owner: old.role,
                    });
                }
                Some(old)
            }
            None => None,
        };
        let lesson = self.write_lesson(new, &scopes, replaced.as_ref(), always_max_bytes)?;
        tx.commit()?;
        Ok(lesson)
    }

    /// Replace a live lesson with one of the same role, kind and text under
    /// `scopes`, learned from `evidence`, retiring the old one, in one
    /// transaction.
    pub(crate) fn rescope_lesson(
        &self,
        id: i64,
        scopes: &[String],
        evidence: &str,
        always_max_bytes: usize,
    ) -> Result<Lesson, StoreError> {
        let parsed_scopes = Scope::parse_all(scopes)?;
        let tx = self.transaction()?;
        let old = self.live_lesson(id)?;
        let new = NewLesson {
            role: old.role.clone(),
            kind: old.kind,
            scopes: scopes.to_vec(),
            evidence: evidence.to_string(),
            text: old.text.clone(),
            replaces: Some(id),
        };
        let lesson = self.write_lesson(&new, &parsed_scopes, Some(&old), always_max_bytes)?;
        tx.commit()?;
        Ok(lesson)
    }

    /// Retire a live lesson with no replacement.
    pub(crate) fn retire_lesson(
        &self,
        id: i64,
        why: &str,
        evidence: Option<&str>,
    ) -> Result<Lesson, StoreError> {
        if why.trim().is_empty() {
            return Err(StoreError::BlankLessonText);
        }
        if why.len() > TEXT_MAX_BYTES {
            return Err(StoreError::LessonTextTooLong(why.len()));
        }
        let tx = self.transaction()?;
        let old = self.live_lesson(id)?;
        if let Some(evidence) = evidence {
            self.check_evidence(evidence)?;
        }
        self.retire(&old, why, evidence)?;
        let lesson = self.lesson(id)?;
        tx.commit()?;
        Ok(lesson)
    }

    /// For the caller's transaction: check the evidence and the `always`
    /// budget, insert the lesson and its scopes, and retire `replaced`.
    pub(super) fn write_lesson(
        &self,
        new: &NewLesson,
        scopes: &[Scope],
        replaced: Option<&Lesson>,
        always_max_bytes: usize,
    ) -> Result<Lesson, StoreError> {
        self.check_evidence(&new.evidence)?;
        let always = |store: &Store| -> Result<usize, StoreError> {
            let set: Vec<Lesson> = store
                .live_lessons(&new.role)?
                .into_iter()
                .filter(|lesson| lesson.always())
                .collect();
            Ok(always_part_len(&set))
        };
        let size = always(self)?;
        let id: i64 = self.conn.query_row(
            "INSERT INTO lessons (role, kind, text, evidence, created_at, created_by, replaces,
                 activation)
             VALUES (?1, ?2, ?3, ?4, ?5, ?1, ?6, ?7) RETURNING id",
            params![
                new.role,
                text(&new.kind)?,
                new.text,
                new.evidence,
                self.now().0,
                replaced.map(|old| old.id),
                self.activation_of(&new.role)
            ],
            |row| row.get(0),
        )?;
        for scope in scopes {
            self.conn.execute(
                "INSERT INTO lesson_scopes (lesson, scope) VALUES (?1, ?2)",
                params![id, scope.to_string()],
            )?;
        }
        if let Some(old) = replaced {
            self.retire(old, &format!("replaced by L-{id}"), None)?;
        }
        // Measured on the rows as written, so the new lesson's line has its
        // real id. A refusal returns before the caller commits, so the
        // transaction rolls back and nothing is written.
        if scopes == [Scope::Always] {
            let with = always(self)?;
            if with > always_max_bytes {
                return Err(StoreError::AlwaysBudget {
                    max: always_max_bytes,
                    size,
                    with,
                });
            }
        }
        self.lesson(id)
    }

    /// Retire a lesson the caller read as live in this transaction. The
    /// update is conditional, so a lesson retired meanwhile is refused.
    pub(super) fn retire(
        &self,
        old: &Lesson,
        why: &str,
        evidence: Option<&str>,
    ) -> Result<(), StoreError> {
        let changed = self.conn.execute(
            "UPDATE lessons SET retired_at = ?2, retired_by = role, retired_why = ?3,
                 retired_evidence = ?4, retired_activation = ?5
             WHERE id = ?1 AND retired_at IS NULL",
            params![
                old.id,
                self.now().0,
                why,
                evidence,
                self.activation_of(&old.role)
            ],
        )?;
        match changed {
            1 => Ok(()),
            _ => Err(StoreError::LessonNotLive(old.id)),
        }
    }

    pub(super) fn check_evidence(&self, evidence: &str) -> Result<(), StoreError> {
        let (table, id) = parse_evidence(evidence)?;
        // The journal (roles.md section 10, ticket R14) is not built yet:
        // no journal line exists to cite.
        let built: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1)",
            [table],
            |row| row.get(0),
        )?;
        if !built {
            return Err(StoreError::NoEvidence(evidence.to_string()));
        }
        let key = match table {
            "events" => "seq",
            _ => "id",
        };
        let found: Option<i64> = self
            .conn
            .query_row(
                &format!("SELECT 1 FROM {table} WHERE {key} = ?1"),
                [id],
                |row| row.get(0),
            )
            .optional()?;
        match found {
            Some(_) => Ok(()),
            None => Err(StoreError::NoEvidence(evidence.to_string())),
        }
    }

    /// One lesson by id, live or retired.
    pub(crate) fn lesson(&self, id: i64) -> Result<Lesson, StoreError> {
        let lesson = self
            .conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM lessons WHERE id = ?1"),
                [id],
                row_lesson,
            )
            .optional()?
            .ok_or(StoreError::NoLesson(id))?;
        self.with_scopes(lesson)
    }

    pub(super) fn live_lesson(&self, id: i64) -> Result<Lesson, StoreError> {
        let lesson = self.lesson(id)?;
        match lesson.retired_at {
            None => Ok(lesson),
            Some(_) => Err(StoreError::LessonNotLive(id)),
        }
    }

    fn with_scopes(&self, mut lesson: Lesson) -> Result<Lesson, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT scope FROM lesson_scopes WHERE lesson = ?1 ORDER BY scope")?;
        lesson.scopes = statement
            .query_map([lesson.id], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(lesson)
    }

    /// Lessons by id: of `role` when given; retired ones too with `history`.
    pub(crate) fn lessons(
        &self,
        role: Option<&str>,
        history: bool,
    ) -> Result<Vec<Lesson>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM lessons
             WHERE (?1 IS NULL OR role = ?1) AND (?2 OR retired_at IS NULL)
             ORDER BY id"
        ))?;
        let rows = statement
            .query_map(params![role, history], row_lesson)?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|lesson| self.with_scopes(lesson))
            .collect()
    }

    /// A role's live lessons, by id.
    pub(crate) fn live_lessons(&self, role: &str) -> Result<Vec<Lesson>, StoreError> {
        self.lessons(Some(role), false)
    }

    /// The live lessons of `role`, other than `always` ones, whose scope
    /// matches `subject`: by `last_applied_at` newest first, never-applied
    /// ones after, newest added first, then by id; whole lessons kept in
    /// that order while their rendered lines fit `budget` bytes.
    pub(crate) fn matched_lessons(
        &self,
        role: &str,
        subject: Subject,
        budget: usize,
    ) -> Result<Matched, StoreError> {
        let facts = self.subject_facts(subject)?;
        self.matched_in(role, &facts, budget)
    }

    /// [`Store::matched_lessons`] with a `tool:` scope matched against
    /// `rendered`, the subject as the brief shows it (section 2c), and every
    /// matched lesson kept.
    pub(crate) fn matched_lessons_in(
        &self,
        role: &str,
        subject: Subject,
        rendered: &str,
    ) -> Result<Matched, StoreError> {
        let mut facts = self.subject_facts(subject)?;
        facts.text = rendered.to_string();
        self.matched_in(role, &facts, usize::MAX)
    }

    /// Whether `lesson`, live or retired, would match `subject` as the
    /// brief renders it (`rendered`, for `tool:` scopes). An `always`
    /// lesson matches nothing here: it is part of the fixed part.
    pub(crate) fn lesson_matches_in(
        &self,
        lesson: &Lesson,
        subject: Subject,
        rendered: &str,
    ) -> Result<bool, StoreError> {
        if lesson.always() {
            return Ok(false);
        }
        let mut facts = self.subject_facts(subject)?;
        facts.text = rendered.to_string();
        for scope in &lesson.scopes {
            if Scope::parse(scope)?.matches(&facts) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn matched_in(
        &self,
        role: &str,
        facts: &SubjectFacts,
        budget: usize,
    ) -> Result<Matched, StoreError> {
        let mut matched: Vec<Lesson> = Vec::new();
        for lesson in self.live_lessons(role)? {
            if lesson.always() {
                continue;
            }
            let scopes = lesson
                .scopes
                .iter()
                .map(|scope| Scope::parse(scope))
                .collect::<Result<Vec<_>, _>>()?;
            if scopes.iter().any(|scope| scope.matches(facts)) {
                matched.push(lesson);
            }
        }
        matched.sort_by_key(|lesson| {
            (
                lesson.last_applied_at.is_none(),
                std::cmp::Reverse(lesson.last_applied_at),
                // Creation time orders only the never-applied ones.
                std::cmp::Reverse(
                    lesson
                        .last_applied_at
                        .map_or(lesson.created_at, |_| Timestamp(0)),
                ),
                lesson.id,
            )
        });
        let mut bytes = 0;
        let mut kept = Vec::new();
        let mut rest = matched.into_iter();
        for lesson in rest.by_ref() {
            let line = lesson.line().len();
            if bytes + line > budget {
                let mut left_out = vec![lesson];
                left_out.extend(rest);
                return Ok(Matched {
                    kept,
                    left_out,
                    bytes,
                    budget,
                });
            }
            bytes += line;
            kept.push(lesson);
        }
        Ok(Matched {
            kept,
            left_out: Vec::new(),
            bytes,
            budget,
        })
    }

    /// How many of `role`'s lessons were added, rescoped or retired at or
    /// after `since`. A replacement counts once: its new row, not the
    /// retirement it caused.
    pub(crate) fn lessons_changed_since(
        &self,
        role: &str,
        since: Timestamp,
    ) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "SELECT (SELECT count(*) FROM lessons WHERE role = ?1 AND created_at >= ?2)
                  + (SELECT count(*) FROM lessons AS old
                     WHERE role = ?1 AND retired_at >= ?2
                       AND NOT EXISTS (SELECT 1 FROM lessons WHERE replaces = old.id))",
            params![role, since.0],
            |row| row.get(0),
        )?)
    }

    /// The facts a scope matches against. The text, for `tool:` scopes, is
    /// what the store holds for the subject: a topic's posts, a post's body,
    /// a parked ticket's title and body and the park's payload, a
    /// commitment's trigger and text.
    fn subject_facts(&self, subject: Subject) -> Result<SubjectFacts, StoreError> {
        // The repo of a `post` subject with no ticket that is a `repo`
        // decision: the post's own.
        let mut post_repo = None;
        let mut park_reasons = Vec::new();
        let (ticket, text) = match (subject.kind, subject.id) {
            (SubjectKind::Topic, Some(id)) => {
                let topic = self.topic(id)?;
                let text = std::iter::once(&topic.root)
                    .chain(&topic.replies)
                    .map(|post| post.body.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                (topic.root.ticket, text)
            }
            (SubjectKind::Post, Some(id)) => {
                let post = self.post(id)?;
                post_repo = post.decision.and_then(|reach| reach.repo);
                (post.ticket, post.body)
            }
            (SubjectKind::Park, Some(seq)) => {
                let event: Option<(i64, String, String)> = self
                    .conn
                    .query_row(
                        "SELECT ticket_id, name, payload FROM events WHERE seq = ?1",
                        [seq],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()?;
                let Some((ticket, name, payload)) = event else {
                    return Err(StoreError::NoParkEvent(seq));
                };
                if !super::parks::is_stop_event(&name) {
                    return Err(StoreError::NoParkEvent(seq));
                }
                let parsed: serde_json::Value = serde_json::from_str(&payload).unwrap_or_default();
                park_reasons.extend(super::parks::stop_reason(&name, &parsed));
                let ticket = self.ticket(TicketId(ticket))?;
                let text = format!("{}\n{}\n{payload}", ticket.title, ticket.body);
                (Some(ticket.id), text)
            }
            (SubjectKind::Due, Some(_)) if subject.wake.is_some() => {
                if let (Some(Wake::Sweep), Some(batch)) = (subject.wake, subject.id) {
                    for item in self.current_sweep_items(batch)? {
                        if let SweepItem::Stop { reason, .. } = item {
                            park_reasons.push(reason);
                        }
                    }
                }
                let (ticket, text) = self.woken_by(subject)?;
                (ticket, text)
            }
            (SubjectKind::Due, Some(id)) => {
                let commitment = self.commitment(id)?;
                let text = format!("{}\n{}", commitment.trigger, commitment.text);
                (self.commitment_ticket(&commitment)?, text)
            }
            (SubjectKind::Alerts, Some(id)) => {
                let text = self
                    .current_alert_batch_members(id)?
                    .into_iter()
                    .map(|id| self.post(id).map(|p| p.body))
                    .collect::<Result<Vec<_>, _>>()?
                    .join("\n");
                (None, text)
            }
            (SubjectKind::Improve, _) => (None, String::new()),
            // A status note matches its repo's lessons (t-1181).
            (SubjectKind::Status, Some(id)) => {
                post_repo = Some(self.status_note(id)?.repo);
                (None, String::new())
            }
            (SubjectKind::StatusPrep, Some(id)) => {
                post_repo = Some(self.status_prep(id)?.repo);
                (None, self.status_prep_items(id)?.concat())
            }
            (_, None) => return Err(StoreError::BadSubject(subject.to_string())),
        };
        let repo = match ticket {
            Some(ticket) => Some(self.ticket(ticket)?.repo),
            None => post_repo,
        };
        Ok(SubjectFacts {
            kind: subject.kind,
            ticket,
            repo,
            text,
            park_reasons,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier};
    use std::time::Duration;

    use super::*;
    use crate::store::testing::{store, ticket};
    use crate::store::{NewPost, PostKind};
    use crate::values::clock::fake::FakeClock;
    use serde_json::json;

    const BUDGET: usize = 8000;

    fn note(store: &Store, ticket: Option<TicketId>, body: &str) -> i64 {
        store
            .new_post(&NewPost {
                sender: "owner".to_string(),
                addressee: Some("flywheel".to_string()),
                kind: PostKind::Post,
                ticket,
                reply_to: None,
                body: body.to_string(),
            })
            .unwrap()
            .id
    }

    fn new(kind: LessonKind, scopes: &[&str], evidence: &str, text: &str) -> NewLesson {
        NewLesson {
            role: "flywheel".to_string(),
            kind,
            scopes: scopes.iter().map(|scope| scope.to_string()).collect(),
            evidence: evidence.to_string(),
            text: text.to_string(),
            replaces: None,
        }
    }

    fn fact(scopes: &[&str], text: &str) -> NewLesson {
        new(LessonKind::Fact, scopes, "P-1", text)
    }

    /// Every row of the lesson tables, to show a refused write changed
    /// nothing.
    fn snapshot(store: &Store) -> (Vec<Lesson>, i64) {
        let scopes = store
            .conn
            .query_row("SELECT count(*) FROM lesson_scopes", [], |row| row.get(0))
            .unwrap();
        (store.lessons(None, true).unwrap(), scopes)
    }

    #[test]
    fn the_refusal_of_a_scope_lists_every_subject_kind_the_parser_accepts() {
        // serde names every variant it takes when it refuses one.
        let refused = serde_json::from_value::<SubjectKind>(json!("?"))
            .unwrap_err()
            .to_string();
        let (_, expected) = refused.split_once("expected one of ").unwrap();
        let kinds: Vec<&str> = expected.split('`').skip(1).step_by(2).collect();
        let listed = format!("kind:{},", kinds.join("|"));
        let error = Scope::parse("kind:?").unwrap_err().to_string();
        assert!(error.contains(&listed), "{listed} is not in: {error}");
    }

    #[test]
    fn scopes_parse_to_their_written_form_and_any_other_form_is_refused() {
        for (written, shown) in [
            ("always", "always"),
            ("repo:example/yard", "repo:example/yard"),
            ("tool:gh", "tool:gh"),
            ("kind:park", "kind:park"),
            ("ticket:4", "ticket:t-4"),
            ("ticket:t-4", "ticket:t-4"),
        ] {
            assert_eq!(Scope::parse(written).unwrap().to_string(), shown);
        }
        for bad in [
            "",
            "everywhere",
            "repo:yard",
            "repo:a/b/c",
            "repo:/b",
            "tool:",
            "tool:a b",
            "kind:lane",
            "ticket:x",
            "ticket:t-0",
            "file:src",
        ] {
            let error = Scope::parse(bad).unwrap_err();
            assert!(error.to_string().contains(SCOPE_FORMS), "{bad}: {error}");
        }
        let always = ["always".to_string(), "tool:gh".to_string()];
        assert!(matches!(
            Scope::parse_all(&always),
            Err(StoreError::AlwaysWithOthers)
        ));
        assert!(matches!(Scope::parse_all(&[]), Err(StoreError::NoScope)));
    }

    #[test]
    fn subjects_parse_with_or_without_a_prefix() {
        for (written, kind, id) in [
            ("topic:4", SubjectKind::Topic, Some(4)),
            ("post:P-4", SubjectKind::Post, Some(4)),
            ("park:E-9", SubjectKind::Park, Some(9)),
            ("due:C-2", SubjectKind::Due, Some(2)),
            ("improve", SubjectKind::Improve, None),
            ("status:3", SubjectKind::Status, Some(3)),
            ("status_prep:3", SubjectKind::StatusPrep, Some(3)),
        ] {
            assert_eq!(Subject::parse(written).unwrap(), Subject::of(kind, id));
        }
        for bad in [
            "topic",
            "topic:x",
            "topic:0",
            "improve:1",
            "status",
            "lane:3",
            "",
        ] {
            assert!(Subject::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_command_lesson_needs_a_code_span() {
        assert!(has_code_span("run `yard wait`"));
        assert!(!has_code_span("no span"));
        assert!(!has_code_span("one ` tick"));
        assert!(!has_code_span("empty `` span"));
        let (store, _) = store();
        note(&store, None, "x");
        let bare = new(LessonKind::Command, &["tool:yard"], "P-1", "use yard wait");
        assert!(matches!(
            store.add_lesson(&bare, BUDGET),
            Err(StoreError::NoCodeSpan)
        ));
        let quirk = new(LessonKind::Quirk, &["tool:zsh"], "P-1", "zsh expands ?");
        store.add_lesson(&quirk, BUDGET).unwrap();
    }

    #[test]
    fn evidence_must_exist_and_be_a_post_an_event_or_a_miss() {
        let (store, _) = store();
        let t = ticket(&store, "one", &[]).id;
        note(&store, Some(t), "x");
        let seq = store
            .append_event(t, "tier.set", &serde_json::json!({}))
            .unwrap()
            .seq;
        let miss = store.add_miss(1, "context", "owner", "missed it").unwrap();
        for good in ["P-1".to_string(), format!("E-{seq}"), miss.name()] {
            let lesson = new(LessonKind::Fact, &["always"], &good, "a fact");
            store.add_lesson(&lesson, BUDGET).unwrap();
        }
        let before = snapshot(&store);
        for (bad, missing) in [
            ("P-99", true),
            ("E-99", true),
            ("M-99", true),
            ("D-1", false),
            ("P-x", false),
            ("1", false),
        ] {
            let lesson = new(LessonKind::Fact, &["always"], bad, "a fact");
            let error = store.add_lesson(&lesson, BUDGET).unwrap_err();
            match missing {
                true => assert!(matches!(error, StoreError::NoEvidence(_)), "{error}"),
                false => assert!(matches!(error, StoreError::BadEvidence(_)), "{error}"),
            }
        }
        assert_eq!(snapshot(&store), before);
    }

    #[test]
    fn text_is_one_line_of_at_most_400_bytes() {
        let (store, _) = store();
        note(&store, None, "x");
        for bad in ["", "  ", "two\nlines", &"x".repeat(401)] {
            assert!(store.add_lesson(&fact(&["always"], bad), BUDGET).is_err());
        }
        store
            .add_lesson(&fact(&["always"], &"x".repeat(400)), BUDGET)
            .unwrap();
    }

    #[test]
    fn an_always_lesson_past_the_budget_is_refused_naming_it_and_writes_nothing() {
        let (store, _) = store();
        note(&store, None, "x");
        let first = store.add_lesson(&fact(&["always"], "first"), 60).unwrap();
        let size = always_part_len(std::slice::from_ref(&first));
        let before = snapshot(&store);
        let error = store
            .add_lesson(
                &fact(&["always"], "a much longer second lesson than fits"),
                60,
            )
            .unwrap_err();
        assert!(matches!(error, StoreError::AlwaysBudget { max: 60, .. }));
        let message = error.to_string();
        assert!(message.contains("lessons_always_max_bytes"), "{message}");
        assert!(message.contains("60"), "{message}");
        assert!(message.contains(&format!("{size} bytes")), "{message}");
        assert_eq!(snapshot(&store), before);

        // A scoped lesson is not counted; rescoping it to always is.
        let scoped = store
            .add_lesson(
                &fact(&["tool:gh"], "a much longer second lesson than fits"),
                60,
            )
            .unwrap();
        let before = snapshot(&store);
        let error = store
            .rescope_lesson(scoped.id, &["always".to_string()], "P-1", 60)
            .unwrap_err();
        assert!(matches!(error, StoreError::AlwaysBudget { max: 60, .. }));
        assert_eq!(snapshot(&store), before);

        // Replacing an always lesson counts the set without the old one.
        let mut replace = fact(&["always"], "first, said again");
        replace.replaces = Some(first.id);
        store.add_lesson(&replace, 60).unwrap();
    }

    #[test]
    fn the_always_budget_counts_the_new_lesson_with_its_real_id() {
        let (store, _) = store();
        note(&store, None, "x");
        // Exactly the size of part 3 with this lesson as L-1, its heading and
        // closing newline included.
        let budget = ALWAYS_HEADING.len() + "### fact\n- L-1: fits exactly\n".len() + 1;
        let error = store
            .add_lesson(&fact(&["always"], "fits exactly"), budget - 1)
            .unwrap_err();
        assert!(matches!(error, StoreError::AlwaysBudget { .. }), "{error}");
        store
            .add_lesson(&fact(&["always"], "fits exactly"), budget)
            .unwrap();
    }

    #[test]
    fn applied_lessons_tied_on_last_applied_go_by_id_not_by_creation() {
        let (store, clock) = store();
        let post = note(&store, None, "x");
        let first = store
            .add_lesson(&fact(&["kind:post"], "older"), BUDGET)
            .unwrap();
        clock.advance(Duration::from_secs(1));
        let second = store
            .add_lesson(&fact(&["kind:post"], "newer"), BUDGET)
            .unwrap();
        store
            .conn
            .execute("UPDATE lessons SET last_applied_at = 500", [])
            .unwrap();
        let subject = Subject::of(SubjectKind::Post, Some(post));
        let matched = store.matched_lessons("flywheel", subject, BUDGET).unwrap();
        let ids: Vec<i64> = matched.kept.iter().map(|lesson| lesson.id).collect();
        assert_eq!(ids, [first.id, second.id]);
    }

    #[test]
    fn replaces_and_rescope_retire_the_old_lesson_with_the_new_row() {
        let (store, clock) = store();
        note(&store, None, "x");
        let old = store
            .add_lesson(
                &new(LessonKind::Quirk, &["tool:gh"], "P-1", "gh is slow"),
                BUDGET,
            )
            .unwrap();
        clock.advance(Duration::from_secs(1));
        let rescoped = store
            .rescope_lesson(
                old.id,
                &["tool:gh".to_string(), "repo:example/yard".to_string()],
                "P-1",
                BUDGET,
            )
            .unwrap();
        assert_eq!(rescoped.replaces, Some(old.id));
        assert_eq!(rescoped.kind, LessonKind::Quirk);
        assert_eq!(rescoped.text, "gh is slow");
        assert_eq!(rescoped.scopes, ["repo:example/yard", "tool:gh"]);
        let retired = store.lesson(old.id).unwrap();
        assert_eq!(retired.retired_at, Some(Timestamp(2_000)));
        assert_eq!(retired.retired_by.as_deref(), Some("flywheel"));
        assert_eq!(
            retired.retired_why,
            Some(format!("replaced by {}", rescoped.name()))
        );

        // A retired lesson cannot be replaced, rescoped or retired again.
        let mut again = fact(&["tool:gh"], "gh is fast");
        again.replaces = Some(old.id);
        assert!(matches!(
            store.add_lesson(&again, BUDGET),
            Err(StoreError::LessonNotLive(id)) if id == old.id
        ));
        assert!(matches!(
            store.rescope_lesson(old.id, &["tool:gh".to_string()], "P-1", BUDGET),
            Err(StoreError::LessonNotLive(_))
        ));
        assert!(matches!(
            store.retire_lesson(old.id, "moot", None),
            Err(StoreError::LessonNotLive(_))
        ));

        // Another role's lesson cannot be replaced.
        let mut theirs = again.clone();
        theirs.role = "surveyor".to_string();
        theirs.replaces = Some(rescoped.id);
        assert!(matches!(
            store.add_lesson(&theirs, BUDGET),
            Err(StoreError::NotOwnLesson { .. })
        ));

        let gone = store
            .retire_lesson(rescoped.id, "gh got faster", Some("P-1"))
            .unwrap();
        assert_eq!(gone.retired_evidence.as_deref(), Some("P-1"));
        assert!(store.live_lessons("flywheel").unwrap().is_empty());
        assert_eq!(store.lessons(None, true).unwrap().len(), 2);
        // Added, rescoped (one change), retired.
        assert_eq!(
            store
                .lessons_changed_since("flywheel", Timestamp(0))
                .unwrap(),
            3
        );
        assert_eq!(
            store
                .lessons_changed_since("flywheel", Timestamp(2_000))
                .unwrap(),
            2
        );
    }

    #[test]
    fn two_concurrent_replaces_of_one_lesson_cannot_both_succeed() {
        let dir = crate::store::testing::temp_path("lessons");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("yard.db");
        let _ = std::fs::remove_file(&path);
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&path, clock.clone()).unwrap();
        note(&store, None, "x");
        let old = store
            .add_lesson(&fact(&["tool:gh"], "old"), BUDGET)
            .unwrap();
        drop(store);

        let barrier = Arc::new(Barrier::new(2));
        let threads: Vec<_> = (0..2)
            .map(|n| {
                let (path, clock, barrier) = (path.clone(), clock.clone(), barrier.clone());
                std::thread::spawn(move || {
                    let store = Store::open(&path, clock).unwrap();
                    let mut replace = fact(&["tool:gh"], &format!("new {n}"));
                    replace.replaces = Some(old.id);
                    barrier.wait();
                    store.add_lesson(&replace, BUDGET)
                })
            })
            .collect();
        let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        let won = results.iter().filter(|result| result.is_ok()).count();
        assert_eq!(won, 1, "{results:?}");
        assert!(results.iter().any(|result| matches!(
            result,
            Err(StoreError::LessonNotLive(id)) if *id == old.id
        )));
        let store = Store::open(&path, clock).unwrap();
        assert_eq!(store.live_lessons("flywheel").unwrap().len(), 1);
        assert_eq!(store.lessons(None, true).unwrap().len(), 2);
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn matched_lessons_follow_the_scope_order_and_cut_of_section_2c() {
        let (store, clock) = store();
        let t = ticket(&store, "one", &[]).id;
        let other = ticket(&store, "two", &[]).id;
        let repo = store.ticket(t).unwrap().repo;
        let post = note(&store, Some(t), "please run gh pr view, not gh-ci");
        let add = |scopes: &[&str], text: &str| {
            clock.advance(Duration::from_secs(1));
            store.add_lesson(&fact(scopes, text), BUDGET).unwrap().id
        };
        let always = add(&["always"], "always");
        let by_tool = add(&["tool:gh"], "tool");
        let by_ticket = add(&[&format!("ticket:{t}")], "ticket");
        let by_repo = add(&[&format!("repo:{repo}")], "repo");
        let by_kind = add(&["kind:post", "tool:nothing"], "kind");
        add(&["tool:gh-ci-other"], "no tool");
        add(&[&format!("ticket:{other}")], "no ticket");
        add(&["kind:park"], "no kind");
        add(&["repo:else/where"], "no repo");
        // Applied lessons come first, newest applied first.
        let applied = |id: i64, at: i64| {
            store
                .conn
                .execute(
                    "UPDATE lessons SET last_applied_at = ?2 WHERE id = ?1",
                    params![id, at],
                )
                .unwrap();
        };
        applied(by_ticket, 50);
        applied(by_tool, 90);

        let subject = Subject::of(SubjectKind::Post, Some(post));
        let matched = store.matched_lessons("flywheel", subject, BUDGET).unwrap();
        let ids: Vec<i64> = matched.kept.iter().map(|lesson| lesson.id).collect();
        assert_eq!(ids, [by_tool, by_ticket, by_kind, by_repo]);
        assert!(!ids.contains(&always));
        assert!(matched.left_out.is_empty());

        // The cut keeps whole lessons in order while they fit.
        let two = matched.kept[0].line().len() + matched.kept[1].line().len();
        let cut = store.matched_lessons("flywheel", subject, two + 3).unwrap();
        let kept: Vec<i64> = cut.kept.iter().map(|lesson| lesson.id).collect();
        let left: Vec<i64> = cut.left_out.iter().map(|lesson| lesson.id).collect();
        assert_eq!(kept, [by_tool, by_ticket]);
        assert_eq!(left, [by_kind, by_repo]);
        assert_eq!(cut.bytes, two);

        // Another subject kind with no ticket matches only by kind or tool.
        let improve = Subject::of(SubjectKind::Improve, None);
        let none = store.matched_lessons("flywheel", improve, BUDGET).unwrap();
        assert!(none.kept.is_empty());
        assert!(matches!(
            store.matched_lessons("flywheel", Subject::of(SubjectKind::Park, Some(1)), BUDGET),
            Err(StoreError::NoParkEvent(1))
        ));
    }

    #[test]
    fn every_park_reason_is_listed() {
        use crate::values::step::ParkReason;
        // A new reason fails this match until it is added here and to
        // `ParkReason::ALL`.
        let listed = |reason: ParkReason| match reason {
            ParkReason::JobFailed
            | ParkReason::MergeConflict
            | ParkReason::CiFailed
            | ParkReason::CiMissing
            | ParkReason::PrClosed
            | ParkReason::RoundLimit
            | ParkReason::Questions
            | ParkReason::Surveyor
            | ParkReason::HeadMoved
            | ParkReason::PassFailed
            | ParkReason::MergeRefused
            | ParkReason::NoProgress
            | ParkReason::NothingBuilt
            | ParkReason::FindingStuck
            | ParkReason::BranchMissing
            | ParkReason::Stopped
            | ParkReason::Imported
            | ParkReason::Environment
            | ParkReason::Denied
            | ParkReason::HostLost
            | ParkReason::HostFit
            | ParkReason::ReadyFailed
            | ParkReason::NoIssue
            | ParkReason::WorkflowEdit
            | ParkReason::SpecGap
            | ParkReason::CauseNotFound
            | ParkReason::NoCiJob
            | ParkReason::Question
            | ParkReason::PipelineChanged
            | ParkReason::Evicted
            | ParkReason::MergeWorkflow
            | ParkReason::TooBig
            | ParkReason::PlanReview => ParkReason::ALL.contains(&reason),
        };
        assert!(ParkReason::ALL.iter().all(|reason| listed(*reason)));
        let mut unique = park_reasons();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), ParkReason::ALL.len() + 1);
    }

    #[test]
    fn a_park_scope_takes_a_known_reason_and_refuses_another_naming_the_reasons() {
        for reason in ["questions", "spec_gap", "denied", "spend.stopped"] {
            let written = format!("park:{reason}");
            assert_eq!(Scope::parse(&written).unwrap().to_string(), written);
        }
        for bad in ["park:", "park:lunch", "park:Questions"] {
            let error = Scope::parse(bad).unwrap_err();
            let shown = error.to_string();
            assert!(
                matches!(error, StoreError::BadParkReason(_)),
                "{bad}: {shown}"
            );
            assert!(shown.contains(&park_reasons().join(", ")), "{shown}");
        }
        let (store, _) = store();
        note(&store, None, "x");
        let before = snapshot(&store);
        let error = store
            .add_lesson(&fact(&["park:lunch"], "never"), BUDGET)
            .unwrap_err();
        assert!(error.to_string().contains("spec_gap"), "{error}");
        assert_eq!(snapshot(&store), before);
    }

    #[test]
    fn a_park_scope_matches_a_park_of_its_reason_and_no_other_subject() {
        let (store, _) = store();
        let t = ticket(&store, "one", &[]).id;
        let post = note(&store, Some(t), "questions about questions");
        let lesson = store
            .add_lesson(
                &fact(&["park:questions"], "rule on the filer's intent"),
                BUDGET,
            )
            .unwrap()
            .id;
        let questions = store
            .append_event(t, "parked", &json!({"reason": "questions"}))
            .unwrap();
        let spec_gap = store
            .append_event(t, "parked", &json!({"reason": "spec_gap"}))
            .unwrap();
        let kept = |subject: Subject| -> Vec<i64> {
            let matched = store.matched_lessons("flywheel", subject, BUDGET).unwrap();
            matched.kept.iter().map(|lesson| lesson.id).collect()
        };
        assert_eq!(
            kept(Subject::of(SubjectKind::Park, Some(questions.seq))),
            [lesson]
        );
        assert!(kept(Subject::of(SubjectKind::Park, Some(spec_gap.seq))).is_empty());
        // A post on the ticket, whose text names the reason, is not a park.
        assert!(kept(Subject::of(SubjectKind::Post, Some(post))).is_empty());
        let rescoped = store
            .rescope_lesson(lesson, &["park:spec_gap".to_string()], "P-1", BUDGET)
            .unwrap()
            .id;
        assert_eq!(
            kept(Subject::of(SubjectKind::Park, Some(spec_gap.seq))),
            [rescoped]
        );
        assert!(kept(Subject::of(SubjectKind::Park, Some(questions.seq))).is_empty());
    }

    #[test]
    fn the_always_budget_counts_the_heading_and_newline_the_brief_wraps_it_in() {
        let (store, _) = store();
        note(&store, None, "x");
        let first = fact(&["always"], &"a".repeat(400));
        let second = fact(&["always"], &"b".repeat(80));
        // The lines alone are 505 bytes; the part with its wrapper is 526.
        store.add_lesson(&first, 512).unwrap();
        let before = snapshot(&store);
        let error = store.add_lesson(&second, 512).unwrap_err();
        assert!(
            matches!(
                error,
                StoreError::AlwaysBudget {
                    max: 512,
                    with: 526,
                    ..
                }
            ),
            "{error}"
        );
        assert_eq!(snapshot(&store), before);
    }

    #[test]
    fn always_lessons_render_by_kind_then_id() {
        let (store, _) = store();
        note(&store, None, "x");
        for (kind, text) in [
            (LessonKind::Fact, "f1"),
            (LessonKind::Command, "`c1`"),
            (LessonKind::Quirk, "q1"),
            (LessonKind::Command, "`c2`"),
        ] {
            store
                .add_lesson(&new(kind, &["always"], "P-1", text), BUDGET)
                .unwrap();
        }
        let set = store.live_lessons("flywheel").unwrap();
        assert_eq!(
            render_always(&set),
            "### command\n- L-2: `c1`\n- L-4: `c2`\n### quirk\n- L-3: q1\n### fact\n- L-1: f1\n"
        );
    }
}
