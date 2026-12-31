//! Search (app.md, ticket 20; console-api.md, Amendment 2026-12-06 (11)): the field drawn as a
//! capsule, the Kind, In and From chips, the channels and roles whose names hold the words
//! (`search/named.rs`), and the threads and tickets that hold them. It opens
//! from the bottom bar's Search tab under 900 points (Amendment 2026-12-09 (23)), and from the
//! left column and Command-K from 900, where it sits in the main column, 640 points wide at most.
//!
//! The app asks [`QUIET`] seconds after the last key and draws only the answer to the last ask
//! (D-317-1): a key or a chip ends the last ask at once, so an answer to it that comes during the
//! quiet time is dropped too. A chip's picker is a sheet on the iPhone and a menu on the Mac,
//! listing what Home's nav holds when the picker opens (point 2). The next page is read when the
//! end of the list is reached, by scrolling, by focus or by the Down key (point 4). From 900
//! points Up and Down move through the rows and Return opens one (Amendment (11), Keys).

mod named;

use crate::ui::Fit as _;
use rune::{Cx, El, Key, ScrollSpec, Span, TextEdit, Tx, col, el, row, text};
use rune_kit::search::Fold;
use rune_kit::{Button, ButtonVariant, Dialog, Kit, Menu, MenuItem, TextField};
use serde_json::Value;

use super::{Device, Screen, State, WIDE, channel, display_names, home, links, thread};
use crate::client::ReadError;
use crate::client::nav::Nav;
use crate::client::search::{self, Failed, Found, LONGEST, Page, Query};
use crate::client::topics;

/// How long after the last key the app asks, in seconds.
pub(crate) const QUIET: f64 = 0.2;
/// The shortest words searched, in bytes: one letter finds too much to be of use.
const SHORTEST: usize = 2;
/// The longest a result's line is drawn, in bytes, cut around its first match.
const LINE: usize = 140;
/// The widest the panel is drawn from 900 points.
const PANEL: f32 = 640.0;

/// A chip.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Chip {
    Kind,
    In,
    From,
}

impl Chip {
    fn name(self) -> &'static str {
        match self {
            Chip::Kind => "kind",
            Chip::In => "in",
            Chip::From => "from",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Chip::Kind => "Kind",
            Chip::In => "In",
            Chip::From => "From",
        }
    }
}

pub(crate) enum Read {
    /// No words yet, or too few to search.
    Idle,
    Loading,
    Ready,
    Failed,
    /// The console refused the words for their length: said so, with no Try again.
    TooLong,
    /// Sessions alone wanted a reader: offers Sign in.
    SignIn,
}

/// How the sessions' half of an All search went, beside the threads and tickets.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Sessions {
    /// Read, or not asked.
    Ok,
    /// It wanted a reader.
    SignIn,
    /// It failed: a line says so and offers Retry.
    Failed,
}

pub(crate) struct Search {
    origin: String,
    /// Tells this screen from another Search opened before or after it: an answer to a read of
    /// another one changes nothing.
    uid: u64,
    pub(crate) edit: TextEdit,
    /// Each chip's value as the query gives it, with its label; `None` is Any.
    pub(crate) kind: Option<(String, String)>,
    pub(crate) place: Option<(String, String)>,
    pub(crate) from: Option<(String, String)>,
    /// The query the field and chips held at the last frame.
    seen: Query,
    /// The field's text at the last frame, untrimmed: a space is a key too.
    typed: String,
    /// When the query asks, once no key has come for [`QUIET`] seconds.
    due: Option<f64>,
    /// The query the results are for.
    asked: Query,
    /// Bumped by each ask: an answer to an older one is dropped.
    seq: u64,
    pub(crate) read: Read,
    pub(crate) results: Vec<Found>,
    /// How many of the last `results` are session hits: the next page goes before them.
    tail: usize,
    /// How the sessions' half of an All search went.
    pub(crate) sessions: Sessions,
    next_before: Option<Value>,
    /// A read of the next page is out.
    pub(crate) more: bool,
    /// The read of the next page failed: a row says so and offers to try again.
    pub(crate) more_failed: bool,
    /// The channels and roles whose names hold the field's words; `None` before Home's read is
    /// in, and with too few words.
    found: Option<Vec<named::Named>>,
    /// "Show all" was pressed for these words.
    all_named: bool,
    /// The owner has made a choice in In or From.
    chose_scope: bool,
    /// The row Up and Down stand on, the group's rows before the results; `None` is the field.
    pub(crate) sel: Option<usize>,
    /// The chip whose picker is open.
    pub(crate) picker: Option<Chip>,
}

impl Search {
    pub(crate) fn new(origin: String, uid: u64, place: Option<(String, String)>) -> Search {
        let mut edit = TextEdit::default();
        edit.focused = true;
        Search {
            origin,
            uid,
            edit,
            kind: None,
            place,
            from: None,
            seen: Query::default(),
            typed: String::new(),
            due: None,
            asked: Query::default(),
            seq: 0,
            read: Read::Idle,
            results: Vec::new(),
            tail: 0,
            sessions: Sessions::Ok,
            next_before: None,
            more: false,
            more_failed: false,
            found: None,
            all_named: false,
            chose_scope: false,
            sel: None,
            picker: None,
        }
    }

    pub(crate) fn query(&self) -> Query {
        let value = |c: &Option<(String, String)>| c.as_ref().map(|(v, _)| v.clone());
        let kind = value(&self.kind);
        let posts = narrows_posts(kind.as_deref());
        Query {
            words: self.edit.text.trim().to_owned(),
            place: value(&self.place).filter(|_| posts),
            from: value(&self.from).filter(|_| posts),
            kind,
        }
    }

    fn chip(&mut self, chip: Chip) -> &mut Option<(String, String)> {
        match chip {
            Chip::Kind => &mut self.kind,
            Chip::In => &mut self.place,
            Chip::From => &mut self.from,
        }
    }

    /// Whether the chips ask for channels and roles alone.
    fn places_alone(&self) -> bool {
        self.kind.as_ref().is_some_and(|(v, _)| v == named::KIND)
    }

    /// Whether the console's results are on screen.
    fn lists_results(&self) -> bool {
        matches!(self.read, Read::Ready) && !self.places_alone()
    }

    /// The keys of the rows Up and Down walk: the group's, then the console's results.
    fn rows(&self) -> Vec<String> {
        let mut out = self.group_keys();
        if self.lists_results() {
            out.extend(self.results.iter().map(row_key));
        }
        out
    }

    /// Makes `change` to the rows and keeps the selection on the row it stood on; a row that
    /// went leaves it at the same place in the list.
    fn keeping(&mut self, change: impl FnOnce(&mut Search)) {
        let at = self
            .sel
            .and_then(|i| Some((i, self.rows().get(i)?.clone())));
        change(self);
        if let Some((i, key)) = at {
            let rows = self.rows();
            let moved = rows.iter().position(|r| *r == key);
            self.sel = moved.or((i < rows.len()).then_some(i));
        }
    }

    fn label(&self, chip: Chip) -> Option<&str> {
        let held = match chip {
            Chip::Kind => &self.kind,
            Chip::In => &self.place,
            Chip::From => &self.from,
        };
        held.as_ref().map(|(_, l)| l.as_str())
    }

    /// Every role the nav names: those with a Direct row, then those with only a mark.
    fn roles(nav: &Nav) -> Vec<&str> {
        let mut out: Vec<&str> = nav.direct.iter().map(|d| d.role.as_str()).collect();
        out.extend(
            nav.roles
                .keys()
                .map(String::as_str)
                .filter(|r| !out.contains(r))
                .collect::<Vec<_>>(),
        );
        out
    }

    /// A chip's choices after Any, as (value, label): what `nav`, Home's, holds now.
    fn options(chip: Chip, nav: Option<&Nav>) -> Vec<(String, String)> {
        let mut out = Vec::new();
        match chip {
            Chip::Kind => {
                out.push(("topic".into(), "Conversations".into()));
                out.push(("ticket".into(), "Tickets".into()));
                out.push(("session".into(), "Sessions".into()));
                out.push((named::KIND.into(), "Channels and roles".into()));
            }
            Chip::In => {
                out.push(("general".into(), "General".into()));
                if let Some(nav) = nav {
                    // Every channel, hidden ones too, then every role's page.
                    out.extend(nav.works.iter().map(|w| (w.slug.clone(), w.name.clone())));
                    out.extend(
                        Search::roles(nav)
                            .into_iter()
                            .map(|r| (format!("role:{r}"), format!("{}'s page", home::name(r)))),
                    );
                }
            }
            Chip::From => {
                if let Some(nav) = nav {
                    out.extend(
                        Search::roles(nav)
                            .into_iter()
                            .map(|r| (r.to_owned(), home::name(r))),
                    );
                }
                out.push(("owner".into(), "You".into()));
            }
        }
        out
    }
}

/// Whether In and From apply with this Kind: they describe posts, so not with Sessions alone,
/// nor with channels and roles alone, and are not drawn then.
fn narrows_posts(kind: Option<&str>) -> bool {
    !matches!(kind, Some("session" | named::KIND))
}

/// Search on the stack. At most one is open: opening it again replaces it.
fn find(st: &mut State) -> Option<&mut Search> {
    let open = st.nav.entries().to_vec();
    st.screens
        .iter_mut()
        .filter(|(id, _)| open.contains(id))
        .find_map(|(_, s)| match s {
            Screen::Search(s) => Some(s),
            _ => None,
        })
}

/// The search open, read-only.
fn shown(st: &State) -> Option<&Search> {
    st.open().find_map(|s| match s {
        Screen::Search(s) => Some(s),
        _ => None,
    })
}

/// The place the owner is on, as the In chip holds it: the channel or the role's page in the
/// main column, whether or not a thread or a role's sheet is open over it in the rail. `None` on Home and the
/// screens that are not a place.
fn here(st: &State) -> Option<(String, String)> {
    let Screen::Channel(c) = st
        .open()
        .filter(|s| !matches!(s, Screen::Thread(_) | Screen::Sheet(_)))
        .last()?
    else {
        return None;
    };
    let (value, name) = match &c.place {
        channel::Place::Channel(topics::Channel::General, _) => ("general".to_owned(), None),
        channel::Place::Channel(topics::Channel::Work(slug), name) => {
            (slug.clone(), Some(name.clone()))
        }
        channel::Place::Role(role) => (format!("role:{role}"), None),
    };
    // The label the picker gives it, so the chip and the menu's check agree.
    let label = Search::options(Chip::In, home::nav_now(st))
        .into_iter()
        .find(|(v, _)| *v == value)
        .map(|(_, l)| l)
        .or(name)
        .unwrap_or_else(|| c.place.title());
    Some((value, label))
}

/// The search that is drawn: on top, or in the main column beside a thread, or the sheet opened
/// from it, in the rail. Under
/// 1100 points a thread on top covers it, and it is not drawn.
fn drawn(st: &State) -> Option<&Search> {
    match st.top() {
        Screen::Search(s) => Some(s),
        Screen::Thread(_) | Screen::Sheet(_) if !super::rail_covers(st) => shown(st),
        _ => None,
    }
}

