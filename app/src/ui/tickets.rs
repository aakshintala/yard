//! Tickets (console-api.md, Tickets, "The Tickets place"; ticket 29, D-713-1): the open tickets
//! from `GET /api/tickets`, and the done ones from `?state=closed` a page of 50 at a time, the
//! first when Done opens and each next as the list's end comes into view (t-1189, D-1189-1). Above the list, the tabs Open, Running, Parked and Done
//! with counts, the text filter, the State, Labels, Milestone and Kind menus and the sort
//! menu, and under them the repository switch (`tickets_repo.rs`), which everything here follows.
//! The menus fold by the width the list is drawn in: under 1080 points the filter shortens, under 920
//! the three menus fold into one Filters menu, and under 760 the tabs fold into one menu and the
//! filter into a search button. A menu is a menu under its pill from 900 points, else a sheet.
//!
//! It opens from the phone bar's Tickets tab and the Mac's left column, and from the ticket
//! page's milestone and labels with only that filter set (`arrive`). A row opens the ticket's
//! page under 900 points; from 900 it opens a second card beside the list (`ticket::open_card`)
//! with Open as a page and Close. The folds go by the width the list is drawn in (app.md,
//! Tickets in the app).

use std::collections::HashSet;

use rune::{Cx, El, ScrollSpec, TextEdit, Tx, col, el, row, text};
use rune_kit::{Button, Dialog, IconButtonVariant, Kit, Menu, MenuItem, TextField};

use super::ticket::{self, Kind};
use super::{Device, Fit as _, Screen, State, WIDE};
use crate::client::tickets::{self as client, Ticket};

#[path = "tickets_repo.rs"]
pub(super) mod repo;

/// The widest the list is drawn, as the mock's column.
const COLUMN: f32 = 1000.0;

pub(crate) struct Tickets {
    origin: String,
    /// Which list this is, so a read lands on the list that asked for it.
    uid: u64,
    pub(crate) read: Read,
    /// The open list as last read, which the closed pages join in `read`.
    open: Vec<Ticket>,
    /// The closed pages read so far, newest close first.
    closed: Vec<Ticket>,
    /// The first closed page has landed.
    closed_read: bool,
    /// The cursor for the next closed page; `None` before the first and after the last.
    next_before: Option<String>,
    /// A closed page's read is under way.
    paging: bool,
    tab: Tab,
    edit: TextEdit,
    state: Option<Kind>,
    label: Option<String>,
    /// `Some(None)` is "No milestone".
    milestone: Option<Option<String>>,
    kind: Option<String>,
    /// The repository switch's choice.
    choice: repo::Choice,
    sort: Sort,
    picker: Option<Pick>,
    /// The milestone groups folded or opened against how they start.
    flipped: Vec<String>,
    /// The search button under 760 points has opened the filter.
    finding: bool,
    /// Opened from a ticket's milestone or label: Back returns to the ticket at every width.
    arrived: bool,
}

pub(crate) enum Read {
    Loading,
    Failed,
    Ready(Vec<Ticket>),
}

/// The four tabs. Open holds every ticket not done; the other three, the tickets in that state.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Tab {
    Open,
    Running,
    Parked,
    Done,
}

impl Tab {
    const ALL: [Tab; 4] = [Tab::Open, Tab::Running, Tab::Parked, Tab::Done];

    fn name(self) -> &'static str {
        match self {
            Tab::Open => "Open",
            Tab::Running => "Running",
            Tab::Parked => "Parked",
            Tab::Done => "Done",
        }
    }

    fn holds(self, k: Kind) -> bool {
        match self {
            Tab::Open => k != Kind::Done,
            Tab::Running => k == Kind::Running,
            Tab::Parked => k == Kind::Parked,
            Tab::Done => k == Kind::Done,
        }
    }

    /// The tab a filtered arrival opens on: the one that holds the ticket just left, Open for
    /// one ready, blocked or held ("A filtered arrival").
    pub(super) fn of(k: Kind) -> Tab {
        match k {
            Kind::Running => Tab::Running,
            Kind::Parked => Tab::Parked,
            Kind::Done => Tab::Done,
            Kind::Ready | Kind::Blocked | Kind::Held => Tab::Open,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Sort {
    Newest,
    Oldest,
    Updated,
    Milestones,
    ByMilestone,
}

impl Sort {
    const ALL: [Sort; 5] = [
        Sort::Newest,
        Sort::Oldest,
        Sort::Updated,
        Sort::Milestones,
        Sort::ByMilestone,
    ];

    fn name(self) -> &'static str {
        match self {
            Sort::Newest => "Newest first",
            Sort::Oldest => "Oldest first",
            Sort::Updated => "Recently updated",
            Sort::Milestones => "Milestone order",
            Sort::ByMilestone => "By milestone",
        }
    }
}

/// A menu above the list.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Pick {
    Tab,
    State,
    Labels,
    Milestone,
    Kind,
    Filters,
    Sort,
}

impl Pick {
    fn name(self) -> &'static str {
        match self {
            Pick::Tab => "tab",
            Pick::State => "state",
            Pick::Labels => "labels",
            Pick::Milestone => "milestone",
            Pick::Kind => "kind",
            Pick::Filters => "filters",
            Pick::Sort => "sort",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Pick::Tab => "Show",
            Pick::State => "State",
            Pick::Labels => "Labels",
            Pick::Milestone => "Milestone",
            Pick::Kind => "Kind",
            Pick::Filters => "Filters",
            Pick::Sort => "Sort",
        }
    }
}

