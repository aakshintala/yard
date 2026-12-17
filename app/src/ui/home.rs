//! Home (console-api.md Amendment (5), with Amendment 2026-12-06 (10)): the header, the Needs you
//! card, Roles and Channels. Under 900 points it is a screen with the bottom bar, the Settings
//! gear at its top right, a "Yard" list holding System, and the floating "+" for a new thread
//! (console-api.md, "The phone, under 900px"); from 900 the same parts are the left column.
//! Search opens from the bar's tab and the column's foot. A new thread opens as a stub until its
//! ticket merges; System, a channel and a thread open as themselves.

use crate::ui::Fit as _;
use std::cell::Cell;
use std::rc::Rc;

use rune::{El, ScrollPos, ScrollSpec, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit, Spinner};

use super::channel::{self, Place};
use super::stub::Stub;
use super::{Device, Screen, State, field, mark, needs, open_about};
use crate::client::needs_you::{self, NeedsYou, Owed};
use crate::client::nav::{self, Nav};
use crate::client::system::{self, System, Trouble};
use crate::client::topics::Channel;
use crate::profile;

/// The page's schedule: the lists are read again every 10 seconds.
pub const EVERY: f64 = 10.0;
/// How far past the top a pull goes before it reads again, in points.
const PULL: f32 = 64.0;
/// How soon the timed read looks again when the last one has not landed.
const RECHECK: f64 = 1.0;
/// The card's rows before "<n> more".
const CARD: usize = 5;

pub struct Home {
    pub origin: String,
    pub read: Read,
    /// The attempt of the read started last, until its answer lands.
    reading: Option<u64>,
    /// The list's scroll offset, set as it scrolls: below zero is a pull past the top.
    pull: Rc<Cell<f32>>,
    /// A pull reads once, and again only after the list is back at the top.
    armed: bool,
    /// The list's height, as last laid out.
    height: f32,
    /// The last read got no answer from `yardd`: set by a failed read, cleared by one that lands.
    /// It outlives a read that kept the last lists, and the Loading of a retry.
    down: bool,
    /// Needs you's Dismiss, while the Mac's main column draws it from this read.
    pub(super) dismiss: needs::Dismissing,
}

// Home holds one; its size does not matter.
#[allow(clippy::large_enum_variant)]
pub enum Read {
    Loading,
    Ready(Lists),
    Failed,
}

/// What Home draws. A Needs you or System read that fails keeps the last one that landed; with
/// none yet, each is drawn as unread, with its error.
pub struct Lists {
    pub nav: Nav,
    pub needs: Option<NeedsYou>,
    pub system: Option<System>,
}

impl Home {
    fn new(origin: String, read: Read) -> Home {
        Home {
            origin,
            read,
            reading: None,
            pull: Rc::default(),
            armed: true,
            height: 0.0,
            down: false,
            dismiss: Default::default(),
        }
    }

    pub fn loading(origin: String) -> Home {
        Home::new(origin, Read::Loading)
    }

