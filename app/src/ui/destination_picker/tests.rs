//! The destination picker as "Forward to", "Put on shelf" and "Which link?" draw it
//! (console-api.md, The destination picker), on the fixtures' nav, thread 90 and ticket t-44.

use std::sync::Arc;

use rune::{ElementInfo, Key, KeyEvent, Mods, Runtime, TouchPhase};
use serde_json::Value;

use super::*;
use crate::fixtures::Fake;
use crate::ui::Screen;
use crate::ui::channel::Place;
use crate::ui::thread::tests::opened;
use crate::ui_tests::{
    KEPT, PHONE, WIDE, compare, has, home_settled, kept, on_screen, press, read, rect, runtime,
    tap, texts, until,
};

/// The narrowest iPhone, and the height its keyboard takes.
const SMALL: (f32, f32) = (320.0, 568.0);
const KEYBOARD: f32 = 300.0;

/// Opens a picker. A test with several opens one at a time: their runtimes together overflow
/// its thread's stack.
type Open = fn(&Arc<Fake>) -> Runtime<State>;

/// The key of the focused element.
fn focused(rt: &Runtime<State>) -> Option<String> {
    on_screen(rt)
        .into_iter()
        .find(|e| e.focused)
        .and_then(|e| e.key)
}

/// Whether the focus is in the filter field.
fn in_field(rt: &Runtime<State>) -> bool {
    let [x, y, w, h] = rect(rt, "destination-filter");
    on_screen(rt).into_iter().any(|e| {
        let [ex, ey, ..] = e.rect;
        e.focused && ex >= x && ex < x + w && ey >= y && ey < y + h
    })
}

fn frames(rt: &mut Runtime<State>, n: usize) {
    for _ in 0..n {
        rt.frame(1.0 / 60.0);
    }
}

fn type_in(rt: &mut Runtime<State>, typed: &str) {
    for c in typed.chars() {
        press(rt, Key::Text(c.to_string()));
    }
    frames(rt, 2);
}

fn erase(rt: &mut Runtime<State>, n: usize) {
    for _ in 0..n {
        press(rt, Key::Backspace);
    }
    frames(rt, 2);
}

/// "Forward to" for thread 90's post 91; on the iPhone when `phone`.
fn forward_to(fake: &Arc<Fake>, size: (f32, f32), phone: bool) -> Runtime<State> {
    let mut rt = opened(fake, size, 90);
    rt.update(|st, _| st.device.phone = phone);
    frames(&mut rt, 2);
    let [x, y, w, h] = rect(&rt, "acts-91");
    if phone {
        rt.touch(1, TouchPhase::Started, x + w / 2.0, y + h / 2.0, 0.0);
        frames(&mut rt, 45);
        rt.touch(1, TouchPhase::Ended, x + w / 2.0, y + h / 2.0, 0.8);
        frames(&mut rt, 2);
        tap(&mut rt, "menu-forward");
    } else {
        rt.pointer_move(x + w / 2.0, y + h / 2.0);
        frames(&mut rt, 2);
        tap(&mut rt, "acts-91-forward");
    }
    frames(&mut rt, 4);
    rt
}

/// "Put on shelf" on ticket t-44's page.
fn put_ticket(fake: &Arc<Fake>, size: (f32, f32), phone: bool) -> Runtime<State> {
    fake.answer_writes(200, r#"{"ok": true, "text": "Done."}"#);
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| st.device.phone = phone);
    rt.update(|st, _| crate::ui::home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(|st, _| crate::ui::ticket::open(st, "t-44".into()));
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Ticket(t) if !matches!(t.read, crate::ui::ticket::Read::Loading)),
    );
    frames(&mut rt, 2);
    tap(&mut rt, "ticket-put-shelf");
    frames(&mut rt, 4);
    rt
}

