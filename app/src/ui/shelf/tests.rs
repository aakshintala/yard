//! The channel's shelf (console-api.md, The channel's shelf): identities' shelf from the app's
//! own fixture, opened from the channel's header at every width (the Shelf glyph).

use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};

use super::*;
use crate::client::Method;
use crate::fixtures::Fake;
use crate::ui_tests::{
    KEPT, PHONE, WIDE, compare, has, home_settled, kept, read, runtime, texts, until,
};

pub(super) fn frames(rt: &mut Runtime<State>, n: usize) {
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

/// `identities`, with its shelf opened from the channel's Shelf glyph, and read.
fn shelf(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = identities(fake, size);
    rt.click("channel-shelf");
    until(&mut rt, settled);
    frames(&mut rt, 1);
    rt
}

#[test]
fn a_visible_direct_shelf_refreshes_external_changes() {
    for size in [PHONE, WIDE] {
        let fake = Arc::new(Fake::console());
        fake.serve(
            "/api/direct/flywheel/shelf",
            crate::fixtures::shelf::IDENTITIES,
        );
        let mut rt = runtime(&fake, kept(KEPT), size);
        rt.update(|st, _| super::super::home::refresh(st));
        until(&mut rt, home_settled);
        rt.click("role-flywheel");
        until(&mut rt, |st| {
            st.open().any(|s| matches!(s, Screen::Channel(c) if matches!(c.read, super::super::channel::Read::Ready)))
        });
        frames(&mut rt, 1);
        rt.click("channel-shelf");
        until(&mut rt, settled);
        let mut shelf: Value = serde_json::from_str(crate::fixtures::shelf::IDENTITIES).unwrap();
        shelf["tickets"][0]["state"] = json!("done");
        shelf["items"][0]["title"] = json!("new-external-file.pdf");
        fake.serve("/api/direct/flywheel/shelf", shelf.to_string());
        rt.frame(11.0);
        until(&mut rt, |st| {
            st.open().any(|s| matches!(s, Screen::Shelf(s) if matches!(&s.read, Read::Ready(r) if r.tickets[0].state.as_deref() == Some("done") && r.items[0].title == "new-external-file.pdf")))
        });
        frames(&mut rt, 1);
        assert!(
            texts(&rt)
                .iter()
                .any(|t| t.contains("new-external-file.pdf")),
            "{:?}",
            texts(&rt)
        );
        rt.update(|st, _| super::super::thread::open(st, KEPT.into(), 10, "Opened".into()));
        until(&mut rt, |st| matches!(st.top(), Screen::Thread(_)));
        let before = fake
            .asked()
            .iter()
            .filter(|url| url.ends_with("/api/direct/flywheel/shelf"))
            .count();
        rt.frame(11.0);
        let after = fake
            .asked()
            .iter()
            .filter(|url| url.ends_with("/api/direct/flywheel/shelf"))
            .count();
        assert_eq!(after, before, "a covered shelf must not refresh");
    }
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
pub(super) fn wrote(rt: &mut Runtime<State>, fake: &Fake, tail: &str) -> Vec<(Method, Value)> {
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
pub(super) fn sections(st: &State) -> Option<[Vec<u64>; 3]> {
    st.open().find_map(|s| match s {
        Screen::Shelf(s) => match &s.read {
            Read::Ready(r) => {
                Some([&r.pinned, &r.tickets, &r.items].map(|l| l.iter().map(|i| i.id).collect()))
            }
            _ => None,
        },
        _ => None,
    })
}

#[test]
fn drawing_marks_only_channel_children_hidden_by_the_header() {
    let fake = Arc::new(Fake::console());
    let mut rt = shelf(&fake, WIDE);
    frames(&mut rt, 60);
    let drawing = crate::ui_tests::drawing(&mut rt);
    let hidden = drawing
        .lines()
        .find(|line| line.starts_with("mark-owner \"\" 387 40 16 16 "))
        .unwrap();
    assert!(hidden.ends_with("under the header"), "{hidden}");
    let visible = drawing
        .lines()
        .find(|line| line.starts_with("mark-owner \"\" 317 104 28 28 "))
        .unwrap();
    assert!(
        visible.contains("bg=") && visible.contains("ink="),
        "{visible}"
    );
    let title = drawing
        .lines()
        .find(|line| line.starts_with("- \"Shelf\" 648 52 "))
        .unwrap();
    assert!(title.contains("bg=") && title.contains("ink="), "{title}");
    let above = drawing
        .lines()
        .find(|line| line.starts_with("mark-owner \"\" 317 -325 "))
        .unwrap();
    assert!(above.ends_with("empty"), "{above}");
}

#[test]
fn the_shelf_is_drawn_at_390_and_1200() {
    for (size, name) in [(PHONE, "shelf-390"), (WIDE, "shelf-1200")] {
        let fake = Arc::new(Fake::console());
        let mut rt = shelf(&fake, size);
        let shown = texts(&rt);
        for head in ["Pinned", "Tickets", "From threads, newest first"] {
            assert!(
                shown.contains(&head.to_owned()),
                "{name}: {head}: {shown:?}"
            );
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
    assert!(
        read(&mut rt, |st| st
            .open()
            .any(|s| matches!(s, Screen::Channel(_)))),
        "the channel stays"
    );
    assert!(read(&mut rt, |st| st
        .open()
        .any(|s| matches!(s, Screen::Channel(c) if c.shelf_open))));
    rt.click("channel-shelf");
    frames(&mut rt, 2);
    assert!(!has(&rt, "shelf"), "the glyph closes it");
    assert!(read(&mut rt, |st| !st
        .open()
        .any(|s| matches!(s, Screen::Channel(c) if c.shelf_open))));
}

#[test]
fn under_900_the_glyph_is_at_the_channels_top() {
    let fake = Arc::new(Fake::console());
    let rt = identities(&fake, PHONE);
    assert!(has(&rt, "channel-shelf"), "no Shelf glyph at 390 points");
}

/// Under 900 points a press on the glyph pushes the shelf as a screen of its own, Back returns to
/// the channel, and More holds Hide and no Shelf line.
#[test]
fn under_900_a_press_on_the_glyph_opens_the_shelf_and_back_returns_to_the_channel() {
    for size in [PHONE, (800.0, 720.0)] {
        let fake = Arc::new(Fake::console());
        let mut rt = identities(&fake, size);
        assert!(has(&rt, "channel-shelf"), "{size:?}: no glyph");
        rt.click("channel-shelf");
        until(&mut rt, |st| matches!(st.top(), Screen::Shelf(_)));
        rt.update(|st, _| crate::ui::back(st));
        until(&mut rt, |st| matches!(st.top(), Screen::Channel(_)));
        frames(&mut rt, 1);
        assert!(has(&rt, "channel-shelf"), "{size:?}: back is the channel");
        rt.click("channel-more");
        frames(&mut rt, 1);
        assert!(
            has(&rt, "channel-hide") && !has(&rt, "channel-menu-shelf"),
            "{size:?}"
        );
    }
}

/// General has the glyph and no ⋯: nothing is left for More there.
#[test]
fn general_under_900_has_the_glyph_and_no_more() {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| super::super::home::refresh(st));
    until(&mut rt, home_settled);
    rt.click("channel-general");
    until(&mut rt, |st| matches!(st.top(), Screen::Channel(_)));
    frames(&mut rt, 1);
    assert!(has(&rt, "channel-shelf"), "General has the glyph");
    assert!(
        !has(&rt, "channel-more"),
        "General has no ⋯: {:?}",
        texts(&rt)
    );
}

/// Renames every open channel to `name`, as the long-name tests need a name the fixtures lack.
fn rename(rt: &mut Runtime<State>, name: &str) {
    let name = name.to_owned();
    rt.update(move |st, _| {
        for (_, s) in &mut st.screens {
            if let Screen::Channel(c) = s
                && let super::super::channel::Place::Channel(_, n) = &mut c.place
            {
                *n = name.clone();
            }
        }
    });
}

const LONG: &str = "identities and the planning of every rollout across every team in the company";

#[test]
fn a_long_channel_name_wraps_to_two_lines_and_every_control_stays_whole() {
    let fake = Arc::new(Fake::console());
    let mut rt = identities(&fake, PHONE);
    // One line of the name at the default size, the height a line takes at each size after.
    rename(&mut rt, "identities");
    frames(&mut rt, 2);
    let one_line = crate::ui_tests::rect(&rt, "channel-name")[3];
    rename(&mut rt, LONG);
    for scale in [1.0, 2.0, 3.0] {
        rt.set_system_text_scale(scale);
        frames(&mut rt, 2);
        let at = format!("at text size {scale}");
        let [_, _, _, h] = crate::ui_tests::rect(&rt, "channel-name");
        assert!(
            h <= 2.0 * scale * one_line + 2.0,
            "the name is at most two lines {at}: {h} tall"
        );
        let name = crate::ui_tests::element(&rt, "channel-name").expect("the name is on screen");
        assert!(name.text_cut, "the name is cut short with … {at}");
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.label.as_deref() == Some(&format!("# {LONG}"))
                    || e.text.as_deref() == Some(&format!("# {LONG}"))),
            "the whole name is in the tree {at}"
        );
        for key in ["back", "channel-shelf", "channel-more"] {
            let [x, y, w, h] = crate::ui_tests::rect(&rt, key);
            assert!(
                x >= 0.0 && x + w <= PHONE.0,
                "{key} is whole {at}: x {x}, w {w}"
            );
            assert!(
                y >= 0.0 && w >= 44.0 && h >= 44.0,
                "{key} is pressable {at}: {w} by {h}"
            );
        }
        let [_, y, _, h] = crate::ui_tests::rect(&rt, "unread-pill");
        assert!(
            y + h <= PHONE.1,
            "the unread pill is on screen {at}: bottom {}",
            y + h
        );
    }
    rt.set_system_text_scale(1.0);
    compare(&mut rt, "channel-long-name-phone");
}

#[test]
fn a_long_channel_name_at_the_macs_narrow_window_wraps_to_two_lines() {
    let fake = Arc::new(Fake::console());
    let mut rt = identities(&fake, (800.0, 720.0));
    rename(&mut rt, "identities");
    frames(&mut rt, 2);
    let one_line = crate::ui_tests::rect(&rt, "channel-name")[3];
    rename(&mut rt, LONG);
    let full = format!("# {LONG}");
    for scale in [1.0, 2.0, 3.0] {
        rt.set_system_text_scale(scale);
        frames(&mut rt, 2);
        let [_, _, _, h] = crate::ui_tests::rect(&rt, "channel-name");
        assert!(
            h <= 2.0 * scale * one_line + 2.0,
            "the name is two lines at most at {scale}: {h}"
        );
        assert!(
            rt.elements().iter().any(|e| {
                e.label.as_deref() == Some(full.as_str())
                    || e.text.as_deref() == Some(full.as_str())
            }),
            "the full name is in the tree at {scale}"
        );
        for key in ["back", "channel-shelf", "channel-more"] {
            let [x, _, w, h] = crate::ui_tests::rect(&rt, key);
            assert!(
                x >= 0.0 && x + w <= 800.0,
                "{key} is whole at {scale}: x {x}, w {w}"
            );
            assert!(
                w >= 44.0 && h >= 44.0,
                "{key} is pressable at {scale}: {w} by {h}"
            );
        }
        let [_, y, _, h] = crate::ui_tests::rect(&rt, "unread-pill");
        assert!(
            y + h <= 720.0,
            "the pill is on screen at {scale}: bottom {}",
            y + h
        );
    }
    // The cut name shows whole in a tooltip (D-1506-1), and it shows only while the name is cut.
    assert_eq!(
        tooltip_on(&mut rt, "channel-name").as_deref(),
        Some(LONG),
        "the whole name is the tooltip"
    );
}

#[test]
fn a_channel_name_that_fits_has_no_tooltip_at_the_macs_narrow_window() {
    let fake = Arc::new(Fake::console());
    let mut rt = identities(&fake, (800.0, 720.0));
    rename(&mut rt, "identities");
    frames(&mut rt, 2);
    assert_eq!(
        tooltip_on(&mut rt, "channel-name"),
        None,
        "a name that fits has no tooltip"
    );
}

/// The tooltip Rune shows once the pointer rests on the element keyed `key`.
fn tooltip_on(rt: &mut Runtime<State>, key: &str) -> Option<String> {
    let [x, y, w, h] = crate::ui_tests::rect(rt, key);
    rt.pointer_move(x + w / 2.0, y + h / 2.0);
    frames(rt, 1);
    rt.frame(rt.help_delay);
    rt.frame(0.5);
    rt.help_tooltip().map(|(text, _)| text.to_owned())
}

#[test]
fn a_channel_name_with_no_spaces_breaks_inside_the_word_and_stays_on_screen() {
    let fake = Arc::new(Fake::console());
    let mut rt = identities(&fake, PHONE);
    rename(&mut rt, "identities");
    frames(&mut rt, 2);
    let one_line = crate::ui_tests::rect(&rt, "channel-name")[3];
    // One word, longer than a line at 390 points: it must break inside itself to two lines.
    let word = "identitiesandtheplanningofeveryrolloutacrosseveryteamincompany";
    rename(&mut rt, word);
    frames(&mut rt, 2);
    let [x, _, w, h] = crate::ui_tests::rect(&rt, "channel-name");
    assert!(
        h > 1.5 * one_line,
        "the word breaks to a second line, not one line past the edge: {h}"
    );
    assert!(
        h <= 2.0 * one_line + 2.0,
        "the name is two lines at most: {h} tall"
    );
    assert!(
        x >= 0.0 && x + w <= PHONE.0,
        "the name stays on the screen: x {x}, w {w}"
    );
    let name = crate::ui_tests::element(&rt, "channel-name").expect("the name is on screen");
    assert!(
        name.text_cut,
        "the name is cut short with … after two lines"
    );
    let full = format!("# {word}");
    assert!(
        rt.elements().iter().any(|e| {
            e.label.as_deref() == Some(full.as_str()) || e.text.as_deref() == Some(full.as_str())
        }),
        "the whole name is in the tree"
    );
}

#[test]
fn an_empty_shelf_says_so() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/works/identities/shelf", crate::fixtures::shelf::EMPTY);
    let rt = shelf(&fake, PHONE);
    assert!(
        texts(&rt)
            .iter()
            .any(|t| t.starts_with("Nothing is on this shelf.")),
        "{:?}",
        texts(&rt)
    );
}

#[test]
fn pin_and_remove_send_their_writes_and_draw_the_shelf_read_again() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(200, r#"{"ok": true, "text": "Done."}"#);
    let mut rt = shelf(&fake, WIDE);

    rt.click("shelf-more-4");
    frames(&mut rt, 2);
    assert!(
        texts(&rt).contains(&"Pin".to_owned()),
        "an item not pinned offers Pin"
    );
    serve_edited(&fake, |s| {
        let mut item = s["items"][0].take();
        item["pinned_by"] = "owner".into();
        s["pinned"].as_array_mut().unwrap().push(item);
        s["items"].as_array_mut().unwrap().remove(0);
    });
    rt.click("shelf-pin");
    assert_eq!(
        wrote(&mut rt, &fake, "/api/shelf/4/pin"),
        [(Method::Json, json!({"pinned": true}))]
    );
    until(&mut rt, |st| {
        sections(st).is_some_and(|[p, _, _]| p == [7, 4])
    });
    frames(&mut rt, 1);

    rt.click("shelf-more-7");
    frames(&mut rt, 2);
    assert!(
        texts(&rt).contains(&"Unpin".to_owned()),
        "a pinned item offers Unpin"
    );
    serve_edited(&fake, |s| {
        let mut item = s["items"][0].take();
        item["pinned_by"] = "owner".into();
        s["pinned"] = json!([item]);
        s["items"].as_array_mut().unwrap().remove(0);
    });
    rt.click("shelf-pin");
    assert_eq!(
        wrote(&mut rt, &fake, "/api/shelf/7/pin"),
        [(Method::Json, json!({"pinned": false}))]
    );
    until(&mut rt, |st| sections(st).is_some_and(|[p, _, _]| p == [4]));

    serve_edited(&fake, |s| {
        s["tickets"]
            .as_array_mut()
            .unwrap()
            .retain(|t| t["id"] != 6);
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
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Thread(t) if t.id == 10),
    );
    rt.update(|st, _| super::super::back(st));
    frames(&mut rt, 2);
    assert!(
        read(&mut rt, |st| matches!(st.top(), Screen::Shelf(_))),
        "back is the shelf"
    );
}

#[test]
fn put_on_shelf_on_the_ticket_page_offers_the_channels_and_sends_the_ticket() {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, kept(KEPT), WIDE);
    rt.update(|st, _| super::super::home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(|st, _| super::super::ticket::open(st, "t-44".into()));
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Ticket(t) if !matches!(t.read, super::super::ticket::Read::Loading)),
    );
    frames(&mut rt, 1);
    rt.click("ticket-put-shelf");
    frames(&mut rt, 2);
    assert!(
        has(&rt, "shelf-to-general") && has(&rt, "shelf-to-identities"),
        "{:?}",
        texts(&rt)
    );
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
    assert!(
        has(&rt, "menu-shelf"),
        "a post with a link offers Put on shelf"
    );
    rt.click("menu-shelf");
    frames(&mut rt, 2);
    rt.click("shelf-to-general");
    assert_eq!(
        wrote(&mut rt, &fake, "/api/general/shelf"),
        [(
            Method::Json,
            json!({"url": "https://example.com/rollout", "title": "the rollout notes"})
        )]
    );

    // A post with no link has no such line.
    let [x, y, w, h] = crate::ui_tests::rect(&rt, "acts-90");
    rt.secondary_down(x + w / 2.0, y + h / 2.0);
    rt.secondary_up(x + w / 2.0, y + h / 2.0);
    frames(&mut rt, 2);
    assert!(has(&rt, "menu-copy") && !has(&rt, "menu-shelf"));
}

