//! The Mac box's rich text (app.md, The box on the Mac): the marks and blocks it keeps, the
//! Markdown it is kept and sent as and read back from, what typing converts, and its keys.
//!
//! The Markdown is line based, one line of the box to one line of Markdown, so reading back what
//! was written gives the same box. A plain edit (the iPhone's box) is its own Markdown: its text
//! is sent as typed.

use rune::{Block, Key, KeyEvent, Mark, MarkRange, TextEdit};

use super::display_names::{self, Display, Typed};

/// `edit` with the marks and blocks the box offers: no underline, colour, headings or rules.
pub(crate) fn rich(edit: TextEdit) -> TextEdit {
    edit.rich()
        .allow_marks([
            Mark::Bold,
            Mark::Italic,
            Mark::Strike,
            Mark::Code,
            Mark::Link(String::new()),
        ])
        .allow_blocks([
            Block::Bullet(0),
            Block::Numbered(0),
            Block::Quote,
            Block::Code,
        ])
}

/// Makes `edit` rich unless the box is the iPhone's, keeping its text and caret.
pub(crate) fn ensure(edit: &mut TextEdit, phone: bool) {
    if !phone && !edit.is_rich() {
        *edit = rich(std::mem::take(edit));
    }
}

/// A draft kept as Markdown, read back for this device: rich on the Mac, as written on iPhone.
pub(crate) fn restore(md: &str, roles: &[String], phone: bool) -> TextEdit {
    if phone {
        let mut e = TextEdit::new(md);
        e.set_caret(md.len());
        e
    } else {
        from_markdown(md, roles)
    }
}

/// Where the box's pills stand: the byte range in its text and the role each names. A draft is
/// kept as Markdown, where a pill and a pasted `@role` read the same, so the pills are kept
/// beside it (app.md, The box on the Mac).
pub(crate) fn pills(edit: &TextEdit) -> Vec<(usize, usize, String)> {
    let marks = if edit.is_rich() { edit.marks() } else { &[] };
    marks
        .iter()
        .filter_map(|m| match &m.mark {
            Mark::Pill(id) => Some((m.start, m.end, id.clone())),
            _ => None,
        })
        .collect()
}

/// [`restore`] with no `@name` a pill, then a pill where `pills` kept one and the text still
/// names that role. A name pasted as text tags nobody, and a pick keeps its tag with no nav.
pub(crate) fn restore_pills(md: &str, phone: bool, pills: &[(usize, usize, String)]) -> TextEdit {
    let mut edit = restore(md, &[], phone);
    if phone || pills.is_empty() {
        return edit;
    }
    // The Markdown writes a pill as `@<id>`, and the box as the role's name of now: what
    // follows a pill has moved by the difference from the label it was kept with.
    let mut moved = 0isize;
    for (a, b, id) in pills {
        let Some(at) = a.checked_add_signed(moved) else {
            continue;
        };
        let skill = id.starts_with('/');
        let written = pill_text(id);
        if !edit.text.get(at..).is_some_and(|t| t.starts_with(&written)) {
            continue;
        }
        let label = display_names::shown(id)
            .filter(|_| !skill)
            .map_or_else(|| written.clone(), |n| format!("@{n}"));
        moved += label.len() as isize - (b - a) as isize;
        edit.replace_with_pill(at..at + written.len(), id.clone(), &label);
    }
    edit.set_caret(edit.text.len());
    edit.clear_history();
    edit
}

/// What the text sent holds for the pill `id`: a skill's is its `/<name>` already, a role's its id.
fn pill_text(id: &str) -> String {
    match id.starts_with('/') {
        true => id.to_owned(),
        false => format!("@{id}"),
    }
}

fn block_at(edit: &TextEdit, i: usize) -> Block {
    edit.blocks().get(i).copied().unwrap_or(Block::Paragraph)
}

fn listish(b: Block) -> bool {
    b.is_list() || b == Block::Quote
}

/// The roles the box's pills name, once each, in the order they stand: the tags a reply is sent
/// with (console-api.md: a tag comes from a pick, never from a name in the text).
pub(crate) fn tags(edit: &TextEdit) -> Vec<String> {
    let mut out = pill_ids(edit);
    out.retain(|id| !id.starts_with('/'));
    out
}

/// The skills the box's pills name, once each, in the order they stand.
pub(crate) fn skills(edit: &TextEdit) -> Vec<String> {
    pill_ids(edit)
        .iter()
        .filter_map(|id| id.strip_prefix('/').map(str::to_owned))
        .collect()
}

fn pill_ids(edit: &TextEdit) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (_, _, id) in pills(edit) {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// The Markdown the box holds: `**`, `_`, `~~`, `[text](url)`, `- `, `1. `, `> `, backticks, a
/// fence and `@role`. Markdown characters typed as plain text are escaped; code is not.
pub(crate) fn to_markdown(edit: &TextEdit) -> String {
    if !edit.is_rich() {
        return edit.text.clone();
    }
    let text = &edit.text;
    let spans = line_spans(text);
    let mut out: Vec<String> = Vec::new();
    let mut counts = [0usize; 4];
    let mut i = 0;
    while i < spans.len() {
        let b = block_at(edit, i);
        if b == Block::Code {
            let start = i;
            while i < spans.len() && block_at(edit, i) == Block::Code {
                i += 1;
            }
            let code: Vec<&str> = spans[start..i].iter().map(|&(s, e)| &text[s..e]).collect();
            // A fence longer than any line of backticks in the code, so none of them closes it.
            let run = code
                .iter()
                .map(|l| l.trim())
                .filter(|l| l.chars().all(|c| c == '`'))
                .map(str::len)
                .max()
                .unwrap_or(0);
            let fence = "`".repeat((run + 1).max(3));
            out.push(fence.clone());
            out.extend(code.into_iter().map(str::to_owned));
            out.push(fence);
            continue;
        }
        let (s, e) = spans[i];
        let body = inline(text, s, e, edit.marks());
        let line = match b {
            Block::Bullet(l) => {
                counts[l as usize..].fill(0);
                format!("{}- {body}", "    ".repeat(l as usize))
            }
            Block::Numbered(l) => {
                let l = l as usize;
                counts[l] += 1;
                counts[l + 1..].fill(0);
                format!("{}{}. {body}", "    ".repeat(l), counts[l])
            }
            Block::Quote => {
                counts.fill(0);
                format!("> {body}")
            }
            _ => {
                counts.fill(0);
                body
            }
        };
        out.push(line);
        // A paragraph right after a list or quote would continue it: a blank line ends it.
        if listish(b) && i + 1 < spans.len() && block_at(edit, i + 1) == Block::Paragraph {
            out.push(String::new());
        }
        i += 1;
    }
    out.join("\n")
}

fn line_spans(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, c) in text.char_indices() {
        if c == '\n' {
            out.push((start, i));
            start = i + 1;
        }
    }
    out.push((start, text.len()));
    out
}

fn rank(m: &Mark) -> u8 {
    match m {
        Mark::Link(_) => 0,
        Mark::Bold => 1,
        Mark::Italic => 2,
        Mark::Strike => 3,
        Mark::Code => 4,
        _ => 5,
    }
}

