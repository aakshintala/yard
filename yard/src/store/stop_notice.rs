//! A stop's notice (console-api.md, What `yardd` posts, "A stop's notice"):
//! what a park's post says. Its headline is `<id> stopped in <step>:
//! <cause>`, the cause being the stopping job's `summary`, else the cause
//! built for the reason, else the reason's headline; its body says what
//! happened, the `Next:` line for the reason and the ticket's full title.

use serde_json::Value;

use super::cards::Stop;
use super::events::EventRow;
use super::handoffs::Handoff;
use super::parks::park_headline;
use super::{Labels, Store, StoreError};
use crate::values::ids::{JobId, TicketId};

/// The most bytes a `blocked` or `question` form's `summary` holds.
pub(crate) const SUMMARY_MAX_BYTES: usize = 80;

/// The most bytes of the job's `details` or `question` the notice quotes.
const HAPPENED_MAX_BYTES: usize = 400;

/// What is wrong with a `summary`: it must be one line of at most
/// [`SUMMARY_MAX_BYTES`] saying what stopped the job, and not blank when
/// `required`. The fault states the rule.
pub(super) fn summary_fault(value: &Value, required: bool) -> Option<String> {
    const RULE: &str = "one line of at most 80 bytes saying what stopped you, for a reader who \
                        has not seen the ticket, such as \"the box was overloaded\"";
    let Some(text) = value.as_str() else {
        return Some(format!("`summary`: must be a string, {RULE}"));
    };
    let fault = if required && text.trim().is_empty() {
        "is blank".to_string()
    } else if text.contains(['\n', '\r']) {
        "holds a newline".to_string()
    } else if text.len() > SUMMARY_MAX_BYTES {
        format!("is {} bytes", text.len())
    } else {
        return None;
    };
    Some(format!("`summary`: {fault}; it must be {RULE}"))
}

/// What `stop_basis` works out: the stopping job, the built cause with its
/// second part, and the Cause.
type StopBasis = (Option<Handoff>, Option<(String, String)>, String);

impl Store {
    /// The job that stopped at `row`, the cause built for `reason` from the
    /// stop's record, and the Cause (the stopping job's `summary`, else the
    /// built cause, else the reason's headline). The one place the Cause is
    /// worked out: the notice and `GET /api/system`'s Parked row both read it.
    fn stop_basis(
        &self,
        row: &EventRow,
        reason: &str,
        labels: &Labels,
    ) -> Result<StopBasis, StoreError> {
        // The newest of each is all that `stopping_handoff` and `reason_cause`
        // look at.
        let names = [
            super::handoffs::JOB_ENDED,
            "job.started",
            "job.model_picked",
            "job.stopped",
        ];
        let events = self.newest_named(row.ticket, &names, row.seq)?;
        let before: Vec<&EventRow> = events.iter().collect();
        let job = self.stopping_handoff(&before)?;
        let branch = self.ticket(row.ticket)?.branch;
        let built = reason_cause(reason, row, &before, branch.as_deref(), labels);
        let summary = job
            .as_ref()
            .map(|job| job.text("summary").trim().to_string())
            .filter(|summary| !summary.is_empty());
        let cause = summary
            .or_else(|| built.as_ref().map(|(cause, _)| cause.clone()))
            .unwrap_or_else(|| park_headline(reason).to_string());
        Ok((job, built, cause))
    }

    /// The park alert's Cause of the stop `row`, a park with `reason`.
    pub(super) fn stop_cause(&self, row: &EventRow, reason: &str) -> Result<String, StoreError> {
        Ok(self.stop_basis(row, reason, &Labels::default())?.2)
    }

    /// The notice of the stop `row`, a park with `reason`.
    pub(super) fn stop_notice(
        &self,
        row: &EventRow,
        reason: &str,
        labels: &Labels,
    ) -> Result<Stop, StoreError> {
        let title = self.ticket(row.ticket)?.title;
        let (job, built, cause) = self.stop_basis(row, reason, labels)?;
        let happened = match &job {
            Some(job) => {
                let said = match job.outcome.as_str() {
                    "question" => job.text("question"),
                    _ => job.form["blocked"]["details"].as_str().unwrap_or_default(),
                };
                to_sentence_end(said.trim(), HAPPENED_MAX_BYTES)
            }
            None => built.map(|(_, facts)| facts).unwrap_or_default(),
        };
        Ok(Stop {
            id: row.ticket,
            title,
            step: row.payload["step"].as_str().map(str::to_string),
            cause,
            happened,
            next: next_line(reason, row.ticket),
        })
    }