#[test]
fn a_ticket_row_opens_the_ticket_as_the_side_card_and_a_file_and_link_go_to_their_address() {
    let fake = Arc::new(Fake::console());
    let mut rt = shelf(&fake, WIDE);
    rt.click("shelf-row-5");
    until(&mut rt, |st| {
        st.open()
            .any(|s| matches!(s, Screen::Ticket(t) if t.id == "t-44" && t.card()))
    });

    let item = |kind: &str, reference: &str| Item {
        id: 1,
        kind: kind.into(),
        reference: reference.into(),
        title: "x".into(),
        by: "owner".into(),
        at: 0,
        topic: None,
        pinned_by: None,
        pinned_at: None,
        state: None,
        lane: None,
        file: None,
    };
    assert_eq!(
        dest("http://box", &item("link", "https://example.com/a")),
        Some(Dest::Link("https://example.com/a".into()))
    );
    assert_eq!(
        dest("http://box", &item("ticket", "t-9")),
        Some(Dest::Ticket("t-9".into()))
    );
    assert_eq!(
        dest("http://box", &item("file", "4")),
        Some(Dest::Url(files::viewer("http://box", 4)))
    );
    assert_eq!(dest("http://box", &item("file", "nope")), None);
}

pub(super) fn png() -> Vec<u8> {
    use image::ImageEncoder;
    let mut bytes = Vec::new();
    image::codecs::png::PngEncoder::new(&mut bytes)
        .write_image(
            &vec![180; 32 * 24 * 4],
            32,
            24,
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
    bytes
}

#[test]
fn diagnosis_shelf_destination_selects_image_open() {
    let source = include_str!("../shelf.rs");
    let destination = source
        .split("pub(super) fn dest(")
        .nth(1)
        .unwrap()
        .split("\n}")
        .next()
        .unwrap();
    assert!(
        destination.contains("image::open"),
        "shelf file destination never opens the in-app image screen"
    );
}

#[test]
fn image_and_removed_shelf_items_open_or_stay_in_place() {
    for (size, drawing) in [(PHONE, "shelf-image-phone"), (WIDE, "shelf-image-mac")] {
        let fake = Arc::new(Fake::console());
        super::super::thread::tests::with_files(&fake);
        fake.file(2, &png());
        serve_edited(&fake, |s| {
            s["items"][0]["file"] = json!({"name":"shot.png","kind":"png","size":40,
                "width":32,"height":24,"removed":false,"missing":false});
            s["items"][1]["file"] = json!({"name":"gone.txt","kind":"text","size":1,
                "width":null,"height":null,"removed":true,"missing":false});
        });
        let mut rt = shelf(&fake, size);
        assert!(texts(&rt).contains(&"gone.txt was removed".to_owned()));
        rt.click("shelf-row-3");
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::Shelf(_))));
        assert!(rt.take_url_requests().is_empty());
        rt.click("shelf-row-4");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Image(i) if super::super::image::full_loaded(&i.origin, i.id)),
        );
        frames(&mut rt, 30);
        #[cfg(target_os = "linux")]
        let drawing = format!("{drawing}-linux");
        #[cfg(target_os = "linux")]
        let drawing = drawing.as_str();
        compare(&mut rt, drawing);
        assert!(rt.take_url_requests().is_empty());
        rt.update(|st, _| crate::ui::back(st));
        until(&mut rt, |st| matches!(st.top(), Screen::Shelf(_)));
    }
}

