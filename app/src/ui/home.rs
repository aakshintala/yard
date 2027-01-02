//! Home: Channels, Direct and the "Yard" list (Tickets, System) under "Yard" and the
//! health dot. Under 900 points it is a screen with the bottom bar, "Yard" as its large title, the
//! Settings gear at its top right and the floating "+" for a new thread (console-api.md, "The
//! phone, under 900px"); from 900 the same parts, with the search capsule and Recent, are the left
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
use super::{Device, Screen, State, field, image, mark, open_about, system_panel};
use crate::client::inbox::Unread;
use crate::client::nav::{self, Nav};
use crate::client::needs_you::NeedsYou;
use crate::client::topics::Channel;
use crate::client::works::Change;
use crate::profile;

mod availability;
mod capsule;
mod health;
mod lists;
mod names;
mod open;

use capsule::{TITLE_GONE, search_capsule, yard_pill};
pub(crate) use health::Health;
pub(super) use health::health;
use health::{health_of, yard};
pub(super) use lists::{channel_sign, sign_column};
use lists::{channels, direct, list, not_ready};
pub(crate) use names::{id_name, name};
#[cfg(test)]
use open::PLACE;
pub(super) use open::{keep_place, open_direct, open_kept, open_stub};

pub(super) mod reads;
pub(crate) use reads::{EVERY, refresh};
pub(super) use reads::{
    foreground, pull_inbox_read, pull_read, pulled, tick, tick_nav, title_moved,
};
mod rows;
#[cfg(test)]
use reads::{OUT_LIMIT, TRIES, backoff, begin_pull};
use rows::count;
pub(super) use rows::{heading, list_row, owed_entry, owed_parts, press_row, with_thread_menu};

pub(crate) struct Home {
    pub(crate) origin: String,
    pub(crate) read: Read,
    availability: Option<bool>,
    availability_busy: bool,
    availability_reading: bool,
    availability_epoch: u64,
    availability_error: Option<String>,
    /// The attempt of the read started last, until its answer lands.
    reading: Option<u64>,
    /// The frame clock when that read started, to give it up after
    /// [`OUT_LIMIT`](reads::OUT_LIMIT).
    since: f64,
    /// While the window is closed no frame runs, so `since` cannot age: the closed ticks that
    /// found that read still out, to give it up after [`OUT_LIMIT`](reads::OUT_LIMIT) of
    /// them.
    skipped: u32,
    /// Failed or given-up reads since the last one that landed: Down shows at [`TRIES`].
    fails: u32,
    /// Reads since the last one that landed that failed, were given up or were answered 401
    /// `sign_in`: the retry waits as [`backoff`] of this. A sign-in answer clears `fails` but
    /// not this, so Home never reads more often for being signed out.
    misses: u32,
    /// The list's scroll offset, set as it scrolls: below zero is a pull past the top.
    pub(super) pull: Rc<Cell<f32>>,
    /// The large "Yard" is under the top, so the pill shows; set from `pull` each frame.
    pill: bool,
    /// A pull reads once, and again only after the list is back at the top.
    armed: bool,
    /// A read requested by a pull is still out.
    pub(super) busy: bool,
    /// A read requested from Inbox is still out; only Inbox draws its spinner.
    pub(super) inbox_busy: bool,
    /// The last reads got no answer from `yardd`: set by [`TRIES`](reads::TRIES) failed reads
    /// in a row, at launch or after one that landed; cleared by one that lands. It outlives a
    /// read that kept the last lists, and the Loading of a retry.
    down: bool,
    /// The Mac has opened the kept place, or General, beside the left column (once per launch).
    opened: bool,
    /// A frame has passed with the lists landed: the place opens on the frame after the one
    /// they land on, so Home is drawn with its own reads first.
    waited: bool,
    /// The phone's Channels shows all, not six: "More channels" was pressed.
    more: bool,
    /// What Needs you's and Inbox's reads of this pass answered before the nav did.
    early: Early,
    /// Whether Home's own nav read has succeeded, rather than only the address check.
    nav_landed: bool,
    pub(crate) needs_pending: bool,
    pub(crate) unread_pending: bool,
}

/// The optional reads of a pass that landed before its nav: `Some(None)` is one that failed.
#[derive(Default)]
struct Early {
    needs: Option<Option<NeedsYou>>,
    unread: Option<Option<crate::client::inbox::Inbox>>,
}

// Home holds one; its size does not matter.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Read {
    Loading,
    Ready(Lists),
    Failed,
}

