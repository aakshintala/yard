//! What a channel or a Direct page keeps for the session once it is left, and draws again on
//! return (app.md, "A place keeps its thread"). The pages are held in `page_cache`, within its
//! budget, by [`Spot::key`]. Drafts, attached files and unsure sends are not part of them.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rune::Tx;

use super::direct::{self, Item};
use super::{Channel, Place, Read, State, find};
use crate::client::topics::{self, Row};
use crate::client::{Fetch, ReadError};
use crate::ui::page_cache::{Cache, Page};
use crate::ui::places::Spot;

/// Older pages read again after a return, newest page first to fill: the server says what is
/// read a row at a time, and its oldest unread alone does not (console-api.md, `unread.oldest`).
#[derive(Default)]
pub(super) struct Caught {
    /// The rows of those pages, oldest first.
    pub rows: Vec<Row>,
    /// The cursor below them: every thread from it up to the newest page is in `rows`.
    pub next: Option<i64>,
    /// No read is left to make.
    pub done: bool,
}

/// Reads the pages below the newest one, as far as a kept row from `floor` to `ceiling` may be
/// unread or have been read since: no thread older than the server's oldest unread is.
pub(super) fn catch_up(
    fetch: &dyn Fetch,
    origin: &str,
    place: &Place,
    newest: &topics::Page,
    (floor, ceiling): (u64, u64),
    shown: &AtomicBool,
) -> Caught {
    let mut caught = Caught {
        next: newest.next_before,
        done: true,
        ..Caught::default()
    };
    let until = match &newest.unread {
        Some(u) => u.oldest,
        None => Some(0),
    };
    // Kept rows the newest page does not meet are dropped, so are not read for.
    let meets = newest.topics.first().is_some_and(|r| ceiling >= r.id);
    let Some(until) = until.filter(|_| meets) else {
        return caught;
    };
    let until = i64::try_from(until.max(floor)).unwrap_or(i64::MAX);
    while let Some(at) = caught.next.filter(|at| *at > until) {
        // A page left or hidden makes no more reads: the rest are read on return.
        if !shown.load(Ordering::Relaxed) {
            caught.done = false;
            break;
        }
        let older: Result<topics::Page, ReadError> = match place {
            Place::Channel(channel, _) => topics::get(fetch, origin, channel, Some(at)),
            Place::Role(role) => crate::client::direct::get(fetch, origin, role, Some(at)),
        };
        let Ok(mut older) = older else {
            caught.done = false;
            break;
        };
        older.topics.append(&mut caught.rows);
        caught.rows = older.topics;
        caught.next = older.next_before;
    }
    caught
}

/// Tells each page whether it is on screen, for the reads it has under way.
pub(in crate::ui) fn gate(st: &mut State) {
    let on = super::unread::drawn(st) && !st.hidden;
    let top = find(st).map(|c| Arc::clone(&c.shown));
    for (_, screen) in &st.screens {
        if let super::super::Screen::Channel(c) = screen {
            let is_top = top.as_ref().is_some_and(|t| Arc::ptr_eq(t, &c.shown));
            c.shown.store(on && is_top, Ordering::Relaxed);
        }
    }
}

/// Where a kept page's list is to be put once it is laid out.
#[derive(Clone, Copy)]
pub(super) enum Scroll {
    Foot,
    /// The thread or message at the top, and where its top was from the list's.
    At(u64, f32),
}

/// The thread or message at the top of a list scrolled up from its foot, and where its top is
/// from the list's.
fn top(c: &Channel) -> Option<(u64, f32)> {
    match c.restore {
        Some(Scroll::At(id, dy)) => return Some((id, dy)),
        Some(Scroll::Foot) => return None,
        None => {}
    }
    let [y, max] = c.last.get()?;
    if y >= max - 0.5 {
        return None;
    }
    let [_, view, _, _] = c.view?;
    direct::merged(&c.rows, &c.messages)
        .into_iter()
        .map(|item| match item {
            Item::Thread(r) => r.id,
            Item::Message(p) => p.id,
        })
        .find_map(|id| {
            let [_, y, _, h] = *c.rects.get(&id)?;
            (y + h > view).then_some((id, y - view))
        })
}

/// The id a reader scrolled up is at.
pub(super) fn reader(c: &Channel) -> Option<u64> {
    top(c).map(|(id, _)| id)
}

/// The page `c` is on the stack, or has left it: then its content is kept, once, unless it was
/// never read or it was read in a session that is over (`session` is the one now, none once ended).
pub(in crate::ui) fn left(pages: &mut Cache, c: &mut Channel, on_stack: bool, session: Option<u64>) {
    if on_stack {
        c.stored = false;
        return;
    }
    // A page off the stack is not among those `gate` sees once it is dropped.
    c.shown.store(false, Ordering::Relaxed);
    if std::mem::replace(&mut c.stored, true) || session != Some(c.session) || !matches!(c.read, Read::Ready) {
        return;
    }
    let page = Page {
        rows: c.rows.clone(),
        next_before: c.next_before,
        messages: c.messages.clone(),
        threads: c.threads.clone(),
        unread_marks: c.unread_marks.clone(),
        standing: c.standing,
        unread_count: c.count,
        unread_oldest: c.oldest,
        scroll: top(c),
        messages_trimmed: false,
    };
    pages.put(Spot::Channel(c.place.clone()).key(), page);
}

/// Fills a new page `c` with what was kept of its place, if anything, before it is drawn.
pub(super) fn restore(st: &mut State, c: &mut Channel) {
    // A page just popped is kept first.
    st.prune();
    if let Some(page) = st.pages.take(&Spot::Channel(c.place.clone()).key()) {
        fill(c, page, st.kept().unwrap_or_default());
    }
}

/// The place already on screen was chosen again: the page it replaced is kept only now.
pub(super) fn again(st: &mut State) {
    let Some(key) = find(st)
        .filter(|c| matches!(c.read, Read::Loading))
        .map(|c| Spot::Channel(c.place.clone()).key())
    else {
        return;
    };
    let (page, origin) = (st.pages.take(&key), st.kept().unwrap_or_default());
    if let (Some(page), Some(c)) = (page, find(st)) {
        fill(c, page, origin);
    }
}

fn fill(c: &mut Channel, page: Page, origin: String) {
    c.read = Read::Ready;
    c.origin = origin;
    c.recheck = true;
    c.rows = page.rows;
    c.next_before = page.next_before;
    c.messages = page.messages;
    c.threads = page.threads;
    c.unread_marks = page.unread_marks;
    c.standing = page.standing;
    c.count = page.unread_count;
    c.oldest = page.unread_oldest;
    c.restore = Some(
        page.scroll
            .map_or(Scroll::Foot, |(id, dy)| Scroll::At(id, dy)),
    );
}

/// Puts a kept page's list where it was left, once it is laid out. Returns whether it did.
pub(super) fn scroll(st: &mut State, tx: &mut Tx) -> bool {
    let Some(c) = find(st) else {
        return false;
    };
    let Some(view) = c.view.filter(|_| c.laid > 0) else {
        return false;
    };
    match c.restore {
        None => return false,
        Some(Scroll::Foot) => {
            c.restore = None;
            tx.scroll_to_bottom_instant("channel-list");
            direct::check(st);
        }
        Some(Scroll::At(id, dy)) => {
            let (Some([at, _]), Some(&[_, y, _, _])) = (c.reach.get(), c.rects.get(&id)) else {
                return false;
            };
            c.restore = None;
            tx.scroll_to_instant("channel-list", 0.0, (at + y - view[1] - dy).max(0.0));
        }
    }
    true
}

#[cfg(test)]
mod tests;