/// One line's text `s..e` with its marks as Markdown.
fn inline(text: &str, s: usize, e: usize, marks: &[MarkRange]) -> String {
    let mut ranges: Vec<(usize, usize, Mark)> = Vec::new();
    for m in marks {
        let (mut a, mut b) = (m.start.max(s), m.end.min(e));
        if a >= b {
            continue;
        }
        match &m.mark {
            Mark::Bold | Mark::Italic | Mark::Strike => {
                // A delimiter beside a space does not open or close: the space stays outside.
                let inner = &text[a..b];
                a += inner.len() - inner.trim_start().len();
                b -= inner.len() - inner.trim_end().len();
                if a >= b {
                    continue;
                }
            }
            Mark::Code | Mark::Link(_) | Mark::Pill(_) => {}
            _ => continue,
        }
        ranges.push((a, b, m.mark.clone()));
    }
    let mut cuts: Vec<usize> = vec![s, e];
    for (a, b, _) in &ranges {
        cuts.push(*a);
        cuts.push(*b);
    }
    cuts.sort_unstable();
    cuts.dedup();
    // Each open mark: the mark, its closing text, and where its text starts in `out`.
    let mut stack: Vec<(Mark, String, usize)> = Vec::new();
    let mut out = String::new();
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let mut want: Vec<&(usize, usize, Mark)> = ranges
            .iter()
            .filter(|(x, y, m)| *x <= a && b <= *y && !matches!(m, Mark::Pill(_)))
            .collect();
        want.sort_by_key(|(_, _, m)| rank(m));
        want.dedup_by(|x, y| x.2 == y.2);
        let wanted = |m: &Mark| want.iter().any(|(_, _, w)| w == m);
        let opens = want
            .iter()
            .any(|(_, _, m)| !stack.iter().any(|(s, _, _)| s == m));
        let mut keep = stack
            .iter()
            .position(|(m, _, _)| !wanted(m))
            .unwrap_or(stack.len());
        // Nothing opens inside code: code closes first and opens again after.
        if opens && let Some(c) = stack.iter().position(|(m, _, _)| *m == Mark::Code) {
            keep = keep.min(c);
        }
        while stack.len() > keep {
            close(&mut out, stack.pop());
        }
        for (x, y, m) in want {
            if stack.iter().any(|(s, _, _)| s == m) {
                continue;
            }
            let shut = match m {
                Mark::Link(url) => {
                    out.push('[');
                    let url = url
                        .replace(' ', "%20")
                        .replace('(', "%28")
                        .replace(')', "%29");
                    format!("]({url})")
                }
                Mark::Bold => {
                    out.push_str("**");
                    "**".into()
                }
                Mark::Italic => {
                    // `_` inside a word is a letter, so italic there is `*`.
                    let inword = text[..*x]
                        .chars()
                        .next_back()
                        .is_some_and(char::is_alphanumeric)
                        || text[*y..].chars().next().is_some_and(char::is_alphanumeric);
                    let d = if inword { "*" } else { "_" };
                    out.push_str(d);
                    d.into()
                }
                Mark::Strike => {
                    out.push_str("~~");
                    "~~".into()
                }
                _ => String::new(),
            };
            stack.push((m.clone(), shut, out.len()));
        }
        let seg = &text[a..b];
        // A pill is written as the role's id, once, whatever name the box shows.
        if let Some((x, _, Mark::Pill(id))) = ranges
            .iter()
            .find(|(x, y, m)| *x <= a && b <= *y && matches!(m, Mark::Pill(_)))
        {
            if *x == a {
                out.push_str(&pill_text(id));
            }
        } else if stack.iter().any(|(m, _, _)| *m == Mark::Code) {
            out.push_str(seg);
        } else {
            let before = text[..a].chars().next_back();
            let after = text[b..].chars().next();
            out.push_str(&escape(seg, before, after, a == s));
        }
    }
    while !stack.is_empty() {
        close(&mut out, stack.pop());
    }
    out
}

/// Writes the end of an open mark; code is fenced here, once its text is known.
fn close(out: &mut String, open: Option<(Mark, String, usize)>) {
    let Some((mark, shut, at)) = open else {
        return;
    };
    if mark != Mark::Code {
        out.push_str(&shut);
        return;
    }
    let body = out.split_off(at);
    let run = body.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(run + 1);
    let pad = body.starts_with('`')
        || body.ends_with('`')
        || (body.starts_with(' ') && body.ends_with(' ') && !body.trim().is_empty());
    let pad = if pad { " " } else { "" };
    out.push_str(&format!("{fence}{pad}{body}{pad}{fence}"));
}

/// Plain text with the characters Markdown would read escaped; `start` when it opens a line.
fn escape(seg: &str, before: Option<char>, after: Option<char>, start: bool) -> String {
    let mut out = String::with_capacity(seg.len());
    let chars: Vec<char> = seg.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        let prev = if i == 0 { before } else { Some(chars[i - 1]) };
        let next = chars.get(i + 1).copied().or(after);
        let intraword =
            prev.is_some_and(char::is_alphanumeric) && next.is_some_and(char::is_alphanumeric);
        // `&copy;` and `&#169;` are one character to Markdown.
        let entity = c == '&' && {
            let mut name = chars[i + 1..].iter().skip_while(|&&n| n == '#');
            let n = name.clone().take_while(|n| n.is_alphanumeric()).count();
            n > 0 && name.nth(n) == Some(&';')
        };
        match c {
            '\\' | '*' | '~' | '`' | '[' | ']' => out.push('\\'),
            '_' if !intraword => out.push('\\'),
            '&' if entity => out.push('\\'),
            // `<https://x>` is a link, and `<b>` a tag, to Markdown.
            '<' if next.is_some_and(|n| n.is_alphabetic() || matches!(n, '/' | '!' | '?')) => {
                out.push('\\')
            }
            _ => {}
        }
        out.push(c);
    }
    if !start {
        return out;
    }
    // What would make the line a quote, heading or list item.
    let lead = out.len() - out.trim_start_matches(' ').len();
    let rest = &out[lead..];
    let spaced = |n: usize| rest[n..].is_empty() || rest[n..].starts_with(' ');
    // A line of only `-` or `=` is a heading underline under a text line, and `---` a rule.
    let rule = rest
        .chars()
        .next()
        .is_some_and(|c| (c == '-' || c == '=') && rest.trim_end().chars().all(|d| d == c));
    if rest.starts_with('>')
        || (rest.starts_with('#') && (spaced(1) || rest[1..].starts_with('#')))
        || ((rest.starts_with('-') || rest.starts_with('+')) && spaced(1))
        || rule
    {
        out.insert(lead, '\\');
    } else {
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if digits > 0 && rest[digits..].starts_with('.') && spaced(digits + 1) {
            out.insert(lead + digits, '\\');
        }
    }
    // Four spaces open a code block, and no backslash escapes a space: the first is `&#x20;`.
    if out.starts_with("    ") {
        out.replace_range(..1, "&#x20;");
    }
    out
}

/// The length of the fence a line opens a code block with: three backticks or more, then
/// nothing with a backtick in it.
fn fence_len(line: &str) -> Option<usize> {
    let n = line.len() - line.trim_start_matches('`').len();
    (n >= 3 && !line[n..].contains('`')).then_some(n)
}

fn fence(line: &str) -> bool {
    fence_len(line).is_some()
}

/// Whether `line` ends a code block opened with `n` backticks: up to three spaces, then at least
/// `n` backticks and nothing else.
fn closes(line: &str, n: usize) -> bool {
    let line = line.trim_end();
    let lead = line.len() - line.trim_start_matches(' ').len();
    let rest = &line[lead..];
    lead <= 3 && rest.len() >= n && rest.chars().all(|c| c == '`')
}

