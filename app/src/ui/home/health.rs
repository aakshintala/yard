//! Home health state and Yard rows.

use super::*;
use crate::ui;

/// Yard paused or not answering: what the health dot shows beside Home's tab and the System row
/// (console-api.md, "The health dot"). Nothing is shown while yard runs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Health {
    Paused,
    Stalled,
    Down,
}

impl Health {
    /// The colour of the dot and the word, wherever they are drawn.
    pub(crate) fn colour(self, k: &Kit) -> rune::Color {
        match self {
            Health::Paused => k.c.warning.fg,
            Health::Stalled | Health::Down => k.c.danger.fg,
        }
    }

    /// The status mark beside Yard and on the System row (console-api.md, "One set of status marks").
    pub(in crate::ui) fn mark(self) -> ui::system_page::Mark {
        match self {
            Health::Paused => ui::system_page::Mark::Paused,
            Health::Stalled | Health::Down => ui::system_page::Mark::Bad,
        }
    }

    pub(crate) fn word(self) -> &'static str {
        match self {
            Health::Paused => "paused",
            Health::Stalled => "stalled",
            Health::Down => "down",
        }
    }
}

/// Down while Home has no answer from `yardd`, paused or stalled while the nav says so, else
/// `None`, for
/// Home wherever it is in the stack.
pub(in crate::ui) fn health(st: &State) -> Option<Health> {
    st.screens.iter().find_map(|(_, s)| match s {
        Screen::Home(home) => health_of(home),
        _ => None,
    })
}

/// [`health`] for one Home.
pub(super) fn health_of(home: &Home) -> Option<Health> {
    match &home.read {
        _ if home.down => Some(Health::Down),
        Read::Ready(lists) => match lists.nav.system.state.as_str() {
            "paused" => Some(Health::Paused),
            "stalled" => Some(Health::Stalled),
            _ => None,
        },
        _ => None,
    }
}

/// "Yard" and yard's own places (console-api.md, "The left column" and Home): Tickets with the
/// open count in plain quiet figures, System with the health dot and its word while yard is
/// paused, stalled or down. Pages is there while `yardd` says pages are on, and never on iPhone,
/// where pages are not measured yet (pages.md, "Apple runtime figures").
pub(super) fn yard(lists: Option<&Lists>, health: Option<Health>, phone: bool, k: &Kit) -> El {
    let mut tickets = press_row("home-tickets".into(), "Tickets".into(), ui::tickets::open)
        .child(text("Tickets").font(k.ty.ui).color(k.c.text_base).grow(1.0));
    if let Some(n) = lists.and_then(|l| l.tickets) {
        tickets = tickets.child(text(n.to_string()).font(k.ty.small).color(k.c.text_muted));
    }
    let pages = (!phone && lists.is_some_and(|l| l.nav.pages)).then(|| {
        press_row("home-pages".into(), "Pages".into(), ui::pages::open)
            .child(text("Pages").font(k.ty.ui).color(k.c.text_base).grow(1.0))
    });
    let label = match health {
        Some(h) => format!("System, {}", h.word()),
        None => "System".to_owned(),
    };
    let mut system = press_row("home-system".into(), label, ui::system::open)
        .child(text("System").font(k.ty.ui).color(k.c.text_base).grow(1.0));
    if let Some(h) = health {
        let colour = h.colour(k);
        system = system
            .child(ui::system_page::mark(h.mark(), k).a11y_hidden())
            .child(text(h.word()).font(k.ty.small).color(colour).a11y_hidden());
    }
    col()
        .w_full()
        .child(heading("Yard", k))
        .child(tickets)
        .children(pages)
        .child(system)
}
