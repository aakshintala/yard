//! The System panel: how it opens and closes over what is on screen, what it says of each read,
//! what its rows open, and its drawings.

use std::sync::Arc;

use rune::{Key, Runtime};
use serde_json::{Value, json};

use super::system_page::DAY;
use super::system_tabs::Tab;
use super::system_tests::{edited, settled as page_settled};
use super::{Screen, State, home};
use crate::fixtures::Fake;
use crate::fixtures::system::{PAUSED, QUIET, SYSTEM, TROUBLE};
use crate::ui_tests::{
    KEPT, MAC, NOW, PHONE, WIDE, click, compare, element, has, home_settled, kept, on_screen,
    press, read, rect, runtime, tap, texts, until,
};

const HOUR: i64 = 3_600_000;

fn console(body: &str) -> Arc<Fake> {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/system", body);
    fake
}

fn home_on(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt
}

fn glyph(size: (f32, f32)) -> &'static str {
    if size.0 >= super::WIDE {
        "side-glance"
    } else {
        "home-glance"
    }
}

/// The panel opened by its glyph over Home, its read landed.
fn panel(body: &str, size: (f32, f32)) -> (Arc<Fake>, Runtime<State>) {
    let fake = console(body);
    let mut rt = home_on(&fake, size);
    open(&mut rt, glyph(size));
    (fake, rt)
}

fn open(rt: &mut Runtime<State>, glyph: &str) {
    tap(rt, glyph);
    until(rt, |st| st.system_panel.landed());
    settle(rt);
}

/// Lets what opens or closes finish.
fn settle(rt: &mut Runtime<State>) {
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
}

fn shown(rt: &mut Runtime<State>) -> bool {
    read(rt, |st| st.system_panel.shown())
}

fn focused(rt: &Runtime<State>) -> Option<String> {
    on_screen(rt).into_iter().find(|e| e.focused)?.key
}

/// What a screen reader hears of the lines whose keys start with `prefix`, in order.
fn heard(rt: &Runtime<State>, prefix: &str) -> Vec<String> {
    on_screen(rt)
        .into_iter()
        .filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with(prefix)))
        .filter_map(|e| e.label)
        .collect()
}

fn says(rt: &Runtime<State>, words: &str) -> bool {
    texts(rt).iter().any(|t| t == words)
}

/// The key of the panel's Needs attention row whose words start with `words`.
fn row(rt: &Runtime<State>, words: &str) -> String {
    on_screen(rt)
        .into_iter()
        .find(|e| {
            e.key
                .as_deref()
                .is_some_and(|k| k.starts_with("panel-attention-"))
                && e.label.as_deref().is_some_and(|l| l.starts_with(words))
        })
        .and_then(|e| e.key)
        .unwrap_or_else(|| panic!("no row {words:?}: {:?}", texts(rt)))
}

fn scroll_to(rt: &mut Runtime<State>, key: &str) {
    let key = key.to_owned();
    rt.update(move |_, tx| tx.scroll_into_view(&key));
    settle(rt);
}

#[test]
fn the_glyph_sits_beside_the_gear() {
    let rt = home_on(&console(SYSTEM), WIDE);
    let (gear, glance) = (rect(&rt, "side-settings"), rect(&rt, "side-glance"));
    assert_eq!((gear[0] + gear[2], gear[1]), (glance[0], glance[1]));
    let rt = home_on(&console(SYSTEM), PHONE);
    let (gear, glance) = (rect(&rt, "home-settings"), rect(&rt, "home-glance"));
    assert!(glance[0] + glance[2] <= gear[0] && gear[0] - glance[0] - glance[2] <= 8.0);
    assert_eq!(gear[1], glance[1]);
}

#[test]
fn opening_and_closing_keeps_the_thread_its_scroll_and_a_draft() {
    let fake = console(SYSTEM);
    let mut rt = crate::ui::thread::tests::opened(&fake, WIDE, 10);
    tap(&mut rt, "reply");
    press(&mut rt, Key::Text("half a thought".into()));
    settle(&mut rt);
    let at = |rt: &Runtime<State>| -> Vec<(String, [f32; 4])> {
        on_screen(rt)
            .into_iter()
            .filter_map(|e| Some((e.key?, e.rect)))
            .collect()
    };
    let nav = |rt: &mut Runtime<State>| read(rt, |st| st.nav.entries().to_vec());
    let (was, entries) = (at(&rt), nav(&mut rt));
    assert!(says(&rt, "half a thought"), "{:?}", texts(&rt));
    let closes: [fn(&mut Runtime<State>); 3] = [
        |rt| press(rt, Key::Escape),
        |rt| {
            rt.pointer_move(1000.0, 200.0);
            rt.pointer_down(1000.0, 200.0);
            rt.pointer_up(1000.0, 200.0);
            // Off the post it is over, which shows its actions while hovered.
            rt.pointer_move(150.0, 20.0);
        },
        |rt| click(rt, "side-glance"),
    ];
    for (n, close) in closes.into_iter().enumerate() {
        open(&mut rt, "side-glance");
        assert!(shown(&mut rt) && has(&rt, "glance-panel"), "way {n} opens");
        assert_eq!(nav(&mut rt), entries);
        close(&mut rt);
        settle(&mut rt);
        assert!(
            !shown(&mut rt) && !has(&rt, "glance-panel"),
            "way {n} closes"
        );
        assert_eq!(focused(&rt).as_deref(), Some("side-glance"), "way {n}");
        assert_eq!(nav(&mut rt), entries);
        assert_eq!(at(&rt), was, "way {n}");
        assert!(says(&rt, "half a thought"));
    }
}

