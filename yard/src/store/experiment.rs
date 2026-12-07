//! The records the roles experiment compares (`docs/design/roles.md`,
//! sections 6 and 9): misses marked against posts, a long session's usage
//! per day, and the activations' usage per day beside it.

use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use super::posts::check_sender;
use super::{Store, StoreError, TEXT_MAX_BYTES, parsed, text};
use crate::types::{FindingId, TicketId, Timestamp};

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

/// The misses marked on one UTC day against a role's posts (section 9),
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

/// One role's activations on one UTC day, beside its long session's
/// recorded day (`yard activation cost`, section 6 of `docs/design/roles.md`).
/// An activation counts on the day it ended. A usage sum is `None` when no
/// activation of the day gave that figure.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CostDay {
    pub role: String,
    /// `YYYY-MM-DD`.
    pub day: String,
    pub activations: i64,
    /// The activations' own input plus output tokens.
    pub tokens: Option<i64>,
    /// The jobs those activations delegated (section 3, "An activation
    /// delegates"), their input plus output tokens, and how many gave no
    /// usage. `delegated_tokens` is `None` when any gave none, when any
    /// activation of the day recorded no delegated jobs at all
    /// (`delegated_unrecorded`: it ended before the migration, or its runner
    /// could not list them), or when no activation of the day did: a sum of
    /// the known rows is never shown as the day's whole.
    pub delegated_jobs: i64,
    pub delegated_tokens: Option<i64>,
    pub delegated_missing: i64,
    pub delegated_unrecorded: i64,
    pub tokens_in: Option<i64>,
    pub cache_read: Option<i64>,
    pub cache_write: Option<i64>,
    pub tokens_out: Option<i64>,
    pub wall_ms: Option<i64>,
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
    /// The long session's recorded day, if any.
    pub session: Option<SessionDay>,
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

    /// Per UTC day from `since`, oldest first, the misses marked against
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
            let day = super::commitments::format_at(at)[..10].to_string();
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
        let valid: Option<String> = self
            .conn
            .query_row("SELECT date(?1) WHERE date(?1) IS ?1", [&day.day], |row| {
                row.get(0)
            })
            .optional()?;
        if valid.is_none() {
            return Err(StoreError::BadDay(day.day.clone()));
        }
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

    /// The UTC days of the last `days`, today first, as `YYYY-MM-DD`.
    pub fn last_days(&self, days: u32) -> Result<Vec<String>, StoreError> {
        (0..days)
            .map(|back| {
                Ok(self.conn.query_row(
                    "SELECT date(?1 / 1000, 'unixepoch', ?2)",
                    params![self.now().0, format!("-{back} days")],
                    |row| row.get(0),
                )?)
            })
            .collect()
    }

    /// The cost of the nearest run, from `run` back along the chain of
    /// resumes, that recorded one; 0 when none did. The walk ends at the run
    /// that began the session (`resumed` false).
    fn last_recorded_cost(&self, mut run: Option<i64>) -> Result<f64, StoreError> {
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

    /// Each of `roles` on each of the last `days` UTC days, newest first
    /// within each role: its activations' usage and cost, its unprompted
    /// notes and the misses against its posts, beside the long session's
    /// recorded day.
    pub fn cost_days(&self, roles: &[&str], days: u32) -> Result<Vec<CostDay>, StoreError> {
        let window = self.last_days(days)?;
        let Some(first) = window.last() else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for role in roles {
            for day in &window {
                out.push(CostDay {
                    role: role.to_string(),
                    day: day.clone(),
                    activations: 0,
                    tokens: None,
                    delegated_jobs: 0,
                    delegated_tokens: None,
                    delegated_missing: 0,
                    delegated_unrecorded: 0,
                    tokens_in: None,
                    cache_read: None,
                    cache_write: None,
                    tokens_out: None,
                    wall_ms: None,
                    cost_usd: None,
                    cost_missing: 0,
                    unprompted_notes: 0,
                    misses_by_role: 0,
                    misses_by_others: 0,
                    journal_lines: 0,
                    journal_none: 0,
                    session: self.session_day(role, day)?,
                });
            }
        }
        let find = |out: &mut Vec<CostDay>, role: &str, day: &str| -> Option<usize> {
            out.iter()
                .position(|row| row.role == role && row.day == day)
        };
        let mut statement = self.conn.prepare(
            "SELECT a.role, date(a.ended_at / 1000, 'unixepoch') AS day, count(*),
                    SUM(a.tokens_in), SUM(a.cache_read), SUM(a.cache_write), SUM(a.tokens_out),
                    SUM(a.wall_ms), SUM(a.tokens), coalesce(SUM(a.delegated_jobs), 0),
                    SUM(a.delegated_counted), coalesce(SUM(a.delegated_unknown), 0),
                    coalesce(SUM(a.delegated_jobs IS NULL), 0)
             FROM activations a
             WHERE a.state = 'ended' AND date(a.ended_at / 1000, 'unixepoch') >= ?1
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
                entry.tokens = row.get(8)?;
                entry.delegated_jobs = row.get(9)?;
                entry.delegated_missing = row.get(11)?;
                entry.delegated_unrecorded = row.get(12)?;
                entry.delegated_tokens = match (entry.delegated_missing, entry.delegated_unrecorded)
                {
                    (0, 0) => row.get(10)?,
                    _ => None,
                };
            }
        }
        // One cost figure per session (P-467). A run whose cost is its
        // session's total so far, resumed from an earlier run, adds only what
        // the total grew by since the last earlier run that recorded one: a
        // run in between with no cost neither counts nor resets it.
        let mut statement = self.conn.prepare(
            "SELECT a.role, date(a.ended_at / 1000, 'unixepoch') AS day, a.cost_usd,
                    coalesce(a.cost_per_session, 0) = 1 AND a.resumed = 1, a.resumes
             FROM activations a
             WHERE a.state = 'ended' AND date(a.ended_at / 1000, 'unixepoch') >= ?1",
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
        }
        let mut statement = self.conn.prepare(
            "SELECT a.role, date(p.at / 1000, 'unixepoch') AS day, count(*)
             FROM posts p JOIN activations a ON a.id = p.activation
             WHERE p.kind = 'note' AND p.reply_to IS NULL
               AND date(p.at / 1000, 'unixepoch') >= ?1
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
            "SELECT p.sender, date(m.at / 1000, 'unixepoch') AS day,
                    SUM(m.by = p.sender), SUM(m.by != p.sender)
             FROM misses m JOIN posts p ON p.id = m.post_id
             WHERE date(m.at / 1000, 'unixepoch') >= ?1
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
            "SELECT a.role, date(a.ended_at / 1000, 'unixepoch') AS day,
                    coalesce(SUM(j.n), 0), SUM(j.n IS NULL)
             FROM activations a
             LEFT JOIN (SELECT activation, count(*) AS n FROM journal GROUP BY activation) j
               ON j.activation = a.id
             WHERE a.state = 'ended' AND date(a.ended_at / 1000, 'unixepoch') >= ?1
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
        Ok(out)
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
                kind: PostKind::Note,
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
                    kind: PostKind::Note,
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
}
