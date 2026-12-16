//! Needs you (Amendment D-297-1, option A): every thread the owner owes, one row each as on
//! Home's card, with no limit of five. "<n> more" opens it on iPhone, and on the Mac it is the
//! main column until a place is picked. An inbox replaces it later.

use rune::{El, ScrollSpec, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::home::{self, Home, Read};
use super::owner_cards::{self, Dismissing};
use super::{Device, Screen, State};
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

fn list(owed: &[Owed], nav: &Nav, d: &Dismissing, k: &Kit) -> El {
    // A list is at most 1000 points wide, centred (console-api.md, "The Mac's shell, from 900px").
    let mut rows = col().w_full().max_w(1000.0).pb(16.0);
    if let Some(lines) = owner_cards::needs_lines(owed, d, k) {
        rows = rows.child(lines);
    }
    if let Some(line) = recorded(nav, k) {
        rows = rows.child(line);
    }
    if owed.is_empty() && nav.pending_answers == 0 {
        rows = rows.child(
            text("Nothing needs you")
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .px(16.0)
                .py(8.0),
        );
    }
    for t in owed {
        let entry = home::owed_row(t, nav, k).grow(1.0).min_w(0.0);
        rows = rows.child(match owner_cards::dismiss_row(t, d, k) {
            Some(dismiss) => row().w_full().center_y().child(entry).child(dismiss),
            None => entry,
        });
    }
    col()
        .key("needs-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .items_center()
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
    bar = bar.child(
        text("Needs you")
            .font(k.ty.body_medium)
            .color(k.c.text_base)
            .grow(1.0),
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
