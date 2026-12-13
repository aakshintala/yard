//! Ticket ids in a post (D-327-1 (3)): each `t-<n>` in a post's body, matched on a word
//! boundary, becomes a link that opens the ticket's page, outside code spans, code blocks and a
//! link's own text and target.

use rune::Tx;

use super::State;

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
        Some(id) => super::ticket::open(st, id.to_owned()),
        None => drop(tx.open_url(url)),
    }
}

/// `body` with each `t-<n>` outside code and links written as `[t-<n>](yard-ticket:t-<n>)`.
pub fn link(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    // The fence a code block opened with, while inside one.
    let mut fence: Option<String> = None;
    for line in body.split_inclusive('\n') {
        let lead = line.trim_start();
        let mark: String = lead
            .chars()
            .take_while(|c| *c == '`' || *c == '~')
            .collect();
        match &fence {
            Some(f) if lead.starts_with(f.as_str()) && mark.len() >= f.len() => fence = None,
            Some(_) => {}
            None if mark.len() >= 3 && mark.chars().all(|c| c == mark.as_bytes()[0] as char) => {
                fence = Some(mark);
            }
            None if line.starts_with("    ") || line.starts_with('\t') => {}
            None => {
                out.push_str(&in_line(line));
                continue;
            }
        }
        out.push_str(line);
    }
    out
}

/// One line outside a code block: code spans, `[link text]`, `](target)` and `<autolinks>` pass
/// through as they are.
fn in_line(line: &str) -> String {
    let b = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    let mut text_depth = 0usize;
    while i < b.len() {
        let c = b[i];
        if c == b'\\' && i + 1 < b.len() {
            out.push_str(&line[i..i + 2]);
            i += 2;
            continue;
        }
        if c == b'`' {
            let run = b[i..].iter().take_while(|&&x| x == b'`').count();
            let ticks = &line[i..i + run];
            match line[i + run..].find(ticks) {
                Some(end) => {
                    let to = i + run + end + run;
                    out.push_str(&line[i..to]);
                    i = to;
                }
                None => {
                    out.push_str(ticks);
                    i += run;
                }
            }
            continue;
        }
        if c == b'[' {
            text_depth += 1;
        } else if c == b']' && text_depth > 0 {
            text_depth -= 1;
            if b.get(i + 1) == Some(&b'(')
                && let Some(end) = line[i + 1..].find(')')
            {
                let to = i + 1 + end + 1;
                out.push_str(&line[i..to]);
                i = to;
                continue;
            }
        } else if c == b'<'
            && let Some(end) = line[i..].find('>')
            && line[i + 1..i + end].contains(':')
        {
            out.push_str(&line[i..i + end + 1]);
            i += end + 1;
            continue;
        }
        if text_depth == 0
            && let Some(n) = id_at(line, i)
        {
            let id = &line[i..i + n];
            out.push_str(&format!("[{id}]({SCHEME}{id})"));
            i += n;
            continue;
        }
        let ch = line[i..].chars().next().expect("i is on a char boundary");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// The length of a `t-<n>` starting at `i` on a word boundary, or `None`.
fn id_at(line: &str, i: usize) -> Option<usize> {
    let b = line.as_bytes();
    if b[i] != b't' || b.get(i + 1) != Some(&b'-') {
        return None;
    }
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '-' || c == '/';
    if line[..i].chars().next_back().is_some_and(word) {
        return None;
    }
    let digits = b[i + 2..].iter().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 || digits > 12 {
        return None;
    }
    let end = i + 2 + digits;
    if line[end..]
        .chars()
        .next()
        .is_some_and(|c| c.is_alphanumeric() || c == '_')
    {
        return None;
    }
    Some(2 + digits)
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
    fn an_id_inside_a_word_a_path_or_a_branch_is_left() {
        for s in [
            "yard/t-327",
            "pt-38",
            "t-38a",
            "t-",
            "t-x",
            "at-3",
            "t-38_x",
            "a-t-38",
        ] {
            assert_eq!(link(s), s, "{s}");
        }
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
