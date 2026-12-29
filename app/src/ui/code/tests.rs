//! The Copy button on code blocks (app.md, Code blocks): what a press copies and does, in a
//! thread, and in a channel entry whose root is cut.

use std::sync::Arc;

use rune::{ElementInfo, Key, Runtime, TouchPhase};
use serde_json::{Value, json};

use crate::fixtures::Fake;
use crate::ui::State;
use crate::ui::channel::tests::opened as channel_opened;
use crate::ui::thread::tests::opened;
use crate::ui_tests::{PHONE, WIDE, has, press, read, rect, until};

const EVAL: &str = "/api/topics?work=eval&state=any&order=started";

/// A thread whose reply, post 602, is `text`.
fn thread(text: &str, size: (f32, f32)) -> Runtime<State> {
    let fake = Arc::new(Fake::console());
    let posts = json!({"id": 600, "title": "Code", "state": "open",
    "members": ["design", "owner"],
    "posts": [
        {"id": 601, "at": 1_796_209_800_000_i64, "sender": "owner", "kind": "note", "text": "Root"},
        {"id": 602, "at": 1_796_209_860_000_i64, "sender": "design", "kind": "reply", "text": text},
    ]});
    fake.serve("/api/topics/600", posts.to_string());
    opened(&fake, size, 600)
}

/// The Copy buttons, from the top down.
fn buttons(rt: &Runtime<State>) -> Vec<ElementInfo> {
    let mut all: Vec<_> = rt
        .elements()
        .into_iter()
        .filter(|e| e.accessible_name.as_deref() == Some("Copy code"))
        .collect();
    all.sort_by(|a, b| a.rect[1].total_cmp(&b.rect[1]));
    all
}

fn frames(rt: &mut Runtime<State>, n: usize) {
    for _ in 0..n {
        rt.frame(1.0 / 60.0);
    }
}

#[track_caller]
fn click(rt: &mut Runtime<State>, button: usize) {
    let [x, y, w, h] = buttons(rt)[button].rect;
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    frames(rt, 3);
}

/// The pixels of button `n`, with the pointer away from it.
fn icon(rt: &mut Runtime<State>, n: usize) -> Vec<u8> {
    rt.pointer_move(0.0, 0.0);
    frames(rt, 10);
    let key = format!("copy-{n}");
    let drawn = rt.capture_subtree_pixels(&key).expect("a button");
    drawn.to_rgba().expect("its pixels").2
}

fn copied(rt: &mut Runtime<State>) -> Vec<String> {
    read(rt, |st| st.acts.copied.clone())
}

#[test]
fn each_block_copies_its_source_as_written() {
    let text = "Run `this`:\n\n```sh\nyard t-12 status\n```\n\n```rust\nfn main() {\n    go();\n}\n\n\n```\n\n\
        ```\nsame\n```\n\n```\nsame\n```\n\n- step\n\n  ```\n  in a list\n  ```\n\n> quoted\n>\n>     indented\n\n\
        ```DIFF\n-old\n+new\n```\n\n```\n```\n\n| a |\n|---|\n| 1 |";
    let mut rt = thread(text, (WIDE.0, 2000.0));
    let want = [
        "yard t-12 status",
        "fn main() {\n    go();\n}",
        "same",
        "same",
        "in a list",
        "indented",
        "-old\n+new",
    ];
    assert_eq!(
        buttons(&rt).len(),
        want.len(),
        "no more for empty, inline or table"
    );
    for i in 0..want.len() {
        click(&mut rt, i);
    }
    assert_eq!(copied(&mut rt), want);
}

