//! The box that starts a thread (console-api.md, Amendment 2026-12-07 (17)): the text, and the
//! roles and the channel it names. `@` opens a panel of roles and `#` a panel of channels; a pick
//! writes the name into the text. There is no role control and no chip: what a message is
//! addressed to is written in it.
//!
//! A pick counts while its name is still whole in the text. The box follows each edit, so a pick
//! moves with the text around it and is lost when its name is deleted or changed. A name typed
//! after Escape, or pasted, is plain text: the text is never read again for names.
//!
//! A role is written by its display name, else its id (app.md, Role names). The iPhone's plain
//! box keeps the name as typed or picked, and the send writes `@<id>` for it.
//!
//! `/` opens the skills pack the same way: a pick is sent in the thread's `skills`, and names no
//! place (`skills.rs`).
//!
//! Where the thread it starts goes is where the box stands, unless the text names somewhere else.

use crate::ui::Fit as _;
use std::ops::Range;

use rune::{Block, ClipboardContent, El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit, TextArea};
use serde::{Deserialize, Serialize};

use super::attach::Attached;
use super::display_names::{self, Display, Typed};
use super::model_pick::Picked;
use super::{links, rich, skills};
use crate::client::nav::Nav;
use crate::client::topics::{NewThread, To};

/// What a pick names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Named {
    /// A role tagged: `@<name>`.
    Tag(String),
    /// A role copied in: `cc @<name>`.
    Copy(String),
    /// A channel: `#<slug>`, `None` for General (`#general`).
    Channel(Option<String>),
    /// A skill: `/<name>`.
    Skill(String),
}

impl Named {
    /// The name as the text holds it.
    fn token(&self) -> String {
        match self {
            Named::Tag(role) | Named::Copy(role) => format!("@{role}"),
            Named::Channel(Some(slug)) => format!("#{slug}"),
            Named::Channel(None) => "#general".into(),
            Named::Skill(name) => format!("/{name}"),
        }
    }

    fn role(&self) -> Option<&str> {
        match self {
            Named::Tag(role) | Named::Copy(role) => Some(role),
            Named::Channel(_) | Named::Skill(_) => None,
        }
    }

    /// The pill the Mac's box draws it as: a role's id, or a skill's `/<name>`. A channel is text.
    fn pill(&self) -> Option<String> {
        match self {
            Named::Skill(_) => Some(self.token()),
            _ => self.role().map(str::to_owned),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Pick {
    named: Named,
    /// The byte where its token starts.
    at: usize,
    /// What the text holds for it, when that is not `named`'s token: a role's display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    written: Option<String>,
}

impl Pick {
    fn token(&self) -> String {
        self.written.clone().unwrap_or_else(|| self.named.token())
    }

    fn span(&self) -> Range<usize> {
        self.at..self.at + self.token().len()
    }
}

/// An open panel: the `@`, `#` or `/` that opened it, where it stands, and the row marked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Panel {
    pub(crate) sign: char,
    pub(crate) at: usize,
    pub(crate) marked: Mark,
    /// Something was pasted after the sign: a name written so is plain text, not a pick.
    pub(crate) pasted: bool,
}

/// A draft as it is kept between visits and launches: its text and what was picked in it, with
/// where each name stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Saved {
    text: String,
    picks: Vec<Pick>,
    /// The Mac box's Markdown, with its marks; `text` is its plain text, which the picks index.
    #[serde(default)]
    markdown: Option<String>,
    #[serde(default)]
    picked: Picked,
    /// The sign of a name still being typed at the end, not plain restored text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    unfinished: Option<usize>,
}

/// One row of a panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Choice {
    pub(crate) named: Named,
    /// What the row reads.
    pub(crate) shown: String,
    /// What a skill is for, after its name.
    pub(crate) detail: Option<String>,
}

/// The name that names every role. `yardd` expands it when the post is written (console-api.md,
/// Tags), so a box sends it as it sends a role's id.
pub(crate) const ALL: &str = "all";

/// `roles` with "all" after them, for a box that offers it: every box but a Direct one. It stands
/// with no role too: the nav may be out of date, and `yardd` knows the roles.
pub(crate) fn with_all(mut roles: Vec<String>) -> Vec<String> {
    if !roles.iter().any(|r| r == ALL) {
        roles.push(ALL.into());
    }
    roles
}

/// The row an `@` list marks: the one Up and Down moved to, else the first. A typed name that is
/// exactly "all" marks the "all" row instead, until the mark is moved from it (app.md, The box on
/// the Mac).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Mark {
    row: usize,
    /// Moved while the typed name was "all".
    on_all: bool,
    /// The owner moved the mark explicitly.
    moved: bool,
}

impl Mark {
    /// The marked one of `n` rows, where `all` is the row of "all".
    pub(crate) fn row(self, query: &str, all: Option<usize>, n: usize) -> usize {
        match all {
            Some(i) if !self.on_all && query.trim_end().eq_ignore_ascii_case(ALL) => i,
            _ => self.row.min(n.saturating_sub(1)),
        }
    }

    /// The mark one row down, or up, round the ends.
    pub(crate) fn step(self, down: bool, query: &str, all: Option<usize>, n: usize) -> Mark {
        let by = if down { 1 } else { n.saturating_sub(1) };
        Mark {
            row: (self.row(query, all, n) + by) % n.max(1),
            on_all: query.trim_end().eq_ignore_ascii_case(ALL),
            moved: true,
        }
    }
}

/// The roles and channels the panels list, from the nav.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Names {
    pub(crate) roles: Vec<String>,
    /// The roles' display names.
    pub(crate) display: Display,
    /// Current channels in the nav's order, each `(slug, name)`.
    pub(crate) channels: Vec<(String, String)>,
    /// Hidden channels and finished pieces of work, listed only once letters are typed.
    pub(crate) hidden: Vec<(String, String)>,
}

impl Names {
    pub(crate) fn of(nav: &Nav) -> Names {
        let mut roles: Vec<String> = nav.direct.iter().map(|d| d.role.clone()).collect();
        for role in nav.roles.keys() {
            if !roles.contains(role) {
                roles.push(role.clone());
            }
        }
        let mut channels = Vec::new();
        let mut hidden = Vec::new();
        for w in &nav.works {
            let pair = (w.slug.clone(), w.name.clone());
            match w.hidden {
                true => hidden.push(pair),
                false => channels.push(pair),
            }
        }
        Names {
            roles,
            display: nav.display_names(),
            channels,
            hidden,
        }
    }
}

/// A role or channel name continues with these: a name followed by one of them has changed.
fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '-' || c == '_'
}

#[derive(Clone)]
pub(crate) struct Draft {
    pub(crate) edit: TextEdit,
    /// The text after the last edit the box followed.
    last: String,
    picks: Vec<Pick>,
    pub(crate) panel: Option<Panel>,
    /// Where the box stands, and so where its message goes when the text names nowhere else:
    /// a channel, or a role's page. It is never written into the text.
    start: Option<Named>,
    /// The model and effort picked for the message, sent with it and kept with the draft.
    pub(crate) picked: Picked,
    /// The names of the last edit or key, which a pick from the panel is written with.
    names: Names,
}

impl Draft {
    /// An empty box.
    pub(crate) fn new() -> Draft {
        Draft {
            edit: TextEdit::new(String::new()),
            last: String::new(),
            picks: Vec::new(),
            panel: None,
            start: None,
            picked: Picked::default(),
            names: Names::default(),
        }
    }

    /// An empty box in a place: a channel, or a role's page. Its message goes there unless the
    /// text names elsewhere, and its empty text says where.
    pub(crate) fn at(start: Named) -> Draft {
        Draft::new().placed(start)
    }

    /// This draft in a place, as `at` starts one.
    pub(crate) fn placed(mut self, start: Named) -> Draft {
        self.start = Some(start);
        self
    }

    /// This draft with no place: its empty text is "New thread" and a message with no pick goes
    /// to General.
    pub(crate) fn unplaced(mut self) -> Draft {
        self.start = None;
        self
    }

    /// The box's empty text: where its message goes (console-api.md, the composer).
    pub(crate) fn empty_text(&self) -> String {
        match &self.start {
            None => "New thread".into(),
            Some(Named::Channel(None)) => "New thread in General".into(),
            Some(Named::Channel(Some(slug))) => format!("New thread in #{slug}"),
            Some(Named::Tag(role) | Named::Copy(role)) => {
                format!("Message {}", crate::ui::home::name(role))
            }
            // A box stands in a channel or on a role's page, never in a skill.
            Some(Named::Skill(_)) => "New thread".into(),
        }
    }