/// Opens search: the bottom bar's tab, the left column's row and Command-K, with In set to the
/// channel or role's page it is opened from. Already open, it stays as it is, with the field in
/// focus. A thread over it that would cover it, under 1100 points, is closed; from 1100 the
/// thread stays in the rail.
pub(crate) fn open(st: &mut State) {
    let Some(origin) = st.kept() else {
        return;
    };
    if let Some(s) = find(st) {
        s.edit.focused = true;
    } else {
        let screen = match super::places::last_search(st) {
            Some(Screen::Search(mut s)) => {
                s.edit.focused = true;
                Screen::Search(s)
            }
            _ => {
                let place = here(st);
                st.opened += 1;
                Screen::Search(Search::new(origin, st.opened, place))
            }
        };
        // Narrow, Search opens over the place it was opened from, so Back returns to it. Wide,
        // it takes the main column, as the other places do.
        if st.width.get() < WIDE {
            super::push(st, screen);
        } else {
            super::open_place(st, screen);
        }
    }
    super::uncover_main(st);
}

/// Runs each frame: starts the quiet time when the words or a chip change, and asks when it
/// is over. Returns whether anything changed.
pub(super) fn tick(st: &mut State, now: f64, tx: &mut Tx) -> bool {
    if let Some(s) = find(st) {
        cap(s);
    }
    let mut changed = named::refresh(st);
    let Some(s) = find(st) else {
        return false;
    };
    let query = s.query();
    if s.edit.text != s.typed {
        s.typed = s.edit.text.clone();
        // A key that leaves the trimmed words as they were, a space, still starts the quiet
        // time again when an ask waits for it.
        if s.due.is_some() {
            s.due = Some(now + QUIET);
        }
    }
    if query != s.seen {
        if query.words != s.seen.words {
            s.all_named = false;
        }
        s.seen = query;
        s.due = Some(now + QUIET);
        // The words changed: no answer to an ask before this one is wanted now, so one that
        // arrives during the quiet time is dropped, and the row Up and Down stood on is gone.
        s.seq += 1;
        s.more = false;
        s.sel = None;
    }
    match s.due {
        Some(due) if now >= due => {
            s.due = None;
            ask(st);
            changed = true;
        }
        Some(due) => tx.wake_at(due),
        None => {}
    }
    changed
}

/// Holds the field to [`LONGEST`] bytes of UTF-8 (D-317-8). A character typed past the limit adds
/// nothing; a paste is cut at the last whole character within it.
fn cap(s: &mut Search) {
    let edit = &mut s.edit;
    if edit.text.len() <= LONGEST {
        return;
    }
    if edit.text.chars().count() == s.typed.chars().count() + 1 && s.typed.len() <= LONGEST {
        // One character: put the field back as the last frame had it.
        let added = edit.text.len() - s.typed.len();
        edit.text = s.typed.clone();
        edit.set_caret(edit.focus.saturating_sub(added).min(edit.text.len()));
        return;
    }
    let mut end = LONGEST;
    while !edit.text.is_char_boundary(end) {
        end -= 1;
    }
    edit.text.truncate(end);
    edit.set_caret(end);
}

/// Asks for the first page of what the field and chips hold, unless it is what was asked last.
fn ask(st: &mut State) {
    let Some(s) = find(st) else {
        return;
    };
    let query = s.seen.clone();
    // Failed, or Loading with its answer dropped when the words changed back, asks again.
    if query == s.asked && !matches!(s.read, Read::Failed | Read::Loading) {
        return;
    }
    s.asked = query.clone();
    s.seq += 1;
    s.more = false;
    s.more_failed = false;
    s.sessions = Sessions::Ok;
    s.tail = 0;
    // A selection among the channels and roles stands: they do not wait for the console.
    let group = s.group_keys().len();
    s.sel = s.sel.filter(|i| *i < group);
    s.next_before = None;
    if query.words.len() < SHORTEST || query.kind.as_deref() == Some(named::KIND) {
        s.read = Read::Idle;
        s.results.clear();
        return;
    }
    s.read = Read::Loading;
    let (uid, seq, origin) = (s.uid, s.seq, s.origin.clone());
    let work =
        move |fetch: &dyn crate::client::Fetch| super::session::found(fetch, &origin, &query);
    let started = super::run(st, work, move |st, answer, _| {
        landed(st, (uid, seq), false, answer)
    });
    if !started {
        landed(
            st,
            (uid, seq),
            false,
            Err(Failed::Read(ReadError::NoAnswer)),
        );
    }
}

/// Asks for the page after the last one, when there is one and no read of it is out.
fn more(st: &mut State) {
    let Some(s) = find(st) else {
        return;
    };
    let Some(before) = s.next_before.clone() else {
        return;
    };
    if s.more || s.more_failed || !s.lists_results() {
        return;
    }
    s.more = true;
    let (uid, seq, origin, query) = (s.uid, s.seq, s.origin.clone(), s.asked.clone());
    let work = move |fetch: &dyn crate::client::Fetch| {
        search::get(fetch, &origin, &query, Some(&before)).map(|p| (p, Vec::new(), Sessions::Ok))
    };
    let started = super::run(st, work, move |st, answer, _| {
        landed(st, (uid, seq), true, answer)
    });
    if !started && let Some(s) = find(st) {
        s.more = false;
        s.more_failed = true;
    }
}

/// An answer: dropped unless it answers the last ask of this Search screen. A next page is
/// added to the list.
fn landed(
    st: &mut State,
    (uid, seq): (u64, u64),
    next: bool,
    answer: Result<(Page, Vec<Found>, Sessions), Failed>,
) {
    #[cfg(test)]
    {
        st.landed += 1;
    }
    let Some(s) = find(st).filter(|s| s.uid == uid && s.seq == seq) else {
        return;
    };
    match (answer, next) {
        (Ok((page, held, sessions)), false) => {
            s.sessions = sessions;
            s.results = page.results;
            s.tail = held.len();
            s.results.extend(held);
            s.next_before = page.next_before;
            s.read = Read::Ready;
        }
        (Ok((page, ..)), true) => {
            let at = s.results.len() - s.tail;
            s.results.splice(at..at, page.results);
            s.next_before = page.next_before;
            s.more = false;
        }
        // A next page that failed shows a row with Try again.
        (Err(_), true) => {
            s.more = false;
            s.more_failed = true;
        }
        (Err(Failed::TooLong), false) => s.read = Read::TooLong,
        (Err(Failed::SignIn), false) => s.read = Read::SignIn,
        (Err(_), false) => s.read = Read::Failed,
    }
}

/// Reads the sessions' half of the search again, for the words asked, and nothing else.
fn retry_sessions(st: &mut State) {
    let Some(s) = find(st) else {
        return;
    };
    if s.sessions == Sessions::Ok {
        return;
    }
    let (uid, seq, origin, words) = (s.uid, s.seq, s.origin.clone(), s.asked.words.clone());
    let work = move |fetch: &dyn crate::client::Fetch| super::session::hits(fetch, &origin, &words);
    super::run(st, work, move |st, answer, _| {
        let Some(s) = find(st).filter(|s| s.uid == uid && s.seq == seq) else {
            return;
        };
        match answer {
            Ok(hits) => {
                s.tail += hits.len();
                s.results.extend(hits);
                s.sessions = Sessions::Ok;
            }
            Err(e) => s.sessions = super::session::unread(&e),
        }
    });
}

fn retry(st: &mut State) {
    if let Some(s) = find(st) {
        s.read = Read::Failed;
    }
    ask(st);
}

/// Try again on the row of a next page that failed.
fn retry_more(st: &mut State) {
    if let Some(s) = find(st) {
        s.more_failed = false;
    }
    more(st);
}

/// Sets `chip` to `value`; Any, `None`, clears it. The picker closes.
fn choose(st: &mut State, chip: Chip, value: Option<(String, String)>) {
    if let Some(s) = find(st) {
        s.picker = None;
        // A choice in In or From can take the group away with the query unchanged.
        s.keeping(|s| {
            *s.chip(chip) = value;
            s.chose_scope |= chip != Chip::Kind;
        });
    }
}

fn close_picker(st: &mut State) {
    if let Some(s) = find(st) {
        s.picker = None;
    }
}

/// Escape closes the panel when it is drawn and no picker is open over it. A thread in the rail
/// stays open. Returns whether it closed it.
pub(super) fn escape(st: &mut State) -> bool {
    if !drawn(st).is_some_and(|s| s.picker.is_none()) {
        return false;
    }
    if matches!(st.top(), Screen::Search(_)) {
        super::back(st);
    } else {
        // The rail's thread is on top: close the place under it and keep the thread.
        let rail = *st.nav.top();
        drop(st.nav.pop_to_root());
        drop(st.nav.push_at(rail, st.clock));
        st.nav.settle();
        st.prune();
    }
    true
}

/// The key a result's row has.
fn row_key(f: &Found) -> String {
    match f {
        Found::Topic(t) => format!("result-{}", t.id),
        Found::Ticket(t) => format!("result-{}", t.id),
        Found::Session(h) => super::session::hit_key(h),
    }
}

/// Up, Down and Return on the panel (Amendment (11), Keys): Down goes from the field to the
/// first row and on, Up back to the field, Return opens the row. The channels and roles come
/// before the results. Going to the last result reads the next page. Returns whether the key was
/// taken; with a picker open or the panel not drawn, or Return with the field's own, it is not.
pub(super) fn key(st: &mut State, key: &Key, tx: &mut Tx) -> bool {
    let Some(s) = drawn(st) else {
        return false;
    };
    // Beside a thread in the rail the keys are the panel's only while its field has the focus,
    // so that the thread's own box keeps its arrow keys.
    if matches!(st.top(), Screen::Thread(_) | Screen::Sheet(_)) && !s.edit.focused {
        return false;
    }
    if s.picker.is_some() {
        return false;
    }
    let rows = s.rows();
    let Some(last) = rows.len().checked_sub(1) else {
        return false;
    };
    let sel = s.sel.filter(|i| *i <= last);
    let to = match (key, sel) {
        (Key::Down, None) => Some(0),
        (Key::Down, Some(i)) => Some((i + 1).min(last)),
        (Key::Up, Some(0)) => None,
        (Key::Up, Some(i)) => Some(i - 1),
        (Key::Enter, Some(i)) => {
            open_row(st, i);
            return true;
        }
        _ => return false,
    };
    let Some(s) = find(st) else {
        return false;
    };
    s.sel = to;
    let at_last_result = to == Some(last) && s.lists_results() && !s.results.is_empty();
    if let Some(i) = to {
        tx.scroll_into_view(rows[i].clone());
        if at_last_result {
            more(st);
        }
    }
    true
}

/// Return on row `i`.
fn open_row(st: &mut State, i: usize) {
    let Some(s) = find(st) else {
        return;
    };
    let (places, more) = s.group();
    let group = places.len() + usize::from(more.is_some());
    if let Some(place) = places.get(i).map(|n| n.place.clone()) {
        named::open(st, place);
    } else if i < group {
        named::show_all(st);
    } else if let Some(f) = s.results.get(i - group).cloned() {
        let typed = s.asked.words.clone();
        open_result(st, &f, &typed);
    }
}

