//! The ticket page (console-api.md, Tickets, "The ticket page"; ticket 23, D-327-1, D-1493-1): its
//! state and reads, and the header. Under the header are the head (`ticket/head.rs`), the tabs and
//! the layout (`ticket/tabs.rs`), and the open tab: Overview, Activity, Decisions or Runs, a file
//! each in `ticket/`. The header's shelf glyph is "Put on shelf" (`shelf.rs`).
//!
//! Its Markdown (the ticket's text, Done-when items, decisions and a park's reason) draws as a
//! post's does (`links::drawn`, app.md, Tickets in the app); titles stay plain.
//!
//! It opens at a decision when a `D-<t>-<n>` asks, and a ticket the console does not hold opens its
//! "No ticket t-<n>" page. The Unpark and Move to a role sheets are in `ticket_sheet.rs`; the
//! Tickets list is `tickets.rs`.

pub(super) mod actions;
mod activity;
pub(super) mod comments;
mod decisions;
pub(super) mod edit;
mod head;
mod overview;
pub(super) mod picks;
mod runs;
mod tabs;

use rune::{Color, El, TextStyle, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit, MarkdownStyle};

use super::channel::{self, Place};
use super::icons;
use super::settings::note;
use super::ticket_sheet::{self, Which};
use super::{Device, Screen, State, home, links, thread};
use crate::client::nav::Nav;
use crate::client::shelf::Put;
use crate::client::ticket::{self as client, Detail, Phase, Run};

pub(crate) use tabs::Tab;

pub(crate) struct Ticket {
    pub(crate) id: String,
    /// Its id on the stack, which its presses carry.
    at: u64,
    origin: String,
    pub(crate) read: Read,
    runs: Option<Vec<Run>>,
    /// Which phases of Activity are open, by place.
    open: Vec<bool>,
    /// The park's taker: the role a park waits on, set when the read lands.
    taker: String,
    /// ⋯ is open, showing Move to a role.
    more: bool,
    edit: Option<edit::Editor>,
    picks: Option<picks::Picker>,
    actions: Option<actions::Form>,
    /// What the last write from the page's sheets said.
    pub(crate) line: Option<String>,
    /// A Stop was accepted and the read still shows the ticket running: "Stopping…" until a read
    /// shows it parked (D-1518-1).
    stopping: bool,
    /// The console's warning on an accepted Stop, a line under the head until it is closed, a read
    /// shows the ticket parked, or the page is left.
    warning: Option<String>,
    /// Counts the accepted Stops on this page: a read begun before one lands nothing, so a stale
    /// read cannot put back a running ticket the Stop parked (D-1518-1).
    epoch: u64,
    /// The roles' marks and pictures, from Home's nav when the page opened and each read since.
    nav: Option<Nav>,
    /// The decision a `D-<t>-<n>` link opened the page at, until the first read lands.
    goto: Option<String>,
    /// That decision once the page has scrolled to it, until another tab opens: the head moving
    /// into the content, in a short window, scrolls to it again.
    sought: Option<String>,
    /// The open tab, kept per ticket in `State::ticket_tabs`.
    pub(in crate::ui) tab: Tab,
    /// How wide Activity was last laid out, to fit its times; 0 before.
    activity_width: f32,
    /// "For the builder" is unfolded.
    builder: bool,
    /// The decisions whose question is shown, by id.
    asked: Vec<String>,
    room: super::tabbed::Room,
    /// Opened from the Tickets list as the second card beside it, not as a page.
    card: bool,
    pub(in crate::ui) comments: comments::Comments,
}

pub(crate) enum Read {
    Loading,
    /// The console holds no ticket of that id (404): the app's form of the web console's store
    /// rule (D-327-1 (3)).
    Missing,
    Failed,
    Ready(Box<Detail>),
}

/// Opens ticket `id`'s page over what is drawn, and reads it.
pub(crate) fn open(st: &mut State, id: String) {
    open_as(st, id, false, None);
}

/// The key of the tab the ticket on top is at: where focus goes when its page is opened from
/// 900 points, once the read lands.
pub(super) fn open_tab(st: &State) -> &'static str {
    match st.top() {
        Screen::Ticket(t) => t.tab.key(),
        _ => Tab::Overview.key(),
    }
}

/// [`open`], at Runs: the ticket a run's page links to.
pub(crate) fn open_runs(st: &mut State, id: String) {
    tabs::keep(st, &id, Tab::Runs);
    open(st, id);
}