/// What a menu's choice sets.
#[derive(Clone)]
enum Act {
    Tab(Tab),
    State(Option<Kind>),
    Label(Option<String>),
    Milestone(Option<Option<String>>),
    Kind(Option<String>),
    Sort(Sort),
}

/// A filter a ticket's milestone or label opens the list with.
pub(crate) enum Filter {
    Milestone(String),
    Label(String),
}

impl Tickets {
    fn new(origin: String, uid: u64) -> Tickets {
        Tickets {
            origin,
            uid,
            read: Read::Loading,
            open: Vec::new(),
            closed: Vec::new(),
            closed_read: false,
            next_before: None,
            paging: false,
            tab: Tab::Open,
            edit: TextEdit::default(),
            state: None,
            label: None,
            milestone: None,
            kind: None,
            choice: repo::Choice::default(),
            sort: Sort::Newest,
            picker: None,
            flipped: Vec::new(),
            finding: false,
            arrived: false,
        }
    }

    fn list(&self) -> &[Ticket] {
        match &self.read {
            Read::Ready(list) => list,
            _ => &[],
        }
    }

    /// Whether `x` passes the text filter and the menus but State: what the tabs and the State
    /// menu count.
    fn passes(&self, x: &Ticket) -> bool {
        let words = self.edit.text.trim().to_lowercase();
        (words.is_empty()
            || x.title.to_lowercase().contains(&words)
            || x.id.to_lowercase().contains(&words))
            && self.label.as_ref().is_none_or(|l| x.labels.contains(l))
            && self.milestone.as_ref().is_none_or(|m| x.milestone == *m)
            && self.kind.as_ref().is_none_or(|kd| kind(x) == kd)
            && self.choice.shows(&x.repo_full)
    }

    /// The rows the tab and every filter leave.
    fn shown(&self) -> Vec<&Ticket> {
        self.list()
            .iter()
            .filter(|x| {
                let state = state(x);
                self.passes(x) && self.tab.holds(state) && self.state.is_none_or(|s| s == state)
            })
            .collect()
    }

    /// The open list with the closed pages read so far after it, a ticket in both once.
    fn join(&mut self) {
        let mut all = self.open.clone();
        let ids: HashSet<_> = self.open.iter().map(|o| &o.id).collect();
        all.extend(
            self.closed
                .iter()
                .filter(|x| !ids.contains(&x.id))
                .cloned(),
        );
        self.read = Read::Ready(all);
    }

    /// Done is drawn and more closed tickets may come: the first page is not read, or the last
    /// read gave a cursor.
    fn more_to_read(&self) -> bool {
        self.tab == Tab::Done && (!self.closed_read || self.next_before.is_some())
    }

    /// The rows of the repository the switch shows, whatever else is chosen.
    fn of_repo(&self) -> Vec<&Ticket> {
        self.list()
            .iter()
            .filter(|x| self.choice.shows(&x.repo_full))
            .collect()
    }

    fn count(&self, tab: Tab) -> usize {
        self.list()
            .iter()
            .filter(|x| self.passes(x) && tab.holds(state(x)))
            .count()
    }
}

fn state(x: &Ticket) -> Kind {
    Kind::of_word(Some(x.state()))
}

fn kind(x: &Ticket) -> &str {
    x.kind.as_deref().unwrap_or("task")
}

/// The list on the stack with `uid`.
fn find(st: &mut State, uid: u64) -> Option<&mut Tickets> {
    st.screens.iter_mut().find_map(|(_, s)| match s {
        Screen::Tickets(t) if t.uid == uid => Some(t),
        _ => None,
    })
}

/// The list that is drawn, read-only: the one on top, or the one beside a ticket's card or a
/// thread.
fn drawn(st: &State) -> Option<&Tickets> {
    match super::layout::main_screen(st) {
        Screen::Tickets(t) => Some(t),
        _ => None,
    }
}

fn make(st: &mut State) -> Option<Tickets> {
    let origin = st.kept()?;
    st.opened += 1;
    let mut t = Tickets::new(origin, st.opened);
    let kept = crate::prefs::get::<String>(&st.prefs, repo::KEPT_REPO);
    t.choice = repo::Choice::open(kept, st.last.repos(&t.origin));
    // The last list read draws at once while this read is under way.
    if let Some(list) = st.last.tickets(&t.origin) {
        t.open = list;
        t.join();
    }
    Some(t)
}

/// Opens the list as a place: the phone bar's Tickets tab and the Mac's left column.
pub(crate) fn open(st: &mut State) {
    let Some(t) = make(st) else { return };
    let uid = t.uid;
    super::open_place(st, Screen::Tickets(t));
    load(st, uid);
}

/// Opens the list over the ticket page with only `filter` set, on `tab`: Back returns to the
/// ticket ("A filtered arrival").
pub(super) fn arrive(st: &mut State, filter: Filter, tab: Tab) {
    let Some(mut t) = make(st) else { return };
    match filter {
        Filter::Milestone(m) => t.milestone = Some(Some(m)),
        Filter::Label(l) => t.label = Some(l),
    }
    t.tab = tab;
    t.arrived = true;
    // A filtered arrival is on All, and leaves the kept choice as it is.
    t.choice = repo::Choice::open(None, st.last.repos(&t.origin));
    let uid = t.uid;
    super::push(st, Screen::Tickets(t));
    load(st, uid);
    if tab == Tab::Done {
        more(st, uid);
    }
}

fn load(st: &mut State, uid: u64) {
    let Some(t) = find(st, uid) else { return };
    let origin = t.origin.clone();
    let from = origin.clone();
    let work = move |f: &dyn crate::client::Fetch| client::get(f, &from);
    let started = super::run(st, work, move |st, answer, _| {
        let list = answer.ok();
        if let Some(list) = &list {
            st.last.see_repos(&origin, list);
        }
        landed(st, uid, list)
    });
    if !started {
        landed(st, uid, None);
    }
}

