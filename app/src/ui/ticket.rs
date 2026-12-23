//! The ticket page (console-api.md, Tickets, "The ticket page"; ticket 23, D-327-1): the head,
//! the status block, the facts and the sections, read from `GET /api/tickets/{id}` and its
//! sessions. From 900 points the facts are a 240-point rail beside a main column of at most 680
//! that scrolls; narrower, one column with the facts as a tinted panel. A parked ticket's block
//! holds Unpark and Answer, the page's only buttons, and Move to a role in ⋯. The header's
//! shelf glyph is "Put on shelf" (`shelf.rs`); the shelves it is on are the fact "On the shelf".
//!
//! Its Markdown (the problem, each section, Done-when items, decisions and a park's reason) draws
//! as a post's does (`links::drawn`, app.md, Tickets in the app); titles stay plain.
//!
//! It opens at a decision when a `D-<t>-<n>` asks, and a ticket the console does not hold opens its
//! "No ticket t-<n>" page. The Unpark and Move to a role sheets are in `ticket_sheet.rs`; the
//! Tickets list is `tickets.rs`.

use rune::{Color, El, ScrollSpec, TextStyle, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit, MarkdownStyle};

use super::channel::{self, Place};
use super::settings::note;
use super::ticket_sheet::{self, Which};
use super::{Device, Screen, State, home, links, thread, tickets};
use crate::client::nav::Nav;
use crate::client::shelf::Put;
use crate::client::ticket::{self as client, Detail, Edge, Entry, Phase, Run, Stand};

pub struct Ticket {
    pub id: String,
    /// Its id on the stack, which its presses carry.
    at: u64,
    origin: String,
    pub read: Read,
    runs: Option<Vec<Run>>,
    /// Which phases of Activity are open, by place.
    open: Vec<bool>,
    /// The park's taker: the role a park waits on, set when the read lands.
    taker: String,
    /// ⋯ is open, showing Move to a role.
    more: bool,
    /// What the last write from the page's sheets said.
    pub line: Option<String>,
    /// The roles' marks and pictures, from Home's nav when the page opened and each read since.
    nav: Option<Nav>,
    /// The decision a `D-<t>-<n>` link opened the page at, until the first read lands.
    goto: Option<String>,
    /// Opened from the Tickets list as the second card beside it, not as a page.
    card: bool,
}

pub enum Read {
    Loading,
    /// The console holds no ticket of that id (404): the app's form of the web console's store
    /// rule (D-327-1 (3)).
    Missing,
    Failed,
    Ready(Box<Detail>),
}

/// Opens ticket `id`'s page over what is drawn, and reads it.
pub fn open(st: &mut State, id: String) {
    open_as(st, id, false, None);
}

/// [`open`], scrolled to `decision` once the read lands, or at the top when the page does not
/// list it (app.md, Links in a post).
pub fn open_at(st: &mut State, id: String, decision: Option<String>) {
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
    let page = Ticket {
        id,
        at: 0,
        origin,
        read: Read::Loading,
        runs: None,
        open: Vec::new(),
        taker: String::new(),
        more: false,
        line: None,
        nav,
        goto: decision,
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
    let work = move |f: &dyn crate::client::Fetch| {
        let detail = client::get(f, &origin, &id);
        let runs = match &detail {
            Ok(Some(_)) => client::sessions(f, &origin, &id).ok(),
            _ => None,
        };
        (detail, runs)
    };
    let started = super::run(st, work, move |st, (detail, runs), tx| landed(st, at, detail.ok(), runs, tx));
    if !started {
        landed(st, at, None, None, &mut Tx::default());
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

fn landed(st: &mut State, at: u64, detail: Option<Option<Detail>>, runs: Option<Vec<Run>>, tx: &mut Tx) {
    let roles = home::role_names(st);
    let nav = home::nav_now(st).cloned();
    let Some(t) = find(st, at) else { return };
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
            if let Some(g) = t.goto.take().filter(|g| d.decisions.iter().any(|dec| &dec.id == g)) {
                tx.scroll_into_view(format!("decision-{g}"));
            }
            t.read = Read::Ready(Box::new(d));
        }
        Some(None) => t.read = Read::Missing,
        None if matches!(t.read, Read::Ready(_)) => {}
        None => t.read = Read::Failed,
    }
}

/// The role a park waits on: the first role its `who` names, else surveyor, which takes a park
/// no role filed (console-api.md, Who may post).
fn taker(d: &Detail, roles: &[String]) -> String {
    let who = d.park.as_ref().and_then(|p| p.who.as_deref()).unwrap_or_default();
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
            return super::places::route(st, q as u64, |st| thread::open(st, origin, q as u64, "Question".into()));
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
        let held = d.group.is_none() && d.position.as_deref().is_some_and(|p| p.starts_with("held"));
        if held { Kind::Held } else { Kind::of_word(d.group.as_deref()) }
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
            Kind::Parked => ("●", k.c.warning.fg),
            Kind::Running => ("◉", k.c.text_base),
            Kind::Ready => ("○", k.c.text_faint),
            Kind::Blocked => ("⊖", k.c.text_muted),
            Kind::Held => ("◌", k.c.text_muted),
            Kind::Done => ("✓", k.c.success.fg),
        };
        text(glyph).font(k.ty.ui).color(colour).label(self.word())
    }
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// The time of its newest step: when a park or a run began, or a merge happened.
fn latest(d: &Detail) -> Option<i64> {
    d.phases
        .iter()
        .rev()
        .find_map(|p| p.steps.iter().rev().find_map(|s| s.at))
        .or_else(|| d.steps.iter().rev().find_map(|s| s.at))
}

