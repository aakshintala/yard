//! The ticket and PR templates (descriptions.md, section 7): `ticket.md`,
//! the parts a ticket's body opens with, text for a writer; and `pr.md`,
//! the PR body's shape, one placeholder per part the conductor fills.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The files yard ships, `templates/` beside the briefs. A config that
/// names no `[jobs] templates`, and has no `templates/` beside it, gets
/// these.
pub(crate) const SHIPPED_TICKET: &str = include_str!("../templates/ticket.md");
pub const SHIPPED_PR: &str = include_str!("../templates/pr.md");

/// Every placeholder `pr.md` may hold, in section 4's order.
pub(crate) const PLACEHOLDERS: [&str; 15] = [
    "link",
    "problem",
    "after",
    "changed",
    "check",
    "left_out",
    "why_no_test",
    "unreproduced",
    "weakened",
    "done_when",
    "decisions",
    "evidence",
    "repairs",
    "forgiven",
    "note",
];

/// `{link}`'s index in [`PLACEHOLDERS`].
const LINK: usize = 0;

/// One piece of a `pr.md` line.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Piece {
    Text(String),
    /// An index into [`PLACEHOLDERS`].
    Part(usize),
}

/// A checked `pr.md`: every placeholder known, `{link}` among them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrTemplate {
    lines: Vec<Vec<Piece>>,
}

impl Default for PrTemplate {
    #[allow(clippy::expect_used)] // the file is compiled in and parsed by a test
    fn default() -> PrTemplate {
        PrTemplate::parse(SHIPPED_PR).expect("the shipped pr.md is a valid template")
    }
}

/// A part's text for [`PrTemplate::fill`]. `headless` text takes its
/// line's place and drops the heading above it, as an empty part does: a
/// ticket with neither part's heading gives its text before `## Done when`
/// with no heading (section 4).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Part {
    pub(crate) text: String,
    pub(crate) headless: bool,
}