/// [`open`]; with a `decision`, at Decisions and scrolled to it once the read lands, or at the top
/// when the ticket does not list it (app.md, Links in a post).
pub(crate) fn open_at(st: &mut State, id: String, decision: Option<String>) {
    if decision.is_some() {
        tabs::keep(st, &id, Tab::Decisions);
    }
    open_as(st, id, false, decision);
}

/// Opens ticket `id` as the second card beside the Tickets list, in place of one already open
/// there (console-api.md, "The Tickets place", A press).
pub(super) fn open_card(st: &mut State, id: String) {
    if matches!(st.top(), Screen::Ticket(t) if t.card) {
        super::back(st);
    }
    open_as(st, id, true, None);
}

impl Ticket {
    /// Whether it is the second card beside the Tickets list.
    pub(super) fn card(&self) -> bool {
        self.card
    }
}

fn open_as(st: &mut State, id: String, card: bool, decision: Option<String>) {
    let Some(origin) = st.kept() else { return };
    if !card {
        super::places::hold(st);
    }
    let nav = home::nav(st).cloned();
    let tab = st.ticket_tabs.get(&id).copied().unwrap_or_default();
    let comments = comments::restored(st, &origin, &id);
    let page = Ticket {
        comments,
        id,
        at: 0,
        origin,
        read: Read::Loading,
        runs: None,
        open: Vec::new(),
        taker: String::new(),
        more: false,
        edit: None,
        picks: None,
        actions: None,
        line: None,
        stopping: false,
        warning: None,
        epoch: 0,
        nav,
        goto: decision,
        sought: None,
        tab,
        activity_width: 0.0,
        builder: false,
        asked: Vec::new(),
        room: super::tabbed::Room::default(),
        card,
    };
    super::push(st, Screen::Ticket(page));
    let at = *st.nav.top();
    if let Screen::Ticket(t) = st.top_mut() {
        t.at = at;
    }
    refresh(st, at);
}

/// The page on the stack at `at`.
fn find(st: &mut State, at: u64) -> Option<&mut Ticket> {
    match st.screens.iter_mut().find(|(i, _)| *i == at) {
        Some((_, Screen::Ticket(t))) => Some(t),
        _ => None,
    }
}

/// Reads the ticket and its sessions again for the page at `at`.
pub(super) fn refresh(st: &mut State, at: u64) {
    let Some(t) = find(st, at) else { return };
    let (origin, id) = (t.origin.clone(), t.id.clone());
    let epoch = t.epoch;
    let work = move |f: &dyn crate::client::Fetch| {
        let detail = client::get(f, &origin, &id);
        let runs = match &detail {
            Ok(Some(_)) => client::sessions(f, &origin, &id).ok(),
            _ => None,
        };
        (detail, runs)
    };
    let started = super::run(st, work, move |st, (detail, runs), tx| {
        landed(st, at, epoch, detail.ok(), runs, tx)
    });
    if !started {
        landed(st, at, epoch, None, None, &mut Tx::default());
    }
}

/// A Stop the console accepted (D-1518-1): "Stopping…" until a read shows the ticket parked, the
/// console's warning under the head, and the page reads again. Reads begun before it land nothing.
pub(super) fn stopped(st: &mut State, at: u64, warning: Option<String>) {
    let Some(t) = find(st, at) else { return };
    t.stopping = true;
    t.warning = warning;
    t.epoch += 1;
    refresh(st, at);
}

/// A page is opened over the ticket page on top, which is left: its warning goes (D-1518-1).
pub(super) fn covered(st: &mut State) {
    if let Some((_, Screen::Ticket(t))) = st.screens.last_mut() {
        t.warning = None;
    }
}

/// Stop (D-1518-1): the stop-a-lane form with this ticket picked, over the page at `at`.
fn stop(at: u64) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| {
        let Some(t) = find(st, at) else { return };
        let Read::Ready(d) = &t.read else { return };
        let (id, label) = (t.id.clone(), format!("{} {}", t.id, d.title));
        super::act::open_for_ticket(st, at, id, label);
    }
}

/// Closes the warning line under the head.
fn dismiss_warning(at: u64) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| {
        if let Some(t) = find(st, at) {
            t.warning = None;
        }
    }
}

/// Reads the page on top again on the page's schedule, as a channel does.
pub(super) fn tick(st: &mut State) -> bool {
    match st.screens.last() {
        Some((at, Screen::Ticket(_))) => {
            let at = *at;
            refresh(st, at);
            true
        }
        _ => false,
    }
}