/// The block a Markdown line is and the rest of it.
fn classify(line: &str) -> (Block, &str) {
    if let Some(rest) = line.strip_prefix("> ") {
        return (Block::Quote, rest);
    }
    if line == ">" {
        return (Block::Quote, "");
    }
    let spaces = line.len() - line.trim_start_matches(' ').len();
    let level = (spaces / 4).min(3) as u8;
    let rest = &line[spaces..];
    for bullet in ["- ", "* ", "+ "] {
        if let Some(r) = rest.strip_prefix(bullet) {
            return (Block::Bullet(level), r);
        }
    }
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits > 0
        && let Some(r) = rest[digits..].strip_prefix(". ")
    {
        return (Block::Numbered(level), r);
    }
    (Block::Paragraph, line)
}

/// The level of a list item indented by `spaces`, given the items above it (`open`: indent and
/// level, kept up to date): level with an item of its own indent, one under the nearest that
/// is indented less, so `- a` and `  - b` nest as `- a` and `    - b` do. The box writes four
/// spaces a level, which is never read as less than that.
fn nesting(open: &mut Vec<(usize, u8)>, spaces: usize) -> u8 {
    while open.last().is_some_and(|&(n, _)| n > spaces) {
        open.pop();
    }
    let level = match open.last() {
        Some(&(n, l)) if n == spaces => l,
        Some(&(_, l)) => (l + 1).max((spaces / 4).min(3) as u8),
        None => (spaces / 4).min(3) as u8,
    }
    .min(3);
    open.retain(|&(n, _)| n != spaces);
    open.push((spaces, level));
    level
}

/// A box holding `md`, read as [`to_markdown`] writes it; `@name` is a pill for each role named.
pub(crate) fn from_markdown(md: &str, roles: &[String]) -> TextEdit {
    let lines: Vec<&str> = md.split('\n').collect();
    let mut text = String::new();
    let mut marks: Vec<MarkRange> = Vec::new();
    let mut blocks: Vec<Block> = Vec::new();
    let mut push = |line: &str, ms: Vec<MarkRange>, b: Block| {
        if !blocks.is_empty() {
            text.push('\n');
        }
        let at = text.len();
        text.push_str(line);
        marks.extend(
            ms.into_iter()
                .map(|m| MarkRange::new(m.start + at..m.end + at, m.mark)),
        );
        blocks.push(b);
    };
    let mut i = 0;
    let mut after_list = false;
    // The indents of the open list items, with the level each one is.
    let mut indents: Vec<(usize, u8)> = Vec::new();
    while i < lines.len() {
        let l = lines[i];
        if let Some(n) = fence_len(l) {
            indents.clear();
            i += 1;
            while i < lines.len() && !closes(lines[i], n) {
                push(lines[i], Vec::new(), Block::Code);
                i += 1;
            }
            i += 1;
            after_list = false;
            continue;
        }
        // The blank line written after a list or quote to end it, or one between two items,
        // which the box holds as one list.
        if l.is_empty() && after_list && lines.get(i + 1).is_some_and(|n| !fence(n)) {
            i += 1;
            after_list = false;
            continue;
        }
        let (b, rest) = classify(l);
        let b = match b {
            Block::Bullet(_) | Block::Numbered(_) => {
                let level = nesting(&mut indents, l.len() - l.trim_start_matches(' ').len());
                match b {
                    Block::Bullet(_) => Block::Bullet(level),
                    _ => Block::Numbered(level),
                }
            }
            _ => {
                indents.clear();
                b
            }
        };
        let (t, ms) = parse_inline(rest, roles);
        push(&t, ms, b);
        after_list = listish(b);
        i += 1;
    }
    if blocks.is_empty() {
        blocks.push(Block::Paragraph);
    }
    rich(TextEdit::from_parts(text, marks, blocks))
}

enum Tok {
    Text(String, Vec<MarkRange>),
    Delim {
        lit: String,
        ch: char,
        open: bool,
        close: bool,
    },
}

fn delim_mark(ch: char, n: usize) -> Option<Mark> {
    match (ch, n) {
        ('*' | '_', 1) => Some(Mark::Italic),
        ('*' | '_', 2) => Some(Mark::Bold),
        ('~', 2) => Some(Mark::Strike),
        _ => None,
    }
}

pub(super) fn name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '-' || c == '_'
}

/// Whether a `@` after `c` is no mention: the thread reads `@role` only where no letter, digit,
/// `_` or `.` comes before it (`me@host`, `a.@b`), so the box makes no pill there.
pub(super) fn joins_name(c: char) -> bool {
    name_char(c) || c == '.'
}

/// One line of inline Markdown: its text and marks.
fn parse_inline(s: &str, roles: &[String]) -> (String, Vec<MarkRange>) {
    let mut toks: Vec<Tok> = Vec::new();
    let plain = |toks: &mut Vec<Tok>, t: &str| match toks.last_mut() {
        Some(Tok::Text(x, m)) if m.is_empty() => x.push_str(t),
        _ => toks.push(Tok::Text(t.to_owned(), Vec::new())),
    };
    let mut i = 0;
    while i < s.len() {
        let c = s[i..].chars().next().unwrap_or(' ');
        let prev = s[..i].chars().next_back();
        match c {
            '\\' if s[i + 1..]
                .chars()
                .next()
                .is_some_and(|n| n.is_ascii_punctuation()) =>
            {
                plain(&mut toks, &s[i + 1..i + 2]);
                i += 2;
            }
            '&' if s[i..].starts_with("&#x20;") => {
                plain(&mut toks, " ");
                i += 6;
            }
            '`' => {
                let n = s[i..].len() - s[i..].trim_start_matches('`').len();
                let body = i + n;
                match find_run(s, body, n) {
                    Some(end) => {
                        let mut code = &s[body..end];
                        if code.len() >= 2
                            && code.starts_with(' ')
                            && code.ends_with(' ')
                            && !code.trim().is_empty()
                        {
                            code = &code[1..code.len() - 1];
                        }
                        let m = vec![MarkRange::new(0..code.len(), Mark::Code)];
                        toks.push(Tok::Text(code.to_owned(), m));
                        i = end + n;
                    }
                    None => {
                        plain(&mut toks, &s[i..body]);
                        i = body;
                    }
                }
            }
            '[' => match link(s, i) {
                Some((inner, url, end)) => {
                    let (t, mut m) = parse_inline(inner, roles);
                    if !t.is_empty() {
                        m.push(MarkRange::new(0..t.len(), Mark::Link(url)));
                    }
                    toks.push(Tok::Text(t, m));
                    i = end;
                }
                None => {
                    plain(&mut toks, "[");
                    i += 1;
                }
            },
            '*' | '_' | '~' => {
                let n = s[i..].len() - s[i..].trim_start_matches(c).len();
                let next = s[i + n..].chars().next();
                let mut open = next.is_some_and(|x| !x.is_whitespace());
                let mut close = prev.is_some_and(|x| !x.is_whitespace());
                if c == '_' {
                    open &= !prev.is_some_and(char::is_alphanumeric);
                    close &= !next.is_some_and(char::is_alphanumeric);
                }
                toks.push(Tok::Delim {
                    lit: s[i..i + n].to_owned(),
                    ch: c,
                    open,
                    close,
                });
                i += n;
            }
            '@' if !prev.is_some_and(name_char) => {
                let name_len = s[i + 1..].len() - s[i + 1..].trim_start_matches(name_char).len();
                let name = &s[i + 1..i + 1 + name_len];
                if !name.is_empty() && roles.iter().any(|r| r == name) {
                    let label = format!("@{name}");
                    let m = vec![MarkRange::new(0..label.len(), Mark::Pill(name.to_owned()))];
                    toks.push(Tok::Text(label, m));
                    i += 1 + name_len;
                } else {
                    plain(&mut toks, "@");
                    i += 1;
                }
            }
            _ => {
                plain(&mut toks, &s[i..i + c.len_utf8()]);
                i += c.len_utf8();
            }
        }
    }
    // Pair each closer with the nearest opener of the same run; what lies between unpaired
    // stays as written.
    let mut pairs: Vec<(usize, usize, Mark)> = Vec::new();
    let mut paired = vec![false; toks.len()];
    let mut stack: Vec<usize> = Vec::new();
    for (k, t) in toks.iter().enumerate() {
        let Tok::Delim {
            lit,
            ch,
            open,
            close,
        } = t
        else {
            continue;
        };
        let Some(mark) = delim_mark(*ch, lit.len()) else {
            continue;
        };
        let opener = close
            .then(|| {
                stack.iter().rposition(|&o| {
                    matches!(&toks[o], Tok::Delim { lit: l, ch: c, .. } if c == ch && l.len() == lit.len())
                })
            })
            .flatten();
        if let Some(p) = opener {
            pairs.push((stack[p], k, mark));
            paired[stack[p]] = true;
            paired[k] = true;
            stack.truncate(p);
        } else if *open {
            stack.push(k);
        }
    }
    let mut out = String::new();
    let mut marks = Vec::new();
    let mut at = vec![0usize; toks.len()];
    for (k, t) in toks.into_iter().enumerate() {
        at[k] = out.len();
        match t {
            Tok::Text(x, ms) => {
                let base = out.len();
                out.push_str(&x);
                marks.extend(
                    ms.into_iter()
                        .map(|m| MarkRange::new(m.start + base..m.end + base, m.mark)),
                );
            }
            Tok::Delim { lit, .. } if !paired[k] => out.push_str(&lit),
            Tok::Delim { .. } => {}
        }
    }
    for (o, c, mark) in pairs {
        if at[o] < at[c] {
            marks.push(MarkRange::new(at[o]..at[c], mark));
        }
    }
    (out, marks)
}

