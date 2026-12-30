//! A thread's subscribers (console-api.md, The thread's bar, rows "The subscribers" and "Below
//! 900px"). From 900 points the bar holds up to three pictures and the count: hovering or focusing
//! them names everyone, and a press lists them. Below 900 points each is a line at the head of the
//! open thread's ⋯. The owner comes first, then the order they subscribed in. The line of a role
//! that has a Direct page is a button that opens the role's sheet over the thread; "You" and a
//! retired role are plain text.

use rune::{Cx, El, ScrollSpec, Tx, col, el, row, text};
use rune_kit::{Kit, Popover};

use super::{Read, Thread};
use crate::client::nav::Nav;
use crate::client::thread as client;
use crate::ui::{Screen, State, WIDE, home, mark, sheet};

/// How many pictures the bar holds.
const PICTURES: usize = 3;
/// A picture in the bar, the ring around it, and how far each starts after the one before.
const PICTURE: f32 = 24.0;
const RING: f32 = 2.0;
const STEP: f32 = 18.0;
/// The list's width, and the share of the window's height it may take before it scrolls.
const WIDTH: f32 = 240.0;
const TALLEST: f32 = 0.6;

fn ordered(thread: &client::Thread) -> Vec<&str> {
    let mut all: Vec<&str> = thread.members.iter().map(String::as_str).collect();
    all.sort_by_key(|who| *who != "owner");
    all
}

fn picture(nav: Option<&Nav>, who: &str, size: f32, k: &Kit) -> El {
    mark::view(
        nav.and_then(|n| n.mark(who)),
        nav.and_then(|n| n.drawn(who)),
        who,
        size,
        false,
        k,
    )
}

fn line_key(i: usize) -> String {
    format!("thread-subscriber-{i}")
}

/// Whether the nav gives `who` a Direct row, so their line opens a sheet.
fn direct(nav: Option<&Nav>, who: &str) -> bool {
    nav.is_some_and(|n| n.direct.iter().any(|d| d.role == who))
}

/// One subscriber's line in thread `id`'s list: the picture and the name. A role with a Direct row
/// in the nav is a button over the whole line, `press_h` high at least, lit as a menu's rows are.
fn line(nav: Option<&Nav>, id: u64, i: usize, who: &str, press_h: f32, k: &Kit) -> El {
    let mut line = row().key(line_key(i)).w_full().min_h(32.0);
    if direct(nav, who) {
        let role = who.to_owned();
        line = line
            .min_h(press_h)
            .radius(k.radius.sm)
            .role("button")
            .label(home::name(who))
            .focusable(true)
            .press_on_return()
            .hover(k.c.hover)
            .focus_highlight(k.c.hover)
            .on_press(move |st: &mut State| {
                set_open(st, id, false);
                st.acts.thread.close();
                sheet::open_from_thread(st, &role);
            });
    }
    line.gap(10.0)
        .center_y()
        .child(picture(nav, who, 20.0, k))
        .child(
            text(home::name(who))
                .font(k.ty.ui)
                .color(k.c.text_base)
                .wrap()
                .min_w(0.0)
                .shrink(),
        )
}