fn landed(
    st: &mut State,
    at: u64,
    epoch: u64,
    detail: Option<Option<Detail>>,
    runs: Option<Vec<Run>>,
    tx: &mut Tx,
) {
    let roles = home::role_names(st);
    let nav = home::nav_now(st).cloned();
    let Some(t) = find(st, at) else { return };
    // A read begun before an accepted Stop answers the ticket as it was (6372): it lands nothing.
    if t.epoch != epoch {
        return;
    }
    if nav.is_some() {
        t.nav = nav;
    }
    match detail {
        Some(Some(d)) => {
            if t.open.len() != d.phases.len() {
                t.open = d.phases.iter().map(Phase::starts_open).collect();
            }
            t.taker = taker(&d, &roles);
            if runs.is_some() || t.runs.is_none() {
                t.runs = runs;
            }
            if let Some(g) = t
                .goto
                .take()
                .filter(|g| d.decisions.iter().any(|dec| &dec.id == g))
            {
                tx.scroll_into_view(format!("decision-{g}"));
                t.sought = Some(g);
            }
            let kind = Kind::of(&d);
            if kind != Kind::Running {
                t.stopping = false;
            }
            if kind == Kind::Parked {
                t.warning = None;
            }
            t.read = Read::Ready(Box::new(d));
        }
        Some(None) => t.read = Read::Missing,
        None if matches!(t.read, Read::Ready(_)) => {}
        None => t.read = Read::Failed,
    }
    comments::refresh(st, at);
}

/// The role a park waits on: the first role its `who` names, else surveyor, which takes a park
/// no role filed (console-api.md, Who may post).
fn taker(d: &Detail, roles: &[String]) -> String {
    let who = d
        .park
        .as_ref()
        .and_then(|p| p.who.as_deref())
        .unwrap_or_default();
    let words: Vec<String> = who
        .split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
        .map(str::to_lowercase)
        .collect();
    roles
        .iter()
        .find(|r| words.contains(&r.to_lowercase()))
        .cloned()
        .unwrap_or_else(|| "surveyor".into())
}

/// Answer (D-327-1 (1)): the open question; else the newest linked thread, its box focused;
/// else the Direct conversation with the park's taker, its box focused and starting `t-<n>: `.
fn answer(at: u64) -> impl Fn(&mut State, &mut Tx) + 'static {
    move |st: &mut State, tx: &mut Tx| {
        let Some(t) = find(st, at) else { return };
        let Read::Ready(d) = &t.read else { return };
        let origin = t.origin.clone();
        if let Some(q) = d.question {
            return super::places::route(st, q as u64, |st| {
                thread::open(st, origin, q as u64, "Question".into())
            });
        }
        if let Some(th) = d.threads.last() {
            let (topic, title) = (th.topic as u64, th.title.clone());
            super::places::route(st, topic, |st| thread::open(st, origin, topic, title));
            // On iPhone a kept draft shows as its first line until the box is the card.
            if st.device.phone {
                st.boxed = Some(super::attach::Target::Reply(topic));
            }
            return super::focus_opened(st, tx, "reply", false);
        }
        let (taker, id) = (t.taker.clone(), t.id.clone());
        channel::open(st, Place::Role(taker));
        // A draft the owner left is kept; the ticket's reference is put at its head.
        if let Some((_, Screen::Channel(c))) = st.screens.last_mut() {
            c.draft.lead_with(&format!("{id}:"));
        }
        // The led draft is not empty: the box must be the card for its field to take focus.
        if st.device.phone {
            st.boxed = Some(super::attach::Target::NewThread);
        }
        super::focus_opened(st, tx, "compose-text", false);
    }
}

fn toggle_more(at: u64) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| {
        if let Some(t) = find(st, at) {
            t.more = !t.more;
        }
    }
}

fn toggle_phase(at: u64, i: usize) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| {
        if let Some(o) = find(st, at).and_then(|t| t.open.get_mut(i)) {
            *o = !*o;
        }
    }
}

fn expand_all(at: u64) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| {
        if let Some(t) = find(st, at) {
            t.open.iter_mut().for_each(|o| *o = true);
        }
    }
}

fn toggle_builder(at: u64) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| {
        if let Some(t) = find(st, at) {
            t.builder = !t.builder;
        }
    }
}

