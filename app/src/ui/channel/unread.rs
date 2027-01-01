//! A channel's unread count and how a thread comes to be read (t-833): the pill and its step,
//! the dwell that reads an entry with no reply, and Mark all read.

use rune::{El, Tx, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::{Channel, Place, Read, Screen, State, find, home, load, names_of, rows, top_shown};
use crate::client::picture::WriteError;
use crate::client::topics::{self, Row};

impl Channel {
    /// The loaded threads that are unread, in the order drawn: the rows, and in a Direct
    /// conversation each message with an unread thread, by its time (D-998-1).
    pub(crate) fn unseen(&self) -> Vec<u64> {
        let mut ids: Vec<u64> = self
            .rows
            .iter()
            .filter(|r| r.new_replies())
            .map(|r| r.id)
            .chain(
                self.threads
                    .iter()
                    .filter(|t| t.unread > 0 || t.marked)
                    .map(|t| t.root),
            )
            .chain(self.marked_alone())
            .collect();
        if !self.threads.is_empty() || !self.unread_marks.is_empty() {
            ids.sort_unstable();
        }
        ids
    }

    /// The marked messages of a Direct conversation that have no thread.
    fn marked_alone(&self) -> impl Iterator<Item = u64> + '_ {
        let alone = |id: &u64| self.threads.iter().all(|t| t.root != *id);
        self.unread_marks.iter().copied().filter(alone)
    }

    /// Every unread thread in the channel, loaded or not: it moves only when a thread is read or
    /// a post arrives, never with scrolling or with a page of older threads loading.
    pub(crate) fn unread(&self) -> usize {
        self.count as usize
    }

    /// Reads thread `id` here, and takes it from the count. Whether it was unread.
    fn read_row(&mut self, id: u64) -> bool {
        let marked = self.unread_marks.iter().position(|m| *m == id);
        let marked = marked.map(|i| self.unread_marks.remove(i)).is_some();
        if let Some(t) = self
            .threads
            .iter_mut()
            .find(|t| t.root == id && (t.unread > 0 || t.marked))
        {
            (t.unread, t.marked) = (0, false);
            self.count = self.count.saturating_sub(1);
            return true;
        }
        let Some(r) = self.rows.iter_mut().find(|r| r.id == id && r.new_replies()) else {
            // A marked message with no thread.
            if marked {
                self.count = self.count.saturating_sub(1);
            }
            return marked;
        };
        (r.unread, r.marked) = (false, false);
        self.count = self.count.saturating_sub(1);
        true
    }
}

