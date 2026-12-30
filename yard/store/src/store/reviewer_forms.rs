//! The findings a review or a verify gives in its `yard job end` form
//! (`docs/design/pipeline.md`, sections 2 and 3), in place of the
//! `yard-review` and `yard-verify` blocks: checked when the job ends, so a
//! fault is corrected in the same session, and read back by the conductor.
//!
//! A review's form: `{"findings": [{"text": "...", "cause": "...",
//! "severity": "..."}, ...]}`, with outcome `approved` when the list is
//! empty and `findings` when not. `severity` is `blocks` or `note`; a
//! finding with none blocks (review-rounds.md, section 1j).
//!
//! A verify's form names each finding it was sent as closed or open:
//! `{"findings": {"7": "open", "8": "closed"}}`, and optionally `new`
//! (findings on lines the fix diff changed, each a text or `{"text",
//! "blocks_main"}`), `surveyor` (of the open ones,
//! those held for surveyor), `preexisting` (closed ones the change did not
//! introduce, filed as tickets of their own), `causes` (a cause changed, by
//! finding), `elsewhere` (defects in code the fix did not touch) and
//! `quotes` (for each finding kept open, `{"file", "line", "why"}`) and
//! `titles` (the title of each ticket filed, by finding id or
//! `elsewhere:<index>`), and `failed` (for each finding given the cause
//! `environment`, `{"command", "error"}`: the command that failed and its
//! last error line, without which that cause is refused, t-819). Its
//! outcome is `approved` when nothing is open and nothing new, and
//! `findings` otherwise.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use super::{Cause, Severity};
use crate::values::ids::FindingId;
use crate::values::runner::{JobOutput, Quote};

/// One finding of a review.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewItem {
    text: String,
    cause: Cause,
    /// The change does not fix its repo's red main: set only on a review of
    /// a `fixes_main` ticket while main is red (order.md, Amendment
    /// 2026-12-12).
    #[serde(default)]
    blocks_main: bool,
    /// Absent reads as `blocks` (review-rounds.md, section 1j).
    #[serde(default)]
    severity: Severity,
}

/// A verify's word on one finding it was sent.
#[derive(Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Word {
    Open,
    Closed,
}

/// One new finding of a verify: its text, or `{"text", "blocks_main"}`
/// when it says a red main's fix leaves main red, as a review's finding
/// may (t-683).
#[derive(Deserialize)]
#[serde(untagged)]
enum NewItem {
    Text(String),
    Marked(NewMarked),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewMarked {
    text: String,
    #[serde(default)]
    blocks_main: bool,
}

impl NewItem {
    fn split(self) -> (String, bool) {
        match self {
            NewItem::Text(text) => (text, false),
            NewItem::Marked(NewMarked { text, blocks_main }) => (text, blocks_main),
        }
    }
}

#[derive(Deserialize)]
struct VerifyForm {
    findings: BTreeMap<String, Word>,
    #[serde(default)]
    new: Vec<NewItem>,
    #[serde(default)]
    surveyor: Vec<i64>,
    #[serde(default)]
    preexisting: Vec<i64>,
    #[serde(default)]
    causes: BTreeMap<String, Cause>,
    #[serde(default)]
    elsewhere: Vec<String>,
    #[serde(default)]
    quotes: BTreeMap<String, Quote>,
    #[serde(default)]
    titles: BTreeMap<String, String>,
    #[serde(default)]
    failed: BTreeMap<String, Failed>,
}

/// The evidence for a verify's cause `environment`: the command that failed
/// and its last error line, as a fix job's `environment` stop gives in
/// `details` (t-819).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Failed {
    command: String,
    error: String,
}

/// The fault of a field that does not decode.
fn shape(field: &str, error: serde_json::Error) -> Vec<String> {
    vec![format!("`{field}`: {error}")]
}

