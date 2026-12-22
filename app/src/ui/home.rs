//! Home: Channels, Direct and the "Yard" list (Tickets, System, Reports) under "Yard" and the
//! health dot. Under 900 points it is a screen with the bottom bar, "Yard" as its large title, the
//! Settings gear at its top right and the floating "+" for a new thread (console-api.md, "The
//! phone, under 900px"); from 900 the same parts, with the search capsule and Inbox, are the left
//! column, and the Mac opens on the place last open, or General (console-api.md, "The Mac's
//! shell, from 900px"). The "+"
//! opens the menu of places (`new_thread.rs`); System, a channel and a thread open as themselves.

use crate::ui::Fit as _;
use std::cell::Cell;
use std::rc::Rc;

use rune::{El, ScrollPos, ScrollSpec, TextStyle, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit, Spinner};

use super::channel::{self, Place};
use super::stub::Stub;
use super::{Device, Screen, State, field, mark, needs, open_about};
use crate::client::inbox::{self, Unread};
use crate::client::nav::{self, Nav};
use crate::client::needs_you::{self, NeedsYou, Owed};
use crate::client::topics::Channel;
use crate::profile;

/// The page's schedule: the lists are read again every 10 seconds.
pub const EVERY: f64 = 10.0;
/// How soon the timed read looks again when the last one has not landed.
const RECHECK: f64 = 1.0;
/// How long a read may be out before it is given up and read again (t-1258): its three requests
/// at the client's limit each, and some. A given-up read counts as a failed one; its answer, if it
/// ever lands, is dropped.
const OUT_LIMIT: f64 = 3.0 * crate::client::LIMIT.as_secs_f64() + 5.0;
/// Failed reads in a row before Down shows, whether or not one has landed: the first and two
/// retries.
const TRIES: u32 = 3;
/// The wait before the retry after `fails` failed reads in a row: 1, 2, 4, 8 seconds, then the
/// page's own schedule, [`EVERY`].
fn backoff(fails: u32) -> f64 {
    f64::from(1u32 << fails.saturating_sub(1).min(4)).min(EVERY)
}

pub struct Home {
    pub origin: String,
    pub read: Read,
    /// The attempt of the read started last, until its answer lands.
    reading: Option<u64>,
    /// The frame clock when that read started, to give it up after [`OUT_LIMIT`].
    since: f64,
    /// While the window is closed no frame runs, so `since` cannot age: the closed ticks that
    /// found that read still out, to give it up after [`OUT_LIMIT`] of them.
    skipped: u32,
    /// Failed or given-up reads since the last one that landed.
    fails: u32,
    /// The list's scroll offset, set as it scrolls: below zero is a pull past the top.
    pub(super) pull: Rc<Cell<f32>>,
    /// The Mac Home Inbox pane's independent scroll offset.
    pub(super) inbox_pull: Rc<Cell<f32>>,
    /// The large "Yard" is under the top, so the pill shows; set from `pull` each frame.
    pill: bool,
    /// A pull reads once, and again only after the list is back at the top.
    armed: bool,
    /// Inbox's pull gesture is independently armed from Home's left-column list.
    inbox_armed: bool,
    /// A read requested by a pull is still out.
    pub(super) busy: bool,
    /// A read requested from Inbox is still out; only Inbox draws its spinner.
    pub(super) inbox_busy: bool,
    /// The last reads got no answer from `yardd`: set by [`TRIES`] failed reads in a row, at
    /// launch or after one that landed; cleared by one that lands. It outlives a read that kept
    /// the last lists, and the Loading of a retry.
    down: bool,
    /// Inbox was asked for before Needs you was read: it opens when that read lands.
    want_inbox: bool,
    /// The Mac has opened the kept place, or General, beside the left column (once per launch).
    opened: bool,
    /// A frame has passed with the lists landed: the place opens on the frame after the one
    /// they land on, so Home is drawn with its own reads first.
    waited: bool,
    /// Needs you's Dismiss, while the Mac's main column draws it from this read.
    pub(super) dismiss: needs::Dismissing,
    /// The phone's Channels shows all, not six: "More channels" was pressed.
    more: bool,
    /// What Needs you's and Inbox's reads of this pass answered before the nav did.
    early: Early,
    pub(crate) needs_pending: bool,
    pub(crate) unread_pending: bool,
}

/// The optional reads of a pass that landed before its nav: `Some(None)` is one that failed.
#[derive(Default)]
struct Early {
    needs: Option<Option<NeedsYou>>,
    unread: Option<Option<Vec<Unread>>>,
}

// Home holds one; its size does not matter.
#[allow(clippy::large_enum_variant)]
pub enum Read {
    Loading,
    Ready(Lists),
    Failed,
}

/// What Home draws. A Needs you read that fails, or a nav with no tickets count, keeps the last
/// one that landed; with none yet, Needs you is drawn as unread with its error, and Tickets with
/// no count.
pub struct Lists {
    pub nav: Nav,
    pub needs: Option<NeedsYou>,
    /// The open tickets, nav's `open_tickets` (console-api.md, "GET /api/nav"); the last count
    /// stays when a nav gives none.
    pub tickets: Option<u32>,
    /// Inbox's Unread: every other unread thread; the last list stays when a read fails.
    pub unread: Option<Vec<Unread>>,
}

impl Home {
    fn new(origin: String, read: Read) -> Home {
        Home {
            origin,
            read,
            reading: None,
            since: 0.0,
            skipped: 0,
            fails: 0,
            pull: Rc::default(),
            inbox_pull: Rc::default(),
            pill: false,
            armed: true,
            inbox_armed: true,
            busy: false,
            inbox_busy: false,
            down: false,
            want_inbox: false,
            opened: false,
            waited: false,
            dismiss: Default::default(),
            more: false,
            early: Early::default(),
            needs_pending: false,
            unread_pending: false,
        }
    }

    pub fn loading(origin: String) -> Home {
        Home::new(origin, Read::Loading)
    }

    /// Home with the nav the field read, before the other lists are read.
    pub fn ready(origin: String, nav: Nav) -> Home {
        let lists = Lists {
            tickets: nav.open_tickets,
            nav,
            needs: None,
            unread: None,
        };
        Home::new(origin, Read::Ready(lists))
    }
}

/// Home in the stack, wherever it is.
fn find(st: &mut State) -> Option<&mut Home> {
    st.screens.iter_mut().find_map(|(_, s)| match s {
        Screen::Home(home) => Some(home),
        _ => None,
    })
}

/// The origin of the console Home reads.
pub(super) fn origin(st: &mut State) -> Option<String> {
    find(st).map(|h| h.origin.clone())
}

/// Whether Home's read is out.
pub(crate) fn reading(st: &State) -> bool {
    st.screens
        .iter()
        .any(|(_, s)| matches!(s, Screen::Home(h) if h.reading.is_some()))
}

/// Whether every Home read in this pass has landed.
#[cfg(test)]
pub(crate) fn settled(st: &State) -> bool {
    st.screens.iter().all(|(_, s)| !matches!(s, Screen::Home(h) if matches!(h.read, Read::Loading) || h.reading.is_some() || h.needs_pending || h.unread_pending))
}

/// Whether a pull read is still running.
pub(super) fn pull_busy(st: &State) -> bool {
    st.screens
        .iter()
        .any(|(_, s)| matches!(s, Screen::Home(h) if h.busy || h.inbox_busy))
}

/// The nav Home last read, when it has one.
pub(super) fn nav(st: &mut State) -> Option<&Nav> {
    match &find(st)?.read {
        Read::Ready(lists) => Some(&lists.nav),
        _ => None,
    }
}

/// The unread count of `place`'s row in the left column, as the nav Home last read has it.
pub(super) fn unread_mut<'a>(st: &'a mut State, place: &Place) -> Option<&'a mut u32> {
    let Read::Ready(lists) = &mut find(st)?.read else {
        return None;
    };
    let nav = &mut lists.nav;
    match place {
        Place::Channel(Channel::General, _) => Some(&mut nav.general.unread),
        Place::Channel(Channel::Work(slug), _) => nav
            .works
            .iter_mut()
            .find(|w| w.slug == *slug)
            .map(|w| &mut w.unread),
        Place::Role(role) => nav
            .direct
            .iter_mut()
            .find(|d| d.role == *role)
            .map(|d| &mut d.unread),
    }
}

/// [`nav`] for a state that is only read.
pub(super) fn nav_now(st: &State) -> Option<&Nav> {
    st.screens.iter().find_map(|(_, s)| match s {
        Screen::Home(Home {
            read: Read::Ready(lists),
            ..
        }) => Some(&lists.nav),
        _ => None,
    })
}

/// Every configured role the nav gives: those with a Direct row in its order, then any that has
/// only a mark.
pub(super) fn role_names(st: &mut State) -> Vec<String> {
    let Some(nav) = nav(st) else {
        return Vec::new();
    };
    let mut roles: Vec<String> = nav.direct.iter().map(|d| d.role.clone()).collect();
    let more: Vec<String> = nav
        .roles
        .keys()
        .filter(|r| !roles.contains(r))
        .cloned()
        .collect();
    roles.extend(more);
    roles
}

/// Puts the channel `slug` just opened into the nav Home has, until the next read gives it.
pub(super) fn add_work(st: &mut State, slug: &str, name: &str, kind: &str) {
    if let Some(Home {
        read: Read::Ready(lists),
        ..
    }) = find(st)
        && !lists.nav.works.iter().any(|w| w.slug == slug)
    {
        lists.nav.works.push(nav::Work {
            slug: slug.to_owned(),
            name: name.to_owned(),
            kind: kind.to_owned(),
            open: 0,
            needs_you: 0,
            unread: 0,
            last_at: None,
            hidden: false,
        });
    }
}

/// Holds `hash` as the owner's picture in the nav Home has, until the next read gives it.
pub(super) fn set_owner_picture(st: &mut State, hash: Option<String>) {
    if let Some(Home {
        read: Read::Ready(lists),
        ..
    }) = find(st)
    {
        lists.nav.owner.picture = hash;
    }
}

/// Home's lists, read again. What is drawn stays until the answer lands, except a failed read,
/// which shows Loading.
pub fn refresh(st: &mut State) {
    let Some(home) = find(st) else {
        return;
    };
    if !matches!(home.read, Read::Ready(_)) {
        home.read = Read::Loading;
    }
    reread(st);
}