/// The byte ranges of `words` in `line`, in order, without overlaps.
pub(super) fn matched(line: &str, words: &[&str]) -> Vec<std::ops::Range<usize>> {
    let fold = Fold::default();
    let mut found: Vec<_> = words.iter().flat_map(|w| fold.find(line, w)).collect();
    found.sort_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
    let mut out: Vec<std::ops::Range<usize>> = Vec::new();
    for r in found {
        match out.last() {
            Some(last) if r.start < last.end => {}
            _ => out.push(r),
        }
    }
    out
}

/// `line` drawn with `words` bold.
fn bold(line: String, words: &[&str], k: &Kit) -> El {
    let spans: Vec<Span> = matched(&line, words)
        .into_iter()
        .map(|r| Span {
            weight: Some(700.0),
            ..Span::new(r.start, r.end)
        })
        .collect();
    text(line).font(k.ty.ui).color(k.c.text_base).spans(spans)
}

/// `line` cut to [`LINE`] bytes around its first match, with "…" where it was cut.
fn cut(line: &str, words: &[&str]) -> String {
    if line.len() <= LINE {
        return line.to_owned();
    }
    let at = matched(line, words).first().map_or(0, |r| r.start);
    let mut start = at.saturating_sub(LINE / 4);
    while !line.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = (start + LINE).min(line.len());
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.push_str(line[start..end].trim());
    if end < line.len() {
        out.push('…');
    }
    out
}

fn small(words: String, k: &Kit) -> El {
    text(words).font(k.ty.small).color(k.c.text_muted)
}

/// One result: a thread's title, place, count and best line, or a ticket's id, title, state
/// and body line. A press opens it.
fn result(f: &Found, words: &[&str], typed: &str, selected: bool, k: &Kit, now: i64) -> El {
    let (key, label, top, under, line): (String, String, El, String, Option<String>) = match f {
        Found::Topic(t) => {
            // A role's Direct conversation is titled with its id (console-api.md, Search).
            let title = match t.place.kind == "direct" {
                true => display_names::shown(&t.title).unwrap_or_else(|| t.title.clone()),
                false => t.title.clone(),
            };
            let mut place = display_names::place(&t.place.name);
            if t.state == "closed" {
                place += " · Done";
            }
            if t.place.hidden {
                place += " · Hidden";
            }
            if t.matches > 1 {
                place += &format!(" · {} matches", t.matches);
            }
            let line = super::conversation::row_activity(&t.activity, &t.role_machines, now)
                .unwrap_or_else(|| {
                    let said = links::mentions_to_names(&t.line.text, &display_names::all());
                    format!("{}: {said}", home::name(&t.line.sender))
                });
            (
                row_key(f),
                title.clone(),
                bold(title.clone(), words, k),
                place,
                Some(cut(&line, words)),
            )
        }
        Found::Ticket(t) => {
            let title = format!("{} {}", t.id, t.title);
            let line = t
                .line
                .as_ref()
                .filter(|_| !t.in_title)
                .map(|l| cut(l, words));
            (
                row_key(f),
                title.clone(),
                bold(title, words, k),
                format!("Ticket · {}", t.state),
                line,
            )
        }
        Found::Session(h) => return super::session::hit(h, words, selected, k),
    };
    let at = match f {
        Found::Topic(t) => t.last_at,
        Found::Ticket(t) => t.last_at,
        Found::Session(h) => h.at,
    };
    let open = {
        let f = f.clone();
        let typed = typed.to_owned();
        move |st: &mut State| open_result(st, &f, &typed)
    };
    let mut out = col()
        .key(key)
        .w_full()
        .px(16.0)
        .py(10.0)
        .gap(2.0)
        .role("button")
        .label(label)
        .focusable(true)
        .on_press(open)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(top.grow(1.0).min_w(0.0).fit(k))
                .child(small(super::when(at), k)),
        )
        .child(small(under, k).wrap());
    if let Some(line) = line {
        out = out.child(bold(line, words, k).color(k.c.text_muted).wrap());
    }
    if selected {
        out = out.fill(k.c.bg_deep);
    }
    out
}

/// Opens a result: a thread at its first match, in the rail from 900 points; a ticket as the
/// stub its page stands in for until ticket 23 (app.md) builds the ticket screen, which a search
/// result opens.
fn open_result(st: &mut State, f: &Found, typed: &str) {
    let Some(origin) = find(st).map(|s| s.origin.clone()) else {
        return;
    };
    match f {
        Found::Topic(t) => super::places::route(st, t.id, |st| {
            thread::open_found(st, origin, t.id, t.title.clone(), typed);
        }),
        Found::Ticket(t) => super::ticket::open(st, t.id.clone()),
        Found::Session(h) => super::session::open(st, h.run, Some(h.n)),
    }
}

/// The field's text, or `None` once Search has gone (t-1255).
fn edit(st: &mut State) -> Option<&mut TextEdit> {
    find(st).map(|s| &mut s.edit)
}

/// The field, drawn as a capsule.
fn field(s: &Search, k: &Kit) -> El {
    let input = TextField::new("Search", &s.edit)
        .selection_color(crate::ui::theme::selection(k))
        .placeholder("Search")
        .hide_label()
        .ghost()
        .on_edit_opt(edit)
        .build(k)
        .key("search-field");
    row().w_full().px(16.0).pb(8.0).child(
        row()
            .key("search-capsule")
            .w_full()
            .h(36.0)
            .px(12.0)
            .radius(18.0)
            .fill(k.c.bg_deep)
            .center_y()
            .child(input.grow(1.0)),
    )
}

/// The three chips; each opens its picker. A chip that is set has a ×, which clears it in one
/// press (Amendment (11)).
fn chips(s: &Search, k: &Kit) -> El {
    let mut out = row().w_full().px(16.0).pb(8.0).gap(8.0).flex_wrap();
    let posts = narrows_posts(s.kind.as_ref().map(|(v, _)| v.as_str()));
    for chip in [Chip::Kind, Chip::In, Chip::From]
        .into_iter()
        .filter(|c| posts || *c == Chip::Kind)
    {
        let set = s.label(chip);
        let shown = match set {
            Some(l) => format!("{}: {l}", chip.title()),
            None => chip.title().to_owned(),
        };
        // "Kind: Channels and roles" is wider than a phone at the largest text, so it wraps:
        // `ui::wrapping`, with the kit's key left on the label.
        let label = shown.clone();
        let button = Button::new(shown)
            .variant(if set.is_some() {
                ButtonVariant::Neutral
            } else {
                ButtonVariant::Outline
            })
            .on_press(move |st: &mut State| {
                if let Some(s) = find(st) {
                    s.picker = Some(chip);
                }
            })
            .label_with(move |font, ink| {
                let words = text(label).key("label").font(font).color(ink);
                words.wrap().min_w(0.0)
            })
            .build(k)
            .h_fit()
            .min_h(k.text_size(24.0))
            .min_w(0.0)
            .shrink()
            .key(format!("chip-{}", chip.name()));
        let mut one = row().gap(2.0).center_y().min_w(0.0).shrink().child(
            Menu::new(format!("chip-{}", chip.name()))
                .trigger(button)
                .open(s.picker == Some(chip))
                .build_trigger(k)
                .min_w(0.0)
                .shrink(),
        );
        if set.is_some() {
            one = one.child(
                super::icons::glyph(&super::icons::CLOSE, format!("Clear {}", chip.title()))
                    .on_press(move |st: &mut State| choose(st, chip, None))
                    .build(k)
                    .key(format!("chip-{}-clear", chip.name())),
            );
        }
        out = out.child(one);
    }
    out
}

/// The chips set, as the empty list names them.
fn chips_line(s: &Search) -> Option<String> {
    let posts = narrows_posts(s.kind.as_ref().map(|(v, _)| v.as_str()));
    let set: Vec<String> = [Chip::Kind, Chip::In, Chip::From]
        .into_iter()
        .filter(|c| posts || *c == Chip::Kind)
        .filter_map(|c| s.label(c).map(|l| format!("{}: {l}", c.title())))
        .collect();
    (!set.is_empty()).then(|| set.join(" · "))
}

fn note(words: &str, key: &str, k: &Kit) -> El {
    text(words.to_owned())
        .font(k.ty.ui)
        .color(k.c.text_muted)
        .px(16.0)
        .key(key.to_owned())
}

/// The console's results, which read the next page on reaching their end. `grouped` says that
/// channels or roles stand above them.
fn found(s: &Search, k: &Kit, grouped: bool, now: i64) -> Vec<El> {
    let typed = s.asked.words.clone();
    let words = thread::words(&typed);
    let mut rows = Vec::new();
    match s.read {
        Read::Idle => {}
        Read::TooLong => rows.push(note("Search is limited to 200 bytes", "search-too-long", k)),
        Read::Loading => rows.push(note("Loading", "search-loading", k)),
        Read::SignIn => rows.push(super::session::search_sign_in(k, retry)),
        Read::Failed => rows.push(
            col()
                .px(16.0)
                .gap(8.0)
                .child(
                    text("Could not search")
                        .font(k.ty.ui)
                        .color(k.c.text_base)
                        .key("search-error"),
                )
                .child(
                    row().child(
                        Button::new("Try again")
                            .on_press(retry)
                            .build(k)
                            .key("search-try-again"),
                    ),
                ),
        ),
        Read::Ready if s.results.is_empty() => {
            if !grouped {
                rows.extend(nothing(s, k));
            }
        }
        Read::Ready => {
            let last = s.results.len() - 1;
            // The group's rows stand before these in what Up and Down walk.
            let before = s.group_keys().len();
            for (i, f) in s.results.iter().enumerate() {
                let mut r = result(f, &words, &typed, s.sel == Some(before + i), k, now);
                if i == last {
                    // The last row reached by VoiceOver or the keyboard reads the next page.
                    r = r.on_focus_change(|st: &mut State, focused, _| {
                        if focused {
                            more(st)
                        }
                    });
                }
                if i > 0 {
                    // Rows are ruled: a line between one and the next.
                    rows.push(
                        el().key(format!("search-rule-{i}"))
                            .w_full()
                            .h(1.0)
                            .fill(k.c.border_muted)
                            .a11y_hidden(),
                    );
                }
                rows.push(r);
            }
            if s.more {
                rows.push(note("Loading", "search-more", k));
            }
            if s.more_failed {
                rows.push(
                    col()
                        .px(16.0)
                        .py(8.0)
                        .gap(8.0)
                        .child(
                            text("Could not load more")
                                .font(k.ty.ui)
                                .color(k.c.text_base)
                                .key("search-more-error"),
                        )
                        .child(
                            row().child(
                                Button::new("Try again")
                                    .on_press(retry_more)
                                    .build(k)
                                    .key("search-more-retry"),
                            ),
                        ),
                );
            }
        }
    }
    if matches!(s.read, Read::Ready) {
        match s.sessions {
            Sessions::Ok => {}
            Sessions::SignIn => rows.push(super::session::search_sign_in(k, retry_sessions)),
            Sessions::Failed => rows.push(super::session::search_failed(k, retry_sessions)),
        }
    }
    rows
}