#[test]
fn the_sheet_closes_by_escape_a_press_outside_and_a_swipe_down() {
    let closes: [fn(&mut Runtime<State>); 3] = [
        |rt| press(rt, Key::Escape),
        |rt| {
            rt.pointer_move(195.0, 10.0);
            rt.pointer_down(195.0, 10.0);
            rt.pointer_up(195.0, 10.0);
        },
        |rt| {
            let [x, y, w, h] = rect(rt, "system-glance-grabber");
            let (x, y) = (x + w / 2.0, y + h / 2.0);
            rt.pointer_move(x, y);
            rt.pointer_down(x, y);
            for step in 1..=10 {
                rt.pointer_move(x, y + 50.0 * step as f32);
                rt.frame(1.0 / 60.0);
            }
            rt.pointer_up(x, y + 500.0);
        },
    ];
    for (n, close) in closes.into_iter().enumerate() {
        let (_, mut rt) = panel(SYSTEM, PHONE);
        let entries = read(&mut rt, |st| st.nav.entries().to_vec());
        assert!(has(&rt, "glance-panel"));
        close(&mut rt);
        settle(&mut rt);
        assert!(!shown(&mut rt) && !has(&rt, "glance-panel"), "way {n}");
        assert_eq!(focused(&rt).as_deref(), Some("home-glance"), "way {n}");
        assert_eq!(read(&mut rt, |st| st.nav.entries().to_vec()), entries);
    }
}

#[test]
fn the_keyboard_opens_the_panel_and_reaches_what_is_in_it() {
    let fake = console(TROUBLE);
    let mut rt = home_on(&fake, WIDE);
    let walk = |rt: &mut Runtime<State>, key: &str| {
        for _ in 0..100 {
            if focused(rt).as_deref() == Some(key) {
                return;
            }
            press(rt, Key::Tab);
        }
        panic!("Tab never reaches {key}");
    };
    walk(&mut rt, "side-glance");
    press(&mut rt, Key::Text(" ".into()));
    until(&mut rt, |st| st.system_panel.landed());
    settle(&mut rt);
    let rows: Vec<String> = on_screen(&rt)
        .into_iter()
        .filter(|e| e.role == "button")
        .filter_map(|e| e.key)
        .filter(|k| k.starts_with("panel-attention-"))
        .collect();
    assert!(!rows.is_empty());
    for key in rows.iter().map(String::as_str).chain(["panel-full"]) {
        walk(&mut rt, key);
    }
}

#[test]
fn open_full_page_closes_the_panel_and_opens_system() {
    for size in [WIDE, PHONE] {
        let (_, mut rt) = panel(SYSTEM, size);
        scroll_to(&mut rt, "panel-full");
        click(&mut rt, "panel-full");
        until(&mut rt, page_settled);
        settle(&mut rt);
        assert!(!shown(&mut rt) && !has(&rt, "glance-panel"));
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::System(_))));
        let on = if size == WIDE {
            "system-tab-overview"
        } else {
            "back"
        };
        assert_eq!(focused(&rt).as_deref(), Some(on));
    }
}

