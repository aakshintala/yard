//! The PR body (descriptions.md, section 4): the link line, the ticket's
//! problem and outcome, what the lane changed and how to check it, the
//! ticket's Done when, the decisions, the fix jobs' evidence and a role's
//! note. Pure text: the conductor reads the ticket, the jobs' reports, the
//! decisions and the evidence, and the GitHub port redacts what is sent.

use crate::types::{FindingId, JobId};

/// The most lines a `CHANGED:` or `CHECK:` block shows.
pub const BLOCK_LINES: usize = 5;

/// What a PR body is made of.
#[derive(Debug, Default)]
pub struct Parts<'a> {
    /// `Closes #N`; `Refs #N` for a capture ticket, which closes its
    /// parent's issue never; or nothing for a ticket with no issue.
    pub link: Option<String>,
    pub ticket_body: &'a str,
    /// The `CHANGED:` and `CHECK:` blocks, each from the latest job that gave one.
    pub changed: Option<Vec<String>>,
    pub check: Option<Vec<String>>,
    /// The newest author handoff's `left_out` and `weakened`: `None` when
    /// it left nothing out or weakened no test (`none`).
    pub left_out: Option<Vec<String>>,
    pub weakened: Option<Vec<String>>,
    /// Each role decision as its list line.
    pub decisions: Vec<String>,
    /// Each finding's latest `EVIDENCE` block: the finding, the fix job
    /// that gave it and its text.
    pub evidence: Vec<(FindingId, JobId, String)>,
    pub note: Option<&'a str>,
}

/// The body, its parts in section 4's order. Everything but the link line
/// has its closing keywords made plain text, so only the link line closes
/// an issue.
pub fn render(parts: &Parts<'_>) -> String {
    let mut sections: Vec<String> = Vec::new();
    let problem = section(parts.ticket_body, "Problem");
    let after = section(parts.ticket_body, "After this");
    let headed =
        has_heading(parts.ticket_body, "Problem") || has_heading(parts.ticket_body, "After this");
    match (problem, after) {
        _ if !headed => {
            let before = before_done_when(parts.ticket_body).trim();
            if !before.is_empty() {
                sections.push(before.to_string());
            }
        }
        (problem, after) => {
            sections.extend(problem.map(|text| format!("## Problem\n\n{text}")));
            sections.extend(after.map(|text| format!("## After this\n\n{text}")));
        }
    }
    if let Some(lines) = &parts.changed {
        sections.push(format!("## What changed\n\n{}", list(lines)));
    }
    if let Some(lines) = &parts.check {
        sections.push(format!("## How to check\n\n{}", list(lines)));
    }
    if let Some(lines) = &parts.left_out {
        sections.push(format!("## Left out\n\n{}", list(lines)));
    }
    if let Some(lines) = &parts.weakened {
        sections.push(format!("## Weakened tests\n\n{}", list(lines)));
    }
    if let Some(done) = section(parts.ticket_body, "Done when") {
        sections.push(format!("## Done when\n\n{done}"));
    }
    if !parts.decisions.is_empty() {
        sections.push(format!("## Decisions\n\n{}", parts.decisions.join("\n")));
    }
    if !parts.evidence.is_empty() {
        let entries: Vec<String> = parts
            .evidence
            .iter()
            .map(|(finding, job, text)| {
                format!(
                    "- F-{finding}, from fix job {job}:\n\n{}",
                    quoted(text, "  ")
                )
            })
            .collect();
        sections.push(format!(
            "## Evidence\n\nWhat a fix job measured or found for a finding that asked for it, \
             the latest for each. It is the job's claim; a verify checks it.\n\n{}",
            entries.join("\n\n")
        ));
    }
    if let Some(note) = parts.note {
        sections.push(format!("---\n\n{note}"));
    }
    let body = unlink_closing(&sections.join("\n\n"));
    match &parts.link {
        Some(link) => format!("{link}\n\n{body}"),
        None => body,
    }
}

/// The lines of the last `<name>:` block in a job's report: the lines after
/// a line that is `<name>:` alone, up to a blank line or the next block's
/// line (`CHECK:`, `STATUS:`, `F-1:` and the like). `None` when the report
/// has no such block, or it holds no line.
pub fn block(report: &str, name: &str) -> Option<Vec<String>> {
    let lines: Vec<&str> = report.lines().collect();
    let marker = format!("{name}:");
    let start = lines.iter().rposition(|line| line.trim() == marker)?;
    let found: Vec<String> = lines[start + 1..]
        .iter()
        .map(|line| line.trim_end())
        .take_while(|line| !line.trim().is_empty() && !starts_block(line))
        .map(str::to_string)
        .collect();
    (!found.is_empty()).then_some(found)
}