/// What says that nothing was found, and the chips set.
fn nothing(s: &Search, k: &Kit) -> Vec<El> {
    let mut out = vec![note("Nothing matches", "search-empty", k)];
    if let Some(line) = chips_line(s) {
        out.push(small(line, k).px(16.0).pt(4.0).key("search-empty-chips"));
    }
    out
}

/// The channels and roles, then what the console found.
fn list(s: &Search, k: &Kit, now: i64) -> El {
    let mut rows = col().w_full().pb(16.0);
    let group = named::view(s, k);
    let grouped = group.is_some();
    if let Some(group) = group {
        rows = rows.child(group);
    }
    let below = match s.places_alone() {
        // The console is not searched.
        true if s.named().is_some_and(<[_]>::is_empty) => nothing(s, k),
        true => Vec::new(),
        false => found(s, k, grouped, now),
    };
    if grouped && !below.is_empty() {
        rows = rows.child(
            el().key("search-named-rule")
                .w_full()
                .h(1.0)
                .fill(k.c.border_muted)
                .a11y_hidden(),
        );
    }
    for one in below {
        rows = rows.child(one);
    }
    col()
        .key("search-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .on_scroll_tail_gap(48.0, |st: &mut State, far| {
            if !far {
                more(st)
            }
        })
        .child(rows)
}

pub(crate) fn view(s: &Search, k: &Kit, back: bool, device: &Device) -> El {
    let panel = col()
        .w_full()
        .h_full()
        .child(super::settings::head("Search", back && device.phone, k))
        .child(field(s, k))
        .child(chips(s, k))
        .child(el().w_full().h(1.0).fill(k.c.border_muted).a11y_hidden())
        .child(list(s, k, (device.now)()));
    row()
        .key("search")
        .w_full()
        .h_full()
        .justify_center()
        .child(panel.max_w(PANEL))
}

/// The open chip's picker: a menu under the chip from 900 points, else a sheet.
pub(super) fn picker(st: &State, k: &Kit, width: f32, cx: &Cx<State>, layer: &mut Vec<El>) {
    let Some(s) = shown(st) else {
        return;
    };
    let Some(chip) = s.picker else {
        return;
    };
    let held = s.label(chip).map(str::to_owned);
    let mut choices = vec![(None, "Any".to_owned())];
    choices.extend(
        Search::options(chip, home::nav_now(st))
            .into_iter()
            .map(|(v, l)| (Some((v, l.clone())), l)),
    );
    let name = chip.name();
    if width >= WIDE {
        let mut menu = Menu::new(format!("chip-{name}"))
            .open(true)
            .on_close(close_picker);
        for (n, (value, label)) in choices.into_iter().enumerate() {
            let checked = held.as_deref() == value.as_ref().map(|(_, l)| l.as_str());
            menu = menu.item(
                MenuItem::new(label)
                    .key(format!("pick-{name}-{n}"))
                    .checked(checked)
                    .on_select(move |st: &mut State| choose(st, chip, value.clone())),
            );
        }
        menu.build_overlay(k, layer);
        return;
    }
    // The list takes what the title leaves of the screen, and scrolls inside it.
    let mut body = col()
        .w_full()
        .shrink()
        .min_h(0.0)
        .pb(16.0)
        .scroll(ScrollSpec::default());
    for (n, (value, label)) in choices.into_iter().enumerate() {
        let checked = held.as_deref() == value.as_ref().map(|(_, l)| l.as_str());
        body = body.child(
            row()
                .key(format!("pick-{name}-{n}"))
                .w_full()
                .px(16.0)
                .py(10.0)
                .center_y()
                .role("button")
                .label(label.clone())
                .on_press(move |st: &mut State| choose(st, chip, value.clone()))
                .child(text(label).font(k.ty.ui).color(k.c.text_base).grow(1.0))
                .children(checked.then(|| {
                    super::icons::mark(&super::icons::CHECK, super::icons::GLYPH, k.c.text_base)
                })),
        );
    }
    Dialog::new(format!("picker-{name}"), chip.title())
        .open(true)
        .width(width.min(400.0) - 32.0)
        .fit()
        .child(body)
        .on_close(close_picker)
        .build(k, layer);
    super::dialog_surface::keep_clear(cx, super::dialog_surface::MARGIN, layer);
}