/// Start a pull read immediately, superseding a timed read but not another pull.
pub(super) fn pull_read(st: &mut State) -> bool {
    begin_pull(st, false)
}

/// Start a pull read from Inbox, independently marking its spinner from Home's left list.
pub(super) fn pull_inbox_read(st: &mut State) -> bool {
    begin_pull(st, true)
}

fn begin_pull(st: &mut State, inbox: bool) -> bool {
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
pub(super) fn tick(st: &mut State) -> bool {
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
    backoff(home.fails)
}

/// The app came back to the screen or the front: Home reads again at once, whatever its health,
/// giving up the read that is out (it may hang on a connection from before a network change).
pub(super) fn foreground(st: &mut State) {
    refresh(st);
}

/// The read while the window is closed (D-307-1, point 6): the nav alone, for the Dock count.
/// Needs you and the inbox are not asked; the tickets count comes with the nav. Like [`tick`], it waits while a read has not landed.
/// Returns whether a read started.
pub(super) fn tick_nav(st: &mut State) -> bool {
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
    super::read(st, origin, nav::get, |st, origin, answer| {
        let Some(home) = find(st) else {
            return;
        };
        home.reading = None;
        match answer {
            Ok(nav) => {
                let count = super::mac::count(&nav);
                let landed = nav.clone();
                if let Read::Ready(lists) = &mut home.read {
                    lists.tickets = nav.open_tickets.or(lists.tickets);
                    lists.nav = nav;
                }
                channel::nav_landed(st);
                super::thread::nav_landed(st, &origin, &landed);
                super::mac::badge(st, count);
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
        })
    };
    super::read(st, origin, get, |st, _, answer| {
        let Some(home) = find(st) else {
            return;
        };
        home.reading = None;
        finish_pull(home);
        if answer.is_ok() {
            home.down = false;
            home.fails = 0;
        } else {
            let wait = failed(home);
            st.due = Some(st.clock + wait);
        }
        let Some(home) = find(st) else {
            return;
        };
        match answer {
            Ok(mut lists) => {
                let origin = home.origin.clone();
                channel::direct::hold(st, &mut lists.nav);
                mark::want(st, &origin, &lists.nav);
                let Some(home) = find(st) else {
                    return;
                };
                // What the other two reads answered before the nav lands now; else the last
                // list stays until they do.
                let early = std::mem::take(&mut home.early);
                let needs_answered = early.needs.is_some();
                lists.needs = early.needs.flatten();
                lists.unread = early.unread.flatten();
                if let Read::Ready(last) = &home.read {
                    lists.needs = lists.needs.or_else(|| last.needs.clone());
                    lists.tickets = lists.tickets.or(last.tickets);
                    lists.unread = lists.unread.or_else(|| last.unread.clone());
                }
                let count = super::mac::count(&lists.nav);
                let landed = lists.nav.clone();
                let has_needs = lists.needs.is_some();
                home.read = Read::Ready(lists);
                if has_needs {
                    land_needs(st);
                } else if needs_answered {
                    home.want_inbox = false;
                }
                channel::nav_landed(st);
                super::thread::nav_landed(st, &origin, &landed);
                super::mac::badge(st, count);
            }
            // A read that fails after one that landed keeps what is drawn, and one before any
            // keeps Loading until Down shows; either way it is said, and read again after the
            // backoff (`due` is already set).
            Err(e) => {
                eprintln!("yard-app: the nav failed to read, read again: {e:?}");
                if home.down && !matches!(home.read, Read::Ready(_)) {
                    home.read = Read::Failed;
                }
            }
        }
        if let Some(home) = find(st)
            && home.down
        {
            home.want_inbox = false;
        }
    });
    let origin = find(st).map(|h| h.origin.clone()).unwrap_or_default();
    super::part(
        st,
        origin.clone(),
        |f, o| needs_you::get(f, o),
        needs_landed,
    );
    super::part(
        st,
        origin,
        |f, o| inbox::get(f, o).map(|i| i.unread),
        unread_landed,
    );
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
    let Some(home) = find(st) else { return };
    home.needs_pending = false;
    finish_pull(home);
    let Read::Ready(lists) = &mut home.read else {
        home.early.needs = Some(got);
        return;
    };
    match got {
        Some(n) => lists.needs = Some(n),
        None if lists.needs.is_none() => home.want_inbox = false,
        None => {}
    }
    land_needs(st);
}

/// Inbox's Unread read of this pass landed.
fn unread_landed(st: &mut State, got: Option<Vec<Unread>>) {
    let Some(home) = find(st) else { return };
    home.unread_pending = false;
    finish_pull(home);
    let Read::Ready(lists) = &mut home.read else {
        home.early.unread = Some(got);
        return;
    };
    if got.is_some() {
        lists.unread = got;
    }
    land_needs(st);
}

/// Hands Needs you's rows, with the unread threads, to the screens that draw them, and opens
/// Inbox when it was asked for before they were read.
fn land_needs(st: &mut State) {
    let Some(home) = find(st) else { return };
    let Read::Ready(lists) = &home.read else {
        return;
    };
    let Some(n) = &lists.needs else { return };
    let (owed, nav, unread, pending) = (
        n.topics.clone(),
        lists.nav.clone(),
        lists.unread.clone(),
        home.unread_pending,
    );
    needs::land(st, &owed, unread.as_deref(), &nav, pending);
    if find(st).is_some_and(|h| std::mem::take(&mut h.want_inbox)) {
        open_needs(st);
    }
}

/// Whether the large "Yard" has gone under the top, or come back, since the last frame: the pill
/// shows and hides with it. Whether the view is to be drawn again.
pub(super) fn title_moved(st: &mut State) -> bool {
    let Some(home) = find(st) else {
        return false;
    };
    let gone = home.pull.get() > TITLE_GONE;
    std::mem::replace(&mut home.pill, gone) != gone
}

/// Whether the list was pulled past the top since the last frame: reads once per pull.
pub(super) fn pulled(st: &mut State) -> bool {
    let Some(home) = find(st) else {
        return false;
    };
    super::pull::pulled(home.pull.get(), &mut home.armed)
}

/// Whether the Mac Home Inbox pane's list was pulled past its top since the last frame.
pub(super) fn inbox_pulled(st: &mut State) -> bool {
    let Some(home) = find(st) else {
        return false;
    };
    super::pull::pulled(home.inbox_pull.get(), &mut home.inbox_armed)
}

/// A role's name as the page writes it.
pub fn name(role: &str) -> String {
    match role {
        "owner" => "You".into(),
        "yardd" => "Yard".into(),
        _ => {
            let mut c = role.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect())
                .unwrap_or_default()
        }
    }
}

/// A time of day, "14:05", as the page's trouble lines give it.
#[cfg(test)]
fn hm(at: i64) -> String {
    super::when(at)
        .rsplit(' ')
        .next()
        .unwrap_or_default()
        .to_owned()
}

#[cfg(test)]
fn trouble(t: &crate::client::system::Trouble) -> String {
    let who = name(t.role.as_deref().unwrap_or_default());
    if t.kind == "backup_push" {
        let n = t.count;
        let places = if n == 1 {
            "destination"
        } else {
            "destinations"
        };
        format!(
            "The nightly backup push has failed at {n} {places} since {}.",
            hm(t.since)
        )
    } else if t.kind == "backup_push_stale" {
        format!("No nightly backup push has worked since {}.", hm(t.since))
    } else if t.kind == "untriaged" {
        format!(
            "{who} has not placed a thread you started at {} or brought anyone in.",
            hm(t.since)
        )
    } else {
        let posts = if t.count == 1 { "post" } else { "posts" };
        format!(
            "{who} has no daily budget: {} {posts} to it since {} started nothing.",
            t.count,
            hm(t.since)
        )
    }
}

/// The header's status line: the first trouble line, else lanes busy and each repo's main.
#[cfg(test)]
pub fn status(s: &crate::client::system::System) -> String {
    if let Some(t) = s.trouble.first() {
        return trouble(t);
    }
    let lanes: u32 = s.hosts.iter().map(|h| h.lanes).sum();
    let busy: u32 = s.hosts.iter().map(|h| h.lanes_busy).sum();
    let mut parts = vec![format!("{busy} of {lanes} lanes busy")];
    parts.extend(s.mains.iter().map(|m| format!("{} {}", m.repo, m.state)));
    parts.join(" · ")
}

/// The channel a row's `work` names, as it writes it: General only for none.
fn channel(nav: &Nav, work: Option<&str>) -> String {
    match work {
        None => "General".into(),
        Some(slug) => nav
            .works
            .iter()
            .find(|w| w.slug == slug)
            .map_or_else(|| slug.to_owned(), |w| w.name.clone()),
    }
}

/// The health dot (console-api.md, "The health dot" and "One set of status marks"): the Good mark
/// while yard runs, the Paused mark and "Paused" while paused, the Bad mark and "Down" while
/// `yardd` does not answer. Its word is its accessible name, and it opens System.
fn health_dot(health: Option<Health>, k: &Kit) -> El {
    use super::system_page::{Mark, mark};
    let (m, word) = match health {
        None => (Mark::Good, "Running"),
        Some(Health::Paused) => (Health::Paused.mark(), "Paused"),
        Some(Health::Down) => (Health::Down.mark(), "Down"),
    };
    let mut out = row()
        .key("home-health")
        .gap(6.0)
        .center_y()
        .role("button")
        .label(format!("Yard {}", word.to_lowercase()))
        .on_press(super::system::open)
        .child(mark(m, k).a11y_hidden());
    if let Some(h) = health {
        out = out.child(
            text(word)
                .font(k.ty.small_medium)
                .color(h.colour(k))
                .a11y_hidden(),
        );
    }
    out
}

/// The header: "Yard" and the health dot after it. Under 900 points "Yard" is the large title
/// and the Settings gear sits at the top right (console-api.md, "The phone, under 900px", Home
/// and Settings); from 900 the left column's foot has the gear.
fn header(home: &Home, phone: bool, k: &Kit) -> El {
    let font = match phone {
        true => TextStyle {
            size: k.text_size(28.0),
            weight: 700.0,
            ..k.ty.body_medium
        }
        .lh(k.text_size(34.0)),
        false => k.ty.body_medium,
    };
    let title = text("Yard")
        .font(font)
        .color(k.c.text_base)
        .key("home-title");
    let mut top = row().w_full().gap(8.0).center_y().child(title);
    // No dot until a read has answered: before that yard is not known to run.
    if home.down || matches!(home.read, Read::Ready(_)) {
        top = top.child(health_dot(health_of(home), k));
    }
    let mut top = top.child(el().grow(1.0));
    if phone {
        top = top.child(
            super::icons::glyph_sized(&super::icons::GEAR, "Settings", super::icons::GEAR_SIZE)
                .on_press(super::settings::open)
                .build(k)
                .key("home-settings"),
        );
    }
    // The gear's 44 point target is taller than the title's line: its padding comes off the top,
    // so the title stays where it was.
    let pt = if phone { 2.0 } else { 12.0 };
    col().w_full().px(16.0).pt(pt).pb(8.0).child(top)
}

/// A row that opens what it names.
pub(super) fn press_row(key: String, label: String, open: impl Fn(&mut State) + 'static) -> El {
    list_row(key, label).on_press(open)
}

/// The shared full-width list row, with its action attached by the caller.
pub(super) fn list_row(key: String, label: String) -> El {
    row()
        .key(key)
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(10.0)
        .center_y()
        .role("button")
        .label(label)
}

fn count(n: u32, k: &Kit) -> El {
    text(n.to_string())
        .font(k.ty.small_medium)
        .color(k.c.text_base)
}

pub(super) fn heading(words: &str, k: &Kit) -> El {
    text(words.to_owned())
        .font(k.ty.small_medium)
        .color(k.c.text_faint)
        .px(16.0)
        .pt(16.0)
        .pb(4.0)
}

/// One owed thread: the asker's mark, the title, "<Role> in <channel>" and the time. Opens the
/// thread.
pub fn owed_row(t: &Owed, nav: &Nav, k: &Kit) -> El {
    owed(t, nav, None, false, k)
}

/// [`owed_row`] as Inbox draws it: the title in full, wrapped and never cut.
/// `line` goes under the title.
pub(super) fn owed_entry(t: &Owed, nav: &Nav, line: Option<El>, k: &Kit) -> El {
    owed(t, nav, line, true, k)
}

/// What a press on a row of a role's Direct conversation opens: the thread inside it that holds
/// the post, else the conversation, scrolled to the post `last` when it is a top-level message
/// (app.md, Inbox rows; t-1169).
pub(super) fn open_direct(
    role: String,
    thread: Option<crate::client::inbox::DirectThread>,
    last: Option<u64>,
) -> Box<dyn Fn(&mut State)> {
    match thread {
        Some(t) => Box::new(move |st: &mut State| {
            let Some(origin) = origin(st) else {
                return;
            };
            super::thread::open(st, origin, t.id, t.title.clone())
        }),
        None => Box::new(move |st: &mut State| {
            let place = super::channel::Place::Role(role.clone());
            match last {
                Some(post) => super::channel::open_at(st, place, post),
                None => super::channel::open(st, place),
            }
        }),
    }
}

fn owed(t: &Owed, nav: &Nav, line: Option<El>, full: bool, k: &Kit) -> El {
    if t.park() {
        return park_row(t, k);
    }
    let id = t.id;
    let title = t.title.clone();
    let open: Box<dyn Fn(&mut State)> = match t.direct() {
        Some(role) => open_direct(role.to_owned(), t.direct_thread.clone(), t.last_id),
        None => Box::new(move |st: &mut State| {
            let Some(origin) = find(st).map(|h| h.origin.clone()) else {
                return;
            };
            super::places::route(st, id, |st| {
                super::thread::open(st, origin, id, title.clone())
            })
        }),
    };
    let shown = match t.direct() {
        Some(role) => t
            .direct_thread
            .as_ref()
            .map_or_else(|| name(role), |d| d.title.clone()),
        None => t.title.clone(),
    };
    let named = t.title.clone();
    let right = t.title.clone();
    press_row(format!("owed-{id}"), shown, open)
        // A long press or a right click opens the thread's ⋯; rows in lists have no swipe
        // (console-api.md, app.md).
        .on_long_press(
            move |st: &mut State, e: rune::PointerEvent, _tx: &mut rune::Tx| {
                super::thread::menu::open_at(st, id, named.clone(), [e.window_x, e.window_y])
            },
        )
        .on_secondary_press(
            move |st: &mut State, p: rune::PointerPress, _tx: &mut rune::Tx| {
                super::thread::menu::open_at(st, id, right.clone(), [p.x, p.y])
            },
        )
        .center_y()
        .children(owed_parts(t, nav, false, full, line, k))
}

/// An owed row's parts: the mark, the title over "<Role> in <channel>" and `line` under them,
/// and the time. A `dim` row draws its title in the secondary colour.
pub(super) fn owed_parts(
    t: &Owed,
    nav: &Nav,
    dim: bool,
    full: bool,
    line: Option<El>,
    k: &Kit,
) -> [El; 3] {
    let title = if dim { k.c.text_muted } else { k.c.text_base };
    let shown = match t.direct() {
        Some(role) => t
            .direct_thread
            .as_ref()
            .map_or_else(|| name(role), |d| d.title.clone()),
        None => t.title.clone(),
    };
    let title_text = text(shown).font(k.ty.ui).color(title);
    let title_text = if full {
        title_text.wrap()
    } else {
        title_text.fit(k)
    };
    [
        mark::view(
            nav.mark(&t.asked_by),
            nav.picture(&t.asked_by),
            &t.asked_by,
            24.0,
            false,
            k,
        ),
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(title_text)
            .child(
                text(match t.direct() {
                    Some(_) => format!("{} in Direct", name(&t.asked_by)),
                    None => format!(
                        "{} in {}",
                        name(&t.asked_by),
                        channel(nav, t.work.as_deref())
                    ),
                })
                .font(k.ty.small)
                .color(k.c.text_muted)
                .fit(k),
            )
            .children(line),
        text(super::when(t.last_at))
            .font(k.ty.small)
            .color(k.c.text_faint),
    ]
}

/// A park the owner takes: no asker, no thread. The title, why it stopped and
/// when; it opens the ticket's page.
fn park_row(t: &Owed, k: &Kit) -> El {
    let ticket = t.ticket.clone().unwrap_or_default();
    let key = format!("owed-park-{ticket}");
    let open_ticket = ticket.clone();
    let open = move |st: &mut State| super::ticket::open(st, open_ticket.clone());
    let reason = t.reason.clone().unwrap_or_default();
    press_row(key, t.title.clone(), open)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(t.title.clone())
                        .font(k.ty.ui)
                        .color(k.c.text_base)
                        .fit(k),
                )
                .child(
                    text(format!("{ticket} parked: {reason}"))
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .fit(k),
                ),
        )
        .child(
            text(super::when(t.since.unwrap_or(0)))
                .font(k.ty.small)
                .color(k.c.text_faint),
        )
}

