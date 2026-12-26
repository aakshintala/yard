//! Inbox (console-api.md, Screens, Inbox): its head "Inbox" with "<n> need you, <m> unread", then
//! Needs you, every thread the owner owes, one row each as on Home's card (Amendment D-297-1,
//! option A), and Unread, every other unread thread from `GET /api/inbox`: its latest writer,
//! post, place and time, separated by dividers; a press opens the thread
//! (D-1019-1). "<n> more" opens it on iPhone, and on the Mac it is the main column until a place
//! is picked. Above its rows, each answer a role recorded in the owner's name that waits to be
//! confirmed is its confirm card (`answers.rs`; t-1450).
//!
//! An alert's or a question's row is dismissed by a swipe left in one motion, a touch's or the Mac trackpad's two
//! fingers, committing as swipe-to-reply does (`post_actions::swipe_commits`, D-1145-1), or
//! several at once in Select (app.md, Needs you; D-843-1). Each sends one write naming every
//! topic, so all go or none do; each row it took shows "Dismissed" for a second, then leaves.
//! On the Mac such a row also shows an × at its trailing edge while the pointer is over it or
//! keyboard focus is in it, as Notification Center does; a click sends the same write (t-1159).
//! Select draws none: a click on a row there chooses it.

mod read_all;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use rune::{El, GesturePhase, ScrollPos, ScrollSpec, Tx, WheelEvent, col, el, row, text};
use rune_kit::{
    Button, ButtonVariant, Kit, SwipeAction, SwipeEvent, SwipeRow, SwipeSide, SwipeState,
};

use super::card;
use super::display_names;
use super::home::{self, Home, Read};
use super::owner_cards::{self, Land};
use super::post_actions::{SWIPE_COMMIT, swipe_commit, swipe_commits, swipe_haptic};
use super::thread::menu::RowThread;
use super::{Device, Fit, Screen, State, answers};
use crate::client::inbox::Unread;
use crate::client::nav::Nav;
use crate::client::needs_you::Owed;
use crate::client::system::Recorded;

/// How long a dismissed row shows "Dismissed" before it leaves.
const SHOWN: f64 = 1.0;

pub struct Needs {
    pub owed: Vec<Owed>,
    /// The recorded answers that wait to be confirmed.
    pub recorded: Vec<Recorded>,
    /// `GET /api/inbox`'s unread threads, as Home last read them.
    /// `None` while no read of it has landed: unknown, not empty.
    pub unread: Option<Vec<Unread>>,
    pub(super) unread_pending: bool,
    /// The nav read with them: the marks and the channels' names.
    nav: Nav,
    pull: Rc<Cell<f32>>,
    pull_armed: bool,
    pull_busy: bool,
    /// Its swipe, Select and their writes.
    pub(super) dismiss: Dismissing,
}

impl Needs {
    pub fn new(owed: Vec<Owed>, nav: Nav) -> Needs {
        let dismiss = Dismissing::default();
        Needs {
            owed,
            recorded: Vec::new(),
            unread: None,
            unread_pending: false,
            nav,
            pull: Rc::default(),
            pull_armed: true,
            pull_busy: false,
            dismiss,
        }
    }

    pub fn with_unread(mut self, unread: Vec<Unread>) -> Needs {
        self.unread = Some(unread);
        self
    }
}

/// The writes of Needs you's Dismiss, kept in `State` so they outlive the screen that sent
/// them: leaving Needs you and opening it again finds the write still out, and its answer lands.
/// Each screen draws its own copy of them (`Dismissing::writes`), made by [`sync`].
#[derive(Default, Clone, PartialEq)]
pub struct Writes {
    /// The topics whose write is out, and whether Select's bar sent it.
    sending: Vec<u64>,
    batch: bool,
    /// Rows yardd dismissed, each drawn as "Dismissed" until the clock passes its time.
    shown: Vec<(u64, f64)>,
    /// Rows that have left, until a read no longer holds them.
    left: Vec<u64>,
    /// Each swiped row's refusal, under its title until the next action on that row.
    row_lines: Vec<(u64, String)>,
    /// The rows of a write out, showing "Dismissed" or chosen in Select, as drawn when sent, with
    /// their place in the list: a read that lands in between no longer holds them, and they stay
    /// until none of those is true.
    held: Vec<(usize, Owed)>,
    /// Mark all read's write is out.
    reading_all: bool,
    /// Its refusal, under the Unread heading until the next press.
    read_all_line: Option<String>,
}

/// Needs you's Dismiss on one screen: the row swiped open, Select's chosen rows and bar, and the
/// writes as they were at the last [`sync`].
#[derive(Default)]
pub struct Dismissing {
    /// Select is on: circles on the alerts' rows, and the bar with "Dismiss <n>".
    selecting: bool,
    chosen: Vec<u64>,
    /// Select's refusal, over the bar's buttons.
    bar_line: Option<String>,
    /// The row swiped open.
    swipe: SwipeState<u64>,
    /// The trackpad's sideways gesture over a row.
    wheel: Option<Wheel>,
    writes: Writes,
    /// What the owner is doing with the confirm cards, as at the last [`sync`].
    confirms: answers::Cards,
}

/// A trackpad's two fingers moving sideways over a row.
#[derive(Clone, Copy)]
struct Wheel {
    row: u64,
    /// Points moved, negative to the left.
    moved: f32,
    /// Points moved up or down, whichever way.
    down: f32,
    /// When its last event came, and the speed it moved at then, in points a second.
    at: f64,
    speed: f32,
}