/// What the tests wait on.
#[cfg(test)]
pub(crate) fn settled(st: &State) -> bool {
    shown(st).is_some_and(|s| s.due.is_none() && !matches!(s.read, Read::Loading) && !s.more)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Condvar, Mutex};

    use rune::{Key, KeyEvent, Mods, Runtime};
    use serde_json::{Value, json};

    use super::*;
    use crate::client::{Answer, Fetch, NoAnswer};
    use crate::fixtures::Fake;
    use crate::ui_tests::{
        KEPT, PHONE, WIDE, compare, has, home_settled, kept, press, read, runtime, texts,
    };

    /// Draws frames until `done` holds. A read lands on the frame after it posts its answer, so
    /// between frames the test waits on the post, or 5 ms when none comes: a change that needs
    /// only another frame, with no post, is seen too. Fails after 10 s, naming `done`.
    pub(super) fn until(rt: &mut Runtime<State>, done: impl Fn(&State) -> bool) {
        let start = std::time::Instant::now();
        loop {
            let seen = crate::ui::posted::count();
            rt.frame(1.0 / 60.0);
            if read(rt, &done) {
                rt.frame(1.0 / 60.0);
                return;
            }
            assert!(
                start.elapsed() < std::time::Duration::from_secs(10),
                "{} never held",
                std::any::type_name_of_val(&done)
            );
            crate::ui::posted::wait_past(seen, std::time::Duration::from_millis(5));
        }
    }

    pub(super) fn home(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
        let mut rt = runtime(fake, kept(KEPT), size);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt
    }

    pub(super) fn open(rt: &mut Runtime<State>, from: &str) {
        crate::ui_tests::tap(rt, from);
        rt.frame(1.0 / 60.0);
        assert!(
            read(rt, |st| matches!(st.top(), Screen::Search(_))),
            "{from} opens search"
        );
    }

    pub(super) fn typed(rt: &mut Runtime<State>, s: &str) {
        for c in s.chars() {
            press(rt, Key::Text(c.to_string()));
        }
    }

    /// Types `s` and waits for its answer.
    pub(super) fn search(rt: &mut Runtime<State>, s: &str) {
        typed(rt, s);
        rt.frame(QUIET);
        until(rt, settled);
    }

    pub(super) fn searches(fake: &Fake) -> Vec<String> {
        fake.asked()
            .into_iter()
            .filter_map(|u| u.split_once("/api/search?").map(|(_, q)| q.to_owned()))
            .collect()
    }

    #[test]
    fn thread_search_row_shows_queued_work_instead_of_the_matching_preview() {
        let fake = Arc::new(Fake::console());
        let mut page: Value = serde_json::from_str(crate::fixtures::search::SEARCH).unwrap();
        page["results"][0]["activity"] = json!([{"role":"flywheel", "state":"queued", "since":0}]);
        page["results"][1]["activity"] =
            json!([{"role":"switchyard", "state":"working", "since":0}]);
        // Held up on its machine: the reason, never "is working".
        page["results"][1]["role_machines"] = json!([{"role": "switchyard",
            "default_host": "box", "saved_override": null, "selected_host": "box",
            "generation": null, "sessions": [{"activation": 8, "machines": {
                "selected_host": "box", "actual_host": "box", "state": "stop pending",
                "blocking_reason": "waiting for confirmed termination",
                "delivery_state": null}}]}]);
        fake.serve("/api/search?q=box", page.to_string());
        let mut rt = home(&fake, PHONE);
        open(&mut rt, "bar-search");
        search(&mut rt, "box");
        let words = texts(&rt).join("\n");
        for line in [
            "Flywheel is waiting to start",
            "Switchyard: stop pending: waiting",
        ] {
            assert!(words.contains(line), "{line}: {words}");
        }
        assert!(!words.contains("is working"), "{words}");
    }

    #[test]
    fn a_long_chip_sheet_on_the_phone_scrolls_to_its_last_row_and_a_drag_picks_nothing() {
        let fake = Arc::new(Fake::console());
        // Short, so the places do not all fit.
        let size = (PHONE.0, 420.0);
        let mut rt = home(&fake, size);
        open(&mut rt, "bar-search");
        let safe = [59.0, 0.0, 34.0, 0.0];
        rt.set_safe_area(safe);
        rt.frame(1.0 / 60.0);
        crate::ui_tests::click(&mut rt, "chip-in");
        let n = read(&mut rt, |st| {
            Search::options(Chip::In, home::nav_now(st)).len()
        });
        let last = format!("pick-in-{n}");
        let [_, top, _, height] = crate::ui_tests::rect(&rt, "picker-in-dialog");
        assert!(top >= safe[0] && top + height <= size.1 - safe[2]);
        let foot = |rt: &Runtime<State>| {
            let [_, y, _, h] = crate::ui_tests::rect(rt, &last);
            y + h
        };
        assert!(foot(&rt) > top + height, "the rows fit: nothing to scroll");
        for _ in 0..4 {
            let [x, y, w, h] = crate::ui_tests::rect(&rt, "picker-in-dialog");
            let (x, y) = (x + w / 2.0, y + h - 60.0);
            rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
            for step in 1..=8 {
                let at = y - 40.0 * step as f32;
                rt.touch(1, rune::TouchPhase::Moved, x, at, 0.05 * f64::from(step));
            }
            rt.touch(1, rune::TouchPhase::Ended, x, y - 320.0, 0.5);
            rt.settle_all();
            rt.frame(1.0 / 60.0);
        }
        assert!(has(&rt, "picker-in-dialog"), "a drag picked a row");
        assert!(foot(&rt) <= top + height, "{last} is not reached");
        crate::ui_tests::finger_tap(&mut rt, &last);
        assert!(!has(&rt, "picker-in-dialog"), "the sheet stays open");
        read(&mut rt, |st| {
            let want = Search::options(Chip::In, home::nav_now(st)).pop();
            assert_eq!(shown(st).unwrap().place, want, "{last} was not picked");
        });
    }

    fn ids(rt: &mut Runtime<State>) -> Vec<String> {
        read(rt, |st| {
            shown(st)
                .unwrap()
                .results
                .iter()
                .map(|f| match f {
                    Found::Topic(t) => t.id.to_string(),
                    Found::Ticket(t) => t.id.clone(),
                    Found::Session(h) => super::super::session::hit_key(h),
                })
                .collect()
        })
    }

    pub(super) fn cmd(rt: &mut Runtime<State>, key: Key) {
        rt.key(KeyEvent {
            key,
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn search_opens_from_the_bar_tab_on_the_iphone_with_the_three_chips() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, PHONE);
        open(&mut rt, "bar-search");
        for chip in ["chip-kind", "chip-in", "chip-from"] {
            assert!(has(&rt, chip), "{chip}");
        }
        search(&mut rt, "box");
        assert_eq!(searches(&fake), ["q=box"]);
        assert_eq!(ids(&mut rt), ["30", "50", "t-56"]);
        compare(&mut rt, "search-390");
        rt.set_system_dark(true);
        rt.frame(1.0 / 60.0);
        compare(&mut rt, "search-390-dark");
    }

    #[test]
    fn search_opens_from_the_left_column_and_command_k_on_the_mac_and_escape_closes_it() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, WIDE);
        open(&mut rt, "side-search");
        press(&mut rt, Key::Escape);
        assert!(!has(&rt, "search"), "Escape closes the panel");
        cmd(&mut rt, Key::Text("k".into()));
        assert!(has(&rt, "search"), "Command-K opens it");
        search(&mut rt, "box");
        let [_, _, w, _] = crate::ui_tests::rect(&rt, "search-capsule");
        assert!(w <= PANEL, "the panel is at most 640 wide");
        compare(&mut rt, "search-1200");
    }

    #[test]
    fn the_app_asks_200_ms_after_the_last_key() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, PHONE);
        open(&mut rt, "bar-search");
        typed(&mut rt, "bo");
        rt.frame(0.15);
        typed(&mut rt, "x");
        rt.frame(0.15);
        assert!(
            searches(&fake).is_empty(),
            "a key starts the quiet time again"
        );
        rt.frame(0.06);
        until(&mut rt, settled);
        assert_eq!(
            searches(&fake),
            ["q=box"],
            "only the words after the last key are asked"
        );
    }

    #[test]
    fn on_the_phone_search_opens_over_the_channel_and_back_returns_to_it() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, PHONE);
        crate::ui_tests::tap(&mut rt, "channel-eval");
        rt.frame(1.0 / 60.0);
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::Channel(_))));
        open(&mut rt, "bar-search");
        assert_eq!(
            read(&mut rt, |st| shown(st).unwrap().place.clone()),
            Some(("eval".to_owned(), "Eval".to_owned())),
            "In starts set to the channel"
        );
        rt.update(|st, _| super::super::back(st));
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        assert!(
            read(&mut rt, |st| matches!(st.top(), Screen::Channel(_))),
            "Back returns to the channel, not Home"
        );
    }

    #[test]
    fn a_thread_row_and_a_ticket_row_are_ruled() {
        let fake = Arc::new(Fake::console());
        for size in [PHONE, WIDE] {
            let mut rt = home(&fake, size);
            if size == PHONE {
                open(&mut rt, "bar-search");
            } else {
                cmd(&mut rt, Key::Text("k".into()));
            }
            search(&mut rt, "box");
            assert_eq!(ids(&mut rt).len(), 3);
            assert!(!has(&rt, "search-rule-0"), "no rule above the first row");
            assert!(has(&rt, "search-rule-1") && has(&rt, "search-rule-2"));
            assert!(!has(&rt, "search-rule-3"));
        }
    }

    /// The text of the field.
    fn field_text(rt: &mut Runtime<State>) -> String {
        read(rt, |st| shown(st).unwrap().edit.text.clone())
    }

    #[test]
    fn the_field_takes_at_most_200_bytes_and_a_paste_is_cut_at_a_whole_character() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, PHONE);
        open(&mut rt, "bar-search");
        typed(&mut rt, &"a".repeat(200));
        typed(&mut rt, "b");
        rt.frame(1.0 / 60.0);
        assert_eq!(
            field_text(&mut rt),
            "a".repeat(200),
            "a key past the limit adds nothing"
        );
        // A paste of 201 bytes lands in the field.
        let paste = |rt: &mut Runtime<State>, text: String| {
            rt.update(move |st, _| {
                let e = &mut find(st).unwrap().edit;
                e.text = text;
                e.set_caret(e.text.len());
            });
            rt.frame(1.0 / 60.0);
            field_text(rt)
        };
        assert_eq!(paste(&mut rt, "a".repeat(201)), "a".repeat(200));
        // A two-byte character that starts at byte 199 does not fit: the cut is before it.
        let at_the_edge = format!("{}é", "a".repeat(199));
        assert_eq!(at_the_edge.len(), 201);
        assert_eq!(paste(&mut rt, at_the_edge), "a".repeat(199));
        // One that ends at byte 200 fits.
        let fits = format!("{}é", "a".repeat(198));
        assert_eq!(paste(&mut rt, fits.clone()), fits);
    }

    /// Answers every search with 400, and counts them.
    struct Refuse(Arc<Fake>, Mutex<usize>);

    impl Fetch for Refuse {
        fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
            if url.contains("/api/search") {
                *self.1.lock().unwrap() += 1;
                return Ok(Answer {
                    status: 400,
                    body: r#"{"error":"bad_request"}"#.into(),
                });
            }
            self.0.get(url)
        }
    }

    #[test]
    fn a_search_the_console_refuses_for_length_says_so_and_offers_no_retry() {
        let refuse = Arc::new(Refuse(Arc::new(Fake::console()), Mutex::new(0)));
        let mut rt = crate::ui_tests::headless(
            crate::ui::app(
                Arc::clone(&refuse) as _,
                kept(KEPT),
                crate::ui_tests::device(PHONE, crate::profile::Profile::None),
            ),
            PHONE,
        );
        rt.frame(0.0);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        open(&mut rt, "bar-search");
        search(&mut rt, "box");
        assert!(has(&rt, "search-too-long"));
        assert!(
            texts(&rt)
                .iter()
                .any(|t| t == "Search is limited to 200 bytes")
        );
        assert!(!has(&rt, "search-error") && !has(&rt, "search-try-again"));
        rt.frame(1.0);
        assert_eq!(*refuse.1.lock().unwrap(), 1, "it is not asked again");
    }

    /// Holds the ask for `q=bo` until let through, then answers it with no results.
    struct Held {
        fake: Arc<Fake>,
        open: Mutex<bool>,
        opened: Condvar,
    }

    impl Fetch for Held {
        fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
            if url.ends_with("q=bo") {
                let open = self.open.lock().unwrap();
                drop(self.opened.wait_while(open, |o| !*o));
                return Ok(Answer {
                    status: 200,
                    body: r#"{"results":[],"next_before":null}"#.into(),
                });
            }
            self.fake.get(url)
        }
    }

    /// The app on the phone reading through [`Held`], with Home read.
    fn held_app() -> (Runtime<State>, Arc<Held>) {
        let held = Arc::new(Held {
            fake: Arc::new(Fake::console()),
            open: Mutex::new(false),
            opened: Condvar::new(),
        });
        let mut rt = crate::ui_tests::headless(
            crate::ui::app(
                Arc::clone(&held) as _,
                kept(KEPT),
                crate::ui_tests::device(PHONE, crate::profile::Profile::None),
            ),
            PHONE,
        );
        rt.frame(0.0);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        (rt, held)
    }

    #[test]
    fn an_answer_to_an_older_ask_is_dropped() {
        let (mut rt, held) = held_app();
        open(&mut rt, "bar-search");
        typed(&mut rt, "bo");
        rt.frame(QUIET);
        let landed = read(&mut rt, |st| st.landed);
        typed(&mut rt, "x");
        rt.frame(QUIET);
        until(&mut rt, |st| st.landed == landed + 1);
        assert_eq!(ids(&mut rt), ["30", "50", "t-56"]);
        // The ask for "bo" lands after the one for "box": it changes nothing.
        *held.open.lock().unwrap() = true;
        held.opened.notify_all();
        until(&mut rt, |st| st.landed == landed + 2);
        assert_eq!(ids(&mut rt), ["30", "50", "t-56"]);
    }

    /// The nav with Eval hidden.
    fn hidden_eval(fake: &Fake) {
        let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        nav["works"][0]["hidden"] = json!(true);
        fake.serve("/api/nav", nav.to_string());
    }

    #[test]
    fn the_pickers_list_what_the_nav_read_and_any_clears_a_chip() {
        let fake = Arc::new(Fake::console());
        hidden_eval(&fake);
        let mut rt = home(&fake, PHONE);
        open(&mut rt, "bar-search");
        search(&mut rt, "box");
        crate::ui_tests::tap(&mut rt, "chip-in");
        rt.frame(1.0 / 60.0);
        let shown = texts(&rt);
        for name in ["Any", "General", "Eval", "Flaky tests", "Surveyor's page"] {
            assert!(
                shown.iter().any(|t| t == name),
                "In lists {name}: {shown:?}"
            );
        }
        // Any, General, then Eval, hidden on Home.
        crate::ui_tests::tap(&mut rt, "pick-in-2");
        rt.frame(QUIET);
        until(&mut rt, settled);
        assert_eq!(searches(&fake).last().unwrap(), "q=box&in=eval");
        assert!(texts(&rt).iter().any(|t| t == "In: Eval"));
        crate::ui_tests::tap(&mut rt, "chip-from");
        rt.frame(1.0 / 60.0);
        let shown = texts(&rt);
        for name in ["Any", "Surveyor", "Design", "You"] {
            assert!(
                shown.iter().any(|t| t == name),
                "From lists {name}: {shown:?}"
            );
        }
        let owner = read(&mut rt, |st| {
            Search::options(Chip::From, home::nav_now(st)).len()
        });
        crate::ui_tests::tap(&mut rt, &format!("pick-from-{owner}"));
        rt.frame(QUIET);
        until(&mut rt, settled);
        assert_eq!(searches(&fake).last().unwrap(), "q=box&in=eval&from=owner");
        crate::ui_tests::tap(&mut rt, "chip-in");
        rt.frame(1.0 / 60.0);
        crate::ui_tests::tap(&mut rt, "pick-in-0");
        rt.frame(QUIET);
        until(&mut rt, settled);
        assert_eq!(searches(&fake).last().unwrap(), "q=box&from=owner");
    }

    #[test]
    fn on_the_mac_a_chip_opens_a_menu() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, WIDE);
        open(&mut rt, "side-search");
        crate::ui_tests::tap(&mut rt, "chip-kind");
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "chip-kind-menu"));
        crate::ui_tests::tap(&mut rt, "pick-kind-2");
        rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "chip-kind-menu"));
        crate::ui_tests::tap(&mut rt, "search-field");
        typed(&mut rt, "box");
        rt.frame(QUIET);
        until(&mut rt, settled);
        assert_eq!(searches(&fake), ["q=box&kind=ticket&in=general"]);
    }

    #[test]
    fn nothing_found_says_so_with_the_chips_set() {
        let fake = Arc::new(Fake::console());
        fake.serve(
            "/api/search?q=box&kind=ticket",
            r#"{"results":[],"next_before":null}"#,
        );
        let mut rt = home(&fake, PHONE);
        open(&mut rt, "bar-search");
        crate::ui_tests::tap(&mut rt, "chip-kind");
        rt.frame(1.0 / 60.0);
        crate::ui_tests::tap(&mut rt, "pick-kind-2");
        rt.frame(1.0 / 60.0);
        crate::ui_tests::tap(&mut rt, "search-field");
        search(&mut rt, "box");
        let shown = texts(&rt);
        assert!(shown.iter().any(|t| t == "Nothing matches"), "{shown:?}");
        assert!(shown.iter().any(|t| t == "Kind: Tickets"), "{shown:?}");
    }

    fn find_count(rt: &mut Runtime<State>) -> String {
        crate::ui_tests::on_screen(rt)
            .into_iter()
            .find(|e| e.key.as_deref() == Some("find-count"))
            .and_then(|e| e.text)
            .unwrap_or_default()
    }

    /// The thread's read has landed.
    fn thread_ready(st: &State) -> bool {
        st.open()
            .any(|s| matches!(s, Screen::Thread(t) if matches!(t.read, thread::Read::Ready(_))))
    }

    #[test]
    fn a_thread_opens_at_its_first_match_marks_the_words_and_steps_through_them() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, PHONE);
        open(&mut rt, "bar-search");
        search(&mut rt, "the box");
        crate::ui_tests::tap(&mut rt, "result-30");
        until(&mut rt, thread_ready);
        assert_eq!(find_count(&mut rt), "1 of 4");
        assert!(
            fake.asked()
                .iter()
                .any(|u| u.ends_with("/api/topics/30?q=the%20box"))
        );
        assert!(has(&rt, "post-30") && has(&rt, "mark-30-0"));
        assert!(has(&rt, "find-previous") && has(&rt, "find-next") && has(&rt, "find-close"));
        crate::ui_tests::tap(&mut rt, "find-next");
        rt.frame(1.0 / 60.0);
        assert_eq!(find_count(&mut rt), "2 of 4");
        crate::ui_tests::tap(&mut rt, "find-previous");
        rt.frame(1.0 / 60.0);
        crate::ui_tests::tap(&mut rt, "find-previous");
        rt.frame(1.0 / 60.0);
        assert_eq!(
            find_count(&mut rt),
            "4 of 4",
            "Previous from the first goes to the last"
        );
        assert!(
            rt.accessibility_json().to_string().contains("4 of 4"),
            "the count is in the accessibility tree"
        );
        crate::ui_tests::tap(&mut rt, "find-close");
        rt.frame(1.0 / 60.0);
        assert!(
            !has(&rt, "find-bar") && !has(&rt, "mark-30-0"),
            "Close removes bar and marks"
        );
    }

    #[test]
    fn on_the_mac_a_thread_opens_in_the_rail_beside_its_home() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, WIDE);
        open(&mut rt, "side-search");
        search(&mut rt, "box");
        crate::ui_tests::tap(&mut rt, "result-30");
        until(&mut rt, thread_ready);
        // A picked result goes to its thread's home, the thread beside it (D-1004-1).
        until(&mut rt, |st| {
            st.open().any(|s| matches!(s, Screen::Channel(_)))
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(find_count(&mut rt), "1 of 4");
        assert!(
            has(&rt, "rail") && !has(&rt, "search"),
            "the thread's home takes the main column"
        );
    }

    /// Thread 30 as the console answers a search for `q`: `matches` for it, `title` for its
    /// title and `long` for the text of its first post when given.
    fn found(fake: &Fake, q: &str, title: &str, matches: Value, long: Option<String>) {
        let (_, body) = crate::fixtures::thread::THREADS
            .iter()
            .find(|(id, _)| *id == 30)
            .unwrap();
        let mut thread: Value = serde_json::from_str(body).unwrap();
        thread["title"] = json!(title);
        thread["matches"] = matches;
        if let Some(long) = long {
            thread["posts"][0]["text"] = json!(long);
        }
        fake.serve(
            &format!("/api/topics/30?q={}", q.replace(' ', "%20")),
            thread.to_string(),
        );
    }

    /// Opens thread 30 from search for `q`, as the row does, and waits for its read.
    fn open_found(rt: &mut Runtime<State>, q: &str) {
        let (origin, q) = (KEPT.to_owned(), q.to_owned());
        rt.update(move |st, _| thread::open_found(st, origin, 30, "Title".into(), &q));
        until(rt, thread_ready);
    }

    #[test]
    fn a_title_only_hit_opens_at_the_newest_posts_and_says_it_matched_the_title() {
        let fake = Arc::new(Fake::console());
        found(
            &fake,
            "merge queue",
            "Moving the merge queue",
            json!([]),
            None,
        );
        // The search answers with thread 30 as a hit on its title alone: no post matches.
        let mut all: Value = serde_json::from_str(crate::fixtures::search::SEARCH).unwrap();
        let mut hit = all["results"][0].clone();
        hit["matches"] = json!(0);
        hit["in_title"] = json!(true);
        hit["title"] = json!("Moving the merge queue");
        all["results"] = json!([hit]);
        fake.serve("/api/search?q=merge%20queue", all.to_string());
        let mut rt = home(&fake, PHONE);
        open(&mut rt, "bar-search");
        search(&mut rt, "merge queue");
        assert_eq!(
            ids(&mut rt),
            ["30"],
            "the title-only hit stays in the results"
        );
        crate::ui_tests::tap(&mut rt, "result-30");
        until(&mut rt, thread_ready);
        rt.frame(1.0 / 60.0);
        assert_eq!(find_count(&mut rt), "Matched the title");
        assert!(
            !texts(&rt)
                .iter()
                .any(|t| t.contains("Moving the merge queue")),
            "the thread draws no title (D-734-1)"
        );
        assert!(!has(&rt, "mark-30-0"), "no post is marked");
        for key in ["find-previous", "find-next"] {
            let off = crate::ui_tests::on_screen(&rt)
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .is_some_and(|e| e.disabled);
            assert!(off, "{key} is off: no post to step to");
        }
        // The default window: the newest post is in it.
        assert!(has(&rt, "post-38"));
    }

    #[test]
    fn a_title_that_holds_only_some_of_the_words_is_not_a_title_hit() {
        let fake = Arc::new(Fake::console());
        // "merge" is in the title, "tests" would be in a post, and no post holds both.
        found(
            &fake,
            "merge tests",
            "Moving the merge queue",
            json!([]),
            None,
        );
        let mut rt = home(&fake, PHONE);
        open_found(&mut rt, "merge tests");
        rt.frame(1.0 / 60.0);
        assert_eq!(find_count(&mut rt), "No matches");
    }

    #[test]
    fn a_hit_on_the_posts_alone_marks_the_posts() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, PHONE);
        open_found(&mut rt, "tests");
        rt.frame(1.0 / 60.0);
        assert_eq!(find_count(&mut rt), "1 of 1");
        assert!(has(&rt, "mark-32-0"));
    }

    #[test]
    fn a_hit_on_the_title_and_the_posts_opens_at_the_first_post_and_marks_it() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, PHONE);
        open_found(&mut rt, "box");
        rt.frame(1.0 / 60.0);
        assert_eq!(find_count(&mut rt), "1 of 4");
        assert!(has(&rt, "mark-30-0"));
    }

    #[test]
    fn a_match_past_the_fold_of_a_long_post_opens_the_post_whole_and_marked() {
        let fake = Arc::new(Fake::console());
        let long = format!("{} zebra", "word ".repeat(600));
        found(&fake, "zebra", "Long", json!([30]), Some(long));
        let mut rt = home(&fake, PHONE);
        open_found(&mut rt, "zebra");
        rt.frame(1.0 / 60.0);
        assert_eq!(find_count(&mut rt), "1 of 1");
        assert!(has(&rt, "mark-30-0"), "the word past the fold is marked");
        assert!(has(&rt, "more-30"), "the post can be folded again");
    }

    /// `n` threads that hold "box", from `from` down.
    fn page(from: u64, n: u64, next: Option<&str>) -> String {
        let all: Value = serde_json::from_str(crate::fixtures::search::SEARCH).unwrap();
        let results: Vec<Value> = (from..from + n)
            .map(|id| {
                let mut t = all["results"][0].clone();
                t["id"] = json!(id);
                t["title"] = json!(format!("Thread {id} about the box"));
                t
            })
            .collect();
        json!({"results": results, "next_before": next}).to_string()
    }

    /// Two pages for "box": 20 threads from 100, then 3 from 200.
    fn two_pages(fake: &Fake) {
        two_pages_in(fake, "");
    }

    /// Two pages for "box" searched with `scope` (`&in=<place>`, or none for everywhere).
    fn two_pages_in(fake: &Fake, scope: &str) {
        fake.serve(
            &format!("/api/search?q=box{scope}"),
            page(100, 20, Some("c1")),
        );
        fake.serve(
            &format!("/api/search?q=box{scope}&before=c1"),
            page(200, 3, None),
        );
    }

    fn result_count(st: &State) -> usize {
        shown(st).map_or(0, |s| s.results.len())
    }

    #[test]
    fn the_next_page_is_read_on_reaching_the_end() {
        let fake = Arc::new(Fake::console());
        two_pages(&fake);
        let mut rt = home(&fake, PHONE);
        open(&mut rt, "bar-search");
        search(&mut rt, "box");
        assert_eq!(ids(&mut rt).len(), 20);
        assert_eq!(searches(&fake), ["q=box"], "the end is not reached yet");
        rt.wheel(195.0, 600.0, -20_000.0);
        until(&mut rt, |st| result_count(st) == 23);
        assert_eq!(searches(&fake), ["q=box", "q=box&before=c1"]);
        // The last page has no next: nothing more is asked or drawn.
        for _ in 0..10 {
            rt.wheel(195.0, 600.0, -600.0);
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(searches(&fake).len(), 2);
        assert!(!has(&rt, "search-more"));
    }

    #[test]
    fn the_next_page_is_read_on_focusing_the_last_row_with_the_keyboard() {
        let fake = Arc::new(Fake::console());
        // The Mac opens on General, so Search starts in it.
        two_pages_in(&fake, "&in=general");
        let mut rt = home(&fake, WIDE);
        open(&mut rt, "side-search");
        search(&mut rt, "box");
        let focused = |rt: &Runtime<State>| {
            crate::ui_tests::on_screen(rt)
                .into_iter()
                .find(|e| e.focused)
                .and_then(|e| e.key)
        };
        // Tab walks the chips and then the rows to the last one.
        for _ in 0..40 {
            if focused(&rt).as_deref() == Some("result-119") {
                break;
            }
            press(&mut rt, Key::Tab);
            if focused(&rt).as_deref() == Some("result-100") {
                assert_eq!(searches(&fake).len(), 1, "the first row does not ask");
            }
        }
        assert_eq!(focused(&rt).as_deref(), Some("result-119"));
        until(&mut rt, |st| result_count(st) == 23);
        assert_eq!(
            searches(&fake),
            ["q=box&in=general", "q=box&in=general&before=c1"]
        );
    }

    #[test]
    fn the_next_page_is_read_when_voiceover_focuses_the_last_row() {
        let fake = Arc::new(Fake::console());
        two_pages(&fake);
        let mut rt = home(&fake, PHONE);
        open(&mut rt, "bar-search");
        search(&mut rt, "box");
        assert!(rt.accessibility_action("result-118", rune::rune_a11y::Action::Focus, None));
        rt.frame(1.0 / 60.0);
        assert_eq!(
            searches(&fake).len(),
            1,
            "a row before the last does not ask"
        );
        assert!(rt.accessibility_action("result-119", rune::rune_a11y::Action::Focus, None));
        until(&mut rt, |st| result_count(st) == 23);
        assert_eq!(searches(&fake), ["q=box", "q=box&before=c1"]);
    }

    #[test]
    fn a_next_page_that_fails_says_so_and_asks_again_on_try_again() {
        let fake = Arc::new(Fake::console());
        two_pages(&fake);
        fake.serve("/api/search?q=box&before=c1", "{");
        let mut rt = home(&fake, PHONE);
        open(&mut rt, "bar-search");
        search(&mut rt, "box");
        rt.wheel(195.0, 600.0, -20_000.0);
        until(&mut rt, |st| shown(st).is_some_and(|s| s.more_failed));
        rt.frame(1.0 / 60.0);
        assert!(texts(&rt).iter().any(|t| t == "Could not load more"));
        assert!(has(&rt, "search-more-retry"));
        assert_eq!(result_count_of(&mut rt), 20);
        // Reaching the end again does not ask again by itself.
        rt.wheel(195.0, 600.0, -600.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(searches(&fake).len(), 2);
        fake.serve("/api/search?q=box&before=c1", page(200, 3, None));
        crate::ui_tests::tap(&mut rt, "search-more-retry");
        until(&mut rt, |st| result_count(st) == 23);
        assert!(!has(&rt, "search-more-error"));
    }

    fn result_count_of(rt: &mut Runtime<State>) -> usize {
        read(rt, result_count)
    }

    fn row(rt: &mut Runtime<State>) -> Option<usize> {
        read(rt, |st| shown(st).and_then(|s| s.sel))
    }

    #[test]
    fn on_the_mac_up_and_down_move_through_the_rows_and_return_opens_one() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, WIDE);
        open(&mut rt, "side-search");
        search(&mut rt, "box");
        assert_eq!(row(&mut rt), None, "the field has the focus");
        press(&mut rt, Key::Down);
        assert_eq!(row(&mut rt), Some(0));
        press(&mut rt, Key::Down);
        press(&mut rt, Key::Up);
        assert_eq!(row(&mut rt), Some(0));
        press(&mut rt, Key::Up);
        assert_eq!(
            row(&mut rt),
            None,
            "Up from the first row goes back to the field"
        );
        for _ in 0..5 {
            press(&mut rt, Key::Down);
        }
        assert_eq!(row(&mut rt), Some(2), "Down stops at the last row");
        press(&mut rt, Key::Up);
        press(&mut rt, Key::Up);
        press(&mut rt, Key::Enter);
        until(&mut rt, thread_ready);
        assert!(
            has(&rt, "rail"),
            "Return opens the row's thread in the rail"
        );
        assert!(read(
            &mut rt,
            |st| matches!(st.top(), Screen::Thread(t) if t.id == 30)
        ));
    }

    #[test]
    fn on_the_mac_down_to_the_last_row_reads_the_next_page() {
        let fake = Arc::new(Fake::console());
        // The Mac opens on General, so Search starts in it.
        two_pages_in(&fake, "&in=general");
        let mut rt = home(&fake, WIDE);
        open(&mut rt, "side-search");
        search(&mut rt, "box");
        for _ in 0..19 {
            press(&mut rt, Key::Down);
        }
        assert_eq!(row(&mut rt), Some(18));
        assert_eq!(searches(&fake).len(), 1, "not yet at the last row");
        press(&mut rt, Key::Down);
        until(&mut rt, |st| result_count(st) == 23);
        assert_eq!(
            searches(&fake),
            ["q=box&in=general", "q=box&in=general&before=c1"]
        );
    }

    #[test]
    fn typing_again_leaves_the_rows() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, WIDE);
        open(&mut rt, "side-search");
        search(&mut rt, "box");
        press(&mut rt, Key::Down);
        assert_eq!(row(&mut rt), Some(0));
        typed(&mut rt, "e");
        assert_eq!(row(&mut rt), None);
    }

    #[test]
    fn a_ticket_result_opens_its_page() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, PHONE);
        open(&mut rt, "bar-search");
        search(&mut rt, "box");
        crate::ui_tests::tap(&mut rt, "result-t-56");
        rt.frame(1.0 / 60.0);
        assert!(read(
            &mut rt,
            |st| matches!(st.top(), Screen::Ticket(t) if t.id == "t-56")
        ));
    }

    #[test]
    fn an_answer_that_lands_while_the_words_are_changing_is_dropped() {
        let (mut rt, held) = held_app();
        open(&mut rt, "bar-search");
        typed(&mut rt, "bo");
        rt.frame(QUIET);
        let landed = read(&mut rt, |st| st.landed);
        // The ask for "bo" is out; a key comes, and its answer lands before the next ask.
        typed(&mut rt, "x");
        *held.open.lock().unwrap() = true;
        held.opened.notify_all();
        until(&mut rt, |st| st.landed == landed + 1);
        assert!(
            read(&mut rt, |st| !matches!(
                shown(st).unwrap().read,
                Read::Ready
            )),
            "the answer to the older words is not drawn under the new ones"
        );
        rt.frame(QUIET);
        until(&mut rt, settled);
        assert_eq!(ids(&mut rt), ["30", "50", "t-56"]);
    }

    #[test]
    fn an_answer_to_a_closed_search_does_not_change_the_next_one() {
        let (mut rt, held) = held_app();
        open(&mut rt, "bar-search");
        typed(&mut rt, "bo");
        rt.frame(QUIET);
        let landed = read(&mut rt, |st| st.landed);
        press(&mut rt, Key::Escape);
        open(&mut rt, "bar-search");
        // Two keys and the ask: the same count of asks as the closed search had made.
        typed(&mut rt, "bx");
        rt.frame(QUIET);
        until(&mut rt, |st| st.landed == landed + 1);
        assert_eq!(ids(&mut rt), ["30", "50", "t-56"]);
        *held.open.lock().unwrap() = true;
        held.opened.notify_all();
        until(&mut rt, |st| st.landed == landed + 2);
        assert_eq!(
            ids(&mut rt),
            ["30", "50", "t-56"],
            "the closed search's answer is not this one's"
        );
    }

    /// Search opened before Home's nav read lands: its pickers list the nav once it has.
    #[test]
    fn a_picker_lists_the_nav_that_landed_after_search_opened() {
        let fake = Arc::new(Fake::console());
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| open_search(st));
        assert!(read(&mut rt, |st| home::nav_now(st).is_none()));
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, |st| home::nav_now(st).is_some());
        crate::ui_tests::tap(&mut rt, "chip-in");
        rt.frame(1.0 / 60.0);
        let shown = texts(&rt);
        for name in ["General", "Flaky tests", "Surveyor's page"] {
            assert!(
                shown.iter().any(|t| t == name),
                "In lists {name}: {shown:?}"
            );
        }
    }

    fn open_search(st: &mut State) {
        super::open(st);
    }

    #[test]
    fn command_k_keeps_the_panel_open_under_a_thread_in_the_rail() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, WIDE);
        open(&mut rt, "side-search");
        search(&mut rt, "box");
        crate::ui_tests::tap(&mut rt, "result-30");
        until(&mut rt, thread_ready);
        cmd(&mut rt, Key::Text("k".into()));
        let (text, n) = read(&mut rt, |st| {
            let s = shown(st).unwrap();
            (s.edit.text.clone(), s.results.len())
        });
        assert_eq!((text.as_str(), n), ("box", 3), "the panel is as it was");
        assert!(has(&rt, "rail"), "the thread stays open");
    }

    #[test]
    fn opened_from_a_channel_or_a_role_in_sets_to_it() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, WIDE);
        crate::ui_tests::tap(&mut rt, "channel-eval");
        rt.frame(1.0 / 60.0);
        cmd(&mut rt, Key::Text("k".into()));
        assert_eq!(
            read(&mut rt, |st| shown(st).unwrap().place.clone()),
            Some(("eval".to_owned(), "Eval".to_owned()))
        );
        search(&mut rt, "box");
        assert_eq!(searches(&fake).last().unwrap(), "q=box&in=eval");
        press(&mut rt, Key::Escape);
        crate::ui_tests::tap(&mut rt, "role-surveyor");
        rt.frame(1.0 / 60.0);
        cmd(&mut rt, Key::Text("k".into()));
        assert_eq!(
            read(&mut rt, |st| shown(st).unwrap().place.clone()),
            Some(("role:surveyor".to_owned(), "Surveyor's page".to_owned()))
        );
        assert!(texts(&rt).iter().any(|t| t == "In: Surveyor's page"));
    }

    #[test]
    fn the_mac_search_capsule_sits_under_yard_and_its_health_dot() {
        let fake = Arc::new(Fake::console());
        let rt = home(&fake, WIDE);
        let [title_x, title_y, title_w, title_h] = crate::ui_tests::rect(&rt, "home-title");
        let [dot_x, dot_y, _, dot_h] = crate::ui_tests::rect(&rt, "home-health");
        let [_, capsule_y, _, capsule_h] = crate::ui_tests::rect(&rt, "side-search");
        assert!(title_x + title_w <= dot_x, "the dot is after \"Yard\"");
        let foot = (title_y + title_h).max(dot_y + dot_h);
        assert!(foot <= capsule_y);
        assert!(capsule_y - foot < 16.0, "right under them");
        assert!(capsule_h <= 36.0, "a capsule, not a row");
        let [_, needs_y, _, _] = crate::ui_tests::rect(&rt, "recent");
        assert!(capsule_y < needs_y);
    }

    #[test]
    fn a_role_with_no_direct_row_is_in_both_pickers() {
        let fake = Arc::new(Fake::console());
        let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        nav["roles"]["scout"] = nav["roles"]["design"].clone();
        fake.serve("/api/nav", nav.to_string());
        let mut rt = home(&fake, PHONE);
        open(&mut rt, "bar-search");
        for chip in ["chip-in", "chip-from"] {
            crate::ui_tests::tap(&mut rt, chip);
            rt.frame(1.0 / 60.0);
            let shown = texts(&rt);
            let name = if chip == "chip-in" {
                "Scout's page"
            } else {
                "Scout"
            };
            assert_eq!(
                shown.iter().filter(|t| *t == name).count(),
                1,
                "{chip} lists {name} once: {shown:?}"
            );
            let design = if chip == "chip-in" {
                "Design's page"
            } else {
                "Design"
            };
            assert_eq!(
                shown.iter().filter(|t| *t == design).count(),
                1,
                "a role with a Direct row is listed once"
            );
            crate::ui_tests::tap(
                &mut rt,
                if chip == "chip-in" {
                    "pick-in-0"
                } else {
                    "pick-from-0"
                },
            );
            rt.frame(1.0 / 60.0);
        }
    }

    #[test]
    fn a_space_after_the_words_starts_the_quiet_time_again() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, PHONE);
        open(&mut rt, "bar-search");
        typed(&mut rt, "box");
        rt.frame(0.15);
        typed(&mut rt, " ");
        rt.frame(0.15);
        assert!(
            searches(&fake).is_empty(),
            "a trailing space is a key: 150 ms after it is too soon"
        );
        rt.frame(0.06);
        until(&mut rt, settled);
        assert_eq!(searches(&fake), ["q=box"]);
    }

    #[test]
    fn pressing_a_set_chip_s_cross_clears_it_in_one_press() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, PHONE);
        open(&mut rt, "bar-search");
        assert!(!has(&rt, "chip-kind-clear"), "an unset chip has no cross");
        crate::ui_tests::tap(&mut rt, "chip-kind");
        rt.frame(1.0 / 60.0);
        crate::ui_tests::tap(&mut rt, "pick-kind-2");
        rt.frame(1.0 / 60.0);
        assert!(texts(&rt).iter().any(|t| t == "Kind: Tickets"));
        crate::ui::icons::assert_glyph(&rt, "chip-kind-clear", "Clear Kind");
        crate::ui_tests::tap(&mut rt, "chip-kind-clear");
        rt.frame(1.0 / 60.0);
        assert!(read(&mut rt, |st| shown(st).unwrap().kind.is_none()));
        assert!(!has(&rt, "chip-kind-clear"));
        assert!(!read(&mut rt, |st| shown(st).unwrap().picker.is_some()));
    }

    /// A window of `width` points with a thread open in the rail over a search for "box".
    fn rail_over_search(width: f32) -> Runtime<State> {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, (width, 800.0));
        open(&mut rt, "side-search");
        search(&mut rt, "box");
        crate::ui_tests::tap(&mut rt, "result-30");
        until(&mut rt, thread_ready);
        rt
    }

    #[test]
    fn command_k_shows_search_when_the_rail_would_cover_it() {
        let mut rt = rail_over_search(1000.0);
        assert!(
            !read(&mut rt, |st| drawn(st).is_some()),
            "the rail covers search"
        );
        cmd(&mut rt, Key::Text("k".into()));
        assert!(
            read(&mut rt, |st| matches!(st.top(), Screen::Search(_))),
            "Command-K brings search to the top"
        );
        assert!(has(&rt, "search-capsule"));
    }

    #[test]
    fn escape_up_down_and_return_work_on_the_panel_beside_a_rail_thread() {
        let mut rt = rail_over_search(1200.0);
        cmd(&mut rt, Key::Text("k".into()));
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::Thread(_))));
        press(&mut rt, Key::Down);
        assert_eq!(row(&mut rt), Some(0));
        press(&mut rt, Key::Down);
        press(&mut rt, Key::Up);
        assert_eq!(row(&mut rt), Some(0), "Down and Up move through the rows");
        press(&mut rt, Key::Down);
        press(&mut rt, Key::Enter);
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Thread(t) if t.id == 50),
        );
        // The thread went to its channel: show the panel beside it again.
        cmd(&mut rt, Key::Text("k".into()));
        assert!(has(&rt, "search"), "the panel is beside the thread");
        press(&mut rt, Key::Escape);
        assert!(!has(&rt, "search"), "Escape closes the panel");
        assert!(has(&rt, "rail"), "the thread stays in the rail");
        press(&mut rt, Key::Escape);
        assert!(!has(&rt, "thread-bar"), "the next Escape closes the thread");
    }

    #[test]
    fn a_match_at_the_start_of_a_long_thread_draws_one_window_and_goes_on_by_button() {
        let fake = Arc::new(Fake::console());
        let (_, body) = crate::fixtures::thread::THREADS
            .iter()
            .find(|(id, _)| *id == 30)
            .unwrap();
        let mut thread: Value = serde_json::from_str(body).unwrap();
        let base = thread["posts"][0].clone();
        let n = 5000u64;
        thread["posts"] = (0..n)
            .map(|i| {
                let mut p = base.clone();
                p["id"] = json!(1000 + i);
                p["at"] = json!(1_796_205_600_000u64 + i * 1000);
                p["text"] = json!(format!("post {i}"));
                p
            })
            .collect();
        thread["matches"] = json!([1000]);
        fake.serve("/api/topics/30?q=post", thread.to_string());
        let mut rt = home(&fake, PHONE);
        open_found(&mut rt, "post");
        rt.frame(1.0 / 60.0);
        let posts = |rt: &Runtime<State>| {
            crate::ui_tests::on_screen(rt)
                .iter()
                .filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("post-")))
                .count()
        };
        assert!(has(&rt, "post-1000"), "the match is drawn");
        assert!(
            posts(&rt) <= thread::WINDOW,
            "one window of posts is built, not the {n} since the match"
        );
        assert!(has(&rt, "newer-posts"));
        crate::ui_tests::tap(&mut rt, "newer-posts");
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "post-1100"), "Newer posts adds the next window");
        assert!(posts(&rt) <= 2 * thread::WINDOW);
        crate::ui_tests::tap(&mut rt, "newest-posts");
        rt.frame(1.0 / 60.0);
        assert!(
            has(&rt, &format!("post-{}", 1000 + n - 1)),
            "Newest goes to the newest post"
        );
        assert!(!has(&rt, "newer-posts"));
    }

    /// The ink of the last word of the text `whole`: the columns after its last gap.
    fn last_word_ink(rt: &mut Runtime<State>, whole: &str) -> u32 {
        let screen = crate::ui_tests::rect(rt, "kit-root");
        let (w, _, rgba) = rt
            .capture_subtree_pixels("kit-root")
            .expect("renders")
            .to_rgba()
            .expect("has pixels");
        let scale = w as f32 / screen[2];
        let e = crate::ui_tests::on_screen(rt)
            .into_iter()
            .find(|e| e.text.as_deref() == Some(whole))
            .expect(whole);
        let [x, y, rw, rh] = e.rect.map(|v| v * scale);
        let light = |px: u32, py: u32| {
            let i = ((py * w + px) * 4) as usize;
            rgba[i] as u32 + rgba[i + 1] as u32 + rgba[i + 2] as u32
        };
        let rows = y as u32..(y + rh) as u32;
        let paper = light(x as u32, y as u32);
        let ink: Vec<u32> = (x as u32..(x + rw) as u32)
            .map(|px| {
                rows.clone()
                    .map(|py| paper.saturating_sub(light(px, py)))
                    .sum()
            })
            .collect();
        let end = ink.iter().rposition(|&c| c > 0).expect("drawn");
        let gap = (0..end - 2)
            .rev()
            .find(|&i| ink[i..i + 3].iter().all(|&c| c == 0));
        ink[gap.expect("a gap before the last word")..=end]
            .iter()
            .sum()
    }

    #[test]
    fn the_matched_words_draw_bold() {
        let title = "Moving the merge queue to the box";
        let ink = |q: &str| {
            let fake = Arc::new(Fake::console());
            let mut rt = home(&fake, PHONE);
            open(&mut rt, "bar-search");
            search(&mut rt, q);
            last_word_ink(&mut rt, title)
        };
        let (matched, plain) = (ink("box"), ink("merge"));
        assert!(
            matched * 10 > plain * 12,
            "\"box\" matched draws heavier: {matched} against {plain}"
        );
    }

    /// t-1255: the field's edit hook gives nothing, and does not panic, with no Search open.
    #[test]
    fn the_field_hook_is_none_with_no_search_open() {
        let mut rt = crate::ui_tests::home_ready(crate::ui_tests::PHONE);
        assert!(edit(&mut rt.state).is_none());
    }

    #[test]
    fn a_direct_result_reads_with_the_display_name() {
        let fake = Arc::new(Fake::console());
        let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        nav["roles"]["coordinator"]["name"] = json!("Lantern");
        nav["roles"]["switchyard"]["name"] = json!("Shunter");
        fake.serve("/api/nav", nav.to_string());
        let mut found: Value = serde_json::from_str(crate::fixtures::search::SEARCH).unwrap();
        let t = &mut found["results"][0];
        t["title"] = json!("coordinator");
        t["place"] = json!({"kind": "direct", "name": "Direct", "slug": null, "hidden": false});
        t["line"]["sender"] = json!("switchyard");
        t["line"]["text"] = json!("merge is running");
        t["matches"] = json!(1);
        fake.serve("/api/search?q=merge", found.to_string());
        let mut rt = home(&fake, PHONE);
        open(&mut rt, "bar-search");
        search(&mut rt, "merge");
        let seen = texts(&rt);
        assert!(seen.iter().any(|t| t.contains("Lantern")), "{seen:?}");
        assert!(seen.iter().any(|t| t == "Direct"), "{seen:?}");
        assert!(seen.iter().any(|t| t.contains("Shunter: ")), "{seen:?}");
        assert!(!seen.iter().any(|t| t == "coordinator"), "{seen:?}");
    }

    /// With no display name, the conversation with a role is titled with the role's id.
    #[test]
    fn a_direct_result_with_no_display_name_reads_with_the_id() {
        let fake = Arc::new(Fake::console());
        let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        nav["roles"]["coordinator"]["name"] = Value::Null;
        fake.serve("/api/nav", nav.to_string());
        let mut found: Value = serde_json::from_str(crate::fixtures::search::SEARCH).unwrap();
        let t = &mut found["results"][0];
        t["title"] = json!("coordinator");
        t["place"] = json!({"kind": "direct", "name": "Direct", "slug": null, "hidden": false});
        t["matches"] = json!(0);
        fake.serve("/api/search?q=merge", found.to_string());
        let mut rt = home(&fake, PHONE);
        open(&mut rt, "bar-search");
        search(&mut rt, "merge");
        let seen = texts(&rt);
        assert!(seen.iter().any(|t| t == "coordinator"), "{seen:?}");
        assert!(seen.iter().any(|t| t == "Direct"), "{seen:?}");
    }

    /// A result's line is a post's own text: its mentions read by name, and a post that says
    /// only the title keeps its words.
    #[test]
    fn a_results_line_is_the_posts_text_with_its_mentions_by_name() {
        for (said, shown) in [
            (
                "ask @switchyard, not `@switchyard`",
                "Shunter: ask @Shunter, not `@switchyard`",
            ),
            ("coordinator", "Shunter: coordinator"),
        ] {
            let fake = Arc::new(Fake::console());
            let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
            nav["roles"]["coordinator"]["name"] = json!("Lantern");
            nav["roles"]["switchyard"]["name"] = json!("Shunter");
            fake.serve("/api/nav", nav.to_string());
            let mut found: Value = serde_json::from_str(crate::fixtures::search::SEARCH).unwrap();
            let t = &mut found["results"][0];
            t["title"] = json!("coordinator");
            t["place"] = json!({"kind": "direct", "name": "Direct", "slug": null, "hidden": false});
            t["line"]["sender"] = json!("switchyard");
            t["line"]["text"] = json!(said);
            fake.serve("/api/search?q=merge", found.to_string());
            let mut rt = home(&fake, PHONE);
            open(&mut rt, "bar-search");
            search(&mut rt, "merge");
            let seen = texts(&rt);
            assert!(seen.iter().any(|t| t == shown), "{said}: {seen:?}");
        }
    }
}
