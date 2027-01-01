//! The measures of `yard stats pipeline` (`docs/design/pipeline.md`, section
//! 6, D-233-1): over the tickets that merged in a window, each figure from the
//! store alone, split by the session the fix jobs ran in.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde_json::Value;

use super::rounds::nearest_rank;
use super::{Store, StoreError};
use crate::values::ids::{TicketId, Timestamp};
use crate::values::runner::JobKind;

/// The fewest tickets each side of the rule needs before it is judged.
pub const FEWEST_TO_JUDGE: u32 = 5;
/// The most tokens per ticket the resumed tickets may take, as a multiple of
/// the baseline's.
pub const TOKEN_LIMIT: f64 = 1.5;
const WEEK_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// Which session a merged ticket's fix jobs ran in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Split {
    /// Its jobs recorded a session, and no fix job started a new one: every
    /// fix resumed the builder's session, or there was no fix.
    Resumed,
    /// A fix job started a new session.
    New,
    /// No job of it recorded a session: a ticket from before sessions.
    Unrecorded,
}

/// What the record of one merged ticket gives.
#[derive(Debug, Clone, PartialEq, Default)]
struct Facts {
    repo: String,
    split: Option<Split>,
    rounds: u32,
    tokens: u64,
    repeated: u32,
    resets: u32,
    model_jobs: u32,
    no_result_retries: u32,
    no_verdict_retries: u32,
    no_result_parks: u32,
    form_refusals: u32,
    questions: Vec<i64>,
    claim_to_merge: Option<i64>,
    receipts: u32,
    receipt_ms: i64,
    /// The week each CI failure on a head whose local check passed began.
    ci_failures: Vec<i64>,
}

/// The figures of one set of merged tickets. A per-ticket figure is a mean
/// over `tickets`; a time is whole seconds, by nearest rank.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Figures {
    pub tickets: u32,
    pub fix_rounds: f64,
    /// Input, output, cache read and cache write tokens of every job but the
    /// check; a job that gave none of the four counts its `tokens`.
    pub tokens: f64,
    /// Findings a fix claimed `fixed` that the next verify left open.
    pub repeated_findings: f64,
    /// Jobs that started a new session after `yard session reset`.
    pub session_resets: u32,
    /// Jobs that picked a model.
    pub model_jobs: u32,
    /// Turns retried with the "End with `yard job end`" line (`no_result`).
    pub no_result_retries: u32,
    /// Reviewer and verify jobs retried after the harness ended their turn
    /// failed with no verdict (`no_verdict`).
    pub no_verdict_retries: u32,
    /// Parks of a job that ended with no result recorded.
    pub no_result_parks: u32,
    /// Job-end forms the store refused.
    pub form_refusals: u32,
    /// `question` parks per ticket, and the median time one stayed parked.
    pub questions: f64,
    pub question_median_secs: Option<i64>,
    /// The median time from a ticket's first claim to its merge.
    pub claim_to_merge_median_secs: Option<i64>,
    /// Checks answered by a receipt, and the run time of the checks that
    /// left the receipts.
    pub receipts: u32,
    pub receipt_saved_secs: i64,
}

/// CI failures on a head whose local check passed, in one repo's week.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CiWeek {
    pub repo: String,
    /// The week's Monday, `YYYY-MM-DD`.
    pub week: String,
    pub failures: u32,
}

/// One window's figures: every merged ticket, then by split.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Window {
    pub from: Timestamp,
    pub to: Timestamp,
    pub all: Figures,
    pub resumed: Figures,
    pub new: Figures,
    pub unrecorded: Figures,
    pub ci_failures: Vec<CiWeek>,
}

/// One test of section 6's rule: the trial's resumed tickets beside the
/// baseline's tickets.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Test {
    pub name: &'static str,
    pub resumed: f64,
    pub baseline: f64,
    /// The most `resumed` may be and hold.
    pub limit: f64,
    pub held: bool,
}

/// What the rule says: `kept`, `not kept`, or too few tickets to judge.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PipelineStats {
    pub repo: Option<String>,
    pub trial: Window,
    pub baseline: Window,
    pub tests: Vec<Test>,
    pub verdict: &'static str,
}

fn median(mut values: Vec<i64>) -> Option<i64> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    Some(nearest_rank(&values, 50) / 1000)
}

