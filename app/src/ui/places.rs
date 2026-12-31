//! Which place is in the main column, the thread each place had open when the owner left it, and
//! the places Back returns to (app.md, On the Mac).
//!
//! A place is a channel, a role's page, Needs you, System, Tickets, Pages or a stub standing for one. A
//! move to another place closes the open thread and keeps it for the place left; going back to
//! that place, by Back or by choosing it again, opens it beside it as it was, scrolled where it
//! was. Search and Settings open over the place and keep the thread. A thread opened by a route
//! (a link, search, Next thread that needs you) moves to its home with the thread beside it. On
//! iPhone, one screen at a time, a move closes the thread and nothing is opened again: Back
//! walks the stack. A role's page keeps its open sheet the same way, under the thread. A sheet
//! opened from a thread is no part of a place: on a wide window a move closes it first, and the
//! place keeps the thread.

use std::collections::HashMap;

use rune::Tx;

use super::channel::{self, Place};
use super::{Screen, State, WIDE, answers, home, thread};
use crate::client::topics;

/// A place the main column can show, as it is opened again.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Spot {
    Channel(Place),
    Recent,
    System,
    Tickets,
    Pages,
    Stub(String),
}

impl Spot {
    /// The place `screen` is, or `None` for a screen that opens over a place.
    pub(super) fn of(screen: &Screen) -> Option<Spot> {
        Some(match screen {
            Screen::Channel(c) => Spot::Channel(c.place.clone()),
            Screen::Recent(_) => Spot::Recent,
            Screen::System(_) => Spot::System,
            Screen::Tickets(_) => Spot::Tickets,
            Screen::Pages(_) => Spot::Pages,
            Screen::Stub(s) => Spot::Stub(s.name.clone()),
            _ => return None,
        })
    }

    /// The same for two screens of one place: a channel by its slug, not the name it is shown by.
    pub(super) fn key(&self) -> String {
        match self {
            Spot::Channel(Place::Channel(topics::Channel::General, _)) => "general".into(),
            Spot::Channel(Place::Channel(topics::Channel::Work(slug), _)) => format!("work:{slug}"),
            Spot::Channel(Place::Role(role)) => format!("role:{role}"),
            Spot::Recent => "recent".into(),
            Spot::System => "system".into(),
            Spot::Tickets => "tickets".into(),
            Spot::Pages => "pages".into(),
            Spot::Stub(name) => format!("stub:{name}"),
        }
    }

    fn open(self, st: &mut State) {
        match self {
            Spot::Channel(place) => channel::open(st, place),
            Spot::Recent => super::recent::open(st),
            Spot::System => super::system::open(st),
            Spot::Tickets => super::tickets::open(st),
            Spot::Pages => super::pages::again(st),
            Spot::Stub(name) => home::open_stub(name)(st),
        }
    }
}

#[derive(Default)]
pub(super) struct Places {
    /// The place in the main column, or last in it when Home, Settings or Search took it.
    here: Option<Spot>,
    /// The thread each place had open when it was left, by [`Spot::key`]; for the session.
    kept: HashMap<String, Screen>,
    /// The sheet each role's page had open when it was left, by the role; for the session.
    sheets: HashMap<String, Screen>,
    /// The places left on a wide window, the last one left last: Back returns to it.
    left: Vec<Spot>,
    /// Back is opening the place it returns to: the place left is not added to `left`.
    returning: bool,
    /// The thread a move carries to its new place, by its id on the stack: a route's thread
    /// going to its home.
    carry: Option<u64>,
    /// The search a picked result left, shown again by Command-K as it was.
    search: Option<Screen>,
    /// A thread opened by a route, by its uid: once read, it goes to its home.
    homing: Option<u64>,
    /// A thread opened again for the place gone back to, by its uid, and where its posts were
    /// scrolled.
    scroll: Option<(u64, Option<f32>)>,
    /// The thread or shelf an image was opened over on a wide window, by its id on the stack.
    under: Option<Under>,
    /// The channel's list an image or a text file was opened over on a wide window, when scrolled up.
    list: Option<channel::Covered>,
    /// The threads a role's sheet was opened from, each by its uid, and where its posts were
    /// scrolled up to: under 900 points one can be under another. Apart from `under`: a picture
    /// opened from the sheet records its own.
    behind: Vec<(u64, f32)>,
}