impl PrTemplate {
    /// Read `text` as a `pr.md`. A placeholder is `{name}`, `name` of
    /// letters, digits and `_`; any other `{` is text. Refused: an
    /// unknown name, or no `{link}`, the only line that closes an issue.
    pub fn parse(text: &str) -> Result<PrTemplate, String> {
        let mut lines = Vec::new();
        for line in text.lines() {
            let mut pieces = Vec::new();
            let mut literal = String::new();
            let mut rest = line;
            while let Some(at) = rest.find('{') {
                literal.push_str(&rest[..at]);
                let after = &rest[at + 1..];
                let name_len = after
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .unwrap_or(after.len());
                let name = &after[..name_len];
                if name.is_empty() || !after[name_len..].starts_with('}') {
                    literal.push('{');
                    rest = after;
                    continue;
                }
                let Some(index) = PLACEHOLDERS.iter().position(|known| *known == name) else {
                    return Err(format!(
                        "unknown placeholder {{{name}}}: the known ones are {}",
                        PLACEHOLDERS
                            .iter()
                            .map(|known| format!("{{{known}}}"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                };
                if !literal.is_empty() {
                    pieces.push(Piece::Text(std::mem::take(&mut literal)));
                }
                pieces.push(Piece::Part(index));
                rest = &after[name_len + 1..];
            }
            literal.push_str(rest);
            if !literal.is_empty() {
                pieces.push(Piece::Text(literal));
            }
            lines.push(pieces);
        }
        if !lines
            .iter()
            .flatten()
            .any(|piece| *piece == Piece::Part(LINK))
        {
            return Err("it has no {link}, the line that closes the ticket's issue".to_string());
        }
        Ok(PrTemplate { lines })
    }

    /// This template cut down to what shows the placeholders in `names`: the
    /// lines that hold one of them, the blank lines, and the headings over
    /// a section that holds one. Literal text on a line of its own, a line
    /// holding only other placeholders, and a heading over a section with
    /// none of `names` are dropped, so text a template writer put under
    /// another part's heading does not follow its part out.
    pub(crate) fn keeping(&self, names: &[&str]) -> PrTemplate {
        let wanted = |piece: &Piece| matches!(piece, Piece::Part(index) if names.contains(&PLACEHOLDERS[*index]));
        let has_part = |line: &Vec<Piece>| line.iter().any(|piece| matches!(piece, Piece::Part(_)));
        let heading = |line: &Vec<Piece>| matches!(line.first(), Some(Piece::Text(text)) if text.starts_with('#'));
        let mut lines: Vec<Vec<Piece>> = Vec::new();
        let mut section = Vec::new();
        let mut shown = false;
        let flush = |lines: &mut Vec<Vec<Piece>>, section: &mut Vec<Vec<Piece>>, shown: bool| {
            let mut taken = std::mem::take(section);
            let over = taken.first().is_some_and(heading);
            if shown || !over {
                lines.append(&mut taken);
            } else {
                // The heading goes with its section; its blank lines stay.
                lines.extend(taken.into_iter().skip(1).filter(|line| line.is_empty()));
            }
        };
        for line in &self.lines {
            if heading(line) {
                flush(&mut lines, &mut section, shown);
                shown = false;
            }
            let keep = match line.iter().any(wanted) {
                true => true,
                false => line.is_empty() || (heading(line) && !has_part(line)),
            };
            if keep {
                shown |= line.iter().any(wanted);
                section.push(line.clone());
            }
        }
        flush(&mut lines, &mut section, shown);
        PrTemplate { lines }
    }

    /// Whether the template holds the placeholder `name`.
    pub(crate) fn holds(&self, name: &str) -> bool {
        (self.lines.iter().flatten())
            .any(|piece| matches!(piece, Piece::Part(index) if PLACEHOLDERS[*index] == name))
    }

    /// What `body` holds now under the heading this template puts over
    /// `{name}`, up to the next heading of that level or above. `None` when
    /// the template does not give the part a section of its own, or `body`
    /// has no such heading; "" when nothing is under it. A heading inside a
    /// fenced code block is code, not a heading.
    pub fn section_in(&self, body: &str, name: &str) -> Option<String> {
        self.section_in_order(body, name, false)
    }

    /// A copied ticket can contain a handoff heading. When its placeholder
    /// precedes the handoff in the template, the generated section is the
    /// later matching heading, regardless of edits or redaction of the copy.
    pub(crate) fn handoff_in(&self, body: &str, name: &str) -> Option<String> {
        self.section_in_order(body, name, true)
    }

    fn section_in_order(&self, body: &str, name: &str, handoff: bool) -> Option<String> {
        let blank = |line: &&Vec<Piece>| {
            line.iter()
                .all(|piece| matches!(piece, Piece::Text(text) if text.trim().is_empty()))
        };
        let heading = |line: &Vec<Piece>| match line.as_slice() {
            [Piece::Text(text)] if text.starts_with('#') => Some(text.trim_end().to_string()),
            _ => None,
        };
        let at = self.lines.iter().position(
            |line| matches!(line.as_slice(), [Piece::Part(index)] if PLACEHOLDERS[*index] == name),
        )?;
        let title = heading(self.lines[..at].iter().rev().find(|line| !blank(line))?)?;
        // Text of the template's own after the part would be read as an edit.
        if let Some(next) = self.lines[at + 1..].iter().find(|line| !blank(line)) {
            heading(next)?;
        }
        let level = |line: &str| line.len() - line.trim_start_matches('#').len();
        let lines: Vec<&str> = body.lines().map(str::trim_end).collect();
        let code = fenced(&lines);
        let matches_title = |&at: &usize| !code[at] && lines[at] == title;
        let problem_before = handoff
            && self.lines[..at].iter().flatten().any(
                |piece| matches!(piece, Piece::Part(index) if PLACEHOLDERS[*index] == "problem"),
            );
        let from = if problem_before {
            (0..lines.len()).rev().find(matches_title)?
        } else {
            (0..lines.len()).find(matches_title)?
        } + 1;
        let to = (from..lines.len())
            .find(|&at| {
                let found = level(lines[at]);
                !code[at]
                    && found > 0
                    && found <= level(&title)
                    && lines[at][found..].starts_with(' ')
            })
            .unwrap_or(lines.len());
        let section = lines[from..to].join("\n");
        Some(section.trim_start_matches('\n').trim_end().to_string())
    }

    /// The body, each placeholder given its part's text by `part`. A line
    /// holding only a placeholder whose part is empty (blank or only
    /// whitespace) is removed, and so is the nearest non-blank line above
    /// it when that is a heading (`#`) and no non-empty part sits between;
    /// the blank lines that leaves collapse to one, and none lead or trail.
    /// A placeholder inside other text is replaced in place. `unlink` is
    /// applied to all but `{link}`'s text.
    pub(crate) fn fill(
        &self,
        part: impl Fn(&str) -> Part,
        unlink: impl Fn(&str) -> String,
    ) -> String {
        let parts: Vec<Part> = PLACEHOLDERS.iter().map(|name| part(name)).collect();
        let empty = |index: usize| parts[index].text.trim().is_empty();
        let alone = |line: &[Piece]| match line {
            [Piece::Part(index)] => Some(*index),
            [Piece::Text(a), Piece::Part(index)] if a.trim().is_empty() => Some(*index),
            [Piece::Part(index), Piece::Text(b)] if b.trim().is_empty() => Some(*index),
            [Piece::Text(a), Piece::Part(index), Piece::Text(b)]
                if a.trim().is_empty() && b.trim().is_empty() =>
            {
                Some(*index)
            }
            _ => None,
        };
        let blank = |line: &[Piece]| {
            line.iter()
                .all(|piece| matches!(piece, Piece::Text(text) if text.trim().is_empty()))
        };
        let mut keep = vec![true; self.lines.len()];
        for (at, line) in self.lines.iter().enumerate() {
            let Some(index) = alone(line) else { continue };
            let gone = empty(index);
            if !gone && !parts[index].headless {
                continue;
            }
            keep[at] = !gone;
            // The nearest line above that is not blank and not a removed
            // lone placeholder: dropped when it is a heading.
            let above = (0..at).rev().find(|&up| {
                let line = &self.lines[up];
                !(blank(line) || (!keep[up] && alone(line).is_some()))
            });
            let heading = |up: usize| matches!(self.lines[up].first(), Some(Piece::Text(text)) if text.starts_with('#'));
            if let Some(up) = above.filter(|&up| heading(up)) {
                keep[up] = false;
            }
        }
        let mut out: Vec<String> = Vec::new();
        for (line, _) in self.lines.iter().zip(&keep).filter(|(_, keep)| **keep) {
            if blank(line) {
                if out.last().is_some_and(|last| !last.is_empty()) {
                    out.push(String::new());
                }
                continue;
            }
            let text = match alone(line) {
                Some(index) => text_of(index, &parts[index].text, &unlink),
                None => {
                    // Text outside `{link}` is made safe as one string, so
                    // a keyword and its reference are seen together
                    // wherever a placeholder joins them.
                    let mut text = String::new();
                    let mut other = String::new();
                    // Text after the link is joined to it without a digit
                    // touching the link's issue number (`#1` + `23`).
                    let push_other = |text: &mut String, other: &mut String, linked: bool| {
                        let safe = unlink(&std::mem::take(other));
                        if linked
                            && text.ends_with(|c: char| c.is_ascii_digit())
                            && safe.starts_with(|c: char| c.is_ascii_digit())
                        {
                            text.push(' ');
                        }
                        text.push_str(&safe);
                    };
                    let mut linked = false;
                    for piece in line {
                        match piece {
                            // An empty link separates nothing: the text on
                            // both sides is one phrase.
                            Piece::Part(LINK) if parts[LINK].text.is_empty() => {}
                            Piece::Part(LINK) => {
                                push_other(&mut text, &mut other, linked);
                                text.push_str(&parts[LINK].text);
                                linked = true;
                            }
                            Piece::Part(index) => other.push_str(&parts[*index].text),
                            Piece::Text(literal) => other.push_str(literal),
                        }
                    }
                    push_other(&mut text, &mut other, linked);
                    text
                }
            };
            out.push(text);
        }
        while out.last().is_some_and(String::is_empty) {
            out.pop();
        }
        out.join("\n")
    }
}

/// A line's fence: its character, its length and what follows it.
fn fence(line: &str) -> Option<(char, usize, &str)> {
    let text = line.trim_start_matches(' ');
    let mark = text.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let rest = text.trim_start_matches(mark);
    let length = text.len() - rest.len();
    (line.len() - text.len() <= 3 && length >= 3).then_some((mark, length, rest))
}

/// Which of `lines` are part of a fenced code block, its fences included.
/// A fence that nothing closes opens none, so a stray one cannot carry a
/// section on over the rest of the body.
fn fenced(lines: &[&str]) -> Vec<bool> {
    let mut code = vec![false; lines.len()];
    let mut at = 0;
    while at < lines.len() {
        // A backtick after backticks makes the line inline code.
        let open = fence(lines[at]).filter(|(mark, _, rest)| !(*mark == '`' && rest.contains('`')));
        let close = open.and_then(|(mark, length, _)| {
            (at + 1..lines.len()).find(|&end| {
                fence(lines[end])
                    .is_some_and(|(m, l, rest)| m == mark && l >= length && rest.is_empty())
            })
        });
        match close {
            Some(end) => {
                code[at..=end].fill(true);
                at = end + 1;
            }
            None => at += 1,
        }
    }
    code
}

fn text_of(index: usize, text: &str, unlink: &impl Fn(&str) -> String) -> String {
    match index {
        LINK => text.to_string(),
        _ => unlink(text),
    }
}

/// The templates config names: `[jobs] templates`' two files, and each
/// repo's own `ticket_template` and `pr_template`, which win per file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Templates {
    pub(crate) ticket: String,
    pub pr: PrTemplate,
    pub(crate) repos: BTreeMap<String, RepoTemplates>,
}

/// A repo's own templates; `None` takes the directory's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RepoTemplates {
    pub(crate) ticket: Option<String>,
    pub(crate) pr: Option<PrTemplate>,
}

impl Default for Templates {
    fn default() -> Templates {
        Templates {
            ticket: SHIPPED_TICKET.to_string(),
            pr: PrTemplate::default(),
            repos: BTreeMap::new(),
        }
    }
}

impl Templates {
    /// Read and check every template. `dir` is `[jobs] templates`; with
    /// none named, `default_dir`'s two files when that directory exists
    /// and the shipped ones when it does not. `repos` gives each repo's
    /// own two paths. A file missing from a directory in use, or a bad
    /// `pr.md`, is refused, naming the file.
    pub(crate) fn load<'a>(
        dir: Option<&Path>,
        default_dir: &Path,
        repos: impl IntoIterator<Item = (&'a str, Option<&'a Path>, Option<&'a Path>)>,
    ) -> Result<Templates, String> {
        let read = |path: &Path| {
            std::fs::read_to_string(path)
                .map_err(|error| format!("template {}: {error}", path.display()))
        };
        let pr = |path: &Path| {
            PrTemplate::parse(&read(path)?)
                .map_err(|error| format!("template {}: {error}", path.display()))
        };
        // Only a path that is certainly absent gives the shipped files: a
        // regular file or an unreadable path named `templates` is in use,
        // and its missing `ticket.md` fails naming the file.
        let dir = dir.or(default_dir
            .try_exists()
            .unwrap_or(true)
            .then_some(default_dir));
        let file = |name: &str| -> Option<PathBuf> { dir.map(|dir| dir.join(name)) };
        let mut templates = Templates::default();
        if let Some(path) = file("ticket.md") {
            templates.ticket = read(&path)?;
        }
        if let Some(path) = file("pr.md") {
            templates.pr = pr(&path)?;
        }
        for (repo, ticket, pr_path) in repos {
            let own = RepoTemplates {
                ticket: ticket.map(read).transpose()?,
                pr: pr_path.map(pr).transpose()?,
            };
            if own != RepoTemplates::default() {
                templates.repos.insert(repo.to_string(), own);
            }
        }
        Ok(templates)
    }

    /// `repo`'s `ticket.md`, or the directory's when it names none or no
    /// repo is given.
    pub(crate) fn ticket(&self, repo: Option<&str>) -> &str {
        repo.and_then(|repo| self.repos.get(repo))
            .and_then(|own| own.ticket.as_deref())
            .unwrap_or(&self.ticket)
    }

    /// `repo`'s `pr.md`, or the directory's.
    pub(crate) fn pr(&self, repo: &str) -> &PrTemplate {
        self.repos
            .get(repo)
            .and_then(|own| own.pr.as_ref())
            .unwrap_or(&self.pr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(template: &str, parts: &[(&str, &str)]) -> String {
        let template = PrTemplate::parse(template).unwrap();
        template.fill(
            |name| Part {
                text: parts
                    .iter()
                    .find(|(part, _)| *part == name)
                    .map_or("", |(_, text)| text)
                    .to_string(),
                headless: false,
            },
            str::to_string,
        )
    }

    #[test]
    fn an_empty_part_removes_its_line_and_its_heading() {
        let template = "{link}\n\n## Changed\n\n{changed}\n\n## Left out\n\n{left_out}\n\n\
                        ## Done when\n\n{done_when}\n";
        let body = fill(
            template,
            &[
                ("link", "Closes #1"),
                ("changed", "- a"),
                ("done_when", "- [ ] b"),
            ],
        );
        assert_eq!(
            body,
            "Closes #1\n\n## Changed\n\n- a\n\n## Done when\n\n- [ ] b"
        );
    }

    #[test]
    fn a_whitespace_only_part_counts_as_empty() {
        let body = fill(
            "{link}\n\n## Left out\n\n{left_out}\n",
            &[("link", "Closes #1"), ("left_out", "  \n\t\n")],
        );
        assert_eq!(body, "Closes #1");
    }

    #[test]
    fn a_placeholder_inside_a_sentence_is_replaced_in_place() {
        let template = "{link}\n\nThis PR: {changed}, and nothing {left_out}else.\n";
        let body = fill(template, &[("link", "Refs #2"), ("changed", "a widget")]);
        assert_eq!(body, "Refs #2\n\nThis PR: a widget, and nothing else.");
    }

    #[test]
    fn a_heading_with_a_non_empty_part_before_the_empty_one_stays() {
        let template = "{link}\n\n## What and what not\n\n{changed}\n\n{left_out}\n";
        let body = fill(template, &[("link", "Closes #3"), ("changed", "- a")]);
        assert_eq!(body, "Closes #3\n\n## What and what not\n\n- a");
        // With both empty, the heading goes too.
        assert_eq!(fill(template, &[("link", "Closes #3")]), "Closes #3");
    }

    #[test]
    fn text_between_a_heading_and_an_empty_part_keeps_the_heading() {
        let template = "{link}\n\n## Notes\n\nSee below.\n\n{left_out}\n";
        assert_eq!(
            fill(template, &[("link", "Closes #3")]),
            "Closes #3\n\n## Notes\n\nSee below."
        );
    }

    #[test]
    fn a_closing_phrase_across_an_empty_inline_link_is_made_plain() {
        let template = PrTemplate::parse("Fixes {link}{problem}\n").unwrap();
        let body = template.fill(
            |name| Part {
                text: if name == "problem" { "#99" } else { "" }.to_string(),
                headless: false,
            },
            |text| text.replace("Fixes #99", "Fixes `#99`"),
        );
        assert_eq!(body, "Fixes `#99`");
    }

    #[test]
    fn a_brace_that_starts_no_name_is_text() {
        let template = "{link}\n\n`{ \"a\": 1 }` and {} and {a b} and {a";
        assert_eq!(
            fill(template, &[("link", "Closes #1")]),
            "Closes #1\n\n`{ \"a\": 1 }` and {} and {a b} and {a"
        );
    }

    #[test]
    fn an_unknown_placeholder_or_no_link_is_refused() {
        let error = PrTemplate::parse("{link}\n{summary}\n").unwrap_err();
        assert!(error.contains("unknown placeholder {summary}"), "{error}");
        let error = PrTemplate::parse("## Problem\n\n{problem}\n").unwrap_err();
        assert!(error.contains("no {link}"), "{error}");
        // A misspelling with a digit or a capital is not text either.
        for name in ["summary2", "Summary", "Changed"] {
            let error = PrTemplate::parse(&format!("{{link}}\n{{{name}}}\n")).unwrap_err();
            assert!(
                error.contains(&format!("unknown placeholder {{{name}}}")),
                "{error}"
            );
        }
    }

    #[test]
    fn the_link_text_is_not_unlinked_and_the_rest_is() {
        let template = PrTemplate::parse("{link}\n\n{changed}\n").unwrap();
        let body = template.fill(
            |name| Part {
                text: match name {
                    "link" => "Closes #1",
                    "changed" => "fixes #2",
                    _ => "",
                }
                .to_string(),
                headless: false,
            },
            |text| text.replace('#', "`#"),
        );
        assert_eq!(body, "Closes #1\n\nfixes `#2");
    }

    #[test]
    fn a_repos_file_wins_over_the_directorys_per_file() {
        let dir = crate::testing::TempDir::new("templates", "per-file");
        std::fs::write(dir.join("ticket.md"), "## Why\n").unwrap();
        std::fs::write(dir.join("pr.md"), "{link}\n\n{changed}\n").unwrap();
        std::fs::write(dir.join("own-pr.md"), "{link}\n\n{problem}\n").unwrap();
        let own = dir.join("own-pr.md");
        let templates = Templates::load(
            Some(dir.path()),
            Path::new("/nowhere"),
            [
                ("acme/app", None, Some(own.as_path())),
                ("acme/lib", None, None),
            ],
        )
        .unwrap();
        assert_eq!(templates.ticket(Some("acme/app")), "## Why\n");
        assert_eq!(templates.ticket(None), "## Why\n");
        assert_eq!(
            *templates.pr("acme/app"),
            PrTemplate::parse("{link}\n\n{problem}\n").unwrap()
        );
        assert_eq!(*templates.pr("acme/lib"), templates.pr);
    }

    #[test]
    fn with_no_directory_named_the_shipped_files_stand_in() {
        let templates = Templates::load(None, Path::new("/nowhere"), []).unwrap();
        assert_eq!(templates, Templates::default());
    }

    #[test]
    fn a_missing_file_in_the_default_directory_is_refused_naming_it() {
        let dir = crate::testing::TempDir::new("templates", "default-dir");
        std::fs::write(dir.join("ticket.md"), "## Why\n").unwrap();
        let error = Templates::load(None, dir.path(), []).unwrap_err();
        assert!(error.contains("pr.md"), "{error}");
        std::fs::write(dir.join("pr.md"), "{link}\n").unwrap();
        assert!(Templates::load(None, dir.path(), []).is_ok());
        std::fs::remove_file(dir.join("ticket.md")).unwrap();
        let error = Templates::load(None, dir.path(), []).unwrap_err();
        assert!(error.contains("ticket.md"), "{error}");
    }

    #[test]
    fn a_regular_file_named_templates_is_refused_naming_the_missing_file() {
        let dir = crate::testing::TempDir::new("templates", "file-not-dir");
        std::fs::write(dir.join("templates"), "not a directory").unwrap();
        let error = Templates::load(None, &dir.join("templates"), []).unwrap_err();
        assert!(error.contains("ticket.md"), "{error}");
    }

    #[test]
    fn digits_after_the_link_do_not_extend_its_issue_number() {
        let body = fill(
            "{link}{problem}",
            &[("link", "Closes #1"), ("problem", "23")],
        );
        assert_eq!(body, "Closes #1 23");
        // Text that is not a digit stays joined.
        let body = fill(
            "{link}{problem}",
            &[("link", "Closes #1"), ("problem", ".")],
        );
        assert_eq!(body, "Closes #1.");
    }

    #[test]
    fn a_missing_or_bad_file_is_refused_naming_it() {
        let dir = crate::testing::TempDir::new("templates", "bad");
        let error = Templates::load(Some(dir.path()), Path::new("/nowhere"), []).unwrap_err();
        assert!(error.contains("ticket.md"), "{error}");
        std::fs::write(dir.join("ticket.md"), "## Why\n").unwrap();
        std::fs::write(dir.join("pr.md"), "{problem}\n").unwrap();
        let error = Templates::load(Some(dir.path()), Path::new("/nowhere"), []).unwrap_err();
        assert!(
            error.contains("pr.md") && error.contains("no {link}"),
            "{error}"
        );
    }
}