/// The pill at the top of the channel while it holds an unread thread: the count, which steps
/// to one, and Mark all read. It floats under the header, over the list.
pub(super) fn pill(c: &Channel, k: &Kit) -> Option<El> {
    let words = match c.unread() {
        0 => return None,
        1 => "1 unread thread".to_owned(),
        n => format!("{n} unread threads"),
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
            // The arrow says the thread is above; drawn, with the words free to wrap.
            Button::new(words.clone())
                .variant(ButtonVariant::Outline)
                .on_press(step)
                .label_with(move |font, ink| {
                    row()
                        .gap(4.0)
                        .center_y()
                        .min_w(0.0)
                        .child(crate::ui::icons::mark(
                            &crate::ui::icons::SEND,
                            font.size,
                            ink,
                        ))
                        .child(text(words).font(font).color(ink).wrap().min_w(0.0))
                })
                .build(k)
                .h_fit()
                .min_h(k.text_size(24.0))
                .min_w(0.0)
                .shrink()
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
    // The oldest may be a message of a Direct conversation with a thread: loaded, not a page back.
    if let (Some(oldest), Some(first)) = (c.oldest, first)
        && oldest < first
        && c.next_before.is_some()
        && !c.threads.iter().any(|t| t.root == oldest)
        && !c.unread_marks.contains(&oldest)
        && c.standing != Some(oldest)
    {
        c.clear_seek();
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
    // A row away from the screen is not laid out: it is above or below by its place in the list.
    let order: Vec<u64> = rows::ids(c).collect();
    let near = |id: &u64| c.near.contains(id);
    let (first, last) = (order.iter().position(near), order.iter().rposition(near));
    let place = |id: &u64| order.iter().position(|o| o == id);
    let above = unseen.iter().find(|id| {
        if near(id) {
            at(id).is_some_and(|[_, y, _, rh]| y + rh <= top)
        } else {
            matches!((place(id), first), (Some(p), Some(f)) if p < f)
        }
    });
    let below = || {
        unseen.iter().find(|id| {
            if near(id) {
                at(id).is_some_and(|[_, y, _, _]| y >= top + h)
            } else {
                matches!((place(id), last), (Some(p), Some(l)) if p > l)
            }
        })
    };
    if let Some(&id) = above.or_else(below) {
        c.stepped = Some(id);
        if let Some(key) = rows::key(c, id) {
            tx.scroll_into_view(key);
        }
    }
}

/// Reads the pages of older threads, one after another, until the thread the step is going to is
/// drawn, then scrolls to it. Runs each frame; returns whether it scrolled.
pub(in crate::ui) fn seek(st: &mut State, tx: &mut Tx) -> bool {
    if !drawn(st) {
        return false;
    }
    let now = st.clock;
    let Some(c) = find(st) else {
        return false;
    };
    // A link to a post goes to it, not to where the page was left.
    if c.goto.is_some() {
        c.restore = None;
    }
    if c.restore.is_some() {
        return super::visit::scroll(st, tx);
    }
    if let Some(due) = c.seek_due.filter(|_| !c.seek_scrolled()) {
        if now < due {
            tx.wake_at(due);
            return false;
        } else {
            c.seek_due = None;
        }
    }
    if let Some(post) = c.goto {
        if !matches!(c.read, Read::Ready) || c.laid < 2 {
            return false;
        }
        let found = c.messages.iter().any(|m| m.id == post);
        // A post that arrived since the page was kept is in the read that is out.
        if !found && c.fresh.is_some() {
            return false;
        }
        c.goto = None;
        if let Some(key) = rows::key(c, post).filter(|_| found) {
            tx.scroll_into_view(key);
            return true;
        }
    }
    let Some(oldest) = c.seek.filter(|_| matches!(c.read, Read::Ready)) else {
        return false;
    };
    let id = oldest;
    if let Some(key) = rows::key(c, id) {
        c.clear_seek();
        c.stepped = Some(id);
        tx.scroll_into_view(key);
        return true;
    }
    match c.next_before {
        // Not on any page: the next press goes by the threads that are loaded.
        None => c.clear_seek(),
        Some(_) => top_shown(st),
    }
    false
}

/// How long an entry with no reply has its foot on screen before its thread is read.
const DWELL: f64 = 1.0;

/// The channel is drawn: on top, or beside the thread or role's sheet in the rail.
pub(super) fn drawn(st: &State) -> bool {
    let beside = matches!(st.conversation_top(), Screen::Thread(_) | Screen::Sheet(_));
    matches!(st.conversation_top(), Screen::Channel(_)) || (beside && !crate::ui::rail_covers(st))
}

/// Reads each unread thread with no reply whose entry's foot has been on screen for
/// [`DWELL`]: its entry shows its only post. A marked one is not read this way. Runs each frame; returns whether one was read.
pub(in crate::ui) fn dwell(st: &mut State, now: f64, tx: &mut Tx) -> bool {
    let shown = drawn(st);
    let Some(c) = find(st) else {
        return false;
    };
    let placed = c.restore.is_none();
    let view = c
        .view
        .filter(|_| shown && placed && matches!(c.read, Read::Ready));
    let on_screen: Vec<u64> = c
        .rows
        .iter()
        .filter(|r| r.new_replies() && r.replies == 0 && !r.marked)
        // A row away from the screen keeps the place it was last laid out at.
        .filter(|r| c.near.contains(&r.id))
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
        .filter_map(|id| {
            c.rows
                .iter()
                .find(|r| r.id == *id)
                .map(|r| (r.id, r.last_at))
        })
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
        let version = st.last.recent_unread_version(&origin, id);
        let from = origin.clone();
        // The root is the thread's only post, and has the thread's id.
        let work = move |fetch: &dyn crate::client::Fetch| {
            crate::client::thread::seen(fetch, &from, id, id, 0)
        };
        // A tell that fails leaves the thread unread: its flag comes back, and the count with it,
        // unless a read of the channel has landed since: its count is the console's, and has the
        // thread in it. A thread that has a newer post since is as that read left it.
        crate::ui::run(st, work, move |st, answer, _| {
            if answer.is_ok() && st.last.recent_unread_version(&origin, id) == version {
                crate::ui::recent::written(st, &origin, id, Some((id, false)));
            }
            if answer.is_err()
                && let Some(c) = find(st).filter(|c| c.place == place)
                && let Some(r) = c
                    .rows
                    .iter_mut()
                    .find(|r| r.id == id && !r.unread && r.last_at == last_at)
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
        // Read by its own write while Mark all read is out: a failed bulk write must not mark it
        // unread again.
        if let Some(all) = c.all.as_mut()
            && let Some(i) = all.sent.iter().position(|(t, _)| *t == id)
        {
            all.sent.remove(i);
        }
    }
}

/// Mark all read while its answer is out: the threads unread at the press, each with the marker
/// of its last post, and how many more the console counted on pages not loaded.
pub(in crate::ui) struct All {
    sent: Vec<(u64, i64)>,
    beyond: u32,
    /// The id of the oldest thread loaded at the press: an older page that loads since holds
    /// only threads the press cleared (those it counted in `beyond`).
    floor: Option<u64>,
    /// The newest last post of any thread loaded at the press: an older thread with a post newer
    /// than this gained it since, and is not one the press cleared.
    bound: i64,
    /// Threads of an older page that were unread when it landed, and are held read here.
    older: Vec<u64>,
    /// The last read of the newest page left the console's count as it was: the console had
    /// marked the channel by then, so a failed tell has nothing to put back.
    known: bool,
}

impl All {
    /// A read of the channel's newest page that lands while the answer is out. A cleared thread
    /// still unread in it, with the marker it had at the press, is one the console has not marked
    /// yet: it stays read here, and the count is what is left. When none is, the console has
    /// marked the channel (or each thread gained a post) and its count stands as it is.
    pub(super) fn mask(&mut self, rows: &mut [Row], count: &mut u32, oldest: &mut Option<u64>) {
        let masked = self.hide(rows);
        let unmarked =
            masked > 0 || (self.sent.is_empty() && self.beyond > 0 && *count >= self.beyond);
        self.known = !unmarked;
        if unmarked {
            *count = count.saturating_sub(masked + self.beyond);
            *oldest = rows
                .iter()
                .find(|r| r.new_replies())
                .map(|r| r.id)
                .filter(|_| *count > 0);
        }
    }

    /// A page of older threads lands: those the press counted but had not loaded are read here.
    pub(super) fn hide_older(&mut self, rows: &mut [Row]) {
        self.hide(rows);
        let Some(floor) = self.floor else {
            return;
        };
        for r in rows
            .iter_mut()
            .filter(|r| r.unread && r.id < floor && r.last_at <= self.bound)
        {
            r.unread = false;
            self.older.push(r.id);
        }
    }

    /// Reads, in `rows`, each thread the press cleared that has not gained a post. How many.
    pub(super) fn hide(&self, rows: &mut [Row]) -> u32 {
        let mut masked = 0;
        for r in rows
            .iter_mut()
            .filter(|r| r.unread && self.sent.contains(&(r.id, r.last_at)))
        {
            r.unread = false;
            masked += 1;
        }
        masked
    }
}

/// A read of the nav gives the open page its roles. One that lands while Mark all read is out, or that was out when it answered,
/// leaves its channel's row in the left column as the channel shows it: the nav cannot tell
/// the threads the press cleared from a post that came since, the channel's own read can.
pub(in crate::ui) fn nav_landed(st: &mut State) {
    let nav = home::nav_now(st).cloned();
    let Some(c) = find(st) else {
        return;
    };
    // Names and routing are refreshed for the composer; unread counts remain the channel's own.
    // A role now retired loses its Direct row, which would keep it in the `@` list.
    if let Some(nav) = nav
        && let Some(shown) = c.nav.as_mut()
        && nav.names_a_role()
    {
        shown.direct.retain(|d| !nav.retired.contains_key(&d.role));
        shown.triage.clone_from(&nav.triage);
        if let Place::Channel(topics::Channel::Work(slug), _) = &c.place
            && let Some(incoming) = nav.works.iter().find(|w| &w.slug == slug)
            && let Some(work) = shown.works.iter_mut().find(|w| &w.slug == slug)
        {
            work.answers.clone_from(&incoming.answers);
        }
        shown.roles = nav.roles;
        shown.retired = nav.retired;
        c.names = names_of(&c.place, Some(shown));
    }
    if c.all.is_none() && !c.nav_hold {
        return;
    }
    let (place, count) = (c.place.clone(), c.count);
    if c.all.is_none() {
        c.nav_hold = false;
    }
    if let Some(n) = home::unread_mut(st, &place) {
        *n = count;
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
    c.nav_hold = false;
    let bound = c.rows.iter().map(|r| r.last_at).max().unwrap_or(i64::MIN);
    let floor = c.rows.first().map(|r| r.id);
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
    c.clear_seek();
    (c.count, c.oldest, c.line) = (0, None, None);
    c.all = Some(All {
        sent,
        beyond,
        floor,
        bound,
        older: Vec::new(),
        known: false,
    });
    let took = home::unread_mut(st, &place)
        .map(std::mem::take)
        .unwrap_or(0);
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
fn settled(
    st: &mut State,
    place: &Place,
    failed: Option<WriteError>,
    oldest: Option<u64>,
    took: u32,
) {
    let Some(c) = find(st).filter(|c| c.place == *place) else {
        if failed.is_some()
            && let Some(n) = home::unread_mut(st, place)
        {
            *n += took;
        }
        return;
    };
    let Some(all) = c.all.take() else {
        return;
    };
    let failed_before = failed.is_some();
    if let Some(e) = failed {
        // A read that landed since saw the console's count, whole: nothing is put back by hand.
        if !all.known {
            for r in c
                .rows
                .iter_mut()
                .filter(|r| !r.unread && all.sent.contains(&(r.id, r.last_at)))
            {
                r.unread = true;
                c.count += 1;
            }
            for r in c.rows.iter_mut().filter(|r| all.older.contains(&r.id)) {
                r.unread = true;
            }
            c.count += all.beyond;
            c.oldest = oldest.or_else(|| c.rows.iter().find(|r| r.new_replies()).map(|r| r.id));
        }
        c.line = Some(e.line());
    }
    let count = c.count;
    // A nav read out now began before the write, and lands with the old count.
    let busy = home::reading(st);
    if let Some(c) = find(st) {
        c.nav_hold = busy;
    }
    if failed_before && let Some(n) = home::unread_mut(st, place) {
        *n = count;
    }
    load(st, None);
}
