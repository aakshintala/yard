//! The layouts of System's Work, Machines and Fuel tabs, at the phone's and the Mac's widths
//! (console-api.md, "System").

use rune::Runtime;
use rune::color::srgb_encode;
use serde_json::{Value, json};

use super::State;
use super::system::{self, open};
use super::system_tests::{click, edited, named, settled, shows, system, tab};
use crate::fixtures::system::SYSTEM;
use crate::ui_tests::{DAY, NOW, PHONE, WIDE, compare, has, read, rect, texts, until};

/// Each drawn text inside the element keyed `key`, with its frame.
fn words_in(rt: &Runtime<State>, key: &str) -> Vec<(String, [f32; 4])> {
    let [x, y, w, h] = rect(rt, key);
    rt.elements()
        .into_iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| Some((e.text?, e.rect)))
        .filter(|(_, r)| {
            let (cx, cy) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
            cx >= x && cx <= x + w && cy >= y && cy <= y + h
        })
        .collect()
}

/// The frame of the text `words` inside the element keyed `key`.
fn word(rt: &Runtime<State>, key: &str, words: &str) -> [f32; 4] {
    words_in(rt, key)
        .into_iter()
        .find(|(t, _)| t == words)
        .unwrap_or_else(|| panic!("no {words:?} in {key}: {:?}", words_in(rt, key)))
        .1
}

/// The names of the status marks drawn inside the element keyed `key`.
fn marks_in(rt: &Runtime<State>, key: &str) -> Vec<String> {
    let [x, y, w, h] = rect(rt, key);
    rt.elements()
        .into_iter()
        .filter(|e| !e.exiting && e.role == "img")
        .filter(|e| {
            let (cx, cy) = (e.rect[0] + e.rect[2] / 2.0, e.rect[1] + e.rect[3] / 2.0);
            cx >= x && cx <= x + w && cy >= y && cy <= y + h
        })
        .filter_map(|e| e.label)
        .collect()
}

/// Whether `a` and `b` share a line: the middle of one is within the other.
fn level(a: [f32; 4], b: [f32; 4]) -> bool {
    let mid = a[1] + a[3] / 2.0;
    mid >= b[1] && mid <= b[1] + b[3]
}

/// No drawn text runs past the window's side.
fn nothing_past(rt: &Runtime<State>, width: f32) {
    for e in rt.elements() {
        if !e.exiting && e.text.is_some() && e.rect[2] > 0.0 {
            assert!(
                e.rect[0] + e.rect[2] <= width + 0.5,
                "{width}: {:?} ends at {}",
                e.text,
                e.rect[0] + e.rect[2]
            );
        }
    }
}

fn scrolled(rt: &mut Runtime<State>, key: &str) {
    let target = key.to_owned();
    rt.update(move |_, tx| tx.scroll_into_view_in("system-list", &target));
    rt.frame(1.0 / 60.0);
}

#[test]
fn a_work_row_is_the_ticket_over_what_is_known_of_it() {
    let all: Value = serde_json::from_str(SYSTEM).unwrap();
    let find = |list: &str, id: &str| {
        all[list]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["ticket"] == id)
            .unwrap()
            .clone()
    };
    let text_of = |v: &Value| v.as_str().unwrap().to_owned();
    let running = find("running", "t-41");
    let parked = find("waiting", "t-47");
    let waiting = find("waiting", "t-57");
    for size in [PHONE, WIDE] {
        let (_, mut rt) = system(SYSTEM, size);
        tab(&mut rt, "work");
        for (button, key, row, below) in [
            (
                "work-running",
                "running-t-41",
                &running,
                vec![text_of(&running["step"]), text_of(&running["host"])],
            ),
            (
                "work-parked",
                "parked-t-47",
                &parked,
                vec![text_of(&parked["park"]["cause"]), "Surveyor".to_owned()],
            ),
            (
                "work-waiting",
                "waiting-t-57",
                &waiting,
                vec![text_of(&waiting["why"]["detail"])],
            ),
        ] {
            click(&mut rt, button);
            scrolled(&mut rt, key);
            let (id, title) = (text_of(&row["ticket"]), text_of(&row["title"]));
            let head = word(&rt, key, &title);
            let words = words_in(&rt, key);
            let top: Vec<_> = words.iter().filter(|(_, r)| level(*r, head)).collect();
            assert_eq!(top.len(), 3, "{key}: id, title and time: {top:?}");
            assert_eq!(top.iter().filter(|(t, _)| *t == id).count(), 1, "{key}");
            for part in &below {
                let r = word(&rt, key, part);
                assert!(r[1] >= head[1] + head[3], "{key}: {part:?} is not under");
            }
            assert_eq!(words.len(), 3 + below.len(), "{key}: {words:?}");
            assert_eq!(named(&rt, key), Some(format!("{id} {title}")));
            nothing_past(&rt, size.0);
        }
    }
}

