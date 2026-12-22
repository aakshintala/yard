//! The bare `#<n>` check on a role's post and edit text. The app links a
//! `#<n>` as post `<n>` (app.md, Links in a post), so a number that names no
//! post opens a dead page; `yard post` and `yard edit` refuse it and write
//! nothing. Only a configured role's text is checked: the owner's and
//! `yardd`'s are not.
//!
//! Edit it for: which numbers the app reads as a post link, and the refusal's
//! words. A change to the app's link rules changes `bare_numbers` in step.

use super::*;
use pulldown_cmark::{Event, Parser, Tag, TagEnd};

/// Refuse `text` when `sender` is a configured role and `text` holds a bare
/// `#<n>` that names no post in `store`.
pub(super) fn check(
    store: &Store,
    config: &Config,
    sender: &str,
    text: &str,
) -> Result<(), CliError> {
    if !config.role_names().contains(&sender) {
        return Ok(());
    }
    let mut missing: Vec<String> = Vec::new();
    for digits in bare_numbers(text) {
        if missing.contains(&digits) {
            continue;
        }
        let names_post = match digits.parse::<i64>() {
            Ok(id) => match store.post(id) {
                Ok(_) => true,
                Err(StoreError::NoPost(_)) => false,
                Err(error) => return Err(error.into()),
            },
            // Too large for any post id.
            Err(_) => false,
        };
        if !names_post {
            missing.push(digits);
        }
    }
    let Some(first) = missing.first() else {
        return Ok(());
    };
    let listed = missing
        .iter()
        .map(|digits| format!("#{digits}"))
        .collect::<Vec<_>>()
        .join(", ");
    Err(CliError::Usage(format!(
        "{listed} names no post, so it would link to a page reading \"No post\". \
         To name a GitHub issue or PR, write <owner>/<repo>#<n>, for example \
         owner/repo#{first}. Nothing was written."
    )))
}

/// The digits of each `#<n>` in `text` that the app links as a post
/// (app.md, Links in a post), in order and possibly repeated. The app reads
/// the Markdown source, and a `#<n>` is a link only in prose: outside code
/// spans and code blocks, a link's text and target, and a reference
/// definition. `prose` reads those as pulldown-cmark does, the parser the
/// app's Markdown uses.
pub(super) fn bare_numbers(text: &str) -> Vec<String> {
    let prose = prose(text);
    let mut found = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let ch = char_at(text, i);
        if !prose[i] {
            i += ch.len_utf8();
            continue;
        }
        if matches!(ch, 'h' | 'w') && word_start(text, i) && is_url(&text[i..]) {
            // A bare URL runs to a space or `<`; a fragment in it is not a link.
            let end = text[i..]
                .find(|c: char| c.is_whitespace() || c == '<')
                .unwrap_or(text.len() - i);
            i += end;
            continue;
        }
        if let Some(len) = github(text, i) {
            i += len;
            continue;
        }
        let digits = (ch == '#' && !after(text, i, "/#@.-"))
            .then(|| number(text, i + 1))
            .flatten();
        if let Some(n) = digits {
            let digits = &text[i + 1..i + 1 + n];
            // A number past u64 is no post the app links.
            if digits.parse::<u64>().is_ok() {
                found.push(digits.to_owned());
            }
            i += 1 + n;
            continue;
        }
        i += ch.len_utf8();
    }
    found
}

/// Whether each byte of `text` is prose: text outside a code span, a code
/// block, a link's text or target, and a reference definition (which
/// Markdown draws nowhere), or inline and block HTML, which the app reads as
/// text.
fn prose(text: &str) -> Vec<bool> {
    let mut mask = vec![false; text.len()];
    let mut hidden = 0usize;
    for (event, range) in Parser::new(text).into_offset_iter() {
        match event {
            Event::Start(Tag::Link { .. } | Tag::Image { .. } | Tag::CodeBlock(_)) => hidden += 1,
            Event::End(TagEnd::Link | TagEnd::Image | TagEnd::CodeBlock) => hidden -= 1,
            Event::Text(_) if hidden == 0 => mask[range].fill(true),
            Event::Html(_) | Event::InlineHtml(_) => mask[range].fill(true),
            _ => {}
        }
    }
    mask
}

/// The character at byte `i`, which is on a char boundary.
fn char_at(text: &str, i: usize) -> char {
    text[i..].chars().next().unwrap_or_default()
}

/// The length of a GitHub reference at `i` (the app's `github`): `PR #<n>`,
/// `pull request #<n>` or `issue #<n>`, each also with `<owner>/<repo>`
/// before the `#`, or `<owner>/<repo>#<n>` alone. The app reads these as
/// GitHub links, so the number after `#` is not a post, a repo or not.
fn github(p: &str, i: usize) -> Option<usize> {
    if !word_start(p, i) {
        return None;
    }
    let word = ["pull request ", "pr ", "issue "].into_iter().find(|w| {
        p.as_bytes()[i..]
            .get(..w.len())
            .is_some_and(|b| b.eq_ignore_ascii_case(w.as_bytes()))
    });
    let Some(word) = word else {
        let (r, n) = repo_number(p, i)?;
        return Some(r + 1 + n);
    };
    let at = i + word.len();
    let (r, n) = if p[at..].starts_with('#') {
        (0, number(p, at + 1)?)
    } else {
        repo_number(p, at)?
    };
    Some(at + r + 1 + n - i)
}

/// A `<owner>/<repo>#<n>` from `i`: the repo's length and the number's.
fn repo_number(p: &str, i: usize) -> Option<(usize, usize)> {
    if after(p, i, "/._-") {
        return None;
    }
    let hash = i + p[i..].find(|c: char| !(c.is_ascii_alphanumeric() || "-_./".contains(c)))?;
    if p.as_bytes()[hash] != b'#' || !is_repo(&p[i..hash]) {
        return None;
    }
    Some((hash - i, number(p, hash + 1)?))
}

/// Whether `r` is written `<owner>/<name>`, as GitHub names a repo.
fn is_repo(r: &str) -> bool {
    let ok = |s: &str, more: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || more.contains(c))
    };
    r.split_once('/')
        .is_some_and(|(o, n)| ok(o, "-") && ok(n, "-_.") && !n.starts_with('.'))
}

/// Whether a bare URL the app skips starts at the text: `http://`,
/// `https://` or `www.`.
fn is_url(s: &str) -> bool {
    ["http://", "https://", "www."]
        .iter()
        .any(|p| s.starts_with(p))
}

/// Whether the character before `i` is a letter, a digit, or one of `also`.
fn after(p: &str, i: usize, also: &str) -> bool {
    p[..i]
        .chars()
        .next_back()
        .is_some_and(|c| c.is_alphanumeric() || also.contains(c))
}

/// Whether a word starts at `i`: no letter, digit or `_` before it.
fn word_start(p: &str, i: usize) -> bool {
    !p[..i]
        .chars()
        .next_back()
        .is_some_and(|c| c.is_alphanumeric() || c == '_')
}

/// Whether a word ends at `end`: no letter, digit or `_` after it.
fn word_end(p: &str, end: usize) -> bool {
    !p[end..]
        .chars()
        .next()
        .is_some_and(|c| c.is_alphanumeric() || c == '_')
}

/// The length of the digits from `from` that end a word, or `None`.
fn number(p: &str, from: usize) -> Option<usize> {
    let n = p.as_bytes()[from..]
        .iter()
        .take_while(|c| c.is_ascii_digit())
        .count();
    (n > 0 && word_end(p, from + n)).then_some(n)
}
