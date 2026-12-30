//! A Direct conversation's shelf (console-api.md, The channel's shelf): on a role's page at the
//! iPhone's and the Mac's sizes, in the "Put on shelf" picker (D-1566-1), and as a row of a
//! ticket's "On the shelf" (D-1508-1).

use std::sync::Arc;

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};

use super::tests::{frames, png, sections, wrote};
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
        assert!(
            has(&rt, "shelf-row-21") && has(&rt, "shelf-row-22"),
            "{:?}",
            texts(&rt)
        );
        assert!(
            fake.asked()
                .iter()
                .any(|u| u.ends_with("/api/direct/design/shelf"))
        );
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
            texts(&rt)
                .iter()
                .any(|t| t.starts_with("Nothing is on this shelf.")),
            "{size:?}: {:?}",
            texts(&rt)
        );
    }
}

/// design's Direct shelf as served, changed by `edit`, served from now on.
fn serve_edited(fake: &Fake, shelf: &mut Value, edit: impl FnOnce(&mut Value)) {
    edit(shelf);
    fake.serve("/api/direct/design/shelf", shelf.to_string());
}

#[test]
fn a_roles_shelf_draws_its_tickets_and_its_menu_writes_read_it_again() {
    let fake = Arc::new(Fake::console());
    let mut served: Value = serde_json::from_str(crate::fixtures::shelf::DESIGN).unwrap();
    serve_edited(&fake, &mut served, |s| {
        s["tickets"] = json!([{
            "id": 23, "kind": "ticket", "ref": "t-44", "title": "Replay a Mac lane's events",
            "by": "design", "at": 1796211000000u64, "topic": null, "pinned_by": null,
            "pinned_at": null, "state": "running", "lane": "mac"
        }]);
    });
    let mut rt = shelf(&fake, WIDE, "design");
    assert!(
        texts(&rt).contains(&"Tickets".to_owned()),
        "{:?}",
        texts(&rt)
    );
    assert!(has(&rt, "shelf-row-23"));

    rt.click("shelf-more-22");
    frames(&mut rt, 2);
    serve_edited(&fake, &mut served, |s| {
        let mut file = s["items"][0].take();
        file["pinned_by"] = "owner".into();
        s["pinned"].as_array_mut().unwrap().push(file);
        s["items"] = json!([]);
    });
    rt.click("shelf-pin");
    assert_eq!(
        wrote(&mut rt, &fake, "/api/shelf/22/pin"),
        [(Method::Json, json!({"pinned": true}))]
    );
    until(&mut rt, |st| {
        sections(st).is_some_and(|[p, _, _]| p == [21, 22])
    });
    frames(&mut rt, 2);

    rt.click("shelf-more-21");
    frames(&mut rt, 2);
    serve_edited(&fake, &mut served, |s| {
        let mut link = s["pinned"].as_array_mut().unwrap().remove(0);
        link["pinned_by"] = Value::Null;
        s["items"] = json!([link]);
    });
    rt.click("shelf-pin");
    assert_eq!(
        wrote(&mut rt, &fake, "/api/shelf/21/pin"),
        [(Method::Json, json!({"pinned": false}))]
    );
    until(&mut rt, |st| {
        sections(st).is_some_and(|[p, _, i]| p == [22] && i == [21])
    });
    frames(&mut rt, 2);

    rt.click("shelf-more-23");
    frames(&mut rt, 2);
    serve_edited(&fake, &mut served, |s| s["tickets"] = json!([]));
    rt.click("shelf-remove");
    let removed = wrote(&mut rt, &fake, "/api/shelf/23");
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].0, Method::Delete);
    until(&mut rt, |st| {
        sections(st).is_some_and(|[_, t, _]| t.is_empty())
    });
    frames(&mut rt, 2);
    assert!(!has(&rt, "shelf-row-23"), "the removed ticket is gone");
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
    assert_eq!(
        groups[0].1[..2],
        ["shelf-to-identities", "shelf-to-general"]
    );
    let roles = &groups[1].1;
    assert!(roles.contains(&"shelf-to-@design".to_owned()), "{roles:?}");
    assert!(roles.is_sorted(), "{roles:?}");
    enter(&mut rt);
    assert_eq!(
        wrote(&mut rt, &fake, "/api/works/identities/shelf"),
        ticket_put()
    );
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
    assert_eq!(
        wrote(&mut rt, &fake, "/api/direct/flywheel/shelf"),
        ticket_put()
    );
}