/// The status block's sentence and its quiet second line.
/// The status block's sentence, then its quiet second part: Markdown text (a park's or wait's
/// reason, drawn on its own) and plain words after it.
fn status(d: &Detail, taker: &str) -> (String, Option<String>, Option<String>) {
    let position = d.position.clone().unwrap_or_default();
    let since = latest(d).map(super::when);
    match Kind::of(d) {
        Kind::Parked => {
            let cause = position.strip_prefix("parked: ").unwrap_or(&position).trim_end_matches('.');
            let cause = if cause.is_empty() {
                d.park.as_ref().map(|p| p.step.clone()).unwrap_or_default()
            } else {
                cause.to_owned()
            };
            let reason = d.park.as_ref().map(|p| p.reason.trim().to_owned());
            let since = since.map(|s| format!("Since {s}."));
            (format!("Parked for {}: {cause}.", home::name(taker)), reason, since)
        }
        Kind::Running => {
            let on = d.host.as_deref().map(|h| format!(" on {h}")).unwrap_or_default();
            (format!("{}{on}", capital(&position)), None, since.map(|s| format!("Started {s}")))
        }
        Kind::Done => {
            let rounds = d.review.as_ref().map_or(d.rounds, |r| r.round.max(d.rounds));
            let at = d.closed_at.or_else(|| latest(d)).map(super::when);
            let plural = if rounds == 1 { "" } else { "s" };
            let when = at.map(|a| format!(" {a}")).unwrap_or_default();
            (format!("Merged{when} after {rounds} review round{plural}."), None, None)
        }
        Kind::Ready | Kind::Blocked | Kind::Held => {
            let words = if position.is_empty() { Kind::of(d).word().to_owned() } else { capital(&position) };
            (words, d.waiting.as_ref().map(|w| w.reason.clone()), None)
        }
    }
}

