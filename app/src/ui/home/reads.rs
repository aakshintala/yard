//! Home's polling: the reads of its lists on the page's schedule, the retries and the give-up of
//! one that never lands, the pulls to refresh, and what each answer does as it lands.

use super::{Early, Home, Lists, Read, TITLE_GONE, find};
use crate::client::ReadError;
use crate::client::inbox;
use crate::client::nav;
use crate::client::needs_you::{self, NeedsYou};
use crate::ui::{Screen, State, channel, mark, needs};

/// The page's schedule: the lists are read again every 10 seconds.
pub(crate) const EVERY: f64 = 10.0;
/// How soon the timed read looks again when the last one has not landed.
const RECHECK: f64 = 1.0;
/// How long a read may be out before it is given up and read again (t-1258): its three requests
/// at the client's limit each, and some. A given-up read counts as a failed one; its answer, if it
/// ever lands, is dropped.
pub(super) const OUT_LIMIT: f64 = 3.0 * crate::client::LIMIT.as_secs_f64() + 5.0;
/// Failed reads in a row before Down shows, whether or not one has landed: the first and two
/// retries.
pub(in crate::ui) const TRIES: u32 = 3;
/// The wait before the retry after `fails` failed reads in a row: 1, 2, 4, 8 seconds, then the
/// page's own schedule, [`EVERY`].
pub(in crate::ui) fn backoff(fails: u32) -> f64 {
    f64::from(1u32 << fails.saturating_sub(1).min(4)).min(EVERY)
}

/// Home's lists, read again. What is drawn stays until the answer lands, except a failed read,
/// which shows Loading. The address field owns the shared read attempt while it is open: Home
/// must neither replace that attempt nor change the failed page beneath it.
pub(crate) fn refresh(st: &mut State) {
    if matches!(st.top(), Screen::Field(_)) {
        return;
    }
    let Some(home) = find(st) else {
        return;
    };
    if !matches!(home.read, Read::Ready(_)) {
        home.read = Read::Loading;
    }
    reread(st);
}

/// Start a pull read immediately, superseding a timed read but not another pull.
pub(in crate::ui) fn pull_read(st: &mut State) -> bool {
    begin_pull(st, false)
}

/// Start a pull read from Recent, marking its spinner apart from Home's left list.
pub(in crate::ui) fn pull_inbox_read(st: &mut State) -> bool {
    begin_pull(st, true)
}

pub(super) fn begin_pull(st: &mut State, inbox: bool) -> bool {
    if matches!(st.top(), Screen::Field(_)) {
        return false;
    }
    let Some(home) = find(st) else { return false };
    if home.busy || home.inbox_busy {
        return false;
    }
    home.reading = None;
    home.busy = !inbox;
    home.inbox_busy = inbox;
    // Keep a failed page visible during the pull, just as a ready page is kept.
    reread(st);
    true
}

/// The read on the page's schedule. It waits while the last read has not landed: three reads in
/// a row can take longer than [`EVERY`], and an answer superseded before it lands is never
/// drawn. A read out longer than [`OUT_LIMIT`] is given up as failed and read again, so one
/// answer that never lands does not stop Home's reads (t-1258). Returns whether a read started.
pub(in crate::ui) fn tick(st: &mut State) -> bool {
    if matches!(st.top(), Screen::Field(_)) {
        return false;
    }
    if waiting(st, false) {
        st.due = Some(st.clock + RECHECK);
        return false;
    }
    refresh(st);
    true
}

/// Whether Home's last read is out and still within [`OUT_LIMIT`]. One past it is given up here:
/// counted as failed, and no longer waited on. With the window `closed` the frame clock stands
/// still, so the limit is counted in the ticks that found the read out, [`EVERY`] apart.
fn waiting(st: &mut State, closed: bool) -> bool {
    let (attempt, clock) = (st.attempt, st.clock);
    let Some(home) = find(st) else {
        return false;
    };
    if home.reading != Some(attempt) && !home.needs_pending && !home.unread_pending {
        return false;
    }
    let age = if closed {
        home.skipped += 1;
        f64::from(home.skipped) * EVERY
    } else {
        clock - home.since
    };
    if age < OUT_LIMIT {
        return true;
    }
    eprintln!("yard-app: a Home read got no answer in {OUT_LIMIT} s, read again");
    home.reading = None;
    home.busy = false;
    home.inbox_busy = false;
    failed(home);
    false
}