/// Where a run of exactly `n` backticks starts at or after `from`.
fn find_run(s: &str, from: usize, n: usize) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = from;
    while i < b.len() {
        if b[i] == b'`' {
            let run = b[i..].iter().take_while(|&&x| x == b'`').count();
            if run == n {
                return Some(i);
            }
            i += run;
        } else {
            i += 1;
        }
    }
    None
}

/// `[text](url)` at `i`: its text, its url and where it ends.
fn link(s: &str, i: usize) -> Option<(&str, String, usize)> {
    let b = s.as_bytes();
    let mut depth = 0;
    let mut j = i;
    let close = loop {
        match b.get(j)? {
            b'\\' => j += 1,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    break j;
                }
            }
            _ => {}
        }
        j += 1;
    };
    let rest = s.get(close + 1..)?.strip_prefix('(')?;
    // The url ends at the `)` that closes the `(` it follows: a pair inside it is part of it.
    let mut depth = 0usize;
    let end = rest.bytes().position(|c| match c {
        b'(' => {
            depth += 1;
            false
        }
        b')' if depth == 0 => true,
        b')' => {
            depth -= 1;
            false
        }
        _ => false,
    })?;
    let url = &rest[..end];
    if url.contains(char::is_whitespace) {
        return None;
    }
    Some((&s[i + 1..close], url.to_owned(), close + 2 + end + 1))
}

/// Converts what was just typed (app.md, The box on the Mac): a closing `**`, `_`, `~~` or `` ` ``
/// marks the text since its opener, `- `, `1. ` or `> ` at a line's start makes a list item or
/// quote, three backticks start a code block, and `@` and a role's id or display name a pill
/// when the role is one of `roles` and the name is over ([`display_names::typed`]). Each is one undo step after the typing, so Command-Z right after keeps the
/// characters typed. `before` is the text before the edit; anything but one character typed at
/// the caret converts nothing. `at` is where the `@` of the role list typed in this box stands: a
/// name that did not grow from it (pasted, or restored with the draft) is text, not a pill.
/// Returns whether it converted.
pub(crate) fn typed(
    edit: &mut TextEdit,
    before: &str,
    roles: &[String],
    names: &Display,
    at: Option<usize>,
) -> bool {
    let (a, b) = edit.range();
    let t = &edit.text;
    if a != b || t.len() <= before.len() || !edit.is_rich() || edit.history_len().1 > 0 {
        return false;
    }
    let p = a;
    let Some(c) = t[..p].chars().next_back() else {
        return false;
    };
    let from = p - c.len_utf8();
    if t.len() - before.len() != c.len_utf8()
        || t[..from] != before[..from]
        || t[p..] != before[from..]
        || edit.active_block() == Block::Code
    {
        return false;
    }
    let ls = edit.line_range(edit.line_of_byte(p)).start;
    let line = t[ls..p].to_owned();
    if let Some(block) = super::lines::typed_mark(edit.active_block(), &line) {
        edit.break_history_group();
        edit.undo_group(|e| {
            e.set_selection(ls, p);
            e.insert("");
            e.set_block(block);
            // Inside the group, so the recorded after-state has no soft break and a redo
            // keeps the item its own line.
            super::lines::own_line(e);
        });
        return true;
    }
    if at.is_some_and(|at| at >= ls && pill(edit, at, p, roles, names, false)) {
        return true;
    }
    if edit.has_mark(&Mark::Code) {
        return false;
    }
    for (d, mark) in [
        ("**", Mark::Bold),
        ("~~", Mark::Strike),
        ("_", Mark::Italic),
        ("`", Mark::Code),
    ] {
        if let Some(open) = opener(&line, d, &edit.text[p..]) {
            let (open, close) = (ls + open, p - d.len());
            let end = close - d.len();
            if edit.pills().any(|(r, _)| r.start < close && open < r.end) {
                return false;
            }
            edit.break_history_group();
            edit.undo_group(|e| {
                e.set_selection(close, p);
                e.insert("");
                e.set_selection(open, open + d.len());
                e.insert("");
                e.set_selection(open, end);
                e.set_mark(mark.clone());
                e.set_caret(end);
                e.remove_mark(&mark);
            });
            return true;
        }
    }
    false
}

/// Where the opener of the `d` that `line` ends with stands, if what it encloses may be marked.
fn opener(line: &str, d: &str, after: &str) -> Option<usize> {
    let body = line.strip_suffix(d)?;
    let ch = d.chars().next()?;
    // `***` or `__` closing is not the delimiter typed.
    if body.ends_with(ch) {
        return None;
    }
    let o = body.rfind(d)?;
    let inner = &body[o + d.len()..];
    let before = body[..o].chars().next_back();
    if inner.is_empty()
        || inner.starts_with(char::is_whitespace)
        || inner.ends_with(char::is_whitespace)
        || before == Some(ch)
    {
        return None;
    }
    if d == "_"
        && (before.is_some_and(char::is_alphanumeric)
            || after.chars().next().is_some_and(char::is_alphanumeric))
    {
        return None;
    }
    Some(o)
}