#[test]
fn a_needs_attention_row_opens_its_ticket_thread_or_tab() {
    let sys: crate::client::system::System = serde_json::from_str(TROUBLE).unwrap();
    let rows = super::system_page::attention(&sys, NOW);
    let (mut tickets, mut threads, mut tabs) = (0, 0, 0);
    for size in [WIDE, PHONE] {
        let wide = size.0 >= super::WIDE;
        for r in &rows {
            use super::system_page::Opens;
            let (_, mut rt) = panel(TROUBLE, size);
            let key = row(&rt, &r.says);
            if matches!(r.opens, Opens::Nothing) {
                assert_eq!(element(&rt, &key).unwrap().role, "text");
                continue;
            }
            scroll_to(&mut rt, &key);
            click(&mut rt, &key);
            settle(&mut rt);
            assert!(!shown(&mut rt), "{}", r.says);
            let on = match &r.opens {
                Opens::Nothing => unreachable!(),
                Opens::Ticket(id) => {
                    tickets += 1;
                    let id = id.clone();
                    assert!(read(&mut rt, move |st| st
                        .open()
                        .any(|s| matches!(s, Screen::Ticket(t) if t.id == id))));
                    until(&mut rt, |st| {
                        st.open().any(|s| matches!(s, Screen::Ticket(t) if !matches!(t.read, super::ticket::Read::Loading)))
                    });
                    settle(&mut rt);
                    if wide { "ticket-tab-overview" } else { "back" }
                }
                Opens::Thread(id, _) => {
                    threads += 1;
                    let id = *id;
                    assert!(read(&mut rt, move |st| st
                        .open()
                        .any(|s| matches!(s, Screen::Thread(t) if t.id == id))));
                    if wide { "thread-close" } else { "back" }
                }
                Opens::Section(section) => {
                    tabs += 1;
                    until(&mut rt, page_settled);
                    settle(&mut rt);
                    let tab = Tab::holding(section);
                    assert_eq!(read(&mut rt, |st| st.system_kept.tab.key()), tab.key());
                    if wide { tab.key() } else { "back" }
                }
            };
            assert_eq!(focused(&rt).as_deref(), Some(on), "{} at {size:?}", r.says);
        }
    }
    assert!(
        tickets > 0 && threads > 0 && tabs > 0,
        "{tickets} {threads} {tabs}"
    );
}

#[test]
fn needs_attention_shows_only_when_there_is_any() {
    let (_, rt) = panel(TROUBLE, WIDE);
    assert!(has(&rt, "panel-attention"));
    let quiet = edited(QUIET, |v| v["quota"] = json!([]));
    let sys = serde_json::from_str(&quiet).unwrap();
    assert!(super::system_page::attention(&sys, NOW).is_empty());
    let (_, rt) = panel(&quiet, WIDE);
    assert!(!has(&rt, "panel-attention") && !says(&rt, "Needs attention"));
    assert!(says(&rt, "Running") && says(&rt, "Not known"));
    let body = edited(&fuel(), |v| {
        v["hosts"][0]["lanes_busy"] = v["hosts"][0]["lanes"].clone();
        v["hosts"][0]["waiting"]["lanes"] = 72.into();
        v["conditions"] = json!(
            ["yardd:cpu", "yardd:memory", "github", "unknown:new"]
                .map(|name| json!({"name": name, "role": "surveyor", "tickets": [], "since": NOW}))
        );
    });
    let (_, rt) = panel(&body, WIDE);
    assert!(!has(&rt, "panel-attention") && !says(&rt, "Needs attention"));
    assert!(says(&rt, ", runs out Fri afternoon"));
    let (_, rt) = panel(PAUSED, WIDE);
    assert!(says(&rt, "Paused"));
}

/// Quota lines with every form of time to reset, one of them running out first.
fn fuel() -> String {
    let line = |service: &str, limit: &str, left: u32, rate: Value, resets: Value| {
        json!({"name": format!("raw/{service}/{limit}"), "service": service, "limit": limit,
            "left": left, "rate_per_day": rate, "resets_at": resets, "reset": "",
            "at_reset": if service == "Codex" && limit == "Weekly" { Some(-30) } else { None },
            "runs_out_at": if service == "Codex" && limit == "Weekly" { Some(NOW + 2 * DAY) } else { None }})
    };
    edited(QUIET, |v| {
        v["quota"] = json!([
            line(
                "Claude",
                "Weekly",
                90,
                1.5.into(),
                (NOW + 6 * DAY + HOUR).into()
            ),
            line(
                "Claude",
                "Session",
                40,
                Value::Null,
                (NOW + 3 * HOUR).into()
            ),
            line("Codex", "Weekly", 20, 10.0.into(), (NOW + 5 * DAY).into()),
            line(
                "Codex",
                "Session",
                7,
                Value::Null,
                (NOW + 40 * 60_000).into()
            ),
            line("Muse", "Monthly", 88, Value::Null, Value::Null),
        ]);
    })
}