/// What Home draws. A Needs you read that fails, or a nav with no tickets count, keeps the last
/// one that landed; with none yet, Needs you is drawn as unread with its error, and Tickets with
/// no count.
pub(crate) struct Lists {
    pub(crate) nav: Nav,
    pub(crate) needs: Option<NeedsYou>,
    /// The open tickets, nav's `open_tickets` (console-api.md, "GET /api/nav"); the last count
    /// stays when a nav gives none.
    pub(crate) tickets: Option<u32>,
    /// Inbox's Unread: every other unread thread; the last list stays when a read fails.
    pub(crate) unread: Option<Vec<Unread>>,
    pub(crate) unread_needs: Option<Vec<Unread>>,
}

impl Home {
    fn new(origin: String, read: Read) -> Home {
        Home {
            origin,
            read,
            availability: None,
            availability_busy: false,
            availability_reading: false,
            availability_epoch: 0,
            availability_error: None,
            reading: None,
            since: 0.0,
            skipped: 0,
            fails: 0,
            misses: 0,
            pull: Rc::default(),
            pill: false,
            armed: true,
            busy: false,
            inbox_busy: false,
            down: false,
            opened: false,
            waited: false,
            more: false,
            early: Early::default(),
            nav_landed: false,
            needs_pending: false,
            unread_pending: false,
        }
    }

    pub(crate) fn loading(origin: String) -> Home {
        Home::new(origin, Read::Loading)
    }