#[test]
fn a_removed_or_missing_file_says_so_to_assistive_tech_too_and_a_press_does_nothing() {
    for size in [PHONE, WIDE] {
        for (removed, says) in [
            (true, "gone.png was removed"),
            (false, "gone.png is missing"),
        ] {
            let fake = Arc::new(Fake::console());
            serve_edited(&fake, |s| {
                s["items"][0]["file"] = json!({"name":"gone.png","kind":"png","size":40,
                    "width":32,"height":24,"removed":removed,"missing":!removed});
            });
            let mut rt = shelf(&fake, size);
            assert!(
                texts(&rt).contains(&says.to_owned()),
                "{says}: {:?}",
                texts(&rt)
            );
            let row = crate::ui_tests::on_screen(&rt)
                .into_iter()
                .find(|e| e.key.as_deref() == Some("shelf-row-4"));
            assert_eq!(row.and_then(|e| e.label), Some(format!("{says}, File")));
            rt.click("shelf-row-4");
            frames(&mut rt, 2);
            assert!(
                read(&mut rt, |st| matches!(st.top(), Screen::Shelf(_))),
                "{says}"
            );
            assert!(rt.take_url_requests().is_empty(), "{says}");
        }
    }
}

#[test]
fn closing_an_image_returns_to_the_shelf_where_it_was_scrolled() {
    for size in [PHONE, WIDE] {
        let fake = Arc::new(Fake::console());
        super::super::thread::tests::with_files(&fake);
        fake.file(2, &png());
        serve_edited(&fake, |s| {
            s["items"][0]["file"] = json!({"name":"shot.png","kind":"png","size":40,
                "width":32,"height":24,"removed":false,"missing":false});
            let items = s["items"].as_array_mut().unwrap();
            for i in 0..30 {
                items.push(
                    json!({"id": 100 + i, "kind": "link", "ref": "https://example.com/",
                    "title": format!("Link {i}"), "by": "owner", "at": 0}),
                );
            }
        });
        let mut rt = shelf(&fake, size);
        let offset = |rt: &Runtime<State>| {
            rt.scroll_offset_f64("shelf-body")
                .expect("the shelf scrolls")
                .1
        };
        let [x, y, w, h] = crate::ui_tests::rect(&rt, "shelf-body");
        rt.wheel(x + w / 2.0, y + h / 2.0, -80.0);
        frames(&mut rt, 60);
        let at = offset(&rt);
        assert!(at > 20.0, "it scrolled: {at}");
        rt.click("shelf-row-4");
        until(&mut rt, |st| matches!(st.top(), Screen::Image(_)));
        frames(&mut rt, 30);
        rt.update(|st, _| crate::ui::back(st));
        until(&mut rt, |st| matches!(st.top(), Screen::Shelf(_)));
        frames(&mut rt, 30);
        let now = offset(&rt);
        assert!(
            (now - at).abs() < 1.0,
            "{size:?}: where it was: {now}, not {at}"
        );
    }
}

