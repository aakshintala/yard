//! The records the roles experiment compares (`docs/design/roles.md`,
//! sections 6 and 9): misses marked against posts, a long session's usage
//! per day, and the activations' usage per day beside it.
//!
//! Holds: Misses (`M-<n>`; a `spec_gap` miss names a ticket, a finding and
//! `against` in place of a post, written by `yard unpark --ruling`) and session
//! days.
//!
//! Edit it for: `yard miss`, `yard session` (`docs/design/roles.md`).

use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use super::posts::check_sender;
use super::{Store, StoreError, TEXT_MAX_BYTES, parsed, text};
#[cfg(any(test, feature = "test-support"))]
use crate::values::ids::FindingId;
use crate::values::ids::{TicketId, Timestamp};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissKind {
    /// A question answered wrongly for lack of context.
    Context,
    /// A commitment missed.
    Commitment,
}

/// A post marked by `yard miss`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Miss {
    /// Shown as `M-<id>`.
    pub id: i64,
    pub post_id: i64,
    pub kind: MissKind,
    pub by: String,
    pub why: String,
    pub at: Timestamp,
}

impl Miss {
    /// `M-<id>`.
    pub fn name(&self) -> String {
        format!("M-{}", self.id)
    }
}

/// A miss a ruling on a `spec_gap` park wrote (`docs/design/review-rounds.md`,
/// section 1f): it names a ticket and finding, not a post.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg(any(test, feature = "test-support"))]
pub struct SpecGapMiss {
    pub id: i64,
    pub ticket: TicketId,
    pub finding: FindingId,
    /// A role, `questions` for the question pass, or `review`.
    pub against: String,
    /// The role that ruled.
    pub by: String,
    /// The ruling's decision name.
    pub why: String,
    pub at: Timestamp,
}

/// The misses marked on one day against a role's posts (section 9),
/// split by who marked them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MissDay {
    /// `YYYY-MM-DD`.
    pub day: String,
    /// Marked by the role itself.
    pub misses_by_role: i64,
    /// Marked by anyone else.
    pub misses_by_others: i64,
}

/// One role's long-session usage for one day.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionDay {
    pub role: String,
    /// `YYYY-MM-DD`.
    pub day: String,
    pub tokens_in: i64,
    pub cache_read: i64,
    pub cache_write: i64,
    pub tokens_out: i64,
    pub wall_ms: i64,
    pub turns: i64,
    /// The day's cost as the transcript reports it; `None` when not
    /// recorded.
    #[serde(default)]
    pub cost_usd: Option<f64>,
    pub recorded_by: String,
    pub recorded_at: Timestamp,
}

// A cost is read from a flag or JSON, which has no NaN.
impl Eq for SessionDay {}

/// One role's activations on one day, beside its long session's
/// recorded day (`yard activation cost`, section 6 of `docs/design/roles.md`).
/// An activation counts on the day it ended. A usage sum is `None` when no
/// activation of the day gave that figure.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CostDay {
    pub role: String,
    /// `YYYY-MM-DD`.
    pub day: String,
    pub activations: i64,
    pub tokens_in: Option<i64>,
    pub cache_read: Option<i64>,
    pub cache_write: Option<i64>,
    pub tokens_out: Option<i64>,
    pub wall_ms: Option<i64>,
    /// The helper jobs of the activations that ended that day
    /// (`docs/design/harness.md`, section 1): how many, and the input plus
    /// output tokens of the rows that reported usage. `delegated_tokens` is
    /// `None` when any helper gave none: a sum of the known rows is never
    /// shown as the day's whole. Both are 0 when no activation of the day
    /// started one.
    pub delegated_jobs: i64,
    pub delegated_tokens: Option<i64>,
    /// How many of those helpers gave no usage (roles.md section 3,
    /// D-223-1): the count beside an unknown `delegated_tokens`.
    pub delegated_missing: i64,
    /// The sum of one cost per harness session, as the job records give it
    /// (D-170-1, 2; P-467): a resumed run whose figure is the session's total
    /// adds only what it grew by. `None` when no run gave a cost.
    pub cost_usd: Option<f64>,
    /// The ended activations that gave no cost, so a missing figure is not
    /// read as zero.
    pub cost_missing: i64,
    /// `note` posts from the role's activations with no `reply_to`
    /// (section 9; D-170-1, 1).
    pub unprompted_notes: i64,
    /// Misses marked that day against the role's posts, by the role and by
    /// anyone else.
    pub misses_by_role: i64,
    pub misses_by_others: i64,
    /// Journal lines written by the activations that ended that day, and
    /// how many of those activations wrote none (section 9, journal use).
    pub journal_lines: i64,
    pub journal_none: i64,
    /// `yard search` and `yard query` runs by the role that day, how many
    /// of them returned no rows, and its runs of `yard session show`
    /// (section 9, lookups that found nothing).
    pub searches: i64,
    pub queries: i64,
    pub lookups_empty: i64,
    pub session_shows: i64,
    /// Tokens of the role's `improve` runs that ended that day, and of its
    /// stand-up activations apart from them (section 9, "The stand-up").
    pub improve_tokens: i64,
    pub standup_tokens: i64,
    /// The long session's recorded day, if any.
    pub session: Option<SessionDay>,
    /// Compactions that day: those `yard activation restore` recorded and
    /// the activations stopped `compacted`, beside the sessions the day's
    /// activations ran in (section 9, compactions per session).
    pub compactions: i64,
    /// The same, per session, newest session first: the sessions that
    /// compacted that day and how often each did.
    pub compactions_by_session: Vec<SessionCompactions>,
    /// The sessions with an activation that ended that day or a compaction
    /// that day.
    pub sessions: i64,
    /// The day's activations that resumed their session more than
    /// [`CACHE_LIFETIME_MS`] after its last one ended, each with its
    /// cache-write tokens.
    pub late_wakes: Vec<LateWake>,
    /// `cost_usd` as the day's sum counts it, plus the cost of the helper
    /// jobs the day's activations started, split by kind of session
    /// (`ticket`, `topic`, `post`, `dm`, `due`, `improve`).
    pub cost_by_kind: std::collections::BTreeMap<String, f64>,
    /// Cost by the run's recorded wake reason and actual model.
    #[serde(serialize_with = "wake_model_list")]
    pub cost_by_wake_model: std::collections::BTreeMap<(String, String), f64>,
    /// The median time from a ticket's `parked` event to the role's
    /// `answer` or `unpark` that ended it, over the unparks of that day.
    pub park_answer_median_ms: Option<f64>,
}

/// JSON has no tuple keys: the pairs are a list, in the map's order.
fn wake_model_list<S: serde::Serializer>(
    costs: &std::collections::BTreeMap<(String, String), f64>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    struct Pair<'a> {
        wake_reason: &'a str,
        model: &'a str,
        cost_usd: f64,
    }
    serializer.collect_seq(costs.iter().map(|((wake_reason, model), &cost_usd)| Pair {
        wake_reason,
        model,
        cost_usd,
    }))
}

/// One session's compactions on one day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionCompactions {
    /// `sessions.id`; `None` for an activation with no session.
    pub session: Option<i64>,
    pub compactions: i64,
}

/// An activation that resumed after the cache lifetime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LateWake {
    pub activation: i64,
    pub cache_write: Option<i64>,
}

/// The harness's prompt cache lifetime: a resume later than this writes
/// the whole context to the cache again (roles.md, section 10).
pub const CACHE_LIFETIME_MS: i64 = 60 * 60 * 1000;

/// The records after which an `unparked` with no `ruling` is not an answer
/// or a `yard unpark`: a settle, a diagnose again, an adoption and a filed
/// capture write one just after their own record.
const NOT_A_RULING_AFTER: [&str; 4] = [
    "findings.settled",
    "diagnose.again",
    "head.adopted",
    "capture.filed",
];