/// Poll Inbox's gesture and mirror the busy state of Home's combined read.
pub(super) fn pulled(st: &mut State) -> bool {
    let busy = home::pull_busy(st);
    let Some(n) = st.screens.iter_mut().find_map(|(_, s)| match s {
        Screen::Needs(n) => Some(n),
        _ => None,
    }) else {
        return false;
    };
    let changed = std::mem::replace(&mut n.pull_busy, busy) != busy;
    let pull = super::pull::pulled(n.pull.get(), &mut n.pull_armed);
    if pull && home::pull_inbox_read(st) {
        if let Screen::Needs(n) = st.top_mut() {
            n.pull_busy = true;
        }
        return true;
    }
    changed
}

/// Gives every Needs you drawn the writes and the confirm cards' state `State` holds.
pub(super) fn sync(st: &mut State) {
    let writes = &st.dismissals;
    let confirms = &st.confirms;
    for (_, s) in &mut st.screens {
        let d = match s {
            Screen::Needs(n) => &mut n.dismiss,
            Screen::Home(h) => &mut h.dismiss,
            _ => continue,
        };
        if d.writes != *writes {
            d.writes = writes.clone();
        }
        if d.confirms != *confirms {
            d.confirms = confirms.clone();
        }
    }
}

/// Home's read has landed: an open Needs you list shows it, and forgets the rows that left.
pub(super) fn land(
    st: &mut State,
    owed: &[Owed],
    recorded: &[Recorded],
    unread: Option<&[Unread]>,
    nav: &Nav,
    unread_pending: bool,
) {
    let held = |id: &u64| owed.iter().any(|t| t.id == *id);
    st.dismissals.left.retain(held);
    let sending = st.dismissals.sending.clone();
    for (_, s) in &mut st.screens {
        let d = match s {
            Screen::Needs(n) => {
                n.owed = owed.to_vec();
                n.recorded = recorded.to_vec();
                n.unread = unread.map(<[Unread]>::to_vec);
                n.unread_pending = unread_pending;
                n.nav = nav.clone();
                &mut n.dismiss
            }
            Screen::Home(h) => &mut h.dismiss,
            _ => continue,
        };
        d.chosen.retain(|id| held(id) || sending.contains(id));
    }
    sync(st);
}

/// A confirm card's write was taken: the card leaves every list at once, ahead of the read.
pub(super) fn answered(st: &mut State, decision: &str) {
    for (_, s) in &mut st.screens {
        match s {
            Screen::Needs(n) => n.recorded.retain(|a| a.decision != decision),
            Screen::Home(Home {
                read: Read::Ready(lists),
                ..
            }) => {
                if let Some(n) = &mut lists.needs {
                    n.recorded_answers.retain(|a| a.decision != decision);
                }
            }
            _ => {}
        }
    }
}

/// The id of Needs you's screen: the open Needs you screen, else Home, whose read the Mac's main
/// column draws it from.
fn dismissing_id(st: &State) -> Option<u64> {
    let open = st.nav.entries().to_vec();
    let needs = st
        .screens
        .iter()
        .any(|(i, s)| open.contains(i) && matches!(s, Screen::Needs(_)));
    st.screens.iter().find_map(|(i, s)| match s {
        Screen::Needs(_) if open.contains(i) => Some(*i),
        Screen::Home(_) if !needs => Some(*i),
        _ => None,
    })
}

/// The list screen `id` draws.
fn owed_on(st: &State, id: u64) -> Vec<Owed> {
    st.screens
        .iter()
        .find_map(|(i, s)| match s {
            Screen::Needs(n) if *i == id => Some(n.owed.clone()),
            Screen::Home(h) if *i == id => match &h.read {
                Read::Ready(l) => l.needs.as_ref().map(|n| n.topics.clone()),
                _ => None,
            },
            _ => None,
        })
        .unwrap_or_default()
}

/// Needs you's state on screen `id`.
fn dismissing_at(st: &mut State, id: u64) -> Option<&mut Dismissing> {
    st.screens.iter_mut().find_map(|(i, s)| match s {
        Screen::Needs(n) if *i == id => Some(&mut n.dismiss),
        Screen::Home(h) if *i == id => Some(&mut h.dismiss),
        _ => None,
    })
}

fn dismissing(st: &mut State) -> Option<&mut Dismissing> {
    dismissing_id(st).and_then(|id| dismissing_at(st, id))
}

/// The swipe of the Needs you drawn, or a spare one while none is.
fn swipe(st: &mut State) -> &mut SwipeState<u64> {
    let at = dismissing_id(st).and_then(|id| st.screens.iter().position(|(i, _)| *i == id));
    match at.map(|n| &mut st.screens[n].1) {
        Some(Screen::Needs(n)) => &mut n.dismiss.swipe,
        Some(Screen::Home(h)) => &mut h.dismiss.swipe,
        _ => &mut st.spare_swipe,
    }
}