#[test]
fn fuel_is_grouped_by_service_and_each_line_is_one_sentence() {
    let (_, rt) = panel(&fuel(), WIDE);
    assert_eq!(
        heard(&rt, "panel-limit-"),
        [
            "Claude Weekly, 90 percent left, resets in 6 days, 1.5% a day",
            "Claude Session, 40 percent left, resets in 3 hours",
            "Codex Weekly, 20 percent left, resets in 5 days, 10% a day, runs out Fri afternoon",
            "Codex Session, 7 percent left, resets in 40 minutes",
            "Muse Monthly, 88 percent left",
        ]
    );
    let drawn = texts(&rt);
    for words in [
        "90% left",
        "6d",
        "3h",
        "40m",
        "1.5% a day",
        "10% a day",
        ", runs out Fri afternoon",
    ] {
        assert!(says(&rt, words), "{words}: {drawn:?}");
    }
    let panel = rect(&rt, "panel-fuel");
    let heading = on_screen(&rt)
        .into_iter()
        .find(|e| e.role == "heading" && e.text.as_deref() == Some("Claude"))
        .unwrap()
        .rect;
    for n in [0, 1, 2, 3] {
        assert!((rect(&rt, &format!("panel-limit-{n}"))[0] - heading[0] - 12.0).abs() < 1.0);
    }
    for n in [0, 1, 2, 3] {
        let row = rect(&rt, &format!("panel-limit-{n}"));
        let name = if n % 2 == 0 { "Weekly" } else { "Session" };
        let item = rt
            .elements()
            .into_iter()
            .find(|e| e.text.as_deref() == Some(name) && (e.rect[1] - row[1]).abs() < 1.0)
            .expect("limit name");
        assert!(
            (item.rect[0] - heading[0] - 12.0).abs() < 1.0,
            "{name}: {:?}",
            item.rect
        );
    }
    for service in ["Claude", "Codex", "Muse"] {
        let heads = on_screen(&rt)
            .into_iter()
            .filter(|e| {
                e.role == "heading" && e.text.as_deref() == Some(service) && e.rect[0] >= panel[0]
            })
            .count();
        assert_eq!(heads, 1, "{service}: {drawn:?}");
    }
    assert!(!drawn.iter().any(|t| t.contains("raw/")));
}

#[test]
fn a_console_without_service_and_limit_shows_the_name_with_no_groups() {
    let old = edited(SYSTEM, |v| {
        v["quota"] = json!([{"name": "claude weekly", "left": 58, "rate_per_day": null,
            "resets_at": NOW + 2 * DAY, "reset": ""}]);
    });
    let (_, rt) = panel(&old, WIDE);
    assert!(says(&rt, "claude weekly"));
    assert_eq!(
        heard(&rt, "panel-limit-"),
        ["claude weekly, 58 percent left, resets in 2 days"]
    );
    let heads = on_screen(&rt)
        .into_iter()
        .filter(|e| e.role == "heading" && e.path.contains("panel-fuel"))
        .count();
    assert!(heads <= 1, "only Fuel's own heading");
}

#[test]
fn machines_say_what_is_in_use_off_and_not_connected() {
    let body = edited(SYSTEM, |v| {
        v["hosts"] = json!([
            {"name": "box", "display_name": "Main box", "lanes": 4, "lanes_busy": 2, "builds": 2, "builds_busy": 1},
            {"name": "mac", "past": ["disk"], "lanes": 0, "lanes_busy": 0, "builds": 1, "builds_busy": 0},
            {"name": "extra", "serves_none": "no slot", "lanes": 1, "lanes_busy": 0, "builds": 1, "builds_busy": 0},
            {"name": "spare", "lanes": 3, "lanes_busy": 0, "builds": 1, "builds_busy": 0,
             "connected": false},
        ]);
    });
    let (_, rt) = panel(&body, WIDE);
    assert_eq!(
        heard(&rt, "panel-machine-"),
        [
            "Main box, 2 lanes in use, limit 4, 1 build in use, limit 2",
            "mac, needs watching, lanes off, 0 builds in use, limit 1",
            "extra, needs watching, 0 lanes in use, limit 1, 0 builds in use, limit 1",
            "spare, not connected",
        ]
    );
    for words in [
        "Lanes",
        "Builds",
        "Main box",
        "2/4",
        "1/2",
        "Off",
        "Not connected",
    ] {
        assert!(says(&rt, words), "{words}: {:?}", texts(&rt));
    }
    assert!(!says(&rt, "0/3"), "no figures for a machine not connected");
    for (n, expected) in [(0, "Fine"), (1, "Watch"), (2, "Watch"), (3, "Down")] {
        let frame = rect(&rt, &format!("panel-machine-{n}"));
        assert!(
            rt.elements().iter().any(|e| e.role == "img"
                && e.label.as_deref() == Some(expected)
                && e.rect[1] >= frame[1]
                && e.rect[1] < frame[1] + frame[3]),
            "missing {expected}"
        );
    }
}