#[test]
fn the_pressed_block_alone_shows_a_check_for_two_seconds() {
    for (size, least) in [(PHONE, 44.0), (WIDE, 24.0)] {
        let mut rt = thread("```\nsame\n```\n\n```\nsame\n```", size);
        let plain = rt.accessibility_json().to_string();
        assert!(!plain.contains("Copied"));
        for b in buttons(&rt) {
            assert!(b.rect[2] >= least && b.rect[3] >= least, "{:?}", b.rect);
            let [bx, _, bw, _] = rect(&rt, "body-602");
            assert!(b.rect[0] + b.rect[2] <= bx + bw + 0.5, "{:?}", b.rect);
        }
        let [copy, other] = [icon(&mut rt, 0), icon(&mut rt, 1)];
        click(&mut rt, 1);
        assert!(rt.accessibility_json().to_string().contains("Copied"));
        let check = icon(&mut rt, 1);
        assert!(check != other);
        assert!(icon(&mut rt, 0) == copy);
        frames(&mut rt, 30);
        click(&mut rt, 0);
        assert!(icon(&mut rt, 0) != copy);
        assert!(icon(&mut rt, 1) == check);
        frames(&mut rt, 50);
        assert!(icon(&mut rt, 0) != copy);
        assert!(icon(&mut rt, 1) == other);
        frames(&mut rt, 60);
        assert!(icon(&mut rt, 0) == copy);
    }
}

#[test]
fn the_keyboard_reaches_the_button() {
    let mut rt = thread("```\nby key\n```", PHONE);
    rt.set_full_keyboard_access(true);
    for _ in 0..60 {
        press(&mut rt, Key::Tab);
        frames(&mut rt, 1);
        if buttons(&rt).iter().any(|b| b.focused) {
            break;
        }
    }
    assert!(buttons(&rt)[0].focused);
    press(&mut rt, Key::Text(" ".into()));
    frames(&mut rt, 1);
    assert_eq!(copied(&mut rt), ["by key"]);
}

#[test]
fn a_block_the_threads_own_cut_falls_in_is_copied_whole() {
    let code = "a line of code\n".repeat(200);
    let mut rt = thread(&format!("```\n{code}```"), (WIDE.0, 4000.0));
    click(&mut rt, 0);
    assert_eq!(copied(&mut rt), [code.trim_end()]);
}

#[test]
fn a_long_line_scrolls_beside_the_button_and_a_table_still_fits_a_phone() {
    let table = "| administration | authentication | configuration |\n|---|---|---|\n| a | b | c |";
    let long = "x".repeat(200);
    let mut rt = thread(&format!("```\n{long}\n```\n\n{table}"), PHONE);
    let [bx, _, bw, _] = rect(&rt, "body-602");
    let table = rt
        .elements()
        .into_iter()
        .find(|e| e.role == "table")
        .unwrap();
    assert!(
        table.rect[0] + table.rect[2] <= bx + bw + 0.5,
        "{:?}",
        table.rect
    );
    let button = buttons(&rt)[0].rect;
    assert!(button[0] >= bx && button[0] + button[2] <= bx + bw + 0.5);

    let code = rt
        .elements()
        .into_iter()
        .find(|e| e.scroll_axes[0] && e.rect[1] < button[1] + button[3])
        .filter(|e| e.rect[1] + e.rect[3] > button[1])
        .expect("the code scrolls sideways");
    let [x, y, w, h] = code.rect;
    assert!(x + w <= button[0] + 0.5, "{:?} {button:?}", code.rect);
    let key = code.key.unwrap();
    let end = rt.scroll_max_f64(&key).unwrap().0;
    assert!(end > 0.0);
    rt.wheel_xy(x + w / 2.0, y + h / 2.0, -10_000.0, 0.0);
    frames(&mut rt, 120);
    assert!((rt.scroll_offset_f64(&key).unwrap().0 - end).abs() < 0.5);
    assert_eq!(buttons(&rt)[0].rect, button);
}