/// Dismisses `topics` in one write. Each row shows "Dismissing…" while it is out (on the bar
/// when Select sent it), "Dismissed" once yardd takes it, or the refusal. The write and its
/// answer are `State`'s, so the answer lands whichever Needs you is drawn by then.
fn dismiss(st: &mut State, topics: Vec<u64>, batch: bool) {
    let Some(screen) = dismissing_id(st) else {
        return;
    };
    if topics.is_empty() || !idle(st) {
        return;
    }
    let owed = owed_on(st, screen);
    let w = &mut st.dismissals;
    let on_screen = drawn(&owed, &w.held);
    w.sending = topics.clone();
    w.batch = batch;
    w.row_lines.retain(|(id, _)| !topics.contains(id));
    for (at, t) in on_screen.into_iter().enumerate() {
        if topics.contains(&t.id) && !w.held.iter().any(|(_, h)| h.id == t.id) {
            w.held.push((at, t));
        }
    }
    if let Some(d) = dismissing_at(st, screen) {
        d.bar_line = None;
    }
    let land: Land = Arc::new(move |st, answer| {
        let until = st.clock + SHOWN;
        let w = &mut st.dismissals;
        let sent = std::mem::take(&mut w.sending);
        match answer {
            Ok(_) => {
                w.shown.extend(sent.iter().map(|id| (*id, until)));
                for (_, s) in &mut st.screens {
                    if let Screen::Needs(Needs { dismiss: d, .. })
                    | Screen::Home(Home { dismiss: d, .. }) = s
                    {
                        d.chosen.retain(|id| !sent.contains(id));
                    }
                }
            }
            // Select's bar is gone with its screen: its rows read "Dismiss" again.
            Err(e) if w.batch => {
                if let Some(d) = dismissing_at(st, screen) {
                    d.bar_line = Some(e.line());
                }
            }
            Err(e) => w.row_lines.extend(sent.first().map(|id| (*id, e.line()))),
        }
        sync(st);
    });
    sync(st);
    owner_cards::send(st, topics, land, false);
}

/// Each frame: a row whose second of "Dismissed" is over leaves, Select ends once none is left
/// showing, and Home reads again so the list follows yardd.
pub(super) fn tick(st: &mut State, now: f64, tx: &mut Tx) -> bool {
    let chosen: Vec<u64> = st
        .screens
        .iter()
        .flat_map(|(_, s)| match s {
            Screen::Needs(n) => n.dismiss.chosen.clone(),
            Screen::Home(h) => h.dismiss.chosen.clone(),
            _ => Vec::new(),
        })
        .collect();
    let w = &mut st.dismissals;
    let before = w.shown.len();
    let (over, on): (Vec<_>, Vec<_>) = std::mem::take(&mut w.shown)
        .into_iter()
        .partition(|(_, at)| *at <= now);
    w.left.extend(over.iter().map(|(id, _)| *id));
    w.shown = on;
    let (sending, shown) = (&w.sending, &w.shown);
    w.held.retain(|(_, t)| {
        sending.contains(&t.id) || chosen.contains(&t.id) || shown.iter().any(|(s, _)| *s == t.id)
    });
    // The next row's second is still running when an earlier one ends.
    if let Some(at) = w.shown.iter().map(|(_, at)| *at).reduce(f64::min) {
        tx.wake_at(at);
    }
    let left = w.shown.len() != before;
    if left && w.shown.is_empty() && w.sending.is_empty() {
        for (_, s) in &mut st.screens {
            if let Screen::Needs(Needs { dismiss: d, .. }) | Screen::Home(Home { dismiss: d, .. }) =
                s
            {
                d.selecting = false;
                d.bar_line = None;
            }
        }
    }
    sync(st);
    if left {
        home::refresh(st);
    }
    left
}

/// No write is out.
fn idle(st: &State) -> bool {
    st.dismissals.sending.is_empty()
}

/// A write is out: Select's mode and its choice stay as they are until it answers, so a refusal
/// leaves the same rows to retry (D-843-1 (3)).
fn locked(d: &Dismissing) -> bool {
    !d.writes.sending.is_empty()
}

fn select(on: bool) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| {
        if !idle(st) {
            return;
        }
        let Some(d) = dismissing(st) else {
            return;
        };
        d.selecting = on;
        d.chosen.clear();
        d.bar_line = None;
        drop(d.swipe.close());
    }
}

fn choose(st: &mut State, id: u64) {
    if !idle(st) {
        return;
    }
    let Some(d) = dismissing(st) else {
        return;
    };
    match d.chosen.iter().position(|c| *c == id) {
        Some(n) => drop(d.chosen.remove(n)),
        None => d.chosen.push(id),
    }
}

/// The rows Select can choose: the alerts and questions that have not left or been dismissed.
fn choosable(owed: &[Owed], d: &Dismissing) -> Vec<u64> {
    drawn(owed, &d.writes.held)
        .iter()
        .filter(|t| t.dismissable() && !gone(d, t.id))
        .map(|t| t.id)
        .collect()
}

fn gone(d: &Dismissing, id: u64) -> bool {
    d.writes.left.contains(&id) || d.writes.shown.iter().any(|(s, _)| *s == id)
}

fn select_all(owed: Vec<u64>) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| {
        if !idle(st) {
            return;
        }
        if let Some(d) = dismissing(st) {
            d.chosen = owed.clone();
        }
    }
}

fn dismiss_chosen(st: &mut State) {
    let Some(chosen) = dismissing(st).map(|d| d.chosen.clone()) else {
        return;
    };
    dismiss(st, chosen, true);
}