    /// Home with the nav the field read, before the other lists are read.
    pub(crate) fn ready(origin: String, nav: Nav) -> Home {
        let lists = Lists {
            tickets: nav.open_tickets,
            nav,
            needs: None,
            unread: None,
            unread_needs: None,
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

/// Whether Home has drawn its first nav and the other first reads have finished.
pub(super) fn first_lists_landed(st: &State) -> bool {
    if st.signin.restoring() || st.signin.ended() {
        return false;
    }
    let origin = st.kept();
    st.screens.iter().any(|(_, s)| {
        matches!(s, Screen::Home(h)
        if origin.as_deref() == Some(&h.origin) && h.nav_landed && !h.needs_pending && !h.unread_pending
            && matches!(&h.read, Read::Ready(lists) if lists.needs.is_some() && lists.unread.is_some()))
    })
}

/// Whether every Home read in this pass has landed.
#[cfg(test)]
pub(crate) fn settled(st: &State) -> bool {
    st.screens.iter().all(|(_, s)| !matches!(s, Screen::Home(h) if matches!(h.read, Read::Loading) || h.reading.is_some() || h.needs_pending || h.unread_pending || h.availability_reading))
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

/// Puts the channel `slug` just opened into the nav Home has, with the values it was made with,
/// until the next read gives it.
pub(super) fn add_work(st: &mut State, slug: &str, name: &str, scope: &str, answers: Option<&str>) {
    if let Some(Home {
        read: Read::Ready(lists),
        ..
    }) = find(st)
        && !lists.nav.works.iter().any(|w| w.slug == slug)
    {
        lists.nav.works.push(nav::Work {
            slug: slug.to_owned(),
            name: name.to_owned(),
            scope: scope.to_owned(),
            answers: answers.map(str::to_owned),
            open: 0,
            needs_you: 0,
            unread: 0,
            last_at: None,
            hidden: false,
        });
    }
}

/// Puts a channel's new settings into the nav Home has, until the next read gives them.
pub(super) fn edit_work(st: &mut State, slug: &str, change: &Change) {
    if let Some(Home {
        read: Read::Ready(lists),
        ..
    }) = find(st)
        && let Some(w) = lists.nav.works.iter_mut().find(|w| w.slug == slug)
    {
        change.apply(w);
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
pub(crate) fn status(s: &crate::client::system::System) -> String {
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
/// while yard runs, the Paused mark and "Paused" while paused, the Bad mark and "Stalled" while
/// its dispatcher is stalled, the Bad mark and "Down" while `yardd` does not answer. Its word is its accessible name, and it opens System.
fn health_dot(health: Option<Health>, k: &Kit) -> El {
    use super::system_page::{Mark, mark};
    let (m, word) = match health {
        None => (Mark::Good, "Running"),
        Some(Health::Paused) => (Health::Paused.mark(), "Paused"),
        Some(Health::Stalled) => (Health::Stalled.mark(), "Stalled"),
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
/// and `narrow` is the device it is drawn on, with the "System at a glance" glyph and the Settings
/// gear at the top right (console-api.md, "The phone, under 900px", Home and Settings); from 900
/// the left column's foot has both.
fn header(home: &Home, narrow: Option<&Device>, k: &Kit) -> El {
    let phone = narrow.is_some();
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
    let mut controls = row()
        .grow(1.0)
        .gap(8.0)
        .center_y()
        .justify_end()
        .flex_wrap();
    if let Some(on) = home.availability {
        controls = controls.child(availability::control(on, home.availability_busy, k));
    }
    if let Some(device) = narrow {
        controls = controls
            .child(system_panel::control(
                device.system_panel,
                system_panel::HOME,
                k,
            ))
            .child(
                super::icons::glyph_sized(&super::icons::GEAR, "Settings", super::icons::GEAR_SIZE)
                    .on_press(super::settings::open)
                    .build(k)
                    .key("home-settings"),
            );
    }
    top = top.flex_wrap().child(controls);
    // The gear's 44 point target is taller than the title's line: its padding comes off the top,
    // so the title stays where it was.
    let pt = if phone || home.availability.is_some() {
        2.0
    } else {
        12.0
    };
    let pb = if !phone && home.availability.is_some() {
        3.0
    } else {
        8.0
    };
    let mut header = col().w_full().px(16.0).pt(pt).pb(pb).child(top.flex_wrap());
    if let Some(error) = &home.availability_error {
        header = header.child(
            text(error.clone())
                .font(k.ty.small)
                .color(k.c.text_base)
                .wrap()
                .key("availability-error"),
        );
    }
    header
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

/// Home under 900 points: the large "Yard" with the health dot, the "System at a glance" glyph
/// and the Settings gear, then Channels, Direct and the "Yard" list, and the floating "+". The bar under it is
/// [`super::bar`]'s.
pub(crate) fn view(home: &Home, k: &Kit, _back: bool, device: &Device) -> El {
    let health = health_of(home);
    // The foot keeps the last row clear of the bar and of the "+" floating over the list.
    let foot = super::bar::CLEAR + 16.0 + new_thread_side(k) + 8.0;
    let body = match (not_ready(home, k), &home.read) {
        (None, Read::Ready(lists)) => col()
            .w_full()
            .pb(foot)
            .child(header(home, Some(device), k))
            .child(channels(&lists.nav, Some(home.more), k, !device.phone))
            .child(direct(&lists.nav, k))
            .child(yard(Some(lists), health, k)),
        // Down, with no lists to draw: the System row stays the way to System.
        (Some(note), _) if health.is_some() => col()
            .w_full()
            .pb(foot)
            .child(header(home, Some(device), k))
            .child(note)
            .child(yard(None, health, k)),
        (Some(note), _) => col()
            .w_full()
            .child(header(home, Some(device), k))
            .child(note),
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

/// The main column on the Mac before a place is picked: an empty card, saying while the lists
/// are not in that they load or could not be read.
pub(crate) fn view_main(home: &Home, k: &Kit, device: &Device) -> El {
    let quiet = match home.read {
        Read::Ready(_) => None,
        Read::Loading => super::card::waiting(false, device, k),
        Read::Failed => super::card::waiting(true, device, k),
    };
    let title = super::card::title("Yard", device, k).fit(k);
    col()
        .key("main-empty")
        .w_full()
        .h_full()
        .child(super::card::bar(device).child(super::card::words(title, quiet)))
}

/// Home from 900 points: the left column (console-api.md, "The left column"). "Yard" and the
/// health dot, the search capsule, Recent with its count, Channels, Direct, the "Yard" rows, and
/// the Settings gear and the "System at a glance" glyph at the foot.
pub(crate) fn column(home: &Home, k: &Kit, device: &Device) -> El {
    let health = health_of(home);
    let body = match (not_ready(home, k), &home.read) {
        (None, Read::Ready(lists)) => {
            // The count is `nav.needs_you`: every Needs-you entry and the answers on their way
            // (console-api.md, "Needs you"), not the topic rows alone.
            let owed = lists.nav.needs_you as usize;
            let label = match owed {
                0 => "Recent".to_owned(),
                n => format!("Recent, {n}"),
            };
            let mut recent = press_row("recent".into(), label, super::recent::open).child(
                text("Recent")
                    .font(k.ty.ui_medium)
                    .color(k.c.text_base)
                    .grow(1.0),
            );
            if owed > 0 {
                recent = recent.child(
                    text(owed.to_string())
                        .font(k.ty.small_medium)
                        .color(k.c.warning.fg),
                );
            }
            col()
                .w_full()
                .pb(16.0)
                .child(recent)
                .child(channels(&lists.nav, None, k, !device.phone))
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
        .child(header(home, None, k))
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
                )
                .child(system_panel::control(
                    device.system_panel,
                    system_panel::SIDE,
                    k,
                )),
        );
    col()
        .key("home")
        .h_full()
        .fill(k.c.bg_base)
        .scroll(ScrollSpec::default())
        .child(column)
}

#[cfg(test)]
mod tests;