/// Counts a failed or given-up read: Down shows after [`TRIES`] in a row, with or without a read
/// that landed before. Returns how soon to read again.
fn failed(home: &mut Home) -> f64 {
    home.fails += 1;
    if home.fails >= TRIES {
        home.down = true;
    }
    retry(home)
}

/// Counts a read answered 401 `sign_in`. It is an answer, not an outage: it clears Down and the
/// failed count, as any answer does, and the retry waits as after a failed read. Returns how
/// soon to read again.
fn refused(home: &mut Home) -> f64 {
    home.fails = 0;
    home.down = false;
    retry(home)
}

/// How soon to read again after a read that did not land: [`backoff`] of the reads since the
/// last one that did.
fn retry(home: &mut Home) -> f64 {
    home.misses += 1;
    backoff(home.misses)
}

/// The app came back to the screen or the front: Home reads again at once, whatever its health,
/// giving up the read that is out (it may hang on a connection from before a network change).
pub(in crate::ui) fn foreground(st: &mut State) {
    refresh(st);
}

/// The read while the window is closed (D-307-1, point 6): the nav alone, for the Dock count.
/// Needs you and the inbox are not asked; the tickets count comes with the nav. Like [`tick`], it waits while a read has not landed.
/// Returns whether a read started.
pub(in crate::ui) fn tick_nav(st: &mut State) -> bool {
    if matches!(st.top(), Screen::Field(_)) {
        return false;
    }
    if waiting(st, true) {
        return false;
    }
    let (attempt, clock) = (st.attempt, st.clock);
    let Some(home) = find(st) else {
        return false;
    };
    let origin = home.origin.clone();
    home.reading = Some(attempt + 1);
    home.since = clock;
    home.skipped = 0;
    crate::ui::read(st, origin, nav::get, |st, origin, answer| {
        let Some(home) = find(st) else {
            return;
        };
        home.reading = None;
        match answer {
            Ok(nav) => {
                let count = crate::ui::mac::count(&nav);
                let landed = nav.clone();
                if let Read::Ready(lists) = &mut home.read {
                    lists.tickets = nav.open_tickets.or(lists.tickets);
                    lists.nav = nav;
                }
                channel::nav_landed(st);
                crate::ui::thread::nav_landed(st, &origin, &landed);
                crate::ui::mac::badge(st, count);
            }
            Err(e) => eprintln!("yard-app: the nav failed to read: {e:?}"),
        }
    });
    true
}

/// Reads the lists again and changes nothing drawn until the answer lands. The nav is the read
/// that must answer, and gives the tickets count; Needs you keeps what it showed when its read
/// fails.
fn reread(st: &mut State) {
    st.last.start_recent_inbox();
    let (next, clock) = (st.attempt + 1, st.clock);
    let Some(home) = find(st) else {
        return;
    };
    home.reading = Some(next);
    home.early = Early::default();
    home.needs_pending = true;
    home.unread_pending = true;
    home.since = clock;
    home.skipped = 0;
    let origin = home.origin.clone();
    st.due = Some(st.clock + EVERY);
    // The three reads go at once, not one after another, so a cold start waits on the slowest
    // of them rather than their sum, and the nav draws without waiting for the other two
    // (t-1189, P-9450).
    let get = |fetch: &dyn crate::client::Fetch, origin: &str| {
        let nav = nav::get(fetch, origin)?;
        Ok(Lists {
            tickets: nav.open_tickets,
            nav,
            needs: None,
            unread: None,
            unread_needs: None,
        })
    };
    crate::ui::read(st, origin, get, |st, _, answer| {
        let Some(home) = find(st) else {
            return;
        };
        home.reading = None;
        finish_pull(home);
        match &answer {
            Ok(_) => {
                home.down = false;
                home.fails = 0;
                home.misses = 0;
            }
            Err(ReadError::SignIn) => {
                let wait = refused(home);
                // Yard answered, so the failed view ("Could not reach Yard") goes back to
                // Loading; a page that landed before keeps what it showed.
                if matches!(home.read, Read::Failed) {
                    home.read = Read::Loading;
                }
                st.due = Some(st.clock + wait);
            }
            Err(_) => {
                let wait = failed(home);
                st.due = Some(st.clock + wait);
            }
        }
        let Some(home) = find(st) else {
            return;
        };
        match answer {
            Ok(mut lists) => {
                home.nav_landed = true;
                let origin = home.origin.clone();
                channel::direct::hold(st, &mut lists.nav);
                mark::want(st, &origin, &lists.nav);
                let Some(home) = find(st) else {
                    return;
                };
                // What the other two reads answered before the nav lands now; else the last
                // list stays until they do.
                let early = std::mem::take(&mut home.early);
                lists.needs = early.needs.flatten();
                if let Some(inbox) = early.unread.flatten() {
                    lists.unread = Some(inbox.unread);
                    lists.unread_needs = Some(inbox.needs);
                }
                if let Read::Ready(last) = &home.read {
                    lists.needs = lists.needs.or_else(|| last.needs.clone());
                    lists.tickets = lists.tickets.or(last.tickets);
                    lists.unread = lists.unread.or_else(|| last.unread.clone());
                    lists.unread_needs = lists.unread_needs.or_else(|| last.unread_needs.clone());
                }
                let count = crate::ui::mac::count(&lists.nav);
                let landed = lists.nav.clone();
                let has_needs = lists.needs.is_some();
                home.read = Read::Ready(lists);
                if has_needs {
                    land_needs(st);
                }
                super::super::recent::sync_inbox(st);
                crate::ui::skills::connected(st, &origin);
                channel::nav_landed(st);
                crate::ui::thread::nav_landed(st, &origin, &landed);
                crate::ui::mac::badge(st, count);
            }
            // A read that fails after one that landed keeps what is drawn, and one before any
            // keeps Loading until Down shows; either way it is said, and read again after the
            // backoff (`due` is already set).
            Err(e) => {
                eprintln!("yard-app: the nav failed to read, read again: {e:?}");
                if home.down && !matches!(home.read, Read::Ready(_)) {
                    home.read = Read::Failed;
                }
                super::super::recent::sync_inbox(st);
            }
        }
    });
    let origin = find(st).map(|h| h.origin.clone()).unwrap_or_default();
    crate::ui::part(
        st,
        origin.clone(),
        |f, o| needs_you::get(f, o),
        needs_landed,
    );
    crate::ui::part(st, origin, inbox::get, unread_landed);
    super::availability::poll(st);
}