/// The control in the thread's bar, from 900 points (`wide`). Nothing when nobody subscribes.
pub(super) fn control(t: &Thread, thread: &client::Thread, wide: bool, k: &Kit) -> Option<El> {
    let all = ordered(thread);
    if !wide || all.is_empty() {
        return None;
    }
    let names = all
        .iter()
        .map(|who| home::name(who))
        .collect::<Vec<_>>()
        .join(", ");
    let shown = all.len().min(PICTURES);
    let side = PICTURE + 2.0 * RING;
    let mut pictures = el()
        .w(side + STEP * (shown - 1) as f32)
        .h(side)
        .a11y_hidden();
    for (i, who) in all.iter().take(shown).enumerate() {
        pictures = pictures.child(
            el().absolute(STEP * i as f32, 0.0)
                .size(side, side)
                .radius(side / 2.0)
                .fill(k.c.bg_base)
                .center()
                .child(picture(t.nav.as_ref(), who, PICTURE, k)),
        );
    }
    let (id, open) = (t.id, t.subscribers_open);
    let first = all
        .iter()
        .position(|who| direct(t.nav.as_ref(), who))
        .map(line_key);
    let trigger = row()
        .key("thread-subscribers")
        .min_w(44.0)
        .min_h(44.0)
        .px(4.0)
        .gap(4.0)
        .center()
        .radius(8.0)
        .role("button")
        .focusable(true)
        .label(format!("Subscribers: {names}"))
        .help(names)
        // Focus alone opens no tooltip in Rune's look, so the keyboard holds this one open.
        .help_open(t.subscribers_focused && !open)
        .on_focus_change(move |st: &mut State, focused, tx: &mut Tx| {
            let keyboard = focused && tx.focus_visible();
            with(st, id, |t| t.subscribers_focused = keyboard);
        })
        .child(pictures)
        .child(
            text(all.len().to_string())
                .font(k.ty.small)
                .color(k.c.text_muted),
        )
        .on_press(move |st: &mut State, tx: &mut Tx| {
            set_open(st, id, !open);
            // The list is last in the order Tab goes in, so from the keyboard it takes the focus.
            if !open
                && tx.focus_visible()
                && let Some(first) = &first
            {
                tx.focus(first.clone(), true);
            }
        });
    Some(
        Popover::new("thread-subscribers-list")
            .trigger(trigger)
            .open(open)
            .build_trigger(k),
    )
}

fn set_open(st: &mut State, id: u64, open: bool) {
    with(st, id, |t| t.subscribers_open = open);
}

/// Changes each screen of thread `id`.
fn with(st: &mut State, id: u64, change: impl Fn(&mut Thread)) {
    for (_, s) in st.conversation_screens_mut() {
        if let Screen::Thread(t) = s
            && t.id == id
        {
            change(t);
        }
    }
}

/// The open screen of a read thread that `is` picks.
fn find(st: &State, is: impl Fn(&Thread) -> bool) -> Option<(&Thread, &client::Thread)> {
    let open = st.nav.entries();
    st.conversation_screens()
        .filter(|(i, _)| open.contains(i))
        .find_map(|(_, s)| match s {
            Screen::Thread(t) if is(t) => match &t.read {
                Read::Ready(th) => Some((t, &**th)),
                _ => None,
            },
            _ => None,
        })
}

/// Under 900 points, the lines that head thread `id`'s ⋯: none from 900, where the bar has them.
pub(super) fn lines(st: &State, id: u64, k: &Kit) -> Vec<El> {
    if st.width.get() >= WIDE {
        return Vec::new();
    }
    // A finger's press area on the phone.
    let press_h = if st.device.phone { 44.0 } else { 32.0 };
    find(st, |t| t.id == id).map_or_else(Vec::new, |(t, thread)| {
        ordered(thread)
            .into_iter()
            .enumerate()
            .map(|(i, who)| line(t.nav.as_ref(), id, i, who, press_h, k).px(16.0))
            .collect()
    })
}

/// The list a press on the bar's pictures opens, over the window.
pub(in crate::ui) fn layer(st: &State, k: &Kit, cx: &Cx<State>, layer: &mut Vec<El>) {
    if st.width.get() < WIDE {
        return;
    }
    let Some((t, thread)) = find(st, |t| t.subscribers_open) else {
        return;
    };
    let id = t.id;
    let all = ordered(thread);
    Popover::new("thread-subscribers-list")
        .label("Subscribers")
        .width(WIDTH)
        .open(true)
        .on_close(move |st: &mut State| set_open(st, id, false))
        .child(
            col()
                .key("subscribers-list")
                .w_full()
                .max_h(cx.window_size().1 * TALLEST)
                .scroll(ScrollSpec::default())
                .children(
                    all.iter()
                        .enumerate()
                        .map(|(i, who)| line(t.nav.as_ref(), id, i, who, 32.0, k).px(8.0)),
                ),
        )
        .build_overlay(k, layer);
}

/// Escape closes the list; false when none is open.
pub(in crate::ui) fn escape(st: &mut State) -> bool {
    let Some(id) = find(st, |t| t.subscribers_open).map(|(t, _)| t.id) else {
        return false;
    };
    set_open(st, id, false);
    true
}

#[cfg(test)]
#[path = "subscribers_tests.rs"]
mod tests;