/// The picker's rows as drawn, top first.
fn drawn_rows(rt: &Runtime<State>) -> Vec<String> {
    let mut rows: Vec<(f32, String)> = on_screen(rt)
        .into_iter()
        .filter_map(|e| Some((e.rect[1], e.key.filter(|k| k.starts_with("shelf-to-"))?)))
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    rows.into_iter().map(|(_, key)| key).collect()
}

#[test]
fn a_search_keeps_the_direct_first_order_and_return_picks_the_first_match() {
    let fake = Arc::new(Fake::console());
    let mut rt = page(&fake, WIDE, "surveyor");
    let groups = ask_from(&mut rt);
    for c in "y".chars() {
        rt.key(KeyEvent {
            key: Key::Text(c.to_string()),
            mods: Mods::default(),
        });
    }
    frames(&mut rt, 2);
    let rows = drawn_rows(&rt);
    let unfiltered: Vec<String> = groups.into_iter().flat_map(|(_, rows)| rows).collect();
    let kept: Vec<&String> = unfiltered
        .iter()
        .filter(|key| rows.contains(*key))
        .collect();
    assert_eq!(rows.iter().collect::<Vec<_>>(), kept);
    // Direct's matches, the current role before one that sorts ahead of it, then a channel.
    assert_eq!(
        rows[..2],
        ["shelf-to-@surveyor", "shelf-to-@flywheel"],
        "{rows:?}"
    );
    assert!(
        rows.iter().any(|key| !key.starts_with("shelf-to-@")),
        "{rows:?}"
    );
    enter(&mut rt);
    assert_eq!(
        wrote(&mut rt, &fake, "/api/direct/surveyor/shelf"),
        ticket_put()
    );
}

#[test]
fn from_a_retired_roles_page_the_picker_moves_no_row_and_does_not_offer_it() {
    let fake = Arc::new(Fake::console());
    let mut rt = page(&fake, WIDE, "archivist");
    let groups = ask_from(&mut rt);
    assert_eq!((groups[0].0, groups[1].0), ("Channels", "Direct"));
    assert_eq!(groups[0].1[0], "shelf-to-general");
    assert!(
        !groups[1].1.contains(&"shelf-to-@archivist".to_owned()),
        "{:?}",
        groups[1].1
    );
    assert!(groups[1].1.is_sorted(), "{:?}", groups[1].1);
    enter(&mut rt);
    assert_eq!(wrote(&mut rt, &fake, "/api/general/shelf"), ticket_put());
}

#[test]
fn a_tickets_direct_row_opens_the_roles_page_and_a_retired_roles_does_not() {
    for (size, drawing) in [
        // The platform rasterizers sample different ink for this text.
        (
            PHONE,
            if cfg!(target_os = "macos") {
                "ticket-direct-shelf-phone-macos"
            } else {
                "ticket-direct-shelf-phone"
            },
        ),
        (WIDE, "ticket-direct-shelf-mac"),
    ] {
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
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Ticket(t) if !matches!(t.read, crate::ui::ticket::Read::Loading)),
        );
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
        assert!(
            read(&mut rt, |st| matches!(st.top(), Screen::Ticket(_))),
            "{size:?}: no press"
        );
        rt.click("ticket-shelf-@design");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Channel(c) if c.place == Place::Role("design".into())),
        );
    }
}