/// A trackpad's two fingers moving sideways over row `id` (never a touch, whose swipe is the
/// row's own, nor a mouse wheel). As a finger's swipe does, moving left slides the row over its
/// Dismiss; the gesture commits only when it ends, by the same test (D-1145-1 (2)): past
/// `SWIPE_COMMIT` to the left, or a flick. Otherwise the row springs back with nothing sent.
fn wheel(st: &mut State, id: u64, ev: WheelEvent, tx: &mut Tx) -> bool {
    if ev.touch || ev.momentum || !ev.precise {
        return false;
    }
    let Some(d) = dismissing(st) else {
        return false;
    };
    let now = ev.time.unwrap_or(0.0);
    if ev.phase == GesturePhase::Ended {
        let Some(w) = d.wheel.take().filter(|w| w.row == id) else {
            return false;
        };
        drop(d.swipe.close_row(id));
        let level = w.moved.abs() >= 2.0 * w.down;
        // Fingers resting before they lift are no flick.
        let speed = if now - w.at <= 0.1 { -w.speed } else { 0.0 };
        let commit = level && !ev.cancelled && swipe_commits(-w.moved, speed);
        if commit && -w.moved < SWIPE_COMMIT {
            swipe_haptic(tx);
        }
        if commit {
            dismiss(st, vec![id], false);
        }
        return level && w.moved != 0.0;
    }
    // Every event of the gesture counts, the first too (a gesture may arrive as one movement), and
    // so does its vertical travel: as a finger's, it counts only while twice as wide as tall.
    let fresh = !matches!(d.wheel, Some(w) if w.row == id);
    let w = d.wheel.get_or_insert(Wheel {
        row: id,
        moved: 0.0,
        down: 0.0,
        at: now,
        speed: 0.0,
    });
    if fresh {
        *w = Wheel {
            row: id,
            moved: 0.0,
            down: 0.0,
            at: now,
            speed: 0.0,
        };
        // No span is known for a first event: take it as one frame's.
        w.speed = ev.dx * 60.0;
    } else if now > w.at {
        w.speed = ev.dx / (now - w.at) as f32;
        w.at = now;
    }
    let was = if w.moved.abs() >= 2.0 * w.down {
        -w.moved
    } else {
        0.0
    };
    w.moved += ev.dx;
    w.down += ev.dy.abs();
    let open = if w.moved.abs() >= 2.0 * w.down {
        -w.moved
    } else {
        0.0
    };
    drop(match open > 0.0 {
        true => d.swipe.step(SwipeEvent::Open {
            id,
            side: SwipeSide::Trailing,
            width: open,
        }),
        false => d.swipe.close_row(id),
    });
    if was < SWIPE_COMMIT && open >= SWIPE_COMMIT {
        swipe_haptic(tx);
    }
    open > 0.0
}

/// The tick of a chosen circle: Rune's white. On a dark page the theme's accent is light, so the
/// white is moved only as far as it must to read on that fill; a light page keeps Rune's white.
pub(crate) fn check_ink(k: &Kit) -> rune::Color {
    match k.c.page.luminance() < 0.5 {
        true => rune_kit::legible_on_all(k.c.white, &[k.c.text_accent], 4.5),
        false => k.c.white,
    }
}

/// Select's circle: empty, or filled with a tick when chosen.
fn circle(on: bool, k: &Kit) -> El {
    let c = el().w(22.0).h(22.0).radius(11.0).a11y_hidden();
    match on {
        true => c.fill(k.c.text_accent).center().child(super::icons::mark(
            &super::icons::CHECK,
            k.ty.small_medium.size,
            check_ink(k),
        )),
        false => c.border(1.5, k.c.text_faint),
    }
}

/// The Mac's × on alert row `id`: drawn only while the row is hovered or holds keyboard focus,
/// named and tooltipped "Dismiss", and sending the swipe's write (t-1159). It keeps its place
/// while hidden, so the row does not move when it shows.
fn dismiss_x(id: u64, d: &Dismissing, k: &Kit) -> El {
    super::icons::glyph_sized(&super::icons::CLOSE, "Dismiss", 14.0)
        .side(24.0)
        .disabled(locked(d))
        .on_press(move |st: &mut State| dismiss(st, vec![id], false))
        .build(k)
        .key(format!("dismiss-x-{id}"))
        .group_opacity(0.0, 1.0)
}

/// One row: as on Home's card, an alert's or question's with its swipe, and on the Mac (`mac`) its
/// hover ×; in Select, such a row with its circle and any other (a park) dimmed and inert (D-843-1 (4)); "Dismissed"
/// for its second once yardd took it.
fn entry(t: &Owed, nav: &Nav, d: &Dismissing, mac: bool, k: &Kit) -> Option<El> {
    let id = t.id;
    if d.writes.left.contains(&id) {
        return None;
    }
    if d.writes.shown.iter().any(|(s, _)| *s == id) {
        return Some(
            row()
                .key(format!("dismissed-{id}"))
                .w_full()
                .min_h(52.0)
                .px(16.0)
                .py(8.0)
                .center_y()
                .child(text("Dismissed").font(k.ty.ui).color(k.c.text_muted)),
        );
    }
    let plain = || row().w_full().px(16.0).py(8.0).gap(10.0).center_y();
    if d.selecting {
        if !t.dismissable() {
            let parts = home::owed_parts(t, nav, true, true, None, k);
            return Some(plain().key(format!("owed-{id}")).children(parts));
        }
        let on = d.chosen.contains(&id);
        let parts = home::owed_parts(t, nav, false, true, None, k);
        return Some(
            plain()
                .key(format!("select-{id}"))
                .role("check-box")
                .label(t.title.clone())
                .checked(on)
                .on_press(move |st: &mut State| choose(st, id))
                .child(circle(on, k))
                .children(parts),
        );
    }
    if !t.dismissable() {
        return Some(home::owed_entry(t, nav, None, k));
    }
    let line = match () {
        _ if d.writes.sending.contains(&id) => {
            Some(("Dismissing\u{2026}".to_owned(), k.c.text_faint))
        }
        _ => d
            .writes
            .row_lines
            .iter()
            .find(|(row, _)| *row == id)
            .map(|(_, why)| (why.clone(), k.c.danger.fg)),
    };
    let line = line.map(|(words, colour)| {
        text(words)
            .font(k.ty.small)
            .color(colour)
            .wrap()
            .w_full()
            .key(format!("row-line-{id}"))
    });
    Some(
        SwipeRow::new(
            format!("swipe-{id}"),
            id,
            &d.swipe,
            // The swipe left dismisses in one motion, as swipe-to-reply replies (D-1145-1); the
            // tray's Dismiss is what the row slides over, and its accessibility action.
            swipe_commit(
                {
                    let row = home::owed_entry(t, nav, line, k);
                    match mac {
                        true => row.child(dismiss_x(id, d, k)).hover_group(),
                        false => row,
                    }
                },
                id,
                SwipeSide::Trailing,
                swipe,
                move |st: &mut State, _: &mut Tx| dismiss(st, vec![id], false),
            ),
        )
        .trailing(
            SwipeAction::new("dismiss", "Dismiss")
                .danger()
                .disabled(locked(d))
                .on_trigger(move |st: &mut State| dismiss(st, vec![id], false)),
        )
        .trailing_full_swipe(false)
        .context_menu(false)
        .bind(swipe)
        .build(k)
        .on_wheel(move |st: &mut State, ev, tx: &mut Tx| wheel(st, id, ev, tx)),
    )
}

