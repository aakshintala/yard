//! The bare `#<n>` check on a role's post and edit text. The app links a
//! `#<n>` as post `<n>` (app.md, Links in a post), so a number that names no
//! post opens a dead page; `yard post` and `yard edit` refuse it and write
//! nothing. Only a configured role's text is checked: the owner's and
//! `yardd`'s are not.
//!
//! Edit it for: which numbers the app reads as a post link, and the refusal's
//! words. A change to the app's link rules changes `bare_numbers` in step.

use super::*;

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
/// (app.md, Links in a post), in order and possibly repeated. Code spans,
/// code blocks, a link's own text and target, bare URLs, and a number after
/// `PR`, `issue` or `pull request` are not links.
pub(super) fn bare_numbers(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    let mut after_blank = true;
    let mut in_indented = false;
    for line in text.lines() {
        if let Some((mark, len)) = fence {
            if closes_fence(line, mark, len) {
                fence = None;
            }
            continue;
        }
        if let Some(open) = opens_fence(line) {
            fence = Some(open);
            in_indented = false;
            after_blank = false;
            continue;
        }
        if line.trim().is_empty() {
            after_blank = true;
            in_indented = false;
            continue;
        }
        let indented = line.starts_with("    ") || line.starts_with('\t');
        if indented && (after_blank || in_indented) {
            // An indented code block: it follows a blank line or another
            // line of one.
            in_indented = true;
            after_blank = false;
            continue;
        }
        in_indented = false;
        after_blank = false;
        scan_line(&line.chars().collect::<Vec<_>>(), &mut found);
    }
    found
}

/// The fence a line opens, its mark and length, if it opens one.
fn opens_fence(line: &str) -> Option<(char, usize)> {
    let trimmed = line.trim_start();
    let mark = trimmed.chars().next()?;
    if mark != '`' && mark != '~' {
        return None;
    }
    let len = trimmed.chars().take_while(|&c| c == mark).count();
    (len >= 3).then_some((mark, len))
}

/// Whether a line closes a fence of `len` marks of `mark` or more.
fn closes_fence(line: &str, mark: char, len: usize) -> bool {
    let trimmed = line.trim();
    let count = trimmed.chars().take_while(|&c| c == mark).count();
    count >= len && trimmed.chars().all(|c| c == mark)
}

/// Scan one line outside any code block, adding each bare number to `found`.
fn scan_line(chars: &[char], found: &mut Vec<String>) {
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '`' => {
                let run = run_len(chars, i, '`');
                i = match closing_run(chars, i + run, run) {
                    Some(close) => close + run,
                    None => i + run,
                };
            }
            '[' => match link_end(chars, i) {
                Some(end) => i = end + 1,
                None => i += 1,
            },
            'h' if starts_with(chars, i, "http://") || starts_with(chars, i, "https://") => {
                // A bare URL is not a link to a post: skip to its end.
                i += chars[i..].iter().take_while(|c| !c.is_whitespace()).count();
            }
            '#' => {
                let digits = chars[i + 1..]
                    .iter()
                    .take_while(|c| c.is_ascii_digit())
                    .count();
                let prev = i.checked_sub(1).map(|p| chars[p]);
                let excluded = prev.is_some_and(|c| c.is_alphanumeric() || "/#@.-".contains(c));
                if digits > 0 && !excluded && !names_a_kind(chars, i) {
                    found.push(chars[i + 1..i + 1 + digits].iter().collect());
                }
                i += 1 + digits;
            }
            _ => i += 1,
        }
    }
}

/// Whether the word before the `#` at `hash` is `PR` or `issue`, or the
/// two words `pull request`: a number after one of them is a GitHub
/// reference, not a post.
fn names_a_kind(chars: &[char], hash: usize) -> bool {
    let (word, start) = word_before(chars, hash);
    match word.as_str() {
        "pr" | "issue" => true,
        "request" => word_before(chars, start).0 == "pull",
        _ => false,
    }
}

/// The lowercased alphabetic word that ends before `end`, past any spaces,
/// and the index where it starts; empty when there is none.
fn word_before(chars: &[char], end: usize) -> (String, usize) {
    let mut stop = end;
    while stop > 0 && chars[stop - 1] == ' ' {
        stop -= 1;
    }
    let mut start = stop;
    while start > 0 && chars[start - 1].is_ascii_alphabetic() {
        start -= 1;
    }
    let word = chars[start..stop]
        .iter()
        .collect::<String>()
        .to_ascii_lowercase();
    (word, start)
}

/// How many of `mark` run from `at`.
fn run_len(chars: &[char], at: usize, mark: char) -> usize {
    chars[at..].iter().take_while(|&&c| c == mark).count()
}

/// The index where a backtick run of exactly `len` starts, at or after `from`.
fn closing_run(chars: &[char], from: usize, len: usize) -> Option<usize> {
    let mut i = from;
    while i < chars.len() {
        if chars[i] == '`' {
            let run = run_len(chars, i, '`');
            if run == len {
                return Some(i);
            }
            i += run;
        } else {
            i += 1;
        }
    }
    None
}

/// The index of the last character of a link that opens with `[` at `open`
/// and is followed by `(target)` or `[ref]`: its text and target are not
/// text the app links. None when the brackets are not a link.
fn link_end(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut close = None;
    for (j, &c) in chars.iter().enumerate().skip(open) {
        match c {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(j);
                    break;
                }
            }
            _ => {}
        }
    }
    let close = close?;
    let end_mark = match chars.get(close + 1)? {
        '(' => ')',
        '[' => ']',
        _ => return None,
    };
    chars[close + 2..]
        .iter()
        .position(|&c| c == end_mark)
        .map(|offset| close + 2 + offset)
}

/// Whether `chars` at `at` begins with `text`.
fn starts_with(chars: &[char], at: usize, text: &str) -> bool {
    let text: Vec<char> = text.chars().collect();
    chars.len() >= at + text.len() && chars[at..at + text.len()] == text[..]
}