/// Where the pane under a full-size image was scrolled. The image takes the whole window, so on
/// a wide one the pane is not drawn beside it and Rune forgets its scroll.
struct Under {
    id: u64,
    y: f32,
    /// The image has closed: the pane is scrolled to `y` once it is laid out again.
    closed: bool,
}

fn wide(st: &State) -> bool {
    st.width.get() >= WIDE
}

/// The id on the stack of the thread open in the rail, or over the place on a narrow window:
/// the last on the stack. A ticket page over it still has it under.
fn open_thread(st: &State) -> Option<u64> {
    st.nav
        .entries()
        .iter()
        .rev()
        .copied()
        .find(|id| super::thread(st.screen(*id)))
}

/// Closes a role's sheet opened from a thread, on a wide window, so the thread is on top.
pub(super) fn drop_sheet(st: &mut State) {
    if !wide(st) || super::sheet_over_thread(st).is_none() {
        return;
    }
    let _ = st.nav.pop();
    st.nav.settle();
    st.prune();
}

/// Before a role's sheet opens in the place of the thread on top, or over it: keeps where a
/// thread the owner had scrolled up was, for [`reveal`].
pub(super) fn conceal(st: &mut State) {
    let Screen::Thread(t) = st.top() else {
        return;
    };
    let (uid, y) = (t.uid(), thread::keep::offset(t));
    drop_behind(st, uid);
    st.places.behind.extend(y.map(|y| (uid, y)));
}

/// Forgets where the thread `uid` was: it is to open at a post of its own.
pub(super) fn drop_behind(st: &mut State, uid: u64) {
    st.places.behind.retain(|(u, _)| *u != uid);
}

/// Once a sheet opened from a thread has closed, however it did, has the thread scrolled to
/// where it was. Held while the thread is under another screen. Returns whether anything changed.
fn reveal(st: &mut State) -> bool {
    let mut behind = std::mem::take(&mut st.places.behind);
    behind.retain(|(uid, _)| {
        st.open()
            .any(|s| matches!(s, Screen::Thread(t) if t.uid() == *uid))
    });
    st.places.behind = behind;
    let Screen::Thread(t) = st.top() else {
        return false;
    };
    let uid = t.uid();
    let Some(&(_, y)) = st.places.behind.iter().find(|(u, _)| *u == uid) else {
        return false;
    };
    let _ = thread::keep::rewind(t);
    drop_behind(st, uid);
    st.places.scroll = Some((uid, Some(y)));
    true
}

/// Finds a retained thread for the completion of one of its writes.
pub(super) fn kept_thread(st: &mut State, id: u64, uid: u64) -> Option<&mut thread::Thread> {
    st.places.kept.values_mut().find_map(|s| match s {
        Screen::Thread(t) if t.id == id && t.uid() == uid => Some(t),
        _ => None,
    })
}

/// A successful Mark unread closes the screen that was kept while its write was out.
pub(super) fn forget_unread(st: &mut State, id: u64) {
    st.places
        .kept
        .retain(|_, s| !matches!(s, Screen::Thread(t) if t.id == id && t.left));
}

/// A refused Mark unread lets a retained screen read again.
pub(super) fn unread_stayed(st: &mut State, id: u64) {
    for s in st.places.kept.values_mut() {
        if let Screen::Thread(t) = s
            && t.id == id
        {
            t.left = false;
        }
    }
}

/// Takes the open thread off the stack and keeps it for the place in the main column, or
/// forgets the one kept for it when none is open. Leaves only Home on the stack. Changes
/// nothing kept while the place is not on the stack (Home, Settings or a tab took it).
pub(super) fn stash(st: &mut State) {
    drop_sheet(st);
    let Some(here) = st.places.here.clone() else {
        return;
    };
    // Search and Settings open over the place: its thread is still beside them.
    let shown = st.open().any(|s| {
        matches!(s, Screen::Search(_) | Screen::Settings(_))
            || Spot::of(s).is_some_and(|p| p.key() == here.key())
    });
    let open = open_thread(st);
    // A routed thread not read yet has no home to be kept for: it is dropped, and the thread the
    // place kept before the route stays.
    let pending = open.is_some_and(
        |id| matches!(st.screen(id), Screen::Thread(t) if st.places.homing == Some(t.uid())),
    );
    if pending {
        st.places.homing = None;
    }
    keep_sheet(st);
    drop(st.nav.pop_to_root());
    st.nav.settle();
    // With no thread open, what the place kept stays: a page over it (a ticket's) held it.
    if shown
        && !pending
        && let Some(screen) = open.and_then(|id| take(st, id))
    {
        drop(st.places.kept.insert(here.key(), screen));
    }
    st.prune();
}