fn landed(st: &mut State, uid: u64, list: Option<Vec<Ticket>>) {
    if let (Some(list), Some(t)) = (&list, find(st, uid)) {
        let origin = t.origin.clone();
        st.last.keep_tickets(&origin, list);
    }
    let Some(t) = find(st, uid) else { return };
    match list {
        Some(list) => {
            t.open = list;
            t.join();
        }
        // A failed read again keeps the list it has.
        None if matches!(t.read, Read::Ready(_)) => {}
        None => t.read = Read::Failed,
    }
    repo::sync(st, uid);
}

/// Reads the next page of closed tickets, the first when none is read, unless one is under way
/// or the last has landed.
fn more(st: &mut State, uid: u64) {
    let Some(t) = find(st, uid) else { return };
    if t.paging || (t.closed_read && t.next_before.is_none()) {
        return;
    }
    t.paging = true;
    let origin = t.origin.clone();
    let asked = t.choice.generation;
    let before = t.next_before.clone();
    let repo = t.choice.read_for.clone();
    let from = origin.clone();
    let work = move |f: &dyn crate::client::Fetch| {
        client::closed(f, &from, repo.as_deref(), before.as_deref())
    };
    let started = super::run(st, work, move |st, answer, _| {
        let page = answer.ok();
        if let Some((list, _)) = &page {
            st.last.see_repos(&origin, list);
        }
        paged(st, uid, asked, page)
    });
    if !started {
        paged(st, uid, asked, None);
    }
}

/// A closed page lands, asked for when the choice had changed `asked` times.
fn paged(st: &mut State, uid: u64, asked: u64, page: Option<(Vec<Ticket>, Option<String>)>) {
    let Some(t) = find(st, uid) else { return };
    // A page of an earlier choice is not drawn.
    if t.choice.generation != asked {
        return repo::sync(st, uid);
    }
    t.paging = false;
    // A failed page leaves the cursor, so the list's end coming into view again retries it.
    let Some((list, next)) = page else { return };
    t.closed_read = true;
    t.next_before = next;
    for ticket in list {
        if !t.closed.iter().any(|old| old.id == ticket.id) {
            t.closed.push(ticket);
        }
    }
    if matches!(t.read, Read::Ready(_)) {
        t.join();
    }
    repo::sync(st, uid);
}

/// Reads the list drawn again on Home's schedule: the open list, and the first closed page
/// when closed pages were read, so a ticket closed since shows up in Done (t-1189).
pub(super) fn tick(st: &mut State) -> bool {
    let Some(uid) = drawn(st).map(|t| t.uid) else {
        return false;
    };
    load(st, uid);
    refresh(st, uid);
    true
}

/// Reads the first closed page again and folds it into the pages kept: its tickets lead, the
/// older pages follow without them, and the cursor stays where the kept pages end.
fn refresh(st: &mut State, uid: u64) {
    let Some(t) = find(st, uid) else { return };
    if !t.closed_read || t.paging {
        return;
    }
    let origin = t.origin.clone();
    let asked = t.choice.generation;
    let repo = t.choice.read_for.clone();
    let from = origin.clone();
    let work =
        move |f: &dyn crate::client::Fetch| client::closed(f, &from, repo.as_deref(), None);
    super::run(st, work, move |st, answer, _| {
        let page = answer.ok();
        if let Some((list, _)) = &page {
            st.last.see_repos(&origin, list);
        }
        refreshed(st, uid, asked, page)
    });
}

fn refreshed(st: &mut State, uid: u64, asked: u64, page: Option<(Vec<Ticket>, Option<String>)>) {
    let Some(t) = find(st, uid) else { return };
    if t.choice.generation != asked {
        return repo::sync(st, uid);
    }
    // A failed read keeps the pages it has.
    let Some((mut list, next)) = page else { return };
    let old_cursor = t.next_before.clone();
    let overlaps = t.closed.iter().any(|old| list.iter().any(|new| new.id == old.id));
    let kept: Vec<Ticket> = std::mem::take(&mut t.closed)
        .into_iter()
        .filter(|x| !list.iter().any(|n| n.id == x.id))
        .filter(|x| !t.open.iter().any(|n| n.id == x.id))
        .collect();
    t.next_before = if next.is_none() {
        None
    } else if !overlaps {
        next
    } else if kept.is_empty() {
        old_cursor.map(|_| next.expect("next is present"))
    } else {
        old_cursor.map(|cursor| {
            if kept.iter().any(|x| x.id == cursor) {
                cursor
            } else {
                kept.last().expect("kept is not empty").id.clone()
            }
        })
    };
    list.extend(kept);
    t.closed = list;
    if matches!(t.read, Read::Ready(_)) {
        t.join();
    }
    repo::sync(st, uid);
}

fn apply(st: &mut State, uid: u64, act: Act) {
    let Some(t) = find(st, uid) else { return };
    let done = matches!(act, Act::Tab(Tab::Done));
    match act {
        Act::Tab(tab) => t.tab = tab,
        Act::State(s) => t.state = s,
        Act::Label(l) => t.label = l,
        Act::Milestone(m) => t.milestone = m,
        Act::Kind(kd) => t.kind = kd,
        Act::Sort(s) => t.sort = s,
    }
    t.picker = None;
    let closed_read = t.closed_read;
    if done {
        if closed_read {
            refresh(st, uid);
        } else {
            more(st, uid);
        }
    }
}