/// Each value of `form` named in `fields`, decoded alone, so a fault names
/// its field.
fn decode_fields(form: &Value, fields: &[&str]) -> Vec<String> {
    let probe = |field: &str, value: &Value| -> Result<(), serde_json::Error> {
        match field {
            "findings" => serde_json::from_value::<BTreeMap<String, Word>>(value.clone()).map(drop),
            "new" => serde_json::from_value::<Vec<NewItem>>(value.clone())
                .map(drop)
                .map_err(|error| {
                    serde::de::Error::custom(format!(
                        "must be a list of texts or {{\"text\", \"blocks_main\"}}: {error}"
                    ))
                }),
            "elsewhere" => serde_json::from_value::<Vec<String>>(value.clone()).map(drop),
            "surveyor" | "preexisting" => {
                serde_json::from_value::<Vec<i64>>(value.clone()).map(drop)
            }
            "causes" => serde_json::from_value::<BTreeMap<String, Cause>>(value.clone()).map(drop),
            "quotes" => serde_json::from_value::<BTreeMap<String, Quote>>(value.clone()).map(drop),
            "titles" => serde_json::from_value::<BTreeMap<String, String>>(value.clone()).map(drop),
            "failed" => serde_json::from_value::<BTreeMap<String, Failed>>(value.clone())
                .map(drop)
                .map_err(|error| {
                    serde::de::Error::custom(format!(
                        "must map each finding id to {{\"command\", \"error\"}}: {error}"
                    ))
                }),
            _ => Ok(()),
        }
    };
    fields
        .iter()
        .filter_map(|field| {
            let value = form.get(*field)?;
            probe(field, value)
                .err()
                .map(|error| format!("`{field}`: {error}"))
        })
        .collect()
}

/// The findings of a review's form, or one line per fault.
#[cfg(any(test, feature = "test-support"))]
pub fn review_findings(form: &Value) -> Result<Vec<(String, Cause)>, Vec<String>> {
    review_items(form).map(|items| {
        items
            .into_iter()
            .map(|item| (item.text, item.cause))
            .collect()
    })
}

/// A review's form as the conductor records it: its blocking findings, the
/// places among them of those marked `blocks_main`, and its notes; or one
/// line per fault.
pub fn review_output(form: &Value) -> Result<JobOutput, Vec<String>> {
    let (blocking, notes): (Vec<ReviewItem>, Vec<ReviewItem>) = review_items(form)?
        .into_iter()
        .partition(|item| item.severity == Severity::Blocks);
    let blocks_main = blocking
        .iter()
        .enumerate()
        .filter(|(_, item)| item.blocks_main)
        .map(|(n, _)| n)
        .collect();
    let pair = |item: ReviewItem| (item.text, item.cause);
    Ok(JobOutput::Review {
        findings: blocking.into_iter().map(pair).collect(),
        blocks_main,
        notes: notes.into_iter().map(pair).collect(),
    })
}

fn review_items(form: &Value) -> Result<Vec<ReviewItem>, Vec<String>> {
    let findings = form.get("findings").cloned().unwrap_or(Value::Null);
    let items: Vec<ReviewItem> = serde_json::from_value(findings).map_err(|error| {
        shape(
            "findings",
            serde::de::Error::custom(format!(
                "must be a list of {{\"text\", \"cause\", \"severity\"}}: {error}"
            )),
        )
    })?;
    let mut faults = Vec::new();
    for (n, item) in items.iter().enumerate() {
        if item.text.trim().is_empty() {
            faults.push(format!("`findings[{n}].text`: empty"));
        }
        if !Cause::REVIEW.contains(&item.cause) {
            faults.push(format!(
                "`findings[{n}].cause`: a review gives implementation, spec_gap or test_gap, \
                 not {}",
                item.cause
            ));
        }
    }
    match faults.is_empty() {
        true => Ok(items),
        false => Err(faults),
    }
}

/// A finding id as a form names it, as a key or a number.
fn id_of(key: &str) -> Option<FindingId> {
    key.trim().parse().ok().map(FindingId)
}

