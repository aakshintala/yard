//! Search (app.md, ticket 20; console-api.md, Amendment 2026-12-06 (11)): the field drawn as a
//! capsule, the Kind, In and From chips, and the threads and tickets that hold the words. It opens
//! from the bottom bar's Search tab under 900 points (Amendment 2026-12-09 (23)), and from the
//! left column and Command-K from 900, where it sits in the main column, 640 points wide at most.
//!
//! The app asks [`QUIET`] seconds after the last key and draws only the answer to the last ask
//! (D-317-1). A chip's picker is a sheet on the iPhone and a menu on the Mac, listing what the
//! nav already read (point 2). The next page is read when the end of the list is reached, by
//! scrolling or by focus (point 4).

use rune::{El, ScrollSpec, Span, TextEdit, Tx, col, el, row, text};
use rune_kit::search::Fold;
use rune_kit::{Button, ButtonVariant, Dialog, Kit, Menu, MenuItem, TextField};
use serde_json::Value;

use super::{Device, Screen, State, WIDE, home, thread};
use crate::client::ReadError;
use crate::client::nav::Nav;
use crate::client::search::{self, Found, Page, Query};

/// How long after the last key the app asks, in seconds.
pub const QUIET: f64 = 0.2;
/// The shortest words searched, in bytes: one letter finds too much to be of use.
const SHORTEST: usize = 2;
/// The longest a result's line is drawn, in bytes, cut around its first match.
const LINE: usize = 140;
/// The widest the panel is drawn from 900 points.
const PANEL: f32 = 640.0;

/// A chip.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Chip {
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

pub enum Read {
    /// No words yet, or too few to search.
    Idle,
    Loading,
    Ready,
    Failed,
}

pub struct Search {
    origin: String,
    pub edit: TextEdit,
    /// Each chip's value as the query gives it, with its label; `None` is Any.
    pub kind: Option<(String, String)>,
    pub place: Option<(String, String)>,
    pub from: Option<(String, String)>,
    /// The nav Home had when search opened: the pickers' lists.
    nav: Option<Nav>,
    /// The query the field and chips held at the last frame.
    seen: Query,
    /// When the query asks, once no key has come for [`QUIET`] seconds.
    due: Option<f64>,
    /// The query the results are for.
    asked: Query,
    /// Bumped by each ask: an answer to an older one is dropped.
    seq: u64,
    pub read: Read,
    pub results: Vec<Found>,
    next_before: Option<Value>,
    /// A read of the next page is out.
    pub more: bool,
    /// The chip whose picker is open.
    pub picker: Option<Chip>,
}

impl Search {
    pub fn new(origin: String, nav: Option<Nav>) -> Search {
        let mut edit = TextEdit::default();
        edit.focused = true;
        Search {
            origin,
            edit,
            kind: None,
            place: None,
            from: None,
            nav,
            seen: Query::default(),
            due: None,
            asked: Query::default(),
            seq: 0,
            read: Read::Idle,
            results: Vec::new(),
            next_before: None,
            more: false,
            picker: None,
        }
    }

    pub fn query(&self) -> Query {
        let value = |c: &Option<(String, String)>| c.as_ref().map(|(v, _)| v.clone());
        Query {
            words: self.edit.text.trim().to_owned(),
            kind: value(&self.kind),
            place: value(&self.place),
            from: value(&self.from),
        }
    }

