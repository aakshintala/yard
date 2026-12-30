//! The question card's layout: a block for each option, its one control, the foot and a list
//! the role wrote. Edit it when how a card is laid out or pressed changes.

use super::*;
use crate::ui_tests::on_screen;

/// The accessible name of the element keyed `key`.
fn name_of(rt: &Runtime<State>, key: &str) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
        .and_then(|e| e.label)
}

/// Where the text `words` is drawn.
fn placed(rt: &Runtime<State>, words: &str) -> [f32; 4] {
    on_screen(rt)
        .into_iter()
        .find(|e| e.text.as_deref() == Some(words))
        .unwrap_or_else(|| panic!("{words:?} not in {:?}", texts(rt)))
        .rect
}

fn picked(rt: &mut Runtime<State>) -> Option<(u64, String)> {
    read(rt, |st| shown(st).unwrap().cards.pick.clone())
}

#[test]
fn a_picked_option_preserves_the_card_border() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, TALL, 10);
    let [x, y, _, h] = rect(&rt, "option-18-B");
    let pixel = |rt: &mut Runtime<State>| {
        let (w, _, rgba) = rt
            .capture_subtree_pixels("kit-root")
            .unwrap()
            .to_rgba()
            .unwrap();
        let index = (((y + h / 2.0) * 2.0) as u32 * w + (x * 2.0) as u32) as usize * 4;
        rgba[index..index + 3].to_vec()
    };
    let before = pixel(&mut rt);
    click(&mut rt, "pick-18-B");
    let after = pixel(&mut rt);
    assert_eq!(
        before, after,
        "picking the option must not paint over the border"
    );
}

#[test]
fn a_last_answered_option_keeps_the_border_and_rounded_corners() {
    for size in [TALL, (834.0, 2400.0), (MAC.0, 2400.0)] {
        let fake = Arc::new(Fake::console());
        serve(&fake, 10, |t| {
            answered_elsewhere(t);
            post(t, 900)["text"] = json!("B. Keep the touch for approvals and buttons only");
        });
        let mut rt = opened(&fake, size, 10);
        click(&mut rt, "unfold-18");
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        let [x, y, w, h] = rect(&rt, "question-18");
        let [_, oy, _, oh] = rect(&rt, "option-18-B");
        assert_eq!(oy + oh, y + h, "the chosen option is last");
        let (_, ay, _, ah) = {
            let [a, b, c, d] = rect(&rt, "option-18-A");
            (a, b, c, d)
        };
        let (width, _, rgba) = rt
            .capture_subtree_pixels("kit-root")
            .unwrap()
            .to_rgba()
            .unwrap();
        let pixel = |px: f32, py: f32| {
            let i = (((py * 2.0) as u32 * width + (px * 2.0) as u32) * 4) as usize;
            rgba[i..i + 3].to_vec()
        };
        for edge in [x, x + w - 0.5] {
            assert_eq!(
                pixel(edge, ay + ah / 2.0),
                pixel(edge, oy + oh / 2.0),
                "side border"
            );
        }
        assert_eq!(
            pixel(x, y + h - 0.5),
            pixel(x - 2.0, y + h - 0.5),
            "left corner"
        );
        assert_eq!(
            pixel(x + w - 0.5, y + h - 0.5),
            pixel(x + w + 2.0, y + h - 0.5),
            "right corner"
        );
    }
}

#[test]
fn a_second_press_on_an_option_clears_the_pick() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, TALL, 10);
    let name = name_of(&rt, "pick-18-B").unwrap();
    click(&mut rt, "pick-18-B");
    assert_eq!(picked(&mut rt), Some((18, "B".into())));
    assert_eq!(
        name_of(&rt, "pick-18-B").unwrap(),
        format!("{name}, chosen")
    );
    assert!(has(&rt, "send-answer-18"));
    click(&mut rt, "mark-18-B");
    assert_eq!(picked(&mut rt), None);
    assert_eq!(name_of(&rt, "pick-18-B").unwrap(), name);
    assert!(!has(&rt, "send-answer-18"));
    assert!(sent(&fake, "/answer").is_empty(), "a pick sends nothing");
}

#[test]
fn the_tag_says_which_role_recommends_the_option() {
    let fake = Arc::new(Fake::console());
    let rt = opened(&fake, TALL, 10);
    assert_eq!(
        name_of(&rt, "recommended-18").as_deref(),
        Some("Design recommends this")
    );
}

#[test]
fn on_iphone_an_options_press_and_send_answer_are_at_least_44pt_high() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    rt.update(|st, _| {
        cards(st, 10).unwrap().pick = Some((18, "B".into()));
    });
    rt.frame(1.0 / 60.0);
    for key in ["pick-18-A", "pick-18-B", "send-answer-18"] {
        assert!(rect(&rt, key)[3] >= 44.0, "{key}: {:?}", rect(&rt, key));
    }
}