/// Clear a pull only when every read in its pass has landed or failed.
fn finish_pull(home: &mut Home) {
    if home.reading.is_none() && !home.needs_pending && !home.unread_pending {
        home.busy = false;
        home.inbox_busy = false;
    }
}

/// Needs you's read of this pass landed (`None`: it failed and the last list stays).
fn needs_landed(st: &mut State, got: Option<NeedsYou>) {
    // Only a read of Needs you says what a confirm card's write came to.
    if let Some(n) = &got {
        st.confirms.landed_on(&n.recorded_answers);
    }
    let Some(home) = find(st) else { return };
    home.needs_pending = false;
    finish_pull(home);
    let Read::Ready(lists) = &mut home.read else {
        home.early.needs = Some(got);
        super::super::recent::sync_inbox(st);
        return;
    };
    if let Some(n) = got {
        lists.needs = Some(n);
    }
    super::super::recent::sync_inbox(st);
    land_needs(st);
}

/// Inbox's Unread read of this pass landed.
fn unread_landed(st: &mut State, got: Option<inbox::Inbox>) {
    if got.is_some() {
        st.last.finish_recent_inbox();
    }
    let Some(home) = find(st) else { return };
    home.unread_pending = false;
    finish_pull(home);
    let Read::Ready(lists) = &mut home.read else {
        home.early.unread = Some(got);
        super::super::recent::sync_inbox(st);
        return;
    };
    if let Some(inbox) = got {
        lists.unread = Some(inbox.unread);
        lists.unread_needs = Some(inbox.needs);
    }
    super::super::recent::sync_inbox(st);
    land_needs(st);
}

/// Forgets the dismissed rows the read no longer holds.
fn land_needs(st: &mut State) {
    let Some(home) = find(st) else { return };
    let Read::Ready(lists) = &home.read else {
        return;
    };
    let Some(n) = &lists.needs else { return };
    let owed = n.topics.clone();
    needs::land(st, &owed);
}

/// Whether the large "Yard" has gone under the top, or come back, since the last frame: the pill
/// shows and hides with it. Whether the view is to be drawn again.
pub(in crate::ui) fn title_moved(st: &mut State) -> bool {
    let Some(home) = find(st) else {
        return false;
    };
    let gone = home.pull.get() > TITLE_GONE;
    std::mem::replace(&mut home.pill, gone) != gone
}

/// Whether the list was pulled past the top since the last frame: reads once per pull.
pub(in crate::ui) fn pulled(st: &mut State) -> bool {
    let Some(home) = find(st) else {
        return false;
    };
    crate::ui::pull::pulled(home.pull.get(), &mut home.armed)
}
