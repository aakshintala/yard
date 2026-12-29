//! Tables in a thread's post at phone and wide window sizes (app.md, Tables). The sentence
//! in a two-column table is post_actions' test, and Direct messages' are channel's.

use std::sync::Arc;

use rune::{ElementInfo, Runtime, TouchPhase};
use serde_json::json;

use crate::fixtures::Fake;
use crate::ui::State;
use crate::ui::thread::tests::opened;
use crate::ui_tests::{PHONE, WIDE, rect};

/// Three columns that cannot all take the library's floor on an iPhone, and can all take 80.
const THREE: &str = "| administration | authentication | configuration |\n|---|---|---|\n\
    | the administration of it | the authentication of it | the configuration of it |";

/// Six columns that do not fit an iPhone even at 80.
const SIX: &str = "| a administration | b administration | c administration | d administration \
    | e administration | f administration |\n|-|-|-|-|-|-|\n|1|2|3|4|5|6|";

/// A thread whose reply, post 602, is `text`.
fn thread(text: &str, size: (f32, f32)) -> Runtime<State> {
    let fake = Arc::new(Fake::console());
    let posts = json!({"id": 600, "title": "Table", "state": "open",
    "members": ["design", "owner"],
    "posts": [
        {"id": 601, "at": 1_796_209_800_000_i64, "sender": "owner", "kind": "note", "text": "Root"},
        {"id": 602, "at": 1_796_209_860_000_i64, "sender": "design", "kind": "reply", "text": text},
    ]});
    fake.serve("/api/topics/600", posts.to_string());
    opened(&fake, size, 600)
}

/// The element that draws exactly `words`.
#[track_caller]
fn words(rt: &Runtime<State>, words: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|e| e.text.as_deref() == Some(words))
        .map(|e| e.rect)
        .unwrap_or_else(|| panic!("no {words:?}"))
}

fn table(rt: &Runtime<State>) -> ElementInfo {
    rt.elements()
        .into_iter()
        .find(|e| e.role == "table")
        .expect("a table")
}

/// The widths of the header's cells.
fn columns(rt: &Runtime<State>) -> Vec<f32> {
    rt.elements()
        .into_iter()
        .filter(|e| e.role == "columnheader")
        .map(|e| e.rect[2])
        .collect()
}

/// Whether the table is no wider than the post's text, so there is nothing to scroll to.
fn fits(rt: &Runtime<State>) -> bool {
    table(rt).rect[2] <= rect(rt, "body-602")[2] + 0.5
}

#[test]
fn a_long_word_breaks_inside_its_cell_and_the_short_column_keeps_its_words() {
    let hash = "a1b2c3d4".repeat(12);
    let rt = thread(
        &format!("| Key | Value |\n|---|---|\n| hash | {hash} |"),
        PHONE,
    );
    let [bx, _, bw, _] = rect(&rt, "body-602");
    let [x, _, w, h] = words(&rt, &hash);
    let [_, _, _, line] = words(&rt, "hash");
    assert!(fits(&rt), "{:?}", table(&rt).rect);
    assert!(x + w <= bx + bw && h > line * 1.5, "{w} by {h} at {x}");
    assert_eq!(words(&rt, "Key")[3], line, "Key broke");
}

#[test]
fn columns_that_fit_at_the_library_floor_keep_a_word_over_80_points_whole() {
    let rt = thread(
        "| Step | What happens |\n|---|---|\n| administration | The deploy waits for the owner \
         to approve the change before it starts on the box. |",
        PHONE,
    );
    let [_, _, word, height] = words(&rt, "administration");
    let [_, _, _, line] = words(&rt, "Step");
    assert!(fits(&rt), "{:?}", table(&rt).rect);
    assert!(
        word > 80.0,
        "the word is no wider than the lower floor: {word}"
    );
    assert_eq!(height, line, "administration broke at {word}");
}

#[test]
fn columns_that_fit_only_at_the_lower_floor_do_not_scroll() {
    let rt = thread(THREE, PHONE);
    assert!(fits(&rt), "{:?}", table(&rt).rect);
    // Each under the library's 120 and its padding, none under 80 and its padding.
    let columns = columns(&rt);
    assert!(
        columns.len() == 3 && columns.iter().all(|w| (100.0..140.0).contains(w)),
        "{columns:?}"
    );
}