pub fn view(t: &Ticket, k: &Kit, back: bool, device: &Device) -> El {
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
        Read::Failed => return page.child(note("Could not read the ticket", k).key("ticket-error")),
        Read::Missing => {
            return page.child(note(format!("No ticket {}", t.id), k).key("ticket-missing"));
        }
    };
    let at = t.at;
    let head = head(t, d, at, k);
    let body = sections(t, d, at, k);
    if device.pane[0] >= super::WIDE {
        let main = col()
            .w_full()
            .max_w(680.0)
            .px(24.0)
            .pb(24.0)
            .gap(16.0)
            .child(head)
            .child(body);
        let rail = col()
            .key("ticket-rail")
            .w(240.0)
            .h_full()
            .px(16.0)
            .py(8.0)
            .gap(12.0)
            .border_sides([0.0, 0.0, 0.0, 1.0], k.c.border_muted)
            .scroll(ScrollSpec::default())
            .children(facts(t, d, false, k));
        let rail = super::card::follow_beside(rail, device);
        let scroller = super::card::follow(
            col()
                .key("ticket-main")
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .scroll(ScrollSpec::default())
                .child(main),
            device,
        );
        // The ticket is 680 points wide with its rail beside it, the two centred together, so the
        // rail stays by the text on a wide window (console-api.md, "The Mac's shell, from 900px").
        let pair = row()
            .w_full()
            .max_w(680.0 + 240.0)
            .h_full()
            .child(scroller)
            .child(rail);
        page.children(super::card::on(device).then(|| super::card::rule(device, k))).child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .justify_center()
                .child(pair),
        )
    } else {
        let panel = col()
            .key("ticket-facts")
            .w_full()
            .padding(12.0)
            .gap(8.0)
            .radius(8.0)
            .fill(k.c.bg_deep)
            .children(facts(t, d, true, k));
        let main = col()
            .w_full()
            .px(16.0)
            .pb(24.0)
            .gap(16.0)
            .child(head)
            .child(panel)
            .child(body);
        page.children(super::card::on(device).then(|| super::card::rule(device, k))).child(super::card::follow(
            col()
                .key("ticket-main")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(main),
            device,
        ))
    }
}

fn head(t: &Ticket, d: &Detail, at: u64, k: &Kit) -> El {
    // 24 point type at 1.2 times its size: body_medium's 21 kept from a 14 point style packs the
    // lines of a wrapped title into 0.875 of the font size.
    let title = TextStyle { size: 24.0, weight: 650.0, ..k.ty.body_medium }.lh(24.0 * 1.2);
    let mut out = col()
        .w_full()
        .gap(12.0)
        .child(text(d.title.clone()).font(title).color(k.c.text_base).wrap().key("ticket-title"));
    if let Some(s) = &d.summary {
        out = out.child(text(s.clone()).font(k.ty.body).color(k.c.text_muted).wrap().key("ticket-summary"));
    }
    let kind = Kind::of(d);
    let (sentence, second, after) = status(d, &t.taker);
    let mut words = col()
        .grow(1.0)
        .min_w(120.0)
        .gap(2.0)
        .child(text(sentence).font(k.ty.ui_medium).color(k.c.text_base).wrap().key("ticket-status"));
    if let Some(s) = second {
        let quiet = MarkdownStyle::from_kit(k).body_font(k.ty.small).text(k.c.text_muted);
        let s = links::drawn(&links::link(&s, &known(t, d))).style(quiet).build(k);
        let s = crate::ui::theme::select_tree(s, k);
        words = words.child(el().key("ticket-since").w_full().min_w(0.0).child(s));
    }
    if let Some(a) = after {
        words = words.child(text(a).font(k.ty.small).color(k.c.text_muted).wrap().key("ticket-since-at"));
    }
    let mut block = row().key("ticket-block").w_full().flex_wrap().gap(10.0).padding(12.0).radius(8.0);
    block = block.child(kind.mark(k)).child(words);
    if kind == Kind::Parked {
        block = block
            .fill(k.c.warning.bg)
            .border_sides([0.0, 0.0, 0.0, 4.0], k.c.warning.fg)
            .child(
                row()
                    .w_full().flex_wrap().gap(6.0)
                    .child(
                        Button::new("Unpark")
                            .variant(ButtonVariant::Contrast)
                            .on_press(sheet(at, Which::Unpark))
                            .build(k)
                            .key("ticket-unpark"),
                    )
                    .child(
                        Button::new("Answer")
                            .variant(ButtonVariant::Neutral)
                            .on_press(answer(at))
                            .build(k)
                            .key("ticket-answer"),
                    )
                    .child(
                        super::icons::glyph(&super::icons::MORE, "More")
                            .on_press(toggle_more(at))
                            .build(k)
                            .key("ticket-more"),
                    ),
            );
    } else {
        block = block.border(1.0, k.c.border_muted);
    }
    out = out.child(block);
    if t.more && kind == Kind::Parked {
        out = out.child(
            row()
                .key("ticket-move")
                .w_full()
                .px(12.0)
                .py(8.0)
                .role("button")
                .label("Move to a role")
                .on_press(sheet(at, Which::Move))
                .child(text("Move to a role").font(k.ty.ui).color(k.c.text_base)),
        );
    }
    if let Some(l) = &t.line {
        out = out.child(text(l.clone()).font(k.ty.small).color(k.c.text_muted).wrap().key("ticket-line"));
    }
    out
}

