//! Ticket ids in a post (D-327-1 (3)): each `t-<n>` in a post's body, matched on a word
//! boundary, becomes a link that opens the ticket's page, outside code spans, code blocks and a
//! link's own text and target.

use std::collections::HashSet;

use rune::Tx;

use super::State;
use crate::client::ticket::is_id;

/// The scheme of the links [`link`] writes; a press on one opens the ticket and nothing else.
pub const SCHEME: &str = "yard-ticket:";

/// The ticket a link [`link`] wrote opens, or `None` for any other link.
pub fn ticket(url: &str) -> Option<&str> {
    url.strip_prefix(SCHEME)
}

/// A press on a link in a post: a ticket link opens its page; only a web or mail link opens
/// otherwise, anything else refused there.
pub fn press(st: &mut State, url: &str, tx: &mut Tx) {
    match ticket(url) {
        Some(id) => super::ticket::open(st, id.to_owned(), tx),
        None => drop(tx.open_url(url)),
    }
}

/// `body` with each `t-<n>` outside code and links written as `[t-<n>](yard-ticket:t-<n>)`.
/// Code spans and links are read across the lines of a paragraph, as Markdown reads them.
pub fn link(body: &str) -> String {
    let refs = labels(body);
    let mut out = String::with_capacity(body.len());
    // The fence a code block opened with, while inside one.
    let mut fence: Option<String> = None;
    // The paragraph being gathered: consecutive lines of prose.
    let mut para = String::new();
    for line in body.split_inclusive('\n') {
        let lead = line.trim_start_matches(' ');
        let indented = line.len() - lead.len() >= 4 || lead.starts_with('\t');
        let mark: String = lead
            .chars()
            .take_while(|c| *c == '`' || *c == '~')
            .collect();
        let fenced = mark.len() >= 3
            && mark.chars().all(|c| c == mark.as_bytes()[0] as char)
            && !(mark.starts_with('`') && lead[mark.len()..].contains('`'));
        match &fence {
            Some(f) => {
                if !indented && lead.starts_with(f.as_str()) && mark.len() >= f.len() {
                    fence = None;
                }
                out.push_str(line);
            }
            None if !indented && fenced => {
                out.push_str(&inline(&std::mem::take(&mut para), &refs));
                out.push_str(line);
                fence = Some(mark);
            }
            // Indented code cannot interrupt a paragraph.
            None if indented && para.is_empty() => out.push_str(line),
            None if line.trim().is_empty() => {
                out.push_str(&inline(&std::mem::take(&mut para), &refs));
                out.push_str(line);
            }
            None => para.push_str(line),
        }
    }
    out.push_str(&inline(&para, &refs));
    out
}

