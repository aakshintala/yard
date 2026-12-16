//! A channel's unread count and how a thread comes to be read (t-833): the pill and its step,
//! the dwell that reads an entry with no reply, and Mark all read.

use rune::Tx;

use super::{Read, Screen, State, find};
use crate::client::topics;

/// Scrolls to the oldest unread entry wholly above the view, else to the oldest wholly below it.
pub(super) fn step(st: &mut State, tx: &mut Tx) {
    let Some(c) = find(st) else {
        return;
    };
    let Some([_, top, _, h]) = c.view else {
        return;
    };
    let unseen = c.unseen();
    let at = |id: &u64| c.rects.get(id).copied();
    let above = unseen
        .iter()
        .find(|id| at(id).is_some_and(|[_, y, _, rh]| y + rh <= top));
    let below = || {
        unseen
            .iter()
            .find(|id| at(id).is_some_and(|[_, y, _, _]| y >= top + h))
    };
    if let Some(&id) = above.or_else(below) {
        c.stepped = Some(id);
        tx.scroll_into_view(format!("entry-{id}"));
    }
}

/// How long an entry with no reply has its foot on screen before its thread is read.
const DWELL: f64 = 1.0;

/// The channel is drawn: on top, or beside the thread in the rail.
fn drawn(st: &State) -> bool {
    matches!(st.top(), Screen::Channel(_)) || (crate::ui::thread(st.top()) && !crate::ui::rail_covers(st))
}

/// Reads each unread thread with no reply whose entry's foot has been on screen for
/// [`DWELL`]: its entry shows its only post. Runs each frame; returns whether one was read.
pub(in crate::ui) fn dwell(st: &mut State, now: f64, tx: &mut Tx) -> bool {
    let shown = drawn(st);
    let Some(c) = find(st) else {
        return false;
    };
    let view = c.view.filter(|_| shown && matches!(c.read, Read::Ready));
    let on_screen: Vec<u64> = c
        .rows
        .iter()
        .filter(|r| r.new_replies() && r.replies == 0)
        .filter(|r| {
            let foot = c.feet.get(&r.id).map(|[_, y, _, fh]| y + fh);
            matches!((view, foot), (Some([_, top, _, h]), Some(foot)) if foot > top && foot <= top + h + 0.5)
        })
        .map(|r| r.id)
        .collect();
    c.dwell.retain(|id, _| on_screen.contains(id));
    let mut due = Vec::new();
    for id in on_screen {
        let since = *c.dwell.entry(id).or_insert(now);
        if now - since >= DWELL {
            due.push(id);
        } else {
            tx.wake_at(since + DWELL);
        }
    }
    if due.is_empty() {
        return false;
    }
    for r in c.rows.iter_mut().filter(|r| due.contains(&r.id)) {
        r.unread = false;
    }
    for id in &due {
        c.dwell.remove(id);
    }
    let origin = c.origin.clone();
    for id in due {
        let origin = origin.clone();
        // The root is the thread's only post, and has the thread's id. A failed tell leaves
        // the thread unread at the next read, which shows the entry's dot again.
        let work = move |fetch: &dyn crate::client::Fetch| {
            crate::client::thread::seen(fetch, &origin, id, id)
        };
        crate::ui::run(st, work, |_, _, _| {});
    }
    true
}

/// The thread is read: opened, or its entry seen whole.
pub(super) fn read_one(st: &mut State, id: u64) {
    if let Some(r) = find(st).and_then(|c| c.rows.iter_mut().find(|r| r.id == id)) {
        r.unread = false;
    }
}

/// Mark all read: tells `yardd` every thread here is read, and clears the count once it has.
pub(super) fn read_all(st: &mut State) {
    let (Some(c), Some(origin)) = (find(st).map(|c| c.place.clone()), st.kept()) else {
        return;
    };
    let within = c.within();
    let work = move |fetch: &dyn crate::client::Fetch| topics::seen(fetch, &origin, &within);
    crate::ui::run(st, work, move |st, answer, _| {
        if answer.is_ok()
            && let Some(open) = find(st).filter(|o| o.place == c)
        {
            for r in &mut open.rows {
                r.unread = false;
            }
        }
    });
}
