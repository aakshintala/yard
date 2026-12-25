//! A verify's reason for keeping a finding open, carried into the next fix
//! (t-292): the fix brief shows the latest verify's `quotes[id]` (file, line
//! and `why`) under the finding, and a fix that answers it without quoting
//! the `why` is recorded as a `pipeline.smell`. Also which findings of a fix
//! survived an earlier one (t-1816).

use std::collections::HashSet;

use serde_json::Value;

use super::describe;
use super::event::Event;

use crate::ports::job_runner::Quote;
use crate::store::Finding;
use crate::types::{FindingId, JobId};

/// The shortest run of a `why`, in characters, that counts as quoting it
/// (D-292-1). A `why` shorter than this must be quoted whole.
pub(super) const QUOTE_RUN: usize = 40;

/// The `pipeline.smell` kind of a fix claim that answers a verify's reason
/// without quoting it.
pub(super) const WHY_NOT_QUOTED: &str = "why_not_quoted";

/// The verify job that wrote it and its quote, for each finding of `open`:
/// from the latest of `verifies` (oldest first, each with its form) whose
/// `open` holds the finding and whose form quotes it with a `why`.
pub(super) fn latest_quotes(
    verifies: &[(JobId, Vec<FindingId>, Option<Value>)],
    open: &[FindingId],
) -> Vec<(FindingId, JobId, Quote)> {
    open.iter()
        .filter_map(|id| {
            verifies.iter().rev().find_map(|(job, kept, form)| {
                if !kept.contains(id) {
                    return None;
                }
                let quote = form_quote(form.as_ref()?, *id)?;
                Some((*id, *job, quote))
            })
        })
        .collect()
}

/// A verify form's quote for `id`, when it gives one with a `why`.
fn form_quote(form: &Value, id: FindingId) -> Option<Quote> {
    let quotes = form["quotes"].as_object()?;
    let (_, quote) = quotes
        .iter()
        .find(|(key, _)| key.trim().parse::<i64>().ok() == Some(id.0))?;
    let quote: Quote = serde_json::from_value(quote.clone()).ok()?;
    (!quote.why.trim().is_empty()).then_some(quote)
}

/// Of `sent`, the findings an earlier fix was sent and a verify that ran
/// after that fix left open, with or without a quote; `events` are the
/// ticket's, oldest first (t-1816). A finding a verify added is not one until
/// a fix has been sent it.
pub(super) fn survived_fix(events: &[Event], sent: &[FindingId]) -> Vec<FindingId> {
    let mut tried: HashSet<FindingId> = HashSet::new();
    let mut survived: HashSet<FindingId> = HashSet::new();
    for event in events {
        match event {
            Event::Fixed { findings, .. } => tried.extend(findings),
            Event::Verified { open, .. } => {
                survived.extend(open.iter().filter(|id| tried.contains(*id)));
            }
            _ => {}
        }
    }
    sent.iter()
        .copied()
        .filter(|id| survived.contains(id))
        .collect()
}

/// `findings` with, under each a verify kept open, that verify's file, line
/// and `why` as it wrote them. One of `survived` that no verify quoted gets a
/// line saying a verify kept it open; any other is left as it is.
pub(super) fn with_quotes(
    findings: Vec<Finding>,
    quotes: &[(FindingId, JobId, Quote)],
    survived: &[FindingId],
) -> Vec<Finding> {
    findings
        .into_iter()
        .map(|mut finding| {
            if let Some((_, job, quote)) = quotes.iter().find(|(id, ..)| *id == finding.id) {
                finding.body = format!(
                    "{}\n  - Verify job {} kept it open, quoting this line of `{}`:\n{}\n  - The verify's reason (`why`), which an answer that it is already fixed quotes:\n{}",
                    finding.body,
                    job.0,
                    quote.file,
                    describe::quoted(&quote.line, "    "),
                    describe::quoted(&quote.why, "    "),
                );
            } else if survived.contains(&finding.id) {
                finding.body = format!("{}\n  - A verify kept it open.", finding.body);
            }
            finding
        })
        .collect()
}