#[test]
fn panel_boxes_headings_and_state_inks() {
    let k = super::theme::kit(false);
    let stalled = edited(QUIET, |v| {
        v["stalled"] = json!({"since": NOW, "step": "build"})
    });
    for (body, word, ink) in [
        (QUIET, "Running", k.c.success.fg),
        (PAUSED, "Paused", k.c.warning.fg),
        (stalled.as_str(), "Stalled", k.c.danger.fg),
    ] {
        let (_, rt) = panel(body, WIDE);
        let state = element(&rt, "panel-word").unwrap();
        assert_eq!(state.text.as_deref(), Some(word));
        assert_eq!(state.text_color, Some(ink));
        for key in ["panel-fuel", "panel-machines"] {
            let box_ = element(&rt, key).unwrap();
            assert_eq!(box_.radius, 10.0);
            assert_eq!(box_.border_color, Some(k.c.border_muted));
        }
    }
    let (_, rt) = panel(&fuel(), WIDE);
    let info = |s: &str| {
        rt.elements()
            .into_iter()
            .find(|e| e.text.as_deref() == Some(s) && e.path.contains("panel-body"))
            .unwrap()
    };
    let size = |s| info(s).rect[3];
    assert!(size("System") > size("Fuel") && size("Fuel") > size("Claude"));
    assert_eq!(size("Machines"), size("Fuel"));
    for (key, title) in [("panel-fuel", "Fuel"), ("panel-machines", "Machines")] {
        let frame = rect(&rt, key);
        assert!((info(title).rect[0] - frame[0] - 12.0).abs() < 1.0);
    }
    let (_, trouble) = panel(TROUBLE, WIDE);
    let title = trouble
        .elements()
        .into_iter()
        .find(|e| e.text.as_deref() == Some("Needs attention") && e.path.contains("panel-body"))
        .unwrap();
    assert_eq!(title.rect[3], size("Fuel"));
    let no_content = edited(QUIET, |v| {
        v["quota"] = json!([]);
        v["hosts"] = json!([]);
    });
    let (_, rt) = panel(&no_content, WIDE);
    for key in ["panel-fuel", "panel-machines"] {
        assert!(element(&rt, key).unwrap().border_color.is_some());
    }
}

#[test]
fn panel_fuel_figures_use_runway_and_critical_threshold() {
    let k = super::theme::kit(false);
    for (left, outcome, expected) in [
        (50, "lasts", k.c.success.fg),
        (11, "out", k.c.warning.fg),
        (10, "out", k.c.danger.fg),
        (0, "out", k.c.danger.fg),
        (0, "lasts", k.c.danger.fg),
        (0, "unknown", k.c.text_base),
    ] {
        let body = edited(QUIET, |v| {
            v["quota"] = json!([{"name":"a", "service":"A", "limit":"Weekly", "left":left, "reset":"", "resets_at": NOW + DAY, "rate_per_day":1.0,
            "at_reset": if outcome == "lasts" { Some(1) } else { None }, "runs_out_at": if outcome == "out" { Some(NOW + HOUR) } else { None }}])
        });
        let (_, rt) = panel(&body, WIDE);
        let words = format!("{left}% left");
        let figure = rt
            .elements()
            .into_iter()
            .find(|e| e.text.as_deref() == Some(&words))
            .unwrap();
        assert_eq!(figure.text_color, Some(expected), "{left} {outcome}");
    }
}

#[test]
fn kept_figures_survive_a_failed_refresh_and_retry() {
    for size in [WIDE, PHONE] {
        let (fake, mut rt) = panel(SYSTEM, size);
        press(&mut rt, Key::Escape);
        settle(&mut rt);
        rt.update(|st, _| st.device.now = || NOW + 60_000);
        fake.hold_reads("/api/system");
        tap(&mut rt, glyph(size));
        settle(&mut rt);
        assert!(has(&rt, "panel-fuel") && has(&rt, "panel-as-of"));
        assert!(!has(&rt, "panel-loading"));
        fake.fail_reads("/api/system", Some(500));
        fake.release_reads();
        until(&mut rt, |st| st.system_panel.landed());
        settle(&mut rt);
        assert!(has(&rt, "panel-fuel") && has(&rt, "panel-as-of"));
        assert!(has(&rt, "panel-retry"));
        fake.fail_reads("/nothing", None);
        fake.hold_reads("/api/system");
        scroll_to(&mut rt, "panel-retry");
        click(&mut rt, "panel-retry");
        until(&mut rt, |_| fake.blocked() == 1);
        assert!(has(&rt, "panel-fuel") && has(&rt, "panel-as-of"));
        assert!(!has(&rt, "panel-retry") && !has(&rt, "panel-loading"));
        fake.release_reads();
        until(&mut rt, |st| st.system_panel.landed());
        settle(&mut rt);
        assert!(has(&rt, "panel-fuel") && !has(&rt, "panel-retry"));
    }
}