/// Whether a name at the `@` at `at` of the Mac's box is a mention: not after a letter,
/// and not in code or a link.
pub(super) fn name_counts(edit: &TextEdit, at: usize) -> bool {
    !edit.text[..at].chars().next_back().is_some_and(joins_name)
        && block_at(edit, edit.line_of_byte(at)) != Block::Code
        && !edit
            .marks()
            .iter()
            .any(|m| matches!(m.mark, Mark::Code | Mark::Link(_)) && m.start <= at && at < m.end)
}

/// What the box sends: its Markdown, where a pill is the role's id. A plain box (the iPhone's)
/// keeps a display name as it was typed, so the send writes the id there (D-1448-1).
pub(super) fn sendable(edit: &TextEdit, roles: &[String], names: &Display) -> String {
    let words = to_markdown(edit);
    match edit.is_rich() {
        true => words,
        false => super::links::mentions_to_ids(&words, roles, names),
    }
}

/// The role named after the `@` at `at`, when the caret has left its name or it is being
/// sent: the longest name or id there becomes a pill. Returns whether one did.
pub(super) fn settle(edit: &mut TextEdit, at: usize, roles: &[String], names: &Display) -> bool {
    if !edit.is_rich() || at >= edit.text.len() {
        return false;
    }
    let end = edit.line_range(edit.line_of_byte(at)).end;
    pill(edit, at, end, roles, names, true)
}

/// Makes the pill of the role named by the text from the `@` at `at` to `to`, if it names one
/// by now (`ended` when no more is coming). The caret stays where it was in the text.
fn pill(
    edit: &mut TextEdit,
    at: usize,
    to: usize,
    roles: &[String],
    names: &Display,
    ended: bool,
) -> bool {
    let Some(word) = edit.text.get(at..to).and_then(|w| w.strip_prefix('@')) else {
        return false;
    };
    // Not after a letter, and code is sent as it stands (D-1448-1).
    if !name_counts(edit, at) {
        return false;
    }
    let Typed::Role(m) = display_names::typed(word, roles, names, true, ended) else {
        return false;
    };
    let range = at..at + 1 + m.len;
    if edit
        .pills()
        .any(|(r, _)| r.start < range.end && range.start < r.end)
    {
        return false;
    }
    let label = display_names::mention(m.id, names);
    let caret = edit.range().0;
    let caret = match caret >= range.end {
        true => caret - range.len() + label.len(),
        false => caret.min(at),
    };
    edit.replace_with_pill(range, m.id.to_owned(), &label);
    edit.set_caret(caret);
    true
}

/// Makes the pill `/<name>` of the skill written at `at`. The caret stays where it was in the
/// text.
pub(super) fn skill_pill(edit: &mut TextEdit, at: usize, name: &str) {
    let label = format!("/{name}");
    let range = at..at + label.len();
    if edit
        .pills()
        .any(|(r, _)| r.start < range.end && range.start < r.end)
    {
        return;
    }
    let caret = edit.range().0;
    edit.replace_with_pill(range, label.clone(), &label);
    edit.set_caret(caret);
}

/// Where Tab goes from the box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tab {
    /// The box takes it: a list item indents or outdents, a code block gets a tab.
    Edit,
    /// Focus moves on, to Send.
    Forward,
    /// Focus moves back, through the controls.
    Back,
}

/// What Tab or Shift-Tab does in `edit`, `None` for another key.
pub(crate) fn tab(edit: &TextEdit, ev: &KeyEvent) -> Option<Tab> {
    let m = ev.mods;
    if ev.key != Key::Tab || m.cmd || m.alt || m.ctrl {
        return None;
    }
    let code = edit.active_block() == Block::Code && !m.shift;
    Some(if code || edit.selection_in_list() {
        Tab::Edit
    } else if m.shift {
        Tab::Back
    } else {
        Tab::Forward
    })
}

/// A formatting control: what it does and the shortcut its tooltip names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Bold,
    Italic,
    Strike,
    Link,
    Numbered,
    Bulleted,
    Quote,
    Code,
    CodeBlock,
}

impl Format {
    pub(crate) const ALL: [Format; 9] = [
        Format::Bold,
        Format::Italic,
        Format::Strike,
        Format::Link,
        Format::Numbered,
        Format::Bulleted,
        Format::Quote,
        Format::Code,
        Format::CodeBlock,
    ];

    /// What VoiceOver and the tooltip call it.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Format::Bold => "Bold",
            Format::Italic => "Italic",
            Format::Strike => "Strikethrough",
            Format::Link => "Link",
            Format::Numbered => "Numbered list",
            Format::Bulleted => "Bulleted list",
            Format::Quote => "Quote",
            Format::Code => "Code",
            Format::CodeBlock => "Code block",
        }
    }

    /// Its shortcut, as the tooltip shows it.
    pub(crate) fn keys(self) -> &'static str {
        match self {
            Format::Bold => "⌘B",
            Format::Italic => "⌘I",
            Format::Strike => "⇧⌘X",
            Format::Link => "⇧⌘U",
            Format::Numbered => "⇧⌘7",
            Format::Bulleted => "⇧⌘8",
            Format::Quote => "⇧⌘9",
            Format::Code => "⌘E",
            Format::CodeBlock => "⌥⇧⌘C",
        }
    }

    /// Whether the caret or selection has it: the control is drawn pressed.
    pub(crate) fn active(self, edit: &TextEdit) -> bool {
        match self {
            Format::Bold => edit.has_mark(&Mark::Bold),
            Format::Italic => edit.has_mark(&Mark::Italic),
            Format::Strike => edit.has_mark(&Mark::Strike),
            Format::Link => edit.active_link().is_some(),
            Format::Numbered => matches!(edit.active_block(), Block::Numbered(_)),
            Format::Bulleted => matches!(edit.active_block(), Block::Bullet(_)),
            Format::Quote => edit.active_block() == Block::Quote,
            Format::Code => edit.has_mark(&Mark::Code),
            Format::CodeBlock => edit.active_block() == Block::Code,
        }
    }

    /// Applies it to `edit`, or takes it off where it is on. Link is the popover's, not this.
    pub(crate) fn apply(self, edit: &mut TextEdit) {
        match self {
            Format::Bold => edit.toggle_mark(Mark::Bold),
            Format::Italic => edit.toggle_mark(Mark::Italic),
            Format::Strike => edit.toggle_mark(Mark::Strike),
            Format::Code => edit.toggle_mark(Mark::Code),
            Format::Numbered => edit.toggle_block(Block::Numbered(0)),
            Format::Bulleted => edit.toggle_block(Block::Bullet(0)),
            Format::Quote => edit.toggle_block(Block::Quote),
            Format::CodeBlock => edit.toggle_block(Block::Code),
            Format::Link => {}
        }
    }

    /// The control a shortcut names. ⌘B and ⌘I the field takes itself.
    pub(crate) fn of(ev: &KeyEvent) -> Option<Format> {
        let m = ev.mods;
        if !m.cmd || m.ctrl {
            return None;
        }
        let c = match &ev.key {
            Key::Command(c) => c.to_ascii_lowercase(),
            Key::Text(t) if t.chars().count() == 1 => t.chars().next()?.to_ascii_lowercase(),
            _ => return None,
        };
        // A shifted digit may come as the character it types.
        let c = match c {
            '&' => '7',
            '*' => '8',
            '(' => '9',
            c => c,
        };
        match (m.shift, m.alt, c) {
            (true, false, 'x') => Some(Format::Strike),
            (true, false, 'u') => Some(Format::Link),
            (true, false, '7') => Some(Format::Numbered),
            (true, false, '8') => Some(Format::Bulleted),
            (true, false, '9') => Some(Format::Quote),
            (false, false, 'e') => Some(Format::Code),
            (true, true, 'c') => Some(Format::CodeBlock),
            _ => None,
        }
    }
}