/// Of a fix's `claims` (finding, claim word, line), those that answer a
/// verify's quote as not fixed or already fixed without quoting its `why`
/// (D-292-1), each with the `why` it left unquoted. A claim is such an
/// answer when its word is not `fixed`, or its line says `already`.
pub(super) fn unquoted_answers(
    claims: &[(FindingId, String, String)],
    quotes: &[(FindingId, JobId, Quote)],
) -> Vec<(FindingId, String, String)> {
    claims
        .iter()
        .filter_map(|(id, word, line)| {
            let (_, _, quote) = quotes.iter().find(|(of, ..)| of == id)?;
            let answers = word != "fixed" || line.to_lowercase().contains("already");
            (answers && !quotes_why(line, &quote.why))
                .then(|| (*id, line.clone(), quote.why.clone()))
        })
        .collect()
}

/// Whether `line` quotes `why` (D-292-1): it holds a run of at least
/// [`QUOTE_RUN`] characters of it word for word, or all of it when it is
/// shorter. Both are compared with case ignored and each run of whitespace
/// folded to one space, and a Markdown quote mark opening a line of `line`
/// is dropped, so a wrapped or `>`-quoted line still quotes.
pub(super) fn quotes_why(line: &str, why: &str) -> bool {
    let why: Vec<char> = folded(why).chars().collect();
    if why.is_empty() {
        return true;
    }
    let unquoted: String = line
        .lines()
        .map(|part| part.trim_start().trim_start_matches('>'))
        .collect::<Vec<_>>()
        .join("\n");
    let line = folded(&unquoted);
    if why.len() <= QUOTE_RUN {
        return line.contains(&why.iter().collect::<String>());
    }
    why.windows(QUOTE_RUN)
        .any(|run| line.contains(&run.iter().collect::<String>()))
}