/// A line such as `STATUS: DONE`, `CHECK:` or `F-3: FIXED`.
pub(super) fn starts_block(line: &str) -> bool {
    let Some((label, _)) = line.split_once(':') else {
        return false;
    };
    !label.is_empty()
        && label.starts_with(|c: char| c.is_ascii_uppercase())
        && label
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_' || c == '-')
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
fn has_heading(body: &str, name: &str) -> bool {
    body.lines().any(|line| {
        (line.trim_end().strip_prefix("## "))
            .is_some_and(|heading| heading.trim().eq_ignore_ascii_case(name))
    })
}

fn nonempty(text: &str) -> Option<&str> {
    Some(text.trim()).filter(|text| !text.is_empty())
}

/// The body before its `## Done when` heading; all of it when it has none.
fn before_done_when(body: &str) -> &str {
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
pub fn unlink_closing(text: &str) -> String {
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
    fn the_parts_come_in_section_4s_order() {
        let parts = Parts {
            link: Some("Closes #4".to_string()),
            ticket_body: TICKET,
            changed: Some(vec!["The widget holds three.".to_string()]),
            check: Some(vec!["`cargo test widget`: 3 pass".to_string()]),
            left_out: Some(vec!["The four-item case.".to_string()]),
            weakened: Some(vec!["`widget_full` asserts less.".to_string()]),
            decisions: vec!["- D-1-1 (surveyor): keep it".to_string()],
            evidence: vec![(
                FindingId(454),
                JobId(812),
                "200 of 200 runs passed".to_string(),
            )],
            note: Some("A note."),
        };
        let body = render(&parts);
        let order = [
            "Closes #4",
            "## Problem\n\nIt breaks.",
            "## After this\n\nIt works.",
            "## What changed\n\n- The widget holds three.",
            "## How to check\n\n- `cargo test widget`: 3 pass",
            "## Left out\n\n- The four-item case.",
            "## Weakened tests\n\n- `widget_full` asserts less.",
            "## Done when\n\n- [ ] a test",
            "## Decisions\n\n- D-1-1 (surveyor): keep it",
            "## Evidence\n\n",
            "- F-454, from fix job 812:\n\n  > 200 of 200 runs passed",
            "---\n\nA note.",
        ];
        let at: Vec<usize> = order.iter().map(|part| body.find(part).unwrap()).collect();
        assert!(at.windows(2).all(|pair| pair[0] < pair[1]), "{body}");
        assert!(body.starts_with("Closes #4\n"), "{body}");
        assert!(!body.contains("Not in scope"), "{body}");
    }

    #[test]
    fn with_neither_heading_the_text_before_done_when_stands_in() {
        let body = "It breaks when full.\n\n## Done when\n\n- [ ] a test\n";
        let rendered = render(&Parts {
            ticket_body: body,
            ..Parts::default()
        });
        assert!(
            rendered.starts_with("It breaks when full.\n\n## Done when"),
            "{rendered}"
        );
        assert!(!rendered.contains("## Problem"), "{rendered}");
    }

    #[test]
    fn an_empty_heading_still_counts_as_a_heading() {
        let body = "Preamble.\n\n## Problem\n\n## Done when\n\n- [ ] x\n";
        let rendered = render(&Parts {
            ticket_body: body,
            ..Parts::default()
        });
        assert!(!rendered.contains("Preamble"), "{rendered}");
        assert!(rendered.starts_with("## Done when"), "{rendered}");
    }

    #[test]
    fn with_one_heading_only_that_part_shows() {
        let body = "Preamble.\n\n## After this\n\nIt works.\n\n## Done when\n\n- [ ] x\n";
        let rendered = render(&Parts {
            ticket_body: body,
            ..Parts::default()
        });
        assert!(
            rendered.starts_with("## After this\n\nIt works."),
            "{rendered}"
        );
        assert!(!rendered.contains("Preamble"), "{rendered}");
    }

    #[test]
    fn a_block_ends_at_a_blank_line_or_the_next_block() {
        let report = "Done.\n\nCHANGED:\n- one\n- two\nCHECK:\n- `make`: ok\n\nSTATUS: DONE\n";
        assert_eq!(
            block(report, "CHANGED"),
            Some(vec!["- one".into(), "- two".into()])
        );
        assert_eq!(block(report, "CHECK"), Some(vec!["- `make`: ok".into()]));
        assert_eq!(block("STATUS: DONE", "CHANGED"), None);
        assert_eq!(block("CHANGED:\n\nSTATUS: DONE", "CHANGED"), None);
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