fn set_picker(uid: u64, pick: Option<Pick>) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| {
        if let Some(t) = find(st, uid) {
            t.picker = pick;
        }
    }
}

/// The width the list is drawn in: the column it is given (`ui::wide` passes what the left
/// column and the second card leave), at most the list's own column.
fn card(device: &Device) -> f32 {
    device.pane[0].min(COLUMN)
}

/// The open ticket count before the done ones, by priority: urgent, then normal, then low.
fn priority(x: &Ticket) -> u8 {
    match x.priority_effective.as_deref() {
        Some("urgent") => 0,
        Some("low") => 2,
        _ => 1,
    }
}

/// Inside a milestone group: parked, running, ready, blocked, held, done.
fn standing(x: &Ticket) -> u8 {
    match state(x) {
        Kind::Parked => 0,
        Kind::Running => 1,
        Kind::Ready => 2,
        Kind::Blocked => 3,
        Kind::Held => 4,
        Kind::Done => 5,
    }
}

fn sorted(mut rows: Vec<&Ticket>, sort: Sort) -> Vec<&Ticket> {
    match sort {
        Sort::Newest => rows.sort_by_key(|x| std::cmp::Reverse(x.number())),
        Sort::Oldest => rows.sort_by_key(|x| x.number()),
        Sort::Updated => rows.sort_by_key(|x| {
            (
                std::cmp::Reverse(x.updated_at.unwrap_or(i64::MIN)),
                std::cmp::Reverse(x.number()),
            )
        }),
        Sort::Milestones => rows.sort_by_key(|x| {
            (
                x.milestone_rank.is_none(),
                x.milestone_rank,
                priority(x),
                x.number(),
            )
        }),
        Sort::ByMilestone => {
            rows.sort_by_key(|x| (standing(x), priority(x), x.number()));
        }
    }
    rows
}

/// The milestones in milestone order, by rank then name, each with its rank.
fn milestones<T: std::borrow::Borrow<Ticket>>(list: &[T]) -> Vec<String> {
    let mut named: Vec<(Option<i64>, String)> = list
        .iter()
        .map(std::borrow::Borrow::borrow)
        .filter_map(|x| x.milestone.clone().map(|m| (x.milestone_rank, m)))
        .collect();
    named.sort_by(|a, b| (a.0.is_none(), a.0, &a.1).cmp(&(b.0.is_none(), b.0, &b.1)));
    let mut out: Vec<String> = Vec::new();
    for (_, m) in named {
        if !out.contains(&m) {
            out.push(m);
        }
    }
    out
}

fn sorted_set<'a>(items: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = items.map(str::to_owned).collect();
    out.sort();
    out.dedup();
    out
}

