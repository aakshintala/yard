//! Link-aware folds for posts and server-cut channel excerpts.
//!
//! The thread has the whole post, so it can move a boundary past a link. A channel excerpt
//! does not have the rest: it must show an unfinished link's label without inventing a target.

use std::ops::Range;

use pulldown_cmark::{Event, Parser, Tag};

/// Source ranges which Markdown treats as links or code, including their markers.
fn ranges(src: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let mut links = Vec::new();
    let mut code = Vec::new();
    for (event, range) in Parser::new(src).into_offset_iter() {
        match event {
            Event::Start(Tag::Link { .. }) => links.push(range),
            Event::Start(Tag::CodeBlock(_)) | Event::Code(_) => code.push(range),
            _ => {}
        }
    }
    (links, code)
}

fn contains(ranges: &[Range<usize>], pos: usize) -> bool {
    ranges.iter().any(|r| r.start <= pos && pos < r.end)
}

fn url_start(src: &str) -> bool {
    src.get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
        || src
            .get(..7)
            .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
        || src.starts_with("www.")
}

/// A whole link crossing `end`, if any. Code and incomplete Markdown destinations are not links.
pub(super) fn extend(src: &str, end: usize) -> usize {
    let (links, code) = ranges(src);
    if let Some(link) = links.iter().find(|r| r.start < end && end < r.end) {
        return link.end;
    }
    for (i, _) in src.char_indices().take_while(|(i, _)| *i < end) {
        if contains(&code, i) || contains(&links, i) || !url_start(&src[i..]) {
            continue;
        }
        let before = &src[..i];
        if before
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
            || before.ends_with("](")
            || before.ends_with("](<")
            || before.ends_with('<')
        {
            continue;
        }
        let len = src[i..]
            .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '…'))
            .unwrap_or(src.len() - i);
        let finish = i + len;
        if end < finish {
            return finish;
        }
    }
    end
}

/// If the end of a cut excerpt is inside a bracket link, keep only its visible words.
pub(super) fn unfinished_label(src: &str) -> Option<String> {
    let (links, code) = ranges(src);
    for (i, c) in src.char_indices().rev() {
        if c != '[' || contains(&links, i) || contains(&code, i) || src[..i].ends_with('\\') {
            continue;
        }
        let tail = &src[i + 1..];
        if let Some((label, rest)) = tail.split_once(']') {
            // Complete links are already excluded by `ranges`: a parenthesis within the
            // destination does not close its outer delimiter.
            if rest.starts_with('(') {
                return Some(format!("{}{label}…", &src[..i]));
            }
            return None;
        }
        return Some(format!("{}{tail}…", &src[..i]));
    }
    None
}

/// A URL which reaches the excerpt boundary may have more bytes on the server.
pub(super) fn unfinished_url(src: &str) -> Option<&str> {
    let src = src.strip_suffix('…').unwrap_or(src);
    let (links, code) = ranges(src);
    let start = src.char_indices().rev().find_map(|(i, _)| {
        (url_start(&src[i..]) && !contains(&links, i) && !contains(&code, i)).then_some(i)
    })?;
    let url = &src[start..];
    (!url
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '<' | '>' | '"')))
    .then_some(url)
}

/// Mark only the trailing incomplete URL as non-pressable, even when an earlier URL is identical.
/// A private Markdown destination lets the renderer keep the visible text while refusing its link.
pub(super) fn protect_unfinished_url(src: &str) -> (String, Option<String>) {
    let Some(url) = unfinished_url(src) else {
        return (src.to_owned(), None);
    };
    let mut target = "yard-cut:unfinished".to_owned();
    while src.contains(&target) {
        target.push('x');
    }
    let mut label = String::new();
    for c in url.chars() {
        if c.is_ascii_punctuation() {
            label.push('\\');
        }
        label.push(c);
    }
    let end = src.strip_suffix('…').map_or(src.len(), str::len);
    let start = end - url.len();
    let shown = format!("{}[{label}]({target}){}", &src[..start], &src[end..]);
    (shown, Some(target))
}