    /// The form of the job whose end stopped the ticket: the newest job
    /// record before the stop is that job's `job.ended`, with outcome
    /// `blocked` or `question`. A job started after it means a later job
    /// stopped, which wrote no form.
    fn stopping_handoff(&self, before: &[&EventRow]) -> Result<Option<Handoff>, StoreError> {
        let last = before.iter().rev().find(|event| {
            matches!(
                event.name.as_str(),
                super::handoffs::JOB_ENDED | "job.started" | "job.model_picked"
            )
        });
        let Some(ended) = last.filter(|event| event.name == super::handoffs::JOB_ENDED) else {
            return Ok(None);
        };
        if !matches!(
            ended.payload["outcome"].as_str(),
            Some("blocked" | "question")
        ) {
            return Ok(None);
        }
        match ended.payload["job"].as_i64() {
            Some(job) => self.handoff(JobId(job)),
            None => Ok(None),
        }
    }
}

/// `text` up to the end of its third sentence: the most the notice's first
/// paragraph says.
fn at_third_sentence(text: &str) -> &str {
    let mut ends = text.char_indices().filter(|(i, c)| {
        matches!(c, '.' | '?' | '!') && text[i + 1..].starts_with(char::is_whitespace)
    });
    match ends.nth(2) {
        Some((i, _)) => &text[..i + 1],
        None => text,
    }
}

/// `text` cut to at most three sentences and `max` bytes at the end of a sentence, or at a
/// character with "…" when no sentence ends in it.
fn to_sentence_end(text: &str, max: usize) -> String {
    let text = at_third_sentence(text);
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let head = &text[..end];
    let sentence = head
        .char_indices()
        .rev()
        .find(|(i, c)| {
            matches!(c, '.' | '?' | '!') && text[i + 1..].starts_with(char::is_whitespace)
        })
        .map(|(i, _)| i + 1);
    match sentence {
        Some(cut) => head[..cut].to_string(),
        None => {
            let mut end = max.saturating_sub("…".len());
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            format!("{}…", text[..end].trim_end())
        }
    }
}

/// The cause built for a park no job wrote, which names the thing yard
/// holds, and the facts it is built from as the notice's first paragraph;
/// `None` where the record does not hold them.
fn reason_cause(
    reason: &str,
    row: &EventRow,
    before: &[&EventRow],
    branch: Option<&str>,
    labels: &Labels,
) -> Option<(String, String)> {
    let seen = row.payload["seen"].as_str().unwrap_or_default();
    let fixed = |cause: &str| Some((cause.to_string(), String::new()));
    match reason {
        "merge_conflict" => {
            let (_, files) = seen.split_once("conflicts in ")?;
            let files = files.split(", and ").next().unwrap_or_default();
            let files: Vec<&str> = files
                .split(", ")
                .map(str::trim)
                .filter(|file| !file.is_empty())
                .collect();
            let first = files.first()?;
            let cause = match files.len() - 1 {
                0 => format!("conflicts with main in {first}"),
                1 => format!("conflicts with main in {first} and 1 more file"),
                n => format!("conflicts with main in {first} and {n} more files"),
            };
            Some((
                cause,
                format!("Merging main conflicts in {}.", files.join(", ")),
            ))
        }
        // A verify's `environment` finding parks with no stopping job: its
        // `seen` gives each failed command and last error line (t-819).
        "environment" => {
            let failed: Vec<&str> = seen
                .lines()
                .filter_map(|line| line.trim().strip_prefix("failed: "))
                .collect();
            let first = failed.first()?;
            Some((
                format!("the host or a tool failed: {first}"),
                format!(
                    "The verify says the host or a tool failed, not the change:\n{}",
                    failed.join("\n")
                ),
            ))
        }
        "pr_closed" => fixed("its pull request was closed without merging"),
        "nothing_built" => fixed("the builder made no change"),
        "stopped" => {
            let stop = before
                .iter()
                .rev()
                .find(|event| event.name == "job.stopped")?;
            let by = stop.payload["by"].as_str()?;
            let why = stop.payload["why"].as_str().unwrap_or_default().trim();
            let first = why.lines().map(str::trim).find(|line| !line.is_empty());
            Some(match first {
                Some(first) => (
                    format!("stopped by {}: {first}", labels.label(by)),
                    format!("{} stopped its job: {why}", labels.start(by)),
                ),
                None => (
                    format!("stopped by {}", labels.label(by)),
                    format!("{} stopped its job.", labels.start(by)),
                ),
            })
        }
        _ => other_cause(reason, row, seen, branch),
    }
}