/// "Which link?" for a post with two links.
fn which_link(fake: &Arc<Fake>) -> Runtime<State> {
    let mut thread: Value =
        serde_json::from_str(crate::fixtures::thread::serve("/api/topics/90").unwrap()).unwrap();
    for p in thread["posts"].as_array_mut().unwrap() {
        if p["id"] == 91 {
            p["text"] =
                "[Rollout](https://example.com/plan) and [Numbers](https://example.org/sheet)."
                    .into();
        }
    }
    fake.serve("/api/topics/90", thread.to_string());
    let mut rt = opened(fake, WIDE, 90);
    let [x, y, w, h] = rect(&rt, "acts-91");
    rt.secondary_down(x + w / 2.0, y + h / 2.0);
    rt.secondary_up(x + w / 2.0, y + h / 2.0);
    frames(&mut rt, 2);
    tap(&mut rt, "menu-shelf");
    frames(&mut rt, 4);
    rt
}

/// The list's rows, top to bottom: key, accessible name and rect.
fn rows(rt: &Runtime<State>, list: &str) -> Vec<(String, String, [f32; 4])> {
    let [x, _, w, _] = rect(rt, list);
    on_screen(rt)
        .into_iter()
        .skip_while(|e| e.key.as_deref() != Some(list))
        .filter(|e| e.role == "button" && e.rect[0] == x && e.rect[2] == w)
        .filter_map(|e| Some((e.key?, e.accessible_name?, e.rect)))
        .collect()
}

fn names(rt: &Runtime<State>, list: &str) -> Vec<String> {
    rows(rt, list)
        .into_iter()
        .map(|(_, name, _)| name)
        .collect()
}

/// The texts drawn inside the list, with their places.
fn in_list(rt: &Runtime<State>, list: &str) -> Vec<(String, [f32; 4])> {
    let [x, y, w, h] = rect(rt, list);
    // Searched from the list on: the screen behind the panel holds some of the same texts.
    on_screen(rt)
        .into_iter()
        .skip_while(|e| e.key.as_deref() != Some(list))
        .filter(|e| {
            let [ex, ey, ..] = e.rect;
            ex >= x && ex < x + w && ey >= y && ey < y + h
        })
        .filter_map(|e| Some((e.text?, e.rect)))
        .collect()
}

fn headings(rt: &Runtime<State>, list: &str) -> Vec<String> {
    in_list(rt, list)
        .into_iter()
        .map(|(t, _)| t)
        .filter(|t| t == "Channels" || t == "Direct")
        .collect()
}

fn marked(rt: &mut Runtime<State>) -> Option<String> {
    read(rt, |st| st.destination.marked.clone())
}

fn box_text(rt: &mut Runtime<State>) -> Option<String> {
    read(rt, |st| {
        st.screens.iter().find_map(|(_, s)| match s {
            Screen::Channel(c) => Some(c.draft.edit.text.clone()),
            _ => None,
        })
    })
}