    fn chip(&mut self, chip: Chip) -> &mut Option<(String, String)> {
        match chip {
            Chip::Kind => &mut self.kind,
            Chip::In => &mut self.place,
            Chip::From => &mut self.from,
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

    /// A chip's choices after Any, as (value, label): what the nav already read.
    fn options(&self, chip: Chip) -> Vec<(String, String)> {
        let mut out = Vec::new();
        match chip {
            Chip::Kind => {
                out.push(("topic".into(), "Conversations".into()));
                out.push(("ticket".into(), "Tickets".into()));
            }
            Chip::In => {
                out.push(("general".into(), "General".into()));
                if let Some(nav) = &self.nav {
                    // Every channel, hidden ones too, then every role's page.
                    out.extend(nav.works.iter().map(|w| (w.slug.clone(), w.name.clone())));
                    out.extend(nav.direct.iter().map(|d| {
                        (
                            format!("role:{}", d.role),
                            format!("{}'s page", home::name(&d.role)),
                        )
                    }));
                }
            }
            Chip::From => {
                if let Some(nav) = &self.nav {
                    out.extend(
                        nav.direct
                            .iter()
                            .map(|d| (d.role.clone(), home::name(&d.role))),
                    );
                }
                out.push(("owner".into(), "You".into()));
            }
        }
        out
    }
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

/// Opens search: the bottom bar's tab, the left column's row and Command-K. Already open, it
/// stays as it is.
pub fn open(st: &mut State) {
    let Some(origin) = st.kept() else {
        return;
    };
    if matches!(st.top(), Screen::Search(_)) {
        return;
    }
    let nav = home::nav(st).cloned();
    super::open_place(st, Screen::Search(Search::new(origin, nav)));
}

/// Runs each frame: starts the quiet time when the words or a chip change, and asks when it
/// is over. Returns whether anything changed.
pub(super) fn tick(st: &mut State, now: f64, tx: &mut Tx) -> bool {
    let Some(s) = find(st) else {
        return false;
    };
    let query = s.query();
    let mut changed = false;
    if query != s.seen {
        s.seen = query;
        s.due = Some(now + QUIET);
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

/// Asks for the first page of what the field and chips hold, unless it is what was asked last.
fn ask(st: &mut State) {
    let Some(s) = find(st) else {
        return;
    };
    let query = s.seen.clone();
    if query == s.asked && !matches!(s.read, Read::Failed) {
        return;
    }
    s.asked = query.clone();
    s.seq += 1;
    s.more = false;
    s.next_before = None;
    if query.words.len() < SHORTEST {
        s.read = Read::Idle;
        s.results.clear();
        return;
    }
    s.read = Read::Loading;
    let (seq, origin) = (s.seq, s.origin.clone());
    let work = move |fetch: &dyn crate::client::Fetch| search::get(fetch, &origin, &query, None);
    let started = super::run(st, work, move |st, answer, _| {
        landed(st, seq, false, answer)
    });
    if !started {
        landed(st, seq, false, Err(ReadError::NoAnswer));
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
    if s.more || !matches!(s.read, Read::Ready) {
        return;
    }
    s.more = true;
    let (seq, origin, query) = (s.seq, s.origin.clone(), s.asked.clone());
    let work =
        move |fetch: &dyn crate::client::Fetch| search::get(fetch, &origin, &query, Some(&before));
    let started = super::run(st, work, move |st, answer, _| landed(st, seq, true, answer));
    if !started && let Some(s) = find(st) {
        s.more = false;
    }
}

/// An answer: dropped unless it answers the last ask. A next page is added to the list.
fn landed(st: &mut State, seq: u64, next: bool, answer: Result<Page, ReadError>) {
    #[cfg(test)]
    {
        st.landed += 1;
    }
    let Some(s) = find(st).filter(|s| s.seq == seq) else {
        return;
    };
    match (answer, next) {
        (Ok(page), false) => {
            s.results = page.results;
            s.next_before = page.next_before;
            s.read = Read::Ready;
        }
        (Ok(page), true) => {
            s.results.extend(page.results);
            s.next_before = page.next_before;
            s.more = false;
        }
        // A next page that failed is asked for again on reaching the end.
        (Err(_), true) => s.more = false,
        (Err(_), false) => s.read = Read::Failed,
    }
}

fn retry(st: &mut State) {
    if let Some(s) = find(st) {
        s.read = Read::Failed;
    }
    ask(st);
}

/// Sets `chip` to `value`; Any, `None`, clears it. The picker closes.
fn choose(st: &mut State, chip: Chip, value: Option<(String, String)>) {
    if let Some(s) = find(st) {
        *s.chip(chip) = value;
        s.picker = None;
    }
}

fn close_picker(st: &mut State) {
    if let Some(s) = find(st) {
        s.picker = None;
    }
}

/// Escape closes the panel when no picker is open over it. Returns whether it did.
pub(super) fn escape(st: &mut State) -> bool {
    match st.top() {
        Screen::Search(s) if s.picker.is_none() => {
            super::back(st);
            true
        }
        _ => false,
    }
}

/// The byte ranges of `words` in `line`, in order, without overlaps.
fn matched(line: &str, words: &[&str]) -> Vec<std::ops::Range<usize>> {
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
            weight: Some(650.0),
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
fn result(f: &Found, words: &[&str], typed: &str, k: &Kit) -> El {
    let (key, label, top, under, line): (String, String, El, String, Option<String>) = match f {
        Found::Topic(t) => {
            let mut place = t.place.name.clone();
            if t.state == "closed" {
                place += " · Done";
            }
            if t.place.hidden {
                place += " · Hidden";
            }
            if t.matches > 1 {
                place += &format!(" · {} matches", t.matches);
            }
            let line = format!("{}: {}", home::name(&t.line.sender), t.line.text);
            (
                format!("result-{}", t.id),
                t.title.clone(),
                bold(t.title.clone(), words, k),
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
                format!("result-{}", t.id),
                title.clone(),
                bold(title, words, k),
                format!("Ticket · {}", t.state),
                line,
            )
        }
    };
    let at = match f {
        Found::Topic(t) => t.last_at,
        Found::Ticket(t) => t.last_at,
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
        .on_press(open)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(top.grow(1.0).min_w(0.0).truncate())
                .child(small(super::when(at), k)),
        )
        .child(small(under, k));
    if let Some(line) = line {
        out = out.child(bold(line, words, k).color(k.c.text_muted).wrap());
    }
    out
}

/// Opens a result: a thread at its first match, in the rail from 900 points; a ticket as the
/// stub its page stands in for until ticket 9 merges.
fn open_result(st: &mut State, f: &Found, typed: &str) {
    let Some(origin) = find(st).map(|s| s.origin.clone()) else {
        return;
    };
    match f {
        Found::Topic(t) => thread::open_found(st, origin, t.id, t.title.clone(), typed),
        Found::Ticket(t) => super::push(
            st,
            Screen::Stub(super::stub::Stub::new(format!("Ticket {}", t.id))),
        ),
    }
}

/// The field, drawn as a capsule.
fn field(s: &Search, k: &Kit) -> El {
    let input = TextField::new("Search", &s.edit)
        .placeholder("Search")
        .hide_label()
        .ghost()
        .on_edit(|st: &mut State| {
            if find(st).is_none() {
                return &mut st.spare;
            }
            &mut find(st).expect("search is open").edit
        })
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

/// The three chips; each opens its picker.
fn chips(s: &Search, k: &Kit) -> El {
    let mut out = row().w_full().px(16.0).pb(8.0).gap(8.0);
    for chip in [Chip::Kind, Chip::In, Chip::From] {
        let shown = match s.label(chip) {
            Some(l) => format!("{}: {l}", chip.title()),
            None => chip.title().to_owned(),
        };
        let button = Button::new(shown)
            .variant(if s.label(chip).is_some() {
                ButtonVariant::Neutral
            } else {
                ButtonVariant::Outline
            })
            .on_press(move |st: &mut State| {
                if let Some(s) = find(st) {
                    s.picker = Some(chip);
                }
            })
            .build(k)
            .key(format!("chip-{}", chip.name()));
        out = out.child(
            Menu::new(format!("chip-{}", chip.name()))
                .trigger(button)
                .open(s.picker == Some(chip))
                .build_trigger(k),
        );
    }
    out
}

/// The chips set, as the empty list names them.
fn chips_line(s: &Search) -> Option<String> {
    let set: Vec<String> = [Chip::Kind, Chip::In, Chip::From]
        .into_iter()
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

/// The results, which read the next page on reaching their end.
fn list(s: &Search, k: &Kit) -> El {
    let typed = s.asked.words.clone();
    let words = thread::words(&typed);
    let mut rows = col().w_full().pb(16.0);
    match s.read {
        Read::Idle => {}
        Read::Loading => rows = rows.child(note("Loading", "search-loading", k)),
        Read::Failed => {
            rows = rows.child(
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
            )
        }
        Read::Ready if s.results.is_empty() => {
            rows = rows.child(note("No threads or tickets match", "search-empty", k));
            if let Some(line) = chips_line(s) {
                rows = rows.child(small(line, k).px(16.0).pt(4.0).key("search-empty-chips"));
            }
        }
        Read::Ready => {
            let last = s.results.len() - 1;
            for (i, f) in s.results.iter().enumerate() {
                let mut r = result(f, &words, &typed, k);
                if i == last {
                    // The last row reached by VoiceOver or the keyboard reads the next page.
                    r = r.on_focus_change(|st: &mut State, focused, _| {
                        if focused {
                            more(st)
                        }
                    });
                }
                rows = rows.child(r);
            }
            if s.more {
                rows = rows.child(note("Loading", "search-more", k));
            }
        }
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

pub fn view(s: &Search, k: &Kit, back: bool, device: &Device) -> El {
    let panel = col()
        .w_full()
        .h_full()
        .child(super::settings::head("Search", back && device.phone, k))
        .child(field(s, k))
        .child(chips(s, k))
        .child(el().w_full().h(1.0).fill(k.c.border_muted).a11y_hidden())
        .child(list(s, k));
    row()
        .key("search")
        .w_full()
        .h_full()
        .justify_center()
        .child(panel.max_w(PANEL))
}

/// The open chip's picker: a menu under the chip from 900 points, else a sheet.
pub(super) fn picker(st: &State, k: &Kit, width: f32, layer: &mut Vec<El>) {
    let Some(s) = shown(st) else {
        return;
    };
    let Some(chip) = s.picker else {
        return;
    };
    let held = s.label(chip).map(str::to_owned);
    let mut choices = vec![(None, "Any".to_owned())];
    choices.extend(
        s.options(chip)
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
    let mut body = col().w_full().pb(16.0).scroll(ScrollSpec::default());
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
                .children(checked.then(|| text("✓").font(k.ty.ui).color(k.c.text_base))),
        );
    }
    Dialog::new(format!("picker-{name}"), chip.title())
        .open(true)
        .width(width.min(400.0) - 32.0)
        .child(body)
        .on_close(close_picker)
        .build(k, layer);
}

/// What the tests wait on.
#[cfg(test)]
pub(crate) fn settled(st: &State) -> bool {
    shown(st).is_some_and(|s| s.due.is_none() && !matches!(s.read, Read::Loading) && !s.more)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;

    use rune::{Key, KeyEvent, Mods, Runtime};
    use serde_json::{Value, json};

    use super::*;
    use crate::client::{Answer, Fetch, NoAnswer};
    use crate::fixtures::Fake;
    use crate::ui_tests::{
        KEPT, PHONE, WIDE, compare, has, home_settled, kept, press, read, runtime, texts, until,
    };

    fn home(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
        let mut rt = runtime(fake, kept(KEPT), size);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt
    }

    fn open(rt: &mut Runtime<State>, from: &str) {
        rt.click(from);
        rt.frame(1.0 / 60.0);
        assert!(
            read(rt, |st| matches!(st.top(), Screen::Search(_))),
            "{from} opens search"
        );
    }

    fn typed(rt: &mut Runtime<State>, s: &str) {
        for c in s.chars() {
            press(rt, Key::Text(c.to_string()));
        }
    }

    /// Types `s` and waits for its answer.
    fn search(rt: &mut Runtime<State>, s: &str) {
        typed(rt, s);
        rt.frame(QUIET);
        until(rt, settled);
    }

    fn searches(fake: &Fake) -> Vec<String> {
        fake.asked()
            .into_iter()
            .filter_map(|u| u.split_once("/api/search?").map(|(_, q)| q.to_owned()))
            .collect()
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
                })
                .collect()
        })
    }

    fn cmd(rt: &mut Runtime<State>, key: Key) {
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
                drop(
                    self.opened
                        .wait_timeout_while(open, Duration::from_secs(10), |o| !*o),
                );
                return Ok(Answer {
                    status: 200,
                    body: r#"{"results":[],"next_before":null}"#.into(),
                });
            }
            self.fake.get(url)
        }
    }

    #[test]
    fn an_answer_to_an_older_ask_is_dropped() {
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
        rt.click("chip-in");
        rt.frame(1.0 / 60.0);
        let shown = texts(&rt);
        for name in ["Any", "General", "Eval", "Flaky tests", "Surveyor's page"] {
            assert!(
                shown.iter().any(|t| t == name),
                "In lists {name}: {shown:?}"
            );
        }
        // Any, General, then Eval, hidden on Home.
        rt.click("pick-in-2");
        rt.frame(QUIET);
        until(&mut rt, settled);
        assert_eq!(searches(&fake).last().unwrap(), "q=box&in=eval");
        assert!(texts(&rt).iter().any(|t| t == "In: Eval"));
        rt.click("chip-from");
        rt.frame(1.0 / 60.0);
        let shown = texts(&rt);
        for name in ["Any", "Surveyor", "Design", "You"] {
            assert!(
                shown.iter().any(|t| t == name),
                "From lists {name}: {shown:?}"
            );
        }
        let owner = read(&mut rt, |st| {
            super::shown(st).unwrap().options(Chip::From).len()
        });
        rt.click(&format!("pick-from-{owner}"));
        rt.frame(QUIET);
        until(&mut rt, settled);
        assert_eq!(searches(&fake).last().unwrap(), "q=box&in=eval&from=owner");
        rt.click("chip-in");
        rt.frame(1.0 / 60.0);
        rt.click("pick-in-0");
        rt.frame(QUIET);
        until(&mut rt, settled);
        assert_eq!(searches(&fake).last().unwrap(), "q=box&from=owner");
    }

    #[test]
    fn on_the_mac_a_chip_opens_a_menu() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, WIDE);
        open(&mut rt, "side-search");
        rt.click("chip-kind");
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "chip-kind-menu"));
        rt.click("pick-kind-2");
        rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "chip-kind-menu"));
        rt.click("search-field");
        typed(&mut rt, "box");
        rt.frame(QUIET);
        until(&mut rt, settled);
        assert_eq!(searches(&fake), ["q=box&kind=ticket"]);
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
        rt.click("chip-kind");
        rt.frame(1.0 / 60.0);
        rt.click("pick-kind-2");
        rt.frame(1.0 / 60.0);
        rt.click("search-field");
        search(&mut rt, "box");
        let shown = texts(&rt);
        assert!(shown.iter().any(|t| t == "No threads or tickets match"));
        assert!(shown.iter().any(|t| t == "Kind: Tickets"), "{shown:?}");
    }

    fn find_count(rt: &mut Runtime<State>) -> String {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("find-count"))
            .and_then(|e| e.text)
            .unwrap_or_default()
    }

    #[test]
    fn a_thread_opens_at_its_first_match_marks_the_words_and_steps_through_them() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, PHONE);
        open(&mut rt, "bar-search");
        search(&mut rt, "the box");
        rt.click("result-30");
        rt.frame(1.0 / 60.0);
        until(&mut rt, |_| true);
        let start = std::time::Instant::now();
        while find_count(&mut rt) != "1 of 4" {
            rt.frame(1.0 / 60.0);
            std::thread::sleep(Duration::from_millis(5));
            assert!(start.elapsed().as_secs() < 10, "{}", find_count(&mut rt));
        }
        assert!(
            fake.asked()
                .iter()
                .any(|u| u.ends_with("/api/topics/30?q=the%20box"))
        );
        assert!(has(&rt, "post-30") && has(&rt, "mark-30-0"));
        assert!(has(&rt, "find-previous") && has(&rt, "find-next") && has(&rt, "find-close"));
        rt.click("find-next");
        rt.frame(1.0 / 60.0);
        assert_eq!(find_count(&mut rt), "2 of 4");
        rt.click("find-previous");
        rt.frame(1.0 / 60.0);
        rt.click("find-previous");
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
        rt.click("find-close");
        rt.frame(1.0 / 60.0);
        assert!(
            !has(&rt, "find-bar") && !has(&rt, "mark-30-0"),
            "Close removes bar and marks"
        );
    }

    #[test]
    fn on_the_mac_a_thread_opens_in_the_rail_beside_search() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, WIDE);
        open(&mut rt, "side-search");
        search(&mut rt, "box");
        rt.click("result-30");
        rt.frame(1.0 / 60.0);
        let start = std::time::Instant::now();
        while !has(&rt, "find-bar") || find_count(&mut rt) != "1 of 4" {
            rt.frame(1.0 / 60.0);
            std::thread::sleep(Duration::from_millis(5));
            assert!(start.elapsed().as_secs() < 10);
        }
        assert!(
            has(&rt, "rail") && has(&rt, "search"),
            "search stays in the main column"
        );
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

    #[test]
    fn the_next_page_is_read_on_reaching_the_end() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/search?q=box", page(100, 20, Some("c1")));
        fake.serve("/api/search?q=box&before=c1", page(200, 3, None));
        let mut rt = home(&fake, PHONE);
        open(&mut rt, "bar-search");
        search(&mut rt, "box");
        assert_eq!(ids(&mut rt).len(), 20);
        assert_eq!(searches(&fake), ["q=box"], "the end is not reached yet");
        let start = std::time::Instant::now();
        while ids(&mut rt).len() < 23 {
            rt.wheel(195.0, 600.0, -600.0);
            for _ in 0..4 {
                rt.frame(1.0 / 60.0);
            }
            std::thread::sleep(Duration::from_millis(5));
            assert!(start.elapsed().as_secs() < 20, "the end was never reached");
        }
        assert_eq!(searches(&fake), ["q=box", "q=box&before=c1"]);
        // The last page has no next: nothing more is asked or drawn.
        for _ in 0..10 {
            rt.wheel(195.0, 600.0, -600.0);
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(searches(&fake).len(), 2);
        assert!(!has(&rt, "search-more"));
    }
}