#[test]
fn machines_is_one_block_a_machine_in_one_column_at_both_widths() {
    for size in [(900.0, 800.0), WIDE, PHONE] {
        let (_, mut rt) = system(SYSTEM, size);
        tab(&mut rt, "machines");
        scrolled(&mut rt, "machine-box");
        let (a, b) = (rect(&rt, "machine-box"), rect(&rt, "machine-mac"));
        assert!(a[1] + a[3] <= b[1], "{size:?}: {b:?} not under {a:?}");
        assert!((a[0] - b[0]).abs() < 0.5 && (a[2] - b[2]).abs() < 0.5);
        nothing_past(&rt, size.0);
    }
}

#[test]
fn a_worker_is_drawn_only_when_its_version_differs_or_it_has_trouble() {
    type Edit = fn(&mut Value);
    let cases: [(Option<&str>, &[&str], Edit); 5] = [
        (None, &[], |_| {}),
        (Some("0.0.9, 4 threads"), &[], |h| {
            h["worker"]["version"] = "0.0.9".into()
        }),
        (Some("token expired"), &["Down"], |h| {
            h["worker_token"] = json!({"state": "expired"})
        }),
        (Some("no slot for example/fiber"), &["Down"], |h| {
            h["serves_none"] = "no slot for example/fiber".into()
        }),
        (Some("worker refused: old protocol"), &["Down"], |h| {
            h["worker"]["refused"] = "old protocol".into()
        }),
    ];
    for (says, marks, edit) in cases {
        for connected in [true, false] {
            let body = edited(SYSTEM, |v| {
                edit(&mut v["hosts"][0]);
                v["hosts"][0]["connected"] = connected.into();
            });
            for size in [PHONE, WIDE] {
                let at = format!("{says:?}, connected {connected}, {size:?}");
                let (_, mut rt) = system(&body, size);
                tab(&mut rt, "machines");
                scrolled(&mut rt, "machine-box");
                assert_eq!(has(&rt, "machine-box-row-worker"), says.is_some(), "{at}");
                assert_eq!(has(&rt, "machine-box-row-lanes"), connected, "{at}");
                if let Some(says) = says {
                    word(&rt, "machine-box-row-worker", says);
                    assert_eq!(marks_in(&rt, "machine-box-row-worker"), marks, "{at}");
                }
                if says.is_none() {
                    assert!(
                        !words_in(&rt, "machine-box")
                            .iter()
                            .any(|(t, _)| t.contains("threads")),
                        "{at}"
                    );
                }
                let gone = words_in(&rt, "machine-box")
                    .iter()
                    .any(|(t, _)| t.starts_with("not connected since "));
                assert_eq!(gone, !connected, "{at}");
                nothing_past(&rt, size.0);
            }
        }
    }
}

const FIBER: &str = "check-times-example/fiber-box";
const YARD: &str = "check-times-example/yard-mac";

#[test]
fn check_times_are_folded_and_each_line_opens_to_every_field() {
    for (size, on) in [(PHONE, "phone"), (WIDE, "mac")] {
        let (_, mut rt) = system(SYSTEM, size);
        tab(&mut rt, "machines");
        assert!(shows(&rt, "Check times by repo"));
        assert!(!has(&rt, FIBER) && !has(&rt, YARD), "{on}: open at first");
        click(&mut rt, "check-times-fold");
        scrolled(&mut rt, YARD);
        for words in ["check 11.5 / 19 min", "slot wait 1.5 / 8 min"] {
            word(&rt, FIBER, words);
        }
        for words in ["check 4 / 7.5 min", "slot wait 0 / 0.5 min"] {
            word(&rt, YARD, words);
        }
        assert_eq!(
            named(&rt, FIBER).as_deref(),
            Some("example/fiber on box, check 11.5 / 19 min, slot wait 1.5 / 8 min")
        );
        assert!(!has(&rt, &format!("{FIBER}-fields")));
        click(&mut rt, FIBER);
        click(&mut rt, YARD);
        for (key, values) in [
            (
                FIBER,
                &[
                    "2.4 / 4",
                    "11.5 / 19",
                    "3 / 6.5",
                    "62.3",
                    "1.5 / 8",
                    "6.2 / 9.8",
                    "slot-0 14.2, slot-1 12.9",
                    "17, 140.5 slot min",
                    "2",
                    "1.4 / 3.1",
                    "4.1 / 6",
                    "1.2 / 1.9",
                ][..],
            ),
            (YARD, &["4 / 7.5", "8.1", "0 / 0.5", "–"][..]),
        ] {
            let fields = format!("{key}-fields");
            scrolled(&mut rt, &fields);
            for value in values {
                word(&rt, &fields, value);
            }
        }
        nothing_past(&rt, size.0);
        compare(&mut rt, &format!("system-checks-open-{on}"));

        // The fold and its rows stay open through a tab switch and on leaving System.
        tab(&mut rt, "work");
        tab(&mut rt, "machines");
        assert!(has(&rt, FIBER), "{on}: shut by a tab switch");
        rt.update(|st, _| crate::ui::back(st));
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
        assert!(
            read(&mut rt, |st| !matches!(st.top(), super::Screen::System(_))),
            "{on}: System was not left"
        );
        rt.update(|st, _| open(st));
        until(&mut rt, settled);
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, FIBER), "{on}: shut by leaving System");
        click(&mut rt, "check-times-fold");
        assert!(!has(&rt, FIBER));
    }
}