fn toggle_asked(at: u64, id: String) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| {
        let Some(t) = find(st, at) else { return };
        match t.asked.iter().position(|a| *a == id) {
            Some(i) => drop(t.asked.remove(i)),
            None => t.asked.push(id.clone()),
        }
    }
}

fn sheet(at: u64, which: Which) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| {
        let Some(t) = find(st, at) else { return };
        let id = t.id.clone();
        t.more = false;
        ticket_sheet::open(st, at, id, which);
    }
}

/// A ticket's state, as its mark and word.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Kind {
    Parked,
    Running,
    Ready,
    Blocked,
    Held,
    Done,
}

impl Kind {
    fn of(d: &Detail) -> Kind {
        // An unclaimed ticket with no group is held while its position says so, else blocked.
        let held =
            d.group.is_none() && d.position.as_deref().is_some_and(|p| p.starts_with("held"));
        if held {
            Kind::Held
        } else {
            Kind::of_word(d.group.as_deref())
        }
    }

    /// The kind a state word names. A null word is a blocked, unclaimed ticket.
    pub(super) fn of_word(word: Option<&str>) -> Kind {
        match word {
            None | Some("blocked") => Kind::Blocked,
            Some("parked") => Kind::Parked,
            Some("flight" | "running") => Kind::Running,
            Some("done") => Kind::Done,
            Some("held") => Kind::Held,
            Some(_) => Kind::Ready,
        }
    }

    pub(super) fn word(self) -> &'static str {
        match self {
            Kind::Parked => "Parked",
            Kind::Running => "Running",
            Kind::Ready => "Ready",
            Kind::Blocked => "Blocked",
            Kind::Held => "Held",
            Kind::Done => "Done",
        }
    }

    /// The mark, its state its accessible name.
    pub(super) fn mark(self, k: &Kit) -> El {
        let (glyph, colour) = match self {
            Kind::Parked => (&icons::DOT, k.c.warning.fg),
            Kind::Running => (&icons::RUNNING, k.c.text_base),
            Kind::Ready => (&icons::RING, k.c.text_faint),
            Kind::Blocked => (&icons::BLOCKED, k.c.text_muted),
            Kind::Held => (&icons::HELD, k.c.text_muted),
            Kind::Done => (&icons::CHECK, k.c.success.fg),
        };
        rune::icon(glyph, k.ty.ui.size)
            .color(colour)
            .label(self.word())
    }
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

pub(crate) fn view(t: &Ticket, k: &Kit, back: bool, device: &Device) -> El {
    let mut bar = super::card::bar(device);
    if back {
        bar = bar.child(super::icons::back(k));
    }
    // In a card the id is the title, at the card's size.
    let id = if super::card::on(device) {
        super::card::title(t.id.clone(), device, k)
    } else {
        text(t.id.clone()).font(k.ty.small).color(k.c.text_muted)
    };
    let id = id.min_w(0.0).key("ticket-id");
    if super::card::on(device) {
        // The ticket's own title is the quiet line after its id.
        let quiet = match &t.read {
            Read::Ready(d) => super::card::quiet(d.title.clone(), device, k),
            Read::Loading => super::card::waiting(false, device, k),
            Read::Failed => super::card::waiting(true, device, k),
            Read::Missing => None,
        };
        bar = bar.child(super::card::words(id, quiet));
    } else {
        bar = bar.child(id.grow(1.0));
    }
    if matches!(t.read, Read::Ready(_)) {
        let (at, id) = (t.at, t.id.clone());
        bar = bar.child(
            super::icons::glyph(&super::icons::SHELF, "Put on shelf")
                .on_press(move |st: &mut State, tx: &mut rune::Tx| {
                    super::shelf::ask(st, Put::Ticket(id.clone()), Some(at), tx)
                })
                .build(k)
                .key("ticket-put-shelf"),
        );
    }
    if t.card && !back {
        let at = t.at;
        bar = bar
            .child(
                Button::new("Open as a page")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |st: &mut State| {
                        if let Some(t) = find(st, at) {
                            t.card = false;
                        }
                    })
                    .build(k)
                    .key("ticket-page"),
            )
            .child(
                super::icons::glyph(&super::icons::CLOSE, "Close")
                    .on_press(super::back)
                    .build(k)
                    .key("ticket-close"),
            );
    }
    let page = col().key("ticket").w_full().h_full().child(bar);
    let d = match &t.read {
        Read::Ready(d) => d,
        Read::Loading => return page.child(note("Reading", k)),
        Read::Failed => {
            return page.child(note("Could not read the ticket", k).key("ticket-error"));
        }
        Read::Missing => {
            return page.child(note(format!("No ticket {}", t.id), k).key("ticket-missing"));
        }
    };
    let at = t.at;
    let body = match t.tab {
        Tab::Overview => overview::overview(t, d, at, k, device),
        Tab::Activity => activity::activity(t, d, at, k),
        Tab::Decisions => decisions::decisions(t, d, at, k),
        Tab::Runs => runs::runs(t, d, (device.now)(), k),
    };
    page.children(super::card::on(device).then(|| super::card::rule(device, k)))
        .child(tabs::page(t, d, head::head(t, d, at, k), body, device, k))
}