/// Drops an Inbox tap still waiting on Home's read: the owner chose another tab, and the read
/// landing must not move them off it.
pub(super) fn cancel_inbox(st: &mut State) {
    if let Some(home) = find(st) {
        home.want_inbox = false;
    }
}

/// Opens Inbox from Home's read. While Home is still reading, or has no read of Needs you, it
/// reads again and opens Inbox when the read lands; a read that fails opens nothing.
pub(crate) fn open_needs(st: &mut State) {
    let Some(home) = find(st) else {
        return;
    };
    let Read::Ready(lists) = &home.read else {
        home.want_inbox = true;
        return refresh(st);
    };
    let Some(n) = &lists.needs else {
        home.want_inbox = true;
        return refresh(st);
    };
    let (owed, nav) = (n.topics.clone(), lists.nav.clone());
    let mut screen = needs::Needs::new(owed, nav);
    screen.unread = lists.unread.clone();
    screen.unread_pending = home.unread_pending;
    super::open_place(st, Screen::Needs(screen));
}

/// Where the place last opened is kept between launches.
const PLACE: &str = "place";

/// Keeps `screen` as the place the Mac opens on next launch, if it is one of the left column's
/// places that names a read: a channel, a role, System or Inbox. Stubs are not kept.
pub(super) fn keep_place(st: &mut State, screen: &Screen) {
    let kept = match screen {
        Screen::Channel(c) => match &c.place {
            Place::Channel(Channel::General, _) => "general".to_owned(),
            Place::Channel(Channel::Work(slug), _) => format!("work:{slug}"),
            Place::Role(role) => format!("role:{role}"),
        },
        Screen::System(_) => "system".to_owned(),
        Screen::Needs(_) => "inbox".to_owned(),
        Screen::Tickets(_) => "tickets".to_owned(),
        Screen::Reports(_) => "reports".to_owned(),
        _ => return,
    };
    let _ = crate::prefs::set(&mut st.prefs, PLACE, &kept);
    // A place the owner opened before the launch open fired is the place: it is not replaced.
    if let Some(home) = find(st) {
        home.opened = true;
    }
}

/// From 900 points, with nothing open beside the left column: opens the place the owner last had
/// open, or General on first run or when that place is gone (console-api.md, "The Mac's shell,
/// from 900px"). Once per launch, at the first frame after the lists land while the window is
/// wide; while a screen is open over Home, such as Settings, it waits for Back. Returns whether it opened one.
pub(super) fn open_kept(st: &mut State) -> bool {
    if st.width.get() < super::WIDE {
        return false;
    }
    if st.depth() != 1 {
        return false;
    }
    let kept = crate::prefs::get::<String>(&st.prefs, PLACE).unwrap_or_default();
    let Some(home) = find(st) else { return false };
    let Read::Ready(lists) = &home.read else {
        return false;
    };
    if home.opened || home.reading.is_some() || (kept == "inbox" && home.needs_pending) {
        return false;
    }
    if !home.waited {
        home.waited = true;
        return true;
    }
    home.opened = true;
    let nav = &lists.nav;
    let general = Place::Channel(Channel::General, "General".into());
    let place = match kept.split_once(':') {
        Some(("work", slug)) => nav
            .works
            .iter()
            .find(|w| w.slug == slug)
            .map(|w| Place::Channel(Channel::Work(w.slug.clone()), w.name.clone())),
        Some(("role", role)) => nav
            .direct
            .iter()
            .any(|d| d.role == role)
            .then(|| Place::Role(role.to_owned())),
        _ => None,
    };
    match kept.as_str() {
        "system" => super::system::open(st),
        "inbox" if lists.needs.is_some() => open_needs(st),
        // Its read failed: show General for now, and keep Inbox as the place to open next time.
        "inbox" => {
            channel::open(st, general);
            let _ = crate::prefs::set(&mut st.prefs, PLACE, &kept);
        }
        "tickets" => super::tickets::open(st),
        "reports" => super::reports::open(st),
        _ => channel::open(st, place.unwrap_or(general)),
    }
    true
}