fn figures<'a>(facts: impl Iterator<Item = &'a Facts>) -> Figures {
    let facts: Vec<&Facts> = facts.collect();
    let n = facts.len() as u32;
    let mean = |field: fn(&Facts) -> f64| match n {
        0 => 0.0,
        _ => facts.iter().map(|f| field(f)).sum::<f64>() / f64::from(n),
    };
    let sum = |field: fn(&Facts) -> u32| facts.iter().map(|f| field(f)).sum();
    Figures {
        tickets: n,
        fix_rounds: mean(|f| f64::from(f.rounds)),
        tokens: mean(|f| f.tokens as f64),
        repeated_findings: mean(|f| f64::from(f.repeated)),
        session_resets: sum(|f| f.resets),
        model_jobs: sum(|f| f.model_jobs),
        no_result_retries: sum(|f| f.no_result_retries),
        no_verdict_retries: sum(|f| f.no_verdict_retries),
        no_result_parks: sum(|f| f.no_result_parks),
        form_refusals: sum(|f| f.form_refusals),
        questions: mean(|f| f.questions.len() as f64),
        question_median_secs: median(facts.iter().flat_map(|f| f.questions.clone()).collect()),
        claim_to_merge_median_secs: median(facts.iter().filter_map(|f| f.claim_to_merge).collect()),
        receipts: sum(|f| f.receipts),
        receipt_saved_secs: facts.iter().map(|f| f.receipt_ms).sum::<i64>() / 1000,
    }
}

/// The finding ids of a list, as numbers.
fn ids(value: &Value) -> BTreeSet<i64> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .collect()
}

/// The findings a `fix.done` claimed fixed: those its form's claims call
/// `fixed`, or, on a record from before forms, those it was sent less the
/// ones its report gave no `FIXED` line for.
fn claimed_fixed(payload: &Value) -> BTreeSet<i64> {
    match payload["claims"].as_array() {
        Some(claims) if !claims.is_empty() => claims
            .iter()
            .filter(|claim| {
                claim[1]
                    .as_str()
                    .and_then(|text| text.split(':').next())
                    .is_some_and(|word| word.trim().eq_ignore_ascii_case("fixed"))
            })
            .filter_map(|claim| claim[0].as_i64())
            .collect(),
        _ => {
            let unclaimed = ids(&payload["unclaimed"]);
            ids(&payload["findings"])
                .difference(&unclaimed)
                .copied()
                .collect()
        }
    }
}

impl Store {
    /// The measures of `yard stats pipeline` (pipeline.md section 6,
    /// D-233-1): the trial is the tickets of `repo`, or of every repo, that
    /// first merged from `since` to now; the baseline those of the four
    /// weeks before `since`. The rule is judged on the trial's resumed
    /// tickets against all the baseline's.
    pub fn pipeline_stats(
        &self,
        repo: Option<&str>,
        since: Timestamp,
    ) -> Result<PipelineStats, StoreError> {
        // The trial takes in a merge at this very instant; the baseline
        // ends where the trial begins.
        let now = self.now();
        let trial = self.pipeline_window(repo, since, now, Timestamp(now.0 + 1))?;
        // From a midnight, four weeks are 28 calendar days, however long
        // each day was.
        let day = self.day_of(since);
        let from = match since == day.start {
            true => self.day_numbered(day.number - 28).start,
            false => Timestamp(since.0 - 4 * WEEK_MS),
        };
        let baseline = self.pipeline_window(repo, from, since, since)?;
        let (resumed, base) = (&trial.resumed, &baseline.all);
        let test = |name, resumed: f64, baseline: f64, limit: f64| Test {
            name,
            resumed,
            baseline,
            limit,
            held: resumed <= limit,
        };
        let tests = vec![
            test(
                "fix rounds",
                resumed.fix_rounds,
                base.fix_rounds,
                base.fix_rounds,
            ),
            test(
                "repeated findings",
                resumed.repeated_findings,
                base.repeated_findings,
                base.repeated_findings,
            ),
            test(
                "tokens",
                resumed.tokens,
                base.tokens,
                base.tokens * TOKEN_LIMIT,
            ),
        ];
        let verdict =
            if resumed.tickets < FEWEST_TO_JUDGE || baseline.resumed.tickets < FEWEST_TO_JUDGE {
                "too few tickets to judge"
            } else if tests.iter().all(|test| test.held) {
                "kept"
            } else {
                "not kept"
            };
        Ok(PipelineStats {
            repo: repo.map(str::to_string),
            trial,
            baseline,
            tests,
            verdict,
        })
    }

