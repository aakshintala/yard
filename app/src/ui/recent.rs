//! Recent: the owner's followed threads, in the server's latest-activity order.

mod reads;
mod rows;

use reads::*;
pub(super) use reads::{all_read, pulled, tick, written};
use rows::*;
pub(super) use rows::{divider, rows};

use std::cell::Cell;
use std::rc::Rc;

use rune::{El, ScrollPos, ScrollSpec, col, el, row, text};
use rune_kit::{Button, Kit, Spinner};

use super::{Device, Screen, State, card, home, needs};
use crate::client::inbox::Unread;
use crate::client::needs_you::Owed;
use crate::client::system::Recorded;
use crate::client::{
    nav::Nav,
    recent::{self, RecentError},
};

/// The filters of Recent, in the order their pills are drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Filter {
    All,
    Unread,
    NeedsYou,
}

pub struct Recent {
    uid: u64,
    origin: String,
    page: Option<recent::Recent>,
    pending: Option<recent::Recent>,
    nav: Option<Nav>,
    error: Option<RecentError>,
    busy: bool,
    load_number: u64,
    read_serial: u64,
    read_inbox_generation: u64,
    /// Read rows suppressed until a later Home inbox read arrives, keyed by thread.
    inbox_overrides: std::collections::HashMap<u64, (u64, u64)>,
    pulling: bool,
    offset: Rc<Cell<f32>>,
    armed: bool,
    visible: bool,
    pub(super) filter: Filter,
    unread: Option<Vec<Unread>>,
    /// The Inbox's read of the threads that need the owner, read or not: their rows.
    needs_threads: Vec<Unread>,
    unread_pending: bool,
    /// Needs you's entries and confirm cards; `None` while no read of it has landed.
    pub(super) owed: Option<Vec<Owed>>,
    pub(super) recorded: Vec<Recorded>,
    needs_pending: bool,
    pub(super) dismiss: needs::Dismissing,
}

fn find(st: &mut State, uid: u64) -> Option<&mut Recent> {
    st.screens.iter_mut().find_map(|(_, s)| match s {
        Screen::Recent(r) if r.uid == uid => Some(r),
        _ => None,
    })
}

#[cfg(test)]
pub(crate) fn loaded(st: &State) -> bool {
    matches!(st.top(), Screen::Recent(r) if r.page.is_some())
}

impl Recent {
    /// The entries Select chooses among, while it is on and on screen.
    pub(super) fn selecting(&self) -> Option<&[Owed]> {
        (self.filter == Filter::NeedsYou && needs::selecting(&self.dismiss))
            .then(|| self.owed.as_deref().unwrap_or_default())
    }
}

/// Recent on All, as choosing it opens it.
pub fn open(st: &mut State) {
    open_on(st, Filter::All);
}

/// Recent on Needs you, where a press on a confirm card's notification lands.
pub(crate) fn open_needs(st: &mut State) {
    open_on(st, Filter::NeedsYou);
}

fn open_on(st: &mut State, filter: Filter) {
    let Some(origin) = st.kept() else { return };
    st.opened += 1;
    let uid = st.opened;
    let page = st.last.recent(&origin);
    let nav = home::nav_now(st).cloned();
    super::open_place(
        st,
        Screen::Recent(Recent {
            uid,
            origin,
            page,
            pending: None,
            nav,
            error: None,
            busy: false,
            load_number: 0,
            read_serial: 0,
            read_inbox_generation: 0,
            inbox_overrides: Default::default(),
            pulling: false,
            offset: Rc::default(),
            armed: true,
            visible: true,
            filter,
            unread: None,
            needs_threads: Vec::new(),
            unread_pending: true,
            owed: None,
            recorded: Vec::new(),
            needs_pending: true,
            dismiss: needs::Dismissing::default(),
        }),
    );
    sync_inbox(st);
    needs::sync(st);
    load(st, uid, None);
}