#[test]
fn opening_during_a_read_waits_and_closing_keeps_its_answer() {
    let fake = console(SYSTEM);
    let mut rt = home_on(&fake, WIDE);
    until(&mut rt, |st| st.last.system(KEPT).is_some());
    // Advance the device clock so the prefetched read expires.
    rt.update(|st, _| st.device.now = || NOW + 60_000);
    fake.hold_next_read("/api/system", PAUSED);
    let asked = |fake: &Fake| {
        fake.asked()
            .iter()
            .filter(|u| u.ends_with("/api/system"))
            .count()
    };
    let before = asked(&fake);
    tap(&mut rt, "side-glance");
    let watch = fake.clone();
    until(&mut rt, move |_| asked(&watch) > before);
    assert!(has(&rt, "panel-as-of"));
    press(&mut rt, Key::Escape);
    settle(&mut rt);
    tap(&mut rt, "side-glance");
    settle(&mut rt);
    assert_eq!(asked(&fake), before + 1);
    press(&mut rt, Key::Escape);
    fake.release_next_read();
    until(&mut rt, |st| {
        st.last
            .system(KEPT)
            .is_some_and(|(at, _)| at == NOW + 60_000)
    });
    tap(&mut rt, "side-glance");
    settle(&mut rt);
    assert!(says(&rt, "Paused"));
    assert_eq!(asked(&fake), before + 1);
}

#[test]
fn prefetch_and_expiry_only_read_when_the_panel_is_open() {
    let fake = console(SYSTEM);
    let mut rt = home_on(&fake, WIDE);
    until(&mut rt, |st| st.last.system(KEPT).is_some());
    let asked = |fake: &Fake| {
        fake.asked()
            .iter()
            .filter(|u| u.ends_with("/api/system"))
            .count()
    };
    assert_eq!(asked(&fake), 1, "Home prefetched System once");
    tap(&mut rt, "side-glance");
    assert!(has(&rt, "panel-fuel") && !has(&rt, "panel-loading"));
    settle(&mut rt);
    press(&mut rt, Key::Escape);
    settle(&mut rt);
    tap(&mut rt, "side-glance");
    assert!(has(&rt, "panel-fuel"));
    assert_eq!(asked(&fake), 1, "a fresh second opening makes no read");
    rt.update(|_, tx| tx.focus("panel-full", true));
    fake.hold_reads("/api/system");
    rt.update(|st, _| st.device.now = || NOW + 60_000);
    rt.frame(1.0 / 60.0);
    let watch = fake.clone();
    until(&mut rt, move |_| asked(&watch) == 2);
    assert!(has(&rt, "panel-as-of") && has(&rt, "panel-fuel"));
    fake.release_reads();
    until(&mut rt, |st| {
        st.last
            .system(KEPT)
            .is_some_and(|(at, _)| at == NOW + 60_000)
    });
    assert_eq!(
        focused(&rt).as_deref(),
        Some("panel-full"),
        "a new read keeps focus"
    );
    press(&mut rt, Key::Escape);
    rt.update(|st, _| st.device.now = || NOW + 120_000);
    settle(&mut rt);
    assert_eq!(asked(&fake), 2, "a closed panel makes no scheduled read");
}

#[test]
fn a_failed_prefetch_is_not_retried_until_open_and_retry_works_without_a_kept_read() {
    let fake = console(SYSTEM);
    fake.fail_reads("/api/system", Some(500));
    let mut rt = home_on(&fake, WIDE);
    let asked = |fake: &Fake| {
        fake.asked()
            .iter()
            .filter(|u| u.ends_with("/api/system"))
            .count()
    };
    let watch = fake.clone();
    until(&mut rt, move |_| {
        watch.answered().iter().any(|u| u.ends_with("/api/system"))
    });
    settle(&mut rt);
    assert_eq!(asked(&fake), 1);
    fake.hold_reads("/api/system");
    tap(&mut rt, "side-glance");
    until(&mut rt, |_| fake.blocked() == 1);
    assert!(has(&rt, "panel-loading"));
    assert!(!has(&rt, "panel-failed") && !has(&rt, "panel-retry"));
    fake.release_reads();
    until(&mut rt, |st| st.system_panel.landed());
    settle(&mut rt);
    assert!(has(&rt, "panel-failed") && has(&rt, "panel-retry"));
    assert_eq!(asked(&fake), 2);
    fake.fail_reads("/nothing", None);
    fake.hold_reads("/api/system");
    click(&mut rt, "panel-retry");
    until(&mut rt, |_| fake.blocked() == 1);
    assert!(has(&rt, "panel-loading"));
    assert!(!has(&rt, "panel-failed") && !has(&rt, "panel-retry"));
    fake.release_reads();
    until(&mut rt, |st| st.system_panel.landed());
    settle(&mut rt);
    assert!(has(&rt, "panel-fuel") && !has(&rt, "panel-failed"));
    assert_eq!(asked(&fake), 3);
}