/// A label as a reference compares it: spaces collapsed, lower case.
fn norm(label: &str) -> String {
    label
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// The labels of the reference definitions (`[label]: target`) in `body`.
fn labels(body: &str) -> HashSet<String> {
    body.lines()
        .filter_map(|l| {
            let l = l.trim_start_matches(' ').strip_prefix('[')?;
            let (label, _) = l.split_once("]:")?;
            Some(norm(label)).filter(|n| !n.is_empty())
        })
        .collect()
}

/// The end of the code span opening at `i`, or of its backticks when nothing closes it.
fn code_end(p: &str, i: usize) -> usize {
    let b = p.as_bytes();
    let run = |from: usize| b[from..].iter().take_while(|&&x| x == b'`').count();
    let open = run(i);
    let mut j = i + open;
    while j < b.len() {
        if b[j] == b'`' {
            let n = run(j);
            if n == open {
                return j + n;
            }
            j += n;
        } else {
            j += 1;
        }
    }
    i + open
}

/// The `]` that closes the `[` at `i`, skipping escapes and code spans.
fn bracket_close(p: &str, i: usize) -> Option<usize> {
    let b = p.as_bytes();
    let (mut depth, mut j) = (0usize, i);
    while j < b.len() {
        match b[j] {
            b'\\' => j += 1,
            b'`' => j = code_end(p, j) - 1,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(j);
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

/// The `)` that closes the `(` at `open`.
fn paren_close(p: &str, open: usize) -> Option<usize> {
    let b = p.as_bytes();
    let (mut depth, mut j) = (0usize, open);
    while j < b.len() {
        match b[j] {
            b'\\' => j += 1,
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(j);
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

/// The end of the link whose text opens at the `[` at `i`, or `None` when it is not a link: an
/// inline link `[text](target)`, or a reference link whose label some definition gives.
fn link_end(p: &str, i: usize, refs: &HashSet<String>) -> Option<usize> {
    let close = bracket_close(p, i)?;
    let text = &p[i + 1..close];
    match p.as_bytes().get(close + 1) {
        Some(b'(') => paren_close(p, close + 1).map(|e| e + 1),
        Some(b'[') => {
            let end = close + 1 + p[close + 1..].find(']')?;
            let label = &p[close + 2..end];
            let label = if label.is_empty() { text } else { label };
            refs.contains(&norm(label)).then_some(end + 1)
        }
        _ => refs.contains(&norm(text)).then_some(close + 1),
    }
}

/// Whether a word of prose starts at `i`: nothing alphanumeric before it.
fn word_start(p: &str, i: usize) -> bool {
    !p[..i]
        .chars()
        .next_back()
        .is_some_and(|c| c.is_alphanumeric() || c == '_')
}

/// A paragraph of prose: code spans, links and `<autolinks>` and bare URLs pass through as they
/// are; each id elsewhere becomes a link.
fn inline(p: &str, refs: &HashSet<String>) -> String {
    let b = p.as_bytes();
    let mut out = String::with_capacity(p.len());
    let mut i = 0;
    while i < b.len() {
        let to = match b[i] {
            b'\\' => {
                let next = p[i + 1..].chars().next().map_or(0, char::len_utf8);
                Some(i + 1 + next)
            }
            b'`' => Some(code_end(p, i)),
            b'[' => link_end(p, i, refs),
            b'<' => p[i..]
                .find('>')
                .filter(|&e| {
                    p[i + 1..i + e].contains(':') && !p[i + 1..i + e].contains(char::is_whitespace)
                })
                .map(|e| i + e + 1),
            b'h' | b'w' if word_start(p, i) && is_url(&p[i..]) => Some(
                p[i..]
                    .find(|c: char| c.is_whitespace() || c == '<')
                    .map_or(p.len(), |e| i + e),
            ),
            _ => None,
        };
        if let Some(to) = to {
            out.push_str(&p[i..to]);
            i = to;
        } else if let Some(n) = id_at(p, i) {
            let id = &p[i..i + n];
            out.push_str(&format!("[{id}]({SCHEME}{id})"));
            i += n;
        } else {
            let ch = p[i..].chars().next().expect("i is on a char boundary");
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn is_url(s: &str) -> bool {
    ["http://", "https://", "www."]
        .iter()
        .any(|p| s.starts_with(p))
}

/// The length of a `t-<n>` starting at `i` on a word boundary, or `None`: no letter, digit or
/// `_` on either side, and `n` a ticket id the client would ask for.
fn id_at(p: &str, i: usize) -> Option<usize> {
    let b = p.as_bytes();
    if b[i] != b't' || b.get(i + 1) != Some(&b'-') || !word_start(p, i) {
        return None;
    }
    let digits = b[i + 2..].iter().take_while(|c| c.is_ascii_digit()).count();
    let end = i + 2 + digits;
    if p[end..]
        .chars()
        .next()
        .is_some_and(|c| c.is_alphanumeric() || c == '_')
    {
        return None;
    }
    is_id(&p[i..end]).then_some(end - i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_on_a_word_boundary_becomes_a_link() {
        assert_eq!(
            link("see t-38, then t-4."),
            "see [t-38](yard-ticket:t-38), then [t-4](yard-ticket:t-4)."
        );
        assert_eq!(link("(t-7)"), "([t-7](yard-ticket:t-7))");
        assert_eq!(
            link("t-1\nt-2"),
            "[t-1](yard-ticket:t-1)\n[t-2](yard-ticket:t-2)"
        );
    }

    #[test]
    fn an_id_inside_a_word_is_left_and_one_past_a_slash_or_dash_is_linked() {
        for s in [
            "pt-38",
            "t-38a",
            "t-",
            "t-x",
            "at-3",
            "t-38_x",
            "t-9223372036854775808",
        ] {
            assert_eq!(link(s), s, "{s}");
        }
        assert_eq!(link("(see/t-38)"), "(see/[t-38](yard-ticket:t-38))");
        assert_eq!(link("a-t-38"), "a-[t-38](yard-ticket:t-38)");
    }

    #[test]
    fn an_id_of_any_length_a_ticket_can_have_is_linked() {
        assert_eq!(
            link("t-1000000000000 t-9223372036854775807"),
            "[t-1000000000000](yard-ticket:t-1000000000000) [t-9223372036854775807](yard-ticket:t-9223372036854775807)"
        );
    }

    #[test]
    fn a_backslash_before_a_wide_character_does_not_split_it() {
        assert_eq!(
            link("caf\\é t-1 \\日本"),
            "caf\\é [t-1](yard-ticket:t-1) \\日本"
        );
        assert_eq!(link("end\\"), "end\\");
    }

    #[test]
    fn a_code_span_runs_across_lines_and_a_fence_needs_fewer_than_four_spaces() {
        for s in ["`example\nt-38`", "``a\n` t-38\nb``"] {
            assert_eq!(link(s), s, "{s}");
        }
        // A blank line ends the paragraph: the span never closed, so the id links.
        assert_eq!(
            link("see `x\n\nt-38 `"),
            "see `x\n\n[t-38](yard-ticket:t-38) `"
        );
        assert_eq!(link("    ```\nt-38"), "    ```\n[t-38](yard-ticket:t-38)");
        assert_eq!(link("   ```\nt-38"), "   ```\nt-38");
    }

    #[test]
    fn brackets_that_are_not_a_link_leave_the_id_to_link() {
        assert_eq!(link("See [t-38]"), "See [[t-38](yard-ticket:t-38)]");
        assert_eq!(link("[a] and t-1"), "[a] and [t-1](yard-ticket:t-1)");
        assert_eq!(link("[x](http://a/b"), "[x](http://a/b");
        // A reference definition makes `[t-38]` a link, so its text is left.
        assert_eq!(
            link("See [t-38]\n\n[t-38]: http://a"),
            "See [t-38]\n\n[t-38]: http://a"
        );
        assert_eq!(
            link("[t-38][r] t-2\n\n[r]: http://a"),
            "[t-38][r] [t-2](yard-ticket:t-2)\n\n[r]: http://a"
        );
    }

    #[test]
    fn a_bare_url_is_left() {
        assert_eq!(
            link("https://example.com/t-38 t-1"),
            "https://example.com/t-38 [t-1](yard-ticket:t-1)"
        );
    }

    #[test]
    fn code_spans_code_blocks_and_links_are_left() {
        for s in [
            "run `yard show t-38` now",
            "``a ` t-38``",
            "[about t-38](https://example.com/t-38)",
            "<https://example.com/t-38>",
            "```\nt-38\n```",
            "~~~\nt-38\n~~~",
            "    t-38 indented",
        ] {
            assert_eq!(link(s), s, "{s}");
        }
        assert_eq!(
            link("```\nt-1\n```\nt-2"),
            "```\nt-1\n```\n[t-2](yard-ticket:t-2)"
        );
    }

    #[test]
    fn a_written_link_names_its_ticket() {
        assert_eq!(ticket("yard-ticket:t-38"), Some("t-38"));
        assert_eq!(ticket("https://example.com"), None);
    }
}