#[test]
fn a_press_keeps_the_selection_and_draft_and_the_block_still_swipes_and_long_presses() {
    let code = "```\nalpha beta gamma delta\n```";
    let selected =
        |rt: &mut Runtime<State>| read(rt, |st| st.acts.selected.as_ref().map(|s| s.1.clone()));
    let draft = |rt: &mut Runtime<State>| crate::ui::thread::draft(&mut rt.state, 600).text.clone();

    let mut rt = thread(code, WIDE);
    crate::ui::thread::draft(&mut rt.state, 600).text = "half a reply".into();
    let [x, ..] = rect(&rt, "body-602");
    let [_, by, _, bh] = buttons(&rt)[0].rect;
    let y = by + bh / 2.0;
    rt.pointer_move(x + 14.0, y);
    rt.pointer_down(x + 14.0, y);
    for i in 1..=8 {
        rt.pointer_move(x + 14.0 + 12.0 * i as f32, y);
        frames(&mut rt, 1);
    }
    rt.pointer_up(x + 110.0, y);
    frames(&mut rt, 3);
    let words = selected(&mut rt).expect("the code is selected");
    click(&mut rt, 0);
    assert_eq!(copied(&mut rt), ["alpha beta gamma delta"]);
    assert_eq!(selected(&mut rt), Some(words));
    assert_eq!(draft(&mut rt), "half a reply");

    let mut rt = thread(code, PHONE);
    let quoting = |rt: &mut Runtime<State>| {
        read(rt, |st| match st.top() {
            crate::ui::Screen::Thread(t) => t.quoting,
            _ => None,
        })
    };
    let [x, ..] = rect(&rt, "body-602");
    let [_, by, _, bh] = buttons(&rt)[0].rect;
    let (x, y) = (x + 40.0, by + bh / 2.0);
    rt.touch(1, TouchPhase::Started, x, y, 0.0);
    for i in 1..=15 {
        rt.touch(
            1,
            TouchPhase::Moved,
            x + 20.0 * i as f32,
            y,
            0.02 * i as f64,
        );
        frames(&mut rt, 1);
    }
    rt.touch(1, TouchPhase::Ended, x + 300.0, y, 0.3);
    frames(&mut rt, 30);
    assert_eq!(quoting(&mut rt), Some(602));

    let mut rt = thread(code, PHONE);
    let [x, ..] = rect(&rt, "body-602");
    let [_, by, _, bh] = buttons(&rt)[0].rect;
    let (x, y) = (x + 40.0, by + bh / 2.0);
    rt.touch(1, TouchPhase::Started, x, y, 0.0);
    frames(&mut rt, 45);
    rt.touch(1, TouchPhase::Ended, x, y, 0.8);
    frames(&mut rt, 2);
    assert!(has(&rt, "menu-copy"), "the post's menu opens");
}

/// The eval channel holding thread 500, its root cut inside a code block.
fn cut_entry(fake: &Arc<Fake>) -> Runtime<State> {
    let mut row: Value =
        serde_json::from_str::<Value>(crate::fixtures::topics::THREADS).unwrap()["topics"][0]
            .clone();
    row["id"] = 500.into();
    row["root_text"] = "```\nfirst\nsec".into();
    row["root_more"] = true.into();
    row["replies"] = 0.into();
    let body = json!({ "topics": [row] }).to_string();
    fake.serve(EVAL, crate::fixtures::topics::page(&body, "work=eval"));
    let mut whole: Value = serde_json::from_str(crate::fixtures::thread::THREADS[0].1).unwrap();
    whole["id"] = 500.into();
    whole["posts"][0]["text"] = "```\nfirst\nsecond\n```".into();
    fake.serve("/api/topics/500", whole.to_string());
    channel_opened(fake, PHONE, "channel-eval")
}

#[test]
fn a_cut_entry_reads_the_whole_post_first_and_opens_no_thread() {
    for fails in [false, true] {
        let fake = Arc::new(Fake::console());
        let mut rt = cut_entry(&fake);
        if fails {
            fake.fail_reads("/api/topics/500", Some(500));
        }
        let screens = read(&mut rt, |st| st.screens.len());
        click(&mut rt, 0);
        until(&mut rt, |st| {
            !st.acts.copied.is_empty() || st.notice.is_some()
        });
        assert_eq!(read(&mut rt, |st| st.screens.len()), screens);
        if fails {
            assert!(copied(&mut rt).is_empty());
            let said = read(&mut rt, |st| st.notice.as_ref().map(|n| n.0.clone()));
            assert_eq!(said.as_deref(), Some("Could not read the whole post"));
        } else {
            assert_eq!(copied(&mut rt), ["first\nsecond"]);
        }
    }
}
