//! A channel's unread count and how a thread comes to be read (t-833): the pill and its step,
//! the dwell that reads an entry with no reply, and Mark all read.

use rune::{El, Tx, row};
use rune_kit::{ButtonVariant, Kit};

use super::{Channel, Read, Screen, State, find, load, top_shown};
use crate::client::topics;

impl Channel {
    /// The loaded threads that are unread, in the order drawn.
    pub fn unseen(&self) -> Vec<u64> {
        self.rows
            .iter()
            .filter(|r| r.new_replies())
            .map(|r| r.id)
            .collect()
    }

    /// Every unread thread in the channel, loaded or not: it moves only when a thread is read or
    /// a post arrives, never with scrolling or with a page of older threads loading.
    pub fn unread(&self) -> usize {
        self.unseen().len() + self.unloaded as usize
    }
}

/// The pill at the top of the channel while it holds an unread thread: the count, which steps
/// to one, and Mark all read. It floats under the header, over the list.
pub(super) fn pill(c: &Channel, k: &Kit) -> Option<El> {
    let words = match c.unread() {
        0 => return None,
        1 => "↑ 1 unread thread".to_owned(),
        n => format!("↑ {n} unread threads"),
    };
    let both = row()
        .min_w(0.0)
        .shrink()
        .gap(8.0)
        .center_y()
        .px(8.0)
        .py(4.0)
        .radius(20.0)
        .fill(k.c.bg_base)
        .border(1.0, k.c.border_muted)
        .shadow(4.0, 16.0, k.c.text_base.alpha(0.15))
        .child(
            crate::ui::wrapping(words, k, |b| b.variant(ButtonVariant::Outline).on_press(step))
                .key("new-replies"),
        )
        .child(
            crate::ui::wrapping("Mark all read".into(), k, |b| {
                b.variant(ButtonVariant::Ghost).on_press(read_all)
            })
            .key("mark-all-read"),
        );
    Some(
        row()
            .key("unread-pill")
            .pin(Some(8.0), Some(8.0), Some(8.0), None)
            .justify_center()
            .child(both),
    )
}

/// Scrolls to the oldest unread entry wholly above the view, else to the oldest wholly below it.
/// Threads not loaded are older than every one that is, so they come first: it scrolls to the top,
/// which reads the page of older threads, and the next press goes on from there.
pub(super) fn step(st: &mut State, tx: &mut Tx) {
    let Some(c) = find(st) else {
        return;
    };
    if c.unloaded > 0 && c.next_before.is_some() {
        tx.scroll_into_view("channel-top");
        // The list may not have been laid out twice yet, which its own top-of-list read waits for.
        top_shown(st);
        return;
    }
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
    let (origin, place, round) = (c.origin.clone(), c.place.clone(), c.round);
    for id in due {
        let (origin, place) = (origin.clone(), place.clone());
        // The root is the thread's only post, and has the thread's id.
        let work = move |fetch: &dyn crate::client::Fetch| {
            crate::client::thread::seen(fetch, &origin, id, id)
        };
        // A tell that fails leaves the thread unread, so its count and the pill come back,
        // unless a read of the channel has landed since and said what the console holds.
        crate::ui::run(st, work, move |st, answer, _| {
            if answer.is_err()
                && let Some(c) = find(st).filter(|c| c.place == place && c.round == round)
                && let Some(r) = c.rows.iter_mut().find(|r| r.id == id && !r.unread)
            {
                r.unread = true;
            }
        });
    }
    true
}

/// The thread is read: opened, or its entry seen whole.
pub(super) fn read_one(st: &mut State, id: u64) {
    if let Some(r) = find(st).and_then(|c| c.rows.iter_mut().find(|r| r.id == id)) {
        r.unread = false;
    }
}

/// Mark all read: tells `yardd` every thread here is read. Once it has, the threads that were
/// unread when it was sent are read here and the channel is read again, so a thread that
/// gained a post meanwhile stays unread and the count is the console's.
pub(super) fn read_all(st: &mut State) {
    let Some(origin) = st.kept() else {
        return;
    };
    let Some(c) = find(st) else {
        return;
    };
    let place = c.place.clone();
    let sent: Vec<(u64, i64)> = c
        .rows
        .iter()
        .filter(|r| r.new_replies())
        .map(|r| (r.id, r.last_at))
        .collect();
    let within = place.within();
    let work = move |fetch: &dyn crate::client::Fetch| topics::seen(fetch, &origin, &within);
    crate::ui::run(st, work, move |st, answer, _| {
        if answer.is_err() {
            return;
        }
        if let Some(open) = find(st).filter(|o| o.place == place) {
            for r in open.rows.iter_mut().filter(|r| sent.contains(&(r.id, r.last_at))) {
                r.unread = false;
            }
            open.unloaded = 0;
            load(st, None);
        }
    });
}