/// The rows to draw: the read's, and the ones a write took or Select chose that a read since no
/// longer holds, where they were, until their "Dismissed" is over.
fn drawn(owed: &[Owed], held: &[(usize, Owed)]) -> Vec<Owed> {
    let mut out = owed.to_vec();
    let mut gone: Vec<_> = held
        .iter()
        .filter(|(_, t)| !owed.iter().any(|o| o.id == t.id))
        .collect();
    gone.sort_by_key(|(at, _)| *at);
    for (at, t) in gone {
        out.insert((*at).min(out.len()), t.clone());
    }
    out
}

/// A section's heading: "Needs you" or "Unread".
fn heading(words: &str, key: &str, k: &Kit) -> El {
    text(words.to_owned())
        .font(k.ty.small_medium)
        .color(k.c.text_faint)
        .key(key.to_owned())
        .px(16.0)
        .pt(12.0)
        .pb(4.0)
}

/// The drawn rows a dismissal has not taken: those Unread is filtered against. A dismissed
/// thread a stale read still holds (home.rs keeps the last needs when a read fails) is listed
/// in Unread again, not dropped from both sections.
fn kept(drawn: &[Owed], d: &Dismissing) -> Vec<Owed> {
    drawn.iter().filter(|t| !gone(d, t.id)).cloned().collect()
}

/// The unread threads Unread lists: those of `GET /api/inbox` that are not among the Needs you
/// rows drawn. The two reads are separate and either may be the last one kept, so a thread in
/// both is listed once, in Needs you.
fn others<'a>(owed: &[Owed], unread: &'a [Unread]) -> Vec<&'a Unread> {
    unread
        .iter()
        .filter(|u| !owed.iter().any(|t| t.id == u.id))
        .collect()
}

/// The root's text at the device's own size: cut at two lines, and whole at a larger one, so
/// large text loses no words.
fn two_lines(t: El, k: &Kit) -> El {
    if super::text_size::larger_than_plain(k) {
        t.wrap()
    } else {
        t.max_lines(2)
    }
}

/// One unread thread's latest post, with its writer, place and time. The row keeps the
/// existing thread or Direct conversation action and accessible name (app.md, Inbox rows).
pub(super) fn unread_entry(u: &Unread, nav: &Nav, k: &Kit) -> El {
    latest_entry(u, nav, k, true, false, false)
}

