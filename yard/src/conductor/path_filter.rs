//! Whether a GitHub workflow's `paths` or `paths-ignore` filter keeps it
//! from running on a change, for the `ci_missing` park's cause (parks.md
//! section 2). There is no YAML parser here: the file is read by its
//! indentation, and anything this reading does not understand counts as a
//! workflow that may run, so the cause is never claimed on a guess.

/// What a workflow does with a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// It may run: a trigger has no path filter, one lets a path through, or
    /// the file is not understood.
    May,
    /// A `push` or `pull_request` trigger is filtered and the filter drops
    /// every changed path, and no other trigger of those lets one through.
    Ignored,
    /// It has no `push`, `pull_request` or `pull_request_target` trigger, so
    /// it makes no check for a change.
    NotTriggered,
}

const EVENTS: [&str; 3] = ["push", "pull_request", "pull_request_target"];

/// What `workflow` does with a change that touches `changed`.
pub fn verdict(workflow: &str, changed: &[String]) -> Verdict {
    if changed.is_empty() {
        return Verdict::May;
    }
    let lines: Vec<(usize, &str)> = workflow
        .lines()
        .map(|line| (line.len() - line.trim_start().len(), strip(line)))
        .filter(|(_, text)| !text.is_empty())
        .collect();
    let Some(at) = lines
        .iter()
        .position(|(indent, text)| *indent == 0 && key(text).is_some_and(is_on))
    else {
        return Verdict::May;
    };
    let rest = value(lines[at].1);
    // `on: push` or `on: [push, pull_request]`: no filters.
    if !rest.is_empty() {
        let named = rest
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .any(|word| EVENTS.contains(&word));
        return if named {
            Verdict::May
        } else {
            Verdict::NotTriggered
        };
    }
    let body: Vec<(usize, &str)> = lines[at + 1..]
        .iter()
        .take_while(|(indent, _)| *indent > 0)
        .copied()
        .collect();
    let Some(&(top, _)) = body.first() else {
        return Verdict::May;
    };
    // `on:` as a list of event names.
    if body
        .iter()
        .any(|(indent, text)| *indent == top && text.starts_with('-'))
    {
        let named = body.iter().any(|(_, text)| {
            let name = text.trim_start_matches('-').trim();
            EVENTS.contains(&name)
        });
        return if named {
            Verdict::May
        } else {
            Verdict::NotTriggered
        };
    }
    let mut seen = false;
    for (n, (indent, text)) in body.iter().enumerate() {
        let Some(event) = key(text).filter(|_| *indent == top) else {
            continue;
        };
        if !EVENTS.contains(&event) {
            continue;
        }
        seen = true;
        let inner: Vec<(usize, &str)> = body[n + 1..]
            .iter()
            .take_while(|(next, _)| *next > top)
            .copied()
            .collect();
        if !value(text).is_empty() || !drops_all(&inner, changed) {
            return Verdict::May;
        }
    }
    match seen {
        true => Verdict::Ignored,
        false => Verdict::NotTriggered,
    }
}

/// Whether the filter in the lines under one event drops every path.
/// `false` when there is no filter or it is not understood.
fn drops_all(inner: &[(usize, &str)], changed: &[String]) -> bool {
    let Some(&(top, _)) = inner.first() else {
        return false;
    };
    let mut filters = inner.iter().enumerate().filter(|(_, (indent, text))| {
        *indent == top && matches!(key(text), Some("paths" | "paths-ignore"))
    });
    let (Some((n, (_, text))), None) = (filters.next(), filters.next()) else {
        return false;
    };
    let ignore = key(text) == Some("paths-ignore");
    let patterns = match patterns(inner, n, top) {
        Some(patterns) if !patterns.is_empty() => patterns,
        _ => return false,
    };
    // Characters GitHub gives a meaning this matcher does not model.
    if patterns.iter().any(|p| {
        p.contains(['?', '[', '+']) || p.contains("/**/") || (ignore && p.starts_with('!'))
    }) {
        return false;
    }
    changed.iter().all(|path| match ignore {
        true => patterns.iter().any(|pattern| matches(pattern, path)),
        false => !included(&patterns, path),
    })
}

/// Whether `paths` includes `path`: the last pattern that matches decides,
/// and a `!` pattern excludes.
fn included(patterns: &[String], path: &str) -> bool {
    patterns
        .iter()
        .fold(false, |kept, pattern| match pattern.strip_prefix('!') {
            Some(excluded) if matches(excluded, path) => false,
            Some(_) => kept,
            None if matches(pattern, path) => true,
            None => kept,
        })
}

/// The patterns of the list whose key is line `n` of `inner`, flow (`[a, b]`)
/// or block (`- a`). `None` for any other shape.
fn patterns(inner: &[(usize, &str)], n: usize, top: usize) -> Option<Vec<String>> {
    let rest = value(inner[n].1);
    if let Some(flow) = rest.strip_prefix('[') {
        let flow = flow.strip_suffix(']')?;
        return split_flow(flow);
    }
    if !rest.is_empty() {
        return None;
    }
    let mut found = Vec::new();
    for (indent, text) in &inner[n + 1..] {
        match text.strip_prefix('-') {
            Some(item) if *indent >= top => found.push(unquote(item)),
            _ => break,
        }
    }
    Some(found)
}

/// The items of a flow list's text between its brackets: split at commas
/// outside quotes. `None` for a quote left open.
fn split_flow(flow: &str) -> Option<Vec<String>> {
    let mut items = Vec::new();
    let mut item = String::new();
    let mut quote = None;
    for c in flow.chars() {
        match (c, quote) {
            ('\'' | '"', None) => quote = Some(c),
            (c, Some(open)) if c == open => quote = None,
            (',', None) => items.push(std::mem::take(&mut item)),
            _ => {}
        }
        if !(quote.is_none() && c == ',') {
            item.push(c);
        }
    }
    if quote.is_some() {
        return None;
    }
    items.push(item);
    Some(
        items
            .iter()
            .map(|item| unquote(item))
            .filter(|p| !p.is_empty())
            .collect(),
    )
}