/// Needs you when its read has failed and none has landed: not an empty inbox.
pub(super) fn needs_failed(k: &Kit) -> El {
    col()
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(8.0)
        .child(
            text("Could not read Needs you")
                .font(k.ty.ui)
                .color(k.c.text_base)
                .key("needs-error"),
        )
        .child(
            row().child(
                Button::new("Try again")
                    .on_press(refresh)
                    .build(k)
                    .key("needs-try-again"),
            ),
        )
}

pub(super) fn open_stub(name: String) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| super::open_place(st, Screen::Stub(Stub::new(name.clone())))
}

/// A role's activity, drawn with no words: a spinner while it is `working`, a still dot while it
/// only `has_it`. Nothing for any other state.
fn activity(role: &str, state: &str, k: &Kit) -> Option<El> {
    match state {
        "working" => Some(
            el().key(format!("working-{role}"))
                .a11y_hidden()
                .child(Spinner::new().size(14.0).color(k.c.text_muted).build(k)),
        ),
        "has_it" => Some(
            el().key(format!("has-it-{role}"))
                .w(14.0)
                .h(14.0)
                .center()
                .a11y_hidden()
                .child(el().w(6.0).h(6.0).radius(3.0).fill(k.c.text_muted)),
        ),
        _ => None,
    }
}

/// "Direct" and a row per role: its mark with the dot of a session running, its name, bold while
/// a Direct thread with it holds an unread post, the indicator of its activity, and its count of
/// threads that need the owner (console-api.md, "A role's row under Direct"). Roles with a Direct
/// thread come first, in the nav's order; those with none come last.
fn direct(nav: &Nav, k: &Kit) -> El {
    let mut out = col().w_full().child(heading("Direct", k));
    let (with, without): (Vec<_>, Vec<_>) = nav.direct.iter().partition(|d| d.last_at.is_some());
    for d in with.into_iter().chain(without) {
        let shown = name(&d.role);
        let state = d.activity.as_deref().unwrap_or_default();
        let label = match state {
            "working" => format!("{shown} is working"),
            "has_it" => format!("{shown} has it"),
            _ => shown.clone(),
        };
        let role = d.role.clone();
        let open = move |st: &mut State| channel::open(st, Place::Role(role.clone()));
        let mut line = press_row(format!("role-{}", d.role), label, open)
            .child(mark::view(
                d.mark.as_ref(),
                nav.picture(&d.role),
                &d.role,
                22.0,
                d.reading,
                k,
            ))
            .child(
                text(shown)
                    .font(if d.unread > 0 {
                        k.ty.ui_medium
                    } else {
                        k.ty.ui
                    })
                    .color(k.c.text_base)
                    .grow(1.0)
                    .fit(k),
            );
        if let Some(a) = activity(&d.role, state, k) {
            line = line.child(a);
        }
        if d.needs_you > 0 {
            line = line.child(count(d.needs_you, k));
        }
        out = out.child(line);
    }
    out
}

/// What stands before a channel's name, by its `kind`: `work` or `stream`.
pub(super) fn sign(kind: &str) -> &'static str {
    if kind == "work" { "◇" } else { "≈" }
}

/// General, then pieces of work, then streams, each by latest post; hidden ones are left out. On the
/// phone (`more` is `Some`) those that need the owner or hold an unread post come first, then the
/// rest by latest post, and six are shown before "More channels" (console-api.md, The phone).
fn channels(nav: &Nav, more: Option<bool>, k: &Kit, hover: bool) -> El {
    let g = &nav.general;
    let mut rows = vec![(
        "general",
        Channel::General,
        "#",
        "General".to_string(),
        g.unread,
        g.needs_you,
        g.last_at,
    )];
    for kind in ["work", "stream"] {
        let mut works: Vec<_> = nav
            .works
            .iter()
            .filter(|w| w.kind == kind && !w.hidden)
            .collect();
        works.sort_by_key(|w| std::cmp::Reverse(w.last_at));
        let sign = sign(kind);
        rows.extend(works.into_iter().map(|w| {
            let channel = Channel::Work(w.slug.clone());
            (
                w.slug.as_str(),
                channel,
                sign,
                w.name.clone(),
                w.unread,
                w.needs_you,
                w.last_at,
            )
        }));
    }
    if more.is_some() {
        rows.sort_by_key(|r| (r.4 == 0 && r.5 == 0, std::cmp::Reverse(r.6)));
    }
    let (long, n) = (
        rows.len() > 6,
        if more == Some(false) { 6 } else { usize::MAX },
    );
    let rows = rows.into_iter().take(n);
    // The heading, with "+" for a new channel beside it (app.md, "New channel").
    let add = super::icons::glyph(&super::icons::PLUS, "New channel")
        .on_press(super::new_channel::open)
        .build(k)
        .key("channels-new");
    // On the Mac the "+" shows while the heading or a row is hovered or it has focus; a touch
    // screen has no hover, so the phone always draws it.
    let add = if hover {
        add.group_opacity(0.0, 1.0)
    } else {
        add
    };
    // Pinned over the heading's right end, so the rows under it keep their places.
    let head = el()
        .w_full()
        .child(heading("Channels", k).w_full())
        .child(add.pin(None, Some(2.0), Some(4.0), None));
    let mut out = col().w_full().child(head);
    if hover {
        out = out.hover_group();
    }
    for (slug, channel, sign, shown, unread, _, _) in rows {
        let place = Place::Channel(channel, shown.clone());
        let open = move |st: &mut State| channel::open(st, place.clone());
        let mut line = press_row(format!("channel-{slug}"), shown.clone(), open)
            .child(
                text(sign)
                    .font(k.ty.ui)
                    .color(k.c.text_faint)
                    .w(k.text_size(22.0))
                    .a11y_hidden(),
            )
            .child(
                text(shown)
                    .font(if unread > 0 { k.ty.ui_medium } else { k.ty.ui })
                    .color(k.c.text_base)
                    .grow(1.0)
                    .fit(k),
            );
        if unread > 0 {
            line = line.child(count(unread, k));
        }
        out = out.child(line);
    }
    if let Some(more) = more.filter(|_| long) {
        let label = if more {
            "Fewer channels"
        } else {
            "More channels"
        };
        let flip = |st: &mut State| find(st).into_iter().for_each(|h| h.more = !h.more);
        out = out.child(
            press_row("channels-more".into(), label.into(), flip).child(
                text(label)
                    .font(k.ty.ui)
                    .color(k.c.text_muted)
                    .grow(1.0)
                    .fit(k),
            ),
        );
    }
    if nav.works.iter().any(|w| w.hidden) {
        out = out.child(
            press_row(
                "channels-hidden".into(),
                "Hidden channels".into(),
                super::hidden::open,
            )
            .child(
                text("Hidden channels")
                    .font(k.ty.ui)
                    .color(k.c.text_muted)
                    .grow(1.0)
                    .truncate(),
            ),
        );
    }
    out
}

/// Loading, or the failed read with its two ways on; `None` when the lists are read.
fn not_ready(home: &Home, k: &Kit) -> Option<El> {
    match &home.read {
        Read::Ready(_) => None,
        Read::Loading => Some(
            col().w_full().px(16.0).pt(8.0).child(
                text("Loading")
                    .font(k.ty.ui)
                    .color(k.c.text_muted)
                    .key("home-loading"),
            ),
        ),
        Read::Failed => Some(
            col()
                .w_full()
                .px(16.0)
                .pt(8.0)
                .gap(12.0)
                .child(
                    text(format!("Could not reach Yard at {}", home.origin))
                        .font(k.ty.ui)
                        .color(k.c.text_base)
                        .wrap()
                        .key("home-error"),
                )
                .child(
                    row()
                        .w_full()
                        .flex_wrap()
                        .gap(8.0)
                        .child(
                            Button::new("Try again")
                                .on_press(refresh)
                                .build(k)
                                .key("try-again"),
                        )
                        .child(
                            Button::new("Change address")
                                .variant(ButtonVariant::Ghost)
                                .on_press(field::change_address)
                                .build(k)
                                .key("change-address"),
                        ),
                ),
        ),
    }
}

/// The list under the header, which scrolls; a pull past its top reads again.
fn list(home: &Home, body: El, least: f32, k: &Kit) -> El {
    let pull = Rc::clone(&home.pull);
    let body = col()
        .w_full()
        .children(home.busy.then(|| {
            row().w_full().justify_center().py(8.0).child(
                Spinner::new()
                    .size(18.0)
                    .color(k.c.text_muted)
                    .build(k)
                    .key("pull-spinner"),
            )
        }))
        .child(body);
    col()
        .key("home-list")
        .w_full()
        .grow(1.0)
        .min_h(least)
        .scroll(ScrollSpec::default())
        // A list whose rows fit still pans on a pull, so a short list can be pulled.
        .always_bounce_y(true)
        .on_scroll_offset(move |at: ScrollPos| pull.set(at.offset[1]))
        .child(body)
}

/// Yard paused or not answering: what the health dot shows beside Home's tab and the System row
/// (console-api.md, "The health dot"). Nothing is shown while yard runs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Health {
    Paused,
    Down,
}

impl Health {
    /// The colour of the dot and the word, wherever they are drawn.
    pub fn colour(self, k: &Kit) -> rune::Color {
        match self {
            Health::Paused => k.c.warning.fg,
            Health::Down => k.c.danger.fg,
        }
    }

    /// The status mark beside Yard and on the System row (console-api.md, "One set of status marks").
    pub(super) fn mark(self) -> super::system_page::Mark {
        match self {
            Health::Paused => super::system_page::Mark::Paused,
            Health::Down => super::system_page::Mark::Bad,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Health::Paused => "paused",
            Health::Down => "down",
        }
    }
}