/// A link that opens in the system's browser.
fn web(key: String, words: String, url: String, k: &Kit) -> El {
    text(words.clone())
        .font(k.ty.ui)
        .color(k.c.text_base)
        .role("link")
        .label(words)
        .on_press(move |_: &mut State, tx: &mut Tx| crate::platform::open_url(tx, &url))
        .key(key)
}

/// A milestone or a label: a link that opens Tickets with only it set, on the tab that holds
/// this ticket ("A filtered arrival", D-713-1).
fn filter(value: String, key: String, kind: Kind, k: &Kit) -> El {
    let milestone = key == "ticket-milestone";
    text(value.clone())
        .font(k.ty.ui)
        .color(k.c.text_base)
        .wrap()
        .role("link")
        .label(value.clone())
        .on_press(move |st: &mut State| {
            let filter = if milestone {
                tickets::Filter::Milestone(value.clone())
            } else {
                tickets::Filter::Label(value.clone())
            };
            tickets::arrive(st, filter, tickets::Tab::of(kind));
        })
        .key(key)
}

/// The facts in their order (State, Milestone, PR, Review, Cost, Labels, Threads, Filed), a
/// fact with no value left out; then the links to Changes and the issue. `panel` sets each
/// label beside its value, as the narrow page's tinted panel does.
fn facts(t: &Ticket, d: &Detail, panel: bool, k: &Kit) -> Vec<El> {
    let quiet = |s: String| text(s).font(k.ty.ui).color(k.c.text_base).wrap();
    let kind = Kind::of(d);
    let mut list: Vec<(&str, El)> = vec![(
        "State",
        row().gap(6.0).child(kind.mark(k)).child(quiet(kind.word().into())),
    )];
    if let Some(m) = d.milestone() {
        list.push(("Milestone", filter(m, "ticket-milestone".into(), kind, k)));
    }
    if let Some(pr) = d.pr {
        let fact = match &d.pr_url {
            Some(url) => web("ticket-pr".into(), format!("#{pr}"), url.clone(), k),
            None => quiet(format!("#{pr}")),
        };
        list.push(("PR", fact));
    }
    if let Some(r) = &d.review {
        let mut words = format!("Round {}", r.round.max(1));
        if !r.tier_words.is_empty() {
            words = format!("{}, {}", capital(&r.tier_words), words.to_lowercase());
        }
        if r.findings_open > 0 {
            words.push_str(&format!(", {} open", r.findings_open));
        }
        list.push(("Review", quiet(words)));
    }
    if let Some(s) = d.spend.as_ref().filter(|s| s.jobs > 0) {
        let words = if s.cost_jobs == 0 {
            format!("{} jobs, not recorded", s.jobs)
        } else {
            format!("${:.2} over {} jobs", s.cost_usd, s.cost_jobs)
        };
        list.push(("Cost", quiet(words)));
    }
    if !d.labels.is_empty() {
        let labels = d.labels.iter().map(|l| filter(l.clone(), format!("ticket-label-{l}"), kind, k));
        list.push(("Labels", col().gap(4.0).children(labels)));
    }
    if !d.threads.is_empty() {
        let mut threads = col().gap(4.0);
        for th in &d.threads {
            let (origin, topic, title) = (t.origin.clone(), th.topic as u64, th.title.clone());
            threads = threads.child(
                text(th.title.clone())
                    .font(k.ty.ui)
                    .color(k.c.text_base)
                    .wrap()
                    .role("link")
                    .label(th.title.clone())
                    .on_press(move |st: &mut State| {
                        super::places::route(st, topic, |st| thread::open(st, origin.clone(), topic, title.clone()))
                    })
                    .key(format!("ticket-thread-{}", th.topic)),
            );
        }
        list.push(("Threads", threads));
    }
    if !d.shelves.is_empty() {
        let shelves = d.shelves.iter().map(|s| quiet(s.title.clone()).key(format!("ticket-shelf-{}", s.work.as_deref().unwrap_or("general"))));
        list.push(("On the shelf", col().gap(4.0).children(shelves)));
    }
    if let Some(at) = d.filed_at() {
        list.push(("Filed", quiet(super::when(at))));
    }
    let mut out: Vec<El> = list
        .into_iter()
        .map(|(label, value)| {
            let label = text(label).font(k.ty.small).color(k.c.text_muted);
            if panel {
                row()
                    .w_full()
                    .flex_wrap()
                    .gap(12.0)
                    .child(label.min_w(96.0))
                    .child(value.grow(1.0).min_w(0.0))
            } else {
                col().w_full().gap(2.0).child(label).child(value)
            }
        })
        .collect();
    let mut links = Vec::new();
    if let Some(url) = &d.pr_url {
        links.push(web("ticket-changes".into(), "Changes".into(), format!("{url}/files"), k));
    }
    if let (Some(n), Some(url)) = (d.issue, &d.issue_url) {
        links.push(web("ticket-issue".into(), format!("Issue #{n}"), url.clone(), k));
    }
    if !links.is_empty() {
        out.push(row().gap(16.0).children(links));
    }
    out
}