/// One role's ruling-quality figures for one day (`yard activation cost
/// --quality`, section 9 of `docs/design/roles.md`; D-198-4). The same
/// figures read a long session's day and an activation day: both come from
/// the role's posts and the tickets' records, not from the activations.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QualityDay {
    pub role: String,
    /// `YYYY-MM-DD`.
    pub day: String,
    /// The median of `rounds`' counts; `None` when none is closed.
    pub rounds_median: Option<f64>,
    /// Each `answer` or `unpark` by the role that day whose span has
    /// ended: the fix rounds from it to the ticket's next park, merge or
    /// close, leaving out the first.
    pub rounds: Vec<RulingRounds>,
    /// The answers and unparks whose span is still running: left out of
    /// the median.
    pub rounds_open: Vec<String>,
    /// The role's decision posts of that day that a decision post by another
    /// role or the owner replaced within 7 days of its own post.
    pub replaced: Vec<String>,
    /// The role's decision posts of that day that the role itself replaced
    /// within 7 days: corrections, not a pass mark.
    pub corrected: Vec<String>,
    /// Of `replaced`, those the owner replaced.
    pub overridden: Vec<String>,
    /// Objections to the role's decision posts of that day, each as
    /// `P-<objection> on P-<decision>` (section 2b).
    pub objections: Vec<String>,
    /// Ratifications of the role's major decisions of that day that carry
    /// conditions below their first line, as `P-<ratification> on
    /// P-<decision>`.
    pub conditioned: Vec<String>,
    /// The role's major decisions of that day that were objected to and
    /// then replaced.
    pub replaced_after_objection: Vec<String>,
}

/// A day's replaced decision posts: by another role or the owner, by the
/// role itself, by the owner.
type Replaced = (Vec<String>, Vec<String>, Vec<String>);

/// One answer or unpark and the review rounds that followed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RulingRounds {
    /// The ruling's decision name, or `<ticket>@<seq>` for a bare unpark.
    pub id: String,
    pub rounds: i64,
}

/// The median of `counts`, the mean of the middle two when there are an
/// even number; `None` when there are none.
fn median(counts: &[i64]) -> Option<f64> {
    let mut sorted = counts.to_vec();
    sorted.sort_unstable();
    let middle = sorted.len() / 2;
    match sorted.len() {
        0 => None,
        n if n % 2 == 1 => Some(sorted[middle] as f64),
        _ => Some((sorted[middle - 1] + sorted[middle]) as f64 / 2.0),
    }
}

fn row_miss(row: &Row<'_>) -> rusqlite::Result<Miss> {
    Ok(Miss {
        id: row.get(0)?,
        post_id: row.get(1)?,
        kind: parsed(row, 2)?,
        by: row.get(3)?,
        why: row.get(4)?,
        at: Timestamp(row.get(5)?),
    })
}

fn row_day(row: &Row<'_>) -> rusqlite::Result<SessionDay> {
    Ok(SessionDay {
        role: row.get(0)?,
        day: row.get(1)?,
        tokens_in: row.get(2)?,
        cache_read: row.get(3)?,
        cache_write: row.get(4)?,
        tokens_out: row.get(5)?,
        wall_ms: row.get(6)?,
        turns: row.get(7)?,
        recorded_by: row.get(8)?,
        recorded_at: Timestamp(row.get(9)?),
        cost_usd: row.get(10)?,
    })
}

const DAY_COLUMNS: &str = "role, day, tokens_in, cache_read, cache_write, tokens_out, wall_ms, turns, recorded_by, \
     recorded_at, cost_usd";

impl Store {
    /// Mark post `post_id` as a miss of `kind` (`context` or `commitment`),
    /// by `by`, saying why. Refused on a post that does not exist, another
    /// kind, a bad name, and a blank or overlong `why`.
    pub fn add_miss(
        &self,
        post_id: i64,
        kind: &str,
        by: &str,
        why: &str,
    ) -> Result<Miss, StoreError> {
        let kind: MissKind = serde_json::from_value(serde_json::Value::String(kind.into()))
            .map_err(|_| StoreError::BadMissKind(kind.to_string()))?;
        check_sender(by)?;
        if why.trim().is_empty() {
            return Err(StoreError::BlankWhy);
        }
        if why.len() > TEXT_MAX_BYTES {
            return Err(StoreError::LessonTextTooLong(why.len()));
        }
        let tx = self.transaction()?;
        self.post(post_id)?;
        let id: i64 = self.conn.query_row(
            "INSERT INTO misses (post_id, kind, by, why, at, activation)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) RETURNING id",
            params![
                post_id,
                text(&kind)?,
                by,
                why,
                self.now().0,
                self.activation_of(by)
            ],
            |row| row.get(0),
        )?;
        let miss = self.conn.query_row(
            "SELECT id, post_id, kind, by, why, at FROM misses WHERE id = ?1",
            [id],
            row_miss,
        )?;
        tx.commit()?;
        Ok(miss)
    }

