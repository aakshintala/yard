//! A channel's unread count and how a thread comes to be read (t-833): the pill and its step,
//! the dwell that reads an entry with no reply, and Mark all read.

use rune::{El, Tx, row};
use rune_kit::{ButtonVariant, Kit};

use super::{Channel, Place, Read, Screen, State, find, home, load, top_shown};
use crate::client::picture::WriteError;
use crate::client::topics::{self, Row};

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
        self.count as usize
    }

    /// Reads thread `id` here, and takes it from the count. Whether it was unread.
    fn read_row(&mut self, id: u64) -> bool {
        let Some(r) = self.rows.iter_mut().find(|r| r.id == id && r.new_replies()) else {
            return false;
        };
        r.unread = false;
        self.count = self.count.saturating_sub(1);
        true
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
/// The console's oldest unread thread may be on an older page than any loaded: it is older than
/// every entry drawn, so the step goes to it, and [`seek`] reads pages until it is drawn.
pub(super) fn step(st: &mut State, tx: &mut Tx) {
    let Some(c) = find(st) else {
        return;
    };
    let first = c.rows.first().map(|r| r.id);
    if let (Some(oldest), Some(first)) = (c.oldest, first)
        && oldest < first
        && c.next_before.is_some()
    {
        c.seek = Some(oldest);
        tx.scroll_into_view("channel-top");
        seek(st, tx);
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

/// Reads the pages of older threads, one after another, until the thread the step is going to is
/// drawn, then scrolls to it. Runs each frame; returns whether it scrolled.
pub(in crate::ui) fn seek(st: &mut State, tx: &mut Tx) -> bool {
    if !drawn(st) {
        return false;
    }
    let Some(c) = find(st) else {
        return false;
    };
    let Some(oldest) = c.seek.filter(|_| matches!(c.read, Read::Ready)) else {
        return false;
    };
    let id = oldest;
    if c.rects.contains_key(&id) {
        c.seek = None;
        c.stepped = Some(id);
        tx.scroll_into_view(format!("entry-{id}"));
        return true;
    }
    if c.rows.iter().any(|r| r.id == id) {
        // Drawn on the next frame, and placed by the one after.
        return false;
    }
    match c.next_before {
        // Not on any page: the next press goes by the threads that are loaded.
        None => c.seek = None,
        Some(_) => top_shown(st),
    }
    false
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
    // Each thread with the marker of its last post, to put back exactly what was read here.
    let marked: Vec<(u64, i64)> = due
        .iter()
        .filter_map(|id| c.rows.iter().find(|r| r.id == *id).map(|r| (r.id, r.last_at)))
        .collect();
    for &id in &due {
        c.read_row(id);
    }
    for id in &due {
        c.dwell.remove(id);
    }
    let (origin, place, reads) = (c.origin.clone(), c.place.clone(), c.reads);
    for (id, last_at) in marked {
        let (origin, place) = (origin.clone(), place.clone());
        // The root is the thread's only post, and has the thread's id.
        let work = move |fetch: &dyn crate::client::Fetch| {
            crate::client::thread::seen(fetch, &origin, id, id)
        };
        // A tell that fails leaves the thread unread: its flag comes back, and the count with it,
        // unless a read of the channel has landed since: its count is the console's, and has the
        // thread in it. A thread that has a newer post since is as that read left it.
        crate::ui::run(st, work, move |st, answer, _| {
            if answer.is_err()
                && let Some(c) = find(st).filter(|c| c.place == place)
                && let Some(r) = c.rows.iter_mut().find(|r| r.id == id && !r.unread && r.last_at == last_at)
            {
                r.unread = true;
                if c.reads == reads {
                    c.count += 1;
                }
            }
        });
    }
    true
}

/// The thread is read: opened, or its entry seen whole.
pub(super) fn read_one(st: &mut State, id: u64) {
    if let Some(c) = find(st) {
        c.read_row(id);
    }
}

/// Mark all read while its answer is out: the threads unread at the press, each with the marker
/// of its last post, and how many more the console counted on pages not loaded.
pub(in crate::ui) struct All {
    sent: Vec<(u64, i64)>,
    beyond: u32,
}

impl All {
    /// Every unread thread the press cleared.
    fn total(&self) -> u32 {
        self.sent.len() as u32 + self.beyond
    }

    /// A read of the channel's newest page that lands while the answer is out. When its count
    /// still holds every thread the press cleared, the console has not marked them yet: they stay
    /// read here, and the count is what is left. A thread that gained a post since stays unread.
    /// A smaller count is the console's after the mark, and stands as it is.
    pub(super) fn mask(&self, rows: &mut [Row], count: &mut u32, oldest: &mut Option<u64>) {
        if *count < self.total() {
            return;
        }
        let mut masked = 0;
        for r in rows.iter_mut().filter(|r| r.unread && self.sent.contains(&(r.id, r.last_at))) {
            r.unread = false;
            masked += 1;
        }
        *count = count.saturating_sub(masked + self.beyond);
        *oldest = rows.iter().find(|r| r.new_replies()).map(|r| r.id).filter(|_| *count > 0);
    }
}

/// A read of the nav that lands while Mark all read is out leaves its channel's row in the left
/// column as the press left it, as [`All::mask`] does for the channel.
pub(in crate::ui) fn nav_landed(st: &mut State) {
    let Some((place, total)) = find(st).and_then(|c| Some((c.place.clone(), c.all.as_ref()?.total()))) else {
        return;
    };
    if let Some(n) = home::unread_mut(st, &place)
        && *n >= total
    {
        *n -= total;
    }
}

/// Mark all read: every unread mark of the channel goes at the press (each row's, the pill, and
/// the channel's bold and count in the left column), and `yardd` is told every thread here is
/// read. Once it has, the channel is read again, so a thread that gained a post meanwhile stays
/// unread and the count is the console's. A tell that fails puts the marks back and says why.
pub(super) fn read_all(st: &mut State) {
    let Some(origin) = st.kept() else {
        return;
    };
    let Some(c) = find(st).filter(|c| c.all.is_none()) else {
        return;
    };
    let place = c.place.clone();
    let sent: Vec<(u64, i64)> = c
        .rows
        .iter()
        .filter(|r| r.new_replies())
        .map(|r| (r.id, r.last_at))
        .collect();
    // The unread threads on pages not loaded: the console reads them too.
    let beyond = c.count.saturating_sub(sent.len() as u32);
    let oldest = c.oldest;
    for r in c.rows.iter_mut() {
        r.unread = false;
    }
    (c.count, c.oldest, c.seek, c.line) = (0, None, None, None);
    c.all = Some(All { sent, beyond });
    let took = home::unread_mut(st, &place).map(std::mem::take).unwrap_or(0);
    let within = place.within();
    let work = move |fetch: &dyn crate::client::Fetch| topics::seen(fetch, &origin, &within);
    let back = place.clone();
    let started = crate::ui::run(st, work, move |st, answer, _| {
        settled(st, &place, answer.err(), oldest, took);
    });
    if !started {
        settled(st, &back, Some(WriteError::NoAnswer), oldest, took);
    }
}

/// The answer to Mark all read. Told, the channel is read again. Not told, the marks the press
/// cleared come back, but on a thread a read since has left read, and the line says why.
fn settled(st: &mut State, place: &Place, failed: Option<WriteError>, oldest: Option<u64>, took: u32) {
    if failed.is_some()
        && let Some(n) = home::unread_mut(st, place)
    {
        *n += took;
    }
    let Some(c) = find(st).filter(|c| c.place == *place) else {
        return;
    };
    let Some(all) = c.all.take() else {
        return;
    };
    if let Some(e) = failed {
        let mut back = 0;
        for r in c.rows.iter_mut().filter(|r| !r.unread && all.sent.contains(&(r.id, r.last_at))) {
            r.unread = true;
            back += 1;
        }
        c.count += back + all.beyond;
        c.oldest = oldest.or_else(|| c.rows.iter().find(|r| r.new_replies()).map(|r| r.id));
        c.line = Some(e.line());
    }
    load(st, None);
}