/// The same row on Recent, which also lists read threads and threads needing the owner.
pub(super) fn latest_entry(
    u: &Unread,
    nav: &Nav,
    k: &Kit,
    unread: bool,
    needs_you: bool,
    show_sign: bool,
) -> El {
    type Open = dyn Fn(&mut State);
    let id = u.id;
    let (place, label, open): (String, String, Box<Open>) = match u.direct() {
        Some(role) => {
            let title = u
                .direct_thread
                .as_ref()
                .map_or_else(|| home::name(&role), |t| t.title.clone());
            let open: Box<Open> = if show_sign && u.direct_thread.is_none() {
                let post = u.last_id.unwrap_or(id);
                Box::new(move |st: &mut State| {
                    if let Some(origin) = home::origin(st) {
                        super::run(
                            st,
                            move |f| {
                                if let Ok(thread) = crate::client::thread::get(f, &origin, id) {
                                    let _ = crate::client::thread::seen(
                                        f,
                                        &origin,
                                        id,
                                        post,
                                        thread.mark,
                                    );
                                }
                            },
                            |_, _, _| {},
                        );
                    }
                    let place = super::channel::Place::Role(role.clone());
                    if st.width.get() < super::WIDE {
                        super::channel::open_at_over(st, place, post);
                    } else {
                        super::channel::open_at(st, place, post);
                    }
                })
            } else {
                home::open_direct(role, u.direct_thread.clone(), u.last_id)
            };
            ("Direct".to_owned(), title, open)
        }
        None => {
            let title = u.title.clone();
            let label = title.clone();
            let open = move |st: &mut State| {
                let Some(origin) = home::origin(st) else {
                    return;
                };
                super::thread::open(st, origin, id, title.clone())
            };
            let place = if !u.place.is_empty() && u.place != "General" && !u.place.starts_with('#')
            {
                "Direct".to_owned()
            } else {
                display_names::place(&u.place)
            };
            (place, label, Box::new(open))
        }
    };
    let press = home::press_row(format!("unread-{id}"), label, open)
        .items_start()
        .py(12.0);
    let menu = if show_sign && u.direct().is_some() && u.direct_thread.is_none() {
        Some((id, u.title.clone(), false))
    } else {
        unread_menu(u)
    };
    let press = match menu {
        Some((tid, title, inside)) => {
            let of = RowThread {
                inside,
                unread: if !show_sign || unread {
                    u.last_id
                } else {
                    None
                },
            };
            home::with_thread_menu(press, tid, title, of)
        }
        None => press,
    };
    let is_root = u.last_id == Some(id);
    let latest = if is_root && !u.root_text.trim().is_empty() && u.direct().is_none() {
        &u.root_text
    } else {
        &u.last.line
    };
    let reply = if let Some(thread) = &u.direct_thread {
        (u.last_id != Some(thread.id)).then_some(thread.title.as_str())
    } else if u.direct().is_none() && !is_root {
        Some(u.title.as_str())
    } else {
        None
    };
    let writer = if u.last.by == "owner" {
        "You".to_owned()
    } else {
        home::name(&u.last.by)
    };
    let place = if place == "Direct" {
        place
    } else {
        format!("in {place}")
    };
    let name_text = text(writer)
        .font(if unread { k.ty.ui_medium } else { k.ty.ui })
        .color(k.c.text_base);
    let place_text = text(place).font(k.ty.small).color(k.c.text_muted);
    let time = text(super::when(u.last_at))
        .font(k.ty.small)
        .color(k.c.text_faint)
        .shrink_by(0.0);
    // At the plain size, allocate the writer's natural width first and give the place only
    // what remains. At larger sizes the parts reflow by fit and long words can break.
    let header = if super::text_size::larger_than_plain(k) {
        row()
            .w_full()
            .min_w(0.0)
            .gap(4.0)
            .flex_wrap()
            .items_start()
            .child(name_text.max_w_full().shrink_by(0.0).wrap_anywhere())
            .child(place_text.max_w_full().shrink_by(0.0).wrap_anywhere())
            .child(time)
    } else {
        row()
            .w_full()
            .min_w(0.0)
            .gap(4.0)
            .child(name_text.min_w(0.0).shrink_by(1.0).truncate())
            .child(place_text.grow(1.0).flex_basis(0.0).min_w(0.0).truncate())
            .child(time)
    };
    press
        .children((unread && show_sign).then(|| {
            el().key(format!("recent-unread-{id}"))
                .w(6.0)
                .h(6.0)
                .radius(3.0)
                .fill(k.c.text_base)
                .label("Unread")
        }))
        .child(
            super::mark::view(
                nav.mark(&u.last.by),
                nav.picture(&u.last.by),
                &u.last.by,
                36.0,
                false,
                k,
            )
            .shrink_by(0.0)
            .a11y_hidden(),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(header)
                .children(needs_you.then(|| {
                    el().key(format!("recent-needs-you-{id}"))
                        .px(6.0)
                        .py(1.0)
                        .radius(4.0)
                        .fill(k.c.warning.bg)
                        .child(
                            text("needs you")
                                .font(k.ty.small_medium)
                                .color(k.c.warning.fg),
                        )
                }))
                .child(two_lines(
                    text(latest.clone())
                        .font(if unread && show_sign {
                            k.ty.ui_medium
                        } else {
                            k.ty.ui
                        })
                        .color(k.c.text_base),
                    k,
                ))
                .children(reply.map(|title| {
                    text(format!("Replying to: {title}"))
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .fit(k)
                }))
                .children(
                    super::about::words(u.ticket.as_deref(), u.ticket_title.as_deref())
                        .map(|words| super::about::quiet(format!("unread-about-{id}"), words, k)),
                ),
        )
}

/// The thread an Unread row's ⋯ acts on, its title and whether it is inside a Direct conversation.
/// A Direct conversation's own row has none.
fn unread_menu(u: &Unread) -> Option<(u64, String, bool)> {
    if u.direct().is_some() {
        u.direct_thread
            .as_ref()
            .map(|d| (d.id, d.title.clone(), true))
    } else {
        Some((u.id, u.title.clone(), false))
    }
}

fn quiet(words: &str, k: &Kit) -> El {
    text(words.to_owned())
        .font(k.ty.ui)
        .color(k.c.text_muted)
        .px(16.0)
        .py(8.0)
}

