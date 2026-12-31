//! Links in a post (app.md, Links in a post): each reference in a post's body becomes a link
//! that opens where the thing lives, outside code spans, code blocks and a link's own text and
//! target. `#<n>` and `P-<n>` open the thread holding post `<n>`; `PR #<n>`, `issue #<n>` and
//! `<owner>/<repo>#<n>` open GitHub; `t-<n>` and `D-<t>-<n>` open the ticket's page; `#<slug>`
//! and `@<role>` open a channel or Direct the app knows of, and are text otherwise. [`drawn`]
//! is the Markdown a post's text draws in, which the ticket page's text shares.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use rune::Tx;
use rune_kit::Markdown;
use rune_kit::markdown::MissingImage;

use super::channel::{self, Place};
use super::display_names::{self, Display};
use super::{State, rich, skills};
use crate::client::nav::Nav;
use crate::client::ticket::is_id;
use crate::client::topics;

/// The schemes of the links [`link`] writes; a press on one opens its thing in the app.
const TICKET: &str = "yard-ticket:";
const POST: &str = "yard-post:";
const DECISION: &str = "yard-decision:";
const CHANNEL: &str = "yard-channel:";
const ROLE: &str = "yard-role:";
const SKILL: &str = "yard-skill:";

/// What the app has loaded that a reference may name (D-810-1, point 3): the channels, hidden
/// ones included, the roles, and the `<owner>/<name>` repo a bare `PR #<n>` goes to.
#[derive(Default)]
pub(crate) struct Known {
    channels: HashSet<String>,
    roles: HashSet<String>,
    /// The roles with a display name, which a mention is drawn with.
    names: Display,
    repo: Option<String>,
    /// The skills the post names, each drawn as a pill.
    skills: Vec<String>,
}

impl Known {
    /// The channels and roles in `nav`, and the repo a bare `PR #<n>` goes to: the thread's ticket's,
    /// else the post's, the first written `<owner>/<name>`.
    pub(crate) fn of(
        nav: Option<&Nav>,
        ticket_repo: Option<&str>,
        post_repo: Option<&str>,
    ) -> Known {
        let mut known = Known {
            repo: ticket_repo
                .into_iter()
                .chain(post_repo)
                .find(|r| is_repo(r))
                .map(str::to_owned),
            ..Known::default()
        };
        if let Some(nav) = nav {
            known.channels = nav.works.iter().map(|w| w.slug.clone()).collect();
            known.channels.insert("general".to_owned());
            known.roles = nav.direct.iter().map(|d| d.role.clone()).collect();
            known.roles.extend(nav.roles.keys().cloned());
            known.names = nav.display_names();
        }
        known
    }

    /// These, and the skills a post carries.
    pub(crate) fn with_skills(mut self, skills: &[String]) -> Known {
        self.skills = skills.to_vec();
        self
    }
}

