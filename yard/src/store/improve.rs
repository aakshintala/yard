//! The self-improvement run's records (`docs/design/roles.md`, section 4;
//! ticket R8): the `refusals` table, when a role's run is due, its period,
//! and each input's entries, rendered whole. The improvement engine fits them
//! to their budgets.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{OptionalExtension, params};

use super::{Post, Store, StoreError, Subject, SubjectKind};
use crate::values::ids::Timestamp;
use crate::values::text::{cut, plain, when};

/// The label a ticket an `improve` activation filed carries.
pub(crate) const IMPROVE_LABEL: &str = "improve";

/// A period reaches back at most this far, and so does the owner's input.
const WEEK_MS: i64 = 7 * 24 * 60 * 60 * 1000;
const HOUR_MS: i64 = 60 * 60 * 1000;
/// The roles post `p` names: its addressee, its tags and the writer of the
/// post it quotes, a job's post aside. `reply_to` is not read: a reply that
/// quotes nothing has the thread's root there.
const NAMED: &str = "SELECT name FROM (
        SELECT p.addressee AS name
        UNION ALL SELECT value FROM json_each(p.tags)
        UNION ALL SELECT q.sender FROM posts q WHERE q.id = p.quote AND q.lane = 0)
    WHERE name NOT IN ('', 'all', 'owner', 'yardd')";
/// An owner's post is cut at this many bytes.
const OWNER_ENTRY_MAX: usize = 1000;
/// Bytes of a missed post shown, and of a retried activation's final text.
const MISSED_POST_MAX: usize = 300;
const FINAL_TEXT_MAX: usize = 600;
/// Bytes of a decision's text in a pair, and of a question or alert.
const PAIR_TEXT_MAX: usize = 200;
/// The costliest activations the cost input lists.
const COSTLIEST: usize = 10;
/// Two `ticket` decisions recur when they share a run of this many words.
pub(crate) const SHARED_WORDS: usize = 8;

/// An activation's tokens: the sum of its four usage fields when it has
/// any (the live runner's `tokens` leaves the cache out), else its reported
/// total, which is all a running activation has.
pub(super) const TOKENS: &str = "(CASE WHEN tokens_in IS NOT NULL OR cache_read IS NOT NULL
                          OR cache_write IS NOT NULL OR tokens_out IS NOT NULL
     THEN COALESCE(tokens_in, 0) + COALESCE(cache_read, 0) + COALESCE(cache_write, 0)
          + COALESCE(tokens_out, 0)
     ELSE COALESCE(tokens, 0) END)";

/// Whether activation `a` wrote anything a role's token can: a post, a
/// lesson added or retired, a commitment added or closed, a ticket or a miss.
const WROTE: &str = "(EXISTS (SELECT 1 FROM posts WHERE activation = a.id)
     OR EXISTS (SELECT 1 FROM lessons WHERE activation = a.id OR retired_activation = a.id)
     OR EXISTS (SELECT 1 FROM commitments WHERE activation = a.id OR closed_activation = a.id)
     OR EXISTS (SELECT 1 FROM tickets WHERE activation = a.id)
     OR EXISTS (SELECT 1 FROM misses WHERE activation = a.id))";

/// What a run reviews: from `since` to `now`, and the last run's report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImprovePeriod {
    pub(crate) since: Timestamp,
    pub(crate) now: Timestamp,
    pub(crate) report: Option<Post>,
}

