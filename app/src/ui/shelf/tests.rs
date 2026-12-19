//! The channel's shelf (console-api.md, The channel's shelf): identities' shelf from the app's
//! own fixture, opened from the channel's header at 1200 and from More at 390.

use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};

use super::*;
use crate::client::Method;
use crate::fixtures::Fake;
use crate::ui_tests::{KEPT, PHONE, WIDE, compare, has, home_settled, kept, read, runtime, texts, until};

fn frames(rt: &mut Runtime<State>, n: usize) {
    for _ in 0..n {
        rt.frame(1.0 / 60.0);
    }
}

/// Home read, with the channel `identities` open and read.
fn identities(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| super::super::home::refresh(st));
    until(&mut rt, home_settled);
    rt.click("channel-identities");
    until(&mut rt, |st| {
        st.open().any(|s| {
            matches!(s, Screen::Channel(c) if matches!(c.read, super::super::channel::Read::Ready)
                && c.nav.is_some())
        })
    });
    frames(&mut rt, 1);
    rt
}

/// `identities`, with its shelf opened the way the width offers it, and read.
fn shelf(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = identities(fake, size);
    if size.0 >= super::super::WIDE {
        rt.click("channel-shelf");
    } else {
        rt.click("channel-more");
        frames(&mut rt, 1);
        rt.click("channel-menu-shelf");
    }
    until(&mut rt, settled);
    frames(&mut rt, 1);
    rt
}

/// The writes whose address ends with `tail`, by method and body.
fn writes(fake: &Fake, tail: &str) -> Vec<(Method, Value)> {
    fake.written()
        .into_iter()
        .filter(|(_, url, _)| url.ends_with(tail))
        .map(|(m, _, body)| (m, serde_json::from_slice(&body).unwrap_or(Value::Null)))
        .collect()
}

/// Frames until a write ends with `tail`.
fn wrote(rt: &mut Runtime<State>, fake: &Fake, tail: &str) -> Vec<(Method, Value)> {
    for _ in 0..600 {
        let found = writes(fake, tail);
        if !found.is_empty() {
            return found;
        }
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("no write to {tail}: {:?}", fake.written());
}

/// identities' shelf as served, changed by `edit`, served from now on.
fn serve_edited(fake: &Fake, edit: impl FnOnce(&mut Value)) {
    let mut shelf: Value = serde_json::from_str(crate::fixtures::shelf::IDENTITIES).unwrap();
    edit(&mut shelf);
    fake.serve("/api/works/identities/shelf", shelf.to_string());
}

/// The ids in each of the open shelf's sections, once it is read.
fn sections(st: &State) -> Option<[Vec<u64>; 3]> {
    st.open().find_map(|s| match s {
        Screen::Shelf(s) => match &s.read {
            Read::Ready(r) => Some(
                [&r.pinned, &r.tickets, &r.items].map(|l| l.iter().map(|i| i.id).collect()),
            ),
            _ => None,
        },
        _ => None,
    })
}

#[test]
fn the_shelf_is_drawn_at_390_and_1200() {
    for (size, name) in [(PHONE, "shelf-390"), (WIDE, "shelf-1200")] {
        let fake = Arc::new(Fake::console());
        let mut rt = shelf(&fake, size);
        let shown = texts(&rt);
        for head in ["Pinned", "Tickets", "From threads, newest first"] {
            assert!(shown.contains(&head.to_owned()), "{name}: {head}: {shown:?}");
        }
        for row in [7, 5, 6, 4, 3, 2, 1] {
            assert!(has(&rt, &format!("shelf-row-{row}")), "{name}: row {row}");
        }
        compare(&mut rt, name);
    }
}

#[test]
fn from_900_the_glyph_is_pressed_while_the_shelf_is_beside_and_a_second_press_closes_it() {
    let fake = Arc::new(Fake::console());
    let mut rt = shelf(&fake, WIDE);
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Shelf(_))));
    assert!(read(&mut rt, |st| st.open().any(|s| matches!(s, Screen::Channel(_)))), "the channel stays");
    assert!(read(&mut rt, |st| st.open().any(|s| matches!(s, Screen::Channel(c) if c.shelf_open))));
    rt.click("channel-shelf");
    frames(&mut rt, 2);
    assert!(!has(&rt, "shelf"), "the glyph closes it");
    assert!(read(&mut rt, |st| !st.open().any(|s| matches!(s, Screen::Channel(c) if c.shelf_open))));
}

#[test]
fn an_empty_shelf_says_so() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/works/identities/shelf", crate::fixtures::shelf::EMPTY);
    let rt = shelf(&fake, PHONE);
    assert!(texts(&rt).iter().any(|t| t.starts_with("Nothing is on this shelf.")), "{:?}", texts(&rt));
}

