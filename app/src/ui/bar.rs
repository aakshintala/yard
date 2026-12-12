//! The bottom bar under 900 points (console-api.md Amendment 2026-12-08 (21)): Home, Search, System, New
//! thread and Settings, each an icon over its label and at least 44 points tall, in a panel with
//! fully rounded ends set 12 points in from the sides, with a soft shadow. It is drawn under
//! every screen the stack shows but the address field, so Settings is one press away from a
//! channel, a thread or Settings itself. The current tab has a tinted pill behind it.

use rune::{El, col, row, text};
use rune_kit::Kit;

use super::{Screen, State, home, settings};

/// A tab is at least this tall.
const TAB: f32 = 44.0;

/// The room the bar takes at the foot of the screen: a tab, the panel's padding and the gap
/// above and below it. The screen's content keeps this much clear.
pub const CLEAR: f32 = TAB + 8.0 + 4.0 + 10.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Home,
    Search,
    System,
    New,
    Settings,
}

/// The tab the screen drawn belongs to: Settings and every screen opened from it, System, a stub
/// that stands for the new-thread box, else Home.
fn current(st: &State) -> Tab {
    match st.top() {
        Screen::Settings(_)
        | Screen::Section(_)
        | Screen::Setting(_)
        | Screen::Passkey(_)
        | Screen::Act(_) => Tab::Settings,
        Screen::Search(_) => Tab::Search,
        Screen::System(_) => Tab::System,
        Screen::Stub(s) if s.name == "New thread" => Tab::New,
        _ => Tab::Home,
    }
}

fn tab(key: &str, icon: &str, label: &str, now: bool, open: fn(&mut State), k: &Kit) -> El {
    let mut tab = col()
        .key(key.to_owned())
        .grow(1.0)
        .min_h(TAB)
        .items_center()
        .justify_center()
        .radius(TAB / 2.0)
        .role("button")
        .label(label.to_owned())
        .on_press(open)
        .child(
            text(icon.to_owned())
                .font(k.ty.body_medium)
                .color(k.c.text_base)
                .a11y_hidden(),
        )
        .child(text(label.to_owned()).font(k.ty.small).color(if now {
            k.c.text_base
        } else {
            k.c.text_muted
        }));
    if now {
        tab = tab.fill(k.c.bg_accent.alpha(0.18));
    }
    tab
}

fn go_home(st: &mut State) {
    home::go_home(st);
}

/// Leaves what is open for the place a tab names. `open_place` keeps an open thread in the rail
/// of a wide window; here there is no rail, and the thread would stay on top of the place.
pub(super) fn leave(st: &mut State, open: fn(&mut State)) {
    drop(st.nav.pop_to_root());
    st.prune();
    open(st);
}

/// Search keeps the place it is opened from (its In chip), so it does not leave the stack first.
fn open_search(st: &mut State) {
    super::search::open(st);
}

fn open_system(st: &mut State) {
    leave(st, super::system::open);
}

fn open_new(st: &mut State) {
    leave(st, |st| home::open_stub("New thread".into())(st));
}

fn open_settings(st: &mut State) {
    leave(st, settings::open);
}

/// The bar for the screen drawn, `None` where it does not belong: the address field.
pub fn view(st: &State, k: &Kit) -> Option<El> {
    if matches!(st.top(), Screen::Field(_)) {
        return None;
    }
    let now = current(st);
    Some(
        col()
            .key("home-bar")
            .w_full()
            .px(12.0)
            .pt(4.0)
            .pb(10.0)
            .child(
                row()
                    .w_full()
                    .px(4.0)
                    .py(4.0)
                    .radius((TAB + 8.0) / 2.0)
                    .fill(k.c.bg_base.alpha(0.8))
                    .border(1.0, k.c.border_muted)
                    .shadow(4.0, 16.0, k.c.text_base.alpha(0.15))
                    .child(tab("bar-home", "⌂", "Home", now == Tab::Home, go_home, k))
                    .child(tab(
                        "bar-search",
                        "⌕",
                        "Search",
                        now == Tab::Search,
                        open_search,
                        k,
                    ))
                    .child(tab(
                        "bar-system",
                        "∿",
                        "System",
                        now == Tab::System,
                        open_system,
                        k,
                    ))
                    .child(tab(
                        "bar-new",
                        "+",
                        "New thread",
                        now == Tab::New,
                        open_new,
                        k,
                    ))
                    .child(tab(
                        "bar-settings",
                        "⚙",
                        "Settings",
                        now == Tab::Settings,
                        open_settings,
                        k,
                    )),
            ),
    )
}