#[test]
fn a_table_with_too_many_columns_scrolls_to_its_last_one() {
    let mut rt = thread(SIX, PHONE);
    let [bx, _, bw, _] = rect(&rt, "body-602");
    assert!(!fits(&rt), "{:?}", table(&rt).rect);
    assert!(columns(&rt).iter().all(|w| *w >= 100.0));
    let [x, y, w, _] = words(&rt, "f administration");
    assert!(
        x > bx + bw,
        "the last column shows before a scroll: {x} {w}"
    );
    for swipe in 0..3 {
        let at = swipe as f64;
        rt.touch(1, TouchPhase::Started, bx + bw - 20.0, y + 8.0, at);
        for i in 1..=12 {
            let x = bx + bw - 20.0 - 22.0 * i as f32;
            rt.touch(1, TouchPhase::Moved, x, y + 8.0, at + 0.02 * i as f64);
            rt.frame(1.0 / 60.0);
        }
        rt.touch(1, TouchPhase::Ended, bx + bw - 284.0, y + 8.0, at + 0.3);
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
    }
    let [x, _, w, _] = words(&rt, "f administration");
    assert!(x >= bx && x + w <= bx + bw + 0.5, "{w} at {x}; body {bw}");
}

#[test]
fn larger_text_scrolls_sooner() {
    let mut rt = thread(THREE, PHONE);
    assert!(fits(&rt));
    rt.set_system_text_scale(1.5);
    for _ in 0..5 {
        rt.frame(1.0 / 60.0);
    }
    assert!(!fits(&rt), "{:?}", table(&rt).rect);
    let columns = columns(&rt);
    assert!(columns.iter().all(|w| *w >= 139.5), "{columns:?}");
}

#[test]
fn code_beside_a_table_still_scrolls_with_its_line_whole() {
    let line = "x".repeat(200);
    let sentence = "The deploy waits for the owner to approve the change before it starts.";
    let rt = thread(
        &format!("| Step | What |\n|---|---|\n| Wait | {sentence} |\n\n```\n{line}\n```"),
        PHONE,
    );
    let [_, _, bw, _] = rect(&rt, "body-602");
    assert!(fits(&rt), "{:?}", table(&rt).rect);
    assert!(words(&rt, sentence)[3] > words(&rt, "Wait")[3] * 1.5);
    let [_, _, w, h] = words(&rt, &line);
    assert!(w > bw && h < words(&rt, "Wait")[3] * 1.5, "{w} by {h}");
}

#[test]
fn wide_table_wraps_long_sentence_to_fit_post() {
    let sentence = "The deploy waits for the owner to approve the change before it starts on \
                    the box, and then it waits for the checks to pass on the exact commit.";
    let rt = thread(
        &format!("| Step | What happens |\n|---|---|\n| Wait | {sentence} |"),
        WIDE,
    );
    assert!(
        fits(&rt),
        "table {:?}, body {:?}",
        table(&rt).rect,
        rect(&rt, "body-602")
    );
    assert!(words(&rt, sentence)[3] > words(&rt, "Wait")[3] * 1.5);
    assert_eq!(words(&rt, "Wait")[3], words(&rt, "Step")[3]);
}

#[test]
fn wide_short_table_keeps_natural_width_and_single_lines() {
    let rt = thread("| Key | Value |\n|---|---|\n| A | Yes |", WIDE);
    assert!(table(&rt).rect[2] < rect(&rt, "body-602")[2] - 50.0);
    assert_eq!(words(&rt, "Key")[3], words(&rt, "Yes")[3]);
    assert_eq!(words(&rt, "Value")[3], words(&rt, "A")[3]);
}

#[test]
fn wide_table_with_too_many_columns_scrolls_to_last() {
    let mut rt = thread(SIX, WIDE);
    let [bx, _, bw, _] = rect(&rt, "body-602");
    assert!(!fits(&rt), "{:?}", table(&rt).rect);
    assert!(columns(&rt).iter().all(|w| *w >= 100.0));
    let [x, y, _, _] = words(&rt, "f administration");
    assert!(x > bx + bw);
    for _ in 0..4 {
        rt.wheel_xy(bx + bw - 20.0, y + 8.0, -200.0, 0.0);
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
    }
    let [x, _, w, _] = words(&rt, "f administration");
    assert!(x >= bx && x + w <= bx + bw + 0.5, "{w} at {x}; body {bw}");
}

#[test]
fn wide_table_refits_when_window_narrows() {
    let sentence = "The deploy waits for the owner to approve the change before it starts on the box, and then it waits for the checks to pass on the exact commit.";
    let mut rt = thread(
        &format!("| Step | What happens |\n|---|---|\n| Wait | {sentence} |"),
        (1000.0, 800.0),
    );
    assert!(fits(&rt));
    let before = table(&rt).rect[2];
    rt.set_viewport((920.0, 800.0), 1.0);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert!(fits(&rt), "{:?}", table(&rt).rect);
    assert!(
        table(&rt).rect[2] < before - 10.0,
        "before {before}, after {:?}",
        table(&rt).rect
    );
    assert!(words(&rt, sentence)[3] > words(&rt, "Wait")[3] * 1.5);
}