/// A section: a hairline above, its heading with a quiet count, then its body.
fn section(key: &str, name: &str, count: Option<String>, k: &Kit) -> El {
    let mut top = row().w_full().gap(8.0).center_y().pt(12.0).child(
        text(name.to_owned()).font(k.ty.body_medium).color(k.c.text_base),
    );
    if let Some(c) = count {
        top = top.child(text(c).font(k.ty.small).color(k.c.text_muted).grow(1.0));
    }
    col()
        .key(key.to_owned())
        .w_full()
        .gap(8.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_muted)
        .child(top)
}

/// What a link in the page's Markdown may name: the roles and channels in its nav, and the
/// ticket's repo, read from its PR's link, for a bare `PR #<n>`.
fn known(t: &Ticket, d: &Detail) -> links::Known {
    let repo = d.pr_url.as_deref().and_then(|u| u.strip_prefix("https://github.com/")).and_then(|path| {
        let mut parts = path.split('/');
        let (owner, name) = (parts.next()?, parts.next()?);
        Some(format!("{owner}/{name}"))
    });
    links::Known::of(t.nav.as_ref(), repo.as_deref(), None)
}

/// Text written in Markdown, drawn as a post's body is (app.md, Tickets in the app).
fn prose(words: &str, known: &links::Known, k: &Kit) -> El {
    let drawn = links::drawn(&links::link(words, known)).build(k);
    let drawn = crate::ui::theme::select_tree(drawn, k);
    el().w_full().min_w(0.0).child(drawn)
}

/// Decision text: `prose`, in `ink`.
fn prose_in(words: &str, known: &links::Known, ink: Color, k: &Kit) -> El {
    let style = MarkdownStyle::from_kit(k).body_font(k.ty.ui).text(ink);
    let drawn = links::drawn(&links::link(words, known)).style(style).build(k);
    let drawn = crate::ui::theme::select_tree(drawn, k);
    el().w_full().min_w(0.0).child(drawn)
}