/// On a wide window, takes the open sheet of the role's page here, before the stack is cleared. A
/// stub that the clearing drops stands in its place on the stack.
fn keep_sheet(st: &mut State) {
    if !wide(st) {
        return;
    }
    let Some(Spot::Channel(Place::Role(page))) = st.places.here.clone() else {
        return;
    };
    let open = st.nav.entries().to_vec();
    let kept = st.screens.iter_mut().find_map(|(id, screen)| match screen {
        Screen::Sheet(s) if s.role == page && open.contains(id) => {
            let role = s.role.clone();
            let gone = Screen::Stub(super::stub::Stub::new(""));
            Some((role, std::mem::replace(screen, gone)))
        }
        _ => None,
    });
    if let Some((role, screen)) = kept {
        drop(st.places.sheets.insert(role, screen));
    }
}

/// Opens a kept sheet of `role` again, under the thread on top if one is.
fn restore_sheet(st: &mut State, role: &str) {
    let Some(screen) = st.places.sheets.remove(role) else {
        return;
    };
    if st.open().any(|s| matches!(s, Screen::Sheet(_))) {
        return;
    }
    let thread = open_thread(st).filter(|id| id == st.nav.top());
    if thread.is_some() {
        let _ = st.nav.pop();
    }
    let id = st.next;
    st.next += 1;
    st.screens.push((id, screen));
    drop(st.nav.push_at(id, st.clock));
    if let Some(thread) = thread {
        drop(st.nav.push_at(thread, st.clock));
    }
    st.nav.settle();
    super::sheet::revive(st, role);
}

/// The screen `id`, taken out of the screens once the stack no longer holds it.
fn take(st: &mut State, id: u64) -> Option<Screen> {
    let at = st.screens.iter().position(|(i, _)| *i == id)?;
    Some(st.screens.remove(at).1)
}

/// Before `screen` is opened as a place: whether it is a move to another place. A move keeps the
/// open thread for the place left, and on a wide window adds the place to the ones Back returns
/// to. Choosing the place already there, or a screen that opens over it, is no move.
pub(super) fn leave(st: &mut State, screen: &Screen) -> bool {
    drop_sheet(st);
    let Some(to) = Spot::of(screen) else {
        keep_sheet(st);
        return false;
    };
    let here = st.places.here.clone();
    keep_sheet(st);
    if here.as_ref().is_some_and(|h| h.key() == to.key()) {
        // A notification's card is shown with no thread over it: the thread is kept.
        if to == Spot::Recent && answers::wanted(st) {
            stash(st);
        }
        return false;
    }
    if st.places.carry.is_none() {
        stash(st);
    }
    // Whatever opened the move, a thread is not left over the new place.
    if st.places.carry.is_none() && open_thread(st).is_some() {
        drop(st.nav.pop_to_root());
        st.nav.settle();
        st.prune();
    }
    if let Some(here) = here
        && wide(st)
        && !st.places.returning
    {
        st.places.left.retain(|p| p.key() != here.key());
        st.places.left.push(here);
    }
    true
}

/// The id of the thread a move carries to the new place.
pub(super) fn carried(st: &State) -> Option<u64> {
    st.places.carry
}

/// After a screen opened as place `to`: it is the place here, and on a wide window with no
/// thread beside it, the thread it had open when left opens beside it again, unless a press on a
/// notification opened it on a confirm card. That thread, or one carried here, reads at once.
pub(super) fn arrive(st: &mut State, to: Option<Spot>) {
    let carried = st.places.carry.take().is_some();
    let Some(to) = to else {
        return;
    };
    let key = to.key();
    let role = match &to {
        Spot::Channel(Place::Role(role)) => Some(role.clone()),
        _ => None,
    };
    st.places.here = Some(to);
    if let Some(role) = role
        && wide(st)
    {
        restore_sheet(st, &role);
    }
    if open_thread(st).is_some() {
        // A thread carried here, or kept on choosing the place again, is now its thread.
        drop(st.places.kept.remove(&key));
        if carried {
            thread::reread(st);
        }
        return;
    }
    // A notification asked for a card here: the thread stays kept until the place is next chosen.
    if !wide(st) || (key == Spot::Recent.key() && answers::wanted(st)) {
        return;
    }
    let Some(mut screen) = st.places.kept.remove(&key) else {
        return;
    };
    if let Screen::Thread(t) = &mut screen {
        thread::reconcile_kept_send(st, t);
        thread::keep::to_newest(t);
        st.places.scroll = Some((t.uid(), thread::keep::rewind(t)));
    }
    let id = st.next;
    st.next += 1;
    st.screens.push((id, screen));
    drop(st.nav.push_at(id, st.clock));
    st.nav.settle();
    thread::reread(st);
}