#[test]
fn a_ticket_row_under_900_opens_its_page() {
    let fake = Arc::new(Fake::console());
    let mut rt = shelf(&fake, PHONE);
    rt.click("shelf-row-6");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Ticket(t) if t.id == "t-42" && !t.card()),
    );
}

#[test]
fn every_row_says_who_added_it_and_when_a_ticket_after_its_state() {
    let fake = Arc::new(Fake::console());
    let rt = shelf(&fake, WIDE);
    let shown = texts(&rt);
    let ticket = shown
        .iter()
        .find(|t| t.starts_with("t-44 · running · mac"))
        .expect("t-44's line");
    assert!(ticket.contains("You"), "who added it: {ticket}");
    assert!(ticket.matches(" · ").count() >= 3, "and when: {ticket}");
    let done = shown
        .iter()
        .find(|t| t.starts_with("t-42 · done"))
        .expect("t-42's line");
    assert!(done.to_lowercase().contains("planner"), "{done}");
}

#[test]
fn an_older_read_landing_after_a_newer_one_is_dropped() {
    let fake = Arc::new(Fake::console());
    let mut rt = shelf(&fake, WIDE);
    let older = client::Shelf::default();
    let newer = client::Shelf {
        pinned: vec![
            serde_json::from_value(
                json!({"id": 9, "kind": "link", "ref": "https://e.test/", "title": "T",
                "by": "owner", "at": 0, "pinned_by": "owner"}),
            )
            .unwrap(),
        ],
        ..Default::default()
    };
    rt.update(move |st, _| {
        let at = st
            .screens
            .iter()
            .find(|(_, s)| matches!(s, Screen::Shelf(_)))
            .unwrap()
            .0;
        // Two reads are asked for; the newer answers first, then the older.
        let (_, _, first) = begin(st, at).unwrap();
        let (_, _, second) = begin(st, at).unwrap();
        land(st, at, second, Ok(newer.clone()));
        land(st, at, first, Ok(older.clone()));
    });
    assert!(
        read(&mut rt, |st| sections(st)
            == Some([vec![9], vec![], vec![]])),
        "the newer read stands"
    );
}