/// The causes built from the park's `seen` for the reasons no job writes.
fn other_cause(
    reason: &str,
    row: &EventRow,
    seen: &str,
    branch: Option<&str>,
) -> Option<(String, String)> {
    let seen = seen.trim();
    if reason == "spend.stopped" {
        // The brake's event holds the spend and the median, not a `seen`.
        let spent = row.payload["cost_usd"].as_f64()?;
        let median = row.payload["median_cost_usd"].as_f64()?;
        // The factor the brake stopped at; an event from before it was
        // written stopped at today's default.
        let factor = row.payload["factor"]
            .as_u64()
            .unwrap_or(crate::values::limits::Limits::DEFAULT.spend_factor.into());
        let limit = median * factor as f64;
        return Some((
            format!("reached its spending limit of ${limit:.2}"),
            format!(
                "It has spent ${spent:.2}, more than {factor} times the ${median:.2} median of \
                 tickets like it."
            ),
        ));
    }
    if seen.contains(crate::values::rounds::PAST_MAX_ROUND) {
        // Past the limit's max_round no unpark admits another round
        // (parks.md, "Lift a brake").
        return Some((
            "the last round is spent: close the ticket, split it, or raise max_round".to_string(),
            seen.to_string(),
        ));
    }
    if reason == "round_limit" || reason == "no_progress" {
        // A no_progress park says how many equal events it stopped at
        // ("the last <n> events are the same: ..."); the round limit, and a
        // record that says no count, stop at the round limit.
        let n = seen
            .strip_prefix("the last ")
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|n| n.parse::<u32>().ok())
            .filter(|_| reason == "no_progress")
            .unwrap_or(crate::values::rounds::STOP_AT);
        return Some((format!("{n} rounds without progress"), seen.to_string()));
    }
    if reason == "head_moved" {
        let cause = match branch {
            Some(branch) => format!("someone else pushed to {branch}"),
            None => "someone else pushed to the branch".to_string(),
        };
        return Some((cause, seen.to_string()));
    }
    let first = seen.lines().map(str::trim).find(|line| !line.is_empty())?;
    let first = first.trim_end_matches('.');
    let cause = match reason {
        "ci_failed" if seen.starts_with("shared failure: ") => {
            // "shared failure: <tests> also on <tickets>" (t-847).
            let rest = first.strip_prefix("shared failure: ")?;
            let (tests, tickets) = rest.split_once(" also on ")?;
            format!("{tests} also fail on {tickets}")
        }
        "ci_failed" => {
            let names = match seen.strip_prefix("CI failed on ") {
                Some(rest) => rest.split(';').next(),
                None => seen
                    .strip_prefix("failed checks: ")
                    .map(|rest| rest.lines().next().unwrap_or_default()),
            };
            let name = names?.split(',').next()?.trim();
            format!("{name} failed after a fix")
        }
        "ci_missing" => {
            // The record reads "<cause>; no check started on <sha> in <n> minutes".
            let sha = seen[seen.find("no check started on ")? + "no check started on ".len()..]
                .split(' ')
                .next()?;
            match seen.contains("conflicts with main") {
                true => format!("no check started on {sha}: the PR conflicts with main"),
                false => format!("no check started on {sha}"),
            }
        }
        "merge_refused" => {
            // The record reads "GitHub refused the merge <n> times; last: <message>".
            let message = seen.split_once("last: ").map_or(first, |(_, rest)| rest);
            let message = message.lines().next().unwrap_or_default().trim();
            format!(
                "GitHub refused the merge: {}",
                message.trim_end_matches('.')
            )
        }
        "finding_stuck" => format!("still open after two fixes: {first}"),
        "workflow_edit" => {
            let (_, rest) = seen.split_once(" edits ")?;
            let line = rest.lines().next()?;
            let paths = line.split(". ").next()?.trim_end_matches('.').trim();
            format!("it edits {paths}")
        }
        "pass_failed" => {
            let last = seen.split_once("the last: ")?.1.lines().next()?.trim();
            format!("yard failed three times on this: {last}")
        }
        "host_lost" => first.to_string(),
        // The record reads "the branch changes <n> lines, over <limit> ...".
        "too_big" => {
            let rest = first.strip_prefix("the branch changes ")?;
            let lines = rest.split(' ').next()?;
            format!("the change is {lines} lines: split it or rule it whole")
        }
        _ => return None,
    };
    Some((cause, seen.to_string()))
}

