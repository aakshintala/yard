//! Navigation actions and the rules for what opens in the rail or the ticket card.

use super::*;

/// Opens `screen` over the one drawn; [`back`] returns to it.
pub(crate) fn push(st: &mut State, screen: Screen) {
    // Any screen pushed from Home drops an Inbox tap still waiting on Home's read.
    home::cancel_inbox(st);
    // A ticket page another page is opened over is left; a sheet or a form over it is not.
    if !matches!(screen, Screen::Act(_) | Screen::TicketSheet(_)) {
        super::ticket::covered(st);
    }
    let id = st.next;
    st.next += 1;
    st.screens.push((id, screen));
    drop(st.nav.push_at(id, st.clock));
}

/// Focuses `key` on the screen just opened. Under 900 points Rune's stack moves focus onto each
/// page it opens and drops a focus asked for before that, so the page names `key` as the one it
/// focuses (`initial_focus`), for this opening only: a return to it later leaves focus as the
/// stack puts it.
pub(crate) fn focus_opened(st: &mut State, tx: &mut Tx, key: &'static str, ring: bool) {
    st.opened_focus = Some((st.nav.focus_generation(), key));
    tx.focus_when_shown(key, ring);
}

/// Closes the screen drawn and returns to the one that opened it, or on a wide window with a
/// place alone in the main column, to the place left before it (`places`). Does nothing at the
/// bottom.
pub(crate) fn back(st: &mut State) {
    // A Stop the console refused leaves its page to read again once its form is closed (D-1518-1).
    let watch = match st.top() {
        Screen::Act(a) if a.reread => a.page.map(|page| (*st.nav.top(), page)),
        _ => None,
    };
    if !places::back(st) {
        drop(st.nav.pop_at(st.clock));
        places::returned(st);
    }
    // The popped form stays in `screens` while its exit animation runs (`prune`), so the stack
    // is what says it has closed.
    if let Some((_, page)) = watch.filter(|(form, _)| !st.nav.entries().contains(form)) {
        super::ticket::refresh(st, page);
    }
}

/// Closes every screen and opens `screen` alone, with nothing to go back to.
pub(crate) fn reset(st: &mut State, screen: Screen) {
    let id = st.next;
    st.next += 1;
    st.screens = vec![(id, screen)];
    st.nav = stack(id);
    places::forget(st);
    // Another address: nothing read from the old one is shown.
    st.pages.clear();
}

/// Whether a thread on top of the stack is drawn over the main column, as on a window too
/// narrow for it beside ([`split::Widths::beside`]), or alone, as under [`WIDE`]. A role's
/// sheet covers only under [`WIDE`], or over a thread when that thread would.
pub(super) fn rail_covers(st: &State) -> bool {
    let width = st.width.get();
    let fits = match st.top() {
        Screen::Sheet(_) if sheet_over_thread(st).is_none() => width >= super::WIDE,
        _ => st.widths.beside(width),
    };
    rail(st.top()) && (!fits || solo(st))
}

/// The thread under a role's sheet opened from its subscribers, by its id on the stack: the sheet
/// is on top and stands in that thread's place. No sheet opened from a Direct page is over one.
pub(super) fn sheet_over_thread(st: &State) -> Option<u64> {
    let [.., under, top] = st.nav.entries() else {
        return None;
    };
    let over = matches!(st.screen(*top), Screen::Sheet(_)) && thread(st.screen(*under));
    over.then_some(*under)
}

/// Closes a thread drawn over the main column ([`rail_covers`]), with the sheet that stands in
/// its place if one does, so what is under it shows.
pub(super) fn uncover_main(st: &mut State) {
    if !rail_covers(st) {
        return;
    }
    if sheet_over_thread(st).is_some() {
        back(st);
    }
    back(st);
}

/// The thread on top, or under the sheet opened from it, was expanded by its Expand, so it covers
/// its channel though it fits beside it. A screen pushed again has a new id, so closing the
/// thread ends it.
pub(super) fn solo(st: &State) -> bool {
    let id = sheet_over_thread(st).unwrap_or(*st.nav.top());
    st.solo == Some(id) && thread(st.screen(id))
}

/// Whether `screen` is a ticket in the second card beside the Tickets list.
pub(super) fn ticket_card(screen: &Screen) -> bool {
    matches!(screen, Screen::Ticket(t) if t.card())
}

/// Whether `screen` is a thread: on a wide window it opens in the rail.
pub(super) fn thread(screen: &Screen) -> bool {
    matches!(screen, Screen::Thread(_))
}

/// Whether `screen` opens in the rail on a wide window: a thread, a standing report beside
/// System's Reports tab (app.md, "Reports"), a channel's shelf (app.md, "The shelf") or a role's sheet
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
pub(crate) fn open_place(st: &mut State, screen: Screen) {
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
/// brings the shelf or sheet back. On a wide window a sheet opened from a thread closes first, so
/// what opens takes that thread's place.
pub(crate) fn open_thread(st: &mut State, screen: Screen) {
    home::cancel_inbox(st);
    places::drop_sheet(st);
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