#[test]
fn check_times_leave_out_a_null_pair_and_say_when_there_are_none() {
    let half = edited(SYSTEM, |v| {
        v["repo_hosts"][0]["check_minutes"] = Value::Null;
        v["repo_hosts"][0]["slot_wait_minutes"] = Value::Null;
    });
    let none = edited(SYSTEM, |v| v["repo_hosts"] = json!([]));
    for size in [PHONE, WIDE] {
        let (_, mut rt) = system(&half, size);
        tab(&mut rt, "machines");
        click(&mut rt, "check-times-fold");
        assert_eq!(named(&rt, FIBER).as_deref(), Some("example/fiber on box"));
        let (_, mut rt) = system(&none, size);
        tab(&mut rt, "machines");
        click(&mut rt, "check-times-fold");
        rt.update(|st, _| system::refresh(st));
        until(&mut rt, settled);
        rt.frame(1.0 / 60.0);
        assert!(
            shows(&rt, "No checks in the last 7 days"),
            "{:?}",
            texts(&rt)
        );
    }
}

#[test]
fn a_fuel_row_is_its_name_over_the_runway_over_what_is_left() {
    let body = edited(SYSTEM, |v| {
        v["quota"][0]["rate_per_day"] = 5.0.into();
        v["quota"][0]["resets_at"] = (NOW + 2 * DAY).into();
    });
    let all: Value = serde_json::from_str(&body).unwrap();
    let name = all["quota"][0]["name"].as_str().unwrap().to_owned();
    let reset = all["quota"][0]["reset"].as_str().unwrap().to_owned();
    let limit = all["quota"][0]["limit"].as_str().unwrap().to_owned();
    let left = format!("{}% left", all["quota"][0]["left"]);
    let (key, runway) = (format!("fuel-{name}"), format!("fuel-{name}-runway"));
    for size in [PHONE, WIDE] {
        let (_, mut rt) = system(&body, size);
        tab(&mut rt, "fuel");
        scrolled(&mut rt, &key);
        let (top, when) = (word(&rt, &key, &limit), word(&rt, &key, &reset));
        let (bar, rest) = (rect(&rt, &runway), word(&rt, &key, &left));
        assert!(level(when, top) && when[0] > top[0], "{size:?}: {when:?}");
        assert!(bar[1] >= top[1] + top[3], "{size:?}: {bar:?}");
        assert!(rest[1] >= bar[1] + bar[3], "{size:?}: {rest:?}");
        let outcome = words_in(&rt, &key)
            .into_iter()
            .find(|(t, _)| t.starts_with("lasts, "))
            .expect("the outcome");
        assert!(level(outcome.1, rest), "{size:?}: {outcome:?}");
        // The bar spans the row, which stops where the page's text does.
        let row = rect(&rt, &key);
        assert!((bar[2] - row[2]).abs() <= 1.0, "{size:?}: {bar:?} {row:?}");
        assert!((row[2] + 12.0 - rect(&rt, "system-fuel")[2]).abs() <= 1.0);
        let rate = word(&rt, &key, "5% a day");
        assert!(rate[0] > rest[0] && level(rate, rest));
        assert!(row[2] <= 860.0);
        nothing_past(&rt, size.0);
    }
}

