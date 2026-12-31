//! Opening a channel or role page and restoring its draft.

use super::*;

/// Opens `place` from Home, and reads its threads.
pub(crate) fn open(st: &mut State, place: Place) {
    open_as(st, place, false);
}

/// Opens `place` and, once its messages are drawn, scrolls to the message `post`.
pub(crate) fn open_at(st: &mut State, place: Place, post: u64) {
    open_as(st, place, false);
    if let Some(c) = find(st) {
        c.goto = Some(post);
    }
}

/// Opens `place` for a new thread asked from Home, Inbox or System: the box reads "New thread"
/// and its message goes to the place without a name in it.
pub(crate) fn open_bare(st: &mut State, place: Place) {
    open_as(st, place, true);
}

pub(super) fn open_as(st: &mut State, place: Place, bare: bool) {
    let mut c = build(st, place, bare);
    visit::restore(st, &mut c);
    crate::ui::open_place(st, Screen::Channel(c));
    visit::again(st);
    load(st, None);
}

/// Opens a Direct conversation over Recent on a narrow window, at its message if given.
pub(in crate::ui) fn open_over_at(st: &mut State, place: Place, post: Option<u64>) {
    open_over(st, place);
    if let Some(c) = find(st) {
        c.goto = post;
    }
}

/// Opens `place` over the screens there, on a narrow window: Back returns to the one on top.
pub(in crate::ui) fn open_over(st: &mut State, place: Place) {
    let mut c = build(st, place, false);
    visit::restore(st, &mut c);
    crate::ui::push(st, Screen::Channel(c));
    load(st, None);
}

/// The page of `place`, with the draft and files it was left with.
pub(in crate::ui) fn build(st: &mut State, place: Place, bare: bool) -> Channel {
    let nav = home::nav(st).cloned();
    let saved = crate::prefs::get::<Saved>(&st.prefs, &place.key());
    let mut c = Channel::new(place, nav, saved);
    c.session = crate::ui::signin::signed(st);
    if bare {
        c.bare = true;
        c.draft = c.draft.unplaced();
    }
    c.files = attach::restored(st, &c.place.key());
    c.unsure = crate::prefs::get::<Unsure>(&st.prefs, &c.place.unsure_key());
    c
}
