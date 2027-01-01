//! Recent's Needs you filter (console-api.md, Screens, Recent): the confirm cards on top, each
//! answer a role recorded in the owner's name that waits to be confirmed (`answers.rs`; t-1450),
//! then every thread the owner owes, longest wait first, drawn as a Recent row ([`latest_entry`],
//! which Recent's other filters draw too); a park keeps its own row.
//!
//! An alert's or a question's row is dismissed by a swipe left in one motion, a touch's or the Mac trackpad's two
//! fingers, committing as swipe-to-reply does (`post_actions::swipe_commits`, D-1145-1), or
//! several at once in Select (app.md, Needs you; D-843-1). Each sends one write naming every
//! topic, so all go or none do; each row it took shows "Dismissed" for a second, then leaves.
//! On the Mac such a row also shows an × at its trailing edge while the pointer is over it or
//! keyboard focus is in it, as Notification Center does; a click sends the same write (t-1159).
//! Select draws none: a click on a row there chooses it.

mod read_all;
pub(super) use read_all::{recent_control, through as read_through};

use std::sync::Arc;

use rune::{El, GesturePhase, Tx, WheelEvent, col, el, row, text};
use rune_kit::{
    Button, ButtonVariant, Kit, SwipeAction, SwipeEvent, SwipeRow, SwipeSide, SwipeState, TextRole,
};

use super::display_names;
use super::home::{self, Home, Read};
use super::owner_cards::{self, Land};
use super::post_actions::{SWIPE_COMMIT, swipe_commit, swipe_commits, swipe_haptic};
use super::thread::menu::RowThread;
use super::{Fit, Screen, State, answers};
use crate::client::inbox::Unread;
use crate::client::nav::Nav;
use crate::client::needs_you::Owed;
use crate::client::system::Recorded;

/// How long a dismissed row shows "Dismissed" before it leaves.
const SHOWN: f64 = 1.0;