#[test]
fn a_fuel_bar_fills_the_percent_left() {
    let body = edited(SYSTEM, |v| {
        v["quota"][0]["left"] = 48.into();
        v["quota"][0]["rate_per_day"] = 5.0.into();
        v["quota"][0]["resets_at"] = (NOW + 2 * DAY).into();
    });
    let all: Value = serde_json::from_str(&body).unwrap();
    let name = all["quota"][0]["name"].as_str().unwrap().to_owned();
    let (_, mut rt) = system(&body, PHONE);
    tab(&mut rt, "fuel");
    scrolled(&mut rt, &format!("fuel-{name}"));
    let (w, _, rgba) = rt
        .capture_subtree_pixels(&format!("fuel-{name}-runway"))
        .expect("the bar renders")
        .to_rgba()
        .expect("the render has pixels");
    // The track is 8 points high at the bar's top: its middle row, at the headless scale of 2.
    let line: Vec<&[u8]> = rgba
        .chunks(4)
        .skip(8 * w as usize)
        .take(w as usize)
        .collect();
    let fill = line[10];
    let share = line.iter().filter(|p| **p == fill).count() as f32 / w as f32;
    assert!(
        (share - 0.48).abs() < 0.03,
        "48% left fills {share} of the bar"
    );
}

#[test]
fn a_fuel_bar_fills_from_empty_to_full_in_the_colour_of_its_outcome() {
    // Each subscription's rate with two days to its reset: lasting, running out and not known.
    let rates = [Some(0.0), Some(1000.0), None];
    for (size, dark) in [(PHONE, false), (PHONE, true), (WIDE, false), (WIDE, true)] {
        let k = crate::ui::theme::kit(dark);
        // In the order of `rates`.
        let outcomes = [k.c.success.fg, k.c.warning.fg, k.c.text_faint];
        for (rate, colour) in rates.into_iter().zip(outcomes) {
            for left in [0, 1, 10, 11, 48, 100] {
                let body = edited(SYSTEM, |v| {
                    v["quota"][0]["left"] = left.into();
                    v["quota"][0]["rate_per_day"] = rate.into();
                    v["quota"][0]["resets_at"] = (NOW + 2 * DAY).into();
                    v["quota"][0]["at_reset"] = rate.map(|r| left - (2.0 * r) as i64).into();
                    v["quota"][0]["runs_out_at"] = rate
                        .filter(|r| *r > 0.0)
                        .map(|r| NOW + (left as f64 / r * DAY as f64) as i64)
                        .into();
                });
                let all: Value = serde_json::from_str(&body).unwrap();
                let name = all["quota"][0]["name"].as_str().unwrap().to_owned();
                let (track, fill) = (format!("fuel-{name}-runway"), format!("fuel-{name}-fill"));
                let (_, mut rt) = system(&body, size);
                rt.set_system_dark(dark);
                rt.frame(1.0 / 60.0);
                tab(&mut rt, "fuel");
                scrolled(&mut rt, &format!("fuel-{name}"));
                let expected_figure = if rate.is_none() {
                    k.c.text_base
                } else if left == 0 || (rate == Some(1000.0) && left <= 10) {
                    k.c.danger.fg
                } else {
                    colour
                };
                let figure = rt
                    .elements()
                    .into_iter()
                    .find(|e| e.text.as_deref() == Some(&format!("{left}% left")))
                    .unwrap();
                assert_eq!(figure.text_color, Some(expected_figure), "{left} {rate:?}");
                let whole = rect(&rt, &track)[2];
                if left == 0 {
                    // With nothing left a rate above zero still runs out: no fill either way.
                    assert!(!has(&rt, &fill), "{size:?} {rate:?}: a fill at 0%");
                    continue;
                }
                let filled = rect(&rt, &fill)[2];
                let share = filled / whole;
                assert!(
                    (share - left as f32 / 100.0).abs() < 0.005 && filled >= 2.0,
                    "{size:?} {rate:?}: {left}% fills {filled} of {whole}"
                );
                if [1, 10, 11, 48].contains(&left) {
                    let colour = if rate == Some(1000.0) && left <= 10 {
                        k.c.danger.fg
                    } else {
                        colour
                    };
                    let (w, _, rgba) = rt
                        .capture_subtree_pixels(&fill)
                        .expect("the fill renders")
                        .to_rgba()
                        .expect("the render has pixels");
                    let middle = (8 * w + w / 2) as usize * 4;
                    let drawn = &rgba[middle..middle + 3];
                    let themed = [colour.r, colour.g, colour.b]
                        .map(|c| (srgb_encode(c) * 255.0).round() as u8);
                    assert!(
                        drawn.iter().zip(themed).all(|(d, t)| d.abs_diff(t) <= 1),
                        "{size:?} dark {dark} {rate:?}: drawn {drawn:?}, not {themed:?}"
                    );
                }
            }
        }
    }
}
