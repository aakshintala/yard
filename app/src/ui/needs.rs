//! Inbox (console-api.md, Screens, Inbox): its head "Inbox" over "<n> need you, <m> unread",
//! then Needs you, every thread the owner owes drawn in full with its place, and Unread. The
//! Inbox tab and Home's "<n> more" open it on iPhone; on the Mac it is the main column until a
//! place is picked. Until `GET /api/inbox` is built (t-485) Unread lists the places that hold an
//! unread thread, from the nav, each opening its place.

use rune::{El, ScrollSpec, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::channel::{self, Place};
use super::home::{self, Home, Read};
use super::owner_cards::{self, Dismissing};
use super::{Device, Fit, Screen, State};
use crate::client::topics::Channel;
use crate::client::nav::Nav;
use crate::client::needs_you::Owed;

pub struct Needs {
    pub owed: Vec<Owed>,
    /// The nav read with them: the marks and the channels' names.
    nav: Nav,
    /// Its Dismiss and Dismiss alerts.
    pub(super) dismiss: Dismissing,
}

impl Needs {
    pub fn new(owed: Vec<Owed>, nav: Nav) -> Needs {
        let dismiss = Dismissing::default();
        Needs { owed, nav, dismiss }
    }
}

/// Home's read has landed: an open Needs you list shows it.
pub(super) fn land(st: &mut State, owed: &[Owed], nav: &Nav) {
    for (_, s) in &mut st.screens {
        if let Screen::Needs(n) = s {
            n.owed = owed.to_vec();
            n.nav = nav.clone();
        }
    }
}

/// Answers a role recorded in the owner's name wait in Settings > Answers, where the confirm card is
/// (D-300-1 (3)): the page's line, which opens it. None while none waits.
pub(super) fn recorded(nav: &Nav, k: &Kit) -> Option<El> {
    let line = match nav.pending_answers {
        0 => return None,
        1 => "An answer a role recorded in your name waits for you to confirm.".to_owned(),
        n => format!("{n} answers roles recorded in your name wait for you to confirm."),
    };
    Some(
        home::press_row("needs-recorded".into(), line.clone(), super::answers::open).child(
            text(line)
                .font(k.ty.ui)
                .color(k.c.text_base)
                .wrap()
                .grow(1.0)
                .min_w(0.0),
        ),
    )
}

/// The threads the owner is subscribed to that hold an unread post: every place's count.
pub(super) fn unread(nav: &Nav) -> u32 {
    nav.general.unread
        + nav.works.iter().map(|w| w.unread).sum::<u32>()
        + nav.direct.iter().map(|d| d.unread).sum::<u32>()
}

/// The places holding an unread thread, General first, then pieces of work and Direct: the key,
/// the name shown, the count and the place each opens.
fn unread_places(nav: &Nav) -> Vec<(String, String, u32, Place)> {
    let mut out = Vec::new();
    if nav.general.unread > 0 {
        let place = Place::Channel(Channel::General, "General".into());
        out.push(("general".into(), "#General".into(), nav.general.unread, place));
    }
    for w in nav.works.iter().filter(|w| w.unread > 0) {
        let place = Place::Channel(Channel::Work(w.slug.clone()), w.name.clone());
        out.push((w.slug.clone(), format!("#{}", w.slug), w.unread, place));
    }
    for d in nav.direct.iter().filter(|d| d.unread > 0) {
        let place = Place::Role(d.role.clone());
        out.push((d.role.clone(), home::name(&d.role), d.unread, place));
    }
    out
}

fn heading(words: &str, k: &Kit) -> El {
    text(words.to_owned())
        .font(k.ty.small_medium)
        .color(k.c.text_muted)
        .px(16.0)
        .pt(16.0)
        .pb(4.0)
}

fn quiet(words: &str, k: &Kit) -> El {
    text(words.to_owned())
        .font(k.ty.ui)
        .color(k.c.text_muted)
        .px(16.0)
        .py(8.0)
}

fn list(owed: &[Owed], nav: &Nav, d: &Dismissing, k: &Kit) -> El {
    let mut rows = col().w_full().pb(16.0);
    if let Some(lines) = owner_cards::needs_lines(owed, d, k) {
        rows = rows.child(lines);
    }
    rows = rows.child(heading("Needs you", k));
    if let Some(line) = recorded(nav, k) {
        rows = rows.child(line);
    }
    if owed.is_empty() && nav.pending_answers == 0 {
        rows = rows.child(quiet("Nothing waits on you.", k));
    }
    for t in owed {
        let entry = home::owed_entry(t, nav, k).grow(1.0).min_w(0.0);
        rows = rows.child(match owner_cards::dismiss_row(t, d, k) {
            Some(dismiss) => row().w_full().center_y().child(entry).child(dismiss),
            None => entry,
        });
    }
    rows = rows.child(heading("Unread", k));
    let places = unread_places(nav);
    if places.is_empty() {
        rows = rows.child(quiet("All read.", k));
    }
    for (key, shown, n, place) in places {
        let label = format!("{shown}, {n} unread");
        let open = move |st: &mut State| channel::open(st, place.clone());
        rows = rows.child(
            home::press_row(format!("unread-{key}"), label, open)
                .center_y()
                .child(
                    text(shown)
                        .font(k.ty.ui_medium)
                        .color(k.c.text_base)
                        .grow(1.0)
                        .min_w(0.0)
                        .fit(k),
                )
                .child(text(n.to_string()).font(k.ty.small).color(k.c.text_muted)),
        );
    }
    col()
        .key("needs-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(rows)
}

fn screen(owed: &[Owed], nav: &Nav, d: &Dismissing, k: &Kit, back: bool) -> El {
    let mut bar = row().w_full().min_h(48.0).px(16.0).gap(8.0).center_y();
    if back {
        bar = bar.child(
            Button::new("Back")
                .variant(ButtonVariant::Ghost)
                .on_press(super::back)
                .build(k)
                .key("back"),
        );
    }
    // The same count as the tab's: the nav's, which also counts what the list's read omits.
    let n = nav.needs_you;
    let need = if n == 1 { "needs" } else { "need" };
    bar = bar.child(
        col()
            .grow(1.0)
            .min_w(0.0)
            .child(
                text("Inbox")
                    .font(k.ty.body_medium)
                    .color(k.c.text_base)
                    .key("inbox-title"),
            )
            .child(
                text(format!("{n} {need} you, {} unread", unread(nav)))
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .key("inbox-counts")
                    .fit(k),
            ),
    );
    if let Some(dismiss) = owner_cards::dismiss_alerts(owed, d, k) {
        bar = bar.child(dismiss);
    }
    col()
        .key("needs")
        .w_full()
        .h_full()
        .child(bar)
        .child(list(owed, nav, d, k))
}

pub fn view(n: &Needs, k: &Kit, back: bool, _device: &Device) -> El {
    screen(&n.owed, &n.nav, &n.dismiss, k, back)
}

/// The main column on the Mac before a place is picked: Needs you, from Home's read.
pub fn view_home(home: &Home, k: &Kit) -> El {
    match &home.read {
        Read::Ready(lists) => match &lists.needs {
            Some(n) => screen(&n.topics, &lists.nav, &home.dismiss, k, false),
            None => col()
                .key("needs")
                .w_full()
                .h_full()
                .child(home::needs_failed(k)),
        },
        _ => col().key("needs").w_full().h_full(),
    }
}