#[allow(clippy::too_many_arguments)]
fn list(
    owed: &[Owed],
    recorded: &[Recorded],
    unread: Option<&[Unread]>,
    unread_pending: bool,
    nav: &Nav,
    d: &Dismissing,
    mac: bool,
    k: &Kit,
    pull: Option<(Rc<Cell<f32>>, bool)>,
) -> El {
    let owed = &drawn(owed, &d.writes.held);
    // A list is at most 1000 points wide, centred (console-api.md, "The Mac's shell, from 900px").
    let mut rows = col()
        .w_full()
        .max_w(1000.0)
        .pb(16.0)
        .children(pull.as_ref().filter(|(_, busy)| *busy).map(|_| {
            row().w_full().justify_center().py(8.0).child(
                rune_kit::Spinner::new()
                    .size(18.0)
                    .color(k.c.text_muted)
                    .build(k)
                    .key("inbox-pull-spinner"),
            )
        }))
        .child(heading("Needs you", "inbox-needs", k));
    if !recorded.is_empty() {
        rows = rows.child(answers::waiting(&d.confirms, recorded, d.selecting, k));
    }
    if owed.is_empty() && recorded.is_empty() {
        rows = rows.child(quiet("Nothing needs you", k));
    }
    rows = rows.children(owed.iter().filter_map(|t| entry(t, nav, d, mac, k)));
    // Over every row the read held, whichever of them are drawn here.
    let through = unread.and_then(read_all::through);
    let unread = unread.map(|u| others(&kept(owed, d), u));
    let through = through.filter(|_| unread.as_ref().is_some_and(|u| !u.is_empty()));
    rows = rows.child(read_all::unread_heading(through, d, mac, k));
    let Some(unread) = unread else {
        // No read of it has landed: not "All read.", which would claim what is not known.
        return finish(
            rows.child(if unread_pending {
                quiet("Loading", k).key("unread-loading")
            } else {
                quiet("Unread could not be read.", k).key("unread-unknown")
            }),
            pull,
        );
    };

    if unread.is_empty() {
        rows = rows.child(quiet("All read.", k).key("all-read"));
    }
    let count = unread.len();
    finish(
        rows.children(unread.into_iter().enumerate().map(|(i, u)| {
            col()
                .child(unread_entry(u, nav, k))
                .children((i + 1 < count).then(|| {
                    el().pl(62.0).pr(16.0).child(
                        el().w_full()
                            .h(1.0)
                            .fill(k.c.border_muted)
                            .a11y_hidden()
                            .key(format!("unread-divider-{}", u.id)),
                    )
                }))
        })),
        pull,
    )
}