/// Where a link [`link`] wrote goes.
#[derive(Debug, PartialEq)]
pub(crate) enum Target<'a> {
    Ticket(&'a str),
    Post(u64),
    /// The ticket, and the decision on it.
    Decision(String, &'a str),
    Channel(&'a str),
    Role(&'a str),
    /// A skill the post names, which opens nothing.
    Skill,
}

impl Target<'_> {
    /// The target of a link [`link`] wrote, or `None` for any other link.
    pub(crate) fn of(url: &str) -> Option<Target<'_>> {
        if let Some(id) = url.strip_prefix(TICKET) {
            return Some(Target::Ticket(id));
        }
        if let Some(n) = url.strip_prefix(POST) {
            return n.parse().ok().map(Target::Post);
        }
        if let Some(d) = url.strip_prefix(DECISION) {
            let t = d.strip_prefix("D-")?.split('-').next()?;
            return Some(Target::Decision(format!("t-{t}"), d));
        }
        if let Some(slug) = url.strip_prefix(CHANNEL) {
            return Some(Target::Channel(slug));
        }
        if url.starts_with(SKILL) {
            return Some(Target::Skill);
        }
        url.strip_prefix(ROLE).map(Target::Role)
    }
}

/// Text written in Markdown, already [`link`]ed, as a post draws it: the same dialect, code
/// highlight and links, a press on a link going to [`press`].
pub(crate) fn drawn(shown: &str) -> Markdown {
    Markdown::new(shown)
        .scroll_wide(true)
        .html_as_text(true)
        .wrap_anywhere(true)
        .missing_image(MissingImage::AltText)
        .selectable(true)
        .on_link_tx(press)
        .link_pill(pill)
}

/// The source of code block `index` of `text`, counted among its diffs or among its other
/// blocks, as [`drawn`] parses them. Nothing built here is shown.
pub fn block_source(text: &str, diff: bool, index: usize) -> Option<String> {
    let found = Rc::new(RefCell::new(None));
    let (code, patch) = (Rc::clone(&found), Rc::clone(&found));
    Markdown::new(text)
        .html_as_text(true)
        .code_frame(move |card, f| {
            if !diff && f.index == index {
                code.replace(Some(f.source.to_owned()));
            }
            card
        })
        .diff_frame(move |card, f| {
            if diff && f.index == index {
                patch.replace(Some(f.source.to_owned()));
            }
            card
        })
        .build(&super::theme::kit(false));
    found.take()
}

/// A role's link in a post draws as the pill the reply box shows for it (D-938-3), and stays a
/// link to the role. A skill draws the same way.
pub(crate) fn pill(url: &str) -> Option<(rune::PillStyle, Option<rune::Pixels>)> {
    (url.starts_with(ROLE) || url.starts_with(SKILL)).then(|| (rune::PillStyle::new(), None))
}

/// The pill of a skill alone: a conversation's entries draw a role's name as a link.
pub(crate) fn skill_pill(url: &str) -> Option<(rune::PillStyle, Option<rune::Pixels>)> {
    pill(url).filter(|_| url.starts_with(SKILL))
}

/// A press on a link in a post: a reference opens its thing in the app; a web link opens in the
/// system browser, anything else refused there.
pub(crate) fn press(st: &mut State, url: &str, tx: &mut Tx) {
    match Target::of(url) {
        Some(Target::Ticket(id)) => super::ticket::open(st, id.to_owned()),
        Some(Target::Post(n)) => super::no_post::open(st, n, tx),
        Some(Target::Decision(t, d)) => super::ticket::open_at(st, t, Some(d.to_owned())),
        Some(Target::Channel(slug)) => {
            let place = place(st, slug);
            open_place(st, place);
        }
        Some(Target::Role(role)) => open_place(st, Place::Role(role.to_owned())),
        Some(Target::Skill) => {}
        None => crate::platform::open_url(st, tx, url),
    }
}

/// Opens a channel or role's page. A thread drawn alone closes first so the place shows, as
/// the thread bar's place does.
pub(super) fn open_place(st: &mut State, place: Place) {
    super::uncover_main(st);
    channel::open(st, place);
}

/// The channel `slug` names, with the name Home's list gives it.
fn place(st: &mut State, slug: &str) -> Place {
    if slug == "general" {
        return Place::Channel(topics::Channel::General, "General".to_owned());
    }
    let name = super::home::nav(st)
        .and_then(|n| n.works.iter().find(|w| w.slug == slug))
        .map_or_else(|| slug.to_owned(), |w| w.name.clone());
    Place::Channel(topics::Channel::Work(slug.to_owned()), name)
}

/// `body` with each reference outside code and links written as a Markdown link to where it
/// goes. Code spans and links are read across the lines of a paragraph, as Markdown reads them.
pub(crate) fn link(body: &str, known: &Known) -> String {
    let refs = labels(body);
    in_prose(body, |p| {
        inline(p, &refs, |p, i| {
            let (n, url) = reference(p, i, known)?;
            let written = &p[i..i + n];
            let shown = match url {
                Some(url) => {
                    let name = url.strip_prefix(ROLE).and_then(|r| known.names.get(r));
                    match name {
                        Some(name) => format!("[@{name}]({url})"),
                        None => format!("[{written}]({url})"),
                    }
                }
                None => written.to_owned(),
            };
            Some((n, shown))
        })
    })
}

/// `text` with each `@` and display name written as the role's `@<id>`, where `@<id>` counts:
/// not in code or a link, and not after a letter. An iPhone box keeps names as they were typed,
/// and its send goes through this.
pub(super) fn mentions_to_ids(text: &str, ids: &[String], names: &Display) -> String {
    let refs = labels(text);
    in_prose(text, |p| {
        inline(p, &refs, |p, i| {
            let rest = p[i..].strip_prefix('@')?;
            if p[..i].chars().next_back().is_some_and(rich::joins_name) {
                return None;
            }
            let m = display_names::longest(rest, ids, names, true).filter(|m| m.named)?;
            Some((1 + m.len, format!("@{}", m.id)))
        })
    })
}

/// `text`, a post shown as plain text, with each mention of a role that has a display name
/// written by it, as the post itself draws it ([`link`]).
pub(super) fn mentions_to_names(text: &str, names: &Display) -> String {
    let refs = labels(text);
    let known = Known {
        roles: names.keys().cloned().collect(),
        ..Known::default()
    };
    in_prose(text, |p| {
        inline(p, &refs, |p, i| {
            if !p[i..].starts_with('@') {
                return None;
            }
            let (n, url) = reference(p, i, &known)?;
            let name = names.get(url?.strip_prefix(ROLE)?)?;
            Some((n, format!("@{name}")))
        })
    })
}

/// Where each `@` of `text` that can be a mention stands: not in code or a link, and not after
/// a letter.
pub(super) fn mentions(text: &str) -> Vec<usize> {
    places(text, '@', |before| {
        !before.chars().next_back().is_some_and(rich::joins_name)
    })
}

/// Where each `/` of `text` that can start a skill stands: not in code or a link, and first in
/// the text or after a space or line break.
pub(super) fn skills(text: &str) -> Vec<usize> {
    places(text, '/', skills::starts)
}

/// Where each `sign` of `text` stands that is not in code or a link, and that `counts` takes
/// after the prose before it.
fn places(text: &str, sign: char, counts: fn(&str) -> bool) -> Vec<usize> {
    const AT: char = '\u{E000}';
    let refs = labels(text);
    let marked = in_prose(text, |p| {
        inline(p, &refs, |p, i| {
            (p[i..].starts_with(sign) && counts(&p[..i])).then(|| (1, AT.to_string()))
        })
    });
    let mut at = 0;
    let mut out = Vec::new();
    for c in marked.chars() {
        if c == AT && text[at..].starts_with(sign) {
            out.push(at);
            at += 1;
        } else {
            at += c.len_utf8();
        }
    }
    out
}

/// `body` with each paragraph of prose put through `say`, and code blocks as they are.
fn in_prose(body: &str, say: impl Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(body.len());
    // The fence a code block opened with, while inside one.
    let mut fence: Option<Fence> = None;
    // The paragraph being gathered: consecutive lines of prose.
    let mut para = String::new();
    for line in body.split_inclusive('\n') {
        let lead = lead(line);
        if in_fence(&mut fence, line, &lead) {
            out.push_str(line);
            continue;
        }
        let (indented, mark) = (lead.indented, fence_mark(lead.text));
        match () {
            () if !indented && mark.is_some() => {
                out.push_str(&say(&std::mem::take(&mut para)));
                out.push_str(line);
                fence = mark.map(|mark| Fence {
                    mark,
                    quotes: lead.quotes,
                    listed: lead.listed,
                });
            }
            // Indented code cannot interrupt a paragraph.
            () if indented && para.is_empty() => out.push_str(line),
            () if line.trim().is_empty() => {
                out.push_str(&say(&std::mem::take(&mut para)));
                out.push_str(line);
            }
            () => para.push_str(line),
        }
    }
    out.push_str(&say(&para));
    out
}

/// What a line says after its container marks (`>` of a quote, a list item's bullet or
/// number) and the spaces after them.
struct Lead<'a> {
    text: &'a str,
    /// Whether that is indented code.
    indented: bool,
    /// How many quote marks the line has.
    quotes: usize,
    /// Whether a list item's bullet or number is among its marks.
    listed: bool,
}

