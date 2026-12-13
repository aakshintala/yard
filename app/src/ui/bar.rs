//! The bottom bar under 900 points (console-api.md, Screens, "The phone, under 900px", "The bar"):
//! Home, Inbox, Tickets and Search, each an icon over its label and at least 44 points tall, in a
//! panel with fully rounded ends set 12 points in from the sides, with a soft shadow. It is drawn
//! under every screen the stack shows but the address field. The current tab has a tinted pill
//! behind it, and Home carries the health dot while yard is paused or down. Settings is the gear
//! at the top right of home, New thread the round "+" on home, and System a row in home's "Yard"
//! list.

use rune::{El, col, el, row, text};
use rune_kit::Kit;

use super::{Screen, State, home};

/// A tab is at least this tall.
const TAB: f32 = 44.0;

/// The room the bar takes at the foot of the screen: a tab, the panel's padding and the gap
/// above and below it. The screen's content keeps this much clear.
pub const CLEAR: f32 = TAB + 8.0 + 4.0 + 10.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Home,
    Inbox,
    Tickets,
    Search,
}

/// The tab the screen drawn belongs to: Search, Inbox (Needs you, or its stub until Inbox is
/// built), the Tickets stub, else Home.
fn current(st: &State) -> Tab {
    match st.top() {
        Screen::Search(_) => Tab::Search,
        Screen::Needs(_) => Tab::Inbox,
        Screen::Stub(s) if s.name == "Inbox" => Tab::Inbox,
        Screen::Stub(s) if s.name == "Tickets" => Tab::Tickets,
        _ => Tab::Home,
    }
}

/// A tab: `icon` over `shown`, named `label` for a screen reader.
fn tab(
    key: &str,
    icon: El,
    shown: &str,
    label: String,
    now: bool,
    open: fn(&mut State),
    k: &Kit,
) -> El {
    let mut tab = col()
        .key(key.to_owned())
        .grow(1.0)
        .min_h(TAB)
        .items_center()
        .justify_center()
        .radius(TAB / 2.0)
        .role("button")
        .label(label)
        .on_press(open)
        .child(icon)
        .child(text(shown.to_owned()).font(k.ty.small).color(if now {
            k.c.text_base
        } else {
            k.c.text_muted
        }));
    if now {
        tab = tab.fill(k.c.bg_accent.alpha(0.18));
    }
    tab
}

fn glyph(icon: &str, k: &Kit) -> El {
    text(icon.to_owned())
        .font(k.ty.body_medium)
        .color(k.c.text_base)
        .a11y_hidden()
}