    /// The figures of the tickets whose first `merge.done` is in
    /// `[from, before)`, the window named `from` to `to`.
    fn pipeline_window(
        &self,
        repo: Option<&str>,
        from: Timestamp,
        to: Timestamp,
        before: Timestamp,
    ) -> Result<Window, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT events.ticket_id, tickets.repo FROM events
             JOIN tickets ON tickets.id = events.ticket_id
             WHERE events.name = 'merge.done' AND (?3 IS NULL OR tickets.repo = ?3)
             GROUP BY events.ticket_id
             HAVING MIN(events.at) >= ?1 AND MIN(events.at) < ?2
             ORDER BY events.ticket_id",
        )?;
        let tickets: Vec<(i64, String)> = statement
            .query_map(params![from.0, before.0, repo], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<Result<_, _>>()?;
        let mut facts = Vec::new();
        for (ticket, repo) in tickets {
            facts.push(self.pipeline_facts(TicketId(ticket), repo)?);
        }
        let of = |split| figures(facts.iter().filter(|f| f.split == Some(split)));
        let mut weeks: BTreeMap<(String, i64), u32> = BTreeMap::new();
        for f in &facts {
            for week in &f.ci_failures {
                *weeks.entry((f.repo.clone(), *week)).or_default() += 1;
            }
        }
        Ok(Window {
            from,
            to,
            all: figures(facts.iter()),
            resumed: of(Split::Resumed),
            new: of(Split::New),
            unrecorded: of(Split::Unrecorded),
            ci_failures: weeks
                .into_iter()
                .map(|((repo, week), failures)| CiWeek {
                    repo,
                    week: self.date_of(Timestamp(week)),
                    failures,
                })
                .collect(),
        })
    }

    /// The Monday at 00:00, in the owner's time zone, that begins the week
    /// of `at`. Day 0 of the epoch was a Thursday.
    fn week_of(&self, at: Timestamp) -> Timestamp {
        let day = self.day_of(at).number;
        self.day_numbered(day - (day + 3).rem_euclid(7)).start
    }

    /// One merged ticket's facts, from its record and its jobs.
    fn pipeline_facts(&self, ticket: TicketId, repo: String) -> Result<Facts, StoreError> {
        let jobs = self.jobs(ticket)?;
        let kinds: HashMap<i64, JobKind> = jobs.iter().map(|job| (job.id.0, job.kind)).collect();
        let mut facts = Facts {
            repo,
            ..Facts::default()
        };
        for job in jobs.iter().filter(|job| job.kind != JobKind::Check) {
            let usage = &job.usage;
            let given = [
                usage.input_tokens,
                usage.output_tokens,
                usage.cache_read_tokens,
                usage.cache_write_tokens,
            ];
            let tokens = match given.iter().any(Option::is_some) {
                true => given
                    .iter()
                    .flatten()
                    .fold(0u64, |sum, n| sum.saturating_add(*n)),
                false => job.tokens.map_or(0, |tokens| tokens.max(0) as u64),
            };
            facts.tokens = facts.tokens.saturating_add(tokens);
        }
        let (mut recorded, mut new_fix) = (false, false);
        let mut claimed: BTreeSet<i64> = BTreeSet::new();
        let mut question: Option<i64> = None;
        let mut claim_at: Option<i64> = None;
        let mut head: Option<String> = None;
        let mut checked: BTreeSet<String> = BTreeSet::new();
        let mut failed: BTreeSet<String> = BTreeSet::new();
        // A CI failure on `commit` counts once, when a local check passed
        // on it first.
        let ci_failed = |commit: Option<String>,
                         at: i64,
                         checked: &BTreeSet<String>,
                         failed: &mut BTreeSet<String>,
                         facts: &mut Facts| {
            if let Some(commit) = commit
                && checked.contains(&commit)
                && failed.insert(commit)
            {
                facts.ci_failures.push(self.week_of(Timestamp(at)).0);
            }
        };
        let names = [
            "job.model_picked",
            "fix.done",
            "verify.done",
            "job.form_refused",
            "job.retried",
            "parked",
            "unparked",
            "question.answered",
            "close.requested",
            "after_merge.done",
            "merge.done",
            "claim.done",
            "push.done",
            "head.adopted",
            "check.done",
            "wait_ci.rerun",
            "wait_ci.merged_main_before_rerun",
        ];
        let mut after = i64::MIN;
        loop {
            let page = self.named_page(ticket, &names, after, 128)?;
            let Some(last) = page.last() else { break };
            after = last.seq;
            for event in page {
                let payload = &event.payload;
                let at = event.at.0;
                let text = |field: &str| payload[field].as_str().map(str::to_string);
                match event.name.as_str() {
                    "job.model_picked" => {
                        facts.model_jobs += 1;
                        if let Some(session) = payload["session"].as_str() {
                            recorded = true;
                            let fix = payload["job"]
                                .as_i64()
                                .and_then(|job| kinds.get(&job))
                                .is_some_and(|kind| *kind == JobKind::Fix);
                            new_fix |= fix && session == "new";
                        }
                        facts.resets += u32::from(payload["why"].as_str() == Some("reset"));
                    }
                    "fix.done" if matches!(payload["outcome"].as_str(), None | Some("done")) => {
                        facts.rounds += 1;
                        claimed = claimed_fixed(payload);
                    }
                    "verify.done" => {
                        let open = ids(&payload["open"]);
                        facts.repeated += claimed.intersection(&open).count() as u32;
                        claimed.clear();
                    }
                    "job.form_refused" => facts.form_refusals += 1,
                    "job.retried" if payload["rule"].as_str() == Some("no_result") => {
                        facts.no_result_retries += 1;
                    }
                    "job.retried" if payload["rule"].as_str() == Some("no_verdict") => {
                        facts.no_verdict_retries += 1;
                    }
                    "parked" => match payload["reason"].as_str() {
                        Some("job_failed")
                            if text("seen")
                                .is_some_and(|seen| seen.contains("no result recorded")) =>
                        {
                            facts.no_result_parks += 1;
                        }
                        Some("question") => question = question.or(Some(at)),
                        Some("ci_failed") => {
                            ci_failed(head.clone(), at, &checked, &mut failed, &mut facts)
                        }
                        _ => {}
                    },
                    "unparked" | "question.answered" | "close.requested" | "after_merge.done"
                    | "merge.done" => {
                        if let Some(start) = question.take() {
                            facts.questions.push(at - start);
                        }
                        if event.name == "merge.done"
                            && facts.claim_to_merge.is_none()
                            && let Some(claim) = claim_at
                        {
                            facts.claim_to_merge = Some(at - claim);
                        }
                    }
                    "claim.done" => claim_at = claim_at.or(Some(at)),
                    "push.done" | "head.adopted" => head = text("commit"),
                    "check.done" => {
                        if let Some(commit) = text("commit") {
                            checked.insert(commit);
                        }
                        if let Some(receipt) = payload["receipt"].as_i64() {
                            facts.receipts += 1;
                            facts.receipt_ms += self.check_run_ms(receipt)?;
                        }
                    }
                    "wait_ci.rerun" => {
                        ci_failed(text("commit"), at, &checked, &mut failed, &mut facts)
                    }
                    "wait_ci.merged_main_before_rerun" => {
                        ci_failed(head.clone(), at, &checked, &mut failed, &mut facts)
                    }
                    _ => {}
                }
            }
        }
        facts.split = Some(match (recorded, new_fix) {
            (_, true) => Split::New,
            (true, false) => Split::Resumed,
            (false, false) => Split::Unrecorded,
        });
        Ok(facts)
    }

    /// How long the check job `job` ran, in ms; 0 when it has not ended.
    fn check_run_ms(&self, job: i64) -> Result<i64, StoreError> {
        let ran: Option<Option<i64>> = self
            .conn
            .query_row(
                "SELECT ended_at - started_at FROM jobs WHERE id = ?1",
                [job],
                |row| row.get(0),
            )
            .optional()?;
        Ok(ran.flatten().unwrap_or(0).max(0))
    }
}

#[cfg(test)]
#[path = "pipeline_stats/tests.rs"]
mod tests;