#[test]
fn a_yard_link_opens_in_the_app() {
    let fake = Arc::new(Fake::console());
    serve_edited(&fake, |s| s["pinned"][0]["ref"] = json!("yard-ticket:t-44"));
    let mut rt = shelf(&fake, WIDE);
    rt.click("shelf-row-7");
    until(&mut rt, |st| {
        st.open()
            .any(|screen| matches!(screen, Screen::Ticket(t) if t.id == "t-44"))
    });
    assert!(rt.take_url_requests().is_empty());
}

#[test]
fn a_file_row_and_a_link_row_open_their_address() {
    let fake = Arc::new(Fake::console());
    let mut rt = shelf(&fake, WIDE);
    rt.click("shelf-row-4");
    assert_eq!(rt.take_url_requests(), [files::viewer(KEPT, 2)]);
    rt.click("shelf-row-7");
    assert_eq!(
        rt.take_url_requests(),
        ["https://example.com/passkeys/rollout"]
    );
}

#[test]
fn links_are_found_in_order_outside_code_and_keep_balanced_parentheses() {
    let got = links(
        "[guide](https://example.test/a_(b)) and https://example.test/plain, then `https://in.code/x`",
    );
    assert_eq!(
        got,
        [
            ("https://example.test/a_(b)".to_owned(), "guide".to_owned()),
            (
                "https://example.test/plain".to_owned(),
                "example.test/plain".to_owned()
            ),
        ]
    );
    assert_eq!(
        links("```\nhttps://fenced.test/x\n```\n(see https://example.test/y)"),
        [(
            "https://example.test/y".to_owned(),
            "example.test/y".to_owned()
        )]
    );
    assert_eq!(
        links(
            "~~~\nhttps://tilde.test/x\n~~~\n\n  ```\n  https://indented.test/x\n  ```\n\n    https://fourspace.test/x\n\nhttps://after.test/y"
        ),
        [("https://after.test/y".to_owned(), "after.test/y".to_owned())]
    );
    assert_eq!(
        links("[guide](<https://example.test/guide>) and <https://example.test/auto>"),
        [
            ("https://example.test/guide".to_owned(), "guide".to_owned()),
            (
                "https://example.test/auto".to_owned(),
                "example.test/auto".to_owned()
            ),
        ]
    );
    assert_eq!(
        links("At https://example.com/a/b."),
        [(
            "https://example.com/a/b".to_owned(),
            "example.com/a/b".to_owned()
        )]
    );
    assert!(links("No link here").is_empty());
}

