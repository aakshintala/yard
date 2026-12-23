//! A Direct conversation's shelf (console-api.md, The channel's shelf): on a role's page at the
//! iPhone's and the Mac's sizes, in the "Put on shelf" picker (D-1566-1), and as a row of a
//! ticket's "On the shelf" (D-1508-1).

use std::sync::Arc;

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};

use super::tests::{frames, png, wrote};
use super::*;
use crate::client::Method;
use crate::fixtures::Fake;
use crate::ui::channel;
use crate::ui_tests::{
    KEPT, PHONE, WIDE, compare, has, home_settled, kept, on_screen, read, runtime, texts, until,
};

fn home(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    fake.answer_writes(200, r#"{"ok": true, "text": "Done."}"#);
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| st.device.phone = size == PHONE);
    rt.update(|st, _| crate::ui::home::refresh(st));
    until(&mut rt, home_settled);
    rt
}

/// The page of `role`, opened from Home.
fn page(fake: &Arc<Fake>, size: (f32, f32), role: &str) -> Runtime<State> {
    let mut rt = home(fake, size);
    let place = Place::Role(role.into());
    rt.update(|st, _| channel::open(st, place.clone()));
    until(&mut rt, |st| {
        st.open().any(|s| {
            matches!(s, Screen::Channel(c) if c.place == place
                && !matches!(c.read, channel::Read::Loading))
        })
    });
    frames(&mut rt, 2);
    rt
}

/// `page`, with its shelf opened from the Shelf glyph, and read.
fn shelf(fake: &Arc<Fake>, size: (f32, f32), role: &str) -> Runtime<State> {
    let mut rt = page(fake, size, role);
    rt.click("channel-shelf");
    until(&mut rt, settled);
    frames(&mut rt, 2);
    rt
}

#[test]
fn a_roles_page_opens_its_shelf_a_file_from_it_and_back_returns() {
    for (size, drawing) in [(PHONE, "shelf-direct-390"), (WIDE, "shelf-direct-1200")] {
        let fake = Arc::new(Fake::console());
        crate::ui::thread::tests::with_files(&fake);
        fake.file(3, &png());
        let mut rt = shelf(&fake, size, "design");
        assert!(has(&rt, "shelf-row-21") && has(&rt, "shelf-row-22"), "{:?}", texts(&rt));
        assert!(fake.asked().iter().any(|u| u.ends_with("/api/direct/design/shelf")));
        compare(&mut rt, drawing);
        rt.click("shelf-row-22");
        until(&mut rt, |st| matches!(st.top(), Screen::Image(_)));
        rt.update(|st, _| crate::ui::back(st));
        until(&mut rt, |st| matches!(st.top(), Screen::Shelf(_)));
        rt.update(|st, _| crate::ui::back(st));
        until(&mut rt, |st| matches!(st.top(), Screen::Channel(_)));
        frames(&mut rt, 2);
        assert!(!has(&rt, "shelf") && has(&rt, "channel-shelf"), "{size:?}");
    }
}

#[test]
fn a_roles_empty_shelf_says_so() {
    for size in [PHONE, WIDE] {
        let fake = Arc::new(Fake::console());
        let rt = shelf(&fake, size, "flywheel");
        assert!(
            texts(&rt).iter().any(|t| t.starts_with("Nothing is on this shelf.")),
            "{size:?}: {:?}",
            texts(&rt)
        );
    }
}

/// Asks where to put t-44 from wherever `rt` is, and gives the picker's groups and row keys.
fn ask_from(rt: &mut Runtime<State>) -> Vec<(&'static str, Vec<String>)> {
    rt.update(|st, tx| ask(st, Put::Ticket("t-44".into()), None, tx));
    frames(rt, 4);
    read(rt, |st| {
        let picker = destinations(st).expect("the picker is open");
        picker
            .groups
            .into_iter()
            .map(|(heading, rows)| (heading, rows.into_iter().map(|c| c.key).collect()))
            .collect()
    })
}

fn enter(rt: &mut Runtime<State>) {
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    frames(rt, 2);
}

fn ticket_put() -> [(Method, Value); 1] {
    [(Method::Json, json!({"ticket": "t-44"}))]
}