/// Whether thread `uid` is still to be scrolled to where it was left. Until then its posts are
/// drawn at the offset of the thread they replace, which says nothing of what the owner read.
pub(super) fn restoring(st: &State, uid: u64) -> bool {
    st.places.scroll.is_some_and(|(u, _)| u == uid)
}

/// Takes the open thread off the stack, keeping it for the place, while a page opens over the
/// place (a ticket's): Back returns to the place and opens it again.
pub(super) fn hold(st: &mut State) {
    drop_sheet(st);
    if !wide(st) || !matches!(st.top(), Screen::Thread(_)) {
        return;
    }
    let Some(here) = st.places.here.clone() else {
        return;
    };
    let top = *st.nav.top();
    let _ = st.nav.pop();
    st.nav.settle();
    if let Some(screen) = take(st, top) {
        drop(st.places.kept.insert(here.key(), screen));
    }
    st.prune();
}

/// After Back: the place on top opens the thread it kept, if it has one.
pub(super) fn returned(st: &mut State) {
    // A role's sheet on top is beside its page: the page is the place.
    let top = st.open().filter(|s| !matches!(s, Screen::Sheet(_))).last();
    let to = top.and_then(Spot::of);
    if to.is_some() {
        arrive(st, to);
    } else if !wide(st)
        && let Some(under) = st.open().filter_map(Spot::of).last()
    {
        // A role's page opened over its sheet has closed: the place is the one under the sheet.
        st.places.here = Some(under);
    }
}

/// On a narrow window `place` was opened over the screens there, not from Home: it is the place
/// here until Back closes it.
pub(super) fn over(st: &mut State, place: Place) {
    st.places.here = Some(Spot::Channel(place));
}

/// Home: the place and its thread are kept, and choosing the place opens both.
pub(super) fn go_home(st: &mut State) {
    if wide(st) {
        stash(st);
    }
}

/// Back on a wide window with a place alone in the main column returns to the place left
/// before it, with its thread. Returns whether it did.
pub(super) fn back(st: &mut State) -> bool {
    if !wide(st) || st.depth() != 2 || Spot::of(st.top()).is_none() {
        return false;
    }
    let Some(to) = st.places.left.pop() else {
        return false;
    };
    st.places.returning = true;
    to.open(st);
    st.places.returning = false;
    true
}

/// The thread bar's Close: the thread on top closes as by Back, and where its place is under
/// it, with at most a role's sheet between, a thread a route kept for that place does not open in its stead.
pub(super) fn close_thread(st: &mut State) {
    // A role's sheet is beside its page, as in `returned`: the page is what is under.
    let under = st.nav.entries().iter().rev().skip(1);
    let under = under
        .map(|id| st.screen(*id))
        .find(|s| !matches!(s, Screen::Sheet(_)))
        .and_then(Spot::of);
    if let (Some(under), Some(here)) = (under, &st.places.here)
        && under.key() == here.key()
    {
        st.places.kept.remove(&here.key());
    }
    super::back(st);
}

/// Opens a thread by a route that goes to its home (a link, a search result, Next thread that
/// needs you): `open` opens thread `id`. The thread open before is kept for the place, and the
/// new one goes to its home once read ([`tick`]).
pub(super) fn route(st: &mut State, id: u64, open: impl FnOnce(&mut State)) {
    drop_sheet(st);
    if let Screen::Thread(t) = st.top()
        && t.id != id
        && let Some(here) = st.places.here.clone()
    {
        let top = *st.nav.top();
        let _ = st.nav.pop();
        st.nav.settle();
        if let Some(screen) = take(st, top) {
            drop(st.places.kept.insert(here.key(), screen));
        }
        st.prune();
    }
    open(st);
    if let Screen::Thread(t) = st.top() {
        st.places.homing = Some(t.uid());
    }
}

/// Before an image or a text file opens over the screen on top: on a wide window, keeps where a thread the owner
/// had scrolled up, or a shelf, was scrolled, for [`uncover`].
pub(super) fn cover(st: &mut State) {
    let y = match st.top() {
        _ if !wide(st) => None,
        Screen::Thread(t) => thread::keep::offset(t),
        Screen::Shelf(s) => s.scroll.get(),
        _ => None,
    };
    st.places.list = wide(st).then(|| channel::covered(st)).flatten();
    let id = *st.nav.top();
    st.places.under = y.map(|y| Under {
        id,
        y,
        closed: false,
    });
}