/// `text` lower-cased, each run of whitespace one space, trimmed.
fn folded(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::store::{Cause, FindingState};
    use crate::types::ReviewId;

    const WHY: &str = "The real-time smoke test's child (`sleep 30`) races the watchdog, \
                       and the test fails if it is descheduled for 32 s.";

    fn finding(id: i64, body: &str) -> Finding {
        Finding {
            id: FindingId(id),
            review: ReviewId(1),
            body: body.to_string(),
            state: FindingState::Open,
            cause: Cause::Implementation,
            blocks_main: false,
            unasked: false,
            follow_up: None,
        }
    }

    fn quote(why: &str) -> Quote {
        Quote {
            file: "tests/smoke.rs".to_string(),
            line: "Command::new(\"sleep\").arg(\"30\")".to_string(),
            why: why.to_string(),
        }
    }

    #[test]
    fn the_latest_verify_that_kept_a_finding_open_gives_its_quote() {
        let first = json!({"quotes": {"7": {"file": "a.rs", "line": "old", "why": "old why"}}});
        let second = json!({"quotes": {"7": {"file": "b.rs", "line": "new", "why": "new why"}}});
        // The third verify closed 7: its form quotes nothing for it.
        let third = json!({"quotes": {}});
        let verifies = vec![
            (JobId(1), vec![FindingId(7)], Some(first)),
            (JobId(2), vec![FindingId(7)], Some(second)),
            (JobId(3), vec![], Some(third)),
        ];
        let quotes = latest_quotes(&verifies, &[FindingId(7), FindingId(8)]);
        assert_eq!(quotes.len(), 1);
        let (id, job, quote) = &quotes[0];
        assert_eq!((*id, *job), (FindingId(7), JobId(2)));
        assert_eq!(
            (quote.file.as_str(), quote.why.as_str()),
            ("b.rs", "new why")
        );
    }

    #[test]
    fn a_quote_with_no_why_is_not_carried() {
        let form = json!({"quotes": {"7": {"file": "a.rs", "line": "x", "why": " "}}});
        let verifies = vec![(JobId(1), vec![FindingId(7)], Some(form))];
        assert!(latest_quotes(&verifies, &[FindingId(7)]).is_empty());
    }

    #[test]
    fn a_finding_a_verify_kept_open_carries_its_file_line_and_why_verbatim() {
        let quotes = vec![(FindingId(1039), JobId(2545), quote(WHY))];
        let findings = with_quotes(vec![finding(1039, "The smoke test races.")], &quotes, &[]);
        let body = &findings[0].body;
        assert!(body.starts_with("The smoke test races.\n"), "{body}");
        assert!(body.contains("Verify job 2545"), "{body}");
        assert!(body.contains("`tests/smoke.rs`"), "{body}");
        assert!(
            body.contains("Command::new(\"sleep\").arg(\"30\")"),
            "{body}"
        );
        assert!(body.contains(WHY), "{body}");
    }

    #[test]
    fn a_finding_no_verify_has_seen_shows_only_its_own_text() {
        let quotes = vec![(FindingId(1039), JobId(2545), quote(WHY))];
        let findings = with_quotes(vec![finding(8, "Only its text.")], &quotes, &[]);
        assert_eq!(findings[0].body, "Only its text.");
    }

    #[test]
    fn a_forty_character_run_of_the_why_quotes_it() {
        let run = &WHY[4..44];
        assert_eq!(run.chars().count(), QUOTE_RUN);
        let line = format!("Already fixed: \"{run}\" no longer holds, the test waits on a pipe.");
        assert!(quotes_why(&line, WHY));
        // One character short of a run is not a quote.
        let short = format!("Already fixed: \"{}\"", &WHY[4..43]);
        assert!(!quotes_why(&short, WHY));
    }

    #[test]
    fn a_paraphrase_of_the_why_does_not_quote_it() {
        let line = "Already fixed: round 3 closes the race between the child and the watchdog.";
        assert!(!quotes_why(line, WHY));
    }

    #[test]
    fn a_short_why_quoted_whole_quotes_it() {
        let why = "`review_sent` is set before `ready()`.";
        assert!(why.chars().count() < QUOTE_RUN);
        assert!(quotes_why(
            "Already fixed: `REVIEW_SENT` is set before `ready()`. No longer: it moved.",
            why
        ));
        assert!(!quotes_why(
            "Already fixed: `review_sent` is set before the send.",
            why
        ));
    }

    #[test]
    fn a_quote_split_across_a_line_wrap_quotes_it() {
        let line = "Already fixed. The verify said:\n> the test fails if it is\n> descheduled for 32 s.\nIt now waits on a pipe.";
        assert!(quotes_why(line, WHY));
        let wrapped = "the real-time smoke test's child\n   (`sleep 30`) races the watchdog: gone.";
        assert!(quotes_why(wrapped, WHY));
    }

    #[test]
    fn an_already_fixed_answer_without_the_why_is_a_smell() {
        let quotes = vec![(FindingId(1039), JobId(2545), quote(WHY))];
        let claims = vec![(
            FindingId(1039),
            "not_a_defect".to_string(),
            "round 3 already closes the finding".to_string(),
        )];
        let smells = unquoted_answers(&claims, &quotes);
        assert_eq!(
            smells,
            [(
                FindingId(1039),
                "round 3 already closes the finding".to_string(),
                WHY.to_string()
            )]
        );
        // A `fixed` claim that says `already` is such an answer too.
        let claims = vec![(
            FindingId(1039),
            "fixed".to_string(),
            "already fixed at HEAD".to_string(),
        )];
        assert_eq!(unquoted_answers(&claims, &quotes).len(), 1);
    }

    #[test]
    fn a_fix_a_quoting_answer_or_an_unquoted_finding_is_no_smell() {
        let quotes = vec![(FindingId(1039), JobId(2545), quote(WHY))];
        let claims = vec![
            // A fix with a test answers by changing the code.
            (
                FindingId(1039),
                "fixed".to_string(),
                "tests/smoke.rs:12 smoke_waits".to_string(),
            ),
            // No verify quoted 8: nothing to answer.
            (
                FindingId(8),
                "not_a_defect".to_string(),
                "already fixed".to_string(),
            ),
        ];
        assert!(unquoted_answers(&claims, &quotes).is_empty());
        let quoting = vec![(
            FindingId(1039),
            "not_a_defect".to_string(),
            "Already fixed: \"races the watchdog, and the test fails if it is descheduled\" no longer holds: the child is gone".to_string(),
        )];
        assert!(unquoted_answers(&quoting, &quotes).is_empty());
    }
}
