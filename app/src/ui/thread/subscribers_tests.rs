use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};

use super::State;
use crate::fixtures::Fake;
use crate::ui::home::name;
use crate::ui::thread::tests::opened;
use crate::ui_tests::{PHONE, WIDE, has, rect, tap, texts};

/// Thread 10 of the fixtures, whose six subscribers begin with the owner.
const ALL: [&str; 6] = [
    "owner",
    "surveyor",
    "design",
    "switchyard",
    "flywheel",
    "coordinator",
];

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
}

/// The top of each subscriber's line, in the order drawn.
fn tops(rt: &Runtime<State>) -> Vec<f32> {
    (0..ALL.len())
        .map(|i| rect(rt, &format!("thread-subscriber-{i}"))[1])
        .collect()
}

#[test]
fn hovering_the_bars_pictures_names_everyone_and_a_press_lists_them_owner_first() {
    let fake = Arc::new(Fake::console());
    // The owner comes first however late they subscribed.
    let mut body: Value =
        serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap()).unwrap();
    let mut late = ALL;
    late.rotate_left(1);
    body["subscribers"] = json!(late);
    fake.serve("/api/topics/10", body.to_string());
    let mut rt = opened(&fake, WIDE, 10);
    let [x, y, w, h] = rect(&rt, "thread-subscribers");
    let count = ALL.len().to_string();
    assert!(
        crate::ui_tests::on_screen(&rt).into_iter().any(|e| {
            e.text.as_deref() == Some(count.as_str())
                && e.rect[0] >= x
                && e.rect[0] + e.rect[2] <= x + w
        }),
        "the count is beside the pictures"
    );
    // The first three of the six, left to right, and no fourth.
    let pictured: Vec<Option<f32>> = ALL
        .iter()
        .map(|who| {
            let key = format!("mark-{who}");
            crate::ui_tests::on_screen(&rt)
                .into_iter()
                .find(|e| {
                    e.key.as_deref() == Some(key.as_str())
                        && e.rect[0] >= x
                        && e.rect[0] + e.rect[2] <= x + w
                        && e.rect[1] >= y
                        && e.rect[1] + e.rect[3] <= y + h
                })
                .map(|e| e.rect[0])
        })
        .collect();
    // ALL is the order drawn: the owner, then the order they subscribed in.
    let [a, b, c, rest @ ..] = &pictured[..] else {
        panic!("{pictured:?}")
    };
    assert!(a.is_some() && a < b && b < c, "{pictured:?}");
    assert!(rest.iter().all(Option::is_none), "{pictured:?}");
    assert!(x + w <= rect(&rt, "thread-more")[0], "before the ⋯");
    rt.pointer_move(x + w / 2.0, y + h / 2.0);
    for _ in 0..120 {
        rt.frame(1.0 / 60.0);
    }
    let everyone = ALL.map(name).join(", ");
    assert_eq!(
        rt.help_tooltip().map(|(t, _)| t.to_owned()),
        Some(everyone)
    );

    assert!(!has(&rt, "thread-subscriber-0"), "no list before a press");
    tap(&mut rt, "thread-subscribers");
    settle(&mut rt);
    let tops = tops(&rt);
    assert!(tops.is_sorted(), "{tops:?}");
    let drawn = texts(&rt);
    for who in ALL {
        assert!(drawn.contains(&name(who)), "{who}: {drawn:?}");
    }
    let first = rect(&rt, "thread-subscriber-0");
    let owner = crate::ui_tests::on_screen(&rt).into_iter().any(|e| {
        e.text.as_deref() == Some(name("owner").as_str())
            && e.rect[1] >= first[1]
            && e.rect[1] < first[1] + first[3]
    });
    assert!(owner, "the owner's line is the first");

    crate::ui_tests::press(&mut rt, rune::Key::Escape);
    settle(&mut rt);
    assert!(!has(&rt, "thread-subscriber-0"), "Escape closes the list");
    assert!(has(&rt, "thread-bar"), "and leaves the thread open");
}

#[test]
fn keyboard_focus_on_the_bars_pictures_names_everyone() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 10);
    let focused = |rt: &Runtime<State>| {
        crate::ui_tests::on_screen(rt)
            .into_iter()
            .any(|e| e.focused && e.key.as_deref() == Some("thread-subscribers"))
    };
    for _ in 0..200 {
        if focused(&rt) {
            break;
        }
        rt.key(rune::KeyEvent {
            key: rune::Key::Tab,
            mods: rune::Mods {
                shift: true,
                ..Default::default()
            },
        });
        rt.frame(1.0 / 60.0);
    }
    assert!(focused(&rt), "Tab reaches the pictures");
    for _ in 0..120 {
        rt.frame(1.0 / 60.0);
    }
    let everyone = ALL.map(name).join(", ");
    assert_eq!(
        rt.help_tooltip().map(|(t, _)| t.to_owned()),
        Some(everyone)
    );
    // They go as the keyboard moves on.
    rt.key(rune::KeyEvent {
        key: rune::Key::Tab,
        mods: rune::Mods {
            shift: true,
            ..Default::default()
        },
    });
    for _ in 0..120 {
        rt.frame(1.0 / 60.0);
    }
    assert!(!focused(&rt));
    assert_eq!(rt.help_tooltip().map(|(t, _)| t.to_owned()), None);
    crate::ui_tests::press(&mut rt, rune::Key::Tab);
    assert!(focused(&rt), "and back");
    crate::ui_tests::press(&mut rt, rune::Key::Text(" ".into()));
    settle(&mut rt);
    assert!(has(&rt, "thread-subscriber-0"), "Space presses them");
}

#[test]
fn under_900_points_the_threads_own_menu_starts_with_the_subscribers_and_a_rows_does_not() {
    let fake = Arc::new(Fake::console());
    // The iPhone's sheet, and the menu of a Mac window under 900 points.
    for size in [PHONE, (800.0, 720.0)] {
        let mut rt = opened(&fake, size, 10);
        assert!(!has(&rt, "thread-subscribers"), "none in the bar");
        tap(&mut rt, "thread-more");
        settle(&mut rt);
        let tops = tops(&rt);
        assert!(tops.is_sorted(), "{tops:?}");
        let last = tops[ALL.len() - 1];
        for key in ["thread-details", "thread-find", "thread-unsubscribe"] {
            assert!(last < rect(&rt, key)[1], "{size:?}: {key} is under them");
        }

        let mut rt = opened(&fake, size, 10);
        rt.update(|st, _| {
            crate::ui::thread::menu::open_row_at(st, 10, "Row".into(), [200.0, 200.0], crate::ui::thread::menu::RowThread { inside: false, unread: None })
        });
        settle(&mut rt);
        assert!(has(&rt, "thread-rename"), "the row's menu is open");
        assert!(!has(&rt, "thread-subscriber-0"), "actions only");
    }
}