#[test]
fn prefetch_waits_for_restore_and_homes_first_lists() {
    use crate::client::{Answer, Fetch, NoAnswer};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Condvar, Mutex};

    struct RestoreGate {
        fake: Arc<Fake>,
        restoring: AtomicBool,
        system_reads: AtomicUsize,
        release: (Mutex<bool>, Condvar),
    }
    impl Fetch for RestoreGate {
        fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
            if url.ends_with("/api/system") {
                self.system_reads.fetch_add(1, Ordering::SeqCst);
            }
            self.fake.get(url)
        }
        fn set_token(&self, origin: &str, token: Option<String>) {
            self.restoring.store(true, Ordering::SeqCst);
            let released = self.release.0.lock().unwrap();
            let _ = self
                .release
                .1
                .wait_timeout_while(released, std::time::Duration::from_secs(10), |r| !*r)
                .unwrap();
            self.fake.set_token(origin, token);
        }
    }
    let fake = console(SYSTEM);
    let nav = crate::client::nav::get(&*fake, KEPT).unwrap();
    fake.require_session("session");
    fake.require_reader();
    fake.hold_reads("/api/needs-you");
    fake.hold_reads_also("/api/inbox");
    let gate = Arc::new(RestoreGate {
        fake: fake.clone(),
        restoring: AtomicBool::new(false),
        system_reads: AtomicUsize::new(0),
        release: (Mutex::new(false), Condvar::new()),
    });
    // Keep Home on top while restore is held: a wide layout may open a channel beside it.
    let mut rt = runtime(&fake, rune::prefs::Prefs::memory(), PHONE);
    let fetch = gate.clone();
    rt.update(move |st, _| {
        st.prefs.set("origin", KEPT).unwrap();
        st.keychain
            .write(&super::signin::service(KEPT), KEPT, b"session")
            .unwrap();
        st.fetch = fetch;
        super::reset(st, Screen::Home(home::Home::ready(KEPT.into(), nav)));
        super::signin::restore(st);
    });
    until(&mut rt, |_| gate.restoring.load(Ordering::SeqCst));
    settle(&mut rt);
    assert_eq!(
        gate.system_reads.load(Ordering::SeqCst),
        0,
        "no System read before restore"
    );
    *gate.release.0.lock().unwrap() = true;
    gate.release.1.notify_all();
    until(&mut rt, |_| fake.blocked() == 2);
    settle(&mut rt);
    assert_eq!(
        gate.system_reads.load(Ordering::SeqCst),
        0,
        "wait for Home's lists"
    );
    fake.release_reads();
    until(&mut rt, |st| st.last.system(KEPT).is_some());
    assert_eq!(gate.system_reads.load(Ordering::SeqCst), 1);
    tap(&mut rt, "home-glance");
    assert!(has(&rt, "panel-fuel") && !has(&rt, "panel-loading"));
}

#[test]
fn prefetch_requires_a_signed_in_home_and_an_address() {
    let fake = console(SYSTEM);
    let mut rt = runtime(&fake, rune::prefs::Prefs::memory(), WIDE);
    settle(&mut rt);
    assert!(!fake.asked().iter().any(|u| u.ends_with("/api/system")));

    let fake = console(SYSTEM);
    fake.require_session("session");
    fake.require_reader();
    let mut rt = runtime(&fake, kept(KEPT), WIDE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, |st| st.signin.ended());
    settle(&mut rt);
    assert!(!fake.asked().iter().any(|u| u.ends_with("/api/system")));
}

#[test]
fn a_later_page_read_clears_panel_failure_and_restores_its_schedule() {
    let fake = console(SYSTEM);
    let mut rt = home_on(&fake, WIDE);
    until(&mut rt, |st| st.last.system(KEPT).is_some());
    rt.update(|st, _| super::system::open(st));
    until(&mut rt, page_settled);
    rt.update(|st, _| st.device.now = || NOW + 60_000);
    fake.fail_reads("/api/system", Some(500));
    open(&mut rt, "side-glance");
    assert!(has(&rt, "panel-retry") && has(&rt, "panel-as-of"));
    fake.fail_reads("/nothing", None);
    fake.serve("/api/system", PAUSED);
    rt.update(|st, _| super::system::refresh(st));
    until(&mut rt, page_settled);
    settle(&mut rt);
    assert!(says(&rt, "Paused"));
    assert!(!has(&rt, "panel-retry") && !has(&rt, "panel-as-of"));
    let before = fake
        .asked()
        .iter()
        .filter(|u| u.ends_with("/api/system"))
        .count();
    fake.hold_reads("/api/system");
    rt.update(|st, _| st.device.now = || NOW + 120_000);
    rt.frame(1.0 / 60.0);
    let watch = fake.clone();
    until(&mut rt, move |_| {
        watch
            .asked()
            .iter()
            .filter(|u| u.ends_with("/api/system"))
            .count()
            > before
    });
    assert!(has(&rt, "panel-as-of"));
    fake.release_reads();
    until(&mut rt, |st| st.system_panel.landed());
}