fn sections(t: &Ticket, d: &Detail, at: u64, k: &Kit) -> El {
    let mut out = col().w_full().gap(16.0);
    let known = known(t, d);
    let problem = d.problem.as_deref().or(d.intro.as_deref()).filter(|p| !p.is_empty());
    if let Some(p) = problem {
        let mut s = section("ticket-problem", "Problem", None, k).child(prose(p, &known, k));
        if let Some(a) = d.after.as_deref().filter(|a| !a.is_empty()) {
            s = s.child(text("After this").font(k.ty.small_medium).color(k.c.text_muted)).child(prose(a, &known, k));
        }
        out = out.child(s);
    }
    if !d.done_when.is_empty() {
        let ticked = Kind::of(d) == Kind::Done;
        let n = if ticked { d.done_when.len() } else { 0 };
        let mut s = section("ticket-done-when", "Done when", Some(format!("{n} of {}", d.done_when.len())), k);
        let who = confirmation(d);
        for (i, line) in d.done_when.iter().enumerate() {
            let mut mark = text(if ticked { "☑" } else { "☐" })
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .label(if ticked { "Done" } else { "Not done" })
                .key(format!("done-box-{i}"));
            if ticked {
                // Hover and focus show it; a screen reader reads it as the box's description.
                mark = mark.focusable(true).help(who.clone()).description(who.clone());
            }
            s = s.child(row().w_full().gap(8.0).child(mark).child(prose(line, &known, k).grow(1.0)));
        }
        out = out.child(s);
    }
    out = out.child(activity(t, d, at, k));
    if !d.decisions.is_empty() {
        let mut s = section("ticket-decisions", "Decisions", Some(d.decisions.len().to_string()), k);
        for dec in &d.decisions {
            let mut by = Vec::new();
            if let Some(r) = &dec.decided_by {
                by.push(format!("decided by {}", home::name(r)));
            }
            if let Some(r) = &dec.ratified_by {
                by.push(format!("ratified by {}", home::name(r)));
            }
            if let Some(r) = &dec.replaced_by {
                by.push(format!("replaced by {r}"));
            }
            let ink = if dec.replaced_by.is_some() { k.c.text_muted } else { k.c.text_base };
            s = s.child(
                col()
                    .key(format!("decision-{}", dec.id))
                    .w_full()
                    .gap(2.0)
                    .child(text(dec.id.clone()).font(k.ty.ui_medium).color(ink).wrap())
                    .child(prose_in(&dec.text, &known, ink, k))
                    .child(text(capital(&by.join(", "))).font(k.ty.small).color(k.c.text_muted).wrap()),
            );
        }
        out = out.child(s);
    }
    out = out.child(sessions(t, k));
    if let Some(s) = d.spend.as_ref().filter(|s| s.jobs > 0) {
        let words = if s.cost_jobs == 0 {
            format!("{} jobs ran. Their cost was not recorded.", s.jobs)
        } else {
            format!("{} jobs ran; ${:.2} recorded over {} of them.", s.jobs, s.cost_usd, s.cost_jobs)
        };
        out = out.child(section("ticket-spend", "Spend", None, k).child(text(words).font(k.ty.body).color(k.c.text_base).wrap()));
    }
    if !d.blocked_by.is_empty() || !d.blocks.is_empty() {
        out = out.child(blocks(d, k));
    }
    out
}

/// Who claimed a merged ticket and which review confirmed it, from what the read holds: the
/// claim step's source (else the host, as when yardd made the claim), the review's reviewers
/// and round.
fn confirmation(d: &Detail) -> String {
    let claim = d.phases.iter().flat_map(|p| &p.steps).find(|e| e.line().starts_with("Claimed"));
    let claimed = match (claim.filter(|e| !e.source.is_empty() && e.source != "yardd"), &d.host) {
        (Some(e), _) => Some(home::name(&e.source)),
        (None, Some(h)) => Some(h.clone()),
        (None, None) => None,
    };
    let confirmed = d.review.as_ref().map(|r| {
        let by = if r.reviewers.is_empty() { "a review".to_owned() } else { r.reviewers.join(", ") };
        format!("{by}, round {}", r.round.max(d.rounds).max(1))
    });
    match (claimed, confirmed) {
        (Some(c), Some(r)) => format!("Claimed by {c}. Confirmed by {r}."),
        (Some(c), None) => format!("Claimed by {c}. No review is recorded."),
        (None, Some(r)) => format!("Confirmed by {r}."),
        (None, None) => "Merged. The read records no claim and no review.".into(),
    }
}

/// The Blocks section (D-327-4): what the ticket waits on and what waits on it, each row its
/// state's mark, id and title, a closed one quiet, and pressing it opens that ticket.
fn blocks(d: &Detail, k: &Kit) -> El {
    let open = d.blocked_by.iter().chain(&d.blocks).filter(|e| e.is_open()).count();
    let mut s = section("ticket-blocks", "Blocks", Some(format!("{open} open")), k);
    for (name, key, edges) in [("Waits on", "waits", &d.blocked_by), ("Holds up", "holds", &d.blocks)] {
        if edges.is_empty() {
            continue;
        }
        s = s.child(text(name).font(k.ty.small_medium).color(k.c.text_muted));
        for e in edges {
            s = s.child(edge(e, key, k));
        }
    }
    s
}