/// Down while Home has no answer from `yardd`, paused while the nav says so, else `None`, for
/// Home wherever it is in the stack.
pub(super) fn health(st: &State) -> Option<Health> {
    st.screens.iter().find_map(|(_, s)| match s {
        Screen::Home(home) => health_of(home),
        _ => None,
    })
}

/// [`health`] for one Home.
fn health_of(home: &Home) -> Option<Health> {
    match &home.read {
        _ if home.down => Some(Health::Down),
        Read::Ready(lists) if lists.nav.system.state == "paused" => Some(Health::Paused),
        _ => None,
    }
}

/// "Yard" and yard's own places (console-api.md, "The left column" and Home): Tickets with the
/// open count in plain quiet figures, System with the health dot and its word while yard is
/// paused or down, and Reports.
fn yard(lists: Option<&Lists>, health: Option<Health>, k: &Kit) -> El {
    let mut tickets = press_row(
        "home-tickets".into(),
        "Tickets".into(),
        super::tickets::open,
    )
    .child(text("Tickets").font(k.ty.ui).color(k.c.text_base).grow(1.0));
    if let Some(n) = lists.and_then(|l| l.tickets) {
        tickets = tickets.child(text(n.to_string()).font(k.ty.small).color(k.c.text_muted));
    }
    let label = match health {
        Some(h) => format!("System, {}", h.word()),
        None => "System".to_owned(),
    };
    let mut system = press_row("home-system".into(), label, super::system::open)
        .child(text("System").font(k.ty.ui).color(k.c.text_base).grow(1.0));
    if let Some(h) = health {
        let colour = h.colour(k);
        system = system
            .child(super::system_page::mark(h.mark(), k).a11y_hidden())
            .child(text(h.word()).font(k.ty.small).color(colour).a11y_hidden());
    }
    let reports = press_row(
        "home-reports".into(),
        "Reports".into(),
        super::reports::open,
    )
    .child(text("Reports").font(k.ty.ui).color(k.c.text_base).grow(1.0));
    col()
        .w_full()
        .child(heading("Yard", k))
        .child(tickets)
        .child(system)
        .child(reports)
}

/// The side of the "+": 52 points, or its line when the text is larger than that.
fn new_thread_side(k: &Kit) -> f32 {
    52.0_f32.max(k.ty.body_medium.line_height.ceil())
}

/// New thread under 900 points: a round 52 point "+" floating above the bar at the right, on
/// home only (console-api.md, "A new thread"). It opens the menu of places (`new_thread.rs`).
fn new_thread(open: bool, k: &Kit) -> El {
    super::new_thread::plus(new_thread_side(k), open, k).pin(None, None, Some(16.0), Some(8.0))
}

pub(super) fn go_home(st: &mut State) {
    super::places::go_home(st);
    drop(st.nav.pop_to_root_at(st.clock));
}

/// One fixed line above the rest, which cannot be dismissed: an ended profile is an app that no
/// longer launches. A press opens About.
fn warning(device: &Device, k: &Kit) -> Option<El> {
    let line = profile::warning(device.profile, (device.now)(), device.zone)?;
    Some(
        row().w_full().px(16.0).pt(8.0).child(
            super::wrapping(line, k, |b| {
                b.variant(ButtonVariant::Warning).on_press(open_about)
            })
            .key("profile-warning"),
        ),
    )
}

/// Home under 900 points: the large "Yard" with the health dot and the Settings gear, then
/// Channels, Direct and the "Yard" list, and the floating "+". The bar under it is
/// [`super::bar`]'s.
pub fn view(home: &Home, k: &Kit, _back: bool, device: &Device) -> El {
    let health = health_of(home);
    // The foot keeps the last row clear of the bar and of the "+" floating over the list.
    let foot = super::bar::CLEAR + 16.0 + new_thread_side(k) + 8.0;
    let body = match (not_ready(home, k), &home.read) {
        (None, Read::Ready(lists)) => col()
            .w_full()
            .pb(foot)
            .child(header(home, true, k))
            .child(channels(&lists.nav, Some(home.more), k, !device.phone))
            .child(direct(&lists.nav, k))
            .child(yard(Some(lists), health, k)),
        // Down, with no lists to draw: the System row stays the way to System.
        (Some(note), _) if health.is_some() => col()
            .w_full()
            .pb(foot)
            .child(header(home, true, k))
            .child(note)
            .child(yard(None, health, k)),
        (Some(note), _) => col().w_full().child(header(home, true, k)).child(note),
        _ => unreachable!("not_ready covers the other reads"),
    };
    col()
        .key("home")
        .w_full()
        .h_full()
        .children(warning(device, k))
        .child(list(home, body, 0.0, k))
        .children(home.pill.then(|| yard_pill(k)))
        .child(new_thread(device.new_thread, k))
}

/// How far the list scrolls before the large "Yard" is under the top, in points.
const TITLE_GONE: f32 = 46.0;

/// The pill on the left once "Yard" has scrolled under the top: Yard's mark and "Yard". It does
/// nothing when tapped (console-api.md, "The phone, under 900px", Home).
fn yard_pill(k: &Kit) -> El {
    let pill = row()
        .key("home-pill")
        .gap(6.0)
        .px(10.0)
        .py(6.0)
        .center_y()
        .radius(18.0)
        .child(mark::view(None, None, "yardd", 20.0, false, k).a11y_hidden())
        .child(text("Yard").font(k.ty.ui).color(k.c.text_base));
    super::bar::panel(pill, k).pin(Some(16.0), Some(8.0), None, None)
}

/// The search capsule under "Yard" and its health line in the left column (console-api.md,
/// Amendment 2026-12-09 (23)): "Search" and the shortcut, in the shape of the other floating
/// controls.
fn search_capsule(k: &Kit) -> El {
    row().w_full().px(16.0).pb(8.0).child(
        row()
            .key("side-search")
            .w_full()
            .h(32.0)
            .px(12.0)
            .gap(10.0)
            .radius(16.0)
            .fill(k.c.bg_deep)
            .center_y()
            .role("button")
            .label("Search")
            .on_press(super::search::open)
            .child(text("Search").font(k.ty.ui).color(k.c.text_muted).grow(1.0))
            .child(
                text("⌘K")
                    .font(k.ty.small)
                    .color(k.c.text_faint)
                    .a11y_hidden(),
            ),
    )
}