/// Once the image or text file has closed, however it did, scrolls the pane it was opened over to where it
/// was. Returns whether anything changed.
fn uncover(st: &mut State, tx: &mut Tx) -> bool {
    // A link in a text file opens over it: what is under stays covered until the file closes.
    if st
        .open()
        .any(|s| matches!(s, Screen::Image(_) | Screen::TextFile(_)))
    {
        return false;
    }
    // Held until the list is laid out again and reports where it is.
    let mut changed = false;
    if let Some(list) = st.places.list.take() {
        (st.places.list, changed) = channel::uncovered(st, list, tx);
    }
    let Some(under) = st.places.under.take() else {
        return changed;
    };
    if *st.nav.top() != under.id {
        return changed;
    }
    match st.top() {
        Screen::Thread(t) => {
            let _ = thread::keep::rewind(t);
            st.places.scroll = Some((t.uid(), Some(under.y)));
        }
        Screen::Shelf(s) if !under.closed => {
            // Forgotten, so the next place reported is of the shelf laid out again.
            s.scroll.set(None);
            st.places.under = Some(Under {
                closed: true,
                ..under
            });
        }
        Screen::Shelf(s) if s.scroll.get().is_some() => {
            tx.scroll_to_instant("shelf-body", 0.0, under.y);
        }
        Screen::Shelf(_) => {
            st.places.under = Some(under);
            return changed;
        }
        _ => return changed,
    }
    true
}

/// Runs each frame: moves a routed thread to its home once it is read, and scrolls a thread
/// opened again to where it was. Returns whether anything changed.
pub(super) fn tick(st: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;
    if let Some(uid) = st.places.homing {
        let home = match st.top() {
            Screen::Thread(t) if t.uid() == uid => thread::keep::home(t).ok_or(()),
            _ => Err(()),
        };
        match home {
            // Not read yet: it goes once it is.
            Err(()) if matches!(st.top(), Screen::Thread(t) if t.uid() == uid) => {}
            Err(()) => st.places.homing = None,
            Ok(place) => {
                st.places.homing = None;
                changed |= go(st, place);
            }
        }
    }
    changed |= uncover(st, tx);
    changed |= reveal(st);
    if let Some((uid, y)) = st.places.scroll
        && let Screen::Thread(t) = st.top()
    {
        if t.uid() != uid {
            st.places.scroll = None;
        } else if thread::keep::restore(t, y, tx) {
            st.places.scroll = None;
            changed = true;
        }
    }
    changed
}

/// Opens `place` with the thread on top beside it, on a wide window, unless it is the place here.
pub(super) fn go(st: &mut State, place: Place) -> bool {
    let to = Spot::Channel(place.clone());
    let over = st.open().any(|s| matches!(s, Screen::Search(_)));
    if !wide(st) || (!over && st.places.here.as_ref().is_some_and(|h| h.key() == to.key())) {
        return false;
    }
    st.places.carry = Some(*st.nav.top());
    // The search the result was picked from leaves the main column; Command-K shows it again.
    let search = st
        .nav
        .entries()
        .iter()
        .copied()
        .find(|id| matches!(st.screen(*id), Screen::Search(_)));
    if let Some(id) = search
        && let Some((_, screen)) = st.screens.iter_mut().find(|(i, _)| *i == id)
    {
        let gone = Screen::Stub(super::stub::Stub::new(""));
        st.places.search = Some(std::mem::replace(screen, gone));
    }
    channel::open(st, place);
    st.places.carry = None;
    true
}

/// The channel `slug` is now shown by `name`: Back and the place kept open it under that name.
pub(super) fn renamed(st: &mut State, slug: &str, name: &str) {
    let places = &mut st.places;
    for spot in places.here.iter_mut().chain(places.left.iter_mut()) {
        if let Spot::Channel(Place::Channel(topics::Channel::Work(of), shown)) = spot
            && of == slug
        {
            name.clone_into(shown);
        }
    }
}

/// The search a picked result left, to show again.
pub(super) fn last_search(st: &mut State) -> Option<Screen> {
    st.places.search.take()
}

/// Forgets every place: the stack was set anew.
pub(super) fn forget(st: &mut State) {
    st.places = Places::default();
}