fn edge(e: &Edge, group: &str, k: &Kit) -> El {
    let kind = Kind::of_word(e.state.as_deref());
    let ink = if e.is_open() { k.c.text_base } else { k.c.text_muted };
    let id = e.ticket.clone();
    row()
        .key(format!("edge-{group}-{}", e.ticket))
        .w_full()
        .gap(8.0)
        .py(4.0)
        .center_y()
        .role("button")
        .label(format!("{} {}", e.ticket, e.title))
        .on_press(move |st: &mut State| open(st, id.clone()))
        .child(kind.mark(k))
        .child(text(e.ticket.clone()).font(k.ty.ui).color(ink))
        .child(text(e.title.clone()).font(k.ty.ui).color(ink).wrap().grow(1.0).min_w(0.0))
}

/// Activity: the phases oldest first, each open as the page keeps it, with "Expand all". A read
/// with no phases shows its steps as one list, a failed step standing out.
fn activity(t: &Ticket, d: &Detail, at: u64, k: &Kit) -> El {
    let (steps, failures) = if d.phases.is_empty() {
        (d.steps.len(), d.steps.iter().filter(|s| s.state == "bad").count())
    } else {
        (d.phases.iter().map(|p| p.steps.len()).sum(), d.phases.iter().map(Phase::failures).sum())
    };
    let plural = |n: usize, w: &str| if n == 1 { format!("{n} {w}") } else { format!("{n} {w}s") };
    let count = format!("{}, {}", plural(steps, "step"), plural(failures, "failure"));
    let mut s = section("ticket-activity", "Activity", Some(count), k);
    if d.phases.is_empty() {
        for step in &d.steps {
            s = s.child(line(step.at, step.text.clone(), step.state == "bad", k));
        }
        return s;
    }
    if t.open.iter().any(|o| !o) {
        s = s.child(
            row().child(
                Button::new("Expand all")
                    .variant(ButtonVariant::Ghost)
                    .on_press(expand_all(at))
                    .build(k)
                    .key("ticket-expand"),
            ),
        );
    }
    for (i, p) in d.phases.iter().enumerate() {
        let open = t.open.get(i).copied().unwrap_or(false);
        let (glyph, ink) = match p.state.as_str() {
            "now" => ("◉", k.c.text_base),
            "parked" => ("●", k.c.warning.fg),
            _ => ("✓", k.c.text_muted),
        };
        let span = match (p.from, p.to) {
            (Some(f), Some(t)) => format!("{} – {}", super::when(f), super::when(t)),
            (Some(f), None) => super::when(f),
            _ => String::new(),
        };
        s = s.child(
            row()
                .key(format!("phase-{i}"))
                .w_full()
                .gap(8.0)
                .py(4.0)
                .center_y()
                .role("button")
                .label(p.name.clone())
                .on_press(toggle_phase(at, i))
                .child(text(glyph).font(k.ty.ui).color(ink).label(p.state.clone()))
                .child(text(p.name.clone()).font(k.ty.ui_medium).color(k.c.text_base))
                .child(
                    text(p.outcome.clone().unwrap_or_default())
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                )
                .child(text(span).font(k.ty.small).color(k.c.text_faint).wrap().min_w(0.0))
                .child(text(if open { "▾" } else { "▸" }).font(k.ty.ui).color(k.c.text_faint).a11y_hidden()),
        );
        if open {
            let mut steps = col().key(format!("phase-{i}-steps")).w_full().pl(24.0).gap(4.0);
            for (j, e) in p.steps.iter().enumerate() {
                steps = steps.child(step(e, t.nav.as_ref(), format!("{i}-{j}"), k));
            }
            s = s.child(steps);
        }
    }
    s
}

/// A step's line: its time, then its words in the text colour when `loud`, else quiet.
fn line(at: Option<i64>, words: String, loud: bool, k: &Kit) -> El {
    let ink = if loud { k.c.text_base } else { k.c.text_muted };
    let mut r = row().w_full().gap(8.0);
    if let Some(a) = at {
        r = r.child(text(super::when(a)).font(k.ty.small).color(k.c.text_faint));
    }
    r.child(text(words).font(k.ty.ui).color(ink).wrap().grow(1.0).min_w(0.0))
}