#[test]
fn page_and_panel_use_each_others_last_read() {
    let (fake, mut rt) = panel(SYSTEM, WIDE);
    press(&mut rt, Key::Escape);
    settle(&mut rt);
    fake.hold_next_read("/api/system", PAUSED);
    rt.update(|st, _| super::system::open(st));
    assert!(
        read(&mut rt, |st| matches!(
            super::system::shown(st).unwrap().read,
            super::system::Read::Ready(_)
        )),
        "the page immediately draws the panel's read"
    );
    let watch = fake.clone();
    until(&mut rt, move |_| {
        watch
            .asked()
            .iter()
            .filter(|u| u.ends_with("/api/system"))
            .count()
            >= 2
    });
    fake.release_next_read();
    until(&mut rt, page_settled);
    tap(&mut rt, "side-glance");
    settle(&mut rt);
    assert!(says(&rt, "Paused"), "the panel draws the page's read");
    assert_eq!(
        fake.asked()
            .iter()
            .filter(|u| u.ends_with("/api/system"))
            .count(),
        2
    );
}

#[test]
fn an_answer_for_a_changed_address_is_not_drawn_or_kept() {
    let fake = console(SYSTEM);
    let mut rt = home_on(&fake, WIDE);
    until(&mut rt, |st| st.last.system(KEPT).is_some());
    rt.update(|st, _| st.device.now = || NOW + 60_000);
    fake.hold_next_read("/api/system", PAUSED);
    let before = fake
        .asked()
        .iter()
        .filter(|u| u.ends_with("/api/system"))
        .count();
    tap(&mut rt, "side-glance");
    let watch = fake.clone();
    until(&mut rt, move |_| {
        watch
            .asked()
            .iter()
            .filter(|u| u.ends_with("/api/system"))
            .count()
            > before
    });
    rt.update(|st, _| st.prefs.set("origin", "http://other.example").unwrap());
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "panel-fuel"));
    fake.release_next_read();
    until(&mut rt, |st| {
        st.last.system("http://other.example").is_some()
    });
    settle(&mut rt);
    assert!(!says(&rt, "Paused"));
    assert_eq!(read(&mut rt, |st| st.last.system(KEPT).unwrap().0), NOW);
}

#[test]
fn at_the_largest_text_size_it_scrolls_to_open_full_page() {
    for size in [(900.0, 600.0), MAC, PHONE] {
        let fake = console(TROUBLE);
        let mut rt = home_on(&fake, size);
        rt.set_system_text_scale(3.0);
        settle(&mut rt);
        scroll_to(&mut rt, glyph(size));
        open(&mut rt, glyph(size));
        scroll_to(&mut rt, "panel-full");
        let e = element(&rt, "panel-full").unwrap();
        assert!((e.visible[3] - e.rect[3]).abs() < 1.0, "{size:?}: {e:?}");
        click(&mut rt, "panel-full");
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::System(_))));
    }
}

#[test]
fn the_panel_is_drawn_on_the_phone_and_the_mac_light_and_dark() {
    for (size, on) in [(PHONE, "phone"), (MAC, "mac")] {
        for (body, name) in [(fuel(), "running"), (TROUBLE.to_owned(), "trouble")] {
            for (dark, shade) in [(false, "light"), (true, "dark")] {
                let (_, mut rt) = panel(&body, size);
                rt.set_system_dark(dark);
                settle(&mut rt);
                // The dimmed background samples differently on macOS behind this popover.
                let drawing =
                    if size == MAC && name == "running" && dark && cfg!(target_os = "macos") {
                        "system-panel-running-mac-dark-macos".to_owned()
                    } else {
                        format!("system-panel-{name}-{on}-{shade}")
                    };
                compare(&mut rt, &drawing);
            }
        }
        let fake = console(SYSTEM);
        fake.fail_reads("/api/system", Some(500));
        let mut rt = home_on(&fake, size);
        open(&mut rt, glyph(size));
        // Rune bundles unhinted Inter off macOS (beab7b75). The dimmed
        // Surveyor glyph samples a different ink shade; keep both exact drawings.
        let host = if size == MAC && cfg!(target_os = "linux") {
            "mac-linux"
        } else {
            on
        };
        compare(&mut rt, &format!("system-panel-failed-{host}"));
    }
}