/// The page's reading size: the ticket's text and its Details.
fn reading(k: &Kit) -> TextStyle {
    TextStyle {
        size: k.text_size(15.0),
        line_height: k.text_size(22.0),
        ..k.ty.body
    }
}

/// A section's heading.
fn heading(k: &Kit) -> TextStyle {
    TextStyle {
        size: k.text_size(17.0),
        weight: 600.0,
        line_height: k.text_size(23.0),
        ..k.ty.body
    }
}

/// A section: its heading with a quiet count, then its body.
fn section(key: &str, name: &str, count: Option<String>, k: &Kit) -> El {
    let mut top = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(text(name.to_owned()).font(heading(k)).color(k.c.text_base));
    if let Some(c) = count {
        top = top.child(text(c).font(reading(k)).color(k.c.text_muted).grow(1.0));
    }
    col().key(key.to_owned()).w_full().gap(8.0).child(top)
}

/// A list: its rows with a hairline between two.
fn listed(key: &str, rows: Vec<El>, k: &Kit) -> El {
    let mut out = col().key(key.to_owned()).w_full();
    for (i, r) in rows.into_iter().enumerate() {
        if i > 0 {
            out = out.child(el().w_full().h(1.0).fill(k.c.border_muted).a11y_hidden());
        }
        out = out.child(r);
    }
    out
}

/// The one line of a tab with nothing in it.
fn nothing(words: &str, k: &Kit) -> El {
    text(words.to_owned())
        .font(reading(k))
        .color(k.c.text_muted)
        .wrap()
}

/// What a link in the page's Markdown may name: the roles and channels in its nav, and the
/// ticket's repo, read from its PR's link, for a bare `PR #<n>`.
fn known(t: &Ticket, d: &Detail) -> links::Known {
    let repo = d
        .pr_url
        .as_deref()
        .and_then(|u| u.strip_prefix("https://github.com/"))
        .and_then(|path| {
            let mut parts = path.split('/');
            let (owner, name) = (parts.next()?, parts.next()?);
            Some(format!("{owner}/{name}"))
        });
    links::Known::of(t.nav.as_ref(), repo.as_deref(), None)
}

/// Text written in Markdown, drawn as a post's body is (app.md, Tickets in the app).
fn prose(id: impl Into<String>, words: &str, known: &links::Known, k: &Kit) -> El {
    let style = MarkdownStyle::from_kit(k).body_font(reading(k));
    let shown = links::link(words, known);
    let drawn = super::tables::build_styled(
        links::drawn(&shown),
        &shown,
        style,
        super::code::Doc::new(id),
        k,
    );
    let drawn = crate::ui::theme::select_tree(drawn, k);
    el().w_full().min_w(0.0).child(drawn)
}

/// Decision text: `prose`, in `ink`.
fn prose_in(id: String, words: &str, known: &links::Known, ink: Color, k: &Kit) -> El {
    let style = MarkdownStyle::from_kit(k).body_font(k.ty.ui).text(ink);
    let shown = links::link(words, known);
    let drawn = super::tables::build_styled(
        links::drawn(&shown),
        &shown,
        style,
        super::code::Doc::new(id),
        k,
    );
    let drawn = crate::ui::theme::select_tree(drawn, k);
    el().w_full().min_w(0.0).child(drawn)
}

#[cfg(test)]
#[path = "ticket_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "ticket/comment_tests.rs"]
mod comment_tests;

#[cfg(test)]
#[path = "ticket/tab_tests.rs"]
mod tab_tests;

#[cfg(test)]
#[path = "ticket/activity_tests.rs"]
mod activity_tests;

#[cfg(test)]
#[path = "ticket/status_tests.rs"]
mod status_tests;

#[cfg(test)]
#[path = "ticket/ruling_tests.rs"]
mod ruling_tests;