fn finish(rows: El, pull: Option<(Rc<Cell<f32>>, bool)>) -> El {
    let offset = pull.map(|(offset, _)| offset).unwrap_or_default();
    col()
        .key("needs-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .items_center()
        .scroll(ScrollSpec::default())
        .always_bounce_y(true)
        .on_scroll_offset(move |at: ScrollPos| offset.set(at.offset[1]))
        .child(rows)
}

/// Select's bar: "Select all" and "Dismiss <n>", with a refusal over them. On iPhone it is a
/// panel in the tab bar's place; on the Mac, a bar along the column's foot (D-843-1 (1)).
fn bar(owed: &[Owed], d: &Dismissing, phone: bool, k: &Kit) -> El {
    let all = choosable(owed, d);
    let n = d.chosen.iter().filter(|c| all.contains(c)).count();
    let busy = d.writes.batch && locked(d);
    let label = match n {
        _ if busy => "Dismissing\u{2026}".to_owned(),
        0 => "Dismiss".to_owned(),
        n => format!("Dismiss {n}"),
    };
    let buttons = row()
        .w_full()
        .gap(8.0)
        .flex_wrap()
        .center_y()
        .child(
            Button::new("Select all")
                .variant(ButtonVariant::Ghost)
                .disabled(locked(d))
                .on_press(select_all(all))
                .build(k)
                .key("select-all"),
        )
        .child(el().grow(1.0))
        .child(
            Button::new(label)
                .variant(ButtonVariant::Contrast)
                .disabled(n == 0 || busy)
                .on_press(dismiss_chosen)
                .build(k)
                .key("dismiss-chosen"),
        );
    let inner = col()
        .w_full()
        .gap(6.0)
        .children(d.bar_line.as_ref().map(|l| {
            text(l.clone())
                .font(k.ty.small)
                .color(k.c.danger.fg)
                .wrap()
                .w_full()
                .key("select-line")
        }))
        .child(buttons);
    match phone {
        true => col()
            .key("select-bar")
            .w_full()
            .px(12.0)
            .pt(4.0)
            .pb(10.0)
            .child(super::bar::panel(inner.px(12.0).py(6.0).radius(22.0), k)),
        false => col()
            .key("select-bar")
            .w_full()
            .fill(k.c.bg_base)
            .child(el().w_full().h(1.0).fill(k.c.border_muted))
            .child(inner.px(16.0).py(8.0)),
    }
}

/// iPhone's bar while Needs you selects, in the tab bar's place.
pub(super) fn phone_bar(st: &State, k: &Kit) -> Option<El> {
    let Screen::Needs(n) = st.top() else {
        return None;
    };
    (n.dismiss.selecting).then(|| bar(&n.owed, &n.dismiss, true, k))
}

/// Inbox's count: "<n> need you, <m> unread", where `n` is every entry Needs you draws and `m`
/// the unread threads not among them.
fn counted(
    owed: &[Owed],
    recorded: &[Recorded],
    unread: Option<&[Unread]>,
    nav: &Nav,
    d: &Dismissing,
) -> String {
    // The nav's count holds each record that waits; the cards drawn take their place.
    let listed = owed.len() + nav.pending_answers as usize;
    // What the nav counts beyond the rows listed (it also counts what else is owed) still needs
    // the owner.
    let beyond = (nav.needs_you as usize).saturating_sub(listed);
    let needs = owed.iter().filter(|t| !gone(d, t.id)).count() + recorded.len() + beyond;
    let need = if needs == 1 { "needs" } else { "need" };
    match unread {
        Some(u) => format!(
            "{needs} {need} you, {} unread",
            others(&kept(&drawn(owed, &d.writes.held), d), u).len()
        ),
        None => format!("{needs} {need} you"),
    }
}

/// Inbox's title and its count. In a card (the Mac from 900 points) the title is at 17 with the
/// count as the quiet line after it (console-api.md, "A card"); with none, the count sits under
/// the title as it always has.
fn words(counts: String, device: &Device, k: &Kit) -> El {
    let title = card::title("Inbox", device, k).key("inbox-title").fit(k);
    let Some(quiet) = card::quiet(counts.clone(), device, k) else {
        return col().grow(1.0).min_w(0.0).child(title).child(
            text(counts)
                .font(k.ty.small)
                .color(k.c.text_muted)
                .key("inbox-counts")
                .fit(k),
        );
    };
    // The count's box is the title's height, its line centred in it, so the two share a middle.
    let quiet = row()
        .self_stretch()
        .min_w(0.0)
        .center_y()
        .key("inbox-counts")
        .child(quiet);
    card::words(title, Some(quiet))
}

#[allow(clippy::too_many_arguments)]
fn screen(
    owed: &[Owed],
    recorded: &[Recorded],
    unread: Option<&[Unread]>,
    unread_pending: bool,
    nav: &Nav,
    d: &Dismissing,
    k: &Kit,
    back: bool,
    wide: bool,
    device: &Device,
    pull: Option<(Rc<Cell<f32>>, bool)>,
) -> El {
    let mut top = card::bar(device);
    if back {
        top = top.child(super::icons::back(k));
    }
    top = top.child(words(counted(owed, recorded, unread, nav, d), device, k));
    if d.selecting {
        top = top.child(
            Button::new("Done")
                .variant(ButtonVariant::Ghost)
                .disabled(locked(d))
                .on_press(select(false))
                .build(k)
                .key("needs-done"),
        );
    } else if !choosable(owed, d).is_empty() {
        top = top.child(
            Button::new("Select")
                .variant(ButtonVariant::Ghost)
                .disabled(locked(d))
                .on_press(select(true))
                .build(k)
                .key("needs-select"),
        );
    }
    // In a card the line under the header shows while the list is scrolled; with none, Inbox
    // has no line there, as before.
    col()
        .key("needs")
        .w_full()
        .h_full()
        .child(top)
        .children(card::on(device).then(|| card::rule(device, k)))
        // The card's clip is inside its hairline: a swipe's Dismiss at the list's edge keeps 1 in.
        .child(card::follow(
            list(
                owed,
                recorded,
                unread,
                unread_pending,
                nav,
                d,
                !device.phone,
                k,
                pull,
            )
            .pr(if card::on(device) { 1.0 } else { 0.0 }),
            device,
        ))
        .children((wide && d.selecting).then(|| bar(owed, d, false, k)))
}

pub fn view(n: &Needs, k: &Kit, back: bool, device: &Device) -> El {
    let wide = device.pane[0] >= super::WIDE;
    screen(
        &n.owed,
        &n.recorded,
        n.unread.as_deref(),
        n.unread_pending,
        &n.nav,
        &n.dismiss,
        k,
        back,
        wide,
        device,
        Some((Rc::clone(&n.pull), n.pull_busy)),
    )
}

/// The main column on the Mac before a place is picked: Needs you, from Home's read, in the
/// main card `device` carries. While the read is not in, or failed, the card still has its
/// header: the title and one quiet line saying so.
pub fn view_home(home: &Home, k: &Kit, device: &Device) -> El {
    match &home.read {
        Read::Ready(lists) => match &lists.needs {
            Some(n) => {
                let unread = lists.unread.as_deref();
                screen(
                    &n.topics,
                    &n.recorded_answers,
                    unread,
                    home.unread_pending,
                    &lists.nav,
                    &home.dismiss,
                    k,
                    false,
                    true,
                    device,
                    Some((Rc::clone(&home.inbox_pull), home.inbox_busy)),
                )
            }
            None if home.needs_pending => waiting(
                false,
                None,
                k,
                device,
                Some((Rc::clone(&home.inbox_pull), home.inbox_busy)),
            ),
            None => waiting(
                true,
                Some(home::needs_failed(k)),
                k,
                device,
                Some((Rc::clone(&home.inbox_pull), home.inbox_busy)),
            ),
        },
        Read::Loading => waiting(
            false,
            None,
            k,
            device,
            Some((Rc::clone(&home.inbox_pull), home.inbox_busy)),
        ),
        Read::Failed => waiting(
            true,
            None,
            k,
            device,
            Some((Rc::clone(&home.inbox_pull), home.inbox_busy)),
        ),
    }
}

/// Inbox's header with `Loading` or the failure as its quiet line, over `body`.
fn waiting(
    failed: bool,
    body: Option<El>,
    k: &Kit,
    device: &Device,
    pull: Option<(Rc<Cell<f32>>, bool)>,
) -> El {
    let title = card::title("Inbox", device, k).key("inbox-title").fit(k);
    let top = card::bar(device).child(card::words(title, card::waiting(failed, device, k)));
    let busy = pull.as_ref().is_some_and(|(_, busy)| *busy);
    let body = col()
        .children(busy.then(|| {
            row().w_full().justify_center().py(8.0).child(
                rune_kit::Spinner::new()
                    .size(18.0)
                    .color(k.c.text_muted)
                    .build(k)
                    .key("inbox-pull-spinner"),
            )
        }))
        .children(body);
    col()
        .key("needs")
        .w_full()
        .h_full()
        .child(top)
        .children(card::on(device).then(|| card::rule(device, k)))
        .child(card::follow(finish(body, pull), device))
}

#[cfg(test)]
#[path = "needs_tests.rs"]
mod tests;