/// Turns the thread's question 18 into one with a form card beside its options.
fn form_beside_options(t: &mut Value) {
    let p = post(t, 18);
    p["question"]["context"] = json!(["Where this stands."]);
    p["card"] = every_field();
    p["card_text"] = json!("Pick a window for the restart.");
}

#[test]
fn a_form_cards_options_have_no_mark_and_no_control() {
    // Open, answered by a button of the card, and answered by a reply that names an option.
    for (answered, by_button) in [(false, false), (true, true), (true, false)] {
        let fake = Arc::new(Fake::console());
        serve(&fake, 10, |t| {
            if answered {
                answered_elsewhere(t);
            }
            if by_button {
                let answer = post(t, 900);
                answer["text"] = json!("Schedule the window");
                answer["card_answer"] = json!({"source": "go", "values": {"why": "", "hours": 2,
                    "lanes": 3, "day": "2026-12-10", "warn": false, "host": "box", "hosts": []},
                    "changed": [], "signed": false});
            }
            form_beside_options(t);
        });
        let mut rt = opened(&fake, TALL, 10);
        let case = format!("answered {answered}, by a button {by_button}");
        assert_eq!(has(&rt, "pressed-18"), by_button, "{case}");
        let (w, _, rgba) = rt
            .capture_subtree_pixels("kit-root")
            .unwrap()
            .to_rgba()
            .unwrap();
        let colour = |x: f32, y: f32| {
            let (x, y) = ((x * 2.0) as u32, (y * 2.0) as u32);
            rgba[((y * w + x) * 4) as usize..][..3].to_vec()
        };
        // The card's text edge, and its background there.
        let [edge, above, ..] = placed(&rt, "Where this stands.");
        let ground = colour(edge - 8.0, above);
        for (key, label) in [
            (
                "A",
                "Keep it off, and use the console in a browser no agent drives",
            ),
            ("B", "Keep the touch for approvals and buttons only"),
        ] {
            let block = format!("option-18-{key}");
            assert!(has(&rt, &block), "{case}");
            assert!(!has(&rt, &format!("pick-18-{key}")), "{case}: a control");
            assert!(!has(&rt, &format!("mark-18-{key}")), "{case}: a mark");
            // No name for a screen reader says an option is chosen.
            let chosen = rt
                .elements()
                .into_iter()
                .filter_map(|e| e.label)
                .find(|l| l.ends_with(", chosen"));
            assert_eq!(chosen, None, "{case}");
            let tree = rt.accessibility_json().to_string();
            assert!(!tree.contains("Your answer"), "{case}");
            assert!(!has(&rt, "answered-18"), "{case}: who chose it");
            let [x, y, _, h] = rect(&rt, &block);
            assert_eq!(
                colour(x + 2.0, y + h / 2.0),
                ground,
                "{case}: {key} is picked"
            );
            // The name and its key: the name starts at the edge, the key beside it.
            let name = placed(&rt, label);
            assert_eq!(name[0], edge, "{case}: the name of {key}");
            let [x, y, ..] = placed(&rt, key);
            assert!(
                x >= name[0] + name[2] && y == name[1],
                "{case}: key {key} at {x},{y}, its name at {name:?}"
            );
        }
        // A reply that names an option chooses none, so it is read as its own post.
        assert_eq!(
            shows(&rt, "B. Only on the box"),
            answered && !by_button,
            "{case}"
        );
        assert!(has(&rt, "recommended-18"));
        assert_eq!(rect(&rt, "opt-18-A-0")[0], edge, "{case}: the explanation");
    }
}

#[test]
fn an_answered_card_unfolded_marks_the_chosen_option_with_no_control() {
    let fake = Arc::new(Fake::console());
    serve(&fake, 10, answered_elsewhere);
    let mut rt = opened(&fake, TALL, 10);
    click(&mut rt, "unfold-18");
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    assert!(has(&rt, "mark-18-A") && has(&rt, "mark-18-B"));
    assert!(!has(&rt, "pick-18-A") && !has(&rt, "pick-18-B"));
    assert!(!has(&rt, "send-answer-18") && !has(&rt, "add-note-18"));
    assert!(has(&rt, "answered-18"), "who chose it");
    let (w, _, rgba) = rt
        .capture_subtree_pixels("kit-root")
        .unwrap()
        .to_rgba()
        .unwrap();
    let colour = |x: f32, y: f32| {
        let (x, y) = ((x * 2.0) as u32, (y * 2.0) as u32);
        rgba[((y * w + x) * 4) as usize..][..3].to_vec()
    };
    // The answer names B. A mark's colours: the block beside it, between its edge and its
    // middle, and its middle.
    for (key, filled) in [("A", false), ("B", true)] {
        let [x, y, _, h] = rect(&rt, &format!("mark-18-{key}"));
        let middle = y + h / 2.0;
        let block = colour(rect(&rt, &format!("option-18-{key}"))[0] + 2.0, middle);
        let [inside, centre] = [4.0, 9.0].map(|dx| colour(x + dx, middle));
        if filled {
            assert_ne!(inside, block, "{key} is filled");
            assert_ne!(centre, inside, "{key} has its dot");
        } else {
            assert_eq!([inside, centre], [block.clone(), block], "{key} is hollow");
        }
    }
}