    /// Per day from `since`, oldest first, the misses marked against
    /// `role`'s posts, by the role and by others. Only a miss that names a
    /// post counts: a `spec_gap` miss names a ticket and finding, and the
    /// System tab shows those already. A day with none is left out.
    pub fn miss_days(&self, role: &str, since: Timestamp) -> Result<Vec<MissDay>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT misses.at, misses.by = ?1 FROM misses JOIN posts ON posts.id = misses.post_id
             WHERE posts.sender = ?1 AND misses.at >= ?2 ORDER BY misses.at, misses.id",
        )?;
        let rows = statement
            .query_map(params![role, since.0], |row| {
                Ok((Timestamp(row.get(0)?), row.get::<_, bool>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut days: Vec<MissDay> = Vec::new();
        for (at, own) in rows {
            let day = self.date_of(at);
            if days.last().is_none_or(|last| last.day != day) {
                days.push(MissDay {
                    day,
                    misses_by_role: 0,
                    misses_by_others: 0,
                });
            }
            if let Some(last) = days.last_mut() {
                match own {
                    true => last.misses_by_role += 1,
                    false => last.misses_by_others += 1,
                }
            }
        }
        Ok(days)
    }

    /// The `spec_gap` misses written on `ticket`, oldest first.
    #[cfg(any(test, feature = "test-support"))]
    pub fn spec_gap_misses(&self, ticket: TicketId) -> Result<Vec<SpecGapMiss>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT id, ticket, finding, against, by, why, at FROM misses
             WHERE kind = 'spec_gap' AND ticket = ?1 ORDER BY id",
        )?;
        let misses = statement
            .query_map([ticket.0], |row| {
                Ok(SpecGapMiss {
                    id: row.get(0)?,
                    ticket: TicketId(row.get(1)?),
                    finding: FindingId(row.get(2)?),
                    against: row.get(3)?,
                    by: row.get(4)?,
                    why: row.get(5)?,
                    at: Timestamp(row.get(6)?),
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(misses)
    }

    /// Record a role's long-session usage for a day, replacing any row
    /// recorded for that day before. `recorded_at` is the store's clock.
    pub fn record_session_day(&self, day: &SessionDay) -> Result<SessionDay, StoreError> {
        check_sender(&day.role)?;
        check_sender(&day.recorded_by)?;
        let counts = [
            day.tokens_in,
            day.cache_read,
            day.cache_write,
            day.tokens_out,
            day.wall_ms,
            day.turns,
        ];
        if counts.iter().any(|count| *count < 0)
            || day
                .cost_usd
                .is_some_and(|cost| !(cost >= 0.0 && cost.is_finite()))
        {
            return Err(StoreError::NegativeCount);
        }
        let tx = self.transaction()?;
        self.check_day(&day.day)?;
        self.conn.execute(
            "INSERT INTO session_days (role, day, tokens_in, cache_read, cache_write, tokens_out,
                 wall_ms, turns, recorded_by, recorded_at, cost_usd)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT (role, day) DO UPDATE SET
                 tokens_in = excluded.tokens_in, cache_read = excluded.cache_read,
                 cache_write = excluded.cache_write, tokens_out = excluded.tokens_out,
                 wall_ms = excluded.wall_ms, turns = excluded.turns,
                 recorded_by = excluded.recorded_by, recorded_at = excluded.recorded_at,
                 cost_usd = excluded.cost_usd",
            params![
                day.role,
                day.day,
                day.tokens_in,
                day.cache_read,
                day.cache_write,
                day.tokens_out,
                day.wall_ms,
                day.turns,
                day.recorded_by,
                self.now().0,
                day.cost_usd
            ],
        )?;
        let recorded = self
            .session_day(&day.role, &day.day)?
            .ok_or_else(|| StoreError::BadDay(day.day.clone()))?;
        tx.commit()?;
        Ok(recorded)
    }

    /// A role's recorded usage for a day, if any.
    pub fn session_day(&self, role: &str, day: &str) -> Result<Option<SessionDay>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {DAY_COLUMNS} FROM session_days WHERE role = ?1 AND day = ?2"),
                params![role, day],
                row_day,
            )
            .optional()?)
    }

    /// The dates of the last `days` days in the owner's time zone, today
    /// first, as `YYYY-MM-DD`.
    pub fn last_days(&self, days: u32) -> Result<Vec<String>, StoreError> {
        let today = self.today().number;
        Ok((0..days)
            .map(|back| self.day_numbered(today - i64::from(back)).date())
            .collect())
    }

    /// The cost of the nearest run, from `run` back along the chain of
    /// resumes, that recorded one; 0 when none did. The walk ends at the run
    /// that began the session (`resumed` false).
    pub(super) fn last_recorded_cost(&self, mut run: Option<i64>) -> Result<f64, StoreError> {
        while let Some(id) = run {
            let (cost, resumed, earlier): (Option<f64>, bool, Option<i64>) = self.conn.query_row(
                "SELECT cost_usd, resumed, resumes FROM activations WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
            if let Some(cost) = cost {
                return Ok(cost);
            }
            // A run that did not resume starts its session: nothing before
            // it belongs to the same total.
            run = if resumed { earlier } else { None };
        }
        Ok(0.0)
    }

    /// Each of `roles` on each of the last `days` days, newest first
    /// within each role: its activations' usage and cost, its unprompted
    /// notes and the misses against its posts, beside the long session's
    /// recorded day.
    pub fn cost_days(&self, roles: &[&str], days: u32) -> Result<Vec<CostDay>, StoreError> {
        let window = self.last_days(days)?;
        let Some(first) = window.last() else {
            return Ok(Vec::new());
        };
        // Earlier than `first` begins: `zone_date` makes the exact cut.
        let since = self.now().0 - (i64::from(days) + 2) * 86_400_000;
        let mut out = Vec::new();
        for role in roles {
            for day in &window {
                out.push(CostDay {
                    role: role.to_string(),
                    day: day.clone(),
                    activations: 0,
                    tokens_in: None,
                    cache_read: None,
                    cache_write: None,
                    tokens_out: None,
                    wall_ms: None,
                    delegated_jobs: 0,
                    delegated_tokens: Some(0),
                    delegated_missing: 0,
                    cost_usd: None,
                    cost_missing: 0,
                    unprompted_notes: 0,
                    misses_by_role: 0,
                    misses_by_others: 0,
                    journal_lines: 0,
                    journal_none: 0,
                    searches: 0,
                    queries: 0,
                    lookups_empty: 0,
                    session_shows: 0,
                    improve_tokens: 0,
                    standup_tokens: 0,
                    session: self.session_day(role, day)?,
                    compactions: 0,
                    compactions_by_session: Vec::new(),
                    sessions: 0,
                    late_wakes: Vec::new(),
                    cost_by_kind: Default::default(),
                    cost_by_wake_model: Default::default(),
                    park_answer_median_ms: None,
                });
            }
        }
        let find = |out: &mut Vec<CostDay>, role: &str, day: &str| -> Option<usize> {
            out.iter()
                .position(|row| row.role == role && row.day == day)
        };
        let mut statement = self.conn.prepare(
            "SELECT a.role, zone_date(a.ended_at) AS day, count(*),
                    SUM(a.tokens_in), SUM(a.cache_read), SUM(a.cache_write), SUM(a.tokens_out),
                    SUM(a.wall_ms)
             FROM activations a
             WHERE a.state = 'ended' AND zone_date(a.ended_at) >= ?1
             GROUP BY a.role, day",
        )?;
        let mut rows = statement.query(params![first])?;
        while let Some(row) = rows.next()? {
            let (role, day): (String, String) = (row.get(0)?, row.get(1)?);
            if let Some(at) = find(&mut out, &role, &day) {
                let entry = &mut out[at];
                entry.activations = row.get(2)?;
                entry.tokens_in = row.get(3)?;
                entry.cache_read = row.get(4)?;
                entry.cache_write = row.get(5)?;
                entry.tokens_out = row.get(6)?;
                entry.wall_ms = row.get(7)?;
            }
        }
        // The helper jobs of the activations that ended each day: their
        // count, and the tokens of the rows that reported usage. A helper
        // with no usage leaves the day's total unknown, never a silent 0.
        let mut statement = self.conn.prepare(
            "SELECT a.role, zone_date(a.ended_at) AS day, count(*),
                    SUM(j.tokens), SUM(j.tokens IS NULL)
             FROM jobs j JOIN activations a ON a.id = j.parent
             WHERE j.kind = 'helper' AND a.state = 'ended'
               AND zone_date(a.ended_at) >= ?1
             GROUP BY a.role, day",
        )?;
        let mut rows = statement.query(params![first])?;
        while let Some(row) = rows.next()? {
            let (role, day): (String, String) = (row.get(0)?, row.get(1)?);
            if let Some(at) = find(&mut out, &role, &day) {
                let entry = &mut out[at];
                entry.delegated_jobs = row.get(2)?;
                let missing: i64 = row.get(4)?;
                entry.delegated_missing = missing;
                entry.delegated_tokens = match missing {
                    0 => row.get(3)?,
                    _ => None,
                };
            }
        }
        // The self-improvement runs' tokens, and the stand-up's apart.
        let mut statement = self.conn.prepare(&format!(
            "SELECT a.role, zone_date(a.ended_at) AS day,
                    coalesce(SUM(CASE WHEN a.subject_kind = 'improve' THEN {tokens} END), 0),
                    coalesce(SUM(CASE WHEN a.subject_kind != 'improve' AND a.standup IS NOT NULL
                                      THEN {tokens} END), 0)
             FROM activations a
             WHERE a.state = 'ended' AND zone_date(a.ended_at) >= ?1
             GROUP BY a.role, day",
            tokens = super::improve::TOKENS
        ))?;
        let mut rows = statement.query(params![first])?;
        while let Some(row) = rows.next()? {
            let (role, day): (String, String) = (row.get(0)?, row.get(1)?);
            if let Some(at) = find(&mut out, &role, &day) {
                out[at].improve_tokens = row.get(2)?;
                out[at].standup_tokens = row.get(3)?;
            }
        }
        // One cost figure per session (P-467). A run whose cost is its
        // session's total so far, resumed from an earlier run, adds only what
        // the total grew by since the last earlier run that recorded one: a
        // run in between with no cost neither counts nor resets it.
        let mut statement = self.conn.prepare(
            "SELECT a.role, zone_date(a.ended_at) AS day, a.cost_usd,
                    coalesce(a.cost_per_session, 0) = 1 AND a.resumed = 1, a.resumes,
                    coalesce(s.kind, a.subject_kind), coalesce(a.wake_reason, 'unknown'), coalesce(a.model, 'unknown')
             FROM activations a LEFT JOIN sessions s ON s.id = a.session_id
             WHERE a.state = 'ended' AND zone_date(a.ended_at) >= ?1",
        )?;
        let mut rows = statement.query(params![first])?;
        while let Some(row) = rows.next()? {
            let (role, day): (String, String) = (row.get(0)?, row.get(1)?);
            let (cost, cumulative, resumes): (Option<f64>, bool, Option<i64>) =
                (row.get(2)?, row.get(3)?, row.get(4)?);
            let Some(at) = find(&mut out, &role, &day) else {
                continue;
            };
            let entry = &mut out[at];
            let Some(cost) = cost else {
                entry.cost_missing += 1;
                continue;
            };
            let earlier = if cumulative {
                self.last_recorded_cost(resumes)?
            } else {
                0.0
            };
            entry.cost_usd = Some(entry.cost_usd.unwrap_or(0.0) + cost - earlier);
            let kind: String = row.get(5)?;
            *entry.cost_by_kind.entry(kind).or_insert(0.0) += cost - earlier;
            let pair = (row.get(6)?, row.get(7)?);
            *entry.cost_by_wake_model.entry(pair).or_insert(0.0) += cost - earlier;
        }
        // The jobs an activation started record their own cost on their own
        // rows, which the activation's figure does not hold; they count
        // under the activation's day and kind of session (roles.md section
        // 6). A helper is a run of its own, never cumulative.
        let mut statement = self.conn.prepare(
            "SELECT a.role, zone_date(a.ended_at) AS day,
                    coalesce(s.kind, a.subject_kind), SUM(j.cost_usd),
                    coalesce(a.wake_reason, 'unknown'), coalesce(j.model, 'unknown')
             FROM jobs j JOIN activations a ON a.id = j.parent
                         LEFT JOIN sessions s ON s.id = a.session_id
             WHERE j.kind = 'helper' AND j.cost_usd IS NOT NULL AND a.state = 'ended'
               AND zone_date(a.ended_at) >= ?1
             GROUP BY a.role, day, 3, 5, 6",
        )?;
        let mut rows = statement.query(params![first])?;
        while let Some(row) = rows.next()? {
            let (role, day, kind): (String, String, String) =
                (row.get(0)?, row.get(1)?, row.get(2)?);
            if let Some(at) = find(&mut out, &role, &day) {
                let cost = row.get::<_, f64>(3)?;
                *out[at].cost_by_kind.entry(kind).or_insert(0.0) += cost;
                let pair = (row.get(4)?, row.get(5)?);
                *out[at].cost_by_wake_model.entry(pair).or_insert(0.0) += cost;
            }
        }
        // The jobs a caller ran with `yard job run` outside any activation,
        // the chief or the owner's sessions (t-1211): they count under the
        // caller, on the day each job ended, as delegated jobs and as cost of
        // the kind `helper`. Usage that is unknown leaves the day unknown.
        let mut statement = self.conn.prepare(
            "SELECT j.caller, zone_date(j.ended_at) AS day, count(*),
                    SUM(j.tokens), SUM(j.tokens IS NULL), SUM(j.cost_usd),
                    SUM(j.cost_usd IS NOT NULL)
             FROM jobs j INDEXED BY jobs_called_helpers
             WHERE j.kind = 'helper' AND j.parent IS NULL AND j.caller IS NOT NULL
               AND j.ended_at IS NOT NULL
               AND j.ended_at >= ?2 AND zone_date(j.ended_at) >= ?1
             GROUP BY j.caller, day",
        )?;
        let mut rows = statement.query(params![first, since])?;
        while let Some(row) = rows.next()? {
            let (role, day): (String, String) = (row.get(0)?, row.get(1)?);
            let Some(at) = find(&mut out, &role, &day) else {
                continue;
            };
            let entry = &mut out[at];
            let (jobs, tokens, missing): (i64, Option<i64>, i64) =
                (row.get(2)?, row.get(3)?, row.get(4)?);
            entry.delegated_jobs += jobs;
            entry.delegated_missing += missing;
            entry.delegated_tokens = match (entry.delegated_missing, entry.delegated_tokens) {
                (0, Some(sum)) => Some(sum + tokens.unwrap_or(0)),
                _ => None,
            };
            let (cost, priced): (Option<f64>, i64) = (row.get(5)?, row.get(6)?);
            if let (Some(cost), true) = (cost, priced > 0) {
                entry.cost_usd = Some(entry.cost_usd.unwrap_or(0.0) + cost);
                *entry
                    .cost_by_kind
                    .entry("helper".to_string())
                    .or_insert(0.0) += cost;
            }
        }
        // Attribute standalone helpers to their own model.
        let mut statement = self.conn.prepare(
            "SELECT caller, zone_date(ended_at), coalesce(model, 'unknown'), SUM(cost_usd)
             FROM jobs INDEXED BY jobs_called_helpers
             WHERE kind = 'helper' AND parent IS NULL AND caller IS NOT NULL
               AND ended_at IS NOT NULL AND cost_usd IS NOT NULL
               AND ended_at >= ?2 AND zone_date(ended_at) >= ?1 GROUP BY 1, 2, 3",
        )?;
        let mut rows = statement.query(params![first, since])?;
        while let Some(row) = rows.next()? {
            let (role, day, model, cost): (String, String, String, f64) =
                (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
            if let Some(at) = find(&mut out, &role, &day) {
                *out[at]
                    .cost_by_wake_model
                    .entry(("helper".into(), model))
                    .or_insert(0.0) += cost;
            }
        }
        // Each compaction on the day it happened, as `restore` recorded it;
        // an activation stopped `compacted` on the day it was stopped, since
        // the compaction it did not record has no time of its own. Each is
        // counted in its session, and that session counts on the day even
        // when its activation ended on another.
        let mut statement = self.conn.prepare(
            "SELECT role, day, session_id, SUM(n) FROM (
                 SELECT a.role, zone_date(c.at) AS day,
                        coalesce(c.session_id, a.session_id) AS session_id, 1 AS n
                 FROM compactions c JOIN activations a ON a.id = c.activation
                 UNION ALL
                 SELECT a.role, zone_date(a.ended_at), a.session_id, 1
                 FROM activations a
                 WHERE a.state = 'ended' AND a.end_reason = 'compacted')
             WHERE day >= ?1
             GROUP BY role, day, session_id
             ORDER BY session_id DESC",
        )?;
        let mut sessions: std::collections::HashMap<
            (String, String),
            std::collections::BTreeSet<i64>,
        > = Default::default();
        let mut rows = statement.query(params![first])?;
        while let Some(row) = rows.next()? {
            let (role, day): (String, String) = (row.get(0)?, row.get(1)?);
            let (session, n): (Option<i64>, i64) = (row.get(2)?, row.get(3)?);
            if let Some(at) = find(&mut out, &role, &day) {
                out[at].compactions += n;
                out[at].compactions_by_session.push(SessionCompactions {
                    session,
                    compactions: n,
                });
                sessions.entry((role, day)).or_default().extend(session);
            }
        }
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT a.role, zone_date(a.ended_at) AS day, a.session_id
             FROM activations a
             WHERE a.state = 'ended' AND a.session_id IS NOT NULL
               AND zone_date(a.ended_at) >= ?1",
        )?;
        let mut rows = statement.query(params![first])?;
        while let Some(row) = rows.next()? {
            let (role, day, session): (String, String, i64) =
                (row.get(0)?, row.get(1)?, row.get(2)?);
            sessions.entry((role, day)).or_default().insert(session);
        }
        for ((role, day), sessions) in sessions {
            if let Some(at) = find(&mut out, &role, &day) {
                out[at].sessions = sessions.len() as i64;
            }
        }
        let mut statement = self.conn.prepare(
            "SELECT a.role, zone_date(a.ended_at) AS day, a.id, a.cache_write
             FROM activations a JOIN activations e ON e.id = a.resumes
             WHERE a.state = 'ended' AND a.resumed = 1
               AND zone_date(a.ended_at) >= ?1
               AND a.started_at - e.ended_at > ?2
             ORDER BY a.id",
        )?;
        let mut rows = statement.query(params![first, CACHE_LIFETIME_MS])?;
        while let Some(row) = rows.next()? {
            let (role, day): (String, String) = (row.get(0)?, row.get(1)?);
            if let Some(at) = find(&mut out, &role, &day) {
                out[at].late_wakes.push(LateWake {
                    activation: row.get(2)?,
                    cache_write: row.get(3)?,
                });
            }
        }
        // An answer or `yard unpark` answers a park: the `unparked` a settle,
        // a diagnose again, an adoption or a filed capture wrote after its own
        // record is not one ([`NOT_A_RULING_AFTER`]), as in the ruling
        // rounds.
        let skipped = NOT_A_RULING_AFTER
            .iter()
            .map(|name| format!("'{name}'"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut statement = self.conn.prepare(&format!(
            "SELECT json_extract(u.payload, '$.by'), zone_date(u.at) AS day,
                    u.at - (SELECT MAX(p.at) FROM events p
                            WHERE p.ticket_id = u.ticket_id AND p.name = 'parked'
                              AND p.seq < u.seq)
             FROM events u INDEXED BY events_unparked
             WHERE u.name = 'unparked' AND u.at >= ?2 AND zone_date(u.at) >= ?1
               AND NOT ((json_extract(u.payload, '$.ruling') IS NULL
                         OR json_extract(u.payload, '$.ruling') NOT LIKE 'D-%')
                        AND (SELECT b.name FROM events b
                             WHERE b.ticket_id = u.ticket_id AND b.seq < u.seq
                             ORDER BY b.seq DESC LIMIT 1) IN ({skipped}))"
        ))?;
        let mut waits: std::collections::HashMap<(String, String), Vec<i64>> = Default::default();
        let mut rows = statement.query(params![first, since])?;
        while let Some(row) = rows.next()? {
            let (role, day, wait): (Option<String>, String, Option<i64>) =
                (row.get(0)?, row.get(1)?, row.get(2)?);
            if let (Some(role), Some(wait)) = (role, wait) {
                waits.entry((role, day)).or_default().push(wait);
            }
        }
        for ((role, day), waits) in waits {
            if let Some(at) = find(&mut out, &role, &day) {
                out[at].park_answer_median_ms = median(&waits);
            }
        }
        let mut statement = self.conn.prepare(
            "SELECT a.role, zone_date(p.at) AS day, count(*)
             FROM posts p JOIN activations a ON a.id = p.activation
             WHERE p.kind = 'post' AND p.reply_to IS NULL
               AND zone_date(p.at) >= ?1
             GROUP BY a.role, day",
        )?;
        let mut rows = statement.query(params![first])?;
        while let Some(row) = rows.next()? {
            let (role, day): (String, String) = (row.get(0)?, row.get(1)?);
            if let Some(at) = find(&mut out, &role, &day) {
                out[at].unprompted_notes = row.get(2)?;
            }
        }
        let mut statement = self.conn.prepare(
            "SELECT p.sender, zone_date(m.at) AS day,
                    SUM(m.by = p.sender), SUM(m.by != p.sender)
             FROM misses m JOIN posts p ON p.id = m.post_id
             WHERE zone_date(m.at) >= ?1
             GROUP BY p.sender, day",
        )?;
        let mut rows = statement.query(params![first])?;
        while let Some(row) = rows.next()? {
            let (role, day): (String, String) = (row.get(0)?, row.get(1)?);
            if let Some(at) = find(&mut out, &role, &day) {
                out[at].misses_by_role = row.get(2)?;
                out[at].misses_by_others = row.get(3)?;
            }
        }
        let mut statement = self.conn.prepare(
            "SELECT a.role, zone_date(a.ended_at) AS day,
                    coalesce(SUM(j.n), 0), SUM(j.n IS NULL)
             FROM activations a
             LEFT JOIN (SELECT activation, count(*) AS n FROM journal GROUP BY activation) j
               ON j.activation = a.id
             WHERE a.state = 'ended' AND zone_date(a.ended_at) >= ?1
             GROUP BY a.role, day",
        )?;
        let mut rows = statement.query(params![first])?;
        while let Some(row) = rows.next()? {
            let (role, day): (String, String) = (row.get(0)?, row.get(1)?);
            if let Some(at) = find(&mut out, &role, &day) {
                out[at].journal_lines = row.get(2)?;
                out[at].journal_none = row.get(3)?;
            }
        }
        let mut statement = self.conn.prepare(
            "SELECT role, zone_date(at) AS day,
                    SUM(kind = 'search'), SUM(kind = 'query'),
                    SUM(kind IN ('search', 'query') AND rows = 0), SUM(kind = 'session_show')
             FROM lookups
             WHERE zone_date(at) >= ?1
             GROUP BY role, day",
        )?;
        let mut rows = statement.query(params![first])?;
        while let Some(row) = rows.next()? {
            let (role, day): (String, String) = (row.get(0)?, row.get(1)?);
            if let Some(at) = find(&mut out, &role, &day) {
                out[at].searches = row.get(2)?;
                out[at].queries = row.get(3)?;
                out[at].lookups_empty = row.get(4)?;
                out[at].session_shows = row.get(5)?;
            }
        }
        Ok(out)
    }

    /// `day` if it is a real `YYYY-MM-DD`; refused otherwise.
    pub fn check_day(&self, day: &str) -> Result<(), StoreError> {
        let valid: Option<String> = self
            .conn
            .query_row("SELECT date(?1) WHERE date(?1) IS ?1", [day], |row| {
                row.get(0)
            })
            .optional()?;
        valid
            .map(|_| ())
            .ok_or_else(|| StoreError::BadDay(day.to_string()))
    }

    /// The ruling-quality figures of each of `roles` on each of `days`
    /// (D-198-4). `known` is every configured role: a replacement counts
    /// against a role only when another of them, or the owner, wrote it.
    pub fn quality_days(
        &self,
        roles: &[&str],
        known: &[&str],
        days: &[String],
    ) -> Result<Vec<QualityDay>, StoreError> {
        for day in days {
            self.check_day(day)?;
        }
        let mut out = Vec::new();
        for role in roles {
            for day in days {
                let (rounds, rounds_open) = self.rulings_rounds(role, day)?;
                let counts: Vec<i64> = rounds.iter().map(|ruling| ruling.rounds).collect();
                let (replaced, corrected, overridden) =
                    self.replaced_decisions(role, known, day)?;
                let (objections, conditioned, replaced_after_objection) =
                    self.verdicts_on(role, day)?;
                out.push(QualityDay {
                    role: role.to_string(),
                    day: day.clone(),
                    rounds_median: median(&counts),
                    rounds,
                    rounds_open,
                    replaced,
                    corrected,
                    overridden,
                    objections,
                    conditioned,
                    replaced_after_objection,
                });
            }
        }
        Ok(out)
    }

    /// Each ruling by `role` on `day`: an `unparked` that an `answer` or an
    /// `unpark` wrote, not one a `settle`, a `diagnose again`, an adoption
    /// or a filed capture wrote with its own record just before it. It is
    /// counted with the `fix.done` records from it to whichever comes first
    /// of the ticket's next `parked`, `merge.done` and `after_merge.done`
    /// (the close, done: a `close.requested` that fails parks instead), less
    /// the first round, which the ruling itself starts. A ruling with no end
    /// yet is open.
    fn rulings_rounds(
        &self,
        role: &str,
        day: &str,
    ) -> Result<(Vec<RulingRounds>, Vec<String>), StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT ticket_id FROM events
             WHERE name = 'unparked' AND json_extract(payload, '$.by') = ?1
               AND zone_date(at) = ?2
             ORDER BY ticket_id",
        )?;
        let tickets: Vec<i64> = statement
            .query_map(params![role, day], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let (mut closed, mut open) = (Vec::new(), Vec::new());
        for ticket in tickets {
            let id = TicketId(ticket);
            let mut events = Vec::new();
            let mut after = i64::MIN;
            loop {
                let page = self.named_page(
                    id,
                    &[
                        "unparked",
                        "fix.done",
                        "parked",
                        "merge.done",
                        "after_merge.done",
                    ],
                    after,
                    128,
                )?;
                let Some(last) = page.last() else { break };
                after = last.seq;
                events.extend(page);
            }
            for (at, ruling) in events.iter().enumerate() {
                let ours = ruling.name == crate::values::constants::UNPARKED
                    && ruling.payload["by"].as_str() == Some(role)
                    && self.date_of(ruling.at) == day;
                if !ours {
                    continue;
                }
                let before_seq: Option<i64> = self.conn.query_row(
                    "SELECT seq FROM events WHERE ticket_id = ?1 AND seq < ?2 ORDER BY seq DESC LIMIT 1",
                    params![ticket, ruling.seq], |row| row.get(0),
                ).optional()?;
                let before = before_seq
                    .map(|seq| self.event_at(seq))
                    .transpose()?
                    .flatten();
                let before = before.as_ref();
                let named = ruling.payload["ruling"]
                    .as_str()
                    .filter(|name| name.starts_with("D-"));
                let answered = before.filter(|row| row.name == "questions.answered");
                if named.is_none()
                    && before.is_some_and(|row| NOT_A_RULING_AFTER.contains(&row.name.as_str()))
                {
                    continue;
                }
                let id = match (named, answered) {
                    (Some(name), _) => name.to_string(),
                    // `yard answer` records its decision first, and its
                    // `unparked` carries no `ruling`: the decision is the
                    // role's newest one before the answer's records.
                    (None, Some(answered)) => self
                        .answer_decision(TicketId(ticket), role, answered.seq)?
                        .unwrap_or_else(|| format!("{}@{}", ruling.ticket, ruling.seq)),
                    (None, None) => format!("{}@{}", ruling.ticket, ruling.seq),
                };
                let after = &events[at + 1..];
                let end = after.iter().position(|event| {
                    matches!(
                        event.name.as_str(),
                        "parked" | "merge.done" | "after_merge.done"
                    )
                });
                match end {
                    Some(end) => {
                        let fixes = after[..end]
                            .iter()
                            .filter(|event| event.name == "fix.done")
                            .count() as i64;
                        closed.push(RulingRounds {
                            id,
                            rounds: (fixes - 1).max(0),
                        });
                    }
                    None => open.push(id),
                }
            }
        }
        Ok((closed, open))
    }

    /// The decision `role` recorded for the `yard answer` whose
    /// `questions.answered` is `seq`: the role's newest on the ticket
    /// recorded before it.
    fn answer_decision(
        &self,
        ticket: TicketId,
        role: &str,
        seq: i64,
    ) -> Result<Option<String>, StoreError> {
        let n: Option<i64> = self
            .conn
            .query_row(
                "SELECT MAX(n) FROM decisions
                 WHERE ticket_id = ?1 AND COALESCE(decided_by, recorded_by) = ?2
                   AND COALESCE(after_seq, 0) < ?3",
                params![ticket.0, role, seq],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        Ok(n.map(|n| format!("D-{}-{n}", ticket.0)))
    }

    /// `role`'s decision posts of `day` that a later decision post replaced
    /// within 7 days of its own post: as `P-<id>`, those
    /// replaced by another of `known` or the owner, those the role replaced
    /// itself, and those the owner replaced. A replacement by anyone else
    /// (admin, `yardd`) counts in none. `decisions` rows have no replace
    /// path, so only posts are counted (D-198-4).
    /// The verdicts on `role`'s decision posts of `day` (section 2b): the
    /// objections, the ratifications with conditions, and the major
    /// decisions replaced after an objection.
    fn verdicts_on(&self, role: &str, day: &str) -> Result<Replaced, StoreError> {
        let pairs = |verdict: &str, conditioned: bool| -> Result<Vec<String>, StoreError> {
            let mut statement = self.conn.prepare(
                "SELECT v.id, p.id FROM posts p JOIN posts v ON v.topic = p.id
                 WHERE p.kind = 'decision' AND p.sender = ?1
                   AND zone_date(p.at) = ?2 AND v.verdict = ?3
                   AND (?4 = 0 OR (instr(v.body, char(10)) > 0
                        AND trim(substr(v.body, instr(v.body, char(10)) + 1),
                                 ' ' || char(9) || char(10) || char(13)) <> ''))
                 ORDER BY p.id, v.id",
            )?;
            let rows = statement.query_map(params![role, day, verdict, conditioned], |row| {
                Ok(format!(
                    "P-{} on P-{}",
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?
                ))
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        };
        let objections = pairs("objection", false)?;
        let conditioned = pairs("ratified", true)?;
        let mut statement = self.conn.prepare(&format!(
            "SELECT 'P-' || p.id FROM posts p
             WHERE p.kind = 'decision' AND p.sender = ?1 AND p.major = 1
               AND zone_date(p.at) = ?2
               AND EXISTS (SELECT 1 FROM posts o WHERE o.topic = p.id AND o.verdict = 'objection')
               AND EXISTS (SELECT 1 FROM posts n WHERE n.replaces = p.id AND {}
                             AND n.id > (SELECT MIN(o.id) FROM posts o
                                         WHERE o.topic = p.id AND o.verdict = 'objection'))
             ORDER BY p.id",
            super::major::stands("n")
        ))?;
        let replaced = statement
            .query_map(params![role, day], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        Ok((objections, conditioned, replaced))
    }

    fn replaced_decisions(
        &self,
        role: &str,
        known: &[&str],
        day: &str,
    ) -> Result<Replaced, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT p.id, n.sender FROM posts p JOIN posts n ON n.replaces = p.id
             WHERE p.kind = 'decision' AND n.kind = 'decision' AND p.sender = ?1
               AND zone_date(p.at) = ?2
               AND n.at <= p.at + 7 * 24 * 60 * 60 * 1000
             ORDER BY p.id, n.id",
        )?;
        let rows: Vec<(i64, String)> = statement
            .query_map(params![role, day], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let (mut replaced, mut corrected, mut overridden) = (Vec::new(), Vec::new(), Vec::new());
        let add = |list: &mut Vec<String>, id: i64| {
            let name = format!("P-{id}");
            if !list.contains(&name) {
                list.push(name);
            }
        };
        for (id, by) in rows {
            if by == role {
                add(&mut corrected, id);
                continue;
            }
            let owner = by == super::posts::OWNER;
            if owner || known.contains(&by.as_str()) {
                add(&mut replaced, id);
            }
            if owner {
                add(&mut overridden, id);
            }
        }
        Ok((replaced, corrected, overridden))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::store::testing::store;
    use crate::store::{NewPost, PostKind};

    fn day(day: &str, turns: i64) -> SessionDay {
        SessionDay {
            role: "coordinator".to_string(),
            day: day.to_string(),
            tokens_in: 1,
            cache_read: 2,
            cache_write: 3,
            tokens_out: 4,
            wall_ms: 5,
            turns,
            cost_usd: None,
            recorded_by: "admin".to_string(),
            recorded_at: Timestamp(0),
        }
    }

    #[test]
    fn a_miss_needs_a_post_a_kind_and_a_reason() {
        let (store, _) = store();
        let post = store
            .new_post(&NewPost {
                sender: "flywheel".to_string(),
                addressee: Some("owner".to_string()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: "x".to_string(),
            })
            .unwrap();
        let miss = store
            .add_miss(post.id, "commitment", "owner", "forgot t-4")
            .unwrap();
        assert_eq!(miss.name(), "M-1");
        assert_eq!(miss.kind, MissKind::Commitment);
        assert_eq!(miss.at, Timestamp(1_000));
        assert!(matches!(
            store.add_miss(99, "context", "owner", "x"),
            Err(StoreError::NoPost(99))
        ));
        assert!(matches!(
            store.add_miss(post.id, "mood", "owner", "x"),
            Err(StoreError::BadMissKind(_))
        ));
        assert!(matches!(
            store.add_miss(post.id, "context", "owner", " "),
            Err(StoreError::BlankWhy)
        ));
    }

    #[test]
    fn misses_per_day_count_those_on_the_roles_posts_split_by_who_marked_them() {
        let (store, clock) = store();
        let post = |sender: &str| {
            store
                .new_post(&NewPost {
                    sender: sender.to_string(),
                    addressee: Some("owner".to_string()),
                    kind: PostKind::Post,
                    ticket: None,
                    reply_to: None,
                    body: "x".to_string(),
                })
                .unwrap()
                .id
        };
        let (own, other) = (post("flywheel"), post("surveyor"));
        store.add_miss(own, "context", "flywheel", "a").unwrap();
        store.add_miss(own, "context", "owner", "b").unwrap();
        store.add_miss(own, "commitment", "surveyor", "c").unwrap();
        store.add_miss(other, "context", "flywheel", "d").unwrap();
        clock.advance(Duration::from_secs(24 * 60 * 60));
        store.add_miss(own, "context", "flywheel", "e").unwrap();
        let days = store.miss_days("flywheel", Timestamp(0)).unwrap();
        let rows: Vec<(&str, i64, i64)> = days
            .iter()
            .map(|day| (day.day.as_str(), day.misses_by_role, day.misses_by_others))
            .collect();
        assert_eq!(rows, [("1970-01-01", 1, 2), ("1970-01-02", 1, 0)]);
        let since = Timestamp(24 * 60 * 60 * 1000);
        assert_eq!(store.miss_days("flywheel", since).unwrap().len(), 1);
    }

    #[test]
    fn recording_a_day_twice_replaces_the_row() {
        let (store, clock) = store();
        let first = store.record_session_day(&day("2026-12-01", 10)).unwrap();
        assert_eq!(first.recorded_at, Timestamp(1_000));
        clock.advance(Duration::from_secs(1));
        let second = store.record_session_day(&day("2026-12-01", 20)).unwrap();
        assert_eq!(second.turns, 20);
        assert_eq!(second.recorded_at, Timestamp(2_000));
        assert_eq!(
            store.session_day("coordinator", "2026-12-01").unwrap(),
            Some(second)
        );
        let rows: i64 = store
            .conn
            .query_row("SELECT count(*) FROM session_days", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 1);
        for bad in ["2026-02-30", "2026-1-01", "yesterday", "2026-12-01T00:00"] {
            assert!(
                matches!(
                    store.record_session_day(&day(bad, 1)),
                    Err(StoreError::BadDay(_))
                ),
                "{bad}"
            );
        }
        assert!(matches!(
            store.record_session_day(&day("2026-12-02", -1)),
            Err(StoreError::NegativeCount)
        ));
    }

    const DAY_MS: u64 = 24 * 60 * 60 * 1000;

    #[test]
    fn ruling_rounds_use_the_immediate_predecessor_without_loading_padding() {
        let (mut store, _) = store();
        let id = crate::store::testing::ticket(&store, "one", &[]).id;
        store
            .append_event(id, "findings.settled", &serde_json::json!({}))
            .unwrap();
        store
            .append_event(id, "padding", &serde_json::json!({}))
            .unwrap();
        let unpark = store
            .append_event(id, "unparked", &serde_json::json!({"by":"coordinator"}))
            .unwrap();
        for _ in 0..100 {
            store
                .append_event(id, "padding", &serde_json::json!({}))
                .unwrap();
        }
        store
            .append_event(id, "fix.done", &serde_json::json!({}))
            .unwrap();
        store
            .append_event(id, "merge.done", &serde_json::json!({}))
            .unwrap();
        let operation = crate::store::testing::count_operation(&mut store);
        let (closed, open) = store.rulings_rounds("coordinator", "1970-01-01").unwrap();
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].id, format!("{id}@{}", unpark.seq));
        assert_eq!(closed[0].rounds, 0);
        assert!(open.is_empty());
        assert!(operation.taken().event_rows < 10);
    }

    /// The rounds figure: each answer or unpark by the role counts the fix
    /// rounds to the ticket's next park, merge or close, less the first; a
    /// span with no end is open and out of the median; another role's
    /// unpark and another day's are not the role's.
    #[test]
    fn rounds_after_a_ruling_leave_out_the_first_and_end_at_a_park_merge_or_close() {
        use crate::store::testing::ticket;
        let (store, clock) = store();
        let event = |id, name: &str, payload: serde_json::Value| {
            store.append_event(id, name, &payload).unwrap();
        };
        let unpark = |id, by: &str, ruling: Option<&str>| {
            let mut payload = serde_json::json!({ "by": by });
            if let Some(ruling) = ruling {
                payload["ruling"] = ruling.into();
            }
            event(id, "unparked", payload);
        };
        let fix = |id| event(id, "fix.done", serde_json::json!({}));
        let (merged, parked, closed, running, pending, settled) = (
            ticket(&store, "merged", &[]).id,
            ticket(&store, "parked", &[]).id,
            ticket(&store, "closed", &[]).id,
            ticket(&store, "running", &[]).id,
            ticket(&store, "pending", &[]).id,
            ticket(&store, "settled", &[]).id,
        );
        // Three rounds, then the merge: 2 after the first. A round after
        // the merge is past the span.
        unpark(merged, "coordinator", Some("D-1-1"));
        (0..3).for_each(|_| fix(merged));
        event(merged, "merge.done", serde_json::json!({}));
        fix(merged);
        // One round, then a park: 0. The next unpark runs to the close.
        unpark(parked, "coordinator", None);
        fix(parked);
        event(
            parked,
            "parked",
            serde_json::json!({ "reason": "surveyor" }),
        );
        unpark(parked, "coordinator", Some("D-2-1"));
        (0..5).for_each(|_| fix(parked));
        event(parked, "close.requested", serde_json::json!({}));
        event(parked, "after_merge.done", serde_json::json!({}));
        // No round yet, then the close: 0, not -1.
        unpark(closed, "coordinator", None);
        event(closed, "close.requested", serde_json::json!({}));
        event(closed, "after_merge.done", serde_json::json!({}));
        // A close requested and not done yet, or whose save failed: open.
        unpark(pending, "coordinator", Some("D-5-1"));
        fix(pending);
        event(pending, "close.requested", serde_json::json!({}));
        // A settle and a diagnose again write an `unparked` too: not rulings.
        event(
            settled,
            "findings.settled",
            serde_json::json!({ "by": "coordinator" }),
        );
        unpark(settled, "coordinator", None);
        event(
            settled,
            "diagnose.again",
            serde_json::json!({ "by": "coordinator" }),
        );
        unpark(settled, "coordinator", None);
        // Still running: open.
        unpark(running, "coordinator", Some("D-4-1"));
        (0..2).for_each(|_| fix(running));
        // Another role's unpark is not the coordinator's.
        unpark(running, "surveyor", None);
        clock.advance(Duration::from_millis(DAY_MS));
        unpark(merged, "coordinator", None);
        event(merged, "close.requested", serde_json::json!({}));
        event(merged, "after_merge.done", serde_json::json!({}));

        let days = ["1970-01-01".to_string()];
        let rows = store
            .quality_days(&["coordinator"], &["coordinator", "surveyor"], &days)
            .unwrap();
        let day = &rows[0];
        let counted: Vec<(&str, i64)> = day
            .rounds
            .iter()
            .map(|ruling| (ruling.id.as_str(), ruling.rounds))
            .collect();
        let parked_unpark = store
            .events(parked)
            .unwrap()
            .into_iter()
            .find(|event| event.name == "unparked")
            .unwrap()
            .seq;
        let closed_unpark = store
            .events(closed)
            .unwrap()
            .into_iter()
            .find(|event| event.name == "unparked")
            .unwrap()
            .seq;
        assert_eq!(
            counted,
            [
                ("D-1-1", 2),
                (format!("t-2@{parked_unpark}").as_str(), 0),
                ("D-2-1", 4),
                (format!("t-3@{closed_unpark}").as_str(), 0),
            ]
        );
        assert_eq!(day.rounds_open, ["D-4-1", "D-5-1"]);
        assert_eq!(day.rounds_median, Some(1.0));
        let next = store
            .quality_days(&["coordinator"], &[], &["1970-01-02".to_string()])
            .unwrap();
        assert_eq!(next[0].rounds.len(), 1);
        assert_eq!(next[0].rounds_median, Some(0.0));
        assert!(matches!(
            store.quality_days(&["coordinator"], &[], &["1970-1-2".to_string()]),
            Err(StoreError::BadDay(_))
        ));
    }

    /// The replaced figures: within 7 days of the post; by another role or the owner as replaced, by the role itself
    /// as a correction only, by the owner also as an override, by admin not
    /// at all.
    #[test]
    fn a_decision_replaced_within_7_days_counts_and_one_on_day_8_does_not() {
        use crate::store::NewReach;
        use crate::store::testing::ticket;
        let (store, clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let decide = |sender: &str, replaces: Option<i64>| {
            let new = NewPost {
                sender: sender.to_string(),
                addressee: Some("flywheel".to_string()),
                kind: PostKind::Decision,
                ticket: Some(id),
                reply_to: None,
                body: format!("{sender} rules."),
            };
            let reach = NewReach {
                replaces,
                ..NewReach::default()
            };
            store.new_post_reaching(&new, Some(&reach)).unwrap().id
        };
        let [by_other, by_itself, by_owner, late, by_admin, kept] =
            [(); 6].map(|_| decide("coordinator", None));
        decide("surveyor", Some(by_other));
        clock.advance(Duration::from_millis(DAY_MS));
        decide("coordinator", Some(by_itself));
        clock.advance(Duration::from_millis(4 * DAY_MS));
        decide("admin", Some(by_admin));
        // Day 7, its last hour.
        clock.advance(Duration::from_millis(DAY_MS + 22 * 60 * 60 * 1000));
        decide("owner", Some(by_owner));
        // Past 7 days from the post: not counted.
        clock.advance(Duration::from_millis(3 * 60 * 60 * 1000));
        decide("surveyor", Some(late));

        let rows = store
            .quality_days(
                &["coordinator", "surveyor"],
                &["coordinator", "surveyor"],
                &["1970-01-01".to_string()],
            )
            .unwrap();
        let name = |id: i64| format!("P-{id}");
        let coordinator = &rows[0];
        assert_eq!(coordinator.replaced, [name(by_other), name(by_owner)]);
        assert_eq!(coordinator.corrected, [name(by_itself)]);
        assert_eq!(coordinator.overridden, [name(by_owner)]);
        assert!(!coordinator.replaced.contains(&name(kept)));
        let surveyor = &rows[1];
        assert!(surveyor.replaced.is_empty() && surveyor.corrected.is_empty());
    }

    /// The window is 7 days from the original post, not to a midnight: a
    /// decision posted at 23:00 and replaced 167 hours on counts; one
    /// replaced 169 hours on does not.
    #[test]
    fn the_replacement_window_runs_7_days_from_the_post() {
        use crate::store::NewReach;
        use crate::store::testing::ticket;
        const HOUR: u64 = 60 * 60 * 1000;
        let (store, clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let decide = |sender: &str, replaces: Option<i64>| {
            let new = NewPost {
                sender: sender.to_string(),
                addressee: Some("flywheel".to_string()),
                kind: PostKind::Decision,
                ticket: Some(id),
                reply_to: None,
                body: format!("{sender} rules."),
            };
            let reach = NewReach {
                replaces,
                ..NewReach::default()
            };
            store.new_post_reaching(&new, Some(&reach)).unwrap().id
        };
        clock.advance(Duration::from_millis(23 * HOUR));
        let (inside, outside) = (decide("coordinator", None), decide("coordinator", None));
        clock.advance(Duration::from_millis(167 * HOUR));
        decide("surveyor", Some(inside));
        clock.advance(Duration::from_millis(2 * HOUR));
        decide("surveyor", Some(outside));
        let rows = store
            .quality_days(
                &["coordinator"],
                &["coordinator", "surveyor"],
                &["1970-01-01".to_string()],
            )
            .unwrap();
        assert_eq!(rows[0].replaced, [format!("P-{inside}")]);
    }

    /// A real `yard answer` leaves `unparked` with no `ruling`; the report
    /// still lists the answer's decision id, open or ended.
    #[test]
    fn an_answer_is_listed_by_its_decision_id() {
        use crate::store::DecisionKind;
        use crate::store::testing::ticket;
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let answer = |text: &str| {
            store
                .record_answer(
                    id,
                    DecisionKind::Role,
                    "coordinator",
                    text,
                    |_| Ok(Vec::new()),
                    |_| {
                        vec![
                            (
                                "questions.answered".to_string(),
                                serde_json::json!({ "by": "coordinator" }),
                            ),
                            (
                                "unparked".to_string(),
                                serde_json::json!({ "by": "coordinator" }),
                            ),
                        ]
                    },
                )
                .unwrap()
        };
        let first = answer("one");
        store
            .append_event(id, "fix.done", &serde_json::json!({}))
            .unwrap();
        store
            .append_event(id, "parked", &serde_json::json!({ "reason": "questions" }))
            .unwrap();
        let second = answer("two");
        let rows = store
            .quality_days(&["coordinator"], &[], &["1970-01-01".to_string()])
            .unwrap();
        let counted: Vec<&str> = rows[0].rounds.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(counted, [first.name().as_str()]);
        assert_eq!(rows[0].rounds_open, [second.name()]);
    }

    /// roles.md section 2b (R19): per role and day, the objections to its
    /// decisions, the ratifications of them that carry conditions, and its
    /// major decisions replaced after an objection, each with its ids.
    #[test]
    fn quality_counts_objections_conditioned_ratifications_and_replacements_after_one() {
        use crate::store::NewReach;
        use crate::store::testing::ticket;
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let decide = |major: bool, replaces: Option<i64>| {
            let new = NewPost {
                sender: "surveyor".to_string(),
                addressee: Some("flywheel".to_string()),
                kind: PostKind::Decision,
                ticket: Some(id),
                reply_to: None,
                body: "Rule.".to_string(),
            };
            let reach = NewReach {
                major,
                replaces,
                ..NewReach::default()
            };
            store
                .new_post_with(&new, &[], (None, None), Some(&reach))
                .unwrap()
                .id
        };
        let reply = |sender: &str, decision: i64, body: String| {
            let new = NewPost {
                sender: sender.to_string(),
                addressee: None,
                kind: PostKind::Post,
                ticket: None,
                reply_to: Some(decision),
                body,
            };
            store.new_post(&new).unwrap().id
        };
        let bare = decide(true, None);
        reply("flywheel", bare, format!("RATIFIED {bare}"));
        let conditioned = decide(true, None);
        let with = reply(
            "flywheel",
            conditioned,
            format!("RATIFIED {conditioned}\nOnly here."),
        );
        let objected = decide(true, None);
        let objection = reply("switchyard", objected, format!("OBJECTION {objected}\nNo."));
        let minor = decide(false, None);
        let on_minor = reply("flywheel", minor, format!("OBJECTION {minor}\nWhy?"));
        // A replacement that stands counts; one awaiting its ratifier does not.
        decide(false, Some(objected));
        let pending_objected = decide(true, None);
        reply(
            "switchyard",
            pending_objected,
            format!("OBJECTION {pending_objected}"),
        );
        decide(true, Some(pending_objected));
        let rows = store
            .quality_days(&["surveyor"], &[], &["1970-01-01".to_string()])
            .unwrap();
        let row = &rows[0];
        assert_eq!(
            row.objections,
            [
                format!("P-{objection} on P-{objected}"),
                format!("P-{on_minor} on P-{minor}"),
                format!("P-{} on P-{pending_objected}", pending_objected + 1),
            ]
        );
        assert_eq!(row.conditioned, [format!("P-{with} on P-{conditioned}")]);
        assert_eq!(row.replaced_after_objection, [format!("P-{objected}")]);
    }
}