/// A line without its comment and trailing space. A `#` inside quotes is
/// kept.
fn strip(line: &str) -> &str {
    let mut quote = None;
    for (at, c) in line.char_indices() {
        match (c, quote) {
            ('\'' | '"', None) => quote = Some(c),
            (c, Some(open)) if c == open => quote = None,
            ('#', None) if at == 0 || line[..at].ends_with(char::is_whitespace) => {
                return line[..at].trim();
            }
            _ => {}
        }
    }
    line.trim()
}

/// The key of a `key: value` line.
fn key(text: &str) -> Option<&str> {
    let (key, _) = text.split_once(':')?;
    (!key.starts_with('-')).then(|| key.trim().trim_matches(['"', '\'']))
}

fn is_on(key: &str) -> bool {
    key == "on"
}

/// The text after a line's `key:`.
fn value(text: &str) -> &str {
    text.split_once(':').map_or("", |(_, rest)| rest.trim())
}

fn unquote(text: &str) -> String {
    text.trim().trim_matches(['"', '\'']).to_string()
}

/// GitHub's glob: `*` any run but `/`, `**` any run.
fn matches(pattern: &str, path: &str) -> bool {
    fn go(pattern: &[char], path: &[char]) -> bool {
        match pattern.split_first() {
            None => path.is_empty(),
            Some(('*', rest)) => match rest.split_first() {
                Some(('*', rest)) => (0..=path.len()).any(|skip| go(rest, &path[skip..])),
                _ => {
                    let run = path.iter().take_while(|c| **c != '/').count();
                    (0..=run).any(|skip| go(rest, &path[skip..]))
                }
            },
            Some((c, rest)) => path
                .split_first()
                .is_some_and(|(p, tail)| p == c && go(rest, tail)),
        }
    }
    let pattern: Vec<char> = pattern.chars().collect();
    let path: Vec<char> = path.chars().collect();
    go(&pattern, &path)
}

#[cfg(test)]
mod tests {
    use super::{Verdict, verdict};

    fn paths(paths: &[&str]) -> Vec<String> {
        paths.iter().map(|path| path.to_string()).collect()
    }

    const IGNORE_DOCS: &str =
        "name: ci\non:\n  pull_request:\n    paths-ignore:\n      - 'docs/**'\n      - '*.md'\n";

    #[test]
    fn paths_ignore_drops_a_change_it_covers_whole() {
        let changed = paths(&["docs/a/b.txt", "README.md"]);
        assert_eq!(verdict(IGNORE_DOCS, &changed), Verdict::Ignored);
    }

    #[test]
    fn paths_ignore_lets_a_path_it_does_not_cover_through() {
        let changed = paths(&["docs/a.txt", "src/lib.rs"]);
        assert_eq!(verdict(IGNORE_DOCS, &changed), Verdict::May);
        // `*` stops at `/`: a nested markdown file is not ignored.
        assert_eq!(
            verdict(IGNORE_DOCS, &paths(&["src/NOTES.md"])),
            Verdict::May
        );
    }

    #[test]
    fn paths_includes_only_what_it_lists() {
        let text = "on:\n  push:\n    paths:\n      - 'src/**'\n      - '!src/gen/**'\n";
        assert_eq!(
            verdict(text, &paths(&["docs/a.md", "src/gen/x.rs"])),
            Verdict::Ignored
        );
        assert_eq!(
            verdict(text, &paths(&["docs/a.md", "src/lib.rs"])),
            Verdict::May
        );
    }

    #[test]
    fn a_trigger_with_no_filter_or_an_unread_file_may_run() {
        let changed = paths(&["docs/a.md"]);
        assert_eq!(verdict("on: push\n", &changed), Verdict::May);
        assert_eq!(
            verdict("on:\n  push:\n    branches: [main]\n", &changed),
            Verdict::May
        );
        assert_eq!(verdict("nothing: here\n", &changed), Verdict::May);
        let unsure = "on:\n  push:\n    paths: ['src/[ab]*']\n";
        assert_eq!(verdict(unsure, &changed), Verdict::May);
    }

    #[test]
    fn a_comma_inside_a_quoted_flow_pattern_is_part_of_it() {
        let text = "on:\n  push:\n    paths: ['src/a,b/**']\n";
        assert_eq!(verdict(text, &paths(&["src/a,b/file.rs"])), Verdict::May);
        assert_eq!(verdict(text, &paths(&["src/a/file.rs"])), Verdict::Ignored);
        // An open quote is not understood: the workflow may run.
        let broken = "on:\n  push:\n    paths: ['src/a,b/**, docs]\n";
        assert_eq!(verdict(broken, &paths(&["x"])), Verdict::May);
    }

    #[test]
    fn one_filtered_trigger_does_not_hide_an_unfiltered_one() {
        let text = "on:\n  push:\n  pull_request:\n    paths-ignore: [docs/**]\n";
        assert_eq!(verdict(text, &paths(&["docs/a.md"])), Verdict::May);
    }

    #[test]
    fn a_workflow_with_no_push_or_pull_request_trigger_makes_no_check() {
        let text = "on:\n  schedule:\n    - cron: '0 0 * * *'\n";
        assert_eq!(verdict(text, &paths(&["a"])), Verdict::NotTriggered);
        assert_eq!(
            verdict("on: workflow_dispatch\n", &paths(&["a"])),
            Verdict::NotTriggered
        );
    }
}