#[test]
fn an_old_question_shows_its_for_against_and_recommendation() {
    let fake = Arc::new(Fake::console());
    serve(&fake, 10, |t| {
        let q = &mut post(t, 18)["question"];
        q["recommendation"] = json!("Either will do.");
        for (i, o) in q["options"].as_array_mut().unwrap().iter_mut().enumerate() {
            o["recommended"] = json!(false);
            o["body"] = json!([]);
            o["for"] = json!([format!("Gain {i}.")]);
            o["against"] = json!([format!("Cost {i}.")]);
        }
    });
    let rt = opened(&fake, TALL, 10);
    for words in [
        "Gain 0.",
        "Cost 0.",
        "Gain 1.",
        "Cost 1.",
        "Either will do.",
    ] {
        assert!(shows(&rt, words), "{words}: {:?}", texts(&rt));
    }
    assert!(!has(&rt, "recommended-18"));
}

/// A list the role wrote: each marker starts at the card's text edge and is centred on its
/// item's first line at every text size, and a wrapped line starts where the first one does.
#[test]
fn a_lists_markers_stand_at_the_text_edge_on_their_items_first_line() {
    const LONG: &str = "A long item that the role wrote, which is long enough that it has to \
        wrap onto a second line and then a third on a phone.";
    for scale in [1.0, 1.35, 2.0, 3.0] {
        let fake = Arc::new(Fake::console());
        serve(&fake, 10, |t| {
            let q = &mut post(t, 18)["question"];
            q["context"] = json!(["Plain words.", format!("- {LONG}\n- ooo"), "1. ooo"]);
        });
        // Tall enough that the whole card stays in sight at the largest size.
        let mut rt = opened(&fake, (TALL.0, 3.0 * TALL.1), 10);
        rt.set_system_text_scale(scale);
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        let edge = placed(&rt, "Plain words.")[0];
        let items: Vec<[f32; 4]> = on_screen(&rt)
            .into_iter()
            .filter(|e| matches!(e.text.as_deref(), Some(LONG | "ooo")))
            .map(|e| e.rect)
            .collect();
        assert_eq!(items.len(), 3, "{scale}: {:?}", texts(&rt));
        let line = items[1][3];
        assert!(items[0][3] >= 2.0 * line, "{scale}: the long item wraps");
        assert_eq!(
            items[0][0], items[1][0],
            "{scale}: the list's items start together"
        );
        let (w, _, rgba) = rt
            .capture_subtree_pixels("kit-root")
            .unwrap()
            .to_rgba()
            .unwrap();
        for (i, item) in items.iter().enumerate() {
            // The ink left of the item's text, on its first line: its marker.
            let px = |v: f32| (v * 2.0).round() as u32;
            let at = |x: u32, y: u32| &rgba[((y * w + x) * 4) as usize..][..3];
            let bg = at(px(edge), px(item[1])).to_vec();
            let (mut left, mut top, mut bottom) = (u32::MAX, u32::MAX, 0);
            for y in px(item[1])..px(item[1] + line) {
                for x in px(edge)..px(item[0]) - 1 {
                    let apart = (0..3).map(|c| (at(x, y)[c] as i32 - bg[c] as i32).abs());
                    if apart.sum::<i32>() > 120 {
                        (left, top, bottom) = (left.min(x), top.min(y), bottom.max(y + 1));
                    }
                }
            }
            assert!(left != u32::MAX, "{scale}: item {i} has no marker");
            let from_edge = left as f32 / 2.0 - edge;
            // A digit's own side bearing grows with it; a dot has none.
            let slack = if i == 2 { 2.0 * scale } else { 1.0 + scale };
            assert!(
                (-0.5..=slack).contains(&from_edge),
                "{scale}: item {i} marker {from_edge}pt in from the edge"
            );
            let off = (top + bottom) as f32 / 4.0 - (item[1] + line / 2.0);
            assert!(
                off.abs() <= 1.5 * scale,
                "{scale}: item {i} marker {off}pt off the line's centre"
            );
        }
    }
}