/// The link popover (D-938-1): its Text and Link fields, and the link it edits, if any.
#[derive(Debug, Clone, Default)]
pub(crate) struct LinkForm {
    pub(crate) text: TextEdit,
    pub(crate) url: TextEdit,
    /// The range of the box it replaces: the selection, or the link the caret is in.
    pub(crate) range: (usize, usize),
    /// The caret was in a link: the popover edits it and offers Remove.
    pub(crate) editing: bool,
}

/// The popover for `edit`: Text prefilled from the selection, or the link the caret is in.
pub(crate) fn link_form(edit: &TextEdit) -> LinkForm {
    let (mut a, mut b) = edit.range();
    let mut url = String::new();
    let mut editing = false;
    if let Some(u) = edit.active_link() {
        url = u.to_owned();
        editing = true;
        if let Some(m) = edit
            .marks()
            .iter()
            .find(|m| matches!(&m.mark, Mark::Link(x) if x == u) && m.start <= a && b <= m.end)
        {
            (a, b) = (m.start, m.end);
        }
    }
    LinkForm {
        text: TextEdit::new(edit.text[a..b].to_owned()),
        url: TextEdit::new(url),
        range: (a, b),
        editing,
    }
}

/// Applies the popover: its Text, linked to its Link, over the range it was opened on. An empty
/// Text uses the URL as the text; an empty Link applies nothing.
pub(crate) fn apply_link(edit: &mut TextEdit, form: &LinkForm) {
    let url = form.url.text.trim();
    if url.is_empty() {
        return;
    }
    // The Text as typed: a space at its edge stays in the box, outside the link.
    let words = match form.text.text.as_str() {
        t if t.trim().is_empty() => url,
        t => t,
    };
    let lead = words.len() - words.trim_start().len();
    let end = words.trim_end().len();
    let (a, b) = form.range;
    edit.undo_group(|e| {
        if e.text.get(a..b) != Some(words) {
            e.set_selection(a, b);
            e.insert(words);
        }
        e.set_selection(a + lead, a + end);
        e.set_link(Some(url));
        e.set_caret(a + words.len());
    });
}

/// Remove in the popover: the link comes off, the text stays.
pub(crate) fn remove_link(edit: &mut TextEdit, form: &LinkForm) {
    let (a, b) = form.range;
    edit.set_selection(a, b);
    edit.set_link(None);
    edit.set_caret(b);
}

/// A URL pasted over a selection links it (D-938-1). Returns whether it did.
pub(crate) fn paste_url(edit: &mut TextEdit, pasted: &str) -> bool {
    let url = pasted.trim();
    let (a, b) = edit.range();
    let is_url = ["http://", "https://", "mailto:"]
        .iter()
        .any(|p| url.starts_with(p))
        && !url.contains(char::is_whitespace);
    if a == b || !is_url || edit.active_block() == Block::Code {
        return false;
    }
    edit.set_link(Some(url));
    edit.set_caret(b);
    true
}

