//! Navigation actions and the rules for the rail and card widths.

use super::*;

/// Opens `screen` over the one drawn; [`back`] returns to it.
pub fn push(st: &mut State, screen: Screen) {
    // Any screen pushed from Home drops an Inbox tap still waiting on Home's read.
    home::cancel_inbox(st);
    let id = st.next;
    st.next += 1;
    st.screens.push((id, screen));
    drop(st.nav.push_at(id, st.clock));
}

/// Focuses `key` on the screen just opened. Under 900 points Rune's stack moves focus onto each
/// page it opens and drops a focus asked for before that, so the page names `key` as the one it
/// focuses (`initial_focus`), for this opening only: a return to it later leaves focus as the
/// stack puts it.
pub fn focus_opened(st: &mut State, tx: &mut Tx, key: &'static str, ring: bool) {
    st.opened_focus = Some((st.nav.focus_generation(), key));
    tx.focus_when_shown(key, ring);
}

/// Closes the screen drawn and returns to the one that opened it, or on a wide window with a
/// place alone in the main column, to the place left before it (`places`). Does nothing at the
/// bottom.
pub fn back(st: &mut State) {
    if !places::back(st) {
        drop(st.nav.pop_at(st.clock));
        places::returned(st);
    }
}

/// Closes every screen and opens `screen` alone, with nothing to go back to.
pub fn reset(st: &mut State, screen: Screen) {
    let id = st.next;
    st.next += 1;
    st.screens = vec![(id, screen)];
    st.nav = stack(id);
    places::forget(st);
}

/// Whether a thread on top of the stack is drawn over the main column, as on a window too
/// narrow for it beside ([`split::Widths::beside`]), or alone, as under [`WIDE`]. A role's
/// sheet covers only under [`WIDE`].
pub(super) fn rail_covers(st: &State) -> bool {
    let width = st.width.get();
    let fits = match st.top() {
        Screen::Sheet(_) => width >= super::WIDE,
        _ => st.widths.beside(width),
    };
    rail(st.top()) && (!fits || solo(st))
}

/// The thread on top was expanded by its Expand, so it covers its channel though it fits
/// beside it. A screen pushed again has a new id, so closing the thread ends it.
pub(super) fn solo(st: &State) -> bool {
    matches!(st.screens.last(), Some((id, Screen::Thread(_))) if st.solo == Some(*id))
}

/// The second card's width beside the Tickets list, at first (console-api.md, "Two cards").
const CARD: f32 = 560.0;
/// The Tickets list keeps this much beside the card while the card is wider than `CARD_MIN`
/// (console-api.md, "Two cards"); under that the card holds at `CARD_MIN` and the list takes
/// what is left, as it folds by its own width. A ticket never covers its list from 900 points
/// (Tickets, "A press"); only a thread covers its channel.
const LIST_MIN: f32 = 320.0;
const CARD_MIN: f32 = 460.0;

/// The second card's width when the left column leaves `room` points for the list's card, the
/// second card and the room around both (`CARD_GAP` twice): `CARD` at first, narrowing as the
/// window does so the list keeps `LIST_MIN`, and never under `CARD_MIN`.
pub(super) fn card_width(room: f32) -> f32 {
    CARD.min(room - LIST_MIN - 2.0 * CARD_GAP).max(CARD_MIN)
}

/// Whether `screen` is a ticket in the second card beside the Tickets list.
pub(super) fn ticket_card(screen: &Screen) -> bool {
    matches!(screen, Screen::Ticket(t) if t.card())
}

/// Whether `screen` is a thread: on a wide window it opens in the rail.
pub(super) fn thread(screen: &Screen) -> bool {
    matches!(screen, Screen::Thread(_))
}

/// Whether `screen` opens in the rail on a wide window: a thread, a report beside Reports'
/// list (app.md, "Reports"), a channel's shelf (app.md, "The shelf") or a role's sheet
/// (console-api.md, "A role's sheet").
pub(super) fn rail(screen: &Screen) -> bool {
    matches!(
        screen,
        Screen::Thread(_) | Screen::Report(_) | Screen::Shelf(_) | Screen::Sheet(_)
    )
}

/// Opens a place picked on Home: a channel, a role's page, Needs you or System. On a narrow
/// window Home is at the bottom, so this is a push. On a wide one the place replaces the one in
/// the main column. A move to another place closes an open thread and keeps it for the place
/// left; choosing the place already there, or Search or Settings over it, keeps the thread in
/// the rail, and a place gone back to opens its kept thread again (`places`, app.md On the Mac).
pub fn open_place(st: &mut State, screen: Screen) {
    // Any place opened from Home drops an Inbox tap still waiting on Home's read.
    home::cancel_inbox(st);
    home::keep_place(st, &screen);
    let view = channel::view_of(st);
    let to = places::Spot::of(&screen);
    // Whether a place was over Home before `leave` took the thread, or the place, off the stack.
    let alone = st.depth() == 1;
    let moved = places::leave(st, &screen);
    if alone {
        push(st, screen);
        return places::arrive(st, to);
    }
    let rail = match places::carried(st) {
        Some(id) => Some(id),
        None => (!moved && thread(st.top())).then(|| *st.nav.top()),
    };
    drop(st.nav.pop_to_root());
    let id = st.next;
    st.next += 1;
    st.screens.push((id, screen));
    drop(st.nav.push_at(id, st.clock));
    if let Some(rail) = rail {
        drop(st.nav.push_at(rail, st.clock));
    }
    st.nav.settle();
    st.prune();
    places::arrive(st, to);
    if let Some(view) = view {
        channel::set_view(st, view);
    }
}

/// Opens a thread, a report or a shelf: in place of one already open, else over what is drawn.
/// A thread opened from a shelf or over a role's sheet goes over it, so closing the thread
/// brings the shelf or sheet back.
pub fn open_thread(st: &mut State, screen: Screen) {
    home::cancel_inbox(st);
    let over = match st.top() {
        Screen::Shelf(_) => !matches!(screen, Screen::Shelf(_)),
        Screen::Sheet(_) => thread(&screen),
        _ => false,
    };
    if rail(st.top()) && !over {
        let id = st.next;
        st.next += 1;
        st.screens.push((id, screen));
        st.nav.replace(id);
        st.prune();
    } else {
        push(st, screen);
    }
}