    /// The box's placeholder: its empty text while it holds nothing, else none.
    pub(crate) fn placeholder(&self, files: &[Attached]) -> String {
        placeholder(&self.edit, !files.is_empty(), self.empty_text())
    }

    /// What the draft keeps: its text and the picks whose names are whole in it.
    pub(crate) fn saved(&self) -> Saved {
        Saved {
            text: self.edit.text.clone(),
            picks: self.live().into_iter().cloned().collect(),
            markdown: self.edit.is_rich().then(|| rich::to_markdown(&self.edit)),
            picked: self.picked.clone(),
            unfinished: self
                .panel
                .as_ref()
                .filter(|p| {
                    matches!(p.sign, '@' | '/')
                        && !p.pasted
                        && self.edit.focus == self.edit.text.len()
                        && self.query().is_some()
                })
                .map(|p| p.at),
        }
    }

    /// A box holding `saved`, the caret at its end. A pick whose name is no longer whole where
    /// it was kept is dropped.
    pub(crate) fn restored(saved: Saved) -> Draft {
        let mut d = Draft::new();
        d.edit = saved
            .markdown
            .as_deref()
            .map(|md| {
                let mut e = rich::from_markdown(md, &[]);
                // The Markdown writes a pill as `@<id>`: a role written by name takes its name
                // back first, so the text is the kept one and the picks stand where they did.
                let mut picks: Vec<&Pick> = saved.picks.iter().collect();
                picks.sort_by_key(|p| p.at);
                for p in picks {
                    if let (Some(role), Some(written)) = (p.named.role(), &p.written) {
                        let id = p.named.token();
                        if e.text.get(p.at..).is_some_and(|t| t.starts_with(&id)) {
                            e.replace_with_pill(p.at..p.at + id.len(), role, written);
                        }
                    }
                }
                e
            })
            .filter(|e| e.text == saved.text)
            .unwrap_or_else(|| TextEdit::new(saved.text.clone()));
        d.edit.set_caret(saved.text.len());
        d.last = saved.text;
        d.picks = saved.picks;
        d.picked = saved.picked;
        d.panel = saved.unfinished.and_then(|at| {
            let sign = unfinished_sign(&d.edit.text, at)?;
            Some(Panel {
                sign,
                at,
                marked: Mark::default(),
                pasted: false,
            })
        });
        d.picks = d.live().into_iter().cloned().collect();
        if d.edit.is_rich() {
            for p in d.picks.clone() {
                if let Some(pill) = p.named.pill()
                    && p.written.is_none()
                {
                    let token = p.token();
                    d.edit
                        .replace_with_pill(p.at..p.at + token.len(), pill, &token);
                }
            }
            d.edit.set_caret(d.last.len());
        }
        d
    }

    #[cfg(test)]
    pub(crate) fn text(&self) -> &str {
        &self.edit.text
    }

    /// Adds `words` at the end, the caret after them, as if typed.
    pub(crate) fn append(&mut self, words: &str) {
        self.edit.text.push_str(words);
        self.edit.anchor = self.edit.text.len();
        self.edit.focus = self.edit.text.len();
        self.last = self.edit.text.clone();
    }

    /// Puts `quote` (a `> ` line and a blank one) before the text, unless the text starts with it.
    pub(crate) fn quote(&mut self, quote: &str) {
        if !self.edit.text.starts_with(quote) {
            self.edit.text.insert_str(0, quote);
            for p in &mut self.picks {
                p.at += quote.len();
            }
        }
        self.edit.anchor = self.edit.text.len();
        self.edit.focus = self.edit.text.len();
        self.last = self.edit.text.clone();
    }

    /// Makes the text lead with `reference` (such as `t-38:`), keeping the rest: right after a
    /// leading `@role` mention, else at the start. Left alone when it already leads with it.
    pub(crate) fn lead_with(&mut self, reference: &str) {
        let t = &self.edit.text;
        let start = t.len() - t.trim_start().len();
        let mut at = start;
        let mut words = format!("{reference} ");
        if let Some(name) = t[start..].strip_prefix('@') {
            // A picked name may hold spaces.
            let picked = self
                .live()
                .iter()
                .find(|p| p.at == start)
                .map(|p| p.span().end);
            let name_end = picked
                .unwrap_or_else(|| start + 1 + name.find(|c: char| !word(c)).unwrap_or(name.len()));
            let rest = &t[name_end..];
            at = name_end + (rest.len() - rest.trim_start().len());
            if at == name_end {
                words.insert(0, ' ');
            }
        }
        if t[at..].starts_with(reference) {
            return;
        }
        self.edit.text.insert_str(at, &words);
        for p in self.picks.iter_mut().filter(|p| p.at >= at) {
            p.at += words.len();
        }
        self.edit.anchor = self.edit.text.len();
        self.edit.focus = self.edit.text.len();
        self.last = self.edit.text.clone();
    }

    /// Nothing is written but the roles and channel picked: Send has no message to send. A
    /// skill alone is one.
    pub(crate) fn blank(&self) -> bool {
        let mut t = self.edit.text.clone();
        let mut spans: Vec<Range<usize>> = self
            .live()
            .into_iter()
            .filter(|p| !matches!(p.named, Named::Skill(_)))
            .map(|p| {
                let mut span = p.span();
                if matches!(p.named, Named::Copy(_)) && t[..span.start].ends_with("cc ") {
                    span.start -= 3;
                }
                span
            })
            .collect();
        spans.sort_by_key(|s| std::cmp::Reverse(s.start));
        for span in spans {
            t.replace_range(span, "");
        }
        t.trim().is_empty()
    }

    /// Whether `p`'s name is whole where it stands: spelled as picked, and not run on.
    fn whole(&self, p: &Pick) -> bool {
        let t = &self.edit.text;
        let span = p.span();
        // A pick written as something other than its id was made by a display name.
        let named = p.written.is_some();
        if t.get(span.clone()) != Some(p.token().as_str()) {
            return false;
        }
        if let Named::Skill(_) = p.named {
            return skills::ends(&t[span.end..]);
        }
        !t[span.end..]
            .chars()
            .next()
            .is_some_and(|c| display_names::runs_on(c, named))
    }

    /// The picks whose names are still whole in the text, in the order they stand.
    fn live(&self) -> Vec<&Pick> {
        // The plain box writes a display name as an id only where it is a mention, so a name
        // picks only there too (D-1448-1).
        // A skill picks only outside code and links, as its pill does.
        let (mentions, slashes) = match self.edit.is_rich() {
            true => Default::default(),
            false => (
                links::mentions(&self.edit.text),
                links::skills(&self.edit.text),
            ),
        };
        let mut out: Vec<&Pick> = self
            .picks
            .iter()
            .filter(|p| self.whole(p))
            .filter(|p| {
                self.edit.is_rich()
                    || match p.named {
                        Named::Skill(_) => slashes.contains(&p.at),
                        _ => p.written.is_none() || mentions.contains(&p.at),
                    }
            })
            .collect();
        out.sort_by_key(|p| p.at);
        out
    }

    /// What the picks name, in order.
    pub(crate) fn named(&self) -> Vec<Named> {
        self.live().into_iter().map(|p| p.named.clone()).collect()
    }

    /// Follows an edit of the text: moves the picks and the panel with the text around them,
    /// drops what the edit touched, and opens, narrows, picks from or closes the panel.
    /// `new_thread` lets `#` open the channels.
    pub(crate) fn changed(&mut self, names: &Names, new_thread: bool) {
        if self.edit.is_rich() {
            // Typed Markdown becomes marks; `@role` stays this box's own pick.
            rich::typed(&mut self.edit, &self.last, &[], &Default::default(), None);
        }
        self.names = names.clone();
        self.follow_text(new_thread, true);
    }

    /// `changed` for text put in as it stands (a paste): nothing in it is read as typed. A paste,
    /// even of one character, closes an open list and opens none, so a name part pasted and the
    /// rest typed is text, and a pasted `@` starts no name.
    pub(crate) fn pasted(&mut self, names: &Names, new_thread: bool) {
        self.panel = None;
        self.names = names.clone();
        self.follow_text(new_thread, false);
    }