/// Home's icon, with the health dot at its top right while yard is paused or down.
fn home_icon(health: Option<home::Health>, k: &Kit) -> El {
    let icon = glyph("⌂", k);
    let Some(h) = health else {
        return icon;
    };
    let colour = h.colour(k);
    el().child(icon).child(
        el().key("bar-home-dot")
            .w(8.0)
            .h(8.0)
            .radius(4.0)
            .fill(colour)
            .a11y_hidden()
            .pin(None, Some(0.0), Some(-6.0), None),
    )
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

/// Inbox and Tickets open as stubs until their screens are built (app/README.md).
fn open_inbox(st: &mut State) {
    leave(st, |st| home::open_stub("Inbox".into())(st));
}

fn open_tickets(st: &mut State) {
    leave(st, |st| home::open_stub("Tickets".into())(st));
}

/// The bar for the screen drawn, `None` where it does not belong: the address field.
pub fn view(st: &State, k: &Kit) -> Option<El> {
    if matches!(st.top(), Screen::Field(_)) {
        return None;
    }
    let now = current(st);
    let health = home::health(st);
    let home_label = match health {
        Some(h) => format!("Home, {}", h.word()),
        None => "Home".to_owned(),
    };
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
                    .child(tab(
                        "bar-home",
                        home_icon(health, k),
                        "Home",
                        home_label,
                        now == Tab::Home,
                        go_home,
                        k,
                    ))
                    .child(tab(
                        "bar-inbox",
                        glyph("✉", k),
                        "Inbox",
                        "Inbox".into(),
                        now == Tab::Inbox,
                        open_inbox,
                        k,
                    ))
                    .child(tab(
                        "bar-tickets",
                        glyph("◇", k),
                        "Tickets",
                        "Tickets".into(),
                        now == Tab::Tickets,
                        open_tickets,
                        k,
                    ))
                    .child(tab(
                        "bar-search",
                        glyph("⌕", k),
                        "Search",
                        "Search".into(),
                        now == Tab::Search,
                        open_search,
                        k,
                    )),
            ),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::Runtime;

    use super::super::{Screen, State, home};
    use crate::fixtures::Fake;
    use crate::ui_tests::{KEPT, PHONE, has, kept, rect, runtime, texts, until};

    fn home(fake: &Arc<Fake>) -> Runtime<State> {
        let mut rt = runtime(fake, kept(KEPT), PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, crate::ui_tests::home_settled);
        rt
    }

    fn click(rt: &mut Runtime<State>, key: &str) {
        rt.click(key);
        rt.frame(1.0 / 60.0);
    }

    /// The buttons in the bar, left to right, by their names.
    fn tabs(rt: &Runtime<State>) -> Vec<(String, [f32; 4])> {
        let all = rt.elements();
        let bar = all
            .iter()
            .find(|e| e.key.as_deref() == Some("home-bar"))
            .expect("the bar")
            .path
            .clone();
        let mut tabs: Vec<_> = all
            .into_iter()
            .filter(|e| !e.exiting && e.role == "button" && e.path.starts_with(&bar))
            .map(|e| (e.label.unwrap_or_default(), e.rect))
            .collect();
        tabs.sort_by(|a, b| a.1[0].total_cmp(&b.1[0]));
        tabs
    }

    #[test]
    fn the_bar_holds_home_inbox_tickets_and_search_and_nothing_else() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake);
        let check = |rt: &Runtime<State>, screen: &str| {
            let tabs = tabs(rt);
            let names: Vec<&str> = tabs.iter().map(|(n, _)| n.as_str()).collect();
            assert_eq!(names, ["Home", "Inbox", "Tickets", "Search"], "{screen}");
            for (name, r) in &tabs {
                assert!(r[3] >= 44.0, "{screen}: {name} is {r:?}");
            }
        };
        check(&rt, "home");
        // Settings, System and New thread are home's own controls, not tabs.
        assert!(has(&rt, "home-settings") && has(&rt, "home-system") && has(&rt, "home-new"));
        for gone in ["bar-settings", "bar-system", "bar-new"] {
            assert!(!has(&rt, gone), "{gone}");
        }
        click(&mut rt, "channel-general");
        check(&rt, "a channel");
        assert!(!has(&rt, "home-new"), "the + is on home only");
        click(&mut rt, "bar-home");
        // System is in the "Yard" list at the foot of home's lists.
        let list = rect(&rt, "home-list");
        rt.wheel(list[0] + list[2] / 2.0, list[1] + list[3] / 2.0, -2000.0);
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
        click(&mut rt, "home-system");
        assert!(matches!(rt.state.top(), Screen::System(_)));
        check(&rt, "System");
        click(&mut rt, "bar-search");
        check(&rt, "search");
    }

    #[test]
    fn new_thread_is_a_round_52_point_plus_above_the_bar_at_the_right() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake);
        let plus = rect(&rt, "home-new");
        let bar = rect(&rt, "home-bar");
        assert_eq!((plus[2], plus[3]), (52.0, 52.0));
        assert!(
            plus[1] + plus[3] <= bar[1] + 0.5,
            "above the bar: {plus:?} {bar:?}"
        );
        assert!(plus[0] > PHONE.0 / 2.0, "at the right: {plus:?}");
        click(&mut rt, "home-new");
        assert!(matches!(rt.state.top(), Screen::Stub(s) if s.name == "New thread"));
    }

    #[test]
    fn home_carries_the_health_dot_while_yard_is_paused_or_down() {
        let fake = Arc::new(Fake::console());
        let rt = home(&fake);
        assert!(!has(&rt, "bar-home-dot"), "running: no dot");

        let paused =
            crate::fixtures::nav::NAV.replace(r#""state": "running""#, r#""state": "paused""#);
        fake.serve("/api/nav", paused);
        let rt = home(&fake);
        assert!(has(&rt, "bar-home-dot"));
        assert_eq!(tabs(&rt)[0].0, "Home, paused");
        assert!(
            texts(&rt).contains(&"paused".to_owned()),
            "the System row's word"
        );

        let rt = home(&Arc::new(Fake::silent()));
        assert!(has(&rt, "bar-home-dot"));
        assert_eq!(tabs(&rt)[0].0, "Home, down");
    }

    #[test]
    fn down_shows_while_the_first_read_fails_with_system_still_reachable() {
        let mut rt = home(&Arc::new(Fake::silent()));
        assert!(has(&rt, "home-error"), "the error view");
        assert!(has(&rt, "home-system"), "the System row");
        assert_eq!(tabs(&rt)[0].0, "Home, down");
        click(&mut rt, "home-system");
        assert!(matches!(rt.state.top(), Screen::System(_)));
    }

    #[test]
    fn down_shows_when_a_refresh_gets_no_answer_after_a_read_that_landed() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake);
        assert!(!has(&rt, "bar-home-dot"));
        fake.fall_silent();
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, |st| home::health(st).is_some());
        assert_eq!(tabs(&rt)[0].0, "Home, down");
        assert!(has(&rt, "bar-home-dot"));
        assert!(has(&rt, "home-system"));
        // The lists stay; the dot goes when a read lands again.
        fake.come_back();
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, |st| home::health(st).is_none());
        assert_eq!(tabs(&rt)[0].0, "Home");
    }

    #[test]
    fn a_retry_after_a_failed_first_read_keeps_down_until_it_lands() {
        let fake = Arc::new(Fake::silent());
        let mut rt = home(&fake);
        assert_eq!(tabs(&rt)[0].0, "Home, down");
        fake.hold_reads("/api/nav");
        click(&mut rt, "try-again");
        assert!(
            matches!(rt.state.top(), Screen::Home(h) if matches!(h.read, super::super::home::Read::Loading))
        );
        assert_eq!(tabs(&rt)[0].0, "Home, down", "while the retry is out");
        fake.release_reads();
    }
}
