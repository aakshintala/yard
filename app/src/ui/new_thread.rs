//! Home's New thread under 900 points (console-api.md, "A new thread"; D-1097-1): the round "+"
//! floating above the bar, and the menu of places it opens. Picking one opens that channel with
//! its box focused, reading "New thread in #<slug>" or "New thread in General" (app.md, The
//! box). The menu lists the channels the box's `#` panel lists before letters are typed, in
//! the same order: current pieces of work, then streams, then General. Hidden ones are left
//! out.

use rune::{El, Tx, col, text};
use rune_kit::{Kit, Menu, MenuItem, Placement};

use super::channel::{self, Place};
use super::compose::Names;
use super::{State, home};
use crate::client::topics::Channel;

const MENU: &str = "home-new-menu";

/// The round "+", `side` points across, that opens the menu of places.
pub(super) fn plus(side: f32, open: bool, k: &Kit) -> El {
    let button = col()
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
        .on_press(|st: &mut State| st.new_thread = !st.new_thread)
        .child(
            text("+")
                .font(k.ty.body_medium)
                .color(k.c.text_base)
                .a11y_hidden(),
        );
    Menu::new(MENU).trigger(button).open(open).build_trigger(k)
}

/// The places the menu lists, as the places they open.
fn places(st: &State) -> Vec<Place> {
    // General needs no nav read, so it is listed while the nav loads or has failed.
    let mut out: Vec<Place> = home::nav_now(st)
        .map(|nav| {
            Names::of(nav)
                .channels
                .into_iter()
                .map(|(slug, name)| Place::Channel(Channel::Work(slug), name))
                .collect()
        })
        .unwrap_or_default();
    out.push(Place::Channel(Channel::General, "General".into()));
    out
}

/// The key of `place`'s row in the menu.
fn row_key(place: &Place) -> String {
    match place {
        Place::Channel(Channel::Work(slug), _) => format!("home-new-{slug}"),
        _ => "home-new-general".into(),
    }
}

/// Opens `place` with its box focused.
fn pick(st: &mut State, place: Place, tx: &mut Tx) {
    st.new_thread = false;
    channel::open(st, place);
    // A bare focus_when_shown is dropped when a phone-width stack moves focus onto the page it
    // opens; focus_opened records the box as this opening's first focus (t-1112).
    super::focus_opened(st, tx, "compose-text", true);
}

/// The menu, over everything, while open.
pub(super) fn layer(st: &State, k: &Kit, layer: &mut Vec<El>) {
    if !st.new_thread {
        return;
    }
    let mut menu = Menu::new(MENU)
        .open(true)
        .placement(Placement::TopEnd)
        .on_close(|st: &mut State| st.new_thread = false);
    for place in places(st) {
        let key = row_key(&place);
        let shown = match &place {
            Place::Channel(Channel::Work(slug), _) => format!("#{slug}"),
            _ => "General".into(),
        };
        menu = menu.item(
            MenuItem::new(shown)
                .key(key)
                .on_select_tx(move |st: &mut State, tx: &mut Tx| pick(st, place.clone(), tx)),
        );
    }
    menu.build_overlay(k, layer);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::{Key, Runtime};
    use serde_json::{Value, json};

    use super::*;
    use crate::client::Method;
    use crate::fixtures::Fake;
    use crate::ui::Screen;
    use crate::ui_tests::{
        KEPT, PHONE, has, home_settled, kept, placeholder, press, read, runtime, until,
    };

    fn home(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
        let mut rt = runtime(fake, kept(KEPT), size);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt
    }

    fn sent(fake: &Fake) -> Vec<Value> {
        fake.written()
            .into_iter()
            .filter(|(m, url, _)| *m == Method::Json && url == &format!("{KEPT}/api/topics"))
            .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
            .collect()
    }

    #[test]
    fn the_menu_lists_the_shown_channels_then_general_and_no_stub() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, PHONE);
        rt.click("home-new");
        rt.frame(1.0 / 60.0);
        assert!(read(&mut rt, |st| !matches!(st.top(), Screen::Stub(_))));
        let want = read(&mut rt, |st| {
            let nav = home::nav_now(st).expect("the nav is read");
            let mut keys: Vec<String> = Names::of(nav)
                .channels
                .iter()
                .map(|(slug, _)| format!("home-new-{slug}"))
                .collect();
            keys.push("home-new-general".into());
            let hidden: Vec<String> = Names::of(nav)
                .hidden
                .iter()
                .map(|(slug, _)| format!("home-new-{slug}"))
                .collect();
            (keys, hidden)
        });
        let (keys, hidden) = want;
        assert!(keys.len() > 1, "the fixture has channels: {keys:?}");
        let shown: Vec<String> = rt
            .elements()
            .into_iter()
            .filter_map(|e| e.key)
            .filter(|k| k.starts_with("home-new-") && k != "home-new-menu-trigger")
            .filter(|k| keys.contains(k) || hidden.contains(k))
            .collect();
        assert_eq!(shown, keys, "in the # panel's order, hidden left out");
        for h in &hidden {
            assert!(!has(&rt, h), "{h} is hidden");
        }
    }

    #[test]
    fn new_thread_then_a_channel_then_send_posts_a_thread_there() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, PHONE);
        rt.click("home-new");
        rt.frame(1.0 / 60.0);
        rt.click("home-new-identities");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Channel(c) if c.place.title() == "Identities"),
        );
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        assert!(!read(&mut rt, |st| st.new_thread), "the menu closed");
        assert_eq!(
            placeholder(&rt, "compose-text").as_deref(),
            Some("New thread in #identities")
        );
        let focused = rt
            .elements()
            .into_iter()
            .find(|e| e.focused)
            .map(|e| e.path);
        assert!(focused.is_some_and(|p| p.contains("compose-text")));
        for c in "look".chars() {
            press(&mut rt, Key::Text(c.to_string()));
        }
        rt.click("compose-send");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Channel(c) if !c.sending),
        );
        let all = sent(&fake);
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(all[0]["work"], json!("identities"), "{all:?}");
        assert_eq!(all[0]["text"], json!("look"), "{all:?}");
    }

    #[test]
    fn the_menu_lists_general_before_the_nav_is_read() {
        let fake = Arc::new(Fake::console());
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.frame(1.0 / 60.0);
        assert!(read(&mut rt, |st| home::nav_now(st).is_none()));
        rt.click("home-new");
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "home-new-general"));
    }

    #[test]
    fn general_from_the_menu_reads_new_thread_in_general() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, PHONE);
        rt.click("home-new");
        rt.frame(1.0 / 60.0);
        rt.click("home-new-general");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Channel(c) if c.place.title() == "General"),
        );
        rt.frame(1.0 / 60.0);
        assert_eq!(
            placeholder(&rt, "compose-text").as_deref(),
            Some("New thread in General")
        );
    }
}