/// The verdict of a verify's form on the findings it was `sent`, as the
/// conductor records it, or one line per fault: a finding sent and not
/// named, one named that was not sent, a finding held for surveyor that is
/// not open, a pre-existing one that is not closed or is given a cause too.
/// `reading` is left for the host that ran the job.
pub fn verify_verdict(form: &Value, sent: &[FindingId]) -> Result<JobOutput, Vec<String>> {
    let faults = decode_fields(
        form,
        &[
            "findings",
            "new",
            "surveyor",
            "preexisting",
            "causes",
            "elsewhere",
            "quotes",
            "titles",
            "failed",
        ],
    );
    if !faults.is_empty() {
        return Err(faults);
    }
    let parsed: VerifyForm = serde_json::from_value(form.clone()).map_err(|error| {
        shape(
            "findings",
            serde::de::Error::custom(format!(
                "must name each finding sent as \"open\" or \"closed\": {error}"
            )),
        )
    })?;
    let mut faults = Vec::new();
    let mut words: BTreeMap<FindingId, Word> = BTreeMap::new();
    for (key, word) in &parsed.findings {
        match id_of(key) {
            Some(id) if sent.contains(&id) => {
                if words.insert(id, *word).is_some() {
                    faults.push(format!("`findings`: finding {id} is named twice"));
                }
            }
            // A verify sent nothing judges a fix a placement sent no
            // finding: it names no id (t-1237).
            Some(id) if sent.is_empty() => faults.push(format!(
                "`findings`: finding {id} was not sent to this verify: none was, so give \
                 `findings` as {{}} and end `approved`, or give what falls short in `new` \
                 and end `findings`"
            )),
            Some(id) => faults.push(format!(
                "`findings`: finding {id} was not sent to this verify"
            )),
            None => faults.push(format!("`findings`: {key:?} is not a finding id")),
        }
    }
    for id in sent {
        if !words.contains_key(id) {
            faults.push(format!(
                "`findings`: finding {id} was sent and is not named open or closed"
            ));
        }
    }
    let open: Vec<FindingId> = sent
        .iter()
        .copied()
        .filter(|id| words.get(id) == Some(&Word::Open))
        .collect();
    let ids = |field: &str, list: &[i64], faults: &mut Vec<String>| -> Vec<FindingId> {
        let mut seen = Vec::new();
        for id in list.iter().copied().map(FindingId) {
            if !sent.contains(&id) {
                faults.push(format!(
                    "`{field}`: finding {id} was not sent to this verify"
                ));
            } else if seen.contains(&id) {
                faults.push(format!("`{field}`: finding {id} is named twice"));
            } else {
                seen.push(id);
            }
        }
        seen
    };
    let surveyor = ids("surveyor", &parsed.surveyor, &mut faults);
    let preexisting = ids("preexisting", &parsed.preexisting, &mut faults);
    for id in &surveyor {
        if !open.contains(id) {
            faults.push(format!(
                "`surveyor`: finding {id} is not open: a finding held for surveyor stays open"
            ));
        }
    }
    for id in &preexisting {
        if open.contains(id) {
            faults.push(format!(
                "`preexisting`: finding {id} is open: a pre-existing finding closes here"
            ));
        }
    }
    let mut causes = Vec::new();
    for (key, cause) in &parsed.causes {
        match id_of(key) {
            Some(id) if !sent.contains(&id) => {
                faults.push(format!(
                    "`causes`: finding {id} was not sent to this verify"
                ));
            }
            Some(id) if preexisting.contains(&id) => faults.push(format!(
                "`causes`: finding {id} is pre-existing, whose cause is `older`"
            )),
            Some(_) if !Cause::VERIFY.contains(cause) => faults.push(format!(
                "`causes`: a verify gives implementation, spec_gap, test_gap or environment, \
                 not {cause}"
            )),
            Some(id) => causes.push((id, *cause)),
            None => faults.push(format!("`causes`: {key:?} is not a finding id")),
        }
    }
    // A cause `environment` says the host or a tool failed: it names the
    // command and its last error line, or it is refused (t-819).
    let mut failed = Vec::new();
    for (key, given) in &parsed.failed {
        let Some(id) = id_of(key) else {
            faults.push(format!("`failed`: {key:?} is not a finding id"));
            continue;
        };
        if !causes.contains(&(id, Cause::Environment)) {
            faults.push(format!(
                "`failed`: finding {id} is not given the cause `environment` in `causes`"
            ));
        } else if given.command.trim().is_empty() || given.error.trim().is_empty() {
            faults.push(format!(
                "`failed`: finding {id} needs both the command and its last error line"
            ));
        } else {
            // One line each: the park's notice and `seen` read the evidence
            // a line at a time, so a command that spans lines is joined at
            // its line breaks. Spaces inside a line stay: they may sit in a
            // quoted argument.
            let one_line = |text: &str| {
                let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
                lines.collect::<Vec<_>>().join(" ")
            };
            failed.push((
                id,
                format!("`{}`: {}", one_line(&given.command), one_line(&given.error)),
            ));
        }
    }
    for (id, _) in causes
        .iter()
        .filter(|(_, cause)| *cause == Cause::Environment)
    {
        if !parsed.failed.keys().any(|key| id_of(key) == Some(*id)) {
            faults.push(format!(
                "`causes`: finding {id} is given `environment` with no failed command: give \
                 `failed`: {{\"{id}\": {{\"command\": <the command that failed>, \"error\": \
                 <its last error line>}}}}, or the cause the evidence shows"
            ));
        }
    }
    let mut quotes = Vec::new();
    for (key, quote) in parsed.quotes {
        match id_of(&key) {
            Some(id) if sent.contains(&id) => quotes.push((id, quote)),
            Some(id) => faults.push(format!(
                "`quotes`: finding {id} was not sent to this verify"
            )),
            None => faults.push(format!("`quotes`: {key:?} is not a finding id")),
        }
    }
    let mut new = Vec::with_capacity(parsed.new.len());
    let mut blocks_main = Vec::new();
    for (n, item) in parsed.new.into_iter().enumerate() {
        let (text, blocks) = item.split();
        if blocks {
            blocks_main.push(n);
        }
        new.push(text);
    }
    match faults.is_empty() {
        true => Ok(JobOutput::Verify {
            open,
            new,
            blocks_main,
            surveyor,
            preexisting,
            causes,
            elsewhere: parsed.elsewhere,
            reading: None,
            quotes,
            titles: parsed.titles,
            failed,
        }),
        false => Err(faults),
    }
}

