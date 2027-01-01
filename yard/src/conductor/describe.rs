//! The PR body (descriptions.md, section 4): the link line, the ticket's
//! problem and outcome, what the lane changed and how to check it, the
//! ticket's Done when, the decisions, the fix jobs' evidence, the repaired
//! merges of main and a role's note. Pure text: the conductor reads the
//! ticket, the jobs' reports, the decisions and the evidence, and the GitHub
//! port redacts what is sent.

use crate::store::WHY_NO_TEST;
use crate::templates::{Part, PrTemplate};
use crate::types::{FindingId, JobId};

/// The most lines a `CHANGED:` or `CHECK:` block shows.
pub(crate) const BLOCK_LINES: usize = 5;

/// What a PR body is made of.
#[derive(Debug, Default)]
pub(crate) struct Parts<'a> {
    /// `Closes #N`; `Refs #N` for a capture ticket, which closes its
    /// parent's issue never; or nothing for a ticket with no issue.
    pub(crate) link: Option<String>,
    pub(crate) ticket_body: &'a str,
    /// The `CHANGED:` and `CHECK:` blocks, each from the latest job that gave one.
    pub(crate) changed: Option<Vec<String>>,
    pub(crate) check: Option<Vec<String>>,
    /// Each block as it was edited on the pull request, shown as it is in
    /// place of the handoff's.
    pub(crate) changed_edit: Option<String>,
    pub(crate) check_edit: Option<String>,
    /// The newest author handoff's `left_out` and `weakened`: `None` when
    /// it left nothing out or weakened no test (`none`).
    pub(crate) left_out: Option<Vec<String>>,
    pub(crate) weakened: Option<Vec<String>>,
    /// Why a bug's build made no failing test, from its handoff's
    /// `Why no test:` line.
    pub(crate) why_no_test: Option<String>,
    /// For a bug whose cause was found by reading the code alone: that it
    /// was never reproduced, where the cause is and the test that failed.
    pub(crate) unreproduced: Option<String>,
    /// Each role decision as its list line.
    pub(crate) decisions: Vec<String>,
    /// Each finding's latest `EVIDENCE` block: the finding, the fix job
    /// that gave it and its text.
    pub(crate) evidence: Vec<(FindingId, JobId, String)>,
    /// The latest free evidence a fix gave, keyed by no finding (t-1237):
    /// the fix job that gave it and its text.
    pub(crate) free_evidence: Option<(JobId, String)>,
    /// Each merge of main that conflicted and a fix job repaired: the main
    /// commit, the files, the repair commit and its review.
    pub(crate) repairs: Option<&'a str>,
    /// The tests the `yard/ci` verdict forgave as failing on main now.
    pub(crate) forgiven: Option<&'a str>,
    pub(crate) note: Option<&'a str>,
}

impl Parts<'_> {
    /// The `CHANGED:` block as shown: the edit, else the handoff's.
    fn changed_block(&self) -> String {
        edited(&self.changed_edit).unwrap_or_else(|| block(&self.changed))
    }

    fn check_block(&self) -> String {
        edited(&self.check_edit).unwrap_or_else(|| block(&self.check))
    }
}

/// An edit as the body shows it: an emptied section holds [`EMPTIED`], so
/// its heading stays for the next write to read.
fn edited(edit: &Option<String>) -> Option<String> {
    edit.as_ref().map(|text| match text.is_empty() {
        true => EMPTIED.to_string(),
        false => text.clone(),
    })
}

/// What stands, unseen, in a section emptied on the pull request.
const EMPTIED: &str = "<!-- emptied on the pull request -->";

/// A handoff's block as the body shows it; "" with none.
pub(crate) fn block(lines: &Option<Vec<String>>) -> String {
    lines.as_deref().map(list).unwrap_or_default()
}