/// One step of a phase (console-api.md, "A step"): a routine one quiet; a failure in the text
/// colour with a link to its log; a park in the text colour; a review finding as a card of its
/// severity, file, text and resolution; a role's action with the role's mark and its reason.
fn step(e: &Entry, nav: Option<&Nav>, key: String, k: &Kit) -> El {
    match e.stand() {
        None => line(e.at, e.line(), e.running(), k),
        Some(Stand::Park) => line(e.at, e.line(), true, k),
        Some(Stand::Failure) => {
            let mut r = line(e.at, e.line(), true, k);
            if let Some(run) = e.run {
                r = r.child(
                    text("Log")
                        .font(k.ty.ui)
                        .color(k.c.text_base)
                        .role("link")
                        .label(format!("Log of session {run}"))
                        .on_press(move |st: &mut State| super::session::open(st, run, None))
                        .key(format!("step-log-{key}")),
                );
            }
            r.key(format!("step-{key}"))
        }
        Some(Stand::Finding) => {
            let card = e.finding.clone().unwrap_or(client::Card {
                severity: None,
                file: None,
                text: e.line(),
                resolution: None,
            });
            let mut head = row().w_full().gap(8.0);
            if let Some(sev) = &card.severity {
                head = head.child(text(capital(sev)).font(k.ty.ui_medium).color(k.c.text_base));
            }
            if let Some(file) = &card.file {
                head = head.child(text(file.clone()).font(k.ty.small).color(k.c.text_muted).wrap().grow(1.0).min_w(0.0));
            }
            let resolved = card.resolution.as_deref().filter(|r| !r.is_empty());
            col()
                .key(format!("step-{key}"))
                .w_full()
                .gap(4.0)
                .padding(8.0)
                .radius(6.0)
                .border(1.0, k.c.border_muted)
                .child(head)
                .child(text(card.text).font(k.ty.ui).color(k.c.text_base).wrap())
                .child(
                    text(resolved.map_or("Open".to_owned(), |r| format!("Resolved: {r}")))
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .wrap(),
                )
        }
        Some(Stand::Action) => {
            let mut words = col().grow(1.0).min_w(0.0).gap(2.0).child(
                text(format!("{}: {}", home::name(&e.source), e.line()))
                    .font(k.ty.ui)
                    .color(k.c.text_base)
                    .wrap(),
            );
            if let Some(why) = e.reason.as_deref().filter(|r| !r.is_empty()) {
                words = words.child(text(why.to_owned()).font(k.ty.small).color(k.c.text_muted).wrap());
            }
            let mut r = row().key(format!("step-{key}")).w_full().gap(8.0);
            if let Some(a) = e.at {
                r = r.child(text(super::when(a)).font(k.ty.small).color(k.c.text_faint));
            }
            r.child(channel::mark_of(nav, &e.source, 16.0, k)).child(words)
        }
    }
}

/// The Sessions card (console-api.md, Sessions; D-327-1 (4)): a row per run, each opening the
/// run's page.
fn sessions(t: &Ticket, k: &Kit) -> El {
    let runs = t.runs.as_deref().unwrap_or_default();
    let mut s = section("ticket-sessions", "Sessions", Some(runs.len().to_string()), k);
    if t.runs.is_none() {
        return s.child(text("Could not read the sessions").font(k.ty.ui).color(k.c.text_muted));
    }
    if runs.is_empty() {
        return s.child(text("No sessions yet.").font(k.ty.ui).color(k.c.text_muted));
    }
    for r in runs {
        let mut name = capital(&r.kind);
        if r.side.as_deref() == Some("review") {
            name.push_str(" review");
        }
        let mut detail = Vec::new();
        if let Some(m) = &r.model {
            detail.push(m.clone());
        }
        if let Some(a) = r.started_at {
            detail.push(super::when(a));
        }
        detail.push(match r.ended_at {
            Some(at) => format!("ended {}", super::when(at)),
            None => "running".into(),
        });
        detail.push(format!("{} events", r.events));
        let run = r.id;
        s = s.child(
            row()
                .key(format!("session-{}", r.id))
                .w_full()
                .gap(8.0)
                .py(6.0)
                .center_y()
                .role("button")
                .label(name.clone())
                .on_press(move |st: &mut State| super::session::open(st, run, None))
                .child(text(name).font(k.ty.ui).color(k.c.text_base))
                .child(
                    text(detail.join(" · "))
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(super::icons::mark(&super::icons::OPENS, super::icons::GLYPH, k.c.text_faint)),
        );
    }
    s
}

#[cfg(test)]
#[path = "ticket_tests.rs"]
mod tests;
