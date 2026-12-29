//! Reads ticket bodies into the sections shown by the console. Edit this
//! module when changing how body headings, sections, or checklist items are read.

use serde_json::{Value, json};

/// The body's text before its `## Done when` heading, all of it without
/// one; `None` when that is blank. The page shows it when the body has
/// no Problem, After this or Done when heading.
pub(crate) fn intro(body: &str) -> Option<String> {
    let text: Vec<&str> = body
        .lines()
        .take_while(|line| {
            !line
                .trim()
                .strip_prefix("## ")
                .is_some_and(|title| title.trim().eq_ignore_ascii_case("done when"))
        })
        .collect();
    let text = text.join("\n").trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// The text under the body's `## <name>` heading, up to the next heading of
/// its level or above; `None` when the body has no such heading.
pub(crate) fn section(body: &str, name: &str) -> Option<String> {
    let mut lines = body.lines();
    lines.by_ref().find(|line| {
        line.trim()
            .strip_prefix("## ")
            .is_some_and(|title| title.trim().eq_ignore_ascii_case(name))
    })?;
    let text: Vec<&str> = lines.take_while(|line| heading(line).is_none()).collect();
    Some(text.join("\n").trim().to_string())
}

/// The line from its `#` on when it is a first or second level heading, which
/// Markdown lets stand behind up to three spaces.
pub(crate) fn heading(line: &str) -> Option<&str> {
    let text = line.trim_start_matches(' ');
    let opens = text.starts_with("# ") || text.starts_with("## ");
    (opens && line.len() - text.len() <= 3).then_some(text)
}

/// An open code fence: its character, how many of them opened it, and how
/// far the line was indented.
struct Fence {
    mark: char,
    length: usize,
    indent: usize,
}

impl Fence {
    /// The fence `line` opens: three or more backticks or tildes. After
    /// backticks, another backtick makes the line inline code, not a fence.
    fn opened_by(line: &str) -> Option<Self> {
        let text = line.trim_start();
        let mark = text.chars().next().filter(|c| matches!(c, '`' | '~'))?;
        let info = text.trim_start_matches(mark);
        let length = text.len() - info.len();
        (length >= 3 && !(mark == '`' && info.contains('`'))).then_some(Self {
            mark,
            length,
            indent: line.len() - text.len(),
        })
    }

    /// Whether `line` closes it: the same character, at least as many of
    /// them, nothing after, and not indented four or more past the opening.
    fn closed_by(&self, line: &str) -> bool {
        let text = line.trim_start();
        let rest = text.trim_start_matches(self.mark);
        text.len() - rest.len() >= self.length
            && rest.trim().is_empty()
            && line.len() - text.len() < self.indent + 4
    }
}

/// The body's `## ` sections the read gives no field of its own, in the
/// body's order, as `{title, text}`: all but Problem, After this and Done
/// when. A line inside a code fence is text, whatever it starts with.
pub(super) fn other_sections(body: &str) -> Vec<Value> {
    let mut sections: Vec<(&str, Vec<&str>)> = Vec::new();
    // Whether the lines read now belong to the last section.
    let mut open = false;
    let mut fence: Option<Fence> = None;
    for line in body.lines() {
        match (&fence, Fence::opened_by(line)) {
            (Some(within), _) => {
                if within.closed_by(line) {
                    fence = None;
                }
            }
            (None, Some(opened)) => fence = Some(opened),
            (None, None) if heading(line).is_some_and(|text| text.starts_with("## ")) => {
                let title = line.trim_start()[3..].trim();
                open = !["problem", "after this", "done when"]
                    .iter()
                    .any(|own| title.eq_ignore_ascii_case(own));
                if open {
                    sections.push((title, Vec::new()));
                }
                continue;
            }
            (None, None) if heading(line).is_some() => open = false,
            _ => {}
        }
        if let (true, Some((_, text))) = (open, sections.last_mut()) {
            text.push(line);
        }
    }
    sections
        .into_iter()
        .map(|(title, text)| json!({ "title": title, "text": text.join("\n").trim() }))
        .collect()
}

/// The items of the body's `## Done when` list, checkboxes dropped. The list
/// ends at the first line that is neither a bullet, a blank line between
/// bullets nor an indented continuation, so a later list is not read.
pub(crate) fn done_when(body: &str) -> Vec<String> {
    let mut lines = body.lines();
    if !lines.by_ref().any(|line| {
        line.trim()
            .strip_prefix("## ")
            .is_some_and(|title| title.trim().eq_ignore_ascii_case("done when"))
    }) {
        return Vec::new();
    }
    let mut items = Vec::new();
    for raw in lines {
        let line = raw.trim();
        let bullet = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .map(str::trim_start);
        match bullet {
            Some(item) => {
                let item = ["[ ] ", "[x] ", "[X] "]
                    .iter()
                    .find_map(|box_| item.strip_prefix(box_))
                    .unwrap_or(item)
                    .trim();
                if !item.is_empty() {
                    items.push(item.to_string());
                }
            }
            None if line.is_empty() => {}
            None if line.starts_with('#') => break,
            // The list has not started: an intro line. Once it has, an
            // unindented line is a paragraph and the list is over.
            None if items.is_empty() || raw.starts_with([' ', '\t']) => {}
            None => break,
        }
    }
    items
}