/// What is wrong with a reviewer's `form` for `outcome` beyond its fields'
/// presence: the findings themselves, and an outcome that does not match
/// them. `sent` is what a verify was sent.
pub fn faults(node: &str, outcome: &str, form: &Value, sent: &[FindingId]) -> Vec<String> {
    let (any, faults) = match node {
        // Notes leave nothing open: only a blocking finding asks for
        // `findings` (review-rounds.md, section 1j).
        "review" => match review_output(form) {
            Ok(JobOutput::Review { findings, .. }) => (!findings.is_empty(), Vec::new()),
            Ok(_) => (false, Vec::new()),
            Err(faults) => return faults,
        },
        "verify" => match verify_verdict(form, sent) {
            Ok(JobOutput::Verify { open, new, .. }) => {
                (!open.is_empty() || !new.is_empty(), Vec::new())
            }
            Ok(_) => (false, Vec::new()),
            Err(faults) => return faults,
        },
        _ => return Vec::new(),
    };
    let mut faults = faults;
    match (outcome, any) {
        ("approved", true) => faults.push(
            "outcome `approved`: the form leaves findings open; end with `findings`".to_string(),
        ),
        ("findings", false) => faults.push(
            "outcome `findings`: the form leaves no finding open; end with `approved`".to_string(),
        ),
        _ => {}
    }
    faults
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sent() -> Vec<FindingId> {
        vec![FindingId(7), FindingId(8)]
    }

    #[test]
    fn a_review_gives_each_finding_with_its_cause() {
        let form = json!({"findings": [{"text": "a.rs:1: wrong", "cause": "test_gap"}]});
        assert_eq!(
            review_findings(&form).unwrap(),
            vec![("a.rs:1: wrong".to_string(), Cause::TestGap)]
        );
        assert!(faults("review", "findings", &form, &[]).is_empty());
        assert_eq!(
            faults("review", "approved", &form, &[]),
            vec!["outcome `approved`: the form leaves findings open; end with `findings`"]
        );
        let none = json!({"findings": []});
        assert!(faults("review", "approved", &none, &[]).is_empty());
        assert_eq!(
            faults("review", "findings", &none, &[]),
            vec!["outcome `findings`: the form leaves no finding open; end with `approved`"]
        );
    }

    /// A finding may say the change does not fix red main: its place is
    /// kept, and a finding without the field blocks nothing.
    #[test]
    fn a_review_form_marks_the_findings_that_block_main() {
        let form = json!({"findings": [
            {"text": "a.rs:1: unrelated", "cause": "implementation"},
            {"text": "a.rs:2: main's test still fails", "cause": "implementation", "blocks_main": true},
        ]});
        assert!(faults("review", "findings", &form, &[]).is_empty());
        match review_output(&form).unwrap() {
            JobOutput::Review {
                findings,
                blocks_main,
                notes,
            } => {
                assert_eq!(findings.len(), 2);
                assert_eq!(blocks_main, vec![1]);
                assert!(notes.is_empty());
            }
            other => panic!("{other:?}"),
        }
    }

    /// t-554: a finding's severity splits it: a `note` goes apart from the
    /// blocking findings, one with no severity blocks, and `blocks_main`
    /// places count among the blocking ones. A review whose findings are all
    /// notes leaves nothing open, so it ends `approved`.
    #[test]
    fn a_review_form_keeps_its_notes_apart_from_its_blocking_findings() {
        let form = json!({"findings": [
            {"text": "a.rs:1: the name says less than it does", "cause": "implementation", "severity": "note"},
            {"text": "a.rs:2: drops the fourth item", "cause": "implementation", "severity": "blocks"},
            {"text": "a.rs:3: no test for the claim", "cause": "test_gap"},
            {"text": "a.rs:4: main's test still fails", "cause": "implementation", "blocks_main": true},
        ]});
        assert!(faults("review", "findings", &form, &[]).is_empty());
        match review_output(&form).unwrap() {
            JobOutput::Review {
                findings,
                blocks_main,
                notes,
            } => {
                let texts: Vec<&str> = findings.iter().map(|(text, _)| text.as_str()).collect();
                assert_eq!(
                    texts,
                    [
                        "a.rs:2: drops the fourth item",
                        "a.rs:3: no test for the claim",
                        "a.rs:4: main's test still fails"
                    ]
                );
                assert_eq!(blocks_main, vec![2]);
                assert_eq!(
                    notes,
                    vec![(
                        "a.rs:1: the name says less than it does".to_string(),
                        Cause::Implementation
                    )]
                );
            }
            other => panic!("{other:?}"),
        }
        let notes_only = json!({"findings": [
            {"text": "a.rs:1: a better way", "cause": "implementation", "severity": "note"},
        ]});
        assert!(faults("review", "approved", &notes_only, &[]).is_empty());
        assert_eq!(
            faults("review", "findings", &notes_only, &[]),
            vec!["outcome `findings`: the form leaves no finding open; end with `approved`"]
        );
        let unknown = json!({"findings": [
            {"text": "a.rs:1", "cause": "implementation", "severity": "minor"},
        ]});
        assert!(review_findings(&unknown).is_err());
    }

    /// Every review brief defines the two severities as the ticket does, and
    /// its example form, with a blocking finding and a note, parses into one
    /// finding and one note (review-rounds.md, section 1j).
    #[test]
    fn the_review_briefs_define_the_two_severities() {
        let blocks = "- `blocks`: the change breaks something it claims or touches, loses data, \
            opens a security hole, or has a claim for which no test, at any layer, would fail if the claim were false.";
        let note = "- `note`: anything else (naming, structure, style, a better way).";
        for brief in ["review", "review-behaviour", "review-merge"] {
            let path =
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("briefs/{brief}.md"));
            let text = std::fs::read_to_string(path).unwrap();
            assert!(text.contains(blocks), "{brief}");
            assert!(text.contains(note), "{brief}");
            assert!(
                text.contains("A finding with no severity counts as blocking."),
                "{brief}"
            );
            let example = text
                .split("```json\n")
                .nth(1)
                .and_then(|rest| rest.split("\n```").next())
                .unwrap();
            let form: Value = serde_json::from_str(example).unwrap();
            assert!(
                faults("review", "findings", &form, &[]).is_empty(),
                "{brief}"
            );
            match review_output(&form).unwrap() {
                JobOutput::Review {
                    findings, notes, ..
                } => assert_eq!((findings.len(), notes.len()), (1, 1), "{brief}"),
                other => panic!("{other:?}"),
            }
        }
    }

    /// What the `yard-review` block refused, the form refuses, naming its
    /// field: a bare string, a missing cause, a cause a review may not give,
    /// a field that is not one.
    #[test]
    fn a_review_form_that_does_not_stand_is_refused_by_field() {
        for form in [
            json!({"findings": "none"}),
            json!({"findings": ["a.rs:1: wrong"]}),
            json!({"findings": [{"text": "a.rs:1: wrong"}]}),
            json!({"findings": [{"text": "a.rs:1", "cause": "nonsense"}]}),
            json!({"findings": [{"text": "a.rs:1", "cause": "implementation", "x": 1}]}),
        ] {
            let faults = review_findings(&form).unwrap_err();
            assert!(faults[0].starts_with("`findings`"), "{form}: {faults:?}");
        }
        for (cause, field) in [
            ("older", "findings[0].cause"),
            ("environment", "findings[0].cause"),
        ] {
            let form = json!({"findings": [{"text": "a.rs:1", "cause": cause}]});
            let faults = review_findings(&form).unwrap_err();
            assert!(faults[0].starts_with(&format!("`{field}`")), "{faults:?}");
        }
    }

    /// t-683: a verify's new finding takes `blocks_main` as a review's
    /// does, so a red-main fix's verify can say the new defect leaves main red.
    #[test]
    fn a_verify_form_marks_a_new_finding_that_blocks_main() {
        let form = json!({
            "findings": {"7": "closed", "8": "closed"},
            "new": [{"text": "a.rs:3: main's test still fails", "blocks_main": true}]
        });
        let verdict = verify_verdict(&form, &sent());
        assert!(verdict.is_ok(), "{verdict:?}");
        match verdict.unwrap() {
            JobOutput::Verify {
                new, blocks_main, ..
            } => {
                assert_eq!(new, vec!["a.rs:3: main's test still fails"]);
                assert_eq!(blocks_main, vec![0]);
            }
            other => panic!("{other:?}"),
        }
        // A plain text and a marked one mix; a field that is not one is
        // refused, naming `new`.
        let mixed = json!({
            "findings": {"7": "closed", "8": "closed"},
            "new": ["a.rs:1: leaks", {"text": "a.rs:2: unrelated"}, {"text": "a.rs:3", "blocks_main": true}]
        });
        match verify_verdict(&mixed, &sent()).unwrap() {
            JobOutput::Verify {
                new, blocks_main, ..
            } => {
                assert_eq!(new.len(), 3);
                assert_eq!(blocks_main, vec![2]);
            }
            other => panic!("{other:?}"),
        }
        let stray = json!({
            "findings": {"7": "closed", "8": "closed"},
            "new": [{"text": "a.rs:3", "cause": "implementation"}]
        });
        let faults = verify_verdict(&stray, &sent()).unwrap_err();
        assert!(faults[0].starts_with("`new`"), "{faults:?}");
    }

    #[test]
    fn a_verify_names_each_finding_sent_open_or_closed() {
        let form = json!({
            "findings": {"7": "open", "8": "closed"},
            "new": ["a.rs:3: leaks"],
            "surveyor": [7],
            "causes": {"7": "spec_gap"},
            "quotes": {"7": {"file": "src/a.rs", "line": "x()", "why": "untested"}},
            "elsewhere": ["b.rs:9: old bug"],
            "titles": {"elsewhere:0": "An old bug in b stops"}
        });
        let JobOutput::Verify {
            open,
            new,
            blocks_main,
            surveyor,
            causes,
            quotes,
            elsewhere,
            preexisting,
            reading,
            titles,
            failed,
        } = verify_verdict(&form, &sent()).unwrap()
        else {
            panic!("not a verify");
        };
        assert_eq!(open, vec![FindingId(7)]);
        assert_eq!(new, vec!["a.rs:3: leaks"]);
        assert!(blocks_main.is_empty());
        assert_eq!(surveyor, vec![FindingId(7)]);
        assert_eq!(causes, vec![(FindingId(7), Cause::SpecGap)]);
        assert_eq!(quotes[0].0, FindingId(7));
        assert_eq!(elsewhere, vec!["b.rs:9: old bug"]);
        assert_eq!(titles["elsewhere:0"], "An old bug in b stops");
        assert!(preexisting.is_empty());
        assert_eq!(reading, None);
        assert!(failed.is_empty());
        assert!(faults("verify", "findings", &form, &sent()).is_empty());
        let closed = json!({"findings": {"7": "closed", "8": "closed"}});
        assert!(faults("verify", "approved", &closed, &sent()).is_empty());
        assert!(!faults("verify", "findings", &closed, &sent()).is_empty());
    }

    /// The checks the `yard-verify` block had, on the form: a finding not
    /// sent, one sent and not named, a surveyor hold on a closed finding, a
    /// pre-existing one kept open or given a cause, a cause a verify may not
    /// give.
    #[test]
    fn a_verify_form_that_does_not_stand_is_refused_by_field() {
        let cases = [
            (
                json!({"findings": {"7": "open", "8": "open", "999": "open"}}),
                "`findings`: finding 999",
            ),
            (
                json!({"findings": {"7": "open"}}),
                "`findings`: finding 8 was sent",
            ),
            (
                json!({"findings": {"7": "maybe", "8": "open"}}),
                "`findings`",
            ),
            (
                json!({"findings": {"7": "closed", "8": "open"}, "surveyor": [7]}),
                "`surveyor`: finding 7 is not open",
            ),
            (
                json!({"findings": {"7": "open", "8": "open"}, "preexisting": [7]}),
                "`preexisting`: finding 7 is open",
            ),
            (
                json!({"findings": {"7": "closed", "8": "open"}, "preexisting": [7],
                       "causes": {"7": "test_gap"}}),
                "`causes`: finding 7 is pre-existing",
            ),
            (
                json!({"findings": {"7": "open", "8": "open"}, "causes": {"7": "regression"}}),
                "`causes`: a verify gives",
            ),
            (
                json!({"findings": {"7": "open", "8": "open"}, "quotes": {"9": {"file": "a", "line": "b"}}}),
                "`quotes`: finding 9",
            ),
            (
                json!({"findings": {"7": "open", "8": "open"}, "new": "x"}),
                "`new`",
            ),
            (
                json!({"findings": {"7": "open", "8": "open"}, "titles": ["x"]}),
                "`titles`",
            ),
            (
                json!({"findings": {"7": "closed", "8": "closed"}, "preexisting": [9]}),
                "`preexisting`: finding 9 was not sent",
            ),
            (
                json!({"findings": {"7": "open", "8": "open"}, "causes": {"9": "test_gap"}}),
                "`causes`: finding 9 was not sent",
            ),
            (
                json!({"findings": {"7": "open", "8": "open"}, "causes": {"7": "older"}}),
                "`causes`: a verify gives",
            ),
            (
                json!({"findings": {"7": "open", "8": "open"}, "causes": {"7": "mixed"}}),
                "`causes`",
            ),
            (
                json!({"findings": {"7": "open", "8": "open"}, "quotes": {"7": {"file": "a"}}}),
                "`quotes`",
            ),
        ];
        for (form, fault) in cases {
            let faults = verify_verdict(&form, &sent()).unwrap_err();
            assert!(
                faults.iter().any(|line| line.starts_with(fault)),
                "{form}: {faults:?}"
            );
        }
    }

    /// t-819: a verify that gives a finding the cause `environment` with
    /// no failed command and last error line is refused, as a fix job's
    /// `environment` stop is refused without `details`.
    #[test]
    fn a_verify_environment_cause_without_a_command_is_refused() {
        let form = json!({
            "findings": {"7": "open", "8": "closed"},
            "causes": {"7": "environment"}
        });
        let faults = verify_verdict(&form, &sent());
        assert!(faults.is_err(), "accepted: {faults:?}");
        let faults = faults.err().unwrap();
        assert!(
            faults
                .iter()
                .any(|f| f.starts_with("`causes`: finding 7") && f.contains("no failed command")),
            "{faults:?}"
        );
    }

    /// t-819: with the failed command and its last error line, the cause
    /// `environment` stands, and the verdict carries them.
    #[test]
    fn a_verify_environment_cause_with_a_command_is_kept() {
        let form = json!({
            "findings": {"7": "open", "8": "closed"},
            "causes": {"7": "environment"},
            "failed": {"7": {"command": "cargo test store", "error": "No space left on device"}}
        });
        let JobOutput::Verify { causes, failed, .. } = verify_verdict(&form, &sent()).unwrap()
        else {
            panic!("not a verify");
        };
        assert_eq!(causes, vec![(FindingId(7), Cause::Environment)]);
        assert_eq!(
            failed,
            vec![(
                FindingId(7),
                "`cargo test store`: No space left on device".to_string()
            )]
        );
    }

    /// t-819: a failed command that spans lines is kept whole, on one line,
    /// so the park's notice names all of it.
    #[test]
    fn a_verify_failed_command_over_several_lines_is_joined_on_one() {
        let form = json!({"findings": {"7": "open", "8": "open"},
            "causes": {"7": "environment"},
            "failed": {"7": {"command": "cargo build &&\n  cargo test", "error": "no space\nleft on device"}}});
        let JobOutput::Verify { failed, .. } = verify_verdict(&form, &sent()).unwrap() else {
            panic!("not a verify");
        };
        assert_eq!(
            failed,
            vec![(
                FindingId(7),
                "`cargo build && cargo test`: no space left on device".to_string()
            )]
        );
    }

    /// t-819: spaces inside a line stay, since they may sit in a quoted
    /// argument: the notice names the command that failed, not another.
    #[test]
    fn a_verify_failed_command_keeps_the_spaces_inside_a_quoted_argument() {
        let form = json!({"findings": {"7": "open", "8": "open"},
            "causes": {"7": "environment"},
            "failed": {"7": {"command": "grep 'a  b' file", "error": "no match for 'a  b'"}}});
        let JobOutput::Verify { failed, .. } = verify_verdict(&form, &sent()).unwrap() else {
            panic!("not a verify");
        };
        assert_eq!(
            failed,
            vec![(
                FindingId(7),
                "`grep 'a  b' file`: no match for 'a  b'".to_string()
            )]
        );
    }

    /// t-819: `failed` names only a finding given `environment`, with both
    /// parts filled.
    #[test]
    fn a_verify_failed_entry_needs_an_environment_cause_and_both_parts() {
        let cases = [
            (
                json!({"findings": {"7": "open", "8": "open"},
                       "failed": {"7": {"command": "cargo test", "error": "killed"}}}),
                "`failed`: finding 7 is not given the cause `environment`",
            ),
            (
                json!({"findings": {"7": "open", "8": "open"},
                       "causes": {"7": "environment"},
                       "failed": {"7": {"command": "cargo test", "error": " "}}}),
                "`failed`: finding 7 needs both",
            ),
            (
                json!({"findings": {"7": "open", "8": "open"},
                       "causes": {"7": "environment"},
                       "failed": {"7": "cargo test"}}),
                "`failed`: must map",
            ),
        ];
        for (form, fault) in cases {
            let faults = verify_verdict(&form, &sent()).err().unwrap();
            assert!(
                faults.iter().any(|f| f.starts_with(fault)),
                "{fault}: {faults:?}"
            );
        }
    }

    /// t-1237: a verify of a fix placed with no open finding is sent none.
    /// It records approved with no id, or not approved through `new`, and an
    /// id it names is refused with what to give instead.
    #[test]
    fn a_verify_sent_no_finding_records_approved_or_not_against_the_placement() {
        let approved = json!({"findings": {}});
        assert!(faults("verify", "approved", &approved, &[]).is_empty());
        let short = json!({"findings": {}, "new": ["src/a.rs:3: 20 runs show 2 failures"]});
        assert!(faults("verify", "findings", &short, &[]).is_empty());
        assert_eq!(
            faults("verify", "approved", &short, &[]),
            vec!["outcome `approved`: the form leaves findings open; end with `findings`"]
        );
        let named = json!({"findings": {"9497": "closed"}});
        let found = faults("verify", "approved", &named, &[]);
        assert!(
            found
                .iter()
                .any(|f| f.contains("none was, so give `findings` as {}")),
            "{found:?}"
        );
    }
}