impl Store {
    /// Record a `yard` command yardd refused from activation `activation`.
    pub(crate) fn record_refusal(
        &self,
        activation: i64,
        command: &str,
        error: &str,
    ) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "INSERT INTO refusals (activation, command, error, at) VALUES (?1, ?2, ?3, ?4)
             RETURNING id",
            params![activation, command, error, self.now().0],
            |row| row.get(0),
        )?)
    }

    /// Whether activation `id` posted a report: an `improve` run settles
    /// by its report, the next run's input.
    pub(super) fn improve_reported(&self, id: i64) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM posts p JOIN activations a ON a.id = p.activation
                            WHERE p.activation = ?1 AND p.kind = 'post' AND p.sender = a.role)",
            [id],
            |row| row.get(0),
        )?)
    }

    /// Queue an `improve` activation for each activating role whose run is
    /// due: one is due at each hour since the epoch its
    /// `improve_every_hours` divides, and is missed when the role's last
    /// `improve` started before the latest due time (D-173-1, 5): one queued
    /// before it that started after it is not missed. A role with no
    /// activation yet, or with one `improve` queued or running, gets none.
    /// Nothing is stored: a restart runs a missed one once. Returns the
    /// ids queued.
    pub(crate) fn queue_due_improve(&self) -> Result<Vec<i64>, StoreError> {
        let now = self.now().0;
        let tx = self.transaction()?;
        let mut queued = Vec::new();
        let roles: Vec<(String, u64)> = self
            .routing
            .activating
            .iter()
            .map(|(role, activating)| (role.clone(), activating.improve_every_hours))
            .collect();
        for (role, every) in roles {
            if every == 0 {
                continue;
            }
            let period = (every as i64).saturating_mul(HOUR_MS);
            let due = now - now.rem_euclid(period);
            let (last, first, live): (Option<i64>, Option<i64>, bool) = self.conn.query_row(
                "SELECT (SELECT MAX(COALESCE(started_at, queued_at)) FROM activations
                         WHERE role = ?1 AND subject_kind = 'improve'),
                        (SELECT MIN(queued_at) FROM activations WHERE role = ?1),
                        EXISTS (SELECT 1 FROM activations WHERE role = ?1
                                AND subject_kind = 'improve' AND state IN ('queued', 'running'))",
                [&role],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
            let Some(reference) = last.or(first) else {
                continue;
            };
            if live || reference >= due {
                continue;
            }
            let subject = Subject::of(SubjectKind::Improve, None);
            if let Some(id) = self.queue_activation(&role, subject, None, false, "yardd")? {
                queued.push(id);
            }
        }
        // The runs queued at this tick are one stand-up's (section 4).
        self.start_standup(&queued)?;
        tx.commit()?;
        Ok(queued)
    }

    /// The period `role`'s run reviews: from the start of its last
    /// `improve` activation that ended with a report (not `failed` or
    /// `timeout`), else from its first activation, and at most 7 days.
    pub fn improve_period(&self, role: &str) -> Result<ImprovePeriod, StoreError> {
        let now = self.now();
        let floor = now.0 - WEEK_MS;
        let last: Option<(i64, i64)> = self
            .conn
            .query_row(
                "SELECT a.started_at,
                        (SELECT MAX(p.id) FROM posts p WHERE p.activation = a.id
                           AND p.kind = 'post' AND p.sender = a.role)
                 FROM activations a
                 WHERE a.role = ?1 AND a.subject_kind = 'improve' AND a.state = 'ended'
                   AND a.end_reason NOT IN ('failed', 'timeout') AND a.started_at IS NOT NULL
                   AND EXISTS (SELECT 1 FROM posts p WHERE p.activation = a.id
                               AND p.kind = 'post' AND p.sender = a.role)
                 ORDER BY a.started_at DESC, a.id DESC LIMIT 1",
                [role],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (start, report) = match last {
            Some((started, post)) => (started, Some(self.post(post)?)),
            None => {
                let first: Option<i64> = self.conn.query_row(
                    "SELECT MIN(queued_at) FROM activations WHERE role = ?1",
                    [role],
                    |row| row.get(0),
                )?;
                (first.unwrap_or(now.0), None)
            }
        };
        Ok(ImprovePeriod {
            since: Timestamp(start.max(floor)),
            now,
            report,
        })
    }

    /// The owner's words: every `post` and `answer` from `owner` to `role`
    /// in the last 7 days, newest first, each cut at 1,000 bytes, marked
    /// new when in the period. One that names roles ([`NAMED`]) is to those
    /// only; one that names none goes by its thread
    /// ([`Store::owner_thread_is_to`]) (D-1793-1).
    pub(crate) fn improve_owner(
        &self,
        role: &str,
        period: &ImprovePeriod,
    ) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT p.id, p.kind, p.at, p.body, EXISTS ({NAMED}), ?1 IN ({NAMED})
             FROM posts p
             WHERE p.sender = ?3 AND p.kind IN ('post', 'answer') AND p.at >= ?2
             ORDER BY p.at DESC, p.id DESC"
        ))?;
        let mut rows = statement.query(params![role, period.now.0 - WEEK_MS, super::OWNER])?;
        let mut entries = Vec::new();
        while let Some(row) = rows.next()? {
            let (id, kind, at, body): (i64, String, i64, String) =
                (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
            let (names_any, names_role): (bool, bool) = (row.get(4)?, row.get(5)?);
            let to_role = match names_any {
                true => names_role,
                false => self.owner_thread_is_to(id, role)?,
            };
            if !to_role {
                continue;
            }
            let new = if at >= period.since.0 { " (new)" } else { "" };
            entries.push(format!(
                "### P-{id} {kind} from owner, {}{new}\n{}\n\n",
                when(Timestamp(at)),
                cut(&plain(body.trim_end()), OWNER_ENTRY_MAX)
            ));
        }
        Ok(entries)
    }

    /// Whether `role` started the thread post `id` is in, or the thread was
    /// opened to it: its root's addressee and tags. A Direct thread the
    /// owner started is opened to the Direct's role.
    fn owner_thread_is_to(&self, id: i64, role: &str) -> Result<bool, StoreError> {
        let topic = self.post(id)?.topic.unwrap_or(id);
        let root = self.post(topic)?;
        if root.sender == role || root.addressee == role || root.tags.iter().any(|t| t == role) {
            return Ok(true);
        }
        if root.sender != super::OWNER {
            return Ok(false);
        }
        let direct = self.split_direct_role(topic)?;
        Ok(direct.as_deref() == Some(role))
    }

    /// Misses on `role`'s posts in the period, with the post's first 300
    /// bytes, and `spec_gap` misses against it, newest first; then its
    /// `--not-a-gap` rulings, newest first.
    pub(crate) fn improve_misses(
        &self,
        role: &str,
        period: &ImprovePeriod,
    ) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT m.id, m.kind, m.by, m.why, m.at, m.post_id, p.body, m.ticket, m.finding
             FROM misses m LEFT JOIN posts p ON p.id = m.post_id
             WHERE m.at >= ?2
               AND ((m.post_id IS NOT NULL AND p.sender = ?1)
                    OR (m.kind = 'spec_gap' AND m.against = ?1))
             ORDER BY m.at DESC, m.id DESC",
        )?;
        let mut entries = statement
            .query_map(params![role, period.since.0], |row| {
                let (id, kind, by, why, at): (i64, String, String, String, i64) = (
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                );
                let post: Option<i64> = row.get(5)?;
                let body: Option<String> = row.get(6)?;
                let (ticket, finding): (Option<i64>, Option<i64>) = (row.get(7)?, row.get(8)?);
                let on = match (post, ticket) {
                    (Some(post), _) => format!("P-{post}"),
                    (None, Some(ticket)) => format!("t-{ticket} finding {}", finding.unwrap_or(0)),
                    (None, None) => "-".to_string(),
                };
                let mut entry = format!(
                    "- M-{id} {kind} on {on} by {by}, {}: {}\n",
                    when(Timestamp(at)),
                    one_line(&why)
                );
                if let Some(body) = body {
                    entry += &format!("  post: {}\n", one_line(&cut(&body, MISSED_POST_MAX)));
                }
                Ok(entry)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut statement = self.conn.prepare(
            "SELECT id, why, at, ticket, finding FROM misses
             WHERE kind = 'spec_gap' AND against = 'review' AND by = ?1 AND at >= ?2
             ORDER BY at DESC, id DESC",
        )?;
        let rulings = statement.query_map(params![role, period.since.0], |row| {
            let (id, why, at, ticket, finding): (i64, String, i64, i64, i64) = (
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            );
            Ok(format!(
                "- M-{id} --not-a-gap ruling {why} on t-{ticket} finding {finding}, {}\n",
                when(Timestamp(at))
            ))
        })?;
        for ruling in rulings {
            entries.push(ruling?);
        }
        Ok(entries)
    }

    /// Parks routed to `role` in the period, newest first: one entry per
    /// park, with its ticket, reason, how it ended and the activations
    /// that took it.
    pub(crate) fn improve_parks(
        &self,
        role: &str,
        period: &ImprovePeriod,
    ) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "WITH taken AS (
                 SELECT id, queued_at, CAST(subject_id AS INTEGER) AS seq FROM activations
                 WHERE role = ?1 AND subject_kind = 'park' AND queued_at >= ?2
                 UNION ALL
                 SELECT a.id, a.queued_at, m.item FROM activations a
                 JOIN role_batch_members m ON a.subject_id = 'S-' || m.batch
                 WHERE a.role = ?1 AND a.subject_kind = 'due' AND a.queued_at >= ?2
                   AND m.kind = 'stop' AND m.launched = 1)
             SELECT a.seq AS seq, e.ticket_id,
                    json_extract(e.payload, '$.reason'), t.state,
                    EXISTS (SELECT 1 FROM events u WHERE u.ticket_id = e.ticket_id
                            AND u.seq > e.seq AND u.name = 'unparked'),
                    json_group_array(a.id), MAX(a.queued_at)
             FROM taken a
             JOIN events e ON e.seq = a.seq
             JOIN tickets t ON t.id = e.ticket_id
             GROUP BY a.seq
             ORDER BY MAX(a.queued_at) DESC, a.seq DESC",
        )?;
        let rows = statement.query_map(params![role, period.since.0], |row| {
            let (seq, ticket): (i64, i64) = (row.get(0)?, row.get(1)?);
            let reason: Option<String> = row.get(2)?;
            let (state, unparked): (String, bool) = (row.get(3)?, row.get(4)?);
            let ids: String = row.get(5)?;
            let ended = match (unparked, state.as_str()) {
                (true, _) => "unparked",
                (false, "closed") => "closed",
                _ => "still parked",
            };
            Ok(format!(
                "- t-{ticket} park E-{seq} ({}): {ended}; {}\n",
                reason.as_deref().unwrap_or("-"),
                activation_names(&ids)
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Each activation of `role` in the period that ended `unsettled`,
    /// `timeout`, `failed` or `compacted`, newest first, with its restart and how that
    /// ended, and the first 600 bytes of the final text of each.
    pub(crate) fn improve_retries(
        &self,
        role: &str,
        period: &ImprovePeriod,
    ) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT a.id, a.subject_kind, a.subject_id, a.end_reason, a.log,
                    r.id, r.state, r.end_reason, r.log
             FROM activations a
             LEFT JOIN activations r ON r.id =
                 (SELECT MIN(id) FROM activations WHERE retry_of = a.id)
             WHERE a.role = ?1 AND a.queued_at >= ?2
               AND a.end_reason IN ('unsettled', 'timeout', 'failed', 'compacted')
             ORDER BY a.queued_at DESC, a.id DESC",
        )?;
        let rows = statement.query_map(params![role, period.since.0], |row| {
            let id: i64 = row.get(0)?;
            let subject = subject_text(row.get(1)?, row.get(2)?);
            let reason: String = row.get(3)?;
            let log: Option<String> = row.get(4)?;
            let restart: Option<i64> = row.get(5)?;
            let restart_log: Option<String> = row.get(8)?;
            let restarted = match restart {
                Some(restart) => {
                    let state: String = row.get(6)?;
                    let end: Option<String> = row.get(7)?;
                    format!("restart A-{restart} {}", end.unwrap_or(state))
                }
                None => "no restart".to_string(),
            };
            let mut entry = format!("- A-{id} {subject} ended {reason}; {restarted}\n");
            for (who, log) in [(id, log), (restart.unwrap_or_default(), restart_log)] {
                let text = log
                    .and_then(|log| std::fs::read_to_string(log).ok())
                    .unwrap_or_default();
                if !text.trim().is_empty() {
                    entry += &format!(
                        "  A-{who} final: {}\n",
                        one_line(&cut(text.trim(), FINAL_TEXT_MAX))
                    );
                }
            }
            Ok(entry)
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The commands yardd refused from `role`'s activations in the period,
    /// grouped by error text, largest count first: each with its count,
    /// one refusal's id to cite, its commands and every activation: a group
    /// is kept or left out whole, so the ids are never cut.
    pub fn improve_refusals(
        &self,
        role: &str,
        period: &ImprovePeriod,
    ) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT r.error, COUNT(*), MIN(r.id), json_group_array(DISTINCT r.command),
                    json_group_array(DISTINCT r.activation)
             FROM refusals r JOIN activations a ON a.id = r.activation
             WHERE a.role = ?1 AND r.at >= ?2
             GROUP BY r.error
             ORDER BY COUNT(*) DESC, MIN(r.id)",
        )?;
        let rows = statement.query_map(params![role, period.since.0], |row| {
            let (error, count, first): (String, i64, i64) = (row.get(0)?, row.get(1)?, row.get(2)?);
            let commands: Vec<String> =
                serde_json::from_str(&row.get::<_, String>(3)?).unwrap_or_default();
            let ids: Vec<i64> = serde_json::from_str(&row.get::<_, String>(4)?).unwrap_or_default();
            let names: Vec<String> = ids.iter().map(|id| format!("A-{id}")).collect();
            Ok(format!(
                "- {count}x (R-{first}; {}): {}; {}\n",
                commands.join(", "),
                one_line(&error),
                names.join(", ")
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The cost input: activations and tokens by subject kind and end
    /// reason; median and 90th percentile tokens per activation by subject
    /// kind against the previous period of the same length; and the 10
    /// costliest activations.
    pub(crate) fn improve_cost(
        &self,
        role: &str,
        period: &ImprovePeriod,
    ) -> Result<String, StoreError> {
        let length = period.now.0 - period.since.0;
        // id, subject kind, end reason, tokens, brief bytes
        type Row = (i64, String, String, i64, i64);
        let rows = |from: i64, to: i64| -> Result<Vec<Row>, StoreError> {
            let mut statement = self.conn.prepare(&format!(
                "SELECT id, subject_kind, COALESCE(end_reason, state), {TOKENS},
                        COALESCE(brief_bytes, 0)
                 FROM activations WHERE role = ?1 AND queued_at >= ?2 AND queued_at < ?3"
            ))?;
            let rows = statement.query_map(params![role, from, to], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        };
        let now = rows(period.since.0, period.now.0 + 1)?;
        let before = rows(period.since.0 - length, period.since.0)?;
        let mut text = "By subject kind and end reason (activations, tokens):\n".to_string();
        let mut by: BTreeMap<(&str, &str), (i64, i64)> = BTreeMap::new();
        for (_, kind, end, tokens, _) in &now {
            let sum = by.entry((kind, end)).or_default();
            sum.0 += 1;
            sum.1 += tokens;
        }
        for ((kind, end), (count, tokens)) in &by {
            text += &format!("- {kind} {end}: {count}, {tokens}\n");
        }
        text += "\nTokens per activation by subject kind, median and p90 (previous period):\n";
        let kinds: BTreeSet<&str> = now.iter().map(|row| row.1.as_str()).collect();
        for kind in kinds {
            let figures = |rows: &[(i64, String, String, i64, i64)]| {
                let mut tokens: Vec<i64> = rows
                    .iter()
                    .filter(|row| row.1 == kind)
                    .map(|row| row.3)
                    .collect();
                tokens.sort_unstable();
                match tokens.is_empty() {
                    true => "-".to_string(),
                    false => format!("{} / {}", percentile(&tokens, 50), percentile(&tokens, 90)),
                }
            };
            text += &format!("- {kind}: {} ({})\n", figures(&now), figures(&before));
        }
        text += "\nCostliest (subject, tokens, brief_bytes):\n";
        let mut costliest: Vec<&(i64, String, String, i64, i64)> = now.iter().collect();
        costliest.sort_by_key(|row| (std::cmp::Reverse(row.3), row.0));
        let ids: Vec<i64> = costliest.iter().take(COSTLIEST).map(|row| row.0).collect();
        for id in ids {
            let row = self.activation(id)?;
            let tokens = costliest.iter().find(|r| r.0 == id).map_or(0, |r| r.3);
            text += &format!(
                "- A-{id} {}: {tokens}, {}\n",
                row.subject,
                row.brief_bytes.unwrap_or(0)
            );
        }
        Ok(text)
    }

    /// Every other activation of `role` in the period, newest first: one
    /// line of subject, ticket, end reason and tokens. Parks and retries
    /// are in their own inputs.
    pub(crate) fn improve_activations(
        &self,
        role: &str,
        period: &ImprovePeriod,
    ) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT id, subject_kind, subject_id, ticket, COALESCE(end_reason, state), {TOKENS}
             FROM activations
             WHERE role = ?1 AND queued_at >= ?2 AND subject_kind <> 'park'
               AND (end_reason IS NULL OR end_reason NOT IN ('unsettled', 'timeout', 'failed', 'compacted'))
             ORDER BY queued_at DESC, id DESC"
        ))?;
        let rows = statement.query_map(params![role, period.since.0], |row| {
            let id: i64 = row.get(0)?;
            let subject = subject_text(row.get(1)?, row.get(2)?);
            let ticket: Option<i64> = row.get(3)?;
            let (end, tokens): (String, i64) = (row.get(4)?, row.get(5)?);
            let ticket = ticket.map_or("-".to_string(), |ticket| format!("t-{ticket}"));
            Ok(format!("- A-{id} {subject} {ticket} {end} {tokens}\n"))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// `role`'s open repeating commitments, most no-write fires first: each
    /// with its trigger, when added, the fires recorded in the period, the
    /// tokens of the activations that took them, and how many fires ended
    /// with no write. A fire is its `due` post; the activations that took it
    /// are found separately, since fires of an `every:` trigger that come
    /// while one is queued fold into it, and a failed one is retried.
    pub(crate) fn improve_repeating(
        &self,
        role: &str,
        period: &ImprovePeriod,
    ) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT id, trigger, created_at FROM commitments
             WHERE role = ?1 AND repeat = 1 AND state = 'open' ORDER BY id",
        )?;
        let commitments: Vec<(i64, String, i64)> = statement
            .query_map([role], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?;
        // A due post opens with its headline line and a blank line, then
        // `C-<id>: ` (an older one has no headline): the LIKE finds both
        // shapes and `is_fire_of` drops any other match.
        let mut fires = self.conn.prepare(
            "SELECT id, at, body FROM posts
             WHERE kind = 'due' AND addressee = ?1 AND at >= ?2
               AND (body LIKE ?3 OR body LIKE ?4)
             ORDER BY id",
        )?;
        // The activations that took the fire at `at` on post `post`: those on
        // its own subject (a match of a repeating trigger), else the first
        // activation of the commitment's subject that had not yet started
        // when it fired; each with its restarts.
        let mut taken = self.conn.prepare(&format!(
            "WITH RECURSIVE taken(id) AS (
                 SELECT id FROM activations
                 WHERE role = ?1 AND subject_kind = 'due' AND subject_id = 'F-' || ?2
                 UNION
                 SELECT MIN(id) FROM activations
                 WHERE role = ?1 AND subject_kind = 'due'
                   AND (subject_id = ?3 OR subject_id IN (SELECT 'R-' || batch
                        FROM reminder_batch_members WHERE commitment = ?3
                        UNION SELECT 'S-' || batch FROM role_batch_members
                        WHERE (kind = 'reminder' AND item = ?3)
                           OR (kind = 'fire' AND item = ?2)))
                   AND retry_of IS NULL AND COALESCE(started_at, queued_at) >= ?4
                 UNION
                 SELECT a.id FROM activations a JOIN taken t ON a.retry_of = t.id)
             SELECT a.id, a.state IN ('queued', 'running'), {WROTE}, {TOKENS}
             FROM activations a WHERE a.id IN (SELECT id FROM taken)"
        ))?;
        let mut lines = Vec::new();
        for (id, trigger, created) in commitments {
            let posts: Vec<(i64, i64)> = fires
                .query_map(
                    params![
                        role,
                        period.since.0,
                        format!("C-{id}: %"),
                        format!("%\n\nC-{id}: %"),
                    ],
                    |row| {
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, i64>(1)?,
                            row.get::<_, String>(2)?,
                        ))
                    },
                )?
                .filter_map(|row| match row {
                    Ok((post, at, body)) => is_fire_of(&body, id).then_some(Ok((post, at))),
                    Err(error) => Some(Err(error)),
                })
                .collect::<Result<_, _>>()?;
            let mut idle = 0_i64;
            let mut seen: BTreeMap<i64, i64> = BTreeMap::new();
            for (post, at) in &posts {
                let attempts: Vec<(i64, bool, bool, i64)> = taken
                    .query_map(params![role, post, id.to_string(), at], |row| {
                        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                    })?
                    .collect::<Result<_, _>>()?;
                let live = attempts.iter().any(|attempt| attempt.1);
                let wrote = attempts.iter().any(|attempt| attempt.2);
                if !attempts.is_empty() && !live && !wrote {
                    idle += 1;
                }
                for (activation, _, _, tokens) in attempts {
                    seen.insert(activation, tokens);
                }
            }
            let tokens: i64 = seen.values().sum();
            lines.push((
                idle,
                id,
                format!(
                    "- C-{id} {trigger}, added {}: {} fires, {tokens} tokens, {idle} with no write\n",
                    when(Timestamp(created)),
                    posts.len()
                ),
            ));
        }
        lines.sort_by_key(|(idle, id, _)| (std::cmp::Reverse(*idle), *id));
        Ok(lines.into_iter().map(|(_, _, line)| line).collect())
    }

    /// `role`'s commitments added, fired or closed in the period, repeating
    /// ones too, and every one fired and not done whenever it fired: those
    /// first, then newest first.
    pub(crate) fn improve_commitments(
        &self,
        role: &str,
        period: &ImprovePeriod,
    ) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT id, state, trigger, text, created_at, fired_at, closed_at, closed_by, repeat
             FROM commitments
             WHERE role = ?1
               AND (state = 'fired' OR created_at >= ?2 OR fired_at >= ?2 OR closed_at >= ?2)
             ORDER BY state = 'fired' DESC,
                      MAX(created_at, COALESCE(fired_at, 0), COALESCE(closed_at, 0)) DESC, id DESC",
        )?;
        let rows = statement.query_map(params![role, period.since.0], |row| {
            let (id, state, trigger, text): (i64, String, String, String) =
                (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
            let created: i64 = row.get(4)?;
            let (fired, closed): (Option<i64>, Option<i64>) = (row.get(5)?, row.get(6)?);
            let by: Option<String> = row.get(7)?;
            let repeat: bool = row.get(8)?;
            let mut times = format!("added {}", when(Timestamp(created)));
            if let Some(fired) = fired {
                let word = if repeat { "last fired" } else { "fired" };
                times += &format!(", {word} {}", when(Timestamp(fired)));
            }
            if let Some(closed) = closed {
                times += &format!(
                    ", closed {} by {}",
                    when(Timestamp(closed)),
                    by.as_deref().unwrap_or("-")
                );
            }
            let state = match state.as_str() {
                "fired" => "fired, not done",
                state => state,
            };
            let repeat = if repeat { "repeating " } else { "" };
            Ok(format!(
                "- C-{id} {repeat}{state} {trigger} ({times}): {}\n",
                one_line(&text)
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Cross-subject: pairs of `role`'s no-ticket decisions whose
    /// activations' run times overlapped, then pairs of its `repo`
    /// decisions in the period naming the same document in the same repo,
    /// then questions and alerts by or to it, newest first.
    pub(crate) fn improve_cross(
        &self,
        role: &str,
        period: &ImprovePeriod,
    ) -> Result<Vec<String>, StoreError> {
        let mut entries = Vec::new();
        let mut statement = self.conn.prepare(
            "SELECT p1.id, p1.activation, p1.body, p2.id, p2.activation, p2.body
             FROM posts p1
             JOIN posts p2 ON p2.id > p1.id
             JOIN activations a1 ON a1.id = p1.activation
             JOIN activations a2 ON a2.id = p2.activation
             WHERE p1.kind = 'decision' AND p2.kind = 'decision'
               AND p1.sender = ?1 AND p2.sender = ?1
               AND p1.ticket IS NULL AND p2.ticket IS NULL
               AND COALESCE(p1.reach, 'ticket') = 'ticket' AND COALESCE(p2.reach, 'ticket') = 'ticket'
               AND p1.at >= ?2 AND p2.at >= ?2
               AND a1.id <> a2.id
               AND a1.started_at <= COALESCE(a2.ended_at, ?3)
               AND a2.started_at <= COALESCE(a1.ended_at, ?3)
             ORDER BY p2.id DESC, p1.id DESC",
        )?;
        let pairs = statement.query_map(params![role, period.since.0, period.now.0], |row| {
            let (one, a1, body1): (i64, i64, String) = (row.get(0)?, row.get(1)?, row.get(2)?);
            let (two, a2, body2): (i64, i64, String) = (row.get(3)?, row.get(4)?, row.get(5)?);
            Ok(format!(
                "- Overlapping: P-{one} (A-{a1}): {}\n  and P-{two} (A-{a2}): {}\n",
                one_line(&cut(&body1, PAIR_TEXT_MAX)),
                one_line(&cut(&body2, PAIR_TEXT_MAX))
            ))
        })?;
        for pair in pairs {
            entries.push(pair?);
        }
        let mut statement = self.conn.prepare(
            "SELECT p1.id, p2.id, p1.repo, p1.doc FROM posts p1
             JOIN posts p2 ON p2.id > p1.id AND p2.repo = p1.repo AND p2.doc = p1.doc
             WHERE p1.kind = 'decision' AND p2.kind = 'decision'
               AND p1.reach = 'repo' AND p2.reach = 'repo'
               AND p1.sender = ?1 AND p2.sender = ?1 AND p1.at >= ?2 AND p2.at >= ?2
             ORDER BY p2.id DESC, p1.id DESC",
        )?;
        let pairs = statement.query_map(params![role, period.since.0], |row| {
            let (one, two, repo, doc): (i64, i64, String, String) =
                (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
            Ok(format!(
                "- Same document {repo} {doc}: P-{one} and P-{two}\n"
            ))
        })?;
        for pair in pairs {
            entries.push(pair?);
        }
        let mut statement = self.conn.prepare(
            "SELECT id, kind, sender, addressee, at, COALESCE(title, body) FROM posts
             WHERE kind IN ('question', 'alert') AND (sender = ?1 OR addressee = ?1)
               AND at >= ?2
             ORDER BY at DESC, id DESC",
        )?;
        let posts = statement.query_map(params![role, period.since.0], |row| {
            let (id, kind, sender, addressee): (i64, String, String, String) =
                (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
            let (at, text): (i64, String) = (row.get(4)?, row.get(5)?);
            Ok(format!(
                "- P-{id} {kind} from {sender} to {addressee}, {}: {}\n",
                when(Timestamp(at)),
                one_line(&cut(&text, PAIR_TEXT_MAX))
            ))
        })?;
        for post in posts {
            entries.push(post?);
        }
        Ok(entries)
    }

    /// Reach: `role`'s live `repo` decisions, `lapsed` first, then oldest
    /// first; then pairs of its `ticket` decisions in the period, posts and
    /// rulings, on different tickets, whose texts share a run of 8 words,
    /// newest first.
    pub(crate) fn improve_reach(
        &self,
        role: &str,
        period: &ImprovePeriod,
    ) -> Result<Vec<String>, StoreError> {
        let mut live: Vec<super::RepoDecision> = self.live_role_repo_decisions(role)?;
        live.sort_by_key(|decision| {
            (
                decision.state != super::RepoDecisionState::Lapsed,
                decision.post.at,
                decision.post.id,
            )
        });
        let mut entries: Vec<String> = live
            .iter()
            .map(|decision| {
                format!(
                    "{}\n",
                    one_line(&crate::store::render::repo_entry(decision))
                )
            })
            .collect();
        // Both kinds of `ticket` decision: decision posts, and the rows an
        // answer, a settle or an unpark's ruling wrote.
        let mut statement = self.conn.prepare(
            "SELECT 'P-' || id, ticket, at, body, 0, id FROM posts
             WHERE kind = 'decision' AND sender = ?1 AND ticket IS NOT NULL
               AND COALESCE(reach, 'ticket') = 'ticket' AND at >= ?2
             UNION ALL
             SELECT 'D-' || ticket_id || '-' || n, ticket_id, at, text, 1, id FROM decisions
             WHERE decided_by = ?1 AND ticket_id IS NOT NULL AND kind IN ('role', 'team')
               AND at >= ?2
             ORDER BY 3 DESC, 5 DESC, 6 DESC",
        )?;
        let decisions = statement
            .query_map(params![role, period.since.0], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(3)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let words: Vec<Vec<String>> = decisions
            .iter()
            .map(|(_, _, text)| normal_words(&compared_text(text)))
            .collect();
        // Newest first by the later of the two: the first index is newer.
        for later in 0..decisions.len() {
            for earlier in later + 1..decisions.len() {
                let (one, two) = (&decisions[earlier], &decisions[later]);
                if one.1 == two.1 {
                    continue;
                }
                if let Some(run) = shared_run(&words[earlier], &words[later], SHARED_WORDS) {
                    entries.push(format!(
                        "- Recurring: {} on t-{} and {} on t-{} share \"{run}\"\n",
                        one.0, one.1, two.0, two.1
                    ));
                }
            }
        }
        Ok(entries)
    }

    /// `role`'s journal lines written in the period, open and closed,
    /// newest first (section 4): a line that recurs can become a lesson or
    /// a commitment.
    pub(crate) fn improve_journal(
        &self,
        role: &str,
        period: &ImprovePeriod,
    ) -> Result<Vec<String>, StoreError> {
        let lines = self.journal_lines(&super::JournalFilter {
            role: Some(role.to_string()),
            since: Some(period.since),
            all: true,
            ..Default::default()
        })?;
        Ok(lines
            .iter()
            .filter(|line| line.at <= period.now)
            .map(|line| {
                let closed = line
                    .closed_by
                    .map_or(String::new(), |by| format!(" (closed by J-{by})"));
                format!(
                    "- {}{}, {}{closed}: {}\n",
                    line.name(),
                    line.source(),
                    when(line.at),
                    one_line(&line.text)
                )
            })
            .collect())
    }

    /// `role`'s live lessons, most left out in the period first, then
    /// oldest last applied first (never applied first of all).
    pub(crate) fn improve_lessons(
        &self,
        role: &str,
        period: &ImprovePeriod,
    ) -> Result<Vec<String>, StoreError> {
        // A change the stand-up dropped comes first: the run may bring it
        // back, changed (section 4).
        let dropped = self.dropped_changes(role, period.since)?;
        let lessons = self.live_lessons(role)?;
        let mut counted = Vec::with_capacity(lessons.len());
        let mut statement = self.conn.prepare(
            "SELECT j.value, COUNT(*) FROM activations a, json_each(a.lessons_left_out) j
             WHERE a.role = ?1 AND a.queued_at >= ?2 GROUP BY j.value",
        )?;
        let left: BTreeMap<i64, i64> = statement
            .query_map(params![role, period.since.0], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<Result<_, _>>()?;
        for lesson in lessons {
            let out = left.get(&lesson.id).copied().unwrap_or(0);
            counted.push((out, lesson));
        }
        counted.sort_by_key(|(out, lesson)| {
            (
                std::cmp::Reverse(*out),
                lesson.last_applied_at.map(|at| at.0),
                lesson.id,
            )
        });
        Ok(dropped
            .into_iter()
            .chain(counted.iter().map(|(out, lesson)| {
                let applied = lesson
                    .last_applied_at
                    .map_or("never".to_string(), when);
                format!(
                    "- {} {} [{}] evidence {}, created {}, last applied {applied}, left out {out}: {}\n",
                    lesson.name(),
                    crate::values::text::word(&lesson.kind).unwrap_or_default(),
                    lesson.scopes.join(", "),
                    lesson.evidence,
                    when(lesson.created_at),
                    one_line(&lesson.text)
                )
            }))
            .collect())
    }
}

/// `text` on one line: line breaks and tabs written as escapes.
fn one_line(text: &str) -> String {
    text.trim()
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

/// `improve`, or `<kind>:<id>`.
fn subject_text(kind: String, id: Option<String>) -> String {
    match id {
        Some(id) => format!("{kind}:{id}"),
        None => kind,
    }
}

/// A JSON array of activation ids as `A-<id>` names.
fn activation_names(ids: &str) -> String {
    let ids: Vec<i64> = serde_json::from_str(ids).unwrap_or_default();
    ids.iter()
        .map(|id| format!("A-{id}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The `p`th percentile of sorted `values`, nearest rank.
fn percentile(values: &[i64], p: usize) -> i64 {
    let rank = (values.len() * p).div_ceil(100).max(1);
    values[rank - 1]
}

/// `text` without the standard note headline (`A note for the next job on
/// t-<n>`) when it leads, and without its `Read at` line: a note's shape,
/// not its own words, so two notes share nothing for carrying them.
fn compared_text(text: &str) -> String {
    let text = text.trim();
    let read_at = super::major::read_at_line(text).map(|(index, _)| index);
    text.lines()
        .enumerate()
        .filter(|(index, line)| Some(*index) != read_at && !(*index == 0 && is_headline(line)))
        .map(|(_, line)| line)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether `line` is a note's headline: `A note for the next job on t-<n>`.
fn is_headline(line: &str) -> bool {
    line.trim()
        .strip_prefix("A note for the next job on t-")
        .is_some_and(|number| {
            !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
        })
}

/// `text` lowercased, with punctuation dropped, as words.
pub(crate) fn normal_words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// A run of `n` words `one` and `two` share, if any.
pub(crate) fn shared_run(one: &[String], two: &[String], n: usize) -> Option<String> {
    if one.len() < n || two.len() < n {
        return None;
    }
    let runs: BTreeSet<&[String]> = one.windows(n).collect();
    two.windows(n)
        .find(|run| runs.contains(run))
        .map(|run| run.join(" "))
}

/// Whether a due post's `body` is a fire of commitment `id`: `C-<id>: ` opens
/// the body (an older post), or opens the text under its headline line and
/// the blank line after it. `C-20: ` does not match `C-201: `.
fn is_fire_of(body: &str, id: i64) -> bool {
    let line = format!("C-{id}: ");
    let below = body.split_once("\n\n").map_or(body, |(_, rest)| rest);
    body.starts_with(&line) || below.starts_with(&line)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rusqlite::params;

    use super::*;
    use crate::store::Activating;
    use crate::store::testing::{execute, ticket};
    use crate::values::clock::fake::FakeClock;

    const ROLE: &str = "flywheel";
    const DAY_MS: i64 = 24 * HOUR_MS;

    /// A store where `flywheel` activates with a run every `every` hours,
    /// its clock at day 10.
    fn store(every: u64) -> (Store, Arc<FakeClock>) {
        let (store, clock) = crate::store::testing::store();
        clock.step(Timestamp(10 * DAY_MS));
        let mut routing = crate::store::testing::team();
        routing.activating.insert(
            ROLE.to_string(),
            Activating {
                wake_on: Vec::new(),
                max_parallel: 4,
                max_tokens_per_day: None,
                improve_every_hours: every,
                always_max_bytes: 8000,
            },
        );
        (store.with_routing(routing), clock)
    }

    /// An ended activation of `ROLE` on `subject` run from `started` to
    /// `ended`, ending `reason`.
    fn activation(store: &Store, subject: &str, (started, ended): (i64, i64), reason: &str) -> i64 {
        let (kind, id) = match subject.split_once(':') {
            Some((kind, id)) => (kind, Some(id)),
            None => (subject, None),
        };
        store
            .conn
            .query_row(
                "INSERT INTO activations (role, subject_kind, subject_id, state, end_reason,
                     queued_at, started_at, ended_at, tokens)
                 VALUES (?1, ?2, ?3, 'ended', ?4, ?5, ?5, ?6, 100) RETURNING id",
                params![ROLE, kind, id, reason, started, ended],
                |row| row.get(0),
            )
            .unwrap()
    }

    /// A post by `sender` to `to`, at `at`, with the decision fields given.
    fn post(store: &Store, (sender, to, kind): (&str, &str, &str), at: i64, body: &str) -> i64 {
        store
            .conn
            .query_row(
                "INSERT INTO posts (at, sender, addressee, kind, body) VALUES (?1, ?2, ?3, ?4, ?5)
                 RETURNING id",
                params![at, sender, to, kind, body],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn set(store: &Store, post: i64, column: &str, value: rusqlite::types::Value) {
        store
            .conn
            .execute(
                &format!("UPDATE posts SET {column} = ?2 WHERE id = ?1"),
                params![post, value],
            )
            .unwrap();
    }

    fn decision(store: &Store, at: i64, body: &str) -> i64 {
        post(store, (ROLE, "all", "decision"), at, body)
    }

    #[test]
    fn an_owner_reply_to_all_in_the_roles_own_thread_is_the_owners_words() {
        let (store, _) = store(24);
        let now = 10 * DAY_MS;
        activation(&store, "post:1", (now - DAY_MS, now - DAY_MS), "settled");
        let root = post(&store, (ROLE, "owner", "post"), now - 2000, "Status.");
        let reply = post(&store, ("owner", "all", "post"), now - 1000, "Say why.");
        set(&store, reply, "reply_to", root.into());
        set(&store, reply, "topic", root.into());
        let period = store.improve_period(ROLE).unwrap();
        let owner = store.improve_owner(ROLE, &period).unwrap();
        assert_eq!(owner.len(), 1, "{owner:?}");
    }

    /// The bodies of the owner's words to `role`, newest first.
    fn owner_bodies(store: &Store, role: &str) -> Vec<String> {
        let period = store.improve_period(ROLE).unwrap();
        let entries = store.improve_owner(role, &period).unwrap();
        entries
            .iter()
            .map(|entry| entry.trim_end().lines().last().unwrap().to_string())
            .collect()
    }

    /// An owner's reply to `all` in the thread of `root`, one minute ago.
    fn owner_reply(store: &Store, root: i64, body: &str) -> i64 {
        let reply = post(store, ("owner", "all", "post"), 10 * DAY_MS - 60_000, body);
        set(store, reply, "reply_to", root.into());
        set(store, reply, "topic", root.into());
        reply
    }

    #[test]
    fn an_owner_post_naming_roles_is_the_owners_words_to_those_only() {
        let (store, _) = store(24);
        let at = 10 * DAY_MS - DAY_MS;
        let own = post(&store, (ROLE, "owner", "post"), at, "Mine.");
        let others = post(&store, ("surveyor", "owner", "post"), at, "Theirs.");
        let said_there = post(&store, (ROLE, "all", "post"), at, "I say.");
        set(&store, said_there, "topic", others.into());
        let said_here = post(&store, ("surveyor", "all", "post"), at, "They say.");
        set(&store, said_here, "topic", own.into());

        post(&store, ("owner", ROLE, "post"), at, "addressed");
        let tags = |reply: i64, tags: &str| set(&store, reply, "tags", tags.to_string().into());
        let quote = |reply: i64, quoted: i64| set(&store, reply, "quote", quoted.into());
        tags(
            owner_reply(&store, others, "tagged there"),
            r#"["flywheel"]"#,
        );
        quote(owner_reply(&store, others, "quoted there"), said_there);
        tags(owner_reply(&store, own, "tags another"), r#"["surveyor"]"#);
        quote(owner_reply(&store, own, "quotes another"), said_here);
        tags(
            owner_reply(&store, own, "tags both"),
            r#"["surveyor", "flywheel"]"#,
        );

        assert_eq!(
            owner_bodies(&store, ROLE),
            ["tags both", "quoted there", "tagged there", "addressed"]
        );
        assert_eq!(
            owner_bodies(&store, "surveyor"),
            ["tags both", "quotes another", "tags another"]
        );
    }

    #[test]
    fn an_owner_post_naming_no_role_goes_by_its_thread() {
        let (store, _) = store(24);
        let at = 10 * DAY_MS - DAY_MS;
        let own = post(&store, (ROLE, "owner", "post"), at, "Mine.");
        let opened = post(&store, ("surveyor", ROLE, "post"), at, "To you.");
        let tagged = post(&store, ("surveyor", "owner", "post"), at, "To both.");
        set(
            &store,
            tagged,
            "tags",
            r#"["owner", "flywheel"]"#.to_string().into(),
        );
        let others = post(&store, ("surveyor", "owner", "post"), at, "Theirs.");
        owner_reply(&store, own, "in its own");
        owner_reply(&store, opened, "opened to it");
        owner_reply(&store, tagged, "opened with its tag");
        owner_reply(&store, others, "in another's, flywheel");

        // `all`, `owner`, `yardd` and a job are not roles, so none is named.
        let tags_owner = owner_reply(&store, own, "tags the owner");
        set(
            &store,
            tags_owner,
            "tags",
            r#"["owner"]"#.to_string().into(),
        );
        for (sender, lane, body) in [
            ("yardd", 0, "quotes yardd"),
            ("owner", 0, "quotes the owner"),
            ("lane-t-1", 1, "quotes a job"),
        ] {
            // Older than the period reaches, so only the reply is an entry.
            let quoted = post(&store, (sender, "all", "post"), DAY_MS, "Said.");
            set(&store, quoted, "topic", own.into());
            set(&store, quoted, "lane", lane.into());
            let reply = owner_reply(&store, own, body);
            set(&store, reply, "quote", quoted.into());
        }

        assert_eq!(
            owner_bodies(&store, ROLE),
            [
                "quotes a job",
                "quotes the owner",
                "quotes yardd",
                "tags the owner",
                "opened with its tag",
                "opened to it",
                "in its own",
            ]
        );
    }

    /// A reply in a Direct conversation is stored as addressed to its role
    /// (t-1147), so it names that role, whoever started the thread there.
    #[test]
    fn an_owner_reply_in_a_direct_thread_is_addressed_to_the_direct_role() {
        let (store, _) = store(24);
        let say = |sender: &str, to: Option<i64>, body: &str| {
            let new = crate::store::NewPost {
                sender: sender.to_string(),
                addressee: to.is_none().then(|| ROLE.to_string()),
                kind: crate::store::PostKind::Post,
                ticket: None,
                reply_to: to,
                body: body.to_string(),
            };
            store.new_post_tagged(&new, &[]).unwrap()
        };
        let top = say("owner", None, "Ours.");
        say("surveyor", Some(top.id), "Theirs.");
        let reply = say("owner", Some(top.id), "Say why.");
        assert_eq!(
            (reply.topic, reply.addressee.as_str()),
            (Some(top.id), ROLE)
        );
        assert_eq!(owner_bodies(&store, ROLE), ["Say why.", "Ours."]);
        assert_eq!(owner_bodies(&store, "surveyor"), [""; 0]);
    }

    /// Direct posts written before t-1147 are stored as addressed to `all`.
    #[test]
    fn an_old_direct_post_to_all_goes_by_its_thread_not_the_conversation() {
        let (store, _) = store(24);
        let at = 10 * DAY_MS - DAY_MS;
        // The threads an old conversation became: each Direct with its role.
        let top = |sender: &str, body: &str| {
            let id = post(&store, (sender, "all", "post"), at, body);
            store
                .conn
                .execute(
                    "INSERT INTO direct_splits (root, role) VALUES (?1, ?2)",
                    rusqlite::params![id, ROLE],
                )
                .unwrap();
            id
        };
        let say = |sender: &str, thread: i64, to: i64, body: &str| {
            let id = post(&store, (sender, "all", "post"), at, body);
            set(&store, id, "topic", thread.into());
            set(&store, id, "reply_to", to.into());
            id
        };
        let theirs = top("surveyor", "Theirs.");
        say("owner", theirs, theirs, "in surveyor's");
        let tagged = top("chief", "To another.");
        set(
            &store,
            tagged,
            "tags",
            r#"["coordinator"]"#.to_string().into(),
        );
        // Two steps up the `reply_to` chain to the thread's top-level message.
        let step = say("chief", tagged, tagged, "More.");
        say("owner", tagged, step, "in chief's, coordinator tagged");
        let mine = top("owner", "top-level");
        say("owner", mine, mine, "under the owner's");

        assert_eq!(
            owner_bodies(&store, ROLE),
            ["under the owner's", "top-level"]
        );
        assert_eq!(owner_bodies(&store, "surveyor"), ["in surveyor's"]);
        for role in ["chief", "coordinator"] {
            assert_eq!(
                owner_bodies(&store, role),
                ["in chief's, coordinator tagged"]
            );
        }
    }

    #[test]
    fn two_owner_notes_with_the_same_text_both_appear() {
        let (store, _) = store(24);
        let now = 10 * DAY_MS;
        activation(
            &store,
            "post:1",
            (now - 2 * DAY_MS, now - 2 * DAY_MS),
            "settled",
        );
        post(
            &store,
            ("owner", ROLE, "post"),
            now - 3 * DAY_MS,
            "Quote every URL.",
        );
        post(
            &store,
            ("owner", ROLE, "post"),
            now - DAY_MS,
            "Quote every URL.",
        );
        post(
            &store,
            ("owner", ROLE, "post"),
            now - 8 * DAY_MS,
            "Too old.",
        );
        let period = store.improve_period(ROLE).unwrap();
        let owner = store.improve_owner(ROLE, &period).unwrap();
        assert_eq!(owner.len(), 2, "{owner:?}");
        assert!(owner.iter().all(|entry| entry.contains("Quote every URL.")));
        // The period starts at the first activation: only the newer is new.
        assert!(
            owner[0].contains("(new)") && !owner[1].contains("(new)"),
            "{owner:?}"
        );
    }

    #[test]
    fn overlapping_no_ticket_decisions_are_listed_as_a_pair() {
        let (store, _) = store(24);
        let now = 10 * DAY_MS;
        let a1 = activation(&store, "post:1", (now - 5000, now - 3000), "settled");
        let a2 = activation(&store, "post:2", (now - 4000, now - 2000), "settled");
        let a3 = activation(&store, "post:3", (now - 1000, now - 500), "settled");
        let p1 = decision(&store, now - 3500, "use the box for builds");
        let p2 = decision(&store, now - 2500, "use the mac for builds");
        let p3 = decision(&store, now - 700, "use either");
        for (post, activation) in [(p1, a1), (p2, a2), (p3, a3)] {
            set(&store, post, "activation", activation.into());
        }
        let period = store.improve_period(ROLE).unwrap();
        let cross = store.improve_cross(ROLE, &period).unwrap();
        let pairs: Vec<&String> = cross.iter().filter(|e| e.contains("Overlapping")).collect();
        assert_eq!(pairs.len(), 1, "{cross:?}");
        assert!(pairs[0].contains(&format!("P-{p1} (A-{a1})")), "{cross:?}");
        assert!(pairs[0].contains(&format!("P-{p2} (A-{a2})")), "{cross:?}");
    }

    #[test]
    fn two_repo_decisions_naming_one_document_are_a_pair() {
        let (store, _) = store(24);
        let now = 10 * DAY_MS;
        activation(&store, "post:1", (now - 5000, now - 4000), "settled");
        let repo = |at: i64, doc: &str| {
            let id = decision(&store, at, "a rule");
            set(&store, id, "reach", "repo".to_string().into());
            set(&store, id, "repo", "example/widgets".to_string().into());
            set(&store, id, "doc", doc.to_string().into());
            id
        };
        let one = repo(now - 3000, "docs/rules.md");
        let two = repo(now - 2000, "docs/rules.md");
        repo(now - 1000, "docs/other.md");
        let period = store.improve_period(ROLE).unwrap();
        let cross = store.improve_cross(ROLE, &period).unwrap();
        let pairs: Vec<&String> = cross
            .iter()
            .filter(|e| e.contains("Same document"))
            .collect();
        assert_eq!(
            pairs,
            vec![&format!(
                "- Same document example/widgets docs/rules.md: P-{one} and P-{two}\n"
            )]
        );
    }

    #[test]
    fn ticket_decisions_sharing_eight_words_recur_and_seven_do_not() {
        let (store, _) = store(24);
        let now = 10 * DAY_MS;
        activation(&store, "post:1", (now - 9000, now - 8000), "settled");
        let (t1, t2, t3, t4) = (
            ticket(&store, "one", &[]).id,
            ticket(&store, "two", &[]).id,
            ticket(&store, "three", &[]).id,
            ticket(&store, "four", &[]).id,
        );
        let on = |ticket: crate::values::ids::TicketId, at: i64, body: &str| {
            let id = decision(&store, at, body);
            set(&store, id, "ticket", ticket.0.into());
            id
        };
        // Eight shared words, punctuation and case aside: a post and a
        // ruling recorded by an unpark.
        let eight = on(
            t1,
            now - 7000,
            "Retry: the Build ONCE before you park on a flake.",
        );
        store
            .conn
            .execute(
                "INSERT INTO decisions (ticket_id, n, kind, text, at, decided_by)
                 VALUES (?1, 1, 'role', ?2, ?3, ?4)",
                params![
                    t2.0,
                    "so retry the build once before you park on a flake",
                    now - 6000,
                    ROLE
                ],
            )
            .unwrap();
        // Seven shared words.
        on(
            t3,
            now - 5000,
            "alpha beta gamma delta epsilon zeta eta one",
        );
        on(
            t4,
            now - 4000,
            "two alpha beta gamma delta epsilon zeta eta",
        );
        let period = store.improve_period(ROLE).unwrap();
        let reach = store.improve_reach(ROLE, &period).unwrap();
        assert_eq!(
            reach,
            vec![format!(
                "- Recurring: P-{eight} on {t1} and D-{}-1 on {t2} share \
                 \"retry the build once before you park on\"\n",
                t2.0
            )]
        );
    }

    #[test]
    fn notes_sharing_only_the_headline_and_read_at_line_do_not_recur() {
        let (store, _) = store(24);
        let now = 10 * DAY_MS;
        activation(&store, "post:1", (now - 9000, now - 8000), "settled");
        for (title, at, text) in [
            ("one", now - 7000, "Keep the old flag."),
            ("two", now - 6000, "Split the parser first."),
        ] {
            let ticket = ticket(&store, title, &[]).id;
            let body = format!("A note for the next job on {ticket}\nRead at: none.\n{text}");
            let id = decision(&store, at, &body);
            set(&store, id, "ticket", ticket.0.into());
        }
        let period = store.improve_period(ROLE).unwrap();
        let reach = store.improve_reach(ROLE, &period).unwrap();
        assert_eq!(reach, Vec::<String>::new());
    }

    #[test]
    fn notes_sharing_eight_words_of_their_own_text_recur_with_that_run() {
        let (store, _) = store(24);
        let now = 10 * DAY_MS;
        activation(&store, "post:1", (now - 9000, now - 8000), "settled");
        let [(one, t1), (two, t2)] = [
            (
                "one",
                now - 7000,
                "First retry the build once before you park on flakes.",
            ),
            (
                "two",
                now - 6000,
                "Always retry the build once before you park on timeouts.",
            ),
        ]
        .map(|(title, at, text)| {
            let ticket = ticket(&store, title, &[]).id;
            let body =
                format!("A note for the next job on {ticket}\nRead at 0123456789ab.\n{text}");
            let id = decision(&store, at, &body);
            set(&store, id, "ticket", ticket.0.into());
            (id, ticket)
        });
        let period = store.improve_period(ROLE).unwrap();
        let reach = store.improve_reach(ROLE, &period).unwrap();
        assert_eq!(
            reach,
            vec![format!(
                "- Recurring: P-{one} on {t1} and P-{two} on {t2} share \
                 \"retry the build once before you park on\"\n"
            )]
        );
    }

    #[test]
    fn a_run_is_due_at_each_divisible_hour_and_a_missed_one_runs_once() {
        let (store, clock) = store(24);
        // No activation yet: nothing to review.
        assert!(store.queue_due_improve().unwrap().is_empty());
        activation(&store, "post:1", (10 * DAY_MS, 10 * DAY_MS), "settled");
        assert!(store.queue_due_improve().unwrap().is_empty());
        // Day 11 is due; the run queues once.
        clock.step(Timestamp(11 * DAY_MS + 5));
        let [run] = store.queue_due_improve().unwrap().try_into().unwrap();
        assert_eq!(store.activation(run).unwrap().subject, "improve");
        assert!(store.queue_due_improve().unwrap().is_empty());
        store
            .conn
            .execute(
                "UPDATE activations SET state = 'ended', end_reason = 'settled' WHERE id = ?1",
                [run],
            )
            .unwrap();
        // A restart later that day runs nothing more.
        clock.step(Timestamp(11 * DAY_MS + HOUR_MS));
        assert!(store.queue_due_improve().unwrap().is_empty());
        // Missed across three days: one run.
        clock.step(Timestamp(14 * DAY_MS + HOUR_MS));
        assert_eq!(store.queue_due_improve().unwrap().len(), 1);
        assert!(store.queue_due_improve().unwrap().is_empty());
    }

    #[test]
    fn improve_every_hours_zero_runs_nothing() {
        let (store, clock) = store(0);
        activation(&store, "post:1", (10 * DAY_MS, 10 * DAY_MS), "settled");
        clock.step(Timestamp(20 * DAY_MS));
        assert!(store.queue_due_improve().unwrap().is_empty());
    }

    #[test]
    fn the_period_starts_at_the_last_run_that_reported_and_its_report_is_the_input() {
        let (store, _) = store(24);
        let now = 10 * DAY_MS;
        activation(
            &store,
            "post:1",
            (now - 9 * DAY_MS, now - 9 * DAY_MS),
            "settled",
        );
        let period = store.improve_period(ROLE).unwrap();
        assert_eq!(
            (period.since, period.report),
            (Timestamp(now - 7 * DAY_MS), None)
        );

        let run = activation(
            &store,
            "improve",
            (now - 2 * DAY_MS, now - 2 * DAY_MS + 60),
            "settled",
        );
        let report = post(
            &store,
            (ROLE, ROLE, "post"),
            now - 2 * DAY_MS + 50,
            "Wrote L-1.",
        );
        set(&store, report, "activation", run.into());
        // A later run that failed with a report does not count.
        let failed = activation(
            &store,
            "improve",
            (now - DAY_MS, now - DAY_MS + 60),
            "failed",
        );
        let other = post(
            &store,
            (ROLE, ROLE, "post"),
            now - DAY_MS + 50,
            "Half done.",
        );
        set(&store, other, "activation", failed.into());
        assert!(store.improve_reported(run).unwrap());

        let period = store.improve_period(ROLE).unwrap();
        assert_eq!(period.since, Timestamp(now - 2 * DAY_MS));
        assert_eq!(
            period.report.map(|post| post.body),
            Some("Wrote L-1.".to_string())
        );
    }

    #[test]
    fn refusals_group_by_error_with_the_largest_count_first() {
        let (store, _) = store(24);
        let now = 10 * DAY_MS;
        let a = activation(&store, "improve", (now - 100, now - 50), "settled");
        let b = activation(&store, "post:1", (now - 100, now - 50), "settled");
        store.record_refusal(a, "unpark", "no").unwrap();
        let first = store.record_refusal(a, "close", "refused").unwrap();
        store.record_refusal(b, "close", "refused").unwrap();
        let period = store.improve_period(ROLE).unwrap();
        assert_eq!(
            store.improve_refusals(ROLE, &period).unwrap(),
            vec![
                format!("- 2x (R-{first}; close): refused; A-{a}, A-{b}\n"),
                format!("- 1x (R-1; unpark): no; A-{a}\n"),
            ]
        );
    }

    /// A raw `improve` activation of `ROLE`, queued, started and ended at the
    /// given times.
    fn improve_run(store: &Store, (queued, started, ended): (i64, i64, i64), reason: &str) -> i64 {
        store
            .conn
            .query_row(
                "INSERT INTO activations (role, subject_kind, state, end_reason, queued_at,
                     started_at, ended_at, tokens)
                 VALUES (?1, 'improve', 'ended', ?2, ?3, ?4, ?5, 0) RETURNING id",
                params![ROLE, reason, queued, started, ended],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn a_run_queued_before_a_due_time_and_started_after_it_is_not_missed() {
        let (store, clock) = store(24);
        activation(&store, "post:1", (10 * DAY_MS, 10 * DAY_MS), "settled");
        // Queued at 23:59 on day 10, started and ended after midnight.
        improve_run(
            &store,
            (11 * DAY_MS - 1000, 11 * DAY_MS + 500, 11 * DAY_MS + 900),
            "settled",
        );
        clock.step(Timestamp(11 * DAY_MS + 1000));
        assert!(store.queue_due_improve().unwrap().is_empty());
        // One that started before the due time is missed.
        clock.step(Timestamp(12 * DAY_MS + 1000));
        assert_eq!(store.queue_due_improve().unwrap().len(), 1);
    }

    #[test]
    fn tokens_sum_the_four_usage_fields_not_the_runners_total() {
        let (store, _) = store(24);
        let now = 10 * DAY_MS;
        execute(
            &store,
            "INSERT INTO activations (role, subject_kind, subject_id, state, end_reason,
                 queued_at, started_at, ended_at, tokens, tokens_in, tokens_out, cache_read,
                 cache_write)
             VALUES (?1, 'post', '1', 'ended', 'settled', ?2, ?2, ?2, 100, 50, 50, 10000, 500)",
            params![ROLE, now - 1000],
        );
        let period = store.improve_period(ROLE).unwrap();
        assert_eq!(
            store.improve_activations(ROLE, &period).unwrap(),
            vec!["- A-1 post:1 - settled 10600\n".to_string()]
        );
        assert!(
            store
                .improve_cost(ROLE, &period)
                .unwrap()
                .contains("- post settled: 1, 10600\n")
        );
    }

    /// A fire as yardd writes it now: the headline line, a blank line, then
    /// the commitment's text.
    fn fire(store: &Store, at: i64) -> i64 {
        post(
            store,
            ("yardd", ROLE, "due"),
            at,
            &format!(
                "{ROLE} has owed a reply here for 1 day\n\nC-1: check CI\ntrigger: every:1h\n"
            ),
        )
    }

    #[test]
    fn a_fire_in_the_old_shape_is_counted_and_c_20_does_not_match_c_201() {
        let (store, _) = store(24);
        let now = 10 * DAY_MS;
        for id in [20, 201] {
            execute(
                &store,
                "INSERT INTO commitments (id, role, trigger, text, state, created_at, created_by, repeat)
                 VALUES (?1, ?2, 'every:1h', 'check CI', 'open', 0, ?2, 1)",
                params![id, ROLE],
            );
        }
        // The period starts at the first activation, so one comes first.
        activation(&store, "post:9", (now - 5000, now - 4900), "settled");
        // C-201 fired once in the old shape and once headlined; C-20 never.
        post(
            &store,
            ("yardd", ROLE, "due"),
            now - 1000,
            "C-201: check CI\ntrigger: every:1h\n",
        );
        post(
            &store,
            ("yardd", ROLE, "due"),
            now - 500,
            &format!(
                "{ROLE} has owed a reply here for 1 day\n\nC-201: check CI\ntrigger: every:1h\n"
            ),
        );
        let period = store.improve_period(ROLE).unwrap();
        let repeating = store.improve_repeating(ROLE, &period).unwrap();
        let line = |id: &str| {
            repeating
                .iter()
                .find(|line| line.starts_with(&format!("- C-{id} ")))
                .unwrap_or_else(|| panic!("no line for C-{id}: {repeating:?}"))
                .clone()
        };
        assert!(line("201").contains(": 2 fires, "), "{repeating:?}");
        assert!(line("20").contains(": 0 fires, "), "{repeating:?}");
    }

    #[test]
    fn a_repeating_commitment_counts_fires_not_activations_and_every_kind_of_write() {
        let (store, _) = store(24);
        let now = 10 * DAY_MS;
        execute(
            &store,
            "INSERT INTO commitments (role, trigger, text, state, created_at, created_by, repeat)
             VALUES (?1, 'every:1h', 'check CI', 'open', 0, ?1, 1)",
            [ROLE],
        );
        let evidence = post(&store, (ROLE, "owner", "post"), now - 9000, "CI is red");
        // Five fires. The first activation took the first fire and wrote a
        // lesson; the second took the next three, folded, and wrote nothing;
        // the third failed with nothing written, and its restart recorded a
        // miss.
        activation(&store, "post:9", (now - 5000, now - 4900), "settled");
        for at in [3000, 2000, 1500, 1000, 350] {
            fire(&store, now - at);
        }
        let first = activation(&store, "due:1", (now - 2900, now - 2800), "settled");
        activation(&store, "due:1", (now - 500, now - 400), "settled");
        let third = activation(&store, "due:1", (now - 300, now - 250), "failed");
        let restart = activation(&store, "due:1", (now - 200, now - 100), "settled");
        execute(
            &store,
            "UPDATE activations SET retry_of = ?1 WHERE id = ?2",
            [third, restart],
        );
        let store = store.with_activation(first, ROLE);
        let new = crate::store::NewLesson {
            role: ROLE.to_string(),
            kind: crate::store::LessonKind::Fact,
            scopes: vec!["always".to_string()],
            evidence: format!("P-{evidence}"),
            text: "CI is red on Mondays".to_string(),
            replaces: None,
        };
        store.add_lesson(&new, 8000).unwrap();
        let store = store.with_activation(restart, ROLE);
        store
            .add_miss(evidence, "context", ROLE, "missed the note")
            .unwrap();
        let period = store.improve_period(ROLE).unwrap();
        let repeating = store.improve_repeating(ROLE, &period).unwrap();
        assert_eq!(repeating.len(), 1);
        assert!(
            repeating[0].ends_with(": 5 fires, 400 tokens, 3 with no write\n"),
            "{repeating:?}"
        );
    }

    #[test]
    fn a_fire_yardd_wrote_is_counted() {
        let (store, _) = store(24);
        execute(
            &store,
            "INSERT INTO commitments (role, trigger, text, state, created_at, created_by, repeat)
             VALUES (?1, 'every:1h', 'check CI', 'open', 0, ?1, 1)",
            [ROLE],
        );
        let commitment = store.commitment(1).unwrap();
        store.fire(&commitment, "", None).unwrap().unwrap();
        let period = store.improve_period(ROLE).unwrap();
        let repeating = store.improve_repeating(ROLE, &period).unwrap();
        assert!(repeating[0].contains(": 1 fires, "), "{repeating:?}");
    }

    #[test]
    fn writes_other_than_posts_record_the_activation_that_made_them() {
        let (store, _) = store(24);
        let now = 10 * DAY_MS;
        let a = activation(&store, "improve", (now - 100, now - 50), "settled");
        let evidence = post(&store, (ROLE, "owner", "post"), now - 200, "x");
        let store = store.with_activation(a, ROLE);
        let lesson = |text: &str| crate::store::NewLesson {
            role: ROLE.to_string(),
            kind: crate::store::LessonKind::Fact,
            scopes: vec!["always".to_string()],
            evidence: format!("P-{evidence}"),
            text: text.to_string(),
            replaces: None,
        };
        let added = store.add_lesson(&lesson("one"), 8000).unwrap().id;
        let retired = store.add_lesson(&lesson("two"), 8000).unwrap().id;
        store
            .retire_lesson(retired, "stale", Some(&format!("A-{a}")))
            .unwrap();
        let open = store
            .add_commitment(ROLE, "post:post", "answer it", 30)
            .unwrap()
            .id;
        store
            .close_commitment(open, crate::store::CommitmentState::Dropped, Some("moot"))
            .unwrap();
        let miss = store.add_miss(evidence, "context", ROLE, "why").unwrap().id;
        let one = |sql: &str, id: i64| -> Option<i64> {
            store.conn.query_row(sql, [id], |row| row.get(0)).unwrap()
        };
        assert_eq!(
            one("SELECT activation FROM lessons WHERE id = ?1", added),
            Some(a)
        );
        assert_eq!(
            one(
                "SELECT retired_activation FROM lessons WHERE id = ?1",
                retired
            ),
            Some(a)
        );
        assert_eq!(
            one("SELECT activation FROM commitments WHERE id = ?1", open),
            Some(a)
        );
        assert_eq!(
            one(
                "SELECT closed_activation FROM commitments WHERE id = ?1",
                open
            ),
            Some(a)
        );
        assert_eq!(
            one("SELECT activation FROM misses WHERE id = ?1", miss),
            Some(a)
        );
    }

    #[test]
    fn commitment_history_keeps_old_fired_ones_and_repeating_ones_dropped_in_the_period() {
        let (store, _) = store(24);
        let now = 10 * DAY_MS;
        activation(
            &store,
            "post:1",
            (now - 2 * DAY_MS, now - 2 * DAY_MS),
            "settled",
        );
        let add = |trigger: &str,
                   state: &str,
                   repeat: i64,
                   at: i64,
                   fired: Option<i64>,
                   closed: Option<i64>| {
            execute(
                &store,
                "INSERT INTO commitments (role, trigger, text, state, created_at, created_by,
                     repeat, fired_at, closed_at, closed_by)
                 VALUES (?1, ?2, 'text', ?3, ?4, ?1, ?5, ?6, ?7, ?1)",
                params![ROLE, trigger, state, at, repeat, fired, closed],
            );
        };
        // Added and fired days before the period, still not done.
        add(
            "post:post",
            "fired",
            0,
            now - 6 * DAY_MS,
            Some(now - 6 * DAY_MS),
            None,
        );
        // A newer change.
        add("post:post", "open", 0, now - 1000, None, None);
        // A repeating commitment added earlier, dropped in the period.
        add(
            "every:1h",
            "dropped",
            1,
            now - 6 * DAY_MS,
            Some(now - 5000),
            Some(now - 4000),
        );
        // Closed before the period: absent.
        add(
            "post:post",
            "done",
            0,
            now - 6 * DAY_MS,
            None,
            Some(now - 5 * DAY_MS),
        );
        let period = store.improve_period(ROLE).unwrap();
        let entries = store.improve_commitments(ROLE, &period).unwrap();
        assert_eq!(entries.len(), 3, "{entries:?}");
        assert!(
            entries[0].starts_with("- C-1 fired, not done"),
            "{entries:?}"
        );
        assert!(entries[1].starts_with("- C-2 open"), "{entries:?}");
        assert!(
            entries[2].starts_with("- C-3 repeating dropped every:1h"),
            "{entries:?}"
        );
    }

    #[test]
    fn a_retry_reads_the_restarts_final_text_too() {
        let (store, _) = store(24);
        let now = 10 * DAY_MS;
        let dir = crate::store::testing::temp_path("improve-retries");
        std::fs::create_dir_all(&dir).unwrap();
        let (first, second) = (dir.join("first.log"), dir.join("second.log"));
        std::fs::write(&first, "the first ran out of time").unwrap();
        std::fs::write(&second, "the restart finished the job").unwrap();
        let a = activation(&store, "post:1", (now - 300, now - 200), "unsettled");
        let r = activation(&store, "post:1", (now - 100, now - 50), "settled");
        execute(
            &store,
            "UPDATE activations SET log = ?3, retry_of = CASE id WHEN ?2 THEN ?1 END
             WHERE id IN (?1, ?2)",
            params![a, r, first.to_str().unwrap()],
        );
        execute(
            &store,
            "UPDATE activations SET log = ?2 WHERE id = ?1",
            params![r, second.to_str().unwrap()],
        );
        let period = store.improve_period(ROLE).unwrap();
        let retries = store.improve_retries(ROLE, &period).unwrap();
        assert_eq!(retries.len(), 1, "{retries:?}");
        assert!(retries[0].contains(&format!("A-{a} final: the first ran out of time")));
        assert!(retries[0].contains(&format!("A-{r} final: the restart finished the job")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_refusal_group_keeps_every_activation_id() {
        let (store, _) = store(24);
        let now = 10 * DAY_MS;
        let ids: Vec<i64> = (0..12)
            .map(|_| activation(&store, "post:1", (now - 100, now - 50), "settled"))
            .collect();
        for id in &ids {
            store.record_refusal(*id, "close", "refused").unwrap();
        }
        let period = store.improve_period(ROLE).unwrap();
        let [group] = store
            .improve_refusals(ROLE, &period)
            .unwrap()
            .try_into()
            .unwrap();
        for id in &ids {
            assert!(group.contains(&format!("A-{id}")), "{group}");
        }
        assert!(!group.contains("more"), "{group}");
    }
}