#[test]
fn a_post_with_two_links_asks_which_one_to_put() {
    let fake = Arc::new(Fake::console());
    let mut thread: Value =
        serde_json::from_str(crate::fixtures::thread::serve("/api/topics/90").unwrap()).unwrap();
    for p in thread["posts"].as_array_mut().unwrap() {
        if p["id"] == 91 {
            p["text"] = "First [one](https://example.com/one) and second [two](https://example.com/two_(x)).".into();
        }
    }
    fake.serve("/api/topics/90", thread.to_string());
    let mut rt = crate::ui::thread::tests::opened(&fake, WIDE, 90);
    let [x, y, w, h] = crate::ui_tests::rect(&rt, "acts-91");
    rt.secondary_down(x + w / 2.0, y + h / 2.0);
    rt.secondary_up(x + w / 2.0, y + h / 2.0);
    frames(&mut rt, 2);
    rt.click("menu-shelf");
    frames(&mut rt, 2);
    assert!(
        has(&rt, "shelf-link-0") && has(&rt, "shelf-link-1"),
        "{:?}",
        texts(&rt)
    );
    rt.click("shelf-link-1");
    frames(&mut rt, 2);
    rt.click("shelf-to-general");
    assert_eq!(
        wrote(&mut rt, &fake, "/api/general/shelf"),
        [(
            Method::Json,
            json!({"url": "https://example.com/two_(x)", "title": "two"})
        )]
    );
}