#[test]
fn from_a_channel_the_picker_starts_with_it_and_lists_direct_conversations_after() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, WIDE);
    rt.click("channel-identities");
    frames(&mut rt, 4);
    let groups = ask_from(&mut rt);
    assert_eq!(groups.len(), 2);
    assert_eq!((groups[0].0, groups[1].0), ("Channels", "Direct"));
    assert_eq!(groups[0].1[..2], ["shelf-to-identities", "shelf-to-general"]);
    let roles = &groups[1].1;
    assert!(roles.contains(&"shelf-to-@design".to_owned()), "{roles:?}");
    assert!(roles.is_sorted(), "{roles:?}");
    enter(&mut rt);
    assert_eq!(wrote(&mut rt, &fake, "/api/works/identities/shelf"), ticket_put());
}

#[test]
fn from_a_direct_conversation_the_picker_starts_with_its_role() {
    let fake = Arc::new(Fake::console());
    let mut rt = page(&fake, WIDE, "flywheel");
    let groups = ask_from(&mut rt);
    assert_eq!((groups[0].0, groups[1].0), ("Direct", "Channels"));
    assert_eq!(groups[0].1[0], "shelf-to-@flywheel");
    assert!(groups[0].1[1..].is_sorted(), "{:?}", groups[0].1);
    assert_eq!(groups[1].1[0], "shelf-to-general");
    enter(&mut rt);
    assert_eq!(wrote(&mut rt, &fake, "/api/direct/flywheel/shelf"), ticket_put());
}

#[test]
fn from_a_retired_roles_page_the_picker_moves_no_row_and_does_not_offer_it() {
    let fake = Arc::new(Fake::console());
    let mut rt = page(&fake, WIDE, "archivist");
    let groups = ask_from(&mut rt);
    assert_eq!((groups[0].0, groups[1].0), ("Channels", "Direct"));
    assert_eq!(groups[0].1[0], "shelf-to-general");
    assert!(!groups[1].1.contains(&"shelf-to-@archivist".to_owned()), "{:?}", groups[1].1);
    assert!(groups[1].1.is_sorted(), "{:?}", groups[1].1);
    enter(&mut rt);
    assert_eq!(wrote(&mut rt, &fake, "/api/general/shelf"), ticket_put());
}

#[test]
fn a_tickets_direct_row_opens_the_roles_page_and_a_retired_roles_does_not() {
    for (size, drawing) in [(PHONE, "ticket-direct-shelf-phone"), (WIDE, "ticket-direct-shelf-mac")] {
        let fake = Arc::new(Fake::console());
        let mut detail: Value =
            serde_json::from_str(crate::fixtures::tickets::serve("/api/tickets/t-44").unwrap())
                .unwrap();
        detail["shelves"] = json!([
            {"work": null, "direct": "design", "title": "Direct · design"},
            {"work": null, "direct": "archivist", "title": "Direct · archivist"},
        ]);
        fake.serve("/api/tickets/t-44", detail.to_string());
        let mut rt = home(&fake, size);
        rt.update(|st, _| crate::ui::ticket::open(st, "t-44".into()));
        until(&mut rt, |st| {
            matches!(st.top(), Screen::Ticket(t) if !matches!(t.read, crate::ui::ticket::Read::Loading))
        });
        frames(&mut rt, 2);
        // The rows are under the page's foot on the iPhone.
        let at = crate::ui_tests::rect(&rt, "ticket-shelf-@archivist");
        if at[1] + at[3] > size.1 {
            let [x, y, w, h] = crate::ui_tests::rect(&rt, "ticket-main");
            rt.wheel(x + w / 2.0, y + h / 2.0, y + h / 2.0 - at[1]);
        }
        frames(&mut rt, 2);
        let role = |rt: &Runtime<State>, key: &str| {
            on_screen(rt)
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .map(|e| e.role)
        };
        assert_eq!(role(&rt, "ticket-shelf-@design"), Some("button"));
        assert_ne!(role(&rt, "ticket-shelf-@archivist"), Some("button"));
        compare(&mut rt, drawing);
        rt.click("ticket-shelf-@archivist");
        frames(&mut rt, 4);
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::Ticket(_))), "{size:?}: no press");
        rt.click("ticket-shelf-@design");
        until(&mut rt, |st| {
            matches!(st.top(), Screen::Channel(c) if c.place == Place::Role("design".into()))
        });
    }
}
