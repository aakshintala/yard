//! The fix job's evidence: for a finding that asks for a measurement or an
//! explanation and not a change, its final text holds a block
//!
//! ```text
//! EVIDENCE F-<id>:
//! what it ran or read, and what that showed
//! ```
//!
//! of at most [`MAX_LINES`] lines, ending at the first blank line, code
//! fence or labelled line (`F-3:`, `CHANGED:`, `STATUS:`). The
//! conductor records each block on its finding (`finding.evidence`) and
//! notes on `fix.done` each block it kept other than as given
//! (review-rounds.md, section 3).

use serde::{Deserialize, Serialize};

use crate::types::FindingId;

/// The most lines a block keeps.
pub const MAX_LINES: usize = 20;

/// The last line of a block that was cut.
const CUT: &str = "(cut)";

/// What became of a block yard did not keep as given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Case {
    /// The finding had more than one block: the last is kept.
    Repeated,
    /// The finding was not one the job was sent: the block is ignored.
    NotSent,
    /// The block ran past [`MAX_LINES`]: it is cut to that many lines, the
    /// last of them `(cut)`.
    Cut,
    /// The block had no text: it is no evidence.
    Empty,
}

impl Case {
    /// The note as the verify is shown it.
    pub fn says(self) -> &'static str {
        match self {
            Case::Repeated => "the fix gave more than one EVIDENCE block; the last is shown",
            Case::NotSent => {
                "the fix gave an EVIDENCE block for it though it was not sent it; it was ignored"
            }
            Case::Cut => "the fix's EVIDENCE block ran past 20 lines and was cut",
            Case::Empty => "the fix's EVIDENCE block was empty, so it is no evidence",
        }
    }
}

/// A note on one finding's block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub finding: FindingId,
    pub case: Case,
}

/// The evidence a report gives for the findings in `sent`, one text per
/// finding in the order first seen, and the notes on what was not kept as
/// given.
pub fn evidence(report: &str, sent: &[FindingId]) -> (Vec<(FindingId, String)>, Vec<Note>) {
    let lines: Vec<&str> = report.lines().collect();
    let mut kept: Vec<(FindingId, Vec<String>)> = Vec::new();
    let mut notes = Vec::new();
    let mut note = |finding, case| {
        let note = Note { finding, case };
        if !notes.contains(&note) {
            notes.push(note);
        }
    };
    for (at, line) in lines.iter().enumerate() {
        let Some((finding, first)) = header(line) else {
            continue;
        };
        let text: Vec<String> = std::iter::once(first)
            .filter(|first| !first.is_empty())
            .chain(
                lines[at + 1..]
                    .iter()
                    .map(|line| line.trim_end())
                    .take_while(|line| !ends(line)),
            )
            .map(str::to_string)
            .collect();
        if !sent.contains(&finding) {
            note(finding, Case::NotSent);
            continue;
        }
        // Each block is judged as it is read: a later block for the same
        // finding replaces it, and the note on it stays.
        let mut text = text;
        if text.is_empty() {
            note(finding, Case::Empty);
        } else if text.len() > MAX_LINES {
            note(finding, Case::Cut);
            // The marker is one of the `MAX_LINES`.
            text.truncate(MAX_LINES - 1);
            text.push(CUT.to_string());
        }
        match kept.iter_mut().find(|(of, _)| *of == finding) {
            Some(entry) => {
                note(finding, Case::Repeated);
                entry.1 = text;
            }
            None => kept.push((finding, text)),
        }
    }
    let found = kept
        .into_iter()
        .filter(|(_, text)| !text.is_empty())
        .map(|(finding, text)| (finding, text.join("\n")))
        .collect();
    (found, notes)
}

/// Whether a line ends a block: a blank line, a code fence, the next
/// `EVIDENCE` header, or the next labelled line (`F-3:`, `CHANGED:`,
/// `STATUS:`).
fn ends(line: &str) -> bool {
    line.trim().is_empty()
        || line.trim_start().starts_with("```")
        || header(line).is_some()
        || super::describe::starts_block(line)
}