#[test]
fn the_ticket_page_lists_its_shelves_and_reads_them_again_after_a_put() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(200, r#"{"ok": true, "text": "Done."}"#);
    let detail = |shelves: Value| {
        let mut d: Value =
            serde_json::from_str(crate::fixtures::tickets::serve("/api/tickets/t-44").unwrap())
                .unwrap();
        d["shelves"] = shelves;
        d.to_string()
    };
    fake.serve(
        "/api/tickets/t-44",
        detail(json!([{"work": "identities", "title": "Identities"}])),
    );
    let mut rt = runtime(&fake, kept(KEPT), WIDE);
    rt.update(|st, _| super::super::home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(|st, _| super::super::ticket::open(st, "t-44".into()));
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Ticket(t) if !matches!(t.read, super::super::ticket::Read::Loading)),
    );
    frames(&mut rt, 2);
    assert!(
        texts(&rt).contains(&"On the shelf".to_owned()),
        "{:?}",
        texts(&rt)
    );
    assert!(has(&rt, "ticket-shelf-identities") && !has(&rt, "ticket-shelf-general"));

    fake.serve(
        "/api/tickets/t-44",
        detail(json!([{"work": "identities", "title": "Identities"}, {"work": null, "title": "General"}])),
    );
    rt.click("ticket-put-shelf");
    frames(&mut rt, 2);
    rt.click("shelf-to-general");
    wrote(&mut rt, &fake, "/api/general/shelf");
    for _ in 0..600 {
        if has(&rt, "ticket-shelf-general") {
            break;
        }
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(
        has(&rt, "ticket-shelf-general"),
        "the page is read again after the put"
    );
}