    fn follow_text(&mut self, new_thread: bool, typed: bool) {
        let now = self.edit.text.clone();
        if now == self.last {
            return self.follow_caret();
        }
        let old = std::mem::replace(&mut self.last, now.clone());
        let (start, old_end, new_end) = diff(&old, &now);
        self.shift(start, old_end, new_end);
        // A name changed is unpicked for good: spelling it back does not bring the pick back.
        let kept: Vec<Pick> = self
            .picks
            .iter()
            .filter(|p| self.whole(p))
            .cloned()
            .collect();
        self.picks = kept;
        let inserted = &now[start..new_end];
        if typed
            && self.panel.is_none()
            && old_end == start
            && (inserted == "@" || inserted == "#" || inserted == "/")
        {
            let sign = inserted.chars().next().unwrap_or('@');
            if sign == '@'
                || (sign == '#' && new_thread)
                || (sign == '/' && skills::opens(&self.edit, start))
            {
                self.panel = Some(Panel {
                    sign,
                    at: start,
                    marked: Mark::default(),
                    pasted: false,
                });
            }
            return;
        }
        if self.query().is_none() {
            self.panel = None;
        }
        if inserted.chars().count() > 1
            && let Some(panel) = &mut self.panel
        {
            panel.pasted = true;
        }
        // A whole name typed and then what ends it picks it. A pasted one does not.
        let one_typed = old_end == start && inserted.chars().count() == 1;
        let (Some((sign, at, pasted)), Some(query)) = (
            self.panel.as_ref().map(|p| (p.sign, p.at, p.pasted)),
            self.query().map(str::to_owned),
        ) else {
            return;
        };
        if sign == '@' {
            let (roles, display) = (&self.names.roles, &self.names.display);
            let found = (one_typed && !pasted)
                .then(|| display_names::typed(&query, roles, display, false, false));
            if let Some(Typed::Role(m)) = found {
                let (role, len, named) = (m.id.to_owned(), m.len, m.named);
                self.panel = None;
                self.take(at, role, len, named);
            } else if !display_names::open(&query, roles, display) {
                self.panel = None;
            }
            return;
        }
        if sign == '/' {
            if !skills::open(&query) {
                self.panel = None;
                if one_typed && !pasted && query.ends_with(char::is_whitespace) {
                    self.take_skill(at);
                }
            }
            return;
        }
        if let Some(name) = query.strip_suffix(' ')
            && one_typed
            && inserted == " "
            && !pasted
            && !name.is_empty()
            && !name.contains(char::is_whitespace)
            && let Some(c) = self
                .choices(&self.names)
                .into_iter()
                .find(|c| c.named.token()[1..].eq_ignore_ascii_case(name))
        {
            let caret = self.edit.focus;
            self.panel = None;
            self.put(c.named, at..caret);
        } else if query.contains(char::is_whitespace) {
            self.panel = None;
        }
    }

    /// Picks the role typed after the `@` at `at`: `len` bytes of name, or of its id. The plain
    /// box keeps a display name as typed; the Mac's makes its pill.
    fn take(&mut self, at: usize, role: String, len: usize, named: bool) {
        let end = at + 1 + len;
        let typed = self.edit.text[at..end].to_owned();
        let tag = Named::Tag(role);
        if self.edit.is_rich() {
            if !rich::name_counts(&self.edit, at) {
                return;
            }
            let spaced = self.edit.text[end..].starts_with(' ');
            self.write(tag, at..end + usize::from(spaced), spaced);
            return;
        }
        if !links::mentions(&self.edit.text).contains(&at) {
            return;
        }
        let token = tag.token();
        if !named && typed != token {
            self.splice(at..end, &token);
        }
        let written = (named && typed != token).then_some(typed);
        self.record(tag, at, written);
    }

    /// Whether the open list is the skills'.
    pub(crate) fn lists_skills(&self) -> bool {
        self.panel.as_ref().is_some_and(|p| p.sign == '/')
    }

    /// The key of the marked row of the open list of skills, which may be scrolled out of sight.
    pub(crate) fn marked_skill(&self, names: &Names) -> Option<String> {
        let panel = self.panel.as_ref().filter(|p| p.sign == '/')?;
        let rows = self.choices(names);
        let row = panel.marked.row(self.query()?, None, rows.len());
        Some(row_key(&rows.get(row)?.named.token()))
    }

    /// Picks the skill whose whole name was typed after the `/` at `at`. The Mac's box makes its
    /// pill; the plain box keeps it as typed.
    fn take_skill(&mut self, at: usize) {
        let Some(name) = self.edit.text.get(at + 1..).and_then(skills::named) else {
            return;
        };
        if !skills::counts(&self.edit, at) {
            return;
        }
        let end = at + 1 + name.len();
        let skill = Named::Skill(name);
        if self.edit.is_rich() {
            return self.write(skill, at..end, false);
        }
        let typed = self.edit.text[at..end].to_owned();
        let written = (typed != skill.token()).then_some(typed);
        self.record(skill, at, written);
    }

    /// The caret has left the name after an open `@` or `/`, or the text is being sent: the longest
    /// name or id there is picked.
    fn settle(&mut self) {
        let Some(panel) = self.panel.take() else {
            return;
        };
        if panel.pasted {
            return;
        }
        if panel.sign == '/' {
            return self.take_skill(panel.at);
        }
        let Some(after) = self
            .edit
            .text
            .get(panel.at..)
            .and_then(|t| t.strip_prefix('@'))
        else {
            return;
        };
        let line = after.split('\n').next().unwrap_or_default();
        let (roles, display) = (&self.names.roles, &self.names.display);
        if let Typed::Role(m) = display_names::typed(line, roles, display, false, true) {
            let (role, len, named) = (m.id.to_owned(), m.len, m.named);
            self.take(panel.at, role, len, named);
        }
    }

    /// Closes the panel when the caret has left its name, or the sign that opened it is gone.
    fn follow_caret(&mut self) {
        let Some(panel) = &self.panel else {
            return;
        };
        let left = match self.query() {
            None => true,
            Some(q) => match panel.sign {
                '@' => !display_names::open(q, &self.names.roles, &self.names.display),
                '/' => !skills::open(q),
                _ => false,
            },
        };
        if left {
            self.settle();
        }
    }

    /// What is typed after the panel's sign, up to the caret; `None` when the panel is closed
    /// or the caret is not after its sign.
    fn query(&self) -> Option<&str> {
        let p = self.panel.as_ref()?;
        let t = &self.edit.text;
        if !t[p.at..].starts_with(p.sign) {
            return None;
        }
        t.get(p.at + 1..self.edit.focus)
    }

    /// Moves the picks and the panel for an edit that replaced `start..old_end` of the old text
    /// with `start..new_end` of the new one. A pick or panel the edit touched is dropped.
    fn shift(&mut self, start: usize, old_end: usize, new_end: usize) {
        let moved = |at: usize, end: usize| -> Option<usize> {
            if end <= start {
                Some(at)
            } else if at >= old_end {
                Some(at + new_end - old_end)
            } else {
                None
            }
        };
        self.picks = std::mem::take(&mut self.picks)
            .into_iter()
            .filter_map(|mut p| {
                let span = p.span();
                p.at = moved(span.start, span.end)?;
                Some(p)
            })
            .collect();
        if let Some(panel) = &mut self.panel {
            // The panel's sign is one byte; text typed after it is its query, not an edit of it.
            match moved(panel.at, panel.at + 1) {
                Some(at) => panel.at = at,
                None => self.panel = None,
            }
        }
    }

    /// Replaces `range` of the text with `with` and puts the caret after it.
    fn splice(&mut self, range: Range<usize>, with: &str) {
        let mut t = self.edit.text.clone();
        let caret = self.edit.focus;
        t.replace_range(range.clone(), with);
        let new_end = range.start + with.len();
        let caret = if caret >= range.end {
            caret + new_end - range.end
        } else if caret > range.start {
            new_end
        } else {
            caret
        };
        self.shift(range.start, range.end, new_end);
        // Amended, not replaced, so the marks around the change stay.
        self.edit.amend_text(t.clone());
        self.edit.anchor = caret;
        self.edit.focus = caret;
        self.last = t;
    }

    /// Writes `named` and a space over `range`, and records the pick.
    fn put(&mut self, named: Named, range: Range<usize>) {
        self.write(named, range, true);
    }