fn lead(line: &str) -> Lead<'_> {
    let mut rest = line;
    let (mut quotes, mut listed) = (0, false);
    loop {
        let t = rest.trim_start_matches(' ');
        let next = if let Some(r) = t.strip_prefix('>') {
            quotes += 1;
            Some(r)
        } else if let Some(r) = t
            .strip_prefix(['-', '*', '+'])
            .filter(|r| r.starts_with([' ', '\t']))
        {
            listed = true;
            Some(r)
        } else {
            let digits = t.bytes().take_while(u8::is_ascii_digit).count();
            let r = t[digits..]
                .strip_prefix(['.', ')'])
                .filter(|r| digits > 0 && digits <= 9 && r.starts_with([' ', '\t']));
            listed |= r.is_some();
            r
        };
        match next {
            Some(r) => rest = r,
            None => break,
        }
    }
    let text = rest.trim_start_matches(' ');
    let indented = rest.len() - text.len() >= 4 || text.starts_with('\t');
    Lead {
        text,
        indented,
        quotes,
        listed,
    }
}

/// A fenced code block being read: its fence and the containers it sits in.
struct Fence {
    mark: String,
    quotes: usize,
    listed: bool,
}

/// Whether `line` is inside the open `fence`, closing it when the line is its closing fence
/// (only whitespace may follow the run) and dropping it, with the line read as prose, when the
/// quote or list item holding it has ended.
fn in_fence(fence: &mut Option<Fence>, line: &str, lead: &Lead) -> bool {
    let Some(f) = fence else {
        return false;
    };
    let blank = line.trim().is_empty();
    // A list item goes on while its lines are indented; a quote while its lines carry `>`.
    let unindented = !blank && {
        let mut rest = line;
        for _ in 0..f.quotes.min(lead.quotes) {
            rest = rest
                .trim_start_matches(' ')
                .strip_prefix('>')
                .unwrap_or(rest);
        }
        !rest.starts_with([' ', '\t'])
    };
    if lead.quotes < f.quotes || (f.listed && !lead.listed && unindented) {
        *fence = None;
        return false;
    }
    let run = lead_run(lead.text);
    if !lead.indented
        && lead.text.starts_with(f.mark.as_str())
        && run >= f.mark.len()
        && lead.text[run..].trim().is_empty()
    {
        *fence = None;
    }
    true
}

