//! What a channel or a Direct page keeps for the session once it is left, and draws again on
//! return (app.md, "A place keeps its thread"). The pages are held in `page_cache`, within its
//! budget, by [`Spot::key`]. Drafts, attached files and unsure sends are not part of them.

use rune::Tx;

use super::direct::{self, Item};
use super::{Channel, Read, State, find};
use crate::ui::page_cache::{Cache, Page};
use crate::ui::places::Spot;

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
/// never read or the session has ended.
pub(in crate::ui) fn left(pages: &mut Cache, c: &mut Channel, on_stack: bool, ended: bool) {
    if on_stack {
        c.stored = false;
        return;
    }
    if std::mem::replace(&mut c.stored, true) || ended || !matches!(c.read, Read::Ready) {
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