    /// `put`, with the space after the name when `space`.
    fn write(&mut self, named: Named, range: Range<usize>, space: bool) {
        let token = match named.role() {
            Some(role) => display_names::mention(role, &self.names.display),
            None => named.token(),
        };
        let (prefix, offset) = match named {
            Named::Copy(_) => ("cc ", 3),
            _ => ("", 0),
        };
        let after = if space { " " } else { "" };
        self.splice(range.clone(), &format!("{prefix}{token}{after}"));
        let at = range.start + offset;
        if self.edit.is_rich()
            && let Some(pill) = named.pill()
        {
            // On the Mac a role is a pill (app.md, The box on the Mac), sent as its `@role`, and
            // a skill one sent as its `/name`.
            let caret = self.edit.focus;
            self.edit
                .replace_with_pill(at..at + token.len(), pill, &token);
            self.edit.set_caret(caret);
        }
        let written = (token != named.token()).then_some(token);
        self.record(named, at, written);
    }

    /// Records a pick standing at `at`. A role is tagged or copied, never both, and a thread is
    /// in one channel: an earlier pick of the same role, or of any channel, is removed with its
    /// text.
    fn record(&mut self, named: Named, at: usize, written: Option<String>) {
        self.picks.push(Pick {
            named: named.clone(),
            at,
            written,
        });
        let replaced: Vec<Pick> = self
            .live()
            .into_iter()
            .filter(|p| p.at != at)
            .filter(|p| match (&p.named, &named) {
                (Named::Channel(_), Named::Channel(_)) => true,
                (a, b) => a.role().is_some() && a.role() == b.role() && a != b,
            })
            .cloned()
            .collect();
        for old in replaced.into_iter().rev() {
            self.remove(&old);
        }
    }

    /// Removes a pick and its text: its name, the `cc ` before a copied one, and one space after.
    fn remove(&mut self, pick: &Pick) {
        let t = &self.edit.text;
        let mut span = pick.span();
        if matches!(pick.named, Named::Copy(_)) && t[..span.start].ends_with("cc ") {
            span.start -= 3;
        }
        if t[span.end..].starts_with(' ') {
            span.end += 1;
        }
        self.picks.retain(|p| p != pick);
        self.splice(span, "");
    }

    /// The panel's rows: roles for `@`; for `#`, current channels then General, and once letters
    /// are typed the hidden ones after them; for `/`, the pack's skills. Letters narrow it.
    pub(crate) fn choices(&self, names: &Names) -> Vec<Choice> {
        let (Some(panel), Some(query)) = (&self.panel, self.query()) else {
            return Vec::new();
        };
        let q = query.trim_end().to_lowercase();
        let starts = |s: &str| s.to_lowercase().starts_with(&q);
        if panel.sign == '/' {
            return skills::choices(query)
                .into_iter()
                .map(|s| Choice {
                    shown: s.name.clone(),
                    named: Named::Skill(s.name),
                    detail: Some(s.description),
                })
                .collect();
        }
        if panel.sign == '@' {
            return names
                .roles
                .iter()
                .filter(|r| display_names::listed(r, &names.display, &q))
                .map(|r| Choice {
                    named: Named::Tag(r.clone()),
                    shown: super::home::name(r),
                    detail: None,
                })
                .collect();
        }
        let channel = |(slug, name): &(String, String)| Choice {
            named: Named::Channel(Some(slug.clone())),
            shown: name.clone(),
            detail: None,
        };
        let mut out: Vec<Choice> = names
            .channels
            .iter()
            .filter(|(s, n)| starts(s) || starts(n))
            .map(channel)
            .collect();
        if starts("general") {
            out.push(Choice {
                named: Named::Channel(None),
                shown: "General".into(),
                detail: None,
            });
        }
        if !q.is_empty() {
            out.extend(
                names
                    .hidden
                    .iter()
                    .filter(|(s, n)| starts(s) || starts(n))
                    .map(channel),
            );
        }
        out
    }

    /// Picks a panel row with the names of the nav at the time of the pick.
    pub(crate) fn pick_with_names(&mut self, named: Named, names: &Names) {
        self.names = names.clone();
        self.pick(named);
    }

    /// Picks `named` from the open panel: writes it over the sign and what was typed after it,
    /// and closes the panel.
    fn pick(&mut self, named: Named) {
        let Some(panel) = self.panel.take() else {
            return;
        };
        let end = self.edit.focus.max(panel.at + 1);
        self.put(named, panel.at..end);
    }

    /// A key while the panel is open: Escape closes it, Enter and Tab pick the marked row, Up and Down
    /// move the mark. Returns whether the key was the panel's.
    pub(crate) fn key(&mut self, names: &Names, ev: &KeyEvent) -> bool {
        self.names = names.clone();
        let rows = self.choices(names);
        let query = self.query().unwrap_or_default().to_owned();
        let all = all_row(&rows);
        let Some(panel) = self.panel.as_mut() else {
            return false;
        };
        let n = rows.len();
        // The pack read since has no skill by this name: the list is closed.
        if panel.sign == '/' && n == 0 && !skills::loading() {
            self.panel = None;
            return false;
        }
        match ev.key {
            Key::Escape => self.panel = None,
            Key::Down | Key::Up if n > 0 => {
                panel.marked = panel.marked.step(ev.key == Key::Down, &query, all, n);
            }
            // Tab picks as Return does; Shift-Tab is still the way back through the controls.
            Key::Enter | Key::Tab
                if !(ev.mods.shift || ev.mods.cmd || ev.mods.alt || ev.mods.ctrl) =>
            {
                if query.is_empty() && n == 1 && all == Some(0) && !panel.marked.moved {
                    self.panel = None;
                } else {
                    match rows.get(panel.marked.row(&query, all, n)) {
                        Some(c) => self.pick(c.named.clone()),
                        None => self.panel = None,
                    }
                }
            }
            _ => return false,
        }
        true
    }

    /// Picks a name still waiting for its end, as Send does.
    pub(crate) fn finish(&mut self, names: &Names) {
        self.names = names.clone();
        self.settle();
    }

    /// The new thread as it is sent, with the nav's names of now: a name still waiting for its
    /// end is picked, and the plain box's display names are written as ids.
    pub(crate) fn sending(&self, names: &Names) -> NewThread {
        let mut d = self.clone();
        d.finish(names);
        if !d.edit.is_rich() {
            d.reread();
        }
        let mut new = d.new_thread();
        if !d.edit.is_rich() {
            new.text = links::mentions_to_ids(&new.text, &names.roles, &names.display);
        }
        new
    }

    /// Reads each pick made by a display name again, with the nav's names of now, so it names
    /// who the text sent does (D-1448-1). A name that is no role's any more picks nobody.
    fn reread(&mut self) {
        let (text, names) = (&self.edit.text, &self.names);
        self.picks.retain_mut(|p| {
            let Some(written) = &p.written else {
                return true;
            };
            if let Named::Skill(_) = p.named {
                return true;
            }
            if text.get(p.at..p.at + written.len()) != Some(written.as_str()) {
                return true;
            }
            let rest = &text[p.at + 1..];
            let Some(m) = display_names::longest(rest, &names.roles, &names.display, true) else {
                return false;
            };
            if let Named::Tag(role) | Named::Copy(role) = &mut p.named {
                *role = m.id.to_owned();
                p.written = Some(text[p.at..p.at + 1 + m.len].to_owned());
            }
            true
        });
    }

    /// The new thread the text and its picks give ("Where a new thread goes").
    pub(crate) fn new_thread(&self) -> NewThread {
        let mut channel = None;
        let mut tags: Vec<String> = Vec::new();
        let mut cc: Vec<String> = Vec::new();
        let mut skills: Vec<String> = Vec::new();
        // The place is where the message goes when the text picks nothing to replace it: a
        // channel picked in the text replaces any place, a role picked replaces a role's page,
        // and a Copy alone leaves the place be. A channel's place keeps the roles picked.
        let picks = self.named();
        let place = self.start.clone().filter(|s| {
            !picks.iter().any(|p| {
                matches!(p, Named::Channel(_)) || matches!((s, p), (Named::Tag(_), Named::Tag(_)))
            })
        });
        for named in place.into_iter().chain(picks) {
            match named {
                Named::Channel(c) => channel = Some(c),
                Named::Tag(r) if !tags.contains(&r) => tags.push(r),
                Named::Copy(r) if !cc.contains(&r) => cc.push(r),
                Named::Skill(s) if !skills.contains(&s) => skills.push(s),
                _ => {}
            }
        }
        cc.retain(|r| !tags.contains(r));
        let text = rich::to_markdown(&self.edit).trim().to_owned();
        let new = match channel {
            Some(Some(slug)) => NewThread {
                text,
                work: Some(slug),
                to: None,
                tags,
                cc,
                files: Vec::new(),
                ..NewThread::default()
            },
            Some(None) if tags.len() == 1 => NewThread {
                text,
                work: None,
                to: None,
                tags,
                cc,
                files: Vec::new(),
                ..NewThread::default()
            },
            _ => {
                let to = match tags.len() {
                    0 => None,
                    1 => Some(To::One(tags.remove(0))),
                    _ => Some(To::Many(std::mem::take(&mut tags))),
                };
                NewThread {
                    text,
                    work: None,
                    to,
                    tags,
                    cc,
                    files: Vec::new(),
                    ..NewThread::default()
                }
            }
        };
        NewThread {
            model: self.picked.model.clone(),
            effort: self.picked.effort.clone(),
            skills,
            ..new
        }
    }
}