/// Mirror Home's combined read, of Inbox and of Needs you, independently of the Recent endpoint.
pub(super) fn sync_inbox(st: &mut State) {
    let Some(home) = st.screens.iter().find_map(|(_, s)| match s {
        Screen::Home(h) => Some(h),
        _ => None,
    }) else {
        return;
    };
    let lists = match &home.read {
        home::Read::Ready(l) => Some((
            l.unread.clone(),
            l.unread_needs.clone(),
            l.needs.clone(),
            l.nav.clone(),
        )),
        _ => None,
    };
    // Before any read has landed, a list's own answer is drawn only once the nav's lands, so
    // each is still being read while Home is loading.
    let waiting = matches!(home.read, home::Read::Loading);
    let unread_pending = home.unread_pending || waiting;
    let needs_pending = home.needs_pending || waiting;
    let since = st.last.recent_inbox_serial();
    let inbox_landed = st.last.recent_inbox_landed();
    for (_, screen) in &mut st.screens {
        let Screen::Recent(r) = screen else { continue };
        r.unread_pending = unread_pending;
        r.needs_pending = needs_pending;
        if let Some((unread, threads, needs, nav)) = &lists {
            r.unread = unread.clone();
            r.needs_threads = threads.clone().unwrap_or_default();
            r.inbox_overrides
                .retain(|_, (generation, _)| *generation >= inbox_landed);
            apply_overrides(r);
            for (id, change) in st.last.recent_changes(&r.origin, since) {
                match change {
                    Some((post, clear_mark)) => {
                        let newer = [&r.page, &r.pending].into_iter().flatten().any(|page| {
                            page.topics.iter().any(|row| {
                                row.thread.id == id
                                    && row.thread.last_id.is_some_and(|last| last > post)
                            })
                        });
                        if !newer {
                            seen(r, id, post, clear_mark);
                        }
                    }
                    None => unseen(r, id),
                }
            }
            if let Some(n) = needs {
                r.owed = Some(n.topics.clone());
                r.recorded = n.recorded_answers.clone();
            }
            r.nav = Some(nav.clone());
        }
    }
}

pub fn view(r: &Recent, k: &Kit, back: bool, device: &Device) -> El {
    let wide = device.pane[0] >= super::WIDE;
    let (rows, key) = match r.filter {
        Filter::All => (all(r, k, wide, (device.now)()), "recent-list"),
        Filter::Unread => (unread(r, k, wide, (device.now)()), "recent-unread-list"),
        Filter::NeedsYou => (needs_you(r, k, wide, device), "recent-needs-list"),
    };
    // At most 1000 points wide and centred in the card; the scroll area below stays the card's
    // full width.
    let list = col()
        .key("recent-rows")
        .w_full()
        .max_w(1000.0)
        .children(r.pulling.then(|| {
            row().w_full().justify_center().py(8.0).child(
                Spinner::new()
                    .size(18.0)
                    .color(k.c.text_muted)
                    .build(k)
                    .key("recent-pull-spinner"),
            )
        }))
        .children(rows);
    let offset = Rc::clone(&r.offset);
    let list = col()
        .key(key)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .always_bounce_y(true)
        .on_scroll_offset(move |at: ScrollPos| offset.set(at.offset[1]))
        .child(row().w_full().justify_center().child(list));
    // The card's clip is inside its hairline: a swipe's Dismiss at the list's edge keeps 1 in.
    let list = list.pr(if card::on(device) { 1.0 } else { 0.0 });
    col()
        .key("recent-page")
        .w_full()
        .h_full()
        .child(head(r, k, back, wide, device))
        .children(card::on(device).then(|| card::rule(device, k)))
        .child(card::follow(list, device))
        .children(
            r.selecting()
                .filter(|_| wide)
                .map(|owed| needs::bar(owed, &r.dismiss, false, k)),
        )
}

#[cfg(test)]
#[path = "recent_activity_tests.rs"]
mod activity_tests;

#[cfg(test)]
mod tests;