/// The run of backticks or tildes a line opens a fenced code block with.
fn fence_mark(lead: &str) -> Option<String> {
    let mark: String = lead
        .chars()
        .take_while(|c| *c == '`' || *c == '~')
        .collect();
    let first = *mark.as_bytes().first()?;
    (mark.len() >= 3
        && mark.bytes().all(|c| c == first)
        && !(first == b'`' && lead[mark.len()..].contains('`')))
    .then_some(mark)
}

/// The length of the run of backticks or tildes a line starts with.
fn lead_run(lead: &str) -> usize {
    lead.chars().take_while(|c| *c == '`' || *c == '~').count()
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
    let mut fence: Option<Fence> = None;
    let mut out = HashSet::new();
    for line in body.lines() {
        let lead = lead(line);
        if in_fence(&mut fence, line, &lead) {
            continue;
        }
        if !lead.indented
            && let Some(mark) = fence_mark(lead.text)
        {
            fence = Some(Fence {
                mark,
                quotes: lead.quotes,
                listed: lead.listed,
            });
            continue;
        }
        let Some(l) = line.trim_start_matches(' ').strip_prefix('[') else {
            continue;
        };
        if let Some((label, _)) = l.split_once("]:") {
            let n = norm(label);
            if !n.is_empty() {
                out.insert(n);
            }
        }
    }
    out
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
/// are; what `found` reads elsewhere, its length and what to write for it, is written so.
fn inline(
    p: &str,
    refs: &HashSet<String>,
    found: impl Fn(&str, usize) -> Option<(usize, String)>,
) -> String {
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
        } else if let Some((n, shown)) = found(p, i) {
            out.push_str(&shown);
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

/// The reference starting at `i`: its length, and where it links, or `None` for a reference that
/// stays text whole, so no shorter one inside it links (`PR #5` with no repo is not post 5).
fn reference(p: &str, i: usize, known: &Known) -> Option<(usize, Option<String>)> {
    if let Some(r) = github(p, i, known) {
        return Some(r);
    }
    let linked = |n: usize, url: String| Some((n, Some(url)));
    match p.as_bytes()[i] {
        b'#' if !after(p, i, "/#@.-") => {
            if let Some(n) = number(p, i + 1) {
                let post = &p[i + 1..i + 1 + n];
                return post
                    .parse::<u64>()
                    .ok()
                    .and_then(|_| linked(n + 1, format!("{POST}{post}")));
            }
            let n = name(p, i + 1)?;
            let slug = &p[i + 1..i + 1 + n];
            known
                .channels
                .contains(slug)
                .then(|| (n + 1, Some(format!("{CHANNEL}{slug}"))))
        }
        b'@' if !after(p, i, "_.") => {
            let n = name(p, i + 1)?;
            let role = &p[i + 1..i + 1 + n];
            known
                .roles
                .contains(role)
                .then(|| (n + 1, Some(format!("{ROLE}{role}"))))
        }
        b'/' if skills::starts(&p[..i]) => {
            let name = skills::longest(&p[i + 1..], &known.skills)?;
            linked(1 + name.len(), format!("{SKILL}{name}"))
        }
        b'P' if word_start(p, i) && !p[..i].ends_with('/') && p[i..].starts_with("P-") => {
            // `P-<n>` is the form yard's own output writes a post's number in: digits only, not
            // `P-12-3`, and a number too large for a post id stays text, as `#<n>` does.
            let n = number(p, i + 2)?;
            if p.as_bytes().get(i + 2 + n) == Some(&b'-') {
                return None;
            }
            let post = &p[i + 2..i + 2 + n];
            post.parse::<u64>()
                .ok()
                .and_then(|_| linked(n + 2, format!("{POST}{post}")))
        }
        b't' if word_start(p, i) && !p[..i].ends_with('/') => {
            let n = ticket_at(p, i)?;
            linked(n, format!("{TICKET}{}", &p[i..i + n]))
        }
        b'D' if word_start(p, i) && !p[..i].ends_with('/') => {
            let n = decision_at(p, i)?;
            linked(n, format!("{DECISION}{}", &p[i..i + n]))
        }
        _ => None,
    }
}

/// Whether the character before `i` is a letter, a digit, or one of `also`.
fn after(p: &str, i: usize, also: &str) -> bool {
    p[..i]
        .chars()
        .next_back()
        .is_some_and(|c| c.is_alphanumeric() || also.contains(c))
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

/// The length of a slug or role from `from`: a letter, then letters, digits, `-` and `_`.
fn name(p: &str, from: usize) -> Option<usize> {
    let b = &p.as_bytes()[from..];
    if !b.first()?.is_ascii_alphabetic() {
        return None;
    }
    let n = b
        .iter()
        .take_while(|c| c.is_ascii_alphanumeric() || **c == b'-' || **c == b'_')
        .count();
    word_end(p, from + n).then_some(n)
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

/// `PR #<n>`, `pull request #<n>`, `issue #<n>`, each also with `<owner>/<repo>` before the `#`,
/// or `<owner>/<repo>#<n>` alone, from `i`: its length and its GitHub page, or `None` for the
/// page when no repo is written and the post has none (the text stays text).
fn github(p: &str, i: usize, known: &Known) -> Option<(usize, Option<String>)> {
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
        let page = format!(
            "https://github.com/{}/issues/{}",
            &p[i..i + r],
            &p[i + r + 1..i + r + 1 + n]
        );
        return Some((r + 1 + n, Some(page)));
    };
    let at = i + word.len();
    let kind = if word == "issue " { "issues" } else { "pull" };
    let (repo, r, n) = if p[at..].starts_with('#') {
        (known.repo.as_deref(), 0, number(p, at + 1)?)
    } else {
        let (r, n) = repo_number(p, at)?;
        (Some(&p[at..at + r]), r, n)
    };
    let num = &p[at + r + 1..at + r + 1 + n];
    let page = repo.map(|repo| format!("https://github.com/{repo}/{kind}/{num}"));
    Some((at + r + 1 + n - i, page))
}

/// The length of a `t-<n>` starting at `i`, a word start, that ends a word and is a ticket id
/// the client would ask for.
fn ticket_at(p: &str, i: usize) -> Option<usize> {
    if !p[i..].starts_with("t-") {
        return None;
    }
    let n = number(p, i + 2)?;
    is_id(&p[i..i + 2 + n]).then_some(2 + n)
}

/// The length of a `D-<t>-<n>` starting at `i`, a word start, whose `t-<t>` is a ticket id.
fn decision_at(p: &str, i: usize) -> Option<usize> {
    if !p[i..].starts_with("D-") {
        return None;
    }
    let b = p.as_bytes();
    let t = b[i + 2..].iter().take_while(|c| c.is_ascii_digit()).count();
    if t == 0 || b.get(i + 2 + t) != Some(&b'-') {
        return None;
    }
    let n = number(p, i + 3 + t)?;
    is_id(&format!("t-{}", &p[i + 2..i + 2 + t])).then_some(3 + t + n)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the tests' app has loaded: channels `eval` and `old-notes` (hidden), role `design`,
    /// and no repo.
    fn known(repo: Option<&str>) -> Known {
        Known {
            channels: ["eval", "old-notes", "general"].map(String::from).into(),
            roles: ["design"].map(String::from).into(),
            names: Display::new(),
            repo: repo.map(str::to_owned),
            skills: Vec::new(),
        }
    }

    fn l(body: &str) -> String {
        link(body, &known(None))
    }

    #[test]
    fn a_mention_of_a_named_role_draws_the_name() {
        let mut k = known(None);
        k.names.insert("design".into(), "Ada Byron".into());
        assert_eq!(
            link("ask @design, not `@design`", &k),
            "ask [@Ada Byron](yard-role:design), not `@design`"
        );
    }

    #[test]
    fn only_a_posts_own_skills_draw_as_pills() {
        let k = known(None).with_skills(&["diagnose".to_owned()]);
        assert_eq!(
            link("/diagnose, not /review, src/diagnose or `/diagnose`", &k),
            "[/diagnose](yard-skill:diagnose), not /review, src/diagnose or `/diagnose`"
        );
        assert!(pill("yard-skill:diagnose").is_some());
    }

    #[test]
    fn a_typed_name_is_sent_as_the_id_where_an_id_would_count() {
        let ids = ["design", "chief"].map(String::from);
        let names: Display = [("chief".to_owned(), "Night Owl".to_owned())].into();
        let to = |text| mentions_to_ids(text, &ids, &names);
        assert_eq!(to("@night owl, and @Night Owl"), "@chief, and @chief");
        // After a letter a name is text; a word of a name followed by a space names its role
        // (Role names), and the text after the word stays text.
        assert_eq!(
            to("a@Night Owl @Night Owls @Night"),
            "a@Night Owl @chief Owls @chief"
        );
        let code = "`@Night Owl`\n\n```\n@Night Owl\n```\n";
        assert_eq!(to(code), code);
        assert_eq!(to("@Design"), "@Design");
    }

    #[test]
    fn an_id_on_a_word_boundary_becomes_a_link() {
        assert_eq!(
            l("see t-38, then t-4."),
            "see [t-38](yard-ticket:t-38), then [t-4](yard-ticket:t-4)."
        );
        assert_eq!(l("(t-7)"), "([t-7](yard-ticket:t-7))");
        assert_eq!(
            l("t-1\nt-2"),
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
            assert_eq!(l(s), s, "{s}");
        }
        assert_eq!(l("(see t-38)"), "(see [t-38](yard-ticket:t-38))");
        assert_eq!(l("a-t-38"), "a-[t-38](yard-ticket:t-38)");
    }

    #[test]
    fn a_file_path_is_text_though_it_ends_in_an_id() {
        for s in ["src/t-123", "see ./docs/t-5/x", "a/D-810-1", "(src/t-38)"] {
            assert_eq!(l(s), s, "{s}");
        }
    }

    #[test]
    fn a_fence_inside_a_quote_ends_with_the_quote() {
        // The fence is never closed, but its quote ends, so the prose after it links.
        assert_eq!(
            l("> ```\n> t-38\n\nt-38 and D-810-1"),
            "> ```\n> t-38\n\n[t-38](yard-ticket:t-38) and [D-810-1](yard-decision:D-810-1)"
        );
        // A quote one level deeper ends when the line carries fewer marks.
        assert_eq!(
            l(">> ```\n>> t-38\n> t-38\n"),
            ">> ```\n>> t-38\n> [t-38](yard-ticket:t-38)\n"
        );
        // Inside the quote the code stays text.
        assert_eq!(
            l("> ```\n> t-38\n> ```\n> t-38"),
            "> ```\n> t-38\n> ```\n> [t-38](yard-ticket:t-38)"
        );
    }

    #[test]
    fn a_fence_in_a_list_item_ends_with_the_item() {
        assert_eq!(
            l("- ```\n  t-38\nt-38"),
            "- ```\n  t-38\n[t-38](yard-ticket:t-38)"
        );
    }

    #[test]
    fn only_whitespace_may_follow_a_closing_fence() {
        // "```not-a-close" is code, so t-38 on the next line is text.
        assert_eq!(
            l("```\n```not-a-close\nt-38\n```\nt-38"),
            "```\n```not-a-close\nt-38\n```\n[t-38](yard-ticket:t-38)"
        );
        assert_eq!(
            l("```\nx\n```  \nt-38"),
            "```\nx\n```  \n[t-38](yard-ticket:t-38)"
        );
    }

    #[test]
    fn an_id_of_any_length_a_ticket_can_have_is_linked() {
        assert_eq!(
            l("t-1000000000000 t-9223372036854775807"),
            "[t-1000000000000](yard-ticket:t-1000000000000) [t-9223372036854775807](yard-ticket:t-9223372036854775807)"
        );
    }

    #[test]
    fn a_backslash_before_a_wide_character_does_not_split_it() {
        assert_eq!(
            l("caf\\é t-1 \\日本"),
            "caf\\é [t-1](yard-ticket:t-1) \\日本"
        );
        assert_eq!(l("end\\"), "end\\");
    }

    #[test]
    fn a_code_span_runs_across_lines_and_a_fence_needs_fewer_than_four_spaces() {
        for s in ["`example\nt-38`", "``a\n` t-38\nb``"] {
            assert_eq!(l(s), s, "{s}");
        }
        // A blank line ends the paragraph: the span never closed, so the id links.
        assert_eq!(
            l("see `x\n\nt-38 `"),
            "see `x\n\n[t-38](yard-ticket:t-38) `"
        );
        assert_eq!(l("    ```\nt-38"), "    ```\n[t-38](yard-ticket:t-38)");
        assert_eq!(l("   ```\nt-38"), "   ```\nt-38");
    }

    #[test]
    fn brackets_that_are_not_a_link_leave_the_id_to_link() {
        assert_eq!(l("See [t-38]"), "See [[t-38](yard-ticket:t-38)]");
        assert_eq!(l("[a] and t-1"), "[a] and [t-1](yard-ticket:t-1)");
        assert_eq!(l("[x](http://a/b"), "[x](http://a/b");
        // A reference definition makes `[t-38]` a link, so its text is left.
        assert_eq!(
            l("See [t-38]\n\n[t-38]: http://a"),
            "See [t-38]\n\n[t-38]: http://a"
        );
        assert_eq!(
            l("[t-38][r] t-2\n\n[r]: http://a"),
            "[t-38][r] [t-2](yard-ticket:t-2)\n\n[r]: http://a"
        );
    }

    #[test]
    fn a_bare_url_is_left() {
        assert_eq!(
            l("https://example.com/t-38 t-1"),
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
            assert_eq!(l(s), s, "{s}");
        }
        assert_eq!(
            l("```\nt-1\n```\nt-2"),
            "```\nt-1\n```\n[t-2](yard-ticket:t-2)"
        );
    }

    #[test]
    fn a_fence_in_a_quote_or_a_list_is_code_too() {
        for s in [
            "> ```\n> #4469 t-38\n> ```",
            "- ```\n  #4469\n  ```",
            "1. ~~~\n   t-38\n   ~~~",
            "> - ```\n>   #4469\n>   ```",
        ] {
            assert_eq!(l(s), s, "{s}");
        }
        assert_eq!(
            l("> ```\n> t-1\n> ```\n> t-2"),
            "> ```\n> t-1\n> ```\n> [t-2](yard-ticket:t-2)"
        );
    }

    #[test]
    fn a_definition_inside_a_fence_defines_nothing() {
        assert_eq!(
            l("see [#4469]\n\n```\n[#4469]: https://example.com\n```"),
            "see [[#4469](yard-post:4469)]\n\n```\n[#4469]: https://example.com\n```"
        );
        // One outside a fence still does.
        assert_eq!(
            l("see [#4469]\n\n[#4469]: https://example.com"),
            "see [#4469]\n\n[#4469]: https://example.com"
        );
    }

    #[test]
    fn a_written_link_names_where_it_goes() {
        assert_eq!(Target::of("yard-ticket:t-38"), Some(Target::Ticket("t-38")));
        assert_eq!(Target::of("yard-post:4469"), Some(Target::Post(4469)));
        assert_eq!(
            Target::of("yard-decision:D-38-1"),
            Some(Target::Decision("t-38".into(), "D-38-1"))
        );
        assert_eq!(
            Target::of("yard-channel:eval"),
            Some(Target::Channel("eval"))
        );
        assert_eq!(Target::of("yard-role:design"), Some(Target::Role("design")));
        assert_eq!(Target::of("https://example.com"), None);
    }

    #[test]
    fn p_prefixed_post_number_links_to_the_post() {
        assert_eq!(l("see P-4469."), "see [P-4469](yard-post:4469).");
    }

    #[test]
    fn a_post_number_links_to_the_post() {
        assert_eq!(l("see #4469."), "see [#4469](yard-post:4469).");
        assert_eq!(l("(#7)"), "([#7](yard-post:7))");
        assert_eq!(l("#12\n#13"), "[#12](yard-post:12)\n[#13](yard-post:13)");
    }

    #[test]
    fn a_post_number_after_a_letter_digit_slash_hash_at_dot_or_dash_is_text() {
        for s in [
            "a#12",
            "1#12",
            "x/#12",
            "##12",
            "@#12",
            ".#12",
            "-#12",
            "#12a",
            "#12_",
            "#",
            "#99999999999999999999",
        ] {
            assert_eq!(l(s), s, "{s}");
        }
    }

    #[test]
    fn a_pull_request_or_issue_number_goes_to_github_and_never_to_a_post() {
        let k = known(Some("acme/yard"));
        assert_eq!(
            link("PR #1589 and pull request #3, issue #4", &k),
            "[PR #1589](https://github.com/acme/yard/pull/1589) and \
             [pull request #3](https://github.com/acme/yard/pull/3), \
             [issue #4](https://github.com/acme/yard/issues/4)"
        );
        assert_eq!(
            link("pr #2", &k),
            "[pr #2](https://github.com/acme/yard/pull/2)"
        );
        // With no repo the text stays text: `#1589` is not post 1589.
        for s in ["PR #1589", "pull request #3", "issue #4"] {
            assert_eq!(l(s), s, "{s}");
        }
    }

    #[test]
    fn a_written_repo_goes_to_its_github() {
        assert_eq!(
            l("acme/yard#1617"),
            "[acme/yard#1617](https://github.com/acme/yard/issues/1617)"
        );
        assert_eq!(
            l("PR other/app.rs#9"),
            "[PR other/app.rs#9](https://github.com/other/app.rs/pull/9)"
        );
        assert_eq!(
            link("issue acme/b#2", &known(Some("acme/yard"))),
            "[issue acme/b#2](https://github.com/acme/b/issues/2)"
        );
        for s in [
            "src/acme/yard#3",
            "a.acme/yard#3",
            "acme/yard#3x",
            "/yard#3",
        ] {
            assert_eq!(l(s), s, "{s}");
        }
    }

    #[test]
    fn only_an_owner_and_name_repo_is_known() {
        assert_eq!(Known::of(None, None, Some("yard")).repo, None);
        assert_eq!(
            Known::of(None, None, Some("acme/yard")).repo.as_deref(),
            Some("acme/yard")
        );
    }

    #[test]
    fn a_decision_links_to_its_ticket() {
        assert_eq!(l("per D-38-1."), "per [D-38-1](yard-decision:D-38-1).");
        for s in [
            "DECISION-links-1",
            "D-38",
            "D-38-",
            "xD-38-1",
            "D-38-1a",
            "D-x-1",
            "p-12",
            "P-",
            "P-12a",
            "xP-12",
            "logs/P-12",
            "src/P-12",
            "P-12-3",
            "P-99999999999999999999",
        ] {
            assert_eq!(l(s), s, "{s}");
        }
    }

    #[test]
    fn a_known_channel_or_role_links_and_an_unknown_one_is_text() {
        assert_eq!(
            l("in #eval and #old-notes, ask @design"),
            "in [#eval](yard-channel:eval) and [#old-notes](yard-channel:old-notes), ask \
             [@design](yard-role:design)"
        );
        assert_eq!(l("#general"), "[#general](yard-channel:general)");
        for s in [
            "#nowhere",
            "@nobody",
            "a@design.com",
            "x#eval",
            "#eval-x",
            "@design_x",
        ] {
            assert_eq!(l(s), s, "{s}");
        }
    }

    #[test]
    fn the_lists_the_app_loaded_are_what_is_known() {
        let nav: Nav =
            serde_json::from_str(crate::fixtures::nav::serve("/api/nav").unwrap()).unwrap();
        let k = Known::of(Some(&nav), None, None);
        assert!(k.channels.contains("eval") && k.roles.contains("design"));
        assert!(Known::of(None, None, None).channels.is_empty());
    }

    #[test]
    fn a_reference_in_code_or_a_link_stays_text() {
        let k = known(Some("acme/yard"));
        for s in [
            "run `yard show #4469` now",
            "`PR #3` `D-38-1` `#eval` `@design` `acme/yard#3` `P-4469`",
            "```\nP-4469\n```",
            "[P-4469](https://example.com)",
            "```\n#4469 @design\n```",
            "    #4469 indented",
            "[#4469 and @design](https://example.com)",
            "https://example.com/#12 and www.example.com/@design",
            "commit 689ac2c0, src/ui.rs:79",
        ] {
            assert_eq!(link(s, &k), s, "{s}");
        }
    }
}