impl Default for Draft {
    fn default() -> Self {
        Draft::new()
    }
}

/// Where `new` differs from `old`: the common start, and the end of the changed part in each.
pub(super) fn diff(old: &str, new: &str) -> (usize, usize, usize) {
    let mut start = old
        .bytes()
        .zip(new.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(start) || !new.is_char_boundary(start) {
        start -= 1;
    }
    let room = old.len().min(new.len()) - start;
    let mut tail = old
        .bytes()
        .rev()
        .zip(new.bytes().rev())
        .take(room)
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(old.len() - tail) || !new.is_char_boundary(new.len() - tail) {
        tail -= 1;
    }
    (start, old.len() - tail, new.len() - tail)
}

/// The key of the row that picks `token`, a name with its sign.
fn row_key(token: &str) -> String {
    format!("choice-{}", &token[1..])
}

/// The sign at `at` of `text` when what follows it, to the end, is one line: a name a kept draft
/// was left in the middle of.
pub(super) fn unfinished_sign(text: &str, at: usize) -> Option<char> {
    let rest = text.get(at..)?;
    rest.chars()
        .next()
        .filter(|c| matches!(c, '@' | '/') && !rest.contains('\n'))
}

/// Where the "all" row stands in `rows`.
fn all_row(rows: &[Choice]) -> Option<usize> {
    rows.iter()
        .position(|c| matches!(&c.named, Named::Tag(role) if role == ALL))
}

/// What a `/` list says before the pack is read.
pub(super) const LOADING_SKILLS: &str = "Loading skills";

/// The frame of the list above a box, for `@`, `#` and `/`, in a new thread's box and a reply's.
pub(super) fn list(key: &'static str, k: &Kit) -> El {
    col()
        .key(key)
        // A pick leaves the caret in the box, so typing goes on after it.
        .preserve_focus_on_press(true)
        .w_full()
        .py(4.0)
        .radius(10.0)
        .fill(k.c.bg_deep)
        .border(1.0, k.c.border_muted)
}

/// A list that may hold a whole pack: it scrolls past this height, which leaves the box in the
/// Mac's window at the largest text size.
pub(super) fn scrolled(list: El) -> El {
    list.max_h(220.0).scroll(ScrollSpec::default())
}

/// The list's one line when it has no rows.
pub(super) fn list_note(words: &'static str, k: &Kit) -> El {
    text(words)
        .font(k.ty.small)
        .color(k.c.text_muted)
        .px(12.0)
        .py(6.0)
}

/// A row of the list, shaded when `marked`; `detail` follows what it reads, on the same line.
pub(super) fn list_row(
    key: String,
    shown: &str,
    detail: Option<&str>,
    marked: bool,
    k: &Kit,
) -> El {
    let name = text(shown.to_owned()).font(k.ty.ui).color(k.c.text_base);
    let line = row()
        .key(key)
        .w_full()
        .px(12.0)
        .py(6.0)
        .center_y()
        .role("button");
    let line = match detail {
        None => line.label(shown.to_owned()).child(name.grow(1.0).fit(k)),
        Some(detail) => line
            .shrink_by(0.0)
            .gap(8.0)
            .label(format!("{shown}, {detail}"))
            .child(name.shrink_by(0.0))
            .child(
                text(detail.to_owned())
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .grow(1.0)
                    .min_w(0.0)
                    .fit(k),
            ),
    };
    match marked {
        true => line.fill(k.c.bg_base),
        false => line,
    }
}

/// The panel above the box: one row per choice, the marked one shaded. A role's row ends in
/// "Copy", which copies the role in.
pub(crate) fn panel<S: 'static>(
    draft: &Draft,
    names: &Names,
    pick: fn(&mut S, Named),
    k: &Kit,
) -> Option<El> {
    let panel = draft.panel.as_ref()?;
    let rows = draft.choices(names);
    if rows.is_empty() {
        let none = match panel.sign {
            '@' => "No role by that name",
            '/' if skills::loading() => LOADING_SKILLS,
            '/' => return None,
            _ => "No channel by that name",
        };
        return Some(list("compose-panel", k).child(list_note(none, k)));
    }
    let mut out = list("compose-panel", k);
    if panel.sign == '/' {
        out = scrolled(out);
    }
    let query = draft.query().unwrap_or_default();
    let marked = panel.marked.row(query, all_row(&rows), rows.len());
    for (i, c) in rows.into_iter().enumerate() {
        let token = c.named.token();
        let named = c.named.clone();
        let key = row_key(&token);
        let mut line = list_row(key, &c.shown, c.detail.as_deref(), i == marked, k)
            .gap(8.0)
            .on_press(move |st: &mut S| pick(st, named.clone()));
        // A copied "cc @all" would read as reaching every role and reach none (app.md).
        if let Named::Tag(role) = &c.named
            && role != ALL
        {
            let copy = Named::Copy(role.clone());
            line = line.child(
                Button::new("Copy")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |st: &mut S| pick(st, copy.clone()))
                    .build(k)
                    .key(format!("copy-{role}"))
                    // The panel closes when this is pressed, and focus falls to the first thing
                    // that can take it: with the attach buttons ahead of the box, one of them
                    // and not the box. Pressed by a click, it leaves the caret where it was.
                    .keyboard_focus_only(),
            );
        }
        out = out.child(line);
    }
    Some(out)
}

/// What the box does: each edit, key, send and paste, and the buttons that attach files.
pub(crate) struct Hooks<S> {
    /// The box's text, or `None` once its screen has gone: Rune may call it late, as a leaving
    /// screen slides off, and then drops the event (t-1255).
    pub(crate) edit: fn(&mut S) -> Option<&mut TextEdit>,
    pub(crate) changed: fn(&mut S),
    pub(crate) key: fn(&mut S, &KeyEvent, &mut Tx) -> bool,
    pub(crate) send: fn(&mut S),
    /// A paste the box hands over first: it returns whether it took it.
    pub(crate) paste: fn(&mut S, &ClipboardContent, &mut Tx) -> bool,
}

/// What a box draws as its placeholder: `words` while it holds nothing, and nothing once it holds
/// text, a file, or a list, quote or code block mark started with no text yet. Rune draws the
/// placeholder whenever the edit's text is empty, and a mark is not text (t-1001).
pub(crate) fn placeholder(edit: &TextEdit, files: bool, words: String) -> String {
    match edit.text.is_empty() && edit.active_block() == Block::Paragraph && !files {
        true => words,
        false => String::new(),
    }
}