/// A menu's row: a choice, or a group's name in the Filters menu.
enum Entry {
    Group(&'static str),
    Choice {
        label: String,
        mark: Option<Kind>,
        count: Option<String>,
        on: bool,
        act: Act,
    },
}

fn choice(label: impl Into<String>, count: Option<String>, on: bool, act: Act) -> Entry {
    Entry::Choice {
        label: label.into(),
        mark: None,
        count,
        on,
        act,
    }
}

fn entries(t: &Tickets, pick: Pick) -> Vec<Entry> {
    let list = t.of_repo();
    let mut out = Vec::new();
    match pick {
        Pick::Tab => {
            for tab in Tab::ALL {
                let n = Some(t.count(tab).to_string());
                out.push(choice(tab.name(), n, t.tab == tab, Act::Tab(tab)));
            }
        }
        Pick::State => {
            out.push(choice(
                "All states",
                None,
                t.state.is_none(),
                Act::State(None),
            ));
            let here: Vec<&Ticket> = list
                .iter()
                .copied()
                .filter(|x| t.passes(x) && t.tab.holds(state(x)))
                .collect();
            for k in [
                Kind::Running,
                Kind::Parked,
                Kind::Ready,
                Kind::Blocked,
                Kind::Held,
                Kind::Done,
            ] {
                let n = here.iter().filter(|x| state(x) == k).count();
                out.push(Entry::Choice {
                    label: k.word().to_owned(),
                    mark: Some(k),
                    count: Some(n.to_string()),
                    on: t.state == Some(k),
                    act: Act::State(Some(k)),
                });
            }
        }
        Pick::Labels => {
            out.push(choice(
                "All labels",
                None,
                t.label.is_none(),
                Act::Label(None),
            ));
            for l in sorted_set(
                list.iter()
                    .flat_map(|x| x.labels.iter().map(String::as_str)),
            ) {
                let with = list.iter().filter(|x| x.labels.contains(&l));
                let done = with.clone().filter(|x| state(x) == Kind::Done).count();
                let open = with.count() - done;
                let n = Some(format!("{open} open · {done} done"));
                let on = t.label.as_ref() == Some(&l);
                out.push(choice(l.clone(), n, on, Act::Label(Some(l))));
            }
        }
        Pick::Milestone => {
            out.push(choice(
                "All milestones",
                None,
                t.milestone.is_none(),
                Act::Milestone(None),
            ));
            // A finished milestone, one with no ticket that is not done, is offered only
            // while the list shows done tickets.
            let done = t.tab == Tab::Done || t.state == Some(Kind::Done);
            let offered: Vec<&Ticket> = list
                .iter()
                .copied()
                .filter(|x| done || state(x) != Kind::Done)
                .collect();
            for m in milestones(&offered) {
                let on = t.milestone == Some(Some(m.clone()));
                out.push(choice(m.clone(), None, on, Act::Milestone(Some(Some(m)))));
            }
            let none = t.milestone == Some(None);
            out.push(choice(
                "No milestone",
                None,
                none,
                Act::Milestone(Some(None)),
            ));
        }
        Pick::Kind => {
            out.push(choice("All kinds", None, t.kind.is_none(), Act::Kind(None)));
            for (word, name) in [("task", "Task"), ("bug", "Bug")] {
                let on = t.kind.as_deref() == Some(word);
                out.push(choice(name, None, on, Act::Kind(Some(word.to_owned()))));
            }
        }
        Pick::Filters => {
            for (group, pick) in [
                ("Labels", Pick::Labels),
                ("Milestone", Pick::Milestone),
                ("Kind", Pick::Kind),
            ] {
                out.push(Entry::Group(group));
                out.extend(entries(t, pick));
            }
        }
        Pick::Sort => {
            for s in Sort::ALL {
                out.push(choice(s.name(), None, t.sort == s, Act::Sort(s)));
            }
        }
    }
    out
}

/// What a menu's pill reads: its title, or the choice made.
fn chosen(t: &Tickets, pick: Pick) -> Option<String> {
    match pick {
        Pick::State => t.state.map(|k| k.word().to_owned()),
        Pick::Labels => t.label.clone(),
        Pick::Milestone => t
            .milestone
            .clone()
            .map(|m| m.unwrap_or_else(|| "No milestone".into())),
        Pick::Kind => t
            .kind
            .as_deref()
            .map(|kd| if kd == "bug" { "Bug" } else { "Task" }.into()),
        Pick::Filters => {
            let n = [Pick::Labels, Pick::Milestone, Pick::Kind]
                .into_iter()
                .filter(|p| chosen(t, *p).is_some())
                .count();
            (n > 0).then(|| format!("Filters · {n}"))
        }
        Pick::Sort => Some(t.sort.name().to_owned()),
        Pick::Tab => Some(format!("{} {}", t.tab.name(), t.count(t.tab))),
    }
}

/// A menu's pill: rounded, with an accent border once a choice is made.
fn pill(t: &Tickets, pick: Pick, k: &Kit) -> El {
    let set = chosen(t, pick);
    let on = set.is_some() && !matches!(pick, Pick::Sort | Pick::Tab);
    let words = set.unwrap_or_else(|| pick.title().to_owned());
    let mut body = row()
        .key(format!("tickets-{}", pick.name()))
        .min_h(28.0)
        .px(10.0)
        .gap(6.0)
        .radius(14.0)
        .center_y()
        .border(
            1.0,
            if on {
                k.c.border_focus
            } else {
                k.c.border_muted
            },
        )
        .role("button")
        .label(words.clone())
        .on_press(set_picker(t.uid, Some(pick)));
    if let (Pick::State, Some(s)) = (pick, t.state) {
        body = body.child(s.mark(k).a11y_hidden());
    }
    body = body.child(
        text(words)
            .font(k.ty.small_medium)
            .color(k.c.text_base)
            .min_w(0.0)
            .fit(k),
    )
    .child(super::icons::mark(&super::icons::DOWN, super::icons::GLYPH, k.c.text_base));
    Menu::new(format!("tickets-menu-{}", pick.name()))
        .trigger(body)
        .open(t.picker == Some(pick))
        .build_trigger(k)
}

/// The filter's text of list `uid`, or `None` once that list has gone (t-1255).
fn filter_edit(st: &mut State, uid: u64) -> Option<&mut TextEdit> {
    find(st, uid).map(|t| &mut t.edit)
}

fn field(t: &Tickets, width: Option<f32>, k: &Kit) -> El {
    let uid = t.uid;
    let input = TextField::new("Filter tickets", &t.edit)
        .selection_color(crate::ui::theme::selection(k))
        .placeholder("Filter")
        .hide_label()
        .ghost()
        .on_edit_opt(move |st: &mut State| filter_edit(st, uid))
        .build(k)
        .key("tickets-filter");
    let capsule = row()
        .key("tickets-filter-capsule")
        .min_h(32.0)
        .px(12.0)
        .radius(16.0)
        .fill(k.c.bg_deep)
        .center_y()
        .child(input.grow(1.0));
    match width {
        Some(w) => capsule.w(w),
        None => capsule.w_full(),
    }
}

/// The header: the title and the tabs, then the menus and the sort.
/// The header row: Back, the title, and the tabs and search (or its glyph) at the right.
fn above(t: &Tickets, back: bool, card: f32, k: &Kit, device: &Device) -> El {
    let uid = t.uid;
    let mut top = super::card::bar(device).gap(10.0).flex_wrap();
    if back {
        top = top.child(super::icons::back(k));
    }
    top = top.child(super::card::title("Tickets", device, k).key("tickets-title"));
    match &t.read {
        Read::Ready(_) => {
            // Every ticket of the repository shown, not the tab's: the tabs beside it count by
            // state. The open tickets and the closed pages read so far.
            let all = t.of_repo().len();
            top = top.children(super::card::quiet(format!("{all} tickets"), device, k));
        }
        Read::Loading => top = top.children(super::card::waiting(false, device, k)),
        Read::Failed => top = top.children(super::card::waiting(true, device, k)),
    }
    if card < 760.0 {
        top = top.child(pill(t, Pick::Tab, k)).child(el().grow(1.0));
        top = top.child(
            super::icons::glyph(&super::icons::SEARCH, "Filter tickets")
                .variant(if t.finding {
                    IconButtonVariant::Neutral
                } else {
                    IconButtonVariant::Ghost
                })
                .on_press(move |st: &mut State| {
                    if let Some(t) = find(st, uid) {
                        t.finding = !t.finding;
                        t.edit.focused = t.finding;
                    }
                })
                .build(k)
                .key("tickets-find"),
        );
    } else {
        let mut tabs = row().gap(4.0).center_y();
        for tab in Tab::ALL {
            let on = t.tab == tab;
            let n = t.count(tab);
            tabs = tabs.child(
                row()
                    .key(format!("tickets-tab-{}", tab.name().to_lowercase()))
                    .min_h(28.0)
                    .px(10.0)
                    .gap(6.0)
                    .radius(14.0)
                    .center_y()
                    .fill(if on { k.c.bg_deep } else { k.c.bg_base })
                    .role("tab")
                    .label(format!("{} {n}", tab.name()))
                    .on_press(move |st: &mut State| apply(st, uid, Act::Tab(tab)))
                    .child(
                        text(tab.name())
                            .font(if on { k.ty.small_medium } else { k.ty.small })
                            .color(k.c.text_base),
                    )
                    .child(text(n.to_string()).font(k.ty.small).color(k.c.text_muted)),
            );
        }
        let width = if card < 1080.0 { 120.0 } else { 180.0 };
        top = top
            .child(tabs)
            .child(el().grow(1.0))
            .child(field(t, Some(width), k));
    }
    top
}

/// The pickers under the header: state, labels and the rest, and the sort at the right.
fn menus(t: &Tickets, card: f32, k: &Kit) -> El {
    let mut menus = row()
        .w_full()
        .px(16.0)
        .pb(10.0)
        .gap(8.0)
        .center_y()
        .flex_wrap();
    menus = menus.child(pill(t, Pick::State, k));
    if card < 920.0 {
        menus = menus.child(pill(t, Pick::Filters, k));
    } else {
        for p in [Pick::Labels, Pick::Milestone, Pick::Kind] {
            menus = menus.child(pill(t, p, k));
        }
    }
    menus = menus.child(el().grow(1.0)).child(pill(t, Pick::Sort, k));
    let mut out = col().w_full();
    if card < 760.0 && t.finding {
        out = out.child(row().w_full().px(16.0).pb(8.0).child(field(t, None, k)));
    }
    out.child(menus)
}

fn chip(words: &str, ink: rune::Color, k: &Kit) -> El {
    text(words.to_owned())
        .font(k.ty.small)
        .color(ink)
        .min_h(18.0)
        .px(7.0)
        .radius(9.0)
        .border(1.0, ink)
}

/// The day a hold ends: "17 Dec".
fn day(at: i64) -> String {
    let when = super::when(at);
    when.rsplit_once(' ')
        .map_or(when.clone(), |(d, _)| d.to_owned())
}

/// What it is doing or waits on, and whether it is a park, drawn in the warning ink.
fn doing(x: &Ticket, now: i64) -> Option<(String, bool)> {
    match state(x) {
        Kind::Running => Some((
            match &x.host {
                Some(h) if !x.position.is_empty() => format!("{} on {h}", x.position),
                Some(h) => format!("on {h}"),
                None => x.position.clone(),
            },
            false,
        )),
        Kind::Parked => Some((
            match &x.park {
                Some(p) => {
                    let why = if p.cause.is_empty() {
                        &x.position
                    } else {
                        &p.cause
                    };
                    format!("for {}: {why}, {}", p.taker, crate::time::ago(p.since, now))
                }
                None => x.position.clone(),
            },
            true,
        )),
        Kind::Held => x
            .hold_until
            .map(|h| (format!("held until {}", day(h)), false)),
        Kind::Blocked => x
            .blocked_by
            .first()
            .map(|b| (format!("waits on {b}"), false))
            .or_else(|| Some((x.position.clone(), false))),
        Kind::Ready | Kind::Done => None,
    }
    .filter(|(w, _)| !w.is_empty())
}

fn line(x: &Ticket, repo: Option<String>, now: i64, k: &Kit) -> El {
    let quiet = |s: String| text(s).font(k.ty.small).color(k.c.text_muted);
    let mut second = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .flex_wrap()
        .child(quiet(x.id.clone()));
    if let Some(repo) = repo {
        second = second.child(quiet(repo));
    }
    if let Some(at) = x.created_at.or(x.updated_at) {
        second = second.child(quiet(crate::time::ago(at, now)));
    }
    if let Some(pr) = x.pr {
        second = second.child(quiet(format!("#{pr}")));
    }
    second = second.child(quiet(
        x.milestone.clone().unwrap_or_else(|| "no milestone".into()),
    ));
    if x.urgent() {
        let why = x.urgent_why();
        second = second.child(
            chip("urgent", k.c.warning.fg, k)
                .label(why.clone())
                .help(why),
        );
    }
    for l in &x.labels {
        second = second.child(chip(l, k.c.success.fg, k));
    }
    if x.bug() {
        second = second.child(chip("bug", k.c.danger.fg, k));
    }
    second
}

/// A row: the mark, the title wrapping in full over the quiet line, and at the right what it is
/// doing or waits on. Under 600 points that goes on a line of its own.
/// A press on a row: from 900 points the ticket opens as the second card beside the list, else
/// as a page over it.
fn open_row(st: &mut State, id: String) {
    if st.width.get() >= WIDE {
        ticket::open_card(st, id);
    } else {
        ticket::open(st, id);
    }
}

fn ticket_row(t: &Tickets, x: &Ticket, now: i64, narrow: bool, k: &Kit) -> El {
    let id = x.id.clone();
    let mut words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(3.0)
        .child(
            text(x.title.clone())
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .wrap(),
        )
        .children(x.summary.clone().map(|s| {
            text(s)
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap()
                .key(format!("tickets-summary-{}", x.id))
        }))
        .child(line(x, t.choice.on_row(&x.repo_full), now, k));
    let meta = doing(x, now).map(|(w, park)| {
        let ink = if park { k.c.warning.fg } else { k.c.text_muted };
        text(w)
            .font(k.ty.small)
            .color(ink)
            .wrap()
            .key(format!("tickets-doing-{}", x.id))
    });
    let mut out = row()
        .key(format!("tickets-row-{}", x.id))
        .w_full()
        .px(16.0)
        .py(12.0)
        .gap(10.0)
        .role("button")
        .label(format!("{} {}", x.id, x.title))
        .on_press(move |st: &mut State| open_row(st, id.clone()))
        .child(el().w(18.0).child(state(x).mark(k)));
    if narrow {
        words = words.children(meta);
        out = out.child(words);
    } else {
        out = out
            .child(words)
            .children(meta.map(|m| m.max_w(260.0).shrink()));
    }
    col()
        .w_full()
        .child(out)
        .child(el().w_full().h(1.0).fill(k.c.border_muted).a11y_hidden())
}

/// The groups of "By milestone": each milestone in milestone order, then "No milestone".
fn groups(t: &Tickets, rows: Vec<&Ticket>, now: i64, narrow: bool, k: &Kit) -> El {
    let uid = t.uid;
    let mut names: Vec<Option<String>> = milestones(t.list()).into_iter().map(Some).collect();
    names.push(None);
    let mut out = col().w_full();
    let mut opened = 0;
    for name in names {
        let inside: Vec<&Ticket> = rows
            .iter()
            .copied()
            .filter(|x| x.milestone == name)
            .collect();
        if inside.is_empty() {
            continue;
        }
        let title = name.clone().unwrap_or_else(|| "No milestone".into());
        let all: Vec<&Ticket> = t
            .list()
            .iter()
            .filter(|x| x.milestone == name && t.passes(x))
            .collect();
        let done = all.iter().filter(|x| state(x) == Kind::Done).count();
        let open_ones = all.len() - done;
        let starts_open = open_ones > 0 && opened < 2;
        if starts_open {
            opened += 1;
        }
        let open = starts_open != t.flipped.contains(&title);
        let summary = if name.is_some() {
            format!("{done} of {} done", all.len())
        } else {
            format!("{open_ones} open")
        };
        let share = if all.is_empty() {
            0.0
        } else {
            done as f32 / all.len() as f32
        };
        let flip = title.clone();
        let mut head = row()
            .key(format!("tickets-group-{title}"))
            .w_full()
            .px(16.0)
            .py(10.0)
            .gap(8.0)
            .center_y()
            .flex_wrap()
            .role("button")
            .label(format!("{title}, {summary}"))
            .on_press(move |st: &mut State| {
                if let Some(t) = find(st, uid) {
                    match t.flipped.iter().position(|f| *f == flip) {
                        Some(i) => drop(t.flipped.remove(i)),
                        None => t.flipped.push(flip.clone()),
                    }
                }
            })
            .child(
                super::icons::fold(open, k.ty.small.size, k.c.text_muted),
            )
            .child(
                text(title.clone())
                    .font(k.ty.ui_medium)
                    .color(k.c.text_base),
            )
            .child(text(summary).font(k.ty.small).color(k.c.text_muted));
        if name.is_some() {
            head = head.child(
                el().w(160.0)
                    .h(4.0)
                    .radius(2.0)
                    .fill(k.c.bg_deep)
                    .a11y_hidden()
                    .child(
                        el().w(160.0 * share)
                            .h(4.0)
                            .radius(2.0)
                            .fill(k.c.success.fg),
                    ),
            );
        }
        out = out.child(head).child(
            el().key(format!("tickets-rule-{title}"))
                .w_full()
                .h(1.0)
                .fill(k.c.border_muted)
                .a11y_hidden(),
        );
        if open {
            for x in inside {
                out = out.child(ticket_row(t, x, now, narrow, k));
            }
        }
    }
    out
}

fn note(words: &str, key: &str, k: &Kit) -> El {
    text(words.to_owned())
        .font(k.ty.ui)
        .color(k.c.text_muted)
        .wrap()
        .px(16.0)
        .py(12.0)
        .key(key)
}

fn body(t: &Tickets, card: f32, now: i64, k: &Kit, device: &Device) -> El {
    let uid = t.uid;
    let narrow = card < 600.0;
    let inner = match &t.read {
        Read::Loading => note("Loading", "tickets-loading", k),
        Read::Failed => col()
            .px(16.0)
            .py(12.0)
            .gap(8.0)
            .child(
                text("Could not read the tickets")
                    .font(k.ty.ui)
                    .color(k.c.text_base)
                    .wrap()
                    .key("tickets-error"),
            )
            .child(
                row().child(
                    Button::new("Try again")
                        .on_press(move |st: &mut State| {
                            if let Some(t) = find(st, uid) {
                                t.read = Read::Loading;
                            }
                            load(st, uid);
                        })
                        .build(k)
                        .key("tickets-try-again"),
                ),
            ),
        Read::Ready(_) => {
            let rows = sorted(t.shown(), t.sort);
            if rows.is_empty() && t.more_to_read() {
                col()
            } else if rows.is_empty() {
                note("No tickets match", "tickets-none", k)
            } else if t.sort == Sort::ByMilestone {
                groups(t, rows, now, narrow, k)
            } else {
                rows.into_iter().fold(col().w_full(), |c, x| {
                    c.child(ticket_row(t, x, now, narrow, k))
                })
            }
        }
    };
    super::card::follow(
        col()
            .key("tickets-list")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(
                row().w_full().justify_center().child(
                    col().w_full().max_w(COLUMN).pb(16.0).child(inner).children(
                        matches!(t.read, Read::Ready(_))
                            .then(|| more_row(t, k))
                            .flatten(),
                    ),
                ),
            ),
        device,
    )
}

/// At the foot of Done while more closed tickets may come: coming into view reads the next page.
fn more_row(t: &Tickets, k: &Kit) -> Option<El> {
    let uid = t.uid;
    t.more_to_read().then(|| {
        // A new cursor needs a fresh visibility check after layout: the previous footer may
        // have become visible while its page was still loading. Keep the note's public key.
        col()
            .key(format!(
                "tickets-more-page-{}-{}",
                t.choice.generation,
                t.next_before.as_deref().unwrap_or("first")
            ))
            .child(note("Loading", "tickets-more", k).on_visible(
                move |st: &mut State, on: bool, _: &mut Tx| {
                    if on {
                        more(st, uid);
                    }
                },
            ))
    })
}

/// `row` in the list's column, centred in the pane.
fn centred(row_: El) -> El {
    row()
        .w_full()
        .justify_center()
        .child(col().w_full().max_w(COLUMN).child(row_))
}

pub(crate) fn view(t: &Tickets, k: &Kit, back: bool, device: &Device) -> El {
    let card = card(device);
    let back = back && (device.phone || t.arrived);
    col()
        .key("tickets")
        .w_full()
        .h_full()
        .child(centred(above(t, back, card, k, device)))
        // In a card the line is the header's; under 900 points it stays under the pickers.
        .children(super::card::on(device).then(|| super::card::rule(device, k)))
        .children(repo::switch(t, k).map(centred))
        .child(centred(menus(t, card, k)))
        .children((!super::card::on(device)).then(|| super::card::rule(device, k)))
        .child(body(t, card, (device.now)(), k, device))
}

/// The open menu: under its pill from 900 points, else a sheet.
pub(super) fn picker(st: &State, k: &Kit, width: f32, cx: &Cx<State>, layer: &mut Vec<El>) {
    let Some(t) = drawn(st) else { return };
    let Some(pick) = t.picker else { return };
    let uid = t.uid;
    let name = pick.name();
    let close = set_picker(uid, None);
    if width >= WIDE {
        let mut menu = Menu::new(format!("tickets-menu-{name}"))
            .open(true)
            .on_close(close);
        for (n, e) in entries(t, pick).into_iter().enumerate() {
            match e {
                Entry::Group(g) => menu = menu.group_label(g),
                Entry::Choice {
                    label,
                    mark,
                    count,
                    on,
                    act,
                } => {
                    let mut item = MenuItem::new(label)
                        .key(format!("pick-{name}-{n}"))
                        .checked(on);
                    if let Some(m) = mark {
                        item = item.lead(m.mark(k).a11y_hidden());
                    }
                    if let Some(c) = count {
                        item = item.badge(c);
                    }
                    menu = menu
                        .item(item.on_select(move |st: &mut State| apply(st, uid, act.clone())));
                }
            }
        }
        menu.build_overlay(k, layer);
        return;
    }
    // The list takes what the title leaves of the screen, and scrolls inside it.
    let mut list = col()
        .w_full()
        .shrink()
        .min_h(0.0)
        .pb(16.0)
        .scroll(ScrollSpec::default());
    for (n, e) in entries(t, pick).into_iter().enumerate() {
        list = list.child(match e {
            Entry::Group(g) => super::settings::heading(g, k),
            Entry::Choice {
                label,
                mark,
                count,
                on,
                act,
            } => row()
                .key(format!("pick-{name}-{n}"))
                .w_full()
                .px(16.0)
                .py(10.0)
                .gap(8.0)
                .center_y()
                .role("button")
                .label(label.clone())
                .on_press(move |st: &mut State| apply(st, uid, act.clone()))
                .children(mark.map(|m| m.mark(k).a11y_hidden()))
                .child(
                    text(label)
                        .font(k.ty.ui)
                        .color(k.c.text_base)
                        .wrap()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .children(count.map(|c| text(c).font(k.ty.small).color(k.c.text_muted)))
                .children(on.then(|| {
                    super::icons::mark(&super::icons::CHECK, super::icons::GLYPH, k.c.text_base)
                })),
        });
    }
    Dialog::new(format!("picker-tickets-{name}"), pick.title())
        .open(true)
        .width(width.min(400.0) - 32.0)
        .fit()
        .child(list)
        .on_close(close)
        .build(k, layer);
    super::dialog_surface::keep_clear(cx, super::dialog_surface::MARGIN, layer);
}

/// What the tests read of a list: its tab, label and milestone, and whether every other filter
/// and the sort are as they start.
#[cfg(test)]
pub(crate) type Filters = (Tab, Option<String>, Option<Option<String>>, bool);

/// A list's `Filters`.
#[cfg(test)]
pub(crate) fn filters(t: &Tickets) -> Filters {
    let rest = t.state.is_none()
        && t.kind.is_none()
        && t.choice.current().is_none()
        && t.edit.text.is_empty()
        && matches!(t.sort, Sort::Newest);
    (t.tab, t.label.clone(), t.milestone.clone(), rest)
}

/// What the tests wait on: the list drawn has its read.
#[cfg(test)]
pub(crate) fn settled(st: &State) -> bool {
    drawn(st).is_some_and(|t| !matches!(t.read, Read::Loading))
}

#[cfg(test)]
#[path = "tickets_tests.rs"]
pub(crate) mod tests;