/// The body, `template` filled with the parts (descriptions.md, sections 4
/// and 7). Everything but the link line has its closing keywords made
/// plain text, so only the link line closes an issue.
pub(crate) fn render(template: &PrTemplate, parts: &Parts<'_>) -> String {
    let headed =
        has_heading(parts.ticket_body, "Problem") || has_heading(parts.ticket_body, "After this");
    let headed_part = |name: &str| Part {
        text: section(parts.ticket_body, name)
            .unwrap_or_default()
            .to_string(),
        headless: false,
    };
    let evidence = || {
        if parts.evidence.is_empty() && parts.free_evidence.is_none() {
            return String::new();
        }
        let entries: Vec<String> = parts
            .evidence
            .iter()
            .map(|(finding, job, text)| {
                format!(
                    "- F-{finding}, from fix job {job}:\n\n{}",
                    quoted(text, "  ")
                )
            })
            .chain(parts.free_evidence.iter().map(|(job, text)| {
                format!(
                    "- For the fix, from fix job {job}:\n\n{}",
                    quoted(text, "  ")
                )
            }))
            .collect();
        format!(
            "What a fix job measured or found for a finding that asked for it, \
             the latest for each. It is the job's claim; a verify checks it.\n\n{}",
            entries.join("\n\n")
        )
    };
    let text = |text: String| Part {
        text,
        headless: false,
    };
    // A repo's own `pr.md` with no place for the reason keeps it under
    // what was left out.
    let placed = template.holds("why_no_test");
    let left_out = || {
        let mut lines = parts.left_out.clone().unwrap_or_default();
        if !placed && let Some(why) = &parts.why_no_test {
            lines.push(format!("{WHY_NO_TEST} {why}"));
        }
        // The claim is never dropped for a template with no place for it.
        if !template.holds("unreproduced")
            && let Some(claim) = &parts.unreproduced
        {
            lines.push(claim.clone());
        }
        block(&Some(lines))
    };
    template.fill(
        |name| match name {
            "link" => text(parts.link.clone().unwrap_or_default()),
            // A ticket with neither heading: its text before `## Done
            // when` stands in, under no heading.
            "problem" if !headed => Part {
                text: before_done_when(parts.ticket_body).trim().to_string(),
                headless: true,
            },
            "after" if !headed => Part::default(),
            "problem" => headed_part("Problem"),
            "after" => headed_part("After this"),
            "changed" => text(parts.changed_block()),
            "check" => text(parts.check_block()),
            "left_out" => text(left_out()),
            "why_no_test" => text(parts.why_no_test.clone().unwrap_or_default()),
            "unreproduced" => text(parts.unreproduced.clone().unwrap_or_default()),
            "weakened" => text(block(&parts.weakened)),
            "done_when" => headed_part("Done when"),
            "decisions" => text(parts.decisions.join("\n")),
            "evidence" => text(evidence()),
            "repairs" => text(parts.repairs.unwrap_or_default().to_string()),
            "forgiven" => text(parts.forgiven.unwrap_or_default().to_string()),
            "note" => text(
                parts
                    .note
                    .map(|note| format!("---\n\n{note}"))
                    .unwrap_or_default(),
            ),
            _ => Part::default(),
        },
        unlink_closing,
    )
}

/// The squash commit's message (descriptions.md, section 4a): `template`
/// filled with the link line and the `CHANGED:` and `CHECK:` blocks only,
/// so it shows them where and under what text the PR body does, and
/// nothing else of the body: text the template holds for another part is
/// cut with that part. Closing keywords in the blocks are made plain
/// as in the body, so only the link line closes an issue, and no branch
/// commit's message reaches main's log.
pub(crate) fn squash_message(template: &PrTemplate, parts: &Parts<'_>) -> String {
    // An emptied section has nothing for main's log.
    let text = |text: String| Part {
        text: match text == EMPTIED {
            true => String::new(),
            false => text,
        },
        headless: false,
    };
    template.keeping(&["link", "changed", "check"]).fill(
        |name| match name {
            "link" => text(parts.link.clone().unwrap_or_default()),
            "changed" => text(parts.changed_block()),
            "check" => text(parts.check_block()),
            _ => Part::default(),
        },
        unlink_closing,
    )
}

/// `text` as a Markdown quote, each line after `indent`.
pub(super) fn quoted(text: &str, indent: &str) -> String {
    text.lines()
        .map(|line| format!("{indent}> {line}").trim_end().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The block as a list, cut at [`BLOCK_LINES`] with a line saying how many
/// were left out.
fn list(lines: &[String]) -> String {
    let mut shown: Vec<String> = lines
        .iter()
        .take(BLOCK_LINES)
        .map(|line| {
            let line = line.trim_start();
            match line.starts_with("- ") || line.starts_with("* ") {
                true => line.to_string(),
                false => format!("- {line}"),
            }
        })
        .collect();
    let left = lines.len().saturating_sub(BLOCK_LINES);
    if left > 0 {
        let s = if left == 1 { "" } else { "s" };
        shown.push(format!("- ({left} more line{s} left out)"));
    }
    shown.join("\n")
}

/// The text under the `## <name>` heading, up to the next `## ` heading,
/// trimmed. `None` when there is no such heading or nothing under it.
fn section<'a>(body: &'a str, name: &str) -> Option<&'a str> {
    let mut start = None;
    let mut offset = 0;
    for line in body.split_inclusive('\n') {
        let heading = line.trim_end().strip_prefix("## ").map(str::trim);
        match (start, heading) {
            (None, Some(heading)) if heading.eq_ignore_ascii_case(name) => {
                start = Some(offset + line.len());
            }
            (Some(from), Some(_)) => return nonempty(&body[from..offset]),
            _ => {}
        }
        offset += line.len();
    }
    start.and_then(|from| nonempty(&body[from..]))
}