/// The writes of Needs you's Dismiss, kept in `State` so they outlive the screen that sent
/// them: leaving Needs you and opening it again finds the write still out, and its answer lands.
/// Each screen draws its own copy of them (`Dismissing::writes`), made by [`sync`].
#[derive(Default, Clone, PartialEq)]
pub(crate) struct Writes {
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
pub(crate) struct Dismissing {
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

/// Gives every Needs you drawn the writes and the confirm cards' state `State` holds.
pub(super) fn sync(st: &mut State) {
    let writes = &st.dismissals;
    let confirms = &st.confirms;
    for (_, s) in &mut st.screens {
        let d = match s {
            Screen::Recent(r) => &mut r.dismiss,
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

/// Home's read has landed: forgets the rows that left. Recent takes the rows themselves
/// (`recent::sync_inbox`).
pub(super) fn land(st: &mut State, owed: &[Owed]) {
    let held = |id: &u64| owed.iter().any(|t| t.item() == *id);
    st.dismissals.left.retain(held);
    let sending = st.dismissals.sending.clone();
    for (_, s) in &mut st.screens {
        if let Screen::Recent(r) = s {
            r.dismiss
                .chosen
                .retain(|id| held(id) || sending.contains(id));
        }
    }
    sync(st);
}

/// A confirm card's write was taken: the card leaves every list at once, ahead of the read.
pub(super) fn answered(st: &mut State, decision: &str) {
    for (_, s) in &mut st.screens {
        match s {
            Screen::Recent(r) => r.recorded.retain(|a| a.decision != decision),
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

/// The id of the Recent screen open, whose Needs you filter dismisses.
fn dismissing_id(st: &State) -> Option<u64> {
    let open = st.nav.entries().to_vec();
    st.screens.iter().find_map(|(i, s)| match s {
        Screen::Recent(_) if open.contains(i) => Some(*i),
        _ => None,
    })
}

/// The list screen `id` draws.
fn owed_on(st: &State, id: u64) -> Vec<Owed> {
    st.screens
        .iter()
        .find_map(|(i, s)| match s {
            Screen::Recent(r) if *i == id => r.owed.clone(),
            _ => None,
        })
        .unwrap_or_default()
}

/// Needs you's state on screen `id`.
fn dismissing_at(st: &mut State, id: u64) -> Option<&mut Dismissing> {
    st.screens.iter_mut().find_map(|(i, s)| match s {
        Screen::Recent(r) if *i == id => Some(&mut r.dismiss),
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
        Some(Screen::Recent(r)) => &mut r.dismiss.swipe,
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
        if topics.contains(&t.item()) && !w.held.iter().any(|(_, h)| h.item() == t.item()) {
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
                    if let Screen::Recent(r) = s {
                        r.dismiss.chosen.retain(|id| !sent.contains(id));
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
            Screen::Recent(r) => r.dismiss.chosen.clone(),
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
        let id = t.item();
        sending.contains(&id) || chosen.contains(&id) || shown.iter().any(|(s, _)| *s == id)
    });
    // The next row's second is still running when an earlier one ends.
    if let Some(at) = w.shown.iter().map(|(_, at)| *at).reduce(f64::min) {
        tx.wake_at(at);
    }
    let left = w.shown.len() != before;
    if left && w.shown.is_empty() && w.sending.is_empty() {
        for (_, s) in &mut st.screens {
            if let Screen::Recent(r) = s {
                let d = &mut r.dismiss;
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
        .filter(|t| t.dismissable() && !gone(d, t.item()))
        .map(|t| t.item())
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

/// One row: a thread drawn as Recent's row where the Inbox's read holds it (`thread`), else and
/// for a park as on Home's card; an alert's or question's with its swipe, and on the Mac (`mac`)
/// its hover ×; in Select, such a row with its circle and any other (a park) dimmed and inert
/// (D-843-1 (4)); "Dismissed" for its second once yardd took it.
#[allow(clippy::too_many_arguments)]
fn entry(
    t: &Owed,
    thread: Option<&Unread>,
    nav: &Nav,
    d: &Dismissing,
    mac: bool,
    wide: bool,
    k: &Kit,
    now: i64,
) -> Option<El> {
    let id = t.item();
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
    // A thread the Inbox's read does not hold yet, or could not give, draws from its own entry. A
    // question inside a thread is drawn as itself: the thread's row may be there beside it.
    let whole = !t.park() && t.question.is_none();
    let thread = whole.then(|| thread.cloned().unwrap_or_else(|| t.thread()));
    let thread = thread.as_ref();
    // The row itself, with `line` under it.
    let drawn = |line: Option<El>| match thread {
        Some(u) => latest_entry(u, Some(nav), k, !u.read, true, wide, line, now),
        None => home::owed_entry(t, nav, line, k, now),
    };
    let plain = || row().w_full().px(16.0).py(8.0).gap(10.0).center_y();
    if d.selecting {
        if !t.dismissable() {
            let parts = home::owed_parts(t, nav, true, true, None, k, now);
            return Some(plain().key(format!("owed-{id}")).children(parts));
        }
        let on = d.chosen.contains(&id);
        let parts = match thread {
            Some(u) => latest_parts(u, Some(nav), k, !u.read, true, wide, None, now),
            None => home::owed_parts(t, nav, false, true, None, k, now).into(),
        };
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
        return Some(drawn(None));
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
                    let row = drawn(line);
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
        .filter(|(_, t)| !owed.iter().any(|o| o.item() == t.item()))
        .collect();
    gone.sort_by_key(|(at, _)| *at);
    for (at, t) in gone {
        out.insert((*at).min(out.len()), t.clone());
    }
    out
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

/// One thread's latest post, with its writer, place and time, as every filter of Recent draws
/// it. From 900 points (`wide`) it has 18 points above and below and 6 between its lines, else 12
/// and 2. `line` goes under it. The row keeps the thread or Direct conversation action and
/// accessible name (app.md, Recent rows).
#[allow(clippy::too_many_arguments)]
pub(super) fn latest_entry(
    u: &Unread,
    nav: Option<&Nav>,
    k: &Kit,
    unread: bool,
    needs_you: bool,
    wide: bool,
    line: Option<El>,
    now: i64,
) -> El {
    type Open = dyn Fn(&mut State);
    let id = u.id;
    let (label, open): (String, Box<Open>) = match u.direct() {
        Some(role) => {
            let title = u
                .direct_thread
                .as_ref()
                .map_or_else(|| home::name(&role), |t| t.title.clone());
            let open = home::open_direct(role, u.direct_thread.clone(), u.last_id);
            (title, open)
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
            (label, Box::new(open))
        }
    };
    let press = home::press_row(format!("unread-{id}"), label, open)
        .items_start()
        .py(if wide { 18.0 } else { 12.0 });
    let press = match unread_menu(u) {
        Some((tid, title, inside)) => {
            let of = RowThread {
                inside,
                unread: if unread { u.last_id } else { None },
            };
            home::with_thread_menu(press, tid, title, of)
        }
        None => press,
    };
    press.children(latest_parts(u, nav, k, unread, needs_you, wide, line, now))
}

/// What a row holds, left to right: the writer's picture, the unread dot at its left, and the
/// lines.
#[allow(clippy::too_many_arguments)]
fn latest_parts(
    u: &Unread,
    nav: Option<&Nav>,
    k: &Kit,
    unread: bool,
    needs_you: bool,
    wide: bool,
    line: Option<El>,
    now: i64,
) -> Vec<El> {
    let id = u.id;
    let place = if u.direct().is_some()
        || (!u.place.is_empty() && u.place != "General" && !u.place.starts_with('#'))
    {
        "Direct".to_owned()
    } else {
        format!("in {}", display_names::place(&u.place))
    };
    let gap = if wide { 6.0 } else { 2.0 };
    let is_root = u.last_id == Some(id);
    let markdown = if is_root && !u.root_text.trim().is_empty() && u.direct().is_none() {
        &u.root_text
    } else {
        &u.last.line
    };
    let activity = super::conversation::row_activity(&u.activity, &u.role_machines, now);
    let latest = super::row_text::line(activity.as_deref().unwrap_or(markdown));
    let link = k.role_color(TextRole::Link);
    let reply = if let Some(thread) = &u.direct_thread {
        (u.last_id != Some(thread.id)).then_some(thread.title.as_str())
    } else if u.direct().is_none() && !is_root {
        Some(u.title.as_str())
    } else {
        None
    };
    // No writer means an older server did not supply one; keep its preview unmuted.
    let unknown = u.last.by.is_empty();
    let writer = if u.last.by == "owner" {
        "You".to_owned()
    } else {
        home::name(&u.last.by)
    };
    let name_text = text(writer)
        .font(if unread { k.ty.ui_medium } else { k.ty.ui })
        .color(k.c.text_base);
    let place_text = text(place).font(k.ty.small).color(k.c.text_muted);
    let tag = needs_you.then(|| {
        el().key(format!("recent-needs-you-{id}"))
            .px(6.0)
            .py(1.0)
            .radius(4.0)
            .fill(k.c.warning.bg)
            .shrink_by(0.0)
            .child(
                text("needs you")
                    .font(k.ty.small_medium)
                    .color(k.c.warning.fg),
            )
    });
    let time = text(crate::time::row(u.last_at, now, super::local))
        .font(k.ty.small)
        .color(k.c.text_faint)
        .shrink_by(0.0);
    // At the plain size, allocate the writer's natural width first and give the place only
    // what remains, so the place is cut first and the time never. At larger sizes the parts
    // reflow by fit and long words can break.
    let header = row()
        .w_full()
        .min_w(0.0)
        .gap(4.0)
        .items_baseline()
        .key(format!("unread-head-{id}"));
    let header = if super::text_size::larger_than_plain(k) {
        header
            .flex_wrap()
            .child(name_text.max_w_full().shrink_by(0.0).wrap_anywhere())
            .child(place_text.max_w_full().shrink_by(0.0).wrap_anywhere())
            .children(tag)
            .child(time)
    } else {
        header
            .child(name_text.min_w(0.0).shrink_by(1.0).truncate())
            .child(place_text.grow(1.0).flex_basis(0.0).min_w(0.0).truncate())
            .children(tag)
            .child(time)
    };
    // The dot sits in the row's left margin, so it takes no room from the text.
    let picture = el()
        .shrink_by(0.0)
        .child(
            super::mark::view(
                nav.and_then(|n| n.mark(&u.last.by)),
                nav.and_then(|n| n.drawn(&u.last.by)),
                &u.last.by,
                36.0,
                false,
                k,
            )
            .a11y_hidden(),
        )
        .children(unread.then(|| {
            el().key(format!("recent-unread-{id}"))
                .w(8.0)
                .h(8.0)
                .radius(4.0)
                .fill(k.c.text_accent)
                .label("Unread")
                .pin(Some(-12.0), Some(14.0), None, None)
        }));
    let lines = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(gap)
        .child(header)
        .child(two_lines(
            text(latest.text.clone())
                .font(if activity.is_some() {
                    k.ty.small
                } else if unread {
                    k.ty.ui_medium
                } else {
                    k.ty.ui
                })
                .color(if activity.is_some() {
                    k.c.text_muted
                } else if unread || unknown {
                    k.c.text_base
                } else {
                    k.c.text_muted
                })
                .spans(latest.spans(link))
                .strikes(latest.strikes())
                .key(format!("unread-latest-{id}")),
            k,
        ))
        .children(reply.map(|title| {
            let line = super::row_text::line(&format!("Replying to: {title}"));
            text(line.text.clone())
                .font(k.ty.small)
                .color(k.c.text_muted)
                .spans(line.spans(link))
                .strikes(line.strikes())
                .fit(k)
        }))
        .children(
            super::about::words(u.ticket.as_deref(), u.ticket_title.as_deref())
                .map(|words| super::about::quiet(format!("unread-about-{id}"), words, k)),
        )
        .children(line);
    vec![picture, lines]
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

/// A line saying what a list has none of, or why it has none.
pub(super) fn quiet(words: &str, k: &Kit) -> El {
    text(words.to_owned())
        .font(k.ty.ui)
        .color(k.c.text_muted)
        .px(16.0)
        .py(12.0)
}

/// The rows of Needs you: the confirm cards, then the entries. `threads` gives an entry its
/// Recent row.
#[allow(clippy::too_many_arguments)]
pub(super) fn rows(
    owed: &[Owed],
    recorded: &[Recorded],
    threads: &[Unread],
    nav: &Nav,
    d: &Dismissing,
    mac: bool,
    wide: bool,
    k: &Kit,
    now: i64,
) -> Vec<El> {
    let owed = drawn(owed, &d.writes.held);
    let mut rows = Vec::new();
    if !recorded.is_empty() {
        rows.push(answers::waiting(&d.confirms, recorded, d.selecting, k));
    }
    let entries: Vec<El> = owed
        .iter()
        .filter_map(|t| {
            let thread = threads.iter().find(|u| u.id == t.id);
            entry(t, thread, nav, d, mac, wide, k, now)
        })
        .collect();
    // By what is drawn: a dismissed row the last read still holds is none.
    if entries.is_empty() && recorded.is_empty() {
        rows.push(quiet("Nothing needs you", k));
    }
    for (i, row) in entries.into_iter().enumerate() {
        if i > 0 {
            rows.push(super::recent::divider(k));
        }
        rows.push(row);
    }
    rows
}

/// The threads whose rows are on screen, in order and each once: not a park, nor a row a dismiss
/// took.
pub(super) fn threads(owed: &[Owed], d: &Dismissing) -> Vec<(u64, String)> {
    let mut seen = std::collections::HashSet::new();
    drawn(owed, &d.writes.held)
        .into_iter()
        .filter(|t| !t.park() && !gone(d, t.item()) && seen.insert(t.id))
        .map(|t| (t.id, t.thread_name().to_owned()))
        .collect()
}

/// What the filter's count says: the entries and cards it lists.
pub(super) fn count(owed: &[Owed], recorded: &[Recorded], d: &Dismissing) -> usize {
    owed.iter().filter(|t| !gone(d, t.item())).count() + recorded.len()
}

/// The head's "Select", or "Done" while selecting; none with nothing to choose.
pub(super) fn select_button(owed: &[Owed], d: &Dismissing, k: &Kit) -> Option<El> {
    let (words, key) = match d.selecting {
        true => ("Done", "needs-done"),
        false if !choosable(owed, d).is_empty() => ("Select", "needs-select"),
        false => return None,
    };
    Some(
        Button::new(words)
            .variant(ButtonVariant::Ghost)
            .disabled(locked(d))
            .on_press(select(!d.selecting))
            .build(k)
            .key(key),
    )
}

/// Leaves Select, unless a write is out: its mode stays until it answers.
pub(super) fn stop_selecting(d: &mut Dismissing) {
    if !locked(d) {
        d.selecting = false;
        d.chosen.clear();
        d.bar_line = None;
    }
}

/// Select is on.
pub(super) fn selecting(d: &Dismissing) -> bool {
    d.selecting
}

/// Select's bar: "Select all" and "Dismiss <n>", with a refusal over them. On iPhone it is a
/// panel in the tab bar's place; on the Mac, a bar along the column's foot (D-843-1 (1)).
pub(super) fn bar(owed: &[Owed], d: &Dismissing, phone: bool, k: &Kit) -> El {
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
    let Screen::Recent(r) = st.top() else {
        return None;
    };
    let owed = r.selecting()?;
    Some(bar(owed, &r.dismiss, true, k))
}

#[cfg(test)]
#[path = "needs_tests.rs"]
mod tests;