fn put_to(fake: &Fake, rt: &mut Runtime<State>) -> Vec<String> {
    for _ in 0..600 {
        let found: Vec<String> = fake
            .written()
            .into_iter()
            .filter(|(_, url, _)| url.ends_with("/shelf"))
            .map(|(_, url, _)| url)
            .collect();
        if !found.is_empty() {
            return found;
        }
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("nothing was put: {:?}", fake.written());
}

#[test]
fn forward_to_groups_its_rows_with_the_left_column_s_marks_and_names() {
    let fake = Arc::new(Fake::console());
    let mut rt = forward_to(&fake, (1100.0, 1200.0), false);
    assert_eq!(headings(&rt, "forward-list"), ["Channels", "Direct"]);
    let rows = rows(&rt, "forward-list");
    let drawn = in_list(&rt, "forward-list");
    let icons: Vec<[f32; 4]> = on_screen(&rt)
        .into_iter()
        .filter(|e| e.role == "icon")
        .map(|e| e.rect)
        .collect();
    // Points of the sign's 24-unit view with ink and without: General's hash, a piece of work's
    // diamond and a stream's two waves.
    type Points = [(f32, f32)];
    let hash: (&Points, &Points) = (
        &[(12.0, 9.0), (12.0, 15.0), (9.0, 12.0), (15.0, 12.0)],
        &[(12.0, 12.0), (12.0, 3.0)],
    );
    let diamond: (&Points, &Points) = (
        &[(7.5, 7.5), (16.5, 7.5), (16.5, 16.5), (7.5, 16.5)],
        &[(12.0, 12.0), (12.0, 9.0), (12.0, 15.0)],
    );
    let waves: (&Points, &Points) = (
        &[(7.5, 6.75), (16.5, 11.25), (7.5, 13.75), (16.5, 18.25)],
        &[(12.0, 12.5), (12.0, 3.0), (12.0, 21.0)],
    );
    let mut signs = Vec::new();
    for (name, shape) in [
        ("General", hash),
        ("Identities", diamond),
        ("Flaky tests", waves),
    ] {
        let (_, _, [x, y, _, h]) = rows.iter().find(|r| r.1 == name).expect(name);
        let at = |words: &str| {
            drawn
                .iter()
                .find(|(t, r)| t == words && r[1] >= *y && r[1] < y + h)
                .unwrap_or_else(|| panic!("{words} in the row of {name}: {drawn:?}"))
                .1[0]
        };
        let signed = |r: &[f32; 4]| r[0] >= *x && r[0] < x + 48.0 && r[1] >= *y && r[1] < y + h;
        let sign = icons.iter().find(|r| signed(r)).expect("a drawn sign");
        signs.push((name, *sign, shape));
        assert!(sign[0] < at(name), "{name}: the sign is at the row's left");
        assert_eq!(at(name), x + 48.0, "{name}: the name follows it");
    }
    // A role has its mark before its name, at the same places.
    let (_, _, [x, y, _, h]) = rows.iter().find(|r| r.1 == "Coordinator").unwrap();
    let label = drawn
        .iter()
        .find(|(t, r)| t == "Coordinator" && r[1] >= *y && r[1] < y + h)
        .unwrap();
    assert_eq!(label.1[0], x + 48.0);
    for (name, sign, (inked, bare)) in signs {
        crate::ui::icons::assert_shape(&mut rt, sign, &format!("{name}'s sign"), inked, bare);
    }
}

#[test]
fn put_on_shelf_lists_left_aligned_channels_then_direct_conversations() {
    let fake = Arc::new(Fake::console());
    let rt = put_ticket(&fake, WIDE, false);
    assert!(has(&rt, "shelf-put-dialog"));
    assert_eq!(headings(&rt, "shelf-to"), ["Channels", "Direct"]);
    let drawn = in_list(&rt, "shelf-to");
    for (_, name, [x, y, _, h]) in rows(&rt, "shelf-to") {
        let label = drawn
            .iter()
            .find(|(t, r)| *t == name && r[1] >= y && r[1] < y + h)
            .unwrap_or_else(|| panic!("{name}: {drawn:?}"));
        assert_eq!(label.1[0], x + 48.0, "{name}");
    }
    let names = names(&rt, "shelf-to");
    assert!(
        ["General", "Identities", "Flaky tests", "Flywheel"]
            .iter()
            .all(|n| names.iter().any(|m| m == n)),
        "{names:?}"
    );
}

#[test]
fn the_field_has_its_name_and_the_rows_are_buttons() {
    let fake = Arc::new(Fake::console());
    let cases: [(Open, &str, &str); 3] = [
        (
            |f| forward_to(f, WIDE, false),
            "forward-list",
            "Filter destinations",
        ),
        (
            |f| put_ticket(f, WIDE, false),
            "shelf-to",
            "Filter destinations",
        ),
        (which_link, "shelf-to", "Filter links"),
    ];
    for (open, list, field) in cases {
        let rt = open(&fake);
        let input = on_screen(&rt)
            .into_iter()
            .skip_while(|e| e.key.as_deref() != Some("destination-filter"))
            .find(|e| e.key.as_deref() == Some("input"))
            .expect("the field's input");
        assert_eq!(input.role, "textbox");
        assert_eq!(input.accessible_name.as_deref(), Some(field));
        assert!(!rows(&rt, list).is_empty());
    }
}

#[test]
fn title_and_close_a_full_width_hairline_the_field_then_the_list_which_alone_scrolls() {
    let fake = Arc::new(Fake::console());
    let cases: [(Open, &str, &str, &str); 2] = [
        (
            |f| forward_to(f, SMALL, true),
            "Forward to",
            "forward-picker-dialog",
            "forward-list",
        ),
        (
            |f| put_ticket(f, SMALL, true),
            "Put on shelf",
            "shelf-put-dialog",
            "shelf-to",
        ),
    ];
    for (open, title, dialog, list) in cases {
        let mut rt = open(&fake);
        rt.set_keyboard_inset(KEYBOARD);
        frames(&mut rt, 4);
        let [panel_x, panel_y, panel_w, panel_h] = rect(&rt, dialog);
        assert!(
            panel_y >= 0.0 && panel_y + panel_h <= SMALL.1 - KEYBOARD,
            "{title}: the panel is above the keyboard: {panel_y} + {panel_h}"
        );
        // The panel and what is in it: the last drawn, over the screen.
        let elements: Vec<ElementInfo> = on_screen(&rt)
            .into_iter()
            .skip_while(|e| e.key.as_deref() != Some(dialog))
            .collect();
        let heading = elements
            .iter()
            .find(|e| e.text.as_deref() == Some(title) && e.rect[1] >= panel_y)
            .expect(title)
            .rect;
        let close = elements
            .iter()
            .find(|e| {
                e.role == "button"
                    && e.rect[0] > panel_x + panel_w / 2.0
                    && e.rect[1] >= panel_y
                    && e.rect[1] < heading[1] + heading[3]
            })
            .expect("a close button beside the title")
            .rect;
        let line = elements
            .iter()
            .find(|e| e.rect[3] == 1.0 && e.rect[0] == panel_x && e.rect[2] == panel_w)
            .expect("a hairline across the panel")
            .rect;
        let field = rect(&rt, "destination-filter");
        assert!(
            heading[1] + heading[3] <= line[1] && line[1] < field[1],
            "{title}"
        );
        let before = rows(&rt, list);
        let top = before[0].2[1];
        assert!(
            field[1] + field[3] <= top,
            "{title}: the list is under the field"
        );

        rt.wheel(panel_x + panel_w / 2.0, top + 10.0, -200.0);
        frames(&mut rt, 30);
        let after = rows(&rt, list);
        assert!(
            after
                .iter()
                .find(|r| r.0 == before[0].0)
                .is_none_or(|r| r.2[1] < top),
            "{title}: the list scrolls"
        );
        let after_elements = on_screen(&rt);
        for (what, rect) in [("title", heading), ("close", close)] {
            assert!(
                after_elements.iter().any(|e| e.rect == rect),
                "{title}: the {what} stays put"
            );
        }
        assert_eq!(
            rect(&rt, "destination-filter"),
            field,
            "{title}: the field stays put"
        );
    }
}

#[test]
fn typing_filters_by_any_part_of_the_name_and_the_panel_keeps_its_height() {
    let fake = Arc::new(Fake::console());
    let mut rt = forward_to(&fake, WIDE, false);
    let height = rect(&rt, "forward-picker-dialog")[3];
    type_in(&mut rt, "#AKY");
    assert_eq!(names(&rt, "forward-list"), ["Flaky tests"]);
    assert_eq!(headings(&rt, "forward-list"), ["Channels"]);
    assert_eq!(rect(&rt, "forward-picker-dialog")[3], height);
    compare(&mut rt, "forward-picker-filtered");
    erase(&mut rt, 4);
    type_in(&mut rt, "coord");
    assert_eq!(names(&rt, "forward-list"), ["Coordinator"]);
    assert_eq!(headings(&rt, "forward-list"), ["Direct"]);
    type_in(&mut rt, "zzz");
    assert!(names(&rt, "forward-list").is_empty());
    assert!(headings(&rt, "forward-list").is_empty());
    assert!(texts(&rt).contains(&"Nothing matches".to_owned()));
    assert_eq!(rect(&rt, "forward-picker-dialog")[3], height);

    let fake = Arc::new(Fake::console());
    let mut rt = put_ticket(&fake, WIDE, false);
    let height = rect(&rt, "shelf-put-dialog")[3];
    type_in(&mut rt, "#dentit");
    assert_eq!(names(&rt, "shelf-to"), ["Identities"]);
    assert_eq!(rect(&rt, "shelf-put-dialog")[3], height);
    type_in(&mut rt, "zzz");
    assert!(names(&rt, "shelf-to").is_empty());
    assert!(texts(&rt).contains(&"Nothing matches".to_owned()));
    assert_eq!(rect(&rt, "shelf-put-dialog")[3], height);
}

#[test]
fn which_link_matches_the_title_and_the_address_with_no_heading() {
    let fake = Arc::new(Fake::console());
    let mut rt = which_link(&fake);
    assert_eq!(rows(&rt, "shelf-to").len(), 2);
    assert!(headings(&rt, "shelf-to").is_empty());
    compare(&mut rt, "shelf-which-link");
    type_in(&mut rt, "numb");
    assert_eq!(rows(&rt, "shelf-to")[0].0, "shelf-link-1");
    assert_eq!(rows(&rt, "shelf-to").len(), 1);
    erase(&mut rt, 4);
    type_in(&mut rt, "com/plan");
    assert_eq!(rows(&rt, "shelf-to")[0].0, "shelf-link-0");
    // Return takes the match and moves on to the channels, with nothing typed.
    press(&mut rt, Key::Enter);
    frames(&mut rt, 4);
    assert!(has(&rt, "shelf-to-general"), "{:?}", texts(&rt));
    assert!(read(&mut rt, |st| st.destination.filter.text.is_empty()));
    assert!(in_field(&rt), "{:?}", focused(&rt));
}

#[test]
fn the_field_takes_the_focus_on_opening_except_on_the_iphone() {
    let fake = Arc::new(Fake::console());
    let cases: [(Open, bool); 4] = [
        (|f| forward_to(f, WIDE, false), false),
        (|f| put_ticket(f, WIDE, false), false),
        (|f| forward_to(f, PHONE, true), true),
        (|f| put_ticket(f, PHONE, true), true),
    ];
    for (open, phone) in cases {
        let rt = open(&fake);
        assert!(has(&rt, "destination-filter"));
        assert_eq!(in_field(&rt), !phone, "phone {phone}: {:?}", focused(&rt));
    }
}

#[test]
fn up_and_down_mark_a_row_return_picks_it_and_escape_closes() {
    let fake = Arc::new(Fake::console());
    let mut rt = forward_to(&fake, WIDE, false);
    assert_eq!(marked(&mut rt), None);
    press(&mut rt, Key::Down);
    assert_eq!(marked(&mut rt).as_deref(), Some("forward-general"));
    press(&mut rt, Key::Down);
    press(&mut rt, Key::Down);
    press(&mut rt, Key::Up);
    assert_eq!(
        marked(&mut rt),
        Some(rows(&rt, "forward-list")[1].0.clone())
    );
    press(&mut rt, Key::Up);
    press(&mut rt, Key::Up);
    assert_eq!(marked(&mut rt), None);
    press(&mut rt, Key::Escape);
    frames(&mut rt, 4);
    assert!(!has(&rt, "forward-picker-dialog"));
    assert!(
        has(&rt, "acts-91"),
        "Escape closes the picker and leaves the thread"
    );

    // Return with nothing marked takes the first match.
    let mut rt = forward_to(&fake, WIDE, false);
    type_in(&mut rt, "identities");
    press(&mut rt, Key::Enter);
    frames(&mut rt, 4);
    assert!(!has(&rt, "forward-picker-dialog"));
    assert!(box_text(&mut rt).unwrap().contains("Forwarded from"));
    assert!(
        has(&rt, "channel-shelf"),
        "identities is open: {:?}",
        texts(&rt)
    );

    // Return takes the marked row.
    let fake = Arc::new(Fake::console());
    let mut rt = forward_to(&fake, WIDE, false);
    press(&mut rt, Key::Down);
    press(&mut rt, Key::Down);
    let second = rows(&rt, "forward-list")[1].0.clone();
    assert_eq!(marked(&mut rt), Some(second.clone()));
    press(&mut rt, Key::Enter);
    frames(&mut rt, 4);
    let slug = second.strip_prefix("forward-c-").unwrap();
    assert!(has(&rt, &format!("channel-{slug}")), "{:?}", texts(&rt));
    assert!(box_text(&mut rt).unwrap().contains("Forwarded from"));

    let fake = Arc::new(Fake::console());
    let mut rt = put_ticket(&fake, WIDE, false);
    press(&mut rt, Key::Down);
    press(&mut rt, Key::Down);
    let second = rows(&rt, "shelf-to")[1].0.clone();
    assert_eq!(marked(&mut rt), Some(second.clone()));
    press(&mut rt, Key::Enter);
    let slug = second.strip_prefix("shelf-to-").unwrap();
    assert_eq!(
        put_to(&fake, &mut rt),
        [format!("{KEPT}/api/works/{slug}/shelf")]
    );

    // Return with nothing marked takes the first match, which is not the first row.
    let fake = Arc::new(Fake::console());
    let mut rt = put_ticket(&fake, WIDE, false);
    let (second, name, _) = rows(&rt, "shelf-to")[1].clone();
    type_in(&mut rt, &name);
    assert_eq!(rows(&rt, "shelf-to")[0].0, second);
    assert_eq!(marked(&mut rt), None);
    press(&mut rt, Key::Enter);
    let slug = second.strip_prefix("shelf-to-").unwrap();
    assert_eq!(
        put_to(&fake, &mut rt),
        [format!("{KEPT}/api/works/{slug}/shelf")]
    );

    let fake = Arc::new(Fake::console());
    let mut rt = put_ticket(&fake, WIDE, false);
    press(&mut rt, Key::Escape);
    frames(&mut rt, 4);
    assert!(!has(&rt, "shelf-put-dialog"));
    assert!(has(&rt, "ticket-put-shelf"), "the ticket page stays");
}

#[test]
fn a_put_on_shelf_row_shows_hover_press_and_keyboard_focus() {
    let fake = Arc::new(Fake::console());
    let mut rt = put_ticket(&fake, WIDE, false);
    let row = rows(&rt, "shelf-to")[0].0.clone();
    for _ in 0..30 {
        if focused(&rt).as_ref() == Some(&row) {
            break;
        }
        press(&mut rt, Key::Tab);
    }
    assert_eq!(focused(&rt), Some(row.clone()), "Tab reaches the rows");

    let [x, y, w, h] = rect(&rt, &row);
    let sample = |rt: &mut Runtime<State>| {
        let (width, _, pixels) = rt
            .capture_subtree_pixels("kit-root")
            .unwrap()
            .to_rgba()
            .unwrap();
        let scale = width as f32 / rect(rt, "kit-root")[2];
        let line = ((y + h / 2.0) * scale) as usize;
        let column = ((x + w - 12.0) * scale) as usize;
        let at = (line * width as usize + column) * 4;
        pixels[at..at + 4].to_vec()
    };
    rt.pointer_move(0.0, 0.0);
    frames(&mut rt, 10);
    let idle = sample(&mut rt);
    rt.pointer_move(x + w - 12.0, y + h / 2.0);
    frames(&mut rt, 10);
    let hovered = sample(&mut rt);
    rt.pointer_down(x + w - 12.0, y + h / 2.0);
    frames(&mut rt, 10);
    let pressed = sample(&mut rt);
    assert!(
        idle != hovered && hovered != pressed,
        "{idle:?} {hovered:?} {pressed:?}"
    );
}

/// The pixels of the four sides of the row `key`, at the outer edge of where its focus ring is
/// drawn, just inside the row: top, foot, left and right.
fn ring_of(rt: &mut Runtime<State>, key: &str) -> [Vec<u8>; 4] {
    frames(rt, 30);
    let (width, _, pixels) = rt
        .capture_subtree_pixels("kit-root")
        .unwrap()
        .to_rgba()
        .unwrap();
    let scale = width as f32 / rect(rt, "kit-root")[2];
    let [x, y, w, h] = rect(rt, key);
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    [
        (cx, y + 0.5),
        (cx, y + h - 0.5),
        (x + 0.5, cy),
        (x + w - 0.5, cy),
    ]
    .map(|(x, y)| {
        let at = ((y * scale) as usize * width as usize + (x * scale) as usize) * 4;
        pixels[at..at + 4].to_vec()
    })
}

#[test]
fn a_row_with_keyboard_focus_shows_its_whole_ring_in_both_pickers() {
    type Sized = fn(&Arc<Fake>, (f32, f32)) -> Runtime<State>;
    // Each with a window so short that its list scrolls.
    let pickers: [(Sized, &str, f32); 2] = [
        (|f, size| forward_to(f, size, false), "forward-list", 500.0),
        (|f, size| put_ticket(f, size, false), "shelf-to", 300.0),
    ];
    for (open, list, short) in pickers {
        let all: Vec<String> = {
            let rt = open(&Arc::new(Fake::console()), (1100.0, 1200.0));
            rows(&rt, list).into_iter().map(|r| r.0).collect()
        };
        let fake = Arc::new(Fake::console());
        let mut rt = open(&fake, (1100.0, short));
        let top = rect(&rt, &all[0])[1];
        rt.pointer_move(0.0, 0.0);
        let idle = ring_of(&mut rt, &all[0]);
        for _ in 0..30 {
            if focused(&rt).as_ref() == Some(&all[0]) {
                break;
            }
            press(&mut rt, Key::Tab);
        }
        let ring = ring_of(&mut rt, &all[0])[0].clone();
        assert_ne!(idle[0], ring, "{list}");
        // Down the list and back up it, so each edge of the view is the one scrolled to.
        for (i, row) in all.iter().enumerate() {
            if i > 0 {
                press(&mut rt, Key::Tab);
            }
            assert_eq!(focused(&rt).as_ref(), Some(row), "Tab reaches the rows");
            let got = ring_of(&mut rt, row);
            assert!(got.iter().all(|p| *p == ring), "{list} {row}: {got:?}");
        }
        assert!(rect(&rt, &all[0])[1] < top, "{list} has scrolled");
        for row in all.iter().rev().skip(1) {
            rt.key(KeyEvent {
                key: Key::Tab,
                mods: Mods {
                    shift: true,
                    ..Mods::default()
                },
            });
            rt.frame(1.0 / 60.0);
            assert_eq!(focused(&rt).as_ref(), Some(row), "Shift-Tab goes back");
            let got = ring_of(&mut rt, row);
            assert!(got.iter().all(|p| *p == ring), "{list} {row}: {got:?}");
        }
    }
}

#[test]
fn a_nav_read_while_forward_to_is_open_keeps_the_marked_destination() {
    let fake = Arc::new(Fake::console());
    let mut rt = forward_to(&fake, (1100.0, 1200.0), false);
    let at = names(&rt, "forward-list")
        .iter()
        .position(|n| n == "Flywheel")
        .unwrap();
    for _ in 0..=at {
        press(&mut rt, Key::Down);
    }

    // A new channel moves every Direct row down one.
    let mut nav: Value =
        serde_json::from_str(crate::fixtures::nav::serve("/api/nav").unwrap()).unwrap();
    let mut new = nav["works"][0].clone();
    new["slug"] = "new".into();
    new["name"] = "New".into();
    nav["works"].as_array_mut().unwrap().insert(0, new);
    fake.serve("/api/nav", nav.to_string());
    rt.update(|st, _| crate::ui::home::refresh(st));
    until(&mut rt, |st| {
        crate::ui::home::nav_now(st).is_some_and(|n| n.works.iter().any(|w| w.slug == "new"))
    });
    frames(&mut rt, 2);
    assert!(names(&rt, "forward-list").contains(&"New".to_owned()));

    press(&mut rt, Key::Enter);
    frames(&mut rt, 4);
    let opened_at = read(&mut rt, |st| {
        st.screens.iter().find_map(|(_, s)| match s {
            Screen::Channel(c) => Some(c.place.clone()),
            _ => None,
        })
    });
    assert!(
        matches!(&opened_at, Some(Place::Role(role)) if role == "flywheel"),
        "the marked destination"
    );
}

#[test]
fn put_on_shelf_is_drawn_on_the_mac_and_the_iphone() {
    for (size, phone, drawing) in [
        (WIDE, false, "shelf-put-mac"),
        (PHONE, true, "shelf-put-phone"),
    ] {
        let fake = Arc::new(Fake::console());
        let mut rt = put_ticket(&fake, size, phone);
        rt.pointer_move(0.0, 0.0);
        frames(&mut rt, 10);
        compare(&mut rt, drawing);
    }
}

#[test]
fn typing_finds_a_role_by_letters_from_the_middle_of_a_word() {
    let fake = Arc::new(Fake::console());
    let mut rt = forward_to(&fake, WIDE, false);
    type_in(&mut rt, "dinat");
    assert!(
        names(&rt, "forward-list")
            .iter()
            .any(|n| n == "Coordinator")
    );
}