/// The `Next:` line of a stop, by its reason: what ends it, and the
/// command.
pub(crate) fn next_line(reason: &str, id: TicketId) -> String {
    match reason {
        "merge_conflict" => {
            format!("Next: repair the conflict, or unpark to let a fix job try (yard unpark {id}).")
        }
        "ci_failed" => format!(
            "Next: read the failing check, then unpark with a ruling (yard unpark {id} --ruling <text>)."
        ),
        "ci_missing" => format!("Next: unpark once checks can run (yard unpark {id})."),
        "merge_refused" => format!("Next: fix what GitHub names, then unpark (yard unpark {id})."),
        "head_moved" => format!("Next: decide whose commits stay, then unpark (yard unpark {id})."),
        "finding_stuck" => {
            format!(
                "Next: settle the finding (yard settle {id}) or unpark with a ruling (yard unpark {id} --ruling <text>)."
            )
        }
        "round_limit" | "no_progress" | "nothing_built" => format!(
            "Next: rule on what {}, then unpark (yard unpark {id} --ruling <text>).",
            match reason {
                "nothing_built" => "to build",
                _ => "is left",
            }
        ),
        "spend.stopped" => format!("Next: unpark if the rest is worth it (yard unpark {id})."),
        "workflow_edit" => format!(
            "Next: the workflows grant holder follows the park's instructions, then unparks (yard unpark {id})."
        ),
        "pr_closed" => "Next: reopen it and unpark, or close the ticket.".to_string(),
        "merge_workflow" => format!(
            "Next: merge the PR by hand with --match-head-commit, as the detail says, then \
             unpark (yard unpark {id})."
        ),
        "stopped" => format!("Next: unpark when it should run again (yard unpark {id})."),
        "pass_failed" => format!("Next: fix yard, then unpark (yard unpark {id})."),
        "host_lost" => format!(
            "Next: unpark once the host reconnects, or it runs on another host when one fits \
             (yard unpark {id})."
        ),
        "spec_gap" => format!("Next: decide it (yard unpark {id} --ruling <text>)."),
        "too_big" => format!(
            "Next: split it into tickets and close it, or rule that it stays whole \
             (yard unpark {id} --ruling <text>)."
        ),
        "plan_review" => format!(
            "Next: accept the plan (yard unpark {id}), rule on it (yard unpark {id} --ruling \
             <text>), split it (yard ticket close {id} --split <json>) or replan (yard ticket \
             place {id} plan --decision <D>)."
        ),
        "questions" | "question" => format!("Next: answer it (yard answer {id} --text <text>)."),
        "environment" => {
            format!("Next: unpark when the host is fixed or quieter (yard unpark {id}).")
        }
        "denied" => "Next: rule on the command (parks.md, denied).".to_string(),
        "job_failed" => format!("Next: read the log, then unpark or close (yard unpark {id})."),
        _ => format!("Next: read the detail, then unpark or close (yard unpark {id})."),
    }
}

#[cfg(test)]
#[path = "stop_notice/tests.rs"]
mod tests;