#[test]
fn an_unbroken_name_on_a_wide_window_leaves_the_counts_and_the_controls_whole() {
    let fake = Arc::new(Fake::console());
    let mut rt = identities(&fake, (1200.0, 800.0));
    rename(&mut rt, "identities");
    frames(&mut rt, 2);
    let one_line = crate::ui_tests::rect(&rt, "channel-name")[3];
    // Unbroken names: no space to wrap at, so the word breaks inside itself (D-1506-1).
    let word = |n: usize| "abcdefghij".repeat(n / 10);
    for n in [120, 200] {
        rename(&mut rt, &word(n));
        frames(&mut rt, 2);
        let at = format!("with a {n}-character name");
        let [nx, _, nw, nh] = crate::ui_tests::rect(&rt, "channel-name");
        assert!(has(&rt, "channel-counts"), "the counts are on screen {at}");
        let [cx, _, _, _] = crate::ui_tests::rect(&rt, "channel-counts");
        assert!(
            nx + nw <= cx,
            "the name ends before the counts {at}: name ends {}, counts at {cx}",
            nx + nw
        );
        assert!(
            nh <= 2.0 * one_line + 2.0,
            "the name is two lines at most {at}: {nh} tall"
        );
        let name = crate::ui_tests::element(&rt, "channel-name").expect("the name is on screen");
        // The 200-character name cannot fit two lines beside the controls, so it is cut.
        // The 120-character one may or may not be, by the width left: only the cut's bounds are checked.
        if n == 200 {
            assert!(name.text_cut, "the name is cut with … {at}");
        }
        for key in ["channel-counts", "channel-shelf", "channel-more"] {
            let [x, y, w, h] = crate::ui_tests::rect(&rt, key);
            assert!(
                x >= 0.0 && x + w <= 1200.0,
                "{key} is whole in the window {at}: x {x}, w {w}"
            );
            assert!(
                y >= 0.0 && y + h <= 800.0,
                "{key} is whole in the window {at}: y {y}, h {h}"
            );
            assert!(w > 0.0 && h > 0.0, "{key} is drawn {at}");
        }
    }
}