/// Plain text pasted into the box: Markdown converts as if typed, and into a code block it is
/// plain. Returns whether it took the paste.
pub(crate) fn paste_markdown(edit: &mut TextEdit, pasted: &str, roles: &[String]) -> bool {
    if edit.active_block() == Block::Code || !edit.is_rich() {
        return false;
    }
    let md = from_markdown(pasted, roles);
    // Text Markdown reads as itself (no mark, no block, no escape to undo) goes in as it is.
    if md.text == pasted
        && md.marks().is_empty()
        && md.blocks().iter().all(|b| *b == Block::Paragraph)
    {
        return false;
    }
    let (a, b) = edit.range();
    let at_line_start = edit.line_range(edit.line_of_byte(a)).start == a;
    // Splice the pasted lines and their marks into the box's own parts.
    let mut text = edit.text.clone();
    text.replace_range(a..b, &md.text);
    let shift = md.text.len() as isize - (b - a) as isize;
    let mut marks: Vec<MarkRange> = edit
        .marks()
        .iter()
        .filter_map(|m| {
            let (s, e) = (m.start, m.end);
            let s = if s >= b {
                (s as isize + shift) as usize
            } else {
                s.min(a)
            };
            let e = if e >= b {
                (e as isize + shift) as usize
            } else {
                e.min(a)
            };
            (s < e).then(|| MarkRange::new(s..e, m.mark.clone()))
        })
        .collect();
    marks.extend(
        md.marks()
            .iter()
            .map(|m| MarkRange::new(m.start + a..m.end + a, m.mark.clone())),
    );
    let first = edit.line_of_byte(a);
    let last = edit.line_of_byte(b);
    let old: Vec<Block> = (0..edit.text.split('\n').count())
        .map(|i| block_at(edit, i))
        .collect();
    let mut blocks: Vec<Block> = old[..first].to_vec();
    let pasted_blocks: Vec<Block> = md.blocks().to_vec();
    for (k, pb) in pasted_blocks.iter().enumerate() {
        // The first pasted line joins the line it lands in, keeping that line's block unless
        // it lands at its start.
        if k == 0 && !at_line_start {
            blocks.push(old[first]);
        } else {
            blocks.push(*pb);
        }
    }
    blocks.extend_from_slice(&old[last + 1..]);
    let caret = a + md.text.len();
    let mut out = rich(TextEdit::from_parts(text.clone(), marks, blocks));
    out.set_caret(caret);
    // One undo step: the box's history is kept and the paste recorded on it.
    let parts = (out.marks().to_vec(), out.blocks().to_vec());
    edit.undo_group(|e| {
        e.set_selection(a, b);
        e.insert(&md.text);
        e.set_marks(parts.0.clone());
        e.set_blocks(parts.1.clone());
        e.set_caret(caret);
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Mods;

    fn roles() -> Vec<String> {
        vec!["surveyor".into(), "flywheel".into()]
    }

    fn round(md: &str) {
        let edit = from_markdown(md, &roles());
        assert_eq!(to_markdown(&edit), md, "box text {:?}", edit.text);
    }

    #[test]
    fn markdown_lists_are_read_by_indent_and_blank_lines_between_items_are_one_list() {
        let blocks = |md: &str| from_markdown(md, &roles()).blocks().to_vec();
        // Nested by two or three spaces, as other Markdown writes it, or four, as the box does.
        for md in [
            "- parent\n  - child",
            "- parent\n    - child",
            "1. parent\n   - child",
        ] {
            let b = blocks(md);
            assert_eq!(b[1], Block::Bullet(1), "{md:?}");
            assert!(b[0].is_list());
        }
        let md = "- a\n  - b\n    - c\n  - d\n- e";
        assert_eq!(blocks(md), [0u8, 1, 2, 1, 0].map(Block::Bullet), "{md:?}");
        assert_eq!(
            to_markdown(&from_markdown(md, &roles())),
            "- a\n    - b\n        - c\n    - d\n- e"
        );
        round("- a\n    - b\n        - c\n    - d\n- e");
        // A blank line between two items does not make a paragraph: the list reads as one.
        for (md, back) in [
            ("- one\n\n- two", "- one\n- two"),
            ("> q\n\n> r", "> q\n> r"),
            ("1. one\n\n2. two", "1. one\n2. two"),
        ] {
            let edit = from_markdown(md, &roles());
            assert_eq!(to_markdown(&edit), back, "{md:?}");
            round(back);
        }
        // An empty paragraph between two lists is the box's own and stays.
        round("- a\n\n\n- b");
        // A loose list is one list of its items with no empty paragraph, written tight.
        for (md, kind, tight) in [
            ("- one\n\n- two", Block::Bullet(0), "- one\n- two"),
            ("1. one\n\n2. two", Block::Numbered(0), "1. one\n2. two"),
            (
                "- one\n\n- two\n\n- three",
                Block::Bullet(0),
                "- one\n- two\n- three",
            ),
        ] {
            let edit = from_markdown(md, &roles());
            assert!(edit.blocks().iter().all(|b| *b == kind), "{md:?}");
            assert!(!edit.text.split('\n').any(str::is_empty), "{md:?}");
            let md_out = to_markdown(&edit);
            assert_eq!(md_out, tight, "{md:?}");
            assert!(!md_out.contains("\n\n"), "{md:?}");
        }
        assert_eq!(from_markdown("- one\n\n- two", &roles()).text, "one\ntwo");
        // A list then a paragraph is one blank line apart, however many were read.
        assert_eq!(
            to_markdown(&from_markdown("- a\n\n- b\n\ntext", &roles())),
            "- a\n- b\n\ntext"
        );
        // The box counts a numbered list from 1, so a list that starts higher is read from 1.
        assert_eq!(
            to_markdown(&from_markdown("5. first\n6. second", &roles())),
            "1. first\n2. second"
        );
    }

    #[test]
    fn plain_text_that_markdown_reads_as_a_rule_or_heading_is_escaped() {
        for (typed, md) in [
            ("---", "\\---"),
            ("text\n---", "text\n\\---"),
            ("===", "\\==="),
            ("-", "\\-"),
            ("a-b\n--", "a-b\n\\--"),
            ("&copy; &#169; &amp;", "\\&copy; \\&#169; \\&amp;"),
            ("AT&T & co; &x", "AT&T & co; &x"),
            ("    four", "&#x20;   four"),
            ("a\n     five", "a\n&#x20;    five"),
            ("   three", "   three"),
            ("<https://example.com>", "\\<https://example.com>"),
            ("<b>x</b> and </i>", "\\<b>x\\</b> and \\</i>"),
            ("a < b <3 <", "a < b <3 <"),
        ] {
            let edit = rich(TextEdit::new(typed));
            assert_eq!(to_markdown(&edit), md);
            assert_eq!(from_markdown(md, &roles()).text, typed);
        }
    }

    #[test]
    fn markdown_read_into_the_box_and_written_back_is_the_same_text() {
        round("**bold**");
        round("_italic_");
        round("~~struck~~");
        round("`code`");
        round("[the docs](https://example.com/a)");
        round("**bold _and italic_** then ~~gone~~ and `x * y`");
        round("word*in*word");
        round("- one\n- two\n    - nested\n- three");
        round("1. first\n2. second\n    1. inner\n3. third");
        round("> quoted **line**\n> and another");
        round("```\nfn main() {\n    let a = *b;\n}\n```");
        round("ask @surveyor about it");
        round("**@flywheel** see [`t-9`](https://example.com/t)");
        round("- item\n\nafter the list");
        round("plain \\*stars\\* and \\_under\\_ and \\[brackets\\]");
        round("\\- not a list\n1\\. not numbered\n\\> not a quote");
        round("before\n```\ncode\n```\nafter");
        round("");
    }

    #[test]
    fn the_box_holds_the_marks_and_blocks_the_markdown_names() {
        let e = from_markdown("**b** @surveyor\n- item\n```\ncode\n```", &roles());
        assert_eq!(e.text, "b @surveyor\nitem\ncode");
        assert!(
            e.marks()
                .iter()
                .any(|m| m.mark == Mark::Bold && m.range() == (0..1))
        );
        assert_eq!(
            e.pills()
                .map(|(r, id)| (r, id.to_owned()))
                .collect::<Vec<_>>(),
            vec![(2..11, "surveyor".to_owned())]
        );
        assert_eq!(
            e.blocks(),
            &[Block::Paragraph, Block::Bullet(0), Block::Code]
        );
        // A name that is no role stays text.
        assert_eq!(from_markdown("@nobody", &roles()).pills().count(), 0);
    }

    /// `words` typed a key at a time, as the reply box's role list follows them: the `@` typed
    /// opens it, and it holds until a space.
    fn typing(edit: &mut TextEdit, words: &str) {
        let mut open = None;
        for c in words.chars() {
            let before = edit.text.clone();
            edit.key(
                &KeyEvent {
                    key: Key::Text(c.to_string()),
                    mods: Mods::default(),
                },
                None,
            );
            let at = open;
            match c {
                '@' => open = Some(edit.focus - 1),
                ' ' => open = None,
                _ => {}
            }
            typed(edit, &before, &roles(), &Display::new(), at);
        }
    }

    #[test]
    fn typed_bold_becomes_bold_and_command_z_right_after_restores_the_asterisks() {
        let mut e = rich(TextEdit::default());
        typing(&mut e, "say **bold**");
        assert_eq!(e.text, "say bold");
        assert!(
            e.marks()
                .iter()
                .any(|m| m.mark == Mark::Bold && m.range() == (4..8))
        );
        e.undo();
        assert_eq!(e.text, "say **bold**");
        assert!(e.marks().is_empty());
        // Typing on after the conversion is not bold.
        let mut e = rich(TextEdit::default());
        typing(&mut e, "**b** x");
        assert_eq!(to_markdown(&e), "**b** x");
    }

    #[test]
    fn typed_marks_lists_quotes_code_and_pills_convert() {
        for (typed_words, md) in [
            ("_it_", "_it_"),
            ("~~gone~~", "~~gone~~"),
            ("`code`", "`code`"),
            ("- item", "- item"),
            ("1. first", "1. first"),
            ("> said", "> said"),
            ("```x", "```\nx\n```"),
            ("hi @surveyor ", "hi @surveyor "),
            ("snake_case_name", "snake_case_name"),
            ("2 * 3 * 4", "2 \\* 3 \\* 4"),
        ] {
            let mut e = rich(TextEdit::default());
            typing(&mut e, typed_words);
            assert_eq!(to_markdown(&e), md, "typed {typed_words:?}");
        }
        let mut e = rich(TextEdit::default());
        typing(&mut e, "hi @surveyor ");
        assert_eq!(e.pills().count(), 1);
        let mut e = rich(TextEdit::default());
        typing(&mut e, "- ");
        e.undo();
        assert_eq!(
            (e.text.as_str(), e.active_block()),
            ("- ", Block::Paragraph)
        );
    }

    #[test]
    fn a_name_pasted_or_restored_is_not_a_pill_when_a_space_follows_it() {
        // `@surveyor` already in the box, then a space typed after it.
        for md in ["@surveyor", "hi @surveyor"] {
            let mut e = restore(md, &[], false);
            e.set_caret(e.text.len());
            typing(&mut e, " ");
            assert_eq!(e.pills().count(), 0, "{md:?}");
            assert!(tags(&e).is_empty(), "{md:?}");
        }
        // The same name typed in the box is one.
        let mut e = rich(TextEdit::default());
        typing(&mut e, "@surveyor ");
        assert_eq!(tags(&e), ["surveyor"]);
    }

    fn tab_key(shift: bool) -> KeyEvent {
        KeyEvent {
            key: Key::Tab,
            mods: Mods {
                shift,
                ..Mods::default()
            },
        }
    }

    #[test]
    fn tab_moves_on_from_plain_text_indents_a_list_and_types_a_tab_in_code() {
        let mut e = from_markdown("plain", &roles());
        assert_eq!(tab(&e, &tab_key(false)), Some(Tab::Forward));
        assert_eq!(tab(&e, &tab_key(true)), Some(Tab::Back));
        e.key(&tab_key(false), None);
        assert_eq!(e.text, "plain");

        let mut e = from_markdown("- item", &roles());
        assert_eq!(tab(&e, &tab_key(false)), Some(Tab::Edit));
        e.key(&tab_key(false), None);
        assert_eq!(to_markdown(&e), "    - item");
        e.key(&tab_key(true), None);
        assert_eq!(to_markdown(&e), "- item");

        let mut e = from_markdown("```\nx\n```", &roles());
        assert_eq!(tab(&e, &tab_key(false)), Some(Tab::Edit));
        e.key(&tab_key(false), None);
        assert_eq!(e.text, "x\t");
    }

    fn chord(c: char, shift: bool, alt: bool) -> KeyEvent {
        KeyEvent {
            key: Key::Command(c),
            mods: Mods {
                cmd: true,
                shift,
                alt,
                ..Mods::default()
            },
        }
    }

    #[test]
    fn shortcuts_name_their_controls() {
        assert_eq!(Format::of(&chord('x', true, false)), Some(Format::Strike));
        assert_eq!(Format::of(&chord('u', true, false)), Some(Format::Link));
        assert_eq!(Format::of(&chord('&', true, false)), Some(Format::Numbered));
        assert_eq!(Format::of(&chord('8', true, false)), Some(Format::Bulleted));
        assert_eq!(Format::of(&chord('9', true, false)), Some(Format::Quote));
        assert_eq!(Format::of(&chord('e', false, false)), Some(Format::Code));
        assert_eq!(Format::of(&chord('c', true, true)), Some(Format::CodeBlock));
        assert_eq!(Format::of(&chord('c', false, false)), None);
        let mut e = from_markdown("words", &roles());
        e.set_selection(0, 5);
        Format::Strike.apply(&mut e);
        Format::Bulleted.apply(&mut e);
        assert_eq!(to_markdown(&e), "- ~~words~~");
        assert!(Format::Strike.active(&e) && Format::Bulleted.active(&e));
    }

    #[test]
    fn the_link_popover_links_the_selection_edits_a_link_and_removes_it() {
        let mut e = from_markdown("see docs here", &roles());
        e.set_selection(4, 8);
        let mut form = link_form(&e);
        assert_eq!((form.text.text.as_str(), form.editing), ("docs", false));
        form.url = TextEdit::new("https://example.com");
        apply_link(&mut e, &form);
        assert_eq!(to_markdown(&e), "see [docs](https://example.com) here");

        e.set_caret(5);
        let mut form = link_form(&e);
        assert!(form.editing);
        assert_eq!(form.url.text, "https://example.com");
        form.text = TextEdit::new("the docs");
        apply_link(&mut e, &form);
        assert_eq!(to_markdown(&e), "see [the docs](https://example.com) here");
        e.set_caret(6);
        let form = link_form(&e);
        remove_link(&mut e, &form);
        assert_eq!(to_markdown(&e), "see the docs here");

        // No selection and no Text: the URL is the text.
        let mut e = from_markdown("go ", &roles());
        let mut form = link_form(&e);
        form.url = TextEdit::new("https://example.com");
        apply_link(&mut e, &form);
        assert_eq!(
            to_markdown(&e),
            "go [https://example.com](https://example.com)"
        );
    }

    #[test]
    fn a_code_block_holding_a_fence_is_written_with_a_longer_one_and_read_back_whole() {
        for body in ["```", "a\n```\nb", "````\nx\n```", "``` js", "  ```"] {
            let edit = from_markdown(&format!("`````\n{body}\n`````"), &roles());
            assert_eq!(edit.text, body, "read with a five-backtick fence");
            let md = to_markdown(&edit);
            let fence = md.lines().next().unwrap();
            assert!(
                fence.chars().all(|c| c == '`') && fence.len() >= 3,
                "{md:?}"
            );
            let again = from_markdown(&md, &roles());
            assert_eq!(again.text, body, "round trip of {md:?}");
            assert_eq!(to_markdown(&again), md);
        }
        // A line of backticks in the code needs a fence longer than it.
        let edit = from_markdown("````\n```\ncode\n```\n````\nafter", &roles());
        assert_eq!(edit.text, "```\ncode\n```\nafter");
        assert_eq!(to_markdown(&edit), "````\n```\ncode\n```\n````\nafter");
    }

    #[test]
    fn a_link_url_with_balanced_parentheses_is_read_whole() {
        let e = from_markdown("see [docs](https://example.com/a_(b)) now", &roles());
        assert_eq!(e.text, "see docs now");
        // Written back, the parentheses are encoded, which reads back whole too.
        assert_eq!(
            to_markdown(&e),
            "see [docs](https://example.com/a_%28b%29) now"
        );
        round("[docs](https://example.com/a_%28b%29)");
        let nested = from_markdown(
            "[x](https://example.com/a_(b_(c))) and [y](https://example.com/z)",
            &roles(),
        );
        assert_eq!(nested.text, "x and y");
    }

    #[test]
    fn a_link_keeps_the_edge_spaces_of_the_selection_outside_it() {
        let mut e = from_markdown("a docs b", &roles());
        e.set_selection(1, 7);
        let mut form = link_form(&e);
        assert_eq!(form.text.text, " docs ");
        form.url = TextEdit::new("https://example.com");
        apply_link(&mut e, &form);
        assert_eq!(e.text, "a docs b", "the spaces stay in the box");
        assert_eq!(to_markdown(&e), "a [docs](https://example.com) b");
    }

    #[test]
    fn a_url_pasted_over_a_selection_links_it_and_markdown_pasted_converts() {
        let mut e = from_markdown("read this", &roles());
        e.set_selection(5, 9);
        assert!(paste_url(&mut e, "https://example.com/x"));
        assert_eq!(to_markdown(&e), "read [this](https://example.com/x)");
        e.set_caret(e.text.len());
        assert!(!paste_url(&mut e, "https://example.com/y"));

        let mut e = from_markdown("start ", &roles());
        assert!(paste_markdown(&mut e, "**bold** and `code`", &roles()));
        assert_eq!(to_markdown(&e), "start **bold** and `code`");
        e.undo();
        assert_eq!(e.text, "start ");
        // Escapes in pasted Markdown are read: `\*x\*` is the text `*x*`, and sends as escaped.
        let mut e = from_markdown("a ", &roles());
        assert!(paste_markdown(&mut e, "\\*x\\*", &roles()));
        assert_eq!(e.text, "a *x*");
        assert!(e.marks().is_empty());
        assert_eq!(to_markdown(&e), "a \\*x\\*");
        let mut e = from_markdown("a ", &roles());
        assert!(!paste_markdown(&mut e, "plain words", &roles()));
        let mut e = from_markdown("```\n\n```", &roles());
        assert!(!paste_markdown(&mut e, "**not**", &roles()));
    }
}