    /// Home with the nav the field read, before the other lists are read.
    pub fn ready(origin: String, nav: Nav) -> Home {
        let lists = Lists {
            nav,
            needs: None,
            system: None,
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

/// The nav Home last read, when it has one.
pub(super) fn nav(st: &mut State) -> Option<&Nav> {
    match &find(st)?.read {
        Read::Ready(lists) => Some(&lists.nav),
        _ => None,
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
    let more: Vec<String> = nav.roles.keys().filter(|r| !roles.contains(r)).cloned().collect();
    roles.extend(more);
    roles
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

/// The read on the page's schedule. It waits while the last read has not landed: three reads in
/// a row can take longer than [`EVERY`], and an answer superseded before it lands is never
/// drawn. Returns whether a read started.
pub(super) fn tick(st: &mut State) -> bool {
    let attempt = st.attempt;
    let Some(home) = find(st) else {
        return false;
    };
    if home.reading == Some(attempt) {
        st.due = Some(st.clock + RECHECK);
        return false;
    }
    refresh(st);
    true
}

/// The read while the window is closed (D-307-1, point 6): the nav alone, for the Dock count.
/// Needs you and System are not asked. Like [`tick`], it waits while a read has not landed.
/// Returns whether a read started.
pub(super) fn tick_nav(st: &mut State) -> bool {
    let attempt = st.attempt;
    let Some(home) = find(st) else {
        return false;
    };
    if home.reading == Some(attempt) {
        return false;
    }
    let origin = home.origin.clone();
    home.reading = Some(attempt + 1);
    super::read(st, origin, nav::get, |st, _, answer| {
        let Some(home) = find(st) else {
            return;
        };
        home.reading = None;
        if let Ok(nav) = answer {
            let count = super::mac::count(&nav);
            if let Read::Ready(lists) = &mut home.read {
                lists.nav = nav;
            }
            super::mac::badge(st, count);
        }
    });
    true
}

/// Reads the lists again and changes nothing drawn until the answer lands. The nav is the read
/// that must answer; Needs you and System keep what they showed when theirs fails.
fn reread(st: &mut State) {
    let next = st.attempt + 1;
    let Some(home) = find(st) else {
        return;
    };
    home.reading = Some(next);
    let origin = home.origin.clone();
    st.due = Some(st.clock + EVERY);
    let get = |fetch: &dyn crate::client::Fetch, origin: &str| {
        let nav = nav::get(fetch, origin)?;
        Ok(Lists {
            nav,
            needs: needs_you::get(fetch, origin).ok(),
            system: system::get(fetch, origin).ok(),
        })
    };
    super::read(st, origin, get, |st, _, answer| {
        let Some(home) = find(st) else {
            return;
        };
        home.reading = None;
        home.down = answer.is_err();
        match answer {
            Ok(mut lists) => {
                let origin = home.origin.clone();
                mark::want(st, &origin, &lists.nav);
                let Some(home) = find(st) else {
                    return;
                };
                if let Read::Ready(last) = &home.read {
                    lists.needs = lists.needs.or_else(|| last.needs.clone());
                    lists.system = lists.system.or_else(|| last.system.clone());
                }
                let count = super::mac::count(&lists.nav);
                if let Some(n) = &lists.needs {
                    let (owed, nav) = (n.topics.clone(), lists.nav.clone());
                    home.read = Read::Ready(lists);
                    needs::land(st, &owed, &nav);
                } else {
                    home.read = Read::Ready(lists);
                }
                super::mac::badge(st, count);
            }
            // A read that fails after one that landed keeps what is drawn.
            Err(_) if matches!(home.read, Read::Ready(_)) => {}
            Err(_) => home.read = Read::Failed,
        }
    });
}

/// Whether the list was pulled past the top since the last frame: reads once per pull.
pub(super) fn pulled(st: &mut State) -> bool {
    let Some(home) = find(st) else {
        return false;
    };
    let offset = home.pull.get();
    if offset >= 0.0 {
        home.armed = true;
    } else if home.armed && offset <= -PULL && matches!(home.read, Read::Ready(_)) {
        home.armed = false;
        return true;
    }
    false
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
fn hm(at: i64) -> String {
    super::when(at)
        .rsplit(' ')
        .next()
        .unwrap_or_default()
        .to_owned()
}

fn trouble(t: &Trouble) -> String {
    let who = name(t.role.as_deref().unwrap_or_default());
    if t.kind == "backup_push" {
        let n = t.count;
        let places = if n == 1 { "destination" } else { "destinations" };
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
pub fn status(s: &System) -> String {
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

/// The header: "Yard", the status line under it and, under 900 points, the Settings gear at the
/// top right (console-api.md Amendment 2026-12-09 (23)); from 900 the left column's foot has it.
fn header(home: &Home, settings: bool, k: &Kit) -> El {
    let title = text("Yard")
        .font(k.ty.body_medium)
        .color(k.c.text_base)
        .key("home-title");
    let top = match settings {
        true => row().w_full().center_y().child(title.grow(1.0)).child(
            super::icons::glyph_sized(&super::icons::GEAR, "Settings", super::icons::GEAR_SIZE)
                .on_press(super::settings::open)
                .build(k)
                .key("home-settings"),
        ),
        false => title,
    };
    // The gear's 44 point target is taller than the title's line: its padding comes off the top,
    // so the title stays where it was.
    let pt = if settings { 2.0 } else { 12.0 };
    let mut out = col().w_full().px(16.0).pt(pt).pb(8.0).gap(2.0).child(top);
    if let Read::Ready(Lists { system, .. }) = &home.read {
        out = out.child(match system {
            Some(s) => text(status(s))
                .font(k.ty.small)
                .color(if s.trouble.is_empty() { k.c.text_muted } else { k.c.warning.fg })
                .wrap()
                .key("home-status"),
            None => text("Could not read the system status")
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap()
                .key("home-status-error"),
        });
    }
    out
}

/// A row that opens what it names.
pub(super) fn press_row(key: String, label: String, open: impl Fn(&mut State) + 'static) -> El {
    row()
        .key(key)
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(10.0)
        .center_y()
        .role("button")
        .label(label)
        .on_press(open)
}

fn count(n: u32, k: &Kit) -> El {
    text(n.to_string()).font(k.ty.small_medium).color(k.c.text_base)
}

fn heading(words: &str, k: &Kit) -> El {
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
    if t.park() {
        return park_row(t, k);
    }
    owed_row_with(t, nav, None, k)
}

/// An owed row with `line` under its title.
pub(super) fn owed_row_with(t: &Owed, nav: &Nav, line: Option<El>, k: &Kit) -> El {
    let id = t.id;
    let title = t.title.clone();
    let open = move |st: &mut State| {
        let Some(origin) = find(st).map(|h| h.origin.clone()) else {
            return;
        };
        super::thread::open(st, origin, id, title.clone())
    };
    press_row(format!("owed-{id}"), t.title.clone(), open)
        .center_y()
        .children(owed_parts(t, nav, false, line, k))
}

/// An owed row's parts: the mark, the title over "<Role> in <channel>" and `line` under them,
/// and the time. A `dim` row draws its title in the secondary colour.
pub(super) fn owed_parts(t: &Owed, nav: &Nav, dim: bool, line: Option<El>, k: &Kit) -> [El; 3] {
    let title = if dim { k.c.text_muted } else { k.c.text_base };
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
            .child(text(t.title.clone()).font(k.ty.ui).color(title).fit(k))
            .child(
                text(format!(
                    "{} in {}",
                    name(&t.asked_by),
                    channel(nav, t.work.as_deref())
                ))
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

pub(super) fn open_needs(st: &mut State) {
    let Some(Home {
        read: Read::Ready(lists),
        ..
    }) = find(st)
    else {
        return;
    };
    // With no read of it, there is no list to open: read it again.
    let Some(n) = &lists.needs else {
        return refresh(st);
    };
    let (owed, nav) = (n.topics.clone(), lists.nav.clone());
    super::open_place(st, Screen::Needs(needs::Needs::new(owed, nav)));
}

/// The card: up to five owed threads and "<n> more", in yellow, the colour of what is owed.
fn card(lists: &Lists, k: &Kit) -> El {
    let Some(needs) = &lists.needs else {
        return col()
            .key("needs-you")
            .w_full()
            .radius(10.0)
            .fill(k.c.bg_deep)
            .child(needs_failed(k));
    };
    let owed = &needs.topics[..];
    let recorded = needs::recorded(&lists.nav, k);
    let mut card = col()
        .key("needs-you")
        .w_full()
        .py(4.0)
        .radius(10.0)
        .fill(if owed.is_empty() && recorded.is_none() {
            k.c.bg_deep
        } else {
            k.c.warning.bg
        });
    if let Some(line) = recorded {
        card = card.child(line);
    } else if owed.is_empty() {
        return card.child(
            text("Nothing needs you")
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .px(16.0)
                .py(8.0),
        );
    }
    for t in owed.iter().take(CARD) {
        card = card.child(owed_row(t, &lists.nav, k));
    }
    if owed.len() > CARD {
        let more = format!("{} more", owed.len() - CARD);
        card = card.child(
            press_row("needs-more".into(), more.clone(), open_needs).child(
                text(more)
                    .font(k.ty.ui_medium)
                    .color(k.c.warning.fg),
            ),
        );
    }
    card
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

/// One role: its mark with the dot of a session running, its name, bold when a direct thread
/// with it is unread, the indicator of its activity, and the count of those threads. Roles with
/// a direct thread come first, in the nav's order; those with none come last.
fn roles(nav: &Nav, k: &Kit) -> El {
    let mut out = col().w_full().child(heading("Roles", k));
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
                    .font(if d.unread > 0 { k.ty.ui_medium } else { k.ty.ui })
                    .color(k.c.text_base)
                    .grow(1.0)
                    .fit(k),
            );
        if let Some(a) = activity(&d.role, state, k) {
            line = line.child(a);
        }
        if d.unread > 0 {
            line = line.child(count(d.unread, k));
        }
        out = out.child(line);
    }
    out
}

/// General, then pieces of work, then streams, each by latest post; hidden ones are left out.
fn channels(nav: &Nav, k: &Kit) -> El {
    let mut rows: Vec<(&str, Channel, String, String, u32)> = vec![(
        "general",
        Channel::General,
        "#".into(),
        "General".into(),
        nav.general.unread,
    )];
    for kind in ["work", "stream"] {
        let mut works: Vec<_> = nav
            .works
            .iter()
            .filter(|w| w.kind == kind && !w.hidden)
            .collect();
        works.sort_by_key(|w| std::cmp::Reverse(w.last_at));
        let sign = if kind == "work" { "◇" } else { "≈" };
        rows.extend(
            works
                .into_iter()
                .map(|w| {
                    let channel = Channel::Work(w.slug.clone());
                    (w.slug.as_str(), channel, sign.into(), w.name.clone(), w.unread)
                }),
        );
    }
    let mut out = col().w_full().child(heading("Channels", k));
    for (slug, channel, sign, shown, unread) in rows {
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
    if nav.works.iter().any(|w| w.hidden) {
        out = out.child(
            press_row("channels-hidden".into(), "Hidden channels".into(), super::hidden::open)
                .child(text("Hidden channels").font(k.ty.ui).color(k.c.text_muted).grow(1.0).truncate()),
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
fn list(home: &Home, body: El, least: f32) -> El {
    let pull = Rc::clone(&home.pull);
    col()
        .key("home-list")
        .w_full()
        .grow(1.0)
        .min_h(least)
        .scroll(ScrollSpec::default())
        .on_scroll_offset(move |at: ScrollPos| pull.set(at.offset[1]))
        .on_layout(|st: &mut State, r: [f32; 4]| {
            if let Some(home) = find(st) {
                home.height = r[3];
            }
        })
        // Rune pans no list whose rows fit; one point more lets a short list be pulled.
        .child(body.min_h(home.height + 1.0))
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

/// Home's "Yard" list under 900 points: System, with the dot and its word while yard is paused
/// or down.
fn yard(health: Option<Health>, k: &Kit) -> El {
    let label = match health {
        Some(h) => format!("System, {}", h.word()),
        None => "System".to_owned(),
    };
    let mut line = press_row("home-system".into(), label, super::system::open).child(
        text("System")
            .font(k.ty.ui)
            .color(k.c.text_base)
            .grow(1.0),
    );
    if let Some(h) = health {
        let colour = h.colour(k);
        line = line
            .child(el().w(8.0).h(8.0).radius(4.0).fill(colour).a11y_hidden())
            .child(text(h.word()).font(k.ty.small).color(colour).a11y_hidden());
    }
    col().w_full().child(heading("Yard", k)).child(line)
}

/// The side of the "+": 52 points, or its line when the text is larger than that.
fn new_thread_side(k: &Kit) -> f32 {
    52.0_f32.max(k.ty.body_medium.line_height.ceil())
}

/// New thread under 900 points: a round 52 point "+" floating above the bar at the right, on
/// home only (console-api.md, "A new thread"). It opens a stub until its screen is built.
fn new_thread(k: &Kit) -> El {
    let side = new_thread_side(k);
    col()
        .key("home-new")
        .w(side)
        .h(side)
        .radius(side / 2.0)
        .items_center()
        .justify_center()
        .fill(k.c.bg_base)
        .border(1.0, k.c.border_muted)
        .shadow(4.0, 16.0, k.c.text_base.alpha(0.15))
        .role("button")
        .label("New thread")
        .on_press(open_stub("New thread".into()))
        .child(
            text("+")
                .font(k.ty.body_medium)
                .color(k.c.text_base)
                .a11y_hidden(),
        )
        .pin(None, None, Some(16.0), Some(8.0))
}

pub(super) fn go_home(st: &mut State) {
    drop(st.nav.pop_to_root_at(st.clock));
}

/// One fixed line above the rest, which cannot be dismissed: an ended profile is an app that no
/// longer launches. A press opens About.
fn warning(device: &Device, k: &Kit) -> Option<El> {
    let line = profile::warning(device.profile, (device.now)(), device.zone)?;
    Some(
        row().w_full().px(16.0).pt(8.0).child(
            super::wrapping(line, k, |b| b.variant(ButtonVariant::Warning).on_press(open_about))
                .key("profile-warning"),
        ),
    )
}

/// Home under 900 points: the header with the Settings gear, the list of the card, Roles,
/// Channels and "Yard", and the floating "+". The bar under it is [`super::bar`]'s.
pub fn view(home: &Home, k: &Kit, _back: bool, device: &Device) -> El {
    let health = health_of(home);
    // The foot keeps the last row clear of the "+" floating over it.
    let foot = 16.0 + new_thread_side(k) + 8.0;
    let body = match (not_ready(home, k), &home.read) {
        (None, Read::Ready(lists)) => col()
            .w_full()
            .pb(foot)
            .child(col().w_full().px(12.0).pt(4.0).child(card(lists, k)))
            .child(roles(&lists.nav, k))
            .child(channels(&lists.nav, k))
            .child(yard(health, k)),
        // Down, with no lists to draw: the System row stays the way to System.
        (Some(note), _) if health.is_some() => {
            col().w_full().pb(foot).child(note).child(yard(health, k))
        }
        (Some(note), _) => note,
        _ => unreachable!("not_ready covers the other reads"),
    };
    col()
        .key("home")
        .w_full()
        .h_full()
        .child(header(home, true, k))
        .children(warning(device, k))
        .child(list(home, body, 0.0))
        .child(new_thread(k))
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
            .child(
                text("Search")
                    .font(k.ty.ui)
                    .color(k.c.text_muted)
                    .grow(1.0),
            )
            .child(
                text("⌘K")
                    .font(k.ty.small)
                    .color(k.c.text_faint)
                    .a11y_hidden(),
            ),
    )
}

/// Home from 900 points: the left column, with a Needs you row and its count in place of the
/// card, and Tickets, System and Settings at its foot.
pub fn column(home: &Home, k: &Kit, device: &Device) -> El {
    let body = not_ready(home, k).unwrap_or_else(|| match &home.read {
        Read::Ready(lists) => {
            let owed = lists.needs.as_ref().map_or(lists.nav.needs_you as usize, |n| n.topics.len());
            let mut needs = press_row("needs-you".into(), "Needs you".into(), open_needs)
                .child(
                    text("Needs you")
                        .font(k.ty.ui_medium)
                        .color(if owed > 0 { k.c.warning.fg } else { k.c.text_base })
                        .grow(1.0),
                );
            if owed > 0 {
                needs = needs.child(
                    text(owed.to_string())
                        .font(k.ty.small_medium)
                        .color(k.c.warning.fg),
                );
            }
            col()
                .w_full()
                .pb(16.0)
                .child(needs)
                .child(roles(&lists.nav, k))
                .child(channels(&lists.nav, k))
        }
        _ => unreachable!("not_ready covers the other reads"),
    });
    // The column is as tall as the window, and taller when the larger text gives the header, the
    // warning, a few rows and the foot more than that: it then scrolls as a whole.
    let column = col()
        .w_full()
        .min_h_frac(1.0)
        .child(header(home, false, k))
        .child(search_capsule(k))
        .children(warning(device, k))
        .child(list(home, body, 3.0 * (k.ty.ui.line_height + 16.0)))
        .child(
            col()
                .w_full()
                .child(el().w_full().h(1.0).fill(k.c.border_muted).a11y_hidden())
                .child(
                    press_row("side-tickets".into(), "Tickets".into(), super::tickets::open)
                        .child(text("Tickets").font(k.ty.ui).color(k.c.text_base)),
                )
                .child(
                    press_row("side-system".into(), "System".into(), super::system::open)
                        .child(text("System").font(k.ty.ui).color(k.c.text_base)),
                )
                .child(
                    press_row(
                        "side-settings".into(),
                        "Settings".into(),
                        super::settings::open,
                    )
                    .child(text("Settings").font(k.ty.ui).color(k.c.text_base)),
                ),
        );
    col()
        .key("home")
        .h_full()
        .fill(k.c.bg_base)
        .scroll(ScrollSpec::default())
        .child(column)
}