/// The text box, named "New thread", with `placeholder` while empty; the caller sizes it.
pub(crate) fn area<S: 'static>(
    draft: &Draft,
    sending: bool,
    placeholder: &str,
    hooks: Hooks<S>,
) -> TextArea {
    let Hooks {
        edit,
        changed,
        key,
        send,
        paste,
    } = hooks;
    TextArea::new(&draft.edit)
        .placeholder(placeholder)
        .label("New thread")
        .width(None)
        .read_only(sending)
        .on_edit_opt(edit)
        .on_change(move |st: &mut S, _| changed(st))
        .on_key_preview(move |st: &mut S, ev: &KeyEvent, tx: &mut Tx| key(st, ev, tx))
        .on_submit(move |st: &mut S, _| send(st))
        .on_input_paste(paste)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Names {
        Names {
            roles: vec!["surveyor".into(), "switchyard".into(), "flywheel".into()],
            display: Display::new(),
            channels: vec![
                ("eval".into(), "Evaluation".into()),
                ("general".into(), "A work called general".into()),
            ],
            hidden: vec![("old-work".into(), "Old work".into())],
        }
    }

    /// Types `s` at the caret, one character at a time, as the box sees it.
    fn typed(d: &mut Draft, s: &str, new_thread: bool) {
        for c in s.chars() {
            d.edit.insert(&c.to_string());
            d.changed(&names(), new_thread);
        }
    }

    fn pasted(d: &mut Draft, s: &str) {
        d.edit.insert(s);
        d.changed(&names(), true);
    }

    fn backspace(d: &mut Draft, n: usize) {
        for _ in 0..n {
            let at = d.edit.focus;
            let prev = d.edit.text[..at].chars().next_back().unwrap().len_utf8();
            let mut t = d.edit.text.clone();
            t.replace_range(at - prev..at, "");
            d.edit.replace_text(t);
            d.edit.anchor = at - prev;
            d.edit.focus = at - prev;
            d.changed(&names(), true);
        }
    }

    fn esc(d: &mut Draft) -> bool {
        d.key(
            &names(),
            &KeyEvent {
                key: Key::Escape,
                mods: Default::default(),
            },
        )
    }

    fn enter(d: &mut Draft) -> bool {
        d.key(
            &names(),
            &KeyEvent {
                key: Key::Enter,
                mods: Default::default(),
            },
        )
    }

    /// `night` shown as "Night", `design` as "Night Owl".
    fn owls() -> Names {
        Names {
            roles: vec!["night".into(), "design".into()],
            display: [
                ("night".to_owned(), "Night".to_owned()),
                ("design".to_owned(), "Night Owl".to_owned()),
            ]
            .into(),
            ..names()
        }
    }

    /// The Mac's box.
    fn rich_box() -> Draft {
        let mut d = Draft::new();
        d.edit = rich::rich(d.edit);
        d
    }

    fn owl_typed(d: &mut Draft, s: &str) {
        for c in s.chars() {
            d.edit.insert(&c.to_string());
            d.changed(&owls(), true);
        }
    }

    #[test]
    fn a_role_typed_by_its_display_name_is_sent_as_its_id() {
        for (words, kept, sent, tag) in [
            ("@Night Owl hi", "@Night Owl hi", "@design hi", "design"),
            ("@night owl, hi", "@night owl, hi", "@design, hi", "design"),
            ("@Night ok", "@Night ok", "@night ok", "night"),
            ("@Night, hi", "@Night, hi", "@night, hi", "night"),
            // Sent while the panel still waits for a longer name.
            ("@Night", "@Night", "@night", "night"),
        ] {
            for start in [Draft::new(), rich_box()] {
                let rich = start.edit.is_rich();
                let mut d = start;
                owl_typed(&mut d, words);
                let new = d.sending(&owls());
                assert_eq!(new.to, Some(To::One(tag.into())), "{words} {rich}");
                assert_eq!(new.text, sent, "{words} {rich}");
                if !rich {
                    assert_eq!(d.text(), kept, "{words}");
                }
            }
        }
    }

    #[test]
    fn a_partial_display_name_names_nobody() {
        let mut d = Draft::new();
        owl_typed(&mut d, "@Nigh hi");
        let new = d.sending(&owls());
        assert_eq!(new.to, None);
        assert_eq!(new.text, "@Nigh hi");
    }

    #[test]
    fn a_picked_display_name_is_kept_with_the_draft() {
        for start in [Draft::new(), rich_box()] {
            let rich = start.edit.is_rich();
            let mut d = start;
            owl_typed(&mut d, "@des");
            d.pick(Named::Tag("design".into()));
            assert_eq!(d.text(), "@Night Owl ", "{rich}");
            owl_typed(&mut d, "hi");

            let d = Draft::restored(d.saved());
            assert_eq!(d.text(), "@Night Owl hi", "{rich}");
            assert_eq!(d.named(), [Named::Tag("design".into())], "{rich}");
            assert_eq!(d.sending(&owls()).text, "@design hi", "{rich}");
        }
    }

    #[test]
    fn a_hyphen_or_an_underscore_ends_a_display_name() {
        for mark in ['-', '_'] {
            for start in [Draft::new(), rich_box()] {
                let rich = start.edit.is_rich();
                let mut d = start;
                owl_typed(&mut d, &format!("@Night Owl{mark} hi"));
                let new = d.sending(&owls());
                // The text goes as markdown, which escapes an underscore in the Mac's box.
                let text = format!("@design{mark} hi");
                assert_eq!(new.text.replace('\\', ""), text, "{rich} {mark}");
                assert_eq!(new.to, Some(To::One("design".into())), "{rich} {mark}");
            }
        }
    }

    #[test]
    fn bare_at_without_roles_does_not_select_all() {
        let names = Names {
            roles: with_all(Vec::new()),
            ..Names::default()
        };
        for key in [Key::Enter, Key::Tab] {
            let mut d = Draft::at(Named::Channel(None));
            d.edit.insert("@");
            d.changed(&names, true);
            assert!(d.key(
                &names,
                &KeyEvent {
                    key,
                    mods: Default::default()
                }
            ));
            d.edit.insert(" look");
            d.changed(&names, true);
            let sent = d.sending(&names);
            assert_eq!(sent.to, None);
            assert!(sent.tags.is_empty());
        }
        let mut d = Draft::new();
        d.edit.insert("@");
        d.changed(&names, true);
        for key in [Key::Down, Key::Enter] {
            d.key(
                &names,
                &KeyEvent {
                    key,
                    mods: Default::default(),
                },
            );
        }
        assert_eq!(d.sending(&names).to, Some(To::One("all".into())));

        let mut d = Draft::new();
        for c in "@all ".chars() {
            d.edit.insert(&c.to_string());
            d.changed(&names, true);
        }
        assert_eq!(d.sending(&names).to, Some(To::One("all".into())));
    }

    #[test]
    fn at_opens_the_panel_and_letters_narrow_it() {
        let mut d = Draft::new();
        typed(&mut d, "hi @", false);
        assert!(d.panel.is_some());
        assert_eq!(d.choices(&names()).len(), 3);
        typed(&mut d, "s", false);
        let shown: Vec<String> = d.choices(&names()).into_iter().map(|c| c.shown).collect();
        assert_eq!(shown, ["Surveyor", "Switchyard"]);
        d.pick(Named::Tag("surveyor".into()));
        assert_eq!(d.text(), "hi @surveyor ");
        assert!(d.panel.is_none());
        assert_eq!(d.named(), [Named::Tag("surveyor".into())]);
    }

    #[test]
    fn enter_picks_the_marked_row_and_escape_picks_nothing() {
        let mut d = Draft::new();
        typed(&mut d, "@sw", false);
        assert!(enter(&mut d));
        assert_eq!(d.text(), "@switchyard ");
        assert_eq!(d.named(), [Named::Tag("switchyard".into())]);

        let mut d = Draft::new();
        typed(&mut d, "@", false);
        assert!(esc(&mut d));
        assert!(d.panel.is_none());
        typed(&mut d, "surveyor hi", false);
        assert!(d.named().is_empty(), "typed after Escape is plain text");
        assert!(!esc(&mut d), "Escape with no panel is the box's");
    }

    #[test]
    fn a_whole_name_and_a_space_is_a_pick() {
        let mut d = Draft::new();
        typed(&mut d, "@flywheel please", false);
        assert_eq!(d.named(), [Named::Tag("flywheel".into())]);
        assert_eq!(d.text(), "@flywheel please");
        // A space straight after the sign closes the panel and picks nothing.
        let mut d = Draft::new();
        typed(&mut d, "@ surveyor ", false);
        assert!(d.named().is_empty() && d.panel.is_none());
    }

    #[test]
    fn a_pasted_name_tags_nobody() {
        let mut d = Draft::new();
        pasted(&mut d, "ask @surveyor ");
        assert!(d.panel.is_none());
        assert!(d.new_thread().to.is_none());
    }

    #[test]
    fn deleting_or_changing_a_picked_name_unpicks_it() {
        let mut d = Draft::new();
        typed(&mut d, "@surveyor ", false);
        backspace(&mut d, 2);
        assert_eq!(d.text(), "@surveyo");
        assert!(d.named().is_empty());

        let mut d = Draft::new();
        typed(&mut d, "@surveyor ", false);
        backspace(&mut d, 1);
        typed(&mut d, "x", false);
        assert_eq!(d.text(), "@surveyorx");
        assert!(d.named().is_empty(), "a name run on is changed");
    }

    #[test]
    fn a_pick_kept_through_edits_elsewhere_still_counts() {
        let mut d = Draft::new();
        typed(&mut d, "@surveyor ", false);
        typed(&mut d, "please look", false);
        // An edit before the name moves it.
        d.edit.anchor = 0;
        d.edit.focus = 0;
        pasted(&mut d, "Hello, ");
        assert_eq!(d.text(), "Hello, @surveyor please look");
        assert_eq!(d.named(), [Named::Tag("surveyor".into())]);
    }

    #[test]
    fn two_roles_are_named_by_two_ats() {
        let mut d = Draft::new();
        typed(&mut d, "@surveyor @flywheel ", false);
        assert_eq!(
            d.named(),
            [Named::Tag("surveyor".into()), Named::Tag("flywheel".into())]
        );
    }

    #[test]
    fn copy_writes_cc_and_a_role_is_tagged_or_copied_never_both() {
        let mut d = Draft::new();
        typed(&mut d, "@", false);
        d.pick(Named::Copy("flywheel".into()));
        assert_eq!(d.text(), "cc @flywheel ");
        assert_eq!(d.named(), [Named::Copy("flywheel".into())]);
        typed(&mut d, "@", false);
        d.pick(Named::Tag("flywheel".into()));
        assert_eq!(d.text(), "@flywheel ");
        assert_eq!(d.named(), [Named::Tag("flywheel".into())]);
        typed(&mut d, "@", false);
        d.pick(Named::Copy("flywheel".into()));
        assert_eq!(d.text(), "cc @flywheel ");
        assert_eq!(d.new_thread().cc, ["flywheel"]);
        assert!(d.new_thread().tags.is_empty());
    }

    #[test]
    fn hash_opens_channels_only_in_a_new_thread() {
        let mut d = Draft::new();
        typed(&mut d, "#", false);
        assert!(d.panel.is_none());
        let mut d = Draft::new();
        typed(&mut d, "#", true);
        let shown: Vec<String> = d.choices(&names()).into_iter().map(|c| c.shown).collect();
        assert_eq!(shown, ["Evaluation", "A work called general", "General"]);
        typed(&mut d, "o", true);
        let shown: Vec<String> = d.choices(&names()).into_iter().map(|c| c.shown).collect();
        assert_eq!(
            shown,
            ["Old work"],
            "a hidden channel once letters are typed"
        );
    }

    #[test]
    fn a_second_channel_replaces_the_first() {
        let mut d = Draft::at(Named::Channel(Some("eval".into())));
        typed(&mut d, "hi #", true);
        d.pick(Named::Channel(None));
        assert_eq!(d.text(), "hi #general ");
        assert_eq!(d.named(), [Named::Channel(None)]);
        assert_eq!(
            d.new_thread().work,
            None,
            "the picked channel replaces the place's"
        );
    }

    #[test]
    fn a_box_starts_empty_with_its_places_empty_text() {
        let places = [
            (
                Some(Named::Channel(Some("eval".into()))),
                "New thread in #eval",
            ),
            (Some(Named::Channel(None)), "New thread in General"),
            (Some(Named::Tag("surveyor".into())), "Message Surveyor"),
            (None, "New thread"),
        ];
        for (start, empty_text) in places {
            let d = match start {
                Some(named) => Draft::at(named),
                None => Draft::new(),
            };
            assert_eq!(d.text(), "");
            assert!(d.named().is_empty() && d.blank());
            assert_eq!(d.empty_text(), empty_text);
        }
    }

    #[test]
    fn an_empty_addressed_box_sends_to_its_place() {
        let mut d = Draft::at(Named::Channel(Some("eval".into())));
        typed(&mut d, "hi", true);
        let n = d.new_thread();
        assert_eq!(
            (n.work.as_deref(), n.to, n.text.as_str()),
            (Some("eval"), None, "hi")
        );
        let mut d = Draft::at(Named::Channel(None));
        typed(&mut d, "hi", true);
        assert_eq!(
            d.new_thread(),
            NewThread {
                text: "hi".into(),
                ..NewThread::default()
            }
        );
        let mut d = Draft::at(Named::Tag("surveyor".into()));
        typed(&mut d, "hi", true);
        let n = d.new_thread();
        assert_eq!((n.work, n.to), (None, Some(To::One("surveyor".into()))));
    }

    // "Where a new thread goes": one test per row.

    #[test]
    fn a_piece_of_work_sends_work_tags_and_cc_and_no_to() {
        let mut d = Draft::at(Named::Channel(Some("eval".into())));
        typed(&mut d, "@surveyor @", true);
        d.pick(Named::Copy("flywheel".into()));
        typed(&mut d, "look", true);
        let n = d.new_thread();
        assert_eq!(n.work.as_deref(), Some("eval"));
        assert_eq!(
            (n.to, n.tags, n.cc),
            (None, vec!["surveyor".into()], vec!["flywheel".into()])
        );
        assert_eq!(n.text, "@surveyor cc @flywheel look");
        // The pick, not the text, gives the piece of work: one whose slug is `general`.
        let mut d = Draft::new();
        typed(&mut d, "#", true);
        d.pick(Named::Channel(Some("general".into())));
        assert_eq!(d.new_thread().work.as_deref(), Some("general"));
    }

    #[test]
    fn general_or_no_channel_and_no_tagged_role_sends_only_cc() {
        for start in [Draft::at(Named::Channel(None)), Draft::new()] {
            let mut d = start;
            typed(&mut d, "hi @", true);
            d.pick(Named::Copy("flywheel".into()));
            let n = d.new_thread();
            assert_eq!((n.work, n.to), (None, None));
            assert!(n.tags.is_empty());
            assert_eq!(n.cc, ["flywheel"]);
        }
        let mut d = Draft::new();
        typed(&mut d, "hi", true);
        assert_eq!(
            d.new_thread(),
            NewThread {
                text: "hi".into(),
                ..NewThread::default()
            }
        );
    }

    #[test]
    fn general_with_one_tagged_role_stays_in_general() {
        let mut d = Draft::at(Named::Channel(None));
        typed(&mut d, "@surveyor hi", true);
        let n = d.new_thread();
        assert_eq!(n.work, None);
        assert_eq!(n.to, None, "General must not become a Direct message");
        assert_eq!(n.tags, ["surveyor"]);
        assert!(n.cc.is_empty());
    }

    #[test]
    fn no_channel_and_one_tagged_role_is_direct() {
        let mut d = Draft::new();
        typed(&mut d, "@surveyor hi", true);
        let n = d.new_thread();
        assert_eq!(n.work, None);
        assert_eq!(n.to, Some(To::One("surveyor".into())));
        assert!(n.tags.is_empty() && n.cc.is_empty());
    }

    #[test]
    fn one_tagged_role_and_copies_sends_to_and_cc() {
        let mut d = Draft::at(Named::Tag("surveyor".into()));
        typed(&mut d, "@", true);
        d.pick(Named::Copy("flywheel".into()));
        let n = d.new_thread();
        assert_eq!(n.to, Some(To::One("surveyor".into())));
        assert_eq!(n.cc, ["flywheel"]);
        assert!(n.tags.is_empty() && n.work.is_none());
    }

    #[test]
    fn a_role_picked_on_a_role_page_replaces_its_role() {
        let mut d = Draft::at(Named::Tag("surveyor".into()));
        typed(&mut d, "@", true);
        d.pick(Named::Tag("flywheel".into()));
        let n = d.new_thread();
        assert_eq!(n.to, Some(To::One("flywheel".into())));
        assert!(n.tags.is_empty() && n.work.is_none());
    }

    #[test]
    fn a_channel_picked_on_a_role_page_replaces_its_role() {
        let mut d = Draft::at(Named::Tag("surveyor".into()));
        typed(&mut d, "#", true);
        d.pick(Named::Channel(Some("identities".into())));
        let n = d.new_thread();
        assert_eq!(n.work.as_deref(), Some("identities"));
        assert!(n.to.is_none() && n.tags.is_empty());
    }

    #[test]
    fn a_role_picked_in_a_channel_is_tagged_in_it() {
        let mut d = Draft::at(Named::Channel(Some("identities".into())));
        typed(&mut d, "@", true);
        d.pick(Named::Tag("flywheel".into()));
        let n = d.new_thread();
        assert_eq!(n.work.as_deref(), Some("identities"));
        assert_eq!(n.tags, ["flywheel"]);
        assert!(n.to.is_none());
    }

    #[test]
    fn several_tagged_roles_send_to_as_a_list() {
        let mut d = Draft::at(Named::Channel(None));
        typed(&mut d, "@surveyor @flywheel @surveyor ", true);
        let n = d.new_thread();
        assert_eq!(
            n.to,
            Some(To::Many(vec!["surveyor".into(), "flywheel".into()]))
        );
        assert!(n.tags.is_empty() && n.work.is_none());
    }

    #[test]
    fn a_name_run_on_and_then_cut_back_stays_unpicked() {
        let mut d = Draft::new();
        typed(&mut d, "@surveyor ", false);
        backspace(&mut d, 1);
        typed(&mut d, "x", false);
        assert!(d.named().is_empty());
        backspace(&mut d, 1);
        assert_eq!(d.text(), "@surveyor");
        assert!(d.named().is_empty(), "the pick does not come back");
        assert!(d.new_thread().to.is_none());
    }

    #[test]
    fn a_name_pasted_after_the_sign_with_the_panel_open_is_plain_text() {
        let mut d = Draft::new();
        typed(&mut d, "@", false);
        assert!(d.panel.is_some());
        pasted(&mut d, "surveyor ");
        assert_eq!(d.text(), "@surveyor ");
        assert!(d.panel.is_none() && d.named().is_empty());
        assert!(d.new_thread().to.is_none());
        // Typing the rest after a pasted start is no pick either.
        let mut d = Draft::new();
        typed(&mut d, "@", false);
        pasted(&mut d, "surveyor");
        typed(&mut d, " ", false);
        assert!(d.named().is_empty());
    }

    #[test]
    fn a_box_holding_only_its_picks_has_no_message() {
        let mut d = Draft::at(Named::Tag("surveyor".into()));
        typed(&mut d, "@surveyor ", true);
        assert!(d.blank());
        typed(&mut d, "@", true);
        d.pick(Named::Copy("flywheel".into()));
        assert!(d.blank(), "a copied role is a name too");
        typed(&mut d, "hi", true);
        assert!(!d.blank());
        // A name that is only typed is text.
        let mut d = Draft::new();
        pasted(&mut d, "@surveyor");
        assert!(!d.blank());
    }

    #[test]
    fn typed_role_id_at_end_of_channel_message_is_tagged() {
        for mut d in [Draft::new(), rich_box()] {
            d = d.placed(Named::Channel(Some("eval".into())));
            typed(
                &mut d,
                "Try /plan (if you have it) on this.  \n@surveyor",
                true,
            );
            let before = d.sending(&names());
            assert_eq!(
                before.tags,
                vec!["surveyor"],
                "rich={}, text={:?}, panel={:?}",
                d.edit.is_rich(),
                d.edit.text,
                d.panel
            );
            let restored = Draft::restored(d.saved()).placed(Named::Channel(Some("eval".into())));
            let sent = restored.sending(&names());
            assert_eq!(sent.work.as_deref(), Some("eval"));
            assert_eq!(sent.tags, vec!["surveyor"]);
        }
    }

    #[test]
    fn unfinished_names_restore_without_promoting_plain_text() {
        for start in [Draft::new(), rich_box()] {
            for word in ["@Night Owl", "@design", "@all"] {
                let mut names = owls();
                names.roles = with_all(names.roles);
                let mut d = start.clone().placed(Named::Channel(Some("eval".into())));
                for c in format!("hello\n{word}").chars() {
                    d.edit.insert(&c.to_string());
                    d.changed(&names, true);
                }
                let json = serde_json::to_string(&d.saved()).unwrap();
                let back = Draft::restored(serde_json::from_str(&json).unwrap())
                    .placed(Named::Channel(Some("eval".into())));
                let expected = if word == "@all" { "all" } else { "design" };
                assert_eq!(back.sending(&names).tags, [expected], "{word}");
            }
            let mut d = start.clone().placed(Named::Channel(Some("eval".into())));
            typed(&mut d, "hi @surveyor", true);
            assert!(esc(&mut d));
            let back = Draft::restored(d.saved()).placed(Named::Channel(Some("eval".into())));
            assert!(back.sending(&names()).tags.is_empty());

            let old = r#"{"text":"hi @surveyor","picks":[],"markdown":null}"#;
            let back = Draft::restored(serde_json::from_str(old).unwrap())
                .placed(Named::Channel(Some("eval".into())));
            assert!(back.sending(&names()).tags.is_empty());
        }
    }

    #[test]
    fn a_saved_draft_comes_back_with_its_picks_and_a_pasted_one_does_not() {
        let mut d = Draft::at(Named::Channel(Some("eval".into())));
        typed(&mut d, "@surveyor @", true);
        d.pick(Named::Copy("flywheel".into()));
        typed(&mut d, "look", true);
        let json = serde_json::to_string(&d.saved()).unwrap();
        let back = Draft::restored(serde_json::from_str(&json).unwrap())
            .placed(Named::Channel(Some("eval".into())));
        assert_eq!(back.text(), d.text());
        assert_eq!(back.new_thread(), d.new_thread());
        assert_eq!(back.new_thread().work.as_deref(), Some("eval"));

        let mut pasted_in = Draft::new();
        pasted(&mut pasted_in, "#eval @surveyor hi");
        let back = Draft::restored(pasted_in.saved());
        assert_eq!(back.text(), "#eval @surveyor hi");
        let n = back.new_thread();
        assert!(n.work.is_none() && n.to.is_none());
    }

    #[test]
    fn a_display_name_after_a_letter_or_in_code_picks_nobody() {
        for words in ["a@Night Owl hi", "`@Night Owl `", "`@Night Owl`"] {
            for start in [Draft::new(), rich_box()] {
                let rich = start.edit.is_rich();
                let mut d = start;
                owl_typed(&mut d, words);
                let new = d.sending(&owls());
                // The Mac's box has no code until the closing mark is typed: a name before
                // it is a pill there, as the id is.
                if rich && words == "`@Night Owl `" {
                    let mut id = rich_box();
                    owl_typed(&mut id, "`@design `");
                    assert_eq!(new.to, id.sending(&owls()).to);
                    continue;
                }
                assert_eq!((new.to, new.tags), (None, vec![]), "{words} {rich}");
                if !rich {
                    assert_eq!(new.text, words);
                }
            }
        }
        // The Mac's code block.
        let mut d = rich_box();
        owl_typed(&mut d, "```@Night Owl hi");
        assert!(
            !d.text().contains('`'),
            "the fence made a block: {}",
            d.text()
        );
        let new = d.sending(&owls());
        assert_eq!((new.to, new.tags), (None, vec![]));
        // A name picked from the list after a letter.
        let mut d = Draft::new();
        owl_typed(&mut d, "a@");
        if d.panel.is_some() {
            d.pick(Named::Tag("design".into()));
        }
        assert_eq!(d.sending(&owls()).to, None);
    }

    #[test]
    fn a_role_renamed_before_send_is_read_by_the_names_at_the_send() {
        let renamed = |night: Option<&str>| {
            let mut display = vec![("design".to_owned(), "Heron".to_owned())];
            display.extend(night.map(|n| ("night".to_owned(), n.to_owned())));
            Names {
                display: display.into_iter().collect(),
                ..owls()
            }
        };
        // Nobody holds the name any more: it is text.
        let mut d = Draft::new();
        owl_typed(&mut d, "@Night Owl hi");
        let now = renamed(None);
        d.finish(&now);
        let new = d.sending(&now);
        assert_eq!((new.to, new.tags), (None, vec![]));
        assert_eq!(new.text, "@Night Owl hi");
        // Another role holds it: that role is addressed.
        let mut d = Draft::new();
        owl_typed(&mut d, "@Night Owl hi");
        let new = d.sending(&renamed(Some("Night Owl")));
        assert_eq!(new.to, Some(To::One("night".into())));
        assert_eq!(new.text, "@night hi");
    }

    #[test]
    fn diff_finds_the_changed_part() {
        assert_eq!(diff("abc", "abXc"), (2, 2, 3));
        assert_eq!(diff("aaa", "aa"), (2, 3, 2));
        assert_eq!(diff("é", "è"), (0, 2, 2));
    }
}