/// Whether the body has a `## <name>` heading, with text under it or not.
pub(super) fn has_heading(body: &str, name: &str) -> bool {
    body.lines().any(|line| {
        (line.trim_end().strip_prefix("## "))
            .is_some_and(|heading| heading.trim().eq_ignore_ascii_case(name))
    })
}

fn nonempty(text: &str) -> Option<&str> {
    Some(text.trim()).filter(|text| !text.is_empty())
}

/// The body before its `## Done when` heading; all of it when it has none.
pub(super) fn before_done_when(body: &str) -> &str {
    let mut offset = 0;
    for line in body.split_inclusive('\n') {
        let heading = line.trim_end().strip_prefix("## ").map(str::trim);
        if heading.is_some_and(|heading| heading.eq_ignore_ascii_case("Done when")) {
            return &body[..offset];
        }
        offset += line.len();
    }
    body
}

const CLOSING: [&str; 9] = [
    "close", "closes", "closed", "fix", "fixes", "fixed", "resolve", "resolves", "resolved",
];

/// `text` with every issue reference after a closing keyword ("fixes #12",
/// "Closes: owner/repo#3", "resolves https://github.com/o/r/issues/4") put
/// in a code span, which GitHub neither links nor closes.
pub(crate) fn unlink_closing(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut prev: Option<char> = None;
    while let Some(c) = rest.chars().next() {
        let starts_word = !prev.is_some_and(|p| p.is_alphanumeric() || p == '_');
        if !(c.is_ascii_alphabetic() && starts_word) {
            out.push(c);
            rest = &rest[c.len_utf8()..];
            prev = Some(c);
            continue;
        }
        let end = rest
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(rest.len());
        let word = &rest[..end];
        out.push_str(word);
        rest = &rest[end..];
        prev = word.chars().last();
        if !CLOSING.iter().any(|key| key.eq_ignore_ascii_case(word)) {
            continue;
        }
        let colon = usize::from(rest.starts_with(':'));
        let after = rest[colon..].trim_start_matches([' ', '\t']);
        let gap = rest.len() - after.len();
        if let Some(length) = reference_length(after) {
            out.push_str(&rest[..gap]);
            out.push_str(&format!("`{}`", &after[..length]));
            rest = &after[length..];
            prev = Some('`');
        }
    }
    out
}