#[test]
fn pin_and_remove_send_their_writes_and_draw_the_shelf_read_again() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(200, r#"{"ok": true, "text": "Done."}"#);
    let mut rt = shelf(&fake, WIDE);

    rt.click("shelf-more-4");
    frames(&mut rt, 2);
    assert!(texts(&rt).contains(&"Pin".to_owned()), "an item not pinned offers Pin");
    serve_edited(&fake, |s| {
        let mut item = s["items"][0].take();
        item["pinned_by"] = "owner".into();
        s["pinned"].as_array_mut().unwrap().push(item);
        s["items"].as_array_mut().unwrap().remove(0);
    });
    rt.click("shelf-pin");
    assert_eq!(wrote(&mut rt, &fake, "/api/shelf/4/pin"), [(Method::Json, json!({"pinned": true}))]);
    until(&mut rt, |st| sections(st).is_some_and(|[p, _, _]| p == [7, 4]));
    frames(&mut rt, 1);

    rt.click("shelf-more-7");
    frames(&mut rt, 2);
    assert!(texts(&rt).contains(&"Unpin".to_owned()), "a pinned item offers Unpin");
    serve_edited(&fake, |s| {
        let mut item = s["items"][0].take();
        item["pinned_by"] = "owner".into();
        s["pinned"] = json!([item]);
        s["items"].as_array_mut().unwrap().remove(0);
    });
    rt.click("shelf-pin");
    assert_eq!(wrote(&mut rt, &fake, "/api/shelf/7/pin"), [(Method::Json, json!({"pinned": false}))]);
    until(&mut rt, |st| sections(st).is_some_and(|[p, _, _]| p == [4]));

    serve_edited(&fake, |s| {
        s["tickets"].as_array_mut().unwrap().retain(|t| t["id"] != 6);
    });
    frames(&mut rt, 2);
    rt.click("shelf-more-6");
    frames(&mut rt, 2);
    rt.click("shelf-remove");
    let removed = wrote(&mut rt, &fake, "/api/shelf/6");
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].0, Method::Delete);
    until(&mut rt, |st| sections(st).is_some_and(|[_, t, _]| t == [5]));
    frames(&mut rt, 1);
    assert!(!has(&rt, "shelf-row-6"), "the removed ticket is gone");
}

#[test]
fn under_900_a_thread_opened_from_the_shelf_goes_over_it_and_back_returns_to_it() {
    let fake = Arc::new(Fake::console());
    let mut rt = shelf(&fake, PHONE);
    rt.update(|st, _| super::super::thread::open(st, KEPT.into(), 10, "Opened".into()));
    until(&mut rt, |st| matches!(st.top(), Screen::Thread(t) if t.id == 10));
    rt.update(|st, _| super::super::back(st));
    frames(&mut rt, 2);
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Shelf(_))), "back is the shelf");
}

#[test]
fn put_on_shelf_on_the_ticket_page_offers_the_channels_and_sends_the_ticket() {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, kept(KEPT), WIDE);
    rt.update(|st, _| super::super::home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(|st, _| super::super::ticket::open(st, "t-44".into()));
    until(&mut rt, |st| matches!(st.top(), Screen::Ticket(t) if !matches!(t.read, super::super::ticket::Read::Loading)));
    frames(&mut rt, 1);
    rt.click("ticket-put-shelf");
    frames(&mut rt, 2);
    assert!(has(&rt, "shelf-to-general") && has(&rt, "shelf-to-identities"), "{:?}", texts(&rt));
    rt.click("shelf-to-identities");
    assert_eq!(
        wrote(&mut rt, &fake, "/api/works/identities/shelf"),
        [(Method::Json, json!({"ticket": "t-44"}))]
    );
    frames(&mut rt, 2);
    assert!(!has(&rt, "shelf-to"), "the picker closes");
}

#[test]
fn put_on_shelf_on_a_post_puts_its_first_link() {
    let fake = Arc::new(Fake::console());
    let mut thread: Value =
        serde_json::from_str(crate::fixtures::thread::serve("/api/topics/90").unwrap()).unwrap();
    for p in thread["posts"].as_array_mut().unwrap() {
        if p["id"] == 91 {
            p["text"] = "The plan is in [the rollout notes](https://example.com/rollout).".into();
        }
    }
    fake.serve("/api/topics/90", thread.to_string());
    let mut rt = crate::ui::thread::tests::opened(&fake, WIDE, 90);
    let [x, y, w, h] = crate::ui_tests::rect(&rt, "acts-91");
    rt.secondary_down(x + w / 2.0, y + h / 2.0);
    rt.secondary_up(x + w / 2.0, y + h / 2.0);
    frames(&mut rt, 2);
    assert!(has(&rt, "menu-shelf"), "a post with a link offers Put on shelf");
    rt.click("menu-shelf");
    frames(&mut rt, 2);
    rt.click("shelf-to-general");
    assert_eq!(
        wrote(&mut rt, &fake, "/api/general/shelf"),
        [(Method::Json, json!({"url": "https://example.com/rollout", "title": "the rollout notes"}))]
    );

    // A post with no link has no such line.
    let [x, y, w, h] = crate::ui_tests::rect(&rt, "acts-90");
    rt.secondary_down(x + w / 2.0, y + h / 2.0);
    rt.secondary_up(x + w / 2.0, y + h / 2.0);
    frames(&mut rt, 2);
    assert!(has(&rt, "menu-copy") && !has(&rt, "menu-shelf"));
}

#[test]
fn the_first_link_takes_a_markdown_title_else_the_address() {
    assert_eq!(
        first_link("See [Disk prices](https://example.com/disks) now"),
        Some(("https://example.com/disks".into(), "Disk prices".into()))
    );
    assert_eq!(
        first_link("At https://example.com/a/b."),
        Some(("https://example.com/a/b".into(), "example.com/a/b".into()))
    );
    assert_eq!(first_link("No link here"), None);
}