/// The finding a line opens a block for, and the text after its colon,
/// when it is `EVIDENCE F-<id>:` or `EVIDENCE <id>:`.
fn header(line: &str) -> Option<(FindingId, &str)> {
    let rest = line.trim().strip_prefix("EVIDENCE ")?;
    let (id, text) = rest.split_once(':')?;
    let id = id.trim();
    let id = id.strip_prefix("F-").unwrap_or(id);
    Some((FindingId(id.parse().ok()?), text.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SENT: [FindingId; 2] = [FindingId(3), FindingId(5)];

    #[test]
    fn a_block_runs_to_the_first_blank_line() {
        let report = "F-3: NOT FIXED measured, see below\n\
                      EVIDENCE F-3:\n200 of 200 runs passed\n`cargo test x` x200\n\n\
                      STATUS: DONE\n";
        let (found, notes) = evidence(report, &SENT);
        assert_eq!(
            found,
            vec![(
                FindingId(3),
                "200 of 200 runs passed\n`cargo test x` x200".to_string()
            )]
        );
        assert!(notes.is_empty());
    }

    #[test]
    fn text_on_the_header_line_and_a_bare_id_count() {
        let report = "EVIDENCE 5: the cause is a race\nin the lease renewal\nEVIDENCE F-3: one line\n\
                      ```\nSTATUS: DONE\n";
        let (found, _) = evidence(report, &SENT);
        assert_eq!(
            found,
            vec![
                (
                    FindingId(5),
                    "the cause is a race\nin the lease renewal".to_string()
                ),
                (FindingId(3), "one line".to_string()),
            ]
        );
    }

    #[test]
    fn the_last_block_is_kept_and_noted() {
        let report = "EVIDENCE F-3:\nfirst\n\nEVIDENCE F-3:\nsecond\n";
        let (found, notes) = evidence(report, &SENT);
        assert_eq!(found, vec![(FindingId(3), "second".to_string())]);
        assert_eq!(
            notes,
            vec![Note {
                finding: FindingId(3),
                case: Case::Repeated
            }]
        );
    }

    #[test]
    fn a_block_for_a_finding_not_sent_is_ignored_and_noted() {
        let report = "EVIDENCE F-9:\nsomething\n";
        let (found, notes) = evidence(report, &SENT);
        assert!(found.is_empty());
        assert_eq!(
            notes,
            vec![Note {
                finding: FindingId(9),
                case: Case::NotSent
            }]
        );
    }

    #[test]
    fn a_long_block_is_cut_at_twenty_lines() {
        let body: Vec<String> = (1..=25).map(|n| format!("line {n}")).collect();
        let report = format!("EVIDENCE F-5:\n{}\n", body.join("\n"));
        let (found, notes) = evidence(&report, &SENT);
        let text = &found[0].1;
        assert_eq!(text.lines().count(), MAX_LINES);
        assert!(text.ends_with("line 19\n(cut)"), "{text}");
        assert_eq!(notes[0].case, Case::Cut);
    }

    #[test]
    fn a_block_noted_empty_or_cut_keeps_its_note_when_a_later_block_replaces_it() {
        let long: Vec<String> = (1..=25).map(|n| format!("line {n}")).collect();
        let report = format!(
            "EVIDENCE F-3:\n\nEVIDENCE F-5:\n{}\n\nEVIDENCE F-3:\nreal\n\nEVIDENCE F-5:\nreal\n",
            long.join("\n")
        );
        let (found, notes) = evidence(&report, &SENT);
        assert_eq!(
            found,
            vec![
                (FindingId(3), "real".to_string()),
                (FindingId(5), "real".to_string())
            ]
        );
        for (finding, case) in [
            (3, Case::Empty),
            (3, Case::Repeated),
            (5, Case::Cut),
            (5, Case::Repeated),
        ] {
            let note = Note {
                finding: FindingId(finding),
                case,
            };
            assert!(notes.contains(&note), "{note:?} missing from {notes:?}");
        }
    }

    #[test]
    fn an_empty_block_is_no_evidence() {
        let report = "EVIDENCE F-3:\n\nSTATUS: DONE\n";
        let (found, notes) = evidence(report, &SENT);
        assert!(found.is_empty());
        assert_eq!(notes[0].case, Case::Empty);
    }
}