/// The length of the issue reference at the start of `text`: `#12`,
/// `owner/repo#12` or a GitHub issue or pull request URL. Whatever follows
/// the number, such as `.` or `…`, is not part of it, and GitHub reads the
/// reference before it.
fn reference_length(text: &str) -> Option<usize> {
    let digits = |s: &str| s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    if text.starts_with("http") {
        let end = text
            .find(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ')'))
            .unwrap_or(text.len());
        let url = &text[..end];
        let (at, marker) = ["/issues/", "/pull/"]
            .iter()
            .filter_map(|marker| url.rfind(marker).map(|at| (at, marker.len())))
            .max()?;
        let number = digits(&url[at + marker..]);
        return (url.contains("github") && number > 0).then_some(at + marker + number);
    }
    let repo_end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/')))
        .unwrap_or(text.len());
    let repo = &text[..repo_end];
    let after = text[repo_end..].strip_prefix('#')?;
    let named = repo.is_empty() || repo.split('/').filter(|part| !part.is_empty()).count() == 2;
    let number = digits(after);
    (named && number > 0).then_some(repo_end + 1 + number)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICKET: &str = "## Problem\n\nIt breaks.\n\n## After this\n\nIt works.\n\n\
                          ## Done when\n\n- [ ] a test\n\n## Not in scope\n\nThe rest.\n";

    #[test]
    fn a_closing_phrase_split_across_a_placeholder_is_made_plain() {
        let template = PrTemplate::parse("{link}\n\nFixes {problem}\n\n{changed} #9\n").unwrap();
        let body = template.fill(
            |name| Part {
                text: match name {
                    "link" => "Closes #1",
                    "problem" => "#99",
                    "changed" => "fixes",
                    _ => "",
                }
                .to_string(),
                headless: false,
            },
            unlink_closing,
        );
        assert_eq!(body, "Closes #1\n\nFixes `#99`\n\nfixes `#9`");
    }

    #[test]
    fn a_closing_phrase_across_an_empty_inline_link_is_made_plain() {
        let template = PrTemplate::parse("Fixes {link}{problem}\n").unwrap();
        let body = template.fill(
            |name| Part {
                text: if name == "problem" { "#99" } else { "" }.to_string(),
                headless: false,
            },
            unlink_closing,
        );
        assert_eq!(body, "Fixes `#99`");
    }

    #[test]
    fn the_parts_come_in_section_4s_order() {
        let parts = Parts {
            link: Some("Closes #4".to_string()),
            ticket_body: TICKET,
            changed: Some(vec!["The widget holds three.".to_string()]),
            check: Some(vec!["`cargo test widget`: 3 pass".to_string()]),
            changed_edit: None,
            check_edit: None,
            left_out: Some(vec!["The four-item case.".to_string()]),
            weakened: Some(vec!["`widget_full` asserts less.".to_string()]),
            why_no_test: Some("No test can reach the clock.".to_string()),
            unreproduced: Some("This bug was never reproduced.".to_string()),
            decisions: vec!["- D-1-1 (surveyor): keep it".to_string()],
            evidence: vec![(
                FindingId(454),
                JobId(812),
                "200 of 200 runs passed".to_string(),
            )],
            free_evidence: None,
            repairs: Some("- main m1, conflicted in src/a.rs, repaired as c1: reviewed."),
            forgiven: None,
            note: Some("A note."),
        };
        // The shipped `pr.md` holds no `{decisions}` and no `{note}`; a
        // repo's own may put them back, where section 4 places them.
        let every = format!(
            "{}\n\n## Decisions\n\n{{decisions}}\n\n## Evidence\n\n{{evidence}}\n\n\
             ## Merge repairs\n\n{{repairs}}\n\n{{note}}\n",
            crate::templates::SHIPPED_PR
                .split("\n\n## Evidence")
                .next()
                .unwrap()
        );
        let body = render(&PrTemplate::parse(&every).unwrap(), &parts);
        let order = [
            "Closes #4",
            "## Problem\n\nIt breaks.",
            "## After this\n\nIt works.",
            "## What changed\n\n- The widget holds three.",
            "## How to check\n\n- `cargo test widget`: 3 pass",
            "## Left out\n\n- The four-item case.",
            "## Why no test\n\nNo test can reach the clock.",
            "## Never reproduced\n\nThis bug was never reproduced.",
            "## Weakened tests\n\n- `widget_full` asserts less.",
            "## Done when\n\n- [ ] a test",
            "## Decisions\n\n- D-1-1 (surveyor): keep it",
            "## Evidence\n\n",
            "- F-454, from fix job 812:\n\n  > 200 of 200 runs passed",
            "## Merge repairs\n\n- main m1, conflicted in src/a.rs, repaired as c1: reviewed.",
            "---\n\nA note.",
        ];
        let at: Vec<usize> = order.iter().map(|part| body.find(part).unwrap()).collect();
        assert!(at.windows(2).all(|pair| pair[0] < pair[1]), "{body}");
        assert!(body.starts_with("Closes #4\n"), "{body}");
        assert!(!body.contains("Not in scope"), "{body}");
    }

    #[test]
    fn a_template_with_no_place_for_why_no_test_keeps_it_under_left_out() {
        let parts = Parts {
            why_no_test: Some("No test can reach the clock.".to_string()),
            unreproduced: Some("This bug was never reproduced.".to_string()),
            ..Parts::default()
        };
        let template = PrTemplate::parse("{link}\n\n## Left out\n\n{left_out}\n").unwrap();
        assert_eq!(
            render(&template, &parts),
            "## Left out\n\n- Why no test: No test can reach the clock.\n\
             - This bug was never reproduced."
        );
        assert_eq!(
            render(&PrTemplate::default(), &parts),
            "## Why no test\n\nNo test can reach the clock.\n\n\
             ## Never reproduced\n\nThis bug was never reproduced."
        );
    }

    fn full_parts() -> Parts<'static> {
        Parts {
            link: Some("Closes #4".to_string()),
            ticket_body: TICKET,
            changed: Some(vec![
                "The widget holds three.".to_string(),
                "It fixes #9.".to_string(),
            ]),
            check: Some(vec!["`cargo test widget`: 3 pass".to_string()]),
            changed_edit: None,
            check_edit: None,
            left_out: Some(vec!["The four-item case.".to_string()]),
            weakened: Some(vec!["`widget_full` asserts less.".to_string()]),
            why_no_test: None,
            unreproduced: None,
            decisions: vec!["- D-1-1 (surveyor): keep it".to_string()],
            evidence: vec![(
                FindingId(454),
                JobId(812),
                "200 of 200 runs passed".to_string(),
            )],
            free_evidence: None,
            repairs: Some("- main m1, conflicted in src/a.rs, repaired as c1: reviewed."),
            forgiven: None,
            note: Some("A note."),
        }
    }

    /// The body the code wrote before `pr.md` (descriptions.md, section 7),
    /// for [`full_parts`], byte for byte, less its decisions and its note
    /// (amendment 2): the shipped file reproduces it.
    #[test]
    fn the_shipped_pr_md_gives_todays_body() {
        let today = "Closes #4\n\n## Problem\n\nIt breaks.\n\n## After this\n\nIt works.\n\n\
                     ## What changed\n\n- The widget holds three.\n- It fixes `#9`.\n\n\
                     ## How to check\n\n- `cargo test widget`: 3 pass\n\n\
                     ## Left out\n\n- The four-item case.\n\n\
                     ## Weakened tests\n\n- `widget_full` asserts less.\n\n\
                     ## Done when\n\n- [ ] a test\n\n\
                     ## Evidence\n\nWhat a fix job measured or found for a finding that asked \
                     for it, the latest for each. It is the job's claim; a verify checks it.\n\n\
                     - F-454, from fix job 812:\n\n  > 200 of 200 runs passed\n\n\
                     ## Merge repairs\n\n\
                     - main m1, conflicted in src/a.rs, repaired as c1: reviewed.";
        let shipped = PrTemplate::parse(crate::templates::SHIPPED_PR).unwrap();
        assert_eq!(render(&shipped, &full_parts()), today);
        let headless = Parts {
            ticket_body: "It breaks when full.\n\n## Done when\n\n- [ ] a test\n",
            ..Parts::default()
        };
        assert_eq!(
            render(&shipped, &headless),
            "It breaks when full.\n\n## Done when\n\n- [ ] a test"
        );
    }

    /// t-1237: a fix sent no finding gives its evidence as one text, and
    /// the body lists it under `## Evidence`.
    #[test]
    fn free_evidence_from_a_fix_reaches_the_evidence_section() {
        let parts = Parts {
            ticket_body: TICKET,
            free_evidence: Some((JobId(25415), "20 runs: 20 passed".to_string())),
            ..Parts::default()
        };
        let body = render(&PrTemplate::default(), &parts);
        assert!(
            body.contains("## Evidence\n\n")
                && body.contains("- For the fix, from fix job 25415:\n\n  > 20 runs: 20 passed"),
            "{body}"
        );
    }

    #[test]
    fn the_squash_message_shows_the_blocks_as_the_template_shows_them() {
        let shipped = PrTemplate::default();
        assert_eq!(
            squash_message(&shipped, &full_parts()),
            "Closes #4\n\n## What changed\n\n- The widget holds three.\n- It fixes `#9`.\n\n\
             ## How to check\n\n- `cargo test widget`: 3 pass"
        );
        // A template that leaves the check block out has none in the commit.
        let no_check = PrTemplate::parse("{link}\n\n## Changes\n\n{changed}\n").unwrap();
        assert_eq!(
            squash_message(&no_check, &full_parts()),
            "Closes #4\n\n## Changes\n\n- The widget holds three.\n- It fixes `#9`."
        );
        assert!(!render(&no_check, &full_parts()).contains("cargo test"));
        // A template with only the link has only the link, and one with
        // text around a block keeps that text, as the body does.
        let only_link = PrTemplate::parse("{link}\n").unwrap();
        assert_eq!(squash_message(&only_link, &full_parts()), "Closes #4");
        let around = PrTemplate::parse("{link}\n\nChecked by: {check} done\n").unwrap();
        assert_eq!(
            squash_message(&around, &full_parts()),
            "Closes #4\n\nChecked by: - `cargo test widget`: 3 pass done"
        );
    }

    #[test]
    fn text_a_template_holds_for_an_excluded_part_stays_out_of_the_squash_message() {
        let template = PrTemplate::parse(
            "{link}\n\n## Problem\nInternal problem details\n{problem}\n\n\
             ## Notes\nMore internal text\n\n## What changed\n{changed}\n",
        )
        .unwrap();
        assert_eq!(
            squash_message(&template, &full_parts()),
            "Closes #4\n\n## What changed\n- The widget holds three.\n- It fixes `#9`."
        );
        // The PR body keeps all of it.
        let body = render(&template, &full_parts());
        assert!(body.contains("Internal problem details"), "{body}");
    }

    #[test]
    fn a_template_that_reorders_and_renames_gives_that_body() {
        let template = PrTemplate::parse(
            "## Done when\n\n{done_when}\n\n## Why\n\n{problem}\n\n{link}\n\n\
             ## Changes\n\n{changed}\n\n## Left out\n\n{left_out}\n",
        )
        .unwrap();
        let parts = Parts {
            left_out: None,
            ..full_parts()
        };
        assert_eq!(
            render(&template, &parts),
            "## Done when\n\n- [ ] a test\n\n## Why\n\nIt breaks.\n\nCloses #4\n\n\
             ## Changes\n\n- The widget holds three.\n- It fixes `#9`."
        );
    }

    #[test]
    fn with_neither_heading_the_text_before_done_when_stands_in() {
        let body = "It breaks when full.\n\n## Done when\n\n- [ ] a test\n";
        let rendered = render(
            &PrTemplate::default(),
            &Parts {
                ticket_body: body,
                ..Parts::default()
            },
        );
        assert!(
            rendered.starts_with("It breaks when full.\n\n## Done when"),
            "{rendered}"
        );
        assert!(!rendered.contains("## Problem"), "{rendered}");
    }

    #[test]
    fn an_empty_heading_still_counts_as_a_heading() {
        let body = "Preamble.\n\n## Problem\n\n## Done when\n\n- [ ] x\n";
        let rendered = render(
            &PrTemplate::default(),
            &Parts {
                ticket_body: body,
                ..Parts::default()
            },
        );
        assert!(!rendered.contains("Preamble"), "{rendered}");
        assert!(rendered.starts_with("## Done when"), "{rendered}");
    }

    #[test]
    fn with_one_heading_only_that_part_shows() {
        let body = "Preamble.\n\n## After this\n\nIt works.\n\n## Done when\n\n- [ ] x\n";
        let rendered = render(
            &PrTemplate::default(),
            &Parts {
                ticket_body: body,
                ..Parts::default()
            },
        );
        assert!(
            rendered.starts_with("## After this\n\nIt works."),
            "{rendered}"
        );
        assert!(!rendered.contains("Preamble"), "{rendered}");
    }

    #[test]
    fn a_long_block_is_cut_at_five_lines_with_a_count() {
        let lines: Vec<String> = (1..=8).map(|n| format!("change {n}")).collect();
        let shown = list(&lines);
        assert_eq!(shown.lines().count(), 6, "{shown}");
        assert!(
            shown.contains("- change 5") && !shown.contains("change 6"),
            "{shown}"
        );
        assert!(shown.ends_with("- (3 more lines left out)"), "{shown}");
    }

    #[test]
    fn issue_references_after_closing_keywords_become_code() {
        let text = "This fixes #12, Closes: acme/app#3 and resolves \
                    https://github.com/acme/app/issues/9. See #5; prefix #6.";
        assert_eq!(
            unlink_closing(text),
            "This fixes `#12`, Closes: `acme/app#3` and resolves \
             `https://github.com/acme/app/issues/9`. See #5; prefix #6."
        );
        assert_eq!(
            unlink_closing("This fixes #12! Fixes #13? (closes #14!) resolved: #15..."),
            "This fixes `#12`! Fixes `#13`? (closes `#14`!) resolved: `#15`..."
        );
        assert_eq!(unlink_closing("fixed the bug"), "fixed the bug");
        assert_eq!(unlink_closing("añfixes #1"), "añfixes #1");
    }
}