/// Home from 900 points: the left column (console-api.md, "The left column"). "Yard" and the
/// health dot, the search capsule, Inbox with its count, Channels, Direct, the "Yard" rows, and
/// the Settings gear at the foot. Inbox opens Needs you until Inbox is built.
pub fn column(home: &Home, k: &Kit, device: &Device) -> El {
    let health = health_of(home);
    let body = match (not_ready(home, k), &home.read) {
        (None, Read::Ready(lists)) => {
            // The count is `nav.needs_you`: every Needs-you entry and the answers on their way
            // (console-api.md, "Inbox"), not the topic rows alone.
            let owed = lists.nav.needs_you as usize;
            let label = match owed {
                0 => "Inbox".to_owned(),
                n => format!("Inbox, {n}"),
            };
            let mut inbox = press_row("needs-you".into(), label, open_needs).child(
                text("Inbox")
                    .font(k.ty.ui_medium)
                    .color(k.c.text_base)
                    .grow(1.0),
            );
            if owed > 0 {
                inbox = inbox.child(
                    text(owed.to_string())
                        .font(k.ty.small_medium)
                        .color(k.c.warning.fg),
                );
            }
            col()
                .w_full()
                .pb(16.0)
                .child(inbox)
                .child(channels(&lists.nav, None, k, true))
                .child(direct(&lists.nav, k))
                .child(yard(Some(lists), health, k))
        }
        (Some(note), _) if health.is_some() => col()
            .w_full()
            .pb(16.0)
            .child(note)
            .child(yard(None, health, k)),
        (Some(note), _) => note,
        _ => unreachable!("not_ready covers the other reads"),
    };
    // The column is as tall as the window, and taller when the larger text gives the header, the
    // warning, a few rows and the foot more than that: it then scrolls as a whole.
    let column = col()
        .w_full()
        .min_h_frac(1.0)
        .child(header(home, false, k))
        .child(search_capsule(k))
        .children(warning(device, k))
        .child(list(home, body, 3.0 * (k.ty.ui.line_height + 16.0), k))
        .child(
            row()
                .w_full()
                .px(16.0 - (super::icons::TARGET - super::icons::GEAR_SIZE) / 2.0)
                .child(
                    super::icons::glyph_sized(
                        &super::icons::GEAR,
                        "Settings",
                        super::icons::GEAR_SIZE,
                    )
                    .on_press(super::settings::open)
                    .build(k)
                    .key("side-settings"),
                ),
        );
    col()
        .key("home")
        .h_full()
        .fill(k.c.bg_base)
        .scroll(ScrollSpec::default())
        .child(column)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::Runtime;
    use rune::prefs::Prefs;

    use super::*;
    use crate::fixtures::Fake;
    use crate::ui_tests::{KEPT, MAC, PHONE, has, home_settled, kept, read, runtime, until};

    #[test]
    fn pull_while_down_shows_busy_and_does_not_start_a_second_read() {
        let fake = Arc::new(Fake::console());
        let mut rt = running(&fake);
        fake.fail_reads("/api/nav", Some(500));
        rt.update(|st, _| refresh(st));
        until(&mut rt, |st| health(st) == Some(Health::Down));
        fake.fail_reads("/api/nav", None);
        fake.hold_reads("/api/nav");
        let held = fake.blocked();
        rt.update(|st, _| refresh(st));
        until_held(&mut rt, &fake, held);
        let held = fake.blocked();
        rt.update(|st, _| {
            find(st).unwrap().pull.set(-64.0);
            assert!(pulled(st));
            assert!(pull_read(st));
            assert!(!pull_read(st));
        });
        until_held(&mut rt, &fake, held);
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "pull-spinner"));
        fake.release_reads();
        until(&mut rt, |st| health(st).is_none() && !reading(st));
        assert!(!read(&mut rt, |st| st
            .screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Home(h) if h.busy))));
    }

    #[test]
    fn pull_while_loading_blocked_before_first_frame_reproduces_spinner_race() {
        let fake = Arc::new(Fake::console());
        fake.fail_reads("/api/nav", Some(500));
        fake.hold_reads("/api/nav");
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| {
            assert!(matches!(find(st).unwrap().read, Read::Loading));
            assert!(pull_read(st));
        });
        let start = std::time::Instant::now();
        while fake.blocked() == 0 {
            assert!(start.elapsed() < std::time::Duration::from_secs(10));
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
            if fake.blocked() > 0 {
                break;
            }
        }
        let spinner = has(&rt, "pull-spinner");
        fake.release_reads();
        assert!(spinner, "the spinner is missing when the read blocks before the first frame");
    }

    #[test]
    fn pull_while_loading_starts_a_read_and_failure_ends_busy() {
        let fake = Arc::new(Fake::console());
        fake.fail_reads("/api/nav", Some(500));
        fake.hold_reads("/api/nav");
        let before = fake.asked().len();
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| {
            assert!(matches!(find(st).unwrap().read, Read::Loading));
            assert!(pull_read(st));
        });
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
            if fake.blocked() > 0 {
                break;
            }
        }
        assert!(
            fake.blocked() > 0,
            "the pulled read is held before its timer"
        );
        assert!(
            fake.asked().len() > before,
            "the pull starts a read immediately"
        );
        assert!(has(&rt, "pull-spinner"));
        fake.release_reads();
        until(&mut rt, |st| fails(st) > 0);
        assert!(!has(&rt, "pull-spinner"));
        assert!(!read(&mut rt, |st| st
            .screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Home(h) if h.busy))));
    }

    /// Home read with `prefs`, once its lists land and, from 900 points, a place is open.
    fn opened(prefs: Prefs, size: (f32, f32)) -> Runtime<State> {
        let mut rt = runtime(&Arc::new(Fake::console()), prefs, size);
        rt.update(|st, _| refresh(st));
        until(&mut rt, home_settled);
        if size.0 >= super::super::WIDE {
            until(&mut rt, |st| st.depth() > 1);
        }
        rt
    }

    fn place(rt: &mut Runtime<State>) -> String {
        read(rt, |st| match st.top() {
            Screen::Channel(c) => c.place.title(),
            Screen::System(_) => "System".into(),
            Screen::Stub(_) => "stub".into(),
            Screen::Tickets(_) => "tickets".into(),
            Screen::Reports(_) => "reports".into(),
            Screen::Home(_) => "Home".into(),
            _ => "other".into(),
        })
    }

    fn kept_place(rt: &mut Runtime<State>) -> Option<String> {
        read(rt, |st| st.prefs.get::<String>(PLACE))
    }

    #[test]
    fn the_phone_lists_six_channels_unread_first_then_more_channels_and_fewer_channels() {
        let mut rt = opened(kept(KEPT), PHONE);
        rt.update(|st, _| {
            let Some(Home {
                read: Read::Ready(l),
                ..
            }) = find(st)
            else {
                panic!("read")
            };
            for (i, unread) in [0, 0, 3].into_iter().enumerate() {
                l.nav.works.push(crate::client::nav::Work {
                    slug: format!("w{i}"),
                    name: format!("W{i}"),
                    kind: "work".into(),
                    open: 0,
                    needs_you: 0,
                    unread,
                    last_at: Some(i as i64),
                    hidden: false,
                });
            }
        });
        rt.frame(1.0 / 60.0);
        let rows = |rt: &Runtime<State>| {
            rt.elements()
                .into_iter()
                .filter(|e| !e.exiting)
                .filter_map(|e| e.key)
                .filter(|k| k.starts_with("channel-"))
                .collect::<Vec<_>>()
        };
        let first = rows(&rt);
        assert_eq!(first.len(), 6, "{first:?}");
        assert!(
            has(&rt, "channel-w2") && !has(&rt, "channel-w0"),
            "the unread one is in the six: {first:?}"
        );
        assert!(crate::ui_tests::texts(&rt).contains(&"More channels".to_string()));
        rt.click("channels-more");
        rt.frame(1.0 / 60.0);
        assert_eq!(rows(&rt).len(), 9);
        assert!(crate::ui_tests::texts(&rt).contains(&"Fewer channels".to_string()));
        rt.click("channels-more");
        rt.frame(1.0 / 60.0);
        assert_eq!(rows(&rt), first, "Fewer channels cuts to the same six");
    }

    #[test]
    fn the_phone_orders_channels_needs_you_or_unread_first_then_by_latest_post() {
        let mut rt = opened(kept(KEPT), PHONE);
        rt.update(|st, _| {
            let Some(Home {
                read: Read::Ready(l),
                ..
            }) = find(st)
            else {
                panic!("read")
            };
            l.nav.general.unread = 0;
            l.nav.general.needs_you = 0;
            l.nav.general.last_at = Some(0);
            l.nav.works.clear();
            // (slug, needs_you, unread, last_at)
            for (slug, needs_you, unread, last) in [
                ("a", 0, 0, 1),
                ("b", 2, 0, 5),
                ("c", 0, 4, 3),
                ("d", 0, 0, 9),
                ("e", 0, 0, 8),
                ("f", 0, 0, 7),
                ("g", 0, 0, 6),
            ] {
                l.nav.works.push(crate::client::nav::Work {
                    slug: slug.into(),
                    name: slug.to_uppercase(),
                    kind: "work".into(),
                    open: 0,
                    needs_you,
                    unread,
                    last_at: Some(last),
                    hidden: false,
                });
            }
        });
        rt.frame(1.0 / 60.0);
        let rows: Vec<String> = rt
            .elements()
            .into_iter()
            .filter(|e| !e.exiting)
            .filter_map(|e| e.key)
            .filter(|k| k.starts_with("channel-"))
            .collect();
        // b is promoted by needs-you alone, c by unread; then the rest by latest post.
        assert_eq!(
            rows,
            [
                "channel-b",
                "channel-c",
                "channel-d",
                "channel-e",
                "channel-f",
                "channel-g"
            ]
        );
    }

    #[test]
    fn the_mac_opens_general_on_first_run_and_the_phone_opens_home() {
        let mut rt = opened(kept(KEPT), MAC);
        assert_eq!(place(&mut rt), "General");
        assert!(has(&rt, "main") && !has(&rt, "needs-list"), "not Needs you");
        let mut rt = opened(kept(KEPT), PHONE);
        assert_eq!(place(&mut rt), "Home");
    }

    #[test]
    fn the_mac_opens_the_place_last_open_or_general_when_it_is_gone() {
        for (kept_as, shown) in [
            ("role:surveyor", "Surveyor"),
            ("work:eval", "Eval"),
            ("system", "System"),
            ("work:no-such-work", "General"),
            ("role:no-such-role", "General"),
        ] {
            let mut prefs = kept(KEPT);
            prefs.set(PLACE, kept_as).unwrap();
            let mut rt = opened(prefs, MAC);
            assert_eq!(place(&mut rt), shown, "{kept_as}");
        }
    }

    #[test]
    fn a_place_opened_is_kept_and_so_are_the_stubs_tickets_and_reports() {
        let mut rt = opened(kept(KEPT), MAC);
        assert_eq!(kept_place(&mut rt).as_deref(), Some("general"));
        crate::ui_tests::tap(&mut rt, "channel-eval");
        rt.frame(1.0 / 60.0);
        assert_eq!(kept_place(&mut rt).as_deref(), Some("work:eval"));
        rt.update(|_, tx| tx.scroll_into_view_in("home-list", "home-system"));
        rt.frame(1.0 / 60.0);
        crate::ui_tests::tap(&mut rt, "home-system");
        rt.frame(1.0 / 60.0);
        assert_eq!(kept_place(&mut rt).as_deref(), Some("system"));
        for (key, name) in [("home-reports", "Reports"), ("home-tickets", "Tickets")] {
            rt.update(move |_, tx| tx.scroll_into_view_in("home-list", key));
            rt.frame(1.0 / 60.0);
            crate::ui_tests::tap(&mut rt, key);
            rt.frame(1.0 / 60.0);
            assert_eq!(place(&mut rt), name.to_lowercase());
            assert_eq!(
                kept_place(&mut rt).as_deref(),
                Some(name.to_lowercase().as_str())
            );
        }
    }

    #[test]
    fn the_mac_opens_tickets_or_reports_when_that_was_the_last_place() {
        for kept_as in ["tickets", "reports"] {
            let mut prefs = kept(KEPT);
            prefs.set(PLACE, kept_as).unwrap();
            let mut rt = opened(prefs, MAC);
            assert_eq!(place(&mut rt), kept_as);
        }
    }

    #[test]
    fn a_failed_needs_you_read_keeps_inbox_as_the_place_to_open() {
        use crate::ui_tests::{Console, unedited};
        let console = Console::new(unedited);
        console.fail(&["/api/needs-you"]);
        let mut prefs = kept(KEPT);
        prefs.set(PLACE, "inbox").unwrap();
        let mut rt = crate::ui_tests::headless(
            super::super::app(
                Arc::clone(&console) as _,
                prefs,
                crate::ui_tests::device(MAC, crate::profile::Profile::None),
            ),
            MAC,
        );
        rt.frame(0.0);
        rt.update(|st, _| refresh(st));
        until(&mut rt, home_settled);
        until(&mut rt, |st| st.depth() > 1);
        assert_eq!(place(&mut rt), "General");
        assert_eq!(kept_place(&mut rt).as_deref(), Some("inbox"));
    }

    #[test]
    fn settings_opened_before_the_lists_land_leaves_the_kept_place_for_back() {
        let mut prefs = kept(KEPT);
        prefs.set(PLACE, "system").unwrap();
        let fake = Arc::new(Fake::console());
        // The nav waits until Settings is open: a read that landed before the tap would open
        // the kept place first, and Settings would replace it (t-1172).
        fake.hold_reads("/api/nav");
        let mut rt = runtime(&fake, prefs, MAC);
        rt.update(|st, _| refresh(st));
        crate::ui_tests::tap(&mut rt, "side-settings");
        assert!(
            read(&mut rt, |st| matches!(st.top(), Screen::Settings(_))),
            "Settings is open before the lists land"
        );
        fake.release_reads();
        until(&mut rt, home_settled);
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(place(&mut rt), "other", "Settings is still open");
        rt.update(|st, _| super::super::back(st));
        until(&mut rt, |st| st.depth() > 1);
        assert_eq!(place(&mut rt), "System");
    }

    #[test]
    fn the_nav_draws_while_needs_you_and_the_inbox_are_still_held_back() {
        let fake = Arc::new(Fake::console());
        // The two optional reads hang: the nav alone must land and settle Home (t-1189, F-5460).
        fake.hold_reads("/api/needs-you");
        fake.hold_reads_also("/api/inbox");
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| refresh(st));
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Home(h) if matches!(h.read, Read::Ready(_))),
        );
        assert!(
            read(&mut rt, |st| matches!(
                st.top(),
                Screen::Home(h) if matches!(h.read, Read::Ready(_))
            )),
            "the nav's lists are drawn without the other two reads"
        );
        assert!(has(&rt, "home-health"));
        assert!(read(&mut rt, |st| !home_settled(st)));
        fake.release_reads();
        until(&mut rt, home_settled);
    }

    #[test]
    fn pull_remains_busy_until_held_parts_land() {
        for inbox in [false, true] {
            for path in ["/api/needs-you", "/api/inbox"] {
                let fake = Arc::new(Fake::console());
                let mut rt = runtime(&fake, kept(KEPT), PHONE);
                rt.update(|st, _| refresh(st));
                until(&mut rt, home_settled);
                fake.hold_reads(path);
                rt.update(|st, _| assert!(begin_pull(st, inbox)));
                until(&mut rt, |st| matches!(st.top(), Screen::Home(h)
                    if h.reading.is_none() && (h.needs_pending || h.unread_pending)));
                assert!(read(&mut rt, |st| matches!(st.top(), Screen::Home(h)
                    if if inbox { h.inbox_busy } else { h.busy })));
                rt.update(|st, _| assert!(!begin_pull(st, inbox)));
                fake.release_reads();
                until(&mut rt, home_settled);
                assert!(read(&mut rt, |st| matches!(st.top(), Screen::Home(h)
                    if !h.busy && !h.inbox_busy)));
            }
        }
    }

    #[test]
    fn pending_parts_are_not_superseded_by_the_scheduled_tick() {
        for path in ["/api/needs-you", "/api/inbox"] {
            let fake = Arc::new(Fake::console());
            fake.hold_reads(path);
            let mut rt = runtime(&fake, kept(KEPT), PHONE);
            rt.update(|st, _| refresh(st));
            until(&mut rt, |st| {
                matches!(st.top(), Screen::Home(h)
                if matches!(h.read, Read::Ready(_)) && h.reading.is_none()
                    && (h.needs_pending || h.unread_pending))
            });
            until_held(&mut rt, &fake, 0);
            let attempt = read(&mut rt, |st| st.attempt);
            rt.frame(EVERY + 0.5);
            let after = read(&mut rt, |st| st.attempt);
            fake.release_reads();
            assert_eq!(after, attempt, "{path} must finish before the next pass");
            until(&mut rt, home_settled);
        }
    }

    #[test]
    fn mac_home_shows_loading_while_needs_you_is_pending() {
        let fake = Arc::new(Fake::console());
        fake.hold_reads("/api/needs-you");
        let mut rt = runtime(&fake, kept(KEPT), MAC);
        rt.update(|st, _| {
            find(st).unwrap().opened = true;
            refresh(st);
        });
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Home(h) if matches!(h.read, Read::Ready(_))),
        );
        rt.frame(1.0 / 60.0);
        let words = crate::ui_tests::texts(&rt);
        assert!(words.iter().any(|s| s == "Loading"), "{words:?}");
        assert!(
            !words.iter().any(|s| s == "Could not read Needs you"),
            "{words:?}"
        );
        fake.release_reads();
    }

    #[test]
    fn inbox_waits_for_unread_without_showing_a_failure() {
        let fake = Arc::new(Fake::console());
        fake.hold_reads("/api/inbox");
        let mut rt = runtime(&fake, kept(KEPT), MAC);
        rt.update(|st, _| {
            find(st).unwrap().opened = true;
            refresh(st);
        });
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Home(h) if matches!(&h.read, Read::Ready(l) if l.needs.is_some()) && h.unread_pending),
        );
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "unread-loading"));
        assert!(!has(&rt, "unread-unknown"));
        fake.release_reads();
        until(&mut rt, home_settled);
    }

    #[test]
    fn kept_inbox_waits_for_successful_needs_read() {
        let fake = Arc::new(Fake::console());
        fake.hold_reads("/api/needs-you");
        let mut prefs = kept(KEPT);
        prefs.set(PLACE, "inbox").unwrap();
        let mut rt = runtime(&fake, prefs, MAC);
        rt.update(|st, _| refresh(st));
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Home(h) if matches!(h.read, Read::Ready(_)) && h.needs_pending),
        );
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        assert!(read(&mut rt, |st| st.depth() == 1));
        fake.release_reads();
        until(&mut rt, |st| st.depth() > 1);
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::Needs(_))));
        assert_eq!(kept_place(&mut rt).as_deref(), Some("inbox"));
    }

    #[test]
    fn no_health_dot_is_drawn_before_a_read_has_answered() {
        let fake = Arc::new(Fake::console());
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.frame(0.0);
        assert!(!has(&rt, "home-health"), "yard is not known to run yet");
        rt.update(|st, _| refresh(st));
        until(&mut rt, home_settled);
        assert!(has(&rt, "home-health"));
    }

    #[test]
    fn the_phone_title_scrolls_away_and_a_yard_pill_takes_its_place() {
        let mut rt = opened(kept(KEPT), (PHONE.0, 480.0));
        assert!(!has(&rt, "home-pill"));
        let [_, title_y, _, _] = crate::ui_tests::rect(&rt, "home-title");
        let list = crate::ui_tests::rect(&rt, "home-list");
        rt.wheel(list[0] + list[2] / 2.0, list[1] + list[3] / 2.0, -4000.0);
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
        let [_, moved_y, _, moved_h] = crate::ui_tests::rect(&rt, "home-title");
        assert!(
            moved_y + moved_h < list[1],
            "title {title_y} then {moved_y}: still in view"
        );
        assert!(
            has(&rt, "home-pill"),
            "the pill shows once the title is under the top"
        );
        rt.wheel(list[0] + list[2] / 2.0, list[1] + list[3] / 2.0, 4000.0);
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
        assert!(!has(&rt, "home-pill"));
    }

    #[test]
    fn the_system_row_draws_the_paused_mark_the_header_draws() {
        let fake = Arc::new(Fake::console());
        let mut nav: serde_json::Value =
            serde_json::from_str(crate::fixtures::nav::serve("/api/nav").unwrap()).unwrap();
        nav["system"]["state"] = "paused".into();
        fake.serve("/api/nav", nav.to_string());
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| refresh(st));
        until(&mut rt, home_settled);
        let bars = crate::ui_tests::texts(&rt)
            .iter()
            .filter(|t| *t == "‖")
            .count();
        assert_eq!(bars, 2, "the header's mark and the System row's");
    }

    #[test]
    fn the_phone_list_ends_clear_of_the_bar_and_the_new_thread_button() {
        let mut rt = opened(kept(KEPT), PHONE);
        let list = crate::ui_tests::rect(&rt, "home-list");
        rt.wheel(list[0] + list[2] / 2.0, list[1] + list[3] / 2.0, -4000.0);
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
        let [_, bar_y, _, _] = crate::ui_tests::rect(&rt, "home-bar");
        let [_, new_y, _, _] = crate::ui_tests::rect(&rt, "home-new");
        let [_, reports_y, _, reports_h] = crate::ui_tests::rect(&rt, "home-reports");
        let end = reports_y + reports_h;
        assert!(
            end <= new_y && end <= bar_y,
            "last row ends at {end}, + at {new_y}, bar at {bar_y}"
        );
    }

    /// How many times the fake was asked for the nav.
    fn navs(fake: &Fake) -> usize {
        fake.asked()
            .iter()
            .filter(|u| u.ends_with("/api/nav"))
            .count()
    }

    /// Frames of 1/60 s until the fake has been asked for the nav more than `before` times: the
    /// read has started and, if held, is held. Fails after 10 s.
    #[track_caller]
    fn until_asked(rt: &mut Runtime<State>, fake: &Fake, before: usize) {
        let start = std::time::Instant::now();
        while navs(fake) <= before {
            assert!(
                start.elapsed() < std::time::Duration::from_secs(10),
                "no nav read in 10 s"
            );
            rt.frame(1.0 / 60.0);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// Frames of 1/60 s until more than `before` reads are held in the fake, past being recorded:
    /// a read is asked before it is held, so being asked is not enough. Fails after 10 s.
    #[track_caller]
    fn until_held(rt: &mut Runtime<State>, fake: &Fake, before: usize) {
        let start = std::time::Instant::now();
        while fake.blocked() <= before {
            assert!(
                start.elapsed() < std::time::Duration::from_secs(10),
                "no read held in 10 s"
            );
            rt.frame(1.0 / 60.0);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// t-1258: Down stays while one read has not landed. Home starts no other read while the last
    /// one is out, and gives that read no deadline, so a read whose answer never lands (a task
    /// that died, an answer the UI thread never took) keeps Down on screen until a relaunch.
    #[test]
    fn a_read_that_never_lands_is_given_up_and_read_again() {
        let fake = Arc::new(Fake::console());
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| refresh(st));
        until(&mut rt, home_settled);
        fake.fail_reads("/api/nav", Some(500));
        rt.update(|st, _| refresh(st));
        until(&mut rt, |st| health(st) == Some(Health::Down));
        // yardd is back, but the next read's answer is held: it never lands.
        fake.fail_reads("/api/nav", None);
        fake.hold_reads("/api/nav");
        let held = fake.blocked();
        rt.update(|st, _| refresh(st));
        until_held(&mut rt, &fake, held);
        let out = navs(&fake);
        // Past one retry interval and still within the limit, the read is waited on.
        rt.frame(EVERY + 0.01);
        assert_eq!(navs(&fake), out, "the read out was not waited on");
        // Past the limit it is given up and read again, though the answer never came.
        rt.frame(OUT_LIMIT);
        until_held(&mut rt, &fake, held + 1);
        assert!(navs(&fake) > out);
        fake.release_reads();
    }

    /// Home on the phone, its lists landed and running.
    fn running(fake: &Arc<Fake>) -> Runtime<State> {
        let mut rt = runtime(fake, kept(KEPT), PHONE);
        rt.update(|st, _| refresh(st));
        until(&mut rt, home_settled);
        assert_eq!(read(&mut rt, health), None);
        rt
    }

    /// Home's failed reads in a row.
    fn fails(st: &State) -> u32 {
        st.screens
            .iter()
            .find_map(|(_, s)| match s {
                Screen::Home(h) => Some(h.fails),
                _ => None,
            })
            .unwrap_or_default()
    }

    /// Frames of 1/60 s until `done`, failing if Home shows Down on the way.
    fn until_never_down(rt: &mut Runtime<State>, done: impl Fn(&State) -> bool) {
        until(rt, |st| {
            assert_ne!(
                health(st),
                Some(Health::Down),
                "one failed read showed Down"
            );
            done(st)
        });
    }

    /// t-1258, a single failed read: it is retried within a second, and Down does not show.
    #[test]
    fn one_failed_read_is_retried_at_once_without_down() {
        let fake = Arc::new(Fake::console());
        let mut rt = running(&fake);
        fake.fail_reads("/api/nav", Some(500));
        rt.update(|st, _| refresh(st));
        until_never_down(&mut rt, |st| fails(st) == 1);
        fake.fail_reads("/api/nav", None);
        let wait = read(&mut rt, |st| st.due.unwrap() - st.clock);
        assert!(wait <= 1.0, "the retry waits {wait} s");
        until_never_down(&mut rt, |st| fails(st) == 0 && !reading(st));
        assert_eq!(read(&mut rt, health), None);
    }

    /// t-1258, failed reads and timeouts: Down shows only after the retries fail, the retries back
    /// off to a cap of 30 s or less, and the first read that lands clears Down.
    #[test]
    fn reads_that_keep_failing_show_down_then_clear_within_one_retry() {
        for status in [500, 0] {
            let fake = Arc::new(Fake::console());
            let mut rt = running(&fake);
            fake.fail_reads("/api/nav", Some(status));
            rt.update(|st, _| refresh(st));
            until_never_down(&mut rt, |st| fails(st) == TRIES - 1);
            until(&mut rt, |st| health(st) == Some(Health::Down));
            assert_eq!(
                read(&mut rt, fails),
                TRIES,
                "status {status}: Down before the retries ran out"
            );
            // The retries back off, and never wait longer than 30 s.
            let waits: Vec<f64> = (1..=10).map(backoff).collect();
            assert!(waits.windows(2).all(|w| w[0] <= w[1]), "{waits:?}");
            assert!(waits.iter().all(|w| *w <= 30.0), "{waits:?}");
            // yardd answers again: the next retry, at most one interval away, clears Down.
            fake.fail_reads("/api/nav", None);
            let wait = read(&mut rt, |st| st.due.unwrap() - st.clock);
            assert!(
                wait <= backoff(TRIES),
                "status {status}: the retry waits {wait} s"
            );
            rt.frame(wait + 0.01);
            until(&mut rt, |st| health(st).is_none());
        }
    }

    /// t-1258, a yardd restart that drops the read that is out: its answer never lands, so after
    /// [`OUT_LIMIT`] it is given up and read again, and that read clears Down.
    #[test]
    fn a_read_dropped_by_a_restart_is_given_up_and_the_next_clears_down() {
        let fake = Arc::new(Fake::console());
        let mut rt = running(&fake);
        fake.fail_reads("/api/nav", Some(0));
        rt.update(|st, _| refresh(st));
        until(&mut rt, |st| health(st) == Some(Health::Down));
        // The restart: the next read is taken and never answered.
        fake.fail_reads("/api/nav", None);
        fake.hold_reads("/api/nav");
        let held = fake.blocked();
        rt.update(|st, _| refresh(st));
        until_held(&mut rt, &fake, held);
        // yardd is back, and the lost read stays lost: no later read is held.
        fake.hold_reads("/nowhere");
        let out = navs(&fake);
        rt.frame(EVERY + 0.01);
        assert_eq!(
            read(&mut rt, health),
            Some(Health::Down),
            "within its limit, it is waited on"
        );
        assert_eq!(navs(&fake), out);
        rt.frame(OUT_LIMIT);
        until(&mut rt, |st| health(st).is_none());
        assert!(navs(&fake) > out, "no read after the lost one");
        fake.release_reads();
    }

    /// t-1258, a read that stalls through its deadline and then times out, three times: each is a
    /// failed read, Down shows on the third and not before, and the first read that lands
    /// afterwards clears it.
    #[test]
    fn reads_that_time_out_show_down_after_the_retries_and_recover() {
        let stall = std::time::Duration::from_millis(150);
        let fake = Arc::new(Fake::console());
        let mut rt = running(&fake);
        // Every nav read waits out the stall, then has no answer, as one the client gives up on.
        fake.time_out_reads("/api/nav", Some(stall));
        let start = std::time::Instant::now();
        rt.update(|st, _| refresh(st));
        assert!(read(&mut rt, reading));
        for tried in 1..TRIES {
            until_never_down(&mut rt, |st| fails(st) == tried);
        }
        until(&mut rt, |st| health(st) == Some(Health::Down));
        assert_eq!(
            read(&mut rt, fails),
            TRIES,
            "Down before the retries ran out"
        );
        assert!(
            start.elapsed() >= stall * TRIES,
            "the reads did not wait out their stall"
        );
        // yardd answers again: the next retry clears Down within its interval.
        fake.time_out_reads("/api/nav", None);
        let wait = read(&mut rt, |st| st.due.unwrap() - st.clock);
        assert!(wait <= backoff(TRIES), "the retry waits {wait} s");
        until(&mut rt, |st| health(st).is_none());
        assert_eq!(read(&mut rt, fails), 0);
    }

    /// Whether Home still shows Loading.
    fn loading(st: &State) -> bool {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Home(h) if matches!(h.read, Read::Loading)))
    }

    /// t-1258, a launch with the console unreachable: the first failed read is retried, not shown
    /// as Down; Down shows after the retries fail, and the first read that lands clears it.
    #[test]
    fn a_first_read_that_fails_is_retried_before_down_shows() {
        let fake = Arc::new(Fake::console());
        fake.fail_reads("/api/nav", Some(500));
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| refresh(st));
        until_never_down(&mut rt, |st| fails(st) == 1);
        assert!(read(&mut rt, loading), "the first failure shows an error");
        until_never_down(&mut rt, |st| fails(st) == TRIES - 1);
        until(&mut rt, |st| health(st) == Some(Health::Down));
        assert_eq!(read(&mut rt, fails), TRIES);
        fake.fail_reads("/api/nav", None);
        until(&mut rt, |st| health(st).is_none() && home_settled(st));
        assert_eq!(read(&mut rt, fails), 0);
    }

    /// t-1258, back to the foreground after a network change: a Home that is down reads at once,
    /// giving up the read that is out, with no frame time passing.
    #[test]
    fn coming_back_to_the_foreground_reads_at_once_and_clears_down() {
        let fake = Arc::new(Fake::console());
        let mut rt = running(&fake);
        fake.fail_reads("/api/nav", Some(0));
        rt.update(|st, _| refresh(st));
        until(&mut rt, |st| health(st) == Some(Health::Down));
        // The next read hangs on a connection from before the network change.
        fake.fail_reads("/api/nav", None);
        fake.hold_reads("/api/nav");
        let held = fake.blocked();
        rt.update(|st, _| refresh(st));
        until_held(&mut rt, &fake, held);
        fake.hold_reads("/nowhere");
        let due = read(&mut rt, |st| st.due.unwrap());
        rt.update(|st, tx| super::super::shown(st, true, tx));
        until(&mut rt, |st| health(st).is_none());
        // Landed on frames of 1/60 s, well before the schedule or the lost read's limit.
        assert!(
            read(&mut rt, |st| st.clock) < due,
            "the read waited for the schedule"
        );
        fake.release_reads();
    }

    /// t-1258, back to the foreground with Home running and no read out: it still reads at once,
    /// not at the next tick.
    #[test]
    fn coming_back_to_the_foreground_reads_at_once_when_running() {
        let fake = Arc::new(Fake::console());
        let mut rt = running(&fake);
        assert!(!read(&mut rt, reading));
        let due = read(&mut rt, |st| st.due.unwrap());
        let before = navs(&fake);
        rt.update(|st, tx| super::super::shown(st, true, tx));
        assert!(
            read(&mut rt, reading),
            "no read started with the hook, before any frame"
        );
        until_asked(&mut rt, &fake, before);
        until(&mut rt, |st| !reading(st));
        // On frames of 1/60 s: the schedule, `due`, was ten seconds away.
        assert!(
            read(&mut rt, |st| st.clock) < due,
            "the read waited for the schedule"
        );
    }

    /// t-1258, the window closed: no frame runs, so the clock stands still, and a nav read that
    /// never lands is given up by the closed ticks, [`EVERY`] apart, and read again.
    #[test]
    fn a_closed_windows_lost_nav_read_is_given_up_without_a_frame() {
        let fake = Arc::new(Fake::console());
        let mut rt = running(&fake);
        fake.hold_reads("/api/nav");
        let held = fake.blocked();
        assert!(read_started(&mut rt));
        until_held(&mut rt, &fake, held);
        let out = navs(&fake);
        let ticks = (OUT_LIMIT / EVERY).ceil() as u32;
        for tick in 1..ticks {
            assert!(
                !read_started(&mut rt),
                "tick {tick} gave up a read at {} s",
                f64::from(tick) * EVERY
            );
        }
        assert_eq!(navs(&fake), out);
        assert!(
            read_started(&mut rt),
            "tick {ticks}: the lost read was still waited on"
        );
        until_held(&mut rt, &fake, held + 1);
        fake.release_reads();
    }

    /// One closed-window tick of the nav read, with no frame: whether it started a read.
    fn read_started(rt: &mut Runtime<State>) -> bool {
        let started = std::sync::atomic::AtomicBool::new(false);
        let started = Arc::new(started);
        let flag = Arc::clone(&started);
        rt.update(move |st, _| flag.store(tick_nav(st), std::sync::atomic::Ordering::Relaxed));
        started.load(std::sync::atomic::Ordering::Relaxed)
    }
}
