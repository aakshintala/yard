//! System as console-api.md's "System" draws it, Pause and Resume, and hiding a channel.

use std::sync::Arc;

use rune::{Key, Runtime, TextEdit};
use serde_json::{Value, json};

use super::system::{Read, find};
use super::{Screen, State, home};
use crate::fixtures::Fake;
use crate::fixtures::system::{PAUSED, QUIET, QUOTA, SYSTEM, TROUBLE};
use crate::ui_tests::{
    DAY, KEPT, NOW, PHONE, WIDE, compare, has, home_settled, kept, press, read, rect, runtime,
    runtime_on, texts, until,
};

mod projections;
mod stalled;

/// Whether System has both its reads and nothing in flight.
pub(crate) fn settled(st: &State) -> bool {
    find_ref(st).is_some_and(|s| {
        !matches!(s.read, Read::Loading) && !s.busy() && s.rounds_landed() && !s.acting
    })
}

fn find_ref(st: &State) -> Option<&super::system::System> {
    st.open().find_map(|s| match s {
        Screen::System(s) => Some(s),
        _ => None,
    })
}

fn home_on(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt
}

/// System opened over `body`, drawn.
pub(crate) fn system(body: &str, size: (f32, f32)) -> (Arc<Fake>, Runtime<State>) {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/system", body);
    let rt = home_on(&fake, size);
    (fake, opened(rt))
}

fn opened(mut rt: Runtime<State>) -> Runtime<State> {
    rt.update(|st, _| super::system::open(st));
    until(&mut rt, settled);
    rt.frame(1.0 / 60.0);
    rt
}

/// The device's clock for the tests that move it.
static CLOCK: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(NOW);

fn clock() -> i64 {
    CLOCK.load(std::sync::atomic::Ordering::SeqCst)
}

/// `body` with `edit` applied to it.
pub(super) fn edited(body: &str, edit: impl FnOnce(&mut Value)) -> String {
    let mut v: Value = serde_json::from_str(body).unwrap();
    edit(&mut v);
    v.to_string()
}

/// Whether the element keyed `key` is inside the System list's window.
fn in_window(rt: &Runtime<State>, key: &str) -> bool {
    let [_, top, _, h] = rect(rt, key);
    let [_, list_top, _, list_h] = rect(rt, "system-list");
    top >= list_top && top + h <= list_top + list_h
}

/// The key of the Needs attention row that says `says`.
fn attention_row(rt: &Runtime<State>, says: &str) -> String {
    crate::ui_tests::on_screen(rt)
        .into_iter()
        .filter(|e| !e.exiting)
        .find(|e| {
            e.key
                .as_deref()
                .is_some_and(|k| k.starts_with("attention-"))
                && e.label.as_deref().is_some_and(|l| l.starts_with(says))
        })
        .and_then(|e| e.key)
        .unwrap_or_else(|| panic!("no attention row {says:?}: {:?}", texts(rt)))
}

/// The id of the ticket page on top, if one is.
fn top_ticket(rt: &mut Runtime<State>) -> Option<String> {
    read(rt, |st| match st.top() {
        Screen::Ticket(t) => Some(t.id.clone()),
        _ => None,
    })
}

/// Opens the tab `name`: "overview", "work", "machines" or "fuel".
pub(crate) fn tab(rt: &mut Runtime<State>, name: &str) {
    click(rt, &format!("system-tab-{name}"));
    rt.frame(1.0 / 60.0);
}

pub(crate) fn click(rt: &mut Runtime<State>, key: &str) {
    assert!(has(rt, key), "no {key}: {:?}", texts(rt));
    let target = key.to_owned();
    rt.update(move |_, tx| tx.scroll_into_view_in("system-list", &target));
    rt.frame(1.0 / 60.0);
    crate::ui_tests::click(rt, key);
}

pub(super) fn shows(rt: &Runtime<State>, words: &str) -> bool {
    texts(rt).iter().any(|t| t == words)
}

fn sent(fake: &Fake, tail: &str) -> Vec<Value> {
    fake.written()
        .into_iter()
        .filter(|(_, url, _)| url.ends_with(tail))
        .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
        .collect()
}

#[test]
fn each_read_is_drawn_on_the_phone_light() {
    each_read_is_drawn(false, PHONE, "phone");
}

#[test]
fn each_read_is_drawn_on_the_phone_dark() {
    each_read_is_drawn(true, PHONE, "phone");
}

#[test]
fn each_read_is_drawn_on_the_mac_light() {
    each_read_is_drawn(false, WIDE, "mac");
}

#[test]
fn each_read_is_drawn_on_the_mac_dark() {
    each_read_is_drawn(true, WIDE, "mac");
}

fn each_read_is_drawn(dark: bool, size: (f32, f32), on: &str) {
    // This variant of Quota has one subscription whose fuel
    // lasts, one that runs out before its reset, and one with no rate (D-304: Fuel's runway).
    let runway = edited(QUOTA, |v| {
        v["quota"][0]["rate_per_day"] = 5.0.into();
        v["quota"][0]["resets_at"] = (NOW + 2 * DAY).into();
        v["quota"][0]["at_reset"] = 48.into();
        v["quota"][1]["rate_per_day"] = 20.0.into();
        v["quota"][1]["resets_at"] = (NOW + 3 * DAY).into();
        v["quota"][1]["at_reset"] = (-48).into();
        v["quota"][1]["runs_out_at"] = (NOW + 3 * DAY / 5).into();
        v["quota"][2]["rate_per_day"] = Value::Null;
        v["quota"][2]["at_reset"] = Value::Null;
        v["quota"][2]["runs_out_at"] = Value::Null;
        v["quota"][2]["resets_at"] = serde_json::Value::Null;
    });
    let mut drawn = Vec::new();
    let mut drawings = Vec::new();
    for (body, name) in [
        (SYSTEM, "running"),
        (TROUBLE, "trouble"),
        (PAUSED, "paused"),
        (QUOTA, "quota"),
        (QUIET, "quiet"),
        (runway.as_str(), "runway"),
    ] {
        for dark in [dark] {
            drawn.push((name, on));
            let (_, mut rt) = system(body, size);
            // Both reads landed whole: a read taken as failed would draw the page dimmed.
            assert!(
                read(&mut rt, |st| find_ref(st)
                    .is_some_and(|s| s.failed_at.is_none() && !s.rounds_failed)),
                "{name} {on}: a read failed before the drawing"
            );
            rt.set_system_dark(dark);
            rt.frame(1.0 / 60.0);
            let shade = if dark { "dark" } else { "light" };
            assert_eq!(
                has(&rt, "system-resume"),
                name == "paused",
                "{name} {on}: Resume only while paused"
            );
            for key in [
                "system-word",
                "system-more",
                "system-sentence",
                "system-vitals",
                "system-facts",
            ] {
                assert!(has(&rt, key), "{name} {on}: no {key}");
            }
            let drawing = format!("system-{name}-{on}-{shade}");
            compare(&mut rt, &drawing);
            drawings.push(drawing);
            if name == "runway" {
                assert!(
                    !texts(&rt)
                        .iter()
                        .any(|t| t.contains("Codex Weekly runs out")),
                    "{on} {shade}: subscription appeared in attention"
                );
                tab(&mut rt, "fuel");
                // Each subscription has its bar, the one whose rate is not known too.
                rt.update(|_, tx| tx.scroll_into_view_in("system-list", "system-fuel"));
                rt.frame(1.0 / 60.0);
                assert!(has(&rt, "fuel-Claude-runway") && has(&rt, "fuel-Codex-runway"));
                assert!(has(&rt, "fuel-Muse-runway"));
                for words in ["lasts, 48% to spare", "runs out Thu"] {
                    assert!(
                        texts(&rt)
                            .iter()
                            .any(|t| t.starts_with(words) || t.contains(words)),
                        "{on} {shade}: no {words:?}: {:?}",
                        texts(&rt)
                    );
                }
            }
            // Each tab is compared where its section is on screen.
            for (key, on_tab, part) in [
                ("system-attention", "overview", "attention"),
                ("system-machines", "machines", "machines"),
                ("system-work", "work", "work"),
                ("system-fuel", "fuel", "fuel"),
            ] {
                tab(&mut rt, on_tab);
                assert_eq!(
                    has(&rt, "system-resume"),
                    name == "paused",
                    "{name} {on} {on_tab}: Resume on every tab while paused"
                );
                let target = key.to_owned();
                rt.update(move |_, tx| tx.scroll_into_view_in("system-list", &target));
                rt.frame(1.0 / 60.0);
                assert!(has(&rt, key), "{name} {on}: no {key}");
                assert!(in_window(&rt, key), "{name} {on}: {key} is off screen");
                let drawing = format!("system-{name}-{on}-{shade}-{part}");
                compare(&mut rt, &drawing);
                drawings.push(drawing);
            }
            if body == SYSTEM {
                // Work's other two lists, each drawn while on screen.
                tab(&mut rt, "work");
                for (button, part) in [("work-parked", "parked"), ("work-waiting", "waiting")] {
                    click(&mut rt, button);
                    titles_are_readable(&rt, on, part);
                    let drawing = format!("system-{name}-{on}-{shade}-work-{part}");
                    compare(&mut rt, &drawing);
                    drawings.push(drawing);
                }
            }
            assert!(!has(&rt, "system-start") && !has(&rt, "system-last-known"));
        }
    }
    assert_eq!(
        drawn,
        ["running", "trouble", "paused", "quota", "quiet", "runway"]
            .into_iter()
            .map(|name| (name, on))
            .collect::<Vec<_>>(),
        "each read must be drawn on the device"
    );
    let shade = if dark { "dark" } else { "light" };
    let mut expected = Vec::new();
    for name in ["running", "trouble", "paused", "quota", "quiet", "runway"] {
        let base = format!("system-{name}-{on}-{shade}");
        expected.push(base.clone());
        for part in ["attention", "machines", "work", "fuel"] {
            expected.push(format!("{base}-{part}"));
        }
        if name == "running" {
            for part in ["parked", "waiting"] {
                expected.push(format!("{base}-work-{part}"));
            }
        }
    }
    assert_eq!(drawings, expected, "every drawing must be compared");
}

/// Each ticket in Work's list of `part` shows its title with width, and every word of its row sits
/// inside the window (finding 3224: on the phone the cause, taker and age took the title's width).
fn titles_are_readable(rt: &Runtime<State>, on: &str, part: &str) {
    let all: Value = serde_json::from_str(SYSTEM).unwrap();
    let kind = |k: &str| {
        if part == "parked" {
            k == "owner" || k == "role"
        } else {
            k == "ready"
        }
    };
    let titles: Vec<&str> = all["waiting"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|w| kind(w["kind"].as_str().unwrap_or_default()))
        .map(|w| w["title"].as_str().unwrap())
        .collect();
    assert!(!titles.is_empty(), "no {part} rows to check");
    let window = if on == "phone" { PHONE.0 } else { WIDE.0 };
    let drawn = crate::ui_tests::on_screen(rt);
    for title in titles {
        let e = drawn
            .iter()
            .filter(|e| !e.exiting)
            .find(|e| e.text.as_deref() == Some(title))
            .unwrap_or_else(|| panic!("{on} {part}: no title {title:?}"));
        assert!(
            e.rect[2] > 40.0,
            "{on} {part}: {title:?} is {} wide",
            e.rect[2]
        );
        assert!(
            e.rect[0] + e.rect[2] <= window,
            "{on} {part}: {title:?} runs past the window"
        );
    }
    for key in drawn.iter().filter(|e| !e.exiting).filter(|e| {
        e.key
            .as_deref()
            .is_some_and(|k| k.starts_with(&format!("{part}-")))
    }) {
        assert!(
            key.rect[0] + key.rect[2] <= window + 0.5,
            "{on} {part}: a row runs past the window: {:?}",
            key.key
        );
    }
    // The row's words each end inside the window, the age among them.
    if on == "phone" {
        for e in drawn.iter().filter(|e| !e.exiting && e.text.is_some()) {
            let [x, y, w, _] = e.rect;
            let [_, top, _, h] = rect(rt, "system-list");
            if y >= top && y <= top + h {
                assert!(
                    x + w <= window + 0.5,
                    "{part}: {:?} ends at {}",
                    e.text,
                    x + w
                );
            }
        }
    }
}

#[test]
fn the_head_says_the_state_in_one_word_and_more_opens_pause() {
    let (_, mut rt) = system(SYSTEM, WIDE);
    assert!(shows(&rt, "System") && shows(&rt, "running"));
    click(&mut rt, "system-more");
    assert!(has(&rt, "system-menu-pause") && shows(&rt, "Pause Yard…"));
    click(&mut rt, "system-menu-pause");
    assert!(read(&mut rt, |st| find_ref(st)
        .is_some_and(|s| s.pause.is_some())));
    let (_, rt) = system(PAUSED, WIDE);
    assert!(shows(&rt, "paused"));
}

#[test]
fn the_pause_sheet_sends_its_reason_or_none_and_is_off_over_200_bytes() {
    let (fake, mut rt) = system(SYSTEM, PHONE);
    click(&mut rt, "system-more");
    click(&mut rt, "system-menu-pause");
    for words in [
        "Pause Yard",
        "Nothing new starts; running jobs finish.",
        "Why (optional)",
        "Cancel",
        "Pause",
    ] {
        assert!(shows(&rt, words), "no {words:?}: {:?}", texts(&rt));
    }
    let labels: Vec<String> = crate::ui_tests::on_screen(&rt)
        .into_iter()
        .filter_map(|e| e.label)
        .collect();
    assert!(labels.iter().any(|l| l == "Why (optional)"), "{labels:?}");
    assert!(!has(&rt, "pause-over"));
    compare(&mut rt, "system-pause-sheet");

    rt.update(|st, _| find(st).unwrap().pause = Some(TextEdit::new("é".repeat(101))));
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "pause-over") && shows(&rt, "At most 200 bytes"));
    compare(&mut rt, "system-pause-over");
    crate::ui_tests::tap(&mut rt, "pause-go");
    rt.frame(1.0 / 60.0);
    assert!(
        sent(&fake, "/api/actions/pause").is_empty(),
        "Pause is off over the limit"
    );

    // One space and 200 bytes is 201 typed: the sheet says over, and Enter sends nothing either.
    rt.update(|st, _| {
        find(st).unwrap().pause = Some(TextEdit::new(format!(" {}", "a".repeat(200))));
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "pause-over"));
    crate::ui_tests::tap(&mut rt, "pause-why");
    rt.frame(1.0 / 60.0);
    press(&mut rt, Key::Enter);
    rt.frame(1.0 / 60.0);
    assert!(
        sent(&fake, "/api/actions/pause").is_empty(),
        "Enter is off over the limit"
    );
    assert!(read(&mut rt, |st| find_ref(st).is_some_and(|s| !s.acting)));

    rt.update(|st, _| find(st).unwrap().pause = Some(TextEdit::new("  deploy window  ")));
    rt.frame(1.0 / 60.0);
    crate::ui_tests::tap(&mut rt, "pause-go");
    until(&mut rt, |st| {
        settled(st) && find_ref(st).is_some_and(|s| s.pause.is_none())
    });
    assert_eq!(
        sent(&fake, "/api/actions/pause"),
        [json!({ "reason": "deploy window" })]
    );

    click(&mut rt, "system-more");
    click(&mut rt, "system-menu-pause");
    crate::ui_tests::tap(&mut rt, "pause-go");
    until(&mut rt, |st| {
        settled(st) && find_ref(st).is_some_and(|s| s.pause.is_none())
    });
    assert_eq!(sent(&fake, "/api/actions/pause")[1], json!({}));

    click(&mut rt, "system-more");
    click(&mut rt, "system-menu-pause");
    crate::ui_tests::tap(&mut rt, "pause-cancel");
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "pause-why"));
    assert_eq!(sent(&fake, "/api/actions/pause").len(), 2);
}

#[test]
fn paused_says_who_and_why_and_without_a_reason_drops_it() {
    let (_, rt) = system(PAUSED, WIDE);
    let said: Vec<String> = texts(&rt)
        .into_iter()
        .filter(|t| t.starts_with("Yard is paused: "))
        .collect();
    assert_eq!(said.len(), 1, "{:?}", texts(&rt));
    assert!(
        said[0].contains("paused it, “")
            && said[0].ends_with("Nothing new starts; running jobs finish.")
    );
    let mut sys: Value = serde_json::from_str(PAUSED).unwrap();
    sys["launching"]["reason"] = Value::Null;
    let (_, rt) = system(&sys.to_string(), WIDE);
    assert!(
        texts(&rt).iter().any(|t| t.starts_with("Yard is paused: ")
            && t.ends_with(" paused it. Nothing new starts; running jobs finish.")),
        "{:?}",
        texts(&rt)
    );
}

#[test]
fn resume_sends_and_a_confirm_asks_again_with_its_reasons() {
    let (fake, mut rt) = system(PAUSED, WIDE);
    fake.answer_writes(
        409,
        r#"{"error":"confirm","detail":["main is red in yard"]}"#,
    );
    click(&mut rt, "system-resume");
    until(&mut rt, |st| {
        settled(st) && find_ref(st).is_some_and(|s| s.resume.is_some())
    });
    rt.frame(1.0 / 60.0);
    assert!(shows(&rt, "Resume Yard?") && shows(&rt, "main is red in yard"));
    compare(&mut rt, "system-resume-confirm");
    fake.answer_writes(200, r#"{"ok":true}"#);
    crate::ui_tests::tap(&mut rt, "resume-go");
    until(&mut rt, |st| {
        settled(st) && find_ref(st).is_some_and(|s| s.resume.is_none())
    });
    assert_eq!(
        sent(&fake, "/api/actions/resume"),
        [json!({}), json!({ "confirm": true })]
    );
}

/// Leaves System and opens it again, as another screen.
fn reopened(rt: &mut Runtime<State>) {
    rt.update(|st, _| crate::ui::back(st));
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    assert!(read(rt, |st| find_ref(st).is_none()), "System was left");
    rt.update(|st, _| super::system::open(st));
    until(rt, settled);
    rt.frame(1.0 / 60.0);
}

fn release_and_wait(rt: &mut Runtime<State>, fake: &Fake) {
    let seen = crate::ui::posted::count();
    fake.release_writes();
    assert!(
        crate::ui::posted::wait_past(seen, std::time::Duration::from_secs(10)),
        "no answer was posted after the writes were released"
    );
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
}

#[test]
fn a_late_sign_in_refusal_of_a_resume_does_not_resume_the_system_opened_since() {
    let (fake, mut rt) = system(PAUSED, WIDE);
    fake.answer_writes(401, r#"{"ok":false,"error":"sign_in"}"#);
    fake.hold_writes();
    click(&mut rt, "system-resume");
    assert!(fake.wait_for_writes(1, std::time::Duration::from_secs(10)));
    reopened(&mut rt);
    release_and_wait(&mut rt, &fake);
    assert!(
        !read(&mut rt, |st| st.signin.open),
        "an old refusal opened sign-in on the page opened since"
    );
    assert_eq!(sent(&fake, "/api/actions/resume").len(), 1);
    assert!(read(&mut rt, |st| find_ref(st)
        .is_some_and(|s| !s.acting && s.note.is_none())));
}

#[test]
fn a_late_answer_to_a_pause_does_not_close_the_sheet_opened_since() {
    let (fake, mut rt) = system(SYSTEM, WIDE);
    click(&mut rt, "system-more");
    click(&mut rt, "system-menu-pause");
    fake.answer_writes(200, r#"{"ok":true}"#);
    fake.hold_writes();
    crate::ui_tests::tap(&mut rt, "pause-go");
    assert!(fake.wait_for_writes(1, std::time::Duration::from_secs(10)));
    reopened(&mut rt);
    click(&mut rt, "system-more");
    click(&mut rt, "system-menu-pause");
    assert!(has(&rt, "pause-why"));
    release_and_wait(&mut rt, &fake);
    assert!(
        has(&rt, "pause-why"),
        "an old answer closed the new sheet: {:?}",
        texts(&rt)
    );
    assert!(read(&mut rt, |st| find_ref(st).is_some_and(|s| !s.acting)));
}

#[test]
fn a_late_read_of_an_earlier_system_screen_is_kept_without_replacing_the_new_screen() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/system", SYSTEM);
    let mut rt = home_on(&fake, WIDE);
    until(&mut rt, |st| st.last.system(KEPT).is_some());
    let system_reads = |f: &Fake| {
        f.answered()
            .iter()
            .filter(|u| u.contains("/api/system"))
            .count()
    };
    let baseline = system_reads(&fake);
    // The first screen's read is held, with a distinct answer.
    fake.hold_next_read("/api/system", PAUSED);
    rt.update(|st, _| super::system::open(st));
    let watch = fake.clone();
    until(&mut rt, move |_| {
        watch
            .asked()
            .iter()
            .filter(|u| u.ends_with("/api/system"))
            .count()
            > baseline
    });
    // Left, and the held read answered, with no frame after it: its callback is still to run.
    rt.update(|st, _| crate::ui::back(st));
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        read(&mut rt, |st| find_ref(st).is_none()),
        "System was left"
    );
    let before = read(&mut rt, |st| st.ran);
    fake.release_next_read();
    let start = std::time::Instant::now();
    while system_reads(&fake) <= baseline {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(10),
            "the read was not answered"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // System opened again, as another screen whose own read is held: it counts reads from the
    // same seq 1 as the first did.
    fake.hold_reads("/api/system");
    rt.update(|st, _| super::system::open(st));
    // The old read's callback lands.
    until(&mut rt, |st| st.ran > before);
    assert!(
        read(&mut rt, |st| find_ref(st).is_some_and(|s| match &s.read {
            Read::Ready(sys) => !super::system_page::paused(sys),
            _ => false,
        })),
        "the old screen's answer replaced the new screen's drawing"
    );
    assert!(
        read(&mut rt, |st| st
            .last
            .system(KEPT)
            .is_some_and(|(_, sys)| super::system_page::paused(&sys))),
        "the completed old read is shared until the newer read lands"
    );
    // Its own read lands and is kept.
    fake.release_reads();
    until(&mut rt, settled);
    assert!(read(&mut rt, |st| {
        let origin = find_ref(st).map(|s| s.origin.clone()).unwrap_or_default();
        st.last.system(&origin).is_some()
    }));
}

#[test]
fn work_switches_between_running_parked_and_waiting() {
    let (_, mut rt) = system(SYSTEM, WIDE);
    tab(&mut rt, "work");
    let rows = |rt: &Runtime<State>, lead: &str| {
        crate::ui_tests::on_screen(rt)
            .into_iter()
            .filter(|e| !e.exiting)
            .filter_map(|e| e.key)
            .filter(|k| k.starts_with(lead))
            .count()
    };
    assert!(rows(&rt, "running-") > 0 && rows(&rt, "parked-") == 0);
    for (button, lead) in [
        ("work-parked", "parked-"),
        ("work-waiting", "waiting-"),
        ("work-running", "running-"),
    ] {
        click(&mut rt, button);
        assert!(rows(&rt, lead) > 0, "{button}");
        for other in ["running-", "parked-", "waiting-"]
            .into_iter()
            .filter(|o| *o != lead)
        {
            assert_eq!(rows(&rt, other), 0, "{button} shows {other}");
        }
    }
}

#[test]
fn work_says_the_tickets_in_each_phase_and_the_stopped_ones() {
    let (_, mut rt) = system(SYSTEM, WIDE);
    tab(&mut rt, "work");
    rt.update(|_, tx| tx.scroll_into_view_in("system-list", "system-phases"));
    rt.frame(1.0 / 60.0);
    let all = texts(&rt);
    for words in [
        "Lane or next job",
        "2 waiting, median 4 min, longest 12 min",
        "Writing and fixing",
        "0 waiting",
        "GitHub tests",
        "Waiting to merge",
        "2 stopped",
    ] {
        assert!(all.iter().any(|t| t == words), "no {words:?}: {all:?}");
    }
}

#[test]
fn one_failed_system_read_keeps_the_last_read_without_a_warning() {
    let (fake, mut rt) = system(SYSTEM, WIDE);
    fake.fall_silent();
    rt.update(|st, _| super::system::refresh(st));
    until(&mut rt, |st| find_ref(st).is_some_and(|s| !s.busy()));
    rt.frame(1.0 / 60.0);
    let all = texts(&rt);
    assert!(
        !all.iter()
            .any(|t| t.starts_with("yardd is not answering since ")),
        "one failed read must not show a warning: {all:?}"
    );
}

#[test]
fn system_retries_at_one_and_two_seconds_then_on_the_page_schedule() {
    fn system_requests(fake: &Fake) -> usize {
        fake.asked()
            .iter()
            .filter(|url| url.ends_with("/api/system"))
            .count()
    }
    fn land(rt: &mut Runtime<State>) {
        let start = std::time::Instant::now();
        loop {
            rt.frame(1.0 / 60.0);
            if read(rt, |st| find_ref(st).is_some_and(|s| !s.busy())) {
                return;
            }
            assert!(
                start.elapsed() < std::time::Duration::from_secs(10),
                "System read did not land"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
    let (fake, mut rt) = system(SYSTEM, WIDE);
    // Only System fails: Home's polling must keep its ordinary ten-second schedule.
    fake.serve("/api/system", "not JSON");
    let initial = system_requests(&fake);
    rt.update(|st, _| {
        st.due = Some(st.clock + 10.0);
        super::system::refresh(st);
    });
    land(&mut rt);
    assert_eq!(system_requests(&fake), initial + 1);
    for (delay, expected) in [(1.0, initial + 2), (2.0, initial + 3)] {
        let remaining = read(&mut rt, |st| {
            find_ref(st).unwrap().retry_due().unwrap() - st.clock
        });
        assert!(
            (delay - 0.04..=delay).contains(&remaining),
            "{delay}s retry has {remaining}s remaining"
        );
        rt.frame(remaining - 0.001);
        assert_eq!(
            system_requests(&fake),
            expected - 1,
            "before {delay}s retry"
        );
        assert!(read(&mut rt, |st| find_ref(st).is_some_and(|s| !s.busy())));
        rt.frame(0.002);
        assert!(
            read(&mut rt, |st| find_ref(st).is_some_and(|s| s.busy())),
            "retry at {delay}s"
        );
        land(&mut rt);
        assert_eq!(system_requests(&fake), expected);
    }
    assert!(read(&mut rt, |st| find_ref(st)
        .is_some_and(|s| s.failed_at.is_some())));
    let remaining = read(&mut rt, |st| st.due.unwrap() - st.clock);
    assert!(remaining > 0.001);
    rt.frame(remaining - 0.001);
    assert_eq!(
        system_requests(&fake),
        initial + 3,
        "before the ten-second tick"
    );
    assert!(read(&mut rt, |st| find_ref(st).is_some_and(|s| !s.busy())));
    rt.frame(0.002);
    assert!(
        read(&mut rt, |st| find_ref(st).is_some_and(|s| s.busy())),
        "the ten-second tick"
    );
    land(&mut rt);
    assert_eq!(system_requests(&fake), initial + 4);
}

#[test]
fn system_waits_for_three_failures_and_uses_the_first_failure_time() {
    static FAILURE_CLOCK: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(NOW);
    fn failure_clock() -> i64 {
        FAILURE_CLOCK.load(std::sync::atomic::Ordering::SeqCst)
    }
    let fake = Arc::new(Fake::console());
    fake.serve("/api/system", SYSTEM);
    let mut rt = runtime_on(&fake, kept(KEPT), WIDE, failure_clock);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    let mut rt = opened(rt);
    fake.fall_silent();
    for count in 1..=3 {
        FAILURE_CLOCK.store(
            NOW + (count - 1) * 60_000,
            std::sync::atomic::Ordering::SeqCst,
        );
        rt.update(|st, _| super::system::refresh(st));
        until(&mut rt, |st| find_ref(st).is_some_and(|s| !s.busy()));
        let all = texts(&rt);
        let warning = all
            .iter()
            .find(|t| t.starts_with("yardd is not answering since "));
        if count < 3 {
            assert!(warning.is_none(), "failure {count}: {all:?}");
        } else {
            assert_eq!(
                warning.map(String::as_str),
                Some("yardd is not answering since 2 Dec 12:00. Nothing is running.")
            );
        }
    }
}

#[test]
fn system_success_resets_consecutive_failures() {
    let (fake, mut rt) = system(SYSTEM, WIDE);
    fake.fall_silent();
    for _ in 0..2 {
        rt.update(|st, _| super::system::refresh(st));
        until(&mut rt, |st| find_ref(st).is_some_and(|s| !s.busy()));
    }
    fake.come_back();
    rt.update(|st, _| super::system::refresh(st));
    until(&mut rt, |st| find_ref(st).is_some_and(|s| !s.busy()));
    fake.fall_silent();
    for _ in 0..2 {
        rt.update(|st, _| super::system::refresh(st));
        until(&mut rt, |st| find_ref(st).is_some_and(|s| !s.busy()));
        assert!(
            !texts(&rt)
                .iter()
                .any(|t| t.starts_with("yardd is not answering since "))
        );
    }
}

#[test]
fn system_without_a_read_loads_until_the_third_failure() {
    let fake = Arc::new(Fake::console());
    fake.fail_reads("/api/system", Some(500));
    let mut rt = home_on(&fake, WIDE);
    fake.fall_silent();
    rt.update(|st, _| super::system::open(st));
    for count in 1..=3 {
        if count > 1 {
            rt.update(|st, _| super::system::refresh(st));
        }
        until(&mut rt, |st| find_ref(st).is_some_and(|s| !s.busy()));
        assert_eq!(has(&rt, "system-error"), count == 3);
        if count < 3 {
            assert!(shows(&rt, "Loading"));
        }
    }
}

#[test]
fn a_read_that_fails_keeps_the_last_and_draws_yardd_not_answering() {
    let (fake, mut rt) = system(SYSTEM, WIDE);
    fake.fall_silent();
    rt.update(|st, _| super::system::refresh(st));
    until(&mut rt, |st| {
        find_ref(st).is_some_and(|s| s.failed_at.is_some() && !s.busy())
    });
    rt.frame(1.0 / 60.0);
    let all = texts(&rt);
    assert!(
        all.iter()
            .any(|t| t.starts_with("yardd is not answering since ")),
        "{all:?}"
    );
    assert!(all.iter().any(|t| t.starts_with("Last known at ")));
    assert!(has(&rt, "system-last-known") && has(&rt, "system-start"));
    assert!(!has(&rt, "system-attention"));
    compare(&mut rt, "system-not-answering");
    for (name, key) in [
        ("work", "system-work"),
        ("machines", "system-machines"),
        ("fuel", "system-fuel"),
    ] {
        tab(&mut rt, name);
        let all = texts(&rt);
        assert!(has(&rt, key), "{name}: the last values stay");
        assert_eq!(
            all.iter().filter(|t| t.contains(", as of ")).count(),
            1,
            "{name}: {all:?}"
        );
        assert!(has(&rt, "system-start") && has(&rt, "system-last-known"));
        assert!(!has(&rt, "system-attention"), "{name}");
    }
}

/// The start line of the page drawn when the read fails, over `body`.
fn start_line(body: &str) -> String {
    let (fake, mut rt) = system(body, WIDE);
    fake.fall_silent();
    rt.update(|st, _| super::system::refresh(st));
    until(&mut rt, |st| {
        find_ref(st).is_some_and(|s| s.failed_at.is_some() && !s.busy())
    });
    rt.frame(1.0 / 60.0);
    texts(&rt)
        .into_iter()
        .find(|t| t.starts_with("Start it on "))
        .unwrap_or_default()
}

#[test]
fn the_start_line_counts_running_jobs_not_tickets() {
    // Three tickets run in the fixture, on hosts using four job slots: four jobs.
    let said = start_line(SYSTEM);
    assert!(
        said.ends_with(" The 4 running jobs pick up where they left off."),
        "{said}"
    );
    // A held lane has a ticket and no job; one job on one ticket reads in the singular.
    let one = start_line(&edited(SYSTEM, |v| {
        v["hosts"][0]["jobs_busy"] = 1.into();
        v["hosts"][1]["jobs_busy"] = 0.into();
    }));
    assert!(
        one.ends_with(" The 1 running job picks up where it left off."),
        "{one}"
    );
    let none = start_line(&edited(SYSTEM, |v| {
        v["hosts"][0]["jobs_busy"] = 0.into();
        v["hosts"][1]["jobs_busy"] = 0.into();
    }));
    assert!(
        none.starts_with("Start it on ") && !none.contains("running job"),
        "{none}"
    );
}

/// The nav with `slug` hidden.
fn hiding(fake: &Fake, slug: &str) {
    let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
    for w in nav["works"].as_array_mut().unwrap() {
        w["hidden"] = (w["slug"] == slug).into();
    }
    fake.serve("/api/nav", nav.to_string());
}

#[test]
fn hide_is_under_more_on_a_channel_and_sends_hidden() {
    let fake = Arc::new(Fake::console());
    let mut rt = home_on(&fake, WIDE);
    assert!(!has(&rt, "channels-hidden"));
    crate::ui_tests::tap(&mut rt, "channel-flaky-tests");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if c.nav.is_some()),
    );
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "channel-more") && !has(&rt, "channel-show"));
    crate::ui_tests::tap(&mut rt, "channel-more");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "channel-hide"));
    compare(&mut rt, "channel-hide-menu");
    crate::ui_tests::tap(&mut rt, "channel-hide");
    let mut tries = 0;
    while sent(&fake, "/hidden").is_empty() && tries < 200 {
        rt.frame(1.0 / 60.0);
        tries += 1;
    }
    let urls: Vec<String> = fake.written().into_iter().map(|(_, u, _)| u).collect();
    assert!(
        urls.iter()
            .any(|u| u.ends_with("/api/works/flaky-tests/hidden")),
        "{urls:?}"
    );
    assert_eq!(sent(&fake, "/hidden"), [json!({ "hidden": true })]);
}

#[test]
fn a_channels_top_has_a_hash_before_the_name_and_the_more_glyph() {
    for (size, hash) in [(crate::ui_tests::PHONE, "# "), (WIDE, "#")] {
        let fake = Arc::new(Fake::console());
        let mut rt = home_on(&fake, size);
        crate::ui_tests::tap(&mut rt, "channel-flaky-tests");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Channel(c) if c.nav.is_some()),
        );
        rt.frame(1.0 / 60.0);
        let name = read_with(&mut rt, |st| match st.top() {
            Screen::Channel(c) => c.place.title(),
            _ => String::new(),
        });
        let title = format!("{hash}{name}");
        assert!(
            texts(&rt).contains(&title),
            "no {title:?}: {:?}",
            texts(&rt)
        );
        crate::ui::icons::assert_glyph(&rt, "channel-more", "More");
        assert_three_dots(&mut rt, "channel-more");
    }
}

/// Asserts the icon inside the element keyed `key` renders as three dots in a row: ink at each
/// dot of `icons::MORE`'s 24-unit box, none between them, above or below.
fn assert_three_dots(rt: &mut Runtime<State>, key: &str) {
    let button = rect(rt, key);
    let [x, y, w, h] = crate::ui_tests::on_screen(rt)
        .into_iter()
        .find(|e| {
            e.role == "icon"
                && e.rect[0] >= button[0]
                && e.rect[1] >= button[1]
                && e.rect[0] + e.rect[2] <= button[0] + button[2]
                && e.rect[1] + e.rect[3] <= button[1] + button[3]
        })
        .unwrap_or_else(|| panic!("{key} draws no icon"))
        .rect;
    let screen = rect(rt, "kit-root");
    let (width, _, rgba) = rt
        .capture_subtree_pixels("kit-root")
        .expect("the screen renders with no window")
        .to_rgba()
        .expect("the render has pixels");
    let scale = width as f32 / screen[2];
    let at = |u: f32, v: f32| {
        let px = ((x + u / 24.0 * w - screen[0]) * scale) as u32;
        let py = ((y + v / 24.0 * h - screen[1]) * scale) as u32;
        let i = ((py * width + px) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2]]
    };
    let ground = at(1.0, 1.0);
    let inked = |u, v| {
        let apart: i32 = at(u, v)
            .iter()
            .zip(ground)
            .map(|(a, b)| (*a as i32 - b as i32).abs())
            .sum();
        apart > 60
    };
    for u in [5.0, 12.0, 19.0] {
        assert!(inked(u, 12.0), "{key}: no dot at {u}");
    }
    for (u, v) in [(8.5, 12.0), (15.5, 12.0), (12.0, 5.0), (12.0, 19.0)] {
        assert!(!inked(u, v), "{key}: ink at ({u}, {v}), not a dot");
    }
}

/// The channel `flaky-tests` open from Home, its nav read.
fn flaky(fake: &Arc<Fake>) -> Runtime<State> {
    let mut rt = home_on(fake, WIDE);
    crate::ui_tests::tap(&mut rt, "channel-flaky-tests");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if c.nav.is_some()),
    );
    rt.frame(1.0 / 60.0);
    rt
}

/// Whether the open channel shows `flaky-tests` as hidden, and the line under its header.
fn channel_state(rt: &mut Runtime<State>) -> (bool, Option<String>) {
    let hidden = |st: &State| match st.top() {
        Screen::Channel(c) => c
            .nav
            .as_ref()
            .and_then(|n| n.works.iter().find(|w| w.slug == "flaky-tests"))
            .map(|w| w.hidden),
        _ => None,
    };
    let line = |st: &State| match st.top() {
        Screen::Channel(c) => c.line.clone(),
        _ => None,
    };
    (read(rt, |st| hidden(st) == Some(true)), read_with(rt, line))
}

fn read_with<T>(rt: &mut Runtime<State>, get: impl Fn(&State) -> T) -> T {
    let mut out = None;
    read(rt, |st| {
        out = Some(get(st));
        true
    });
    out.unwrap()
}

#[test]
fn a_second_press_while_a_hide_is_out_is_ignored_and_the_late_answer_cannot_undo_show() {
    let fake = Arc::new(Fake::console());
    let mut rt = flaky(&fake);
    fake.hold_writes();
    crate::ui_tests::tap(&mut rt, "channel-more");
    rt.frame(1.0 / 60.0);
    crate::ui_tests::tap(&mut rt, "channel-hide");
    let mut tries = 0;
    while sent(&fake, "/hidden").is_empty() && tries < 200 {
        rt.frame(1.0 / 60.0);
        tries += 1;
    }
    // Hide is out: More is off, and a Show (or a second Hide) sent by any path is not sent.
    assert!(read(&mut rt, |st| st.hiding == ["flaky-tests"]));
    rt.update(|st, _| {
        super::hide::set(st, "flaky-tests".into(), false, false);
        super::hide::set(st, "flaky-tests".into(), true, false);
    });
    crate::ui_tests::tap(&mut rt, "channel-more");
    rt.frame(1.0 / 60.0);
    assert!(!read(&mut rt, |st| st.channel_more));
    assert_eq!(sent(&fake, "/hidden"), [json!({ "hidden": true })]);
    fake.release_writes();
    until(&mut rt, |st| st.hiding.is_empty());
    assert_eq!(channel_state(&mut rt), (true, None));
    // The answer is in: Show is sent now, and its answer is the last word.
    rt.frame(1.0 / 60.0);
    crate::ui_tests::tap(&mut rt, "channel-show");
    until(&mut rt, |st| st.hiding.is_empty());
    assert_eq!(
        sent(&fake, "/hidden"),
        [json!({ "hidden": true }), json!({ "hidden": false })]
    );
    assert_eq!(channel_state(&mut rt), (false, None));
}

/// A hide whose reply is lost; `after` is the nav the console serves once it is stored.
fn lost_hide(stored: bool) -> (Arc<Fake>, Runtime<State>) {
    let fake = Arc::new(Fake::console());
    let mut rt = flaky(&fake);
    fake.lose_writes(stored);
    if stored {
        hiding(&fake, "flaky-tests");
    }
    fake.hold_reads("/api/nav");
    crate::ui_tests::tap(&mut rt, "channel-more");
    rt.frame(1.0 / 60.0);
    crate::ui_tests::tap(&mut rt, "channel-hide");
    let mut tries = 0;
    while sent(&fake, "/hidden").is_empty() && tries < 200 {
        rt.frame(1.0 / 60.0);
        tries += 1;
    }
    (fake, rt)
}

#[test]
fn a_hide_whose_reply_was_lost_stays_uncertain_until_the_nav_says_it_was_taken() {
    let (fake, mut rt) = lost_hide(true);
    // The check is waiting on its read: the owner is told it is checking, not that it failed,
    // and the channel is held.
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if c.line.as_deref().is_some_and(|l| l.starts_with("Yard did not answer. Checking"))),
    );
    assert!(read(&mut rt, |st| st.hiding == ["flaky-tests"]));
    assert!(!texts(&rt).iter().any(|t| t.starts_with("Not sent")));
    fake.release_reads();
    until(&mut rt, |st| st.hiding.is_empty());
    rt.frame(1.0 / 60.0);
    assert_eq!(channel_state(&mut rt), (true, None));
    assert!(has(&rt, "channel-show"), "{:?}", texts(&rt));
    assert!(!texts(&rt).iter().any(|t| t.starts_with("Not sent")));
}

#[test]
fn a_hide_that_never_arrived_says_not_sent_once_the_nav_shows_it_unchanged() {
    let (fake, mut rt) = lost_hide(false);
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if c.line.as_deref().is_some_and(|l| l.starts_with("Yard did not answer. Checking"))),
    );
    fake.release_reads();
    until(&mut rt, |st| st.hiding.is_empty());
    rt.frame(1.0 / 60.0);
    assert_eq!(
        channel_state(&mut rt),
        (false, Some("Not sent: Yard did not answer".into()))
    );
    assert!(has(&rt, "channel-more"), "{:?}", texts(&rt));
}

#[test]
fn the_hidden_channels_row_opens_the_list_and_a_hidden_channel_shows_in_sidebar() {
    let fake = Arc::new(Fake::console());
    hiding(&fake, "flaky-tests");
    let mut rt = home_on(&fake, PHONE);
    assert!(has(&rt, "channels-hidden") && !has(&rt, "channel-flaky-tests"));
    compare(&mut rt, "home-hidden-channels-row");
    crate::ui_tests::tap(&mut rt, "channels-hidden");
    rt.frame(1.0 / 60.0);
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Hidden(_))));
    until(&mut rt, |st| matches!(st.top(), Screen::Hidden(_)));
    rt.frame(1.0 / 60.0);
    crate::ui_tests::tap(&mut rt, "hidden-flaky-tests");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if c.nav.is_some()),
    );
    rt.frame(1.0 / 60.0);
    // A hidden channel holds no Hide, so its More is Settings alone; the Shelf glyph stays at
    // the top.
    assert!(has(&rt, "channel-show") && shows(&rt, "Show in sidebar") && has(&rt, "channel-shelf"));
    assert!(has(&rt, "channel-more"), "{:?}", texts(&rt));
    compare(&mut rt, "channel-show-in-sidebar");
    crate::ui_tests::tap(&mut rt, "channel-show");
    // The write leaves on a thread of its own, which a busy host may be slow to run: wait by the
    // clock, not by a count of frames.
    until(&mut rt, |_| !sent(&fake, "/hidden").is_empty());
    assert_eq!(
        sent(&fake, "/api/works/flaky-tests/hidden"),
        [json!({ "hidden": false })]
    );
}

#[test]
fn a_host_with_no_job_cap_and_a_worker_with_no_threads_yet_is_drawn() {
    let body = edited(SYSTEM, |v| {
        v["hosts"][0]["jobs"] = Value::Null;
        // Its version differs from yard's, so the worker's row is drawn.
        v["hosts"][0]["worker"]["version"] = "0.0.9".into();
        v["hosts"][0]["worker"]["threads"] = Value::Null;
    });
    let (_, mut rt) = system(&body, WIDE);
    tab(&mut rt, "machines");
    assert!(read(&mut rt, |st| find_ref(st).is_some_and(|s| matches!(
        s.read,
        Read::Ready(_)
    ) && s
        .failed_at
        .is_none())));
    assert!(!has(&rt, "system-last-known"), "{:?}", texts(&rt));
    assert!(
        texts(&rt).iter().any(|t| t.ends_with("running, no cap")),
        "{:?}",
        texts(&rt)
    );
    assert!(shows(&rt, "0.0.9"), "{:?}", texts(&rt));
}

#[test]
fn a_stale_backup_alone_is_a_thing_to_watch_not_a_quiet_yard() {
    let stale = NOW - 40 * 3_600_000;
    let body = edited(QUIET, |v| v["backup"]["last_at"] = stale.into());
    let (_, rt) = system(&body, WIDE);
    assert!(
        texts(&rt).iter().any(|t| t
            .starts_with("Yard is running, with one thing to watch: The last backup is ")),
        "{:?}",
        texts(&rt)
    );
    assert!(!shows(&rt, "Yard is running."));
    let (_, rt) = system(QUIET, WIDE);
    assert!(shows(&rt, "Yard is running."));
}

#[test]
fn a_red_main_keeps_its_role_and_tickets_and_opens_the_ticket() {
    let (_, mut rt) = system(TROUBLE, WIDE);
    let key = attention_row(&rt, "main is red in yard");
    assert!(
        texts(&rt)
            .iter()
            .any(|t| t.contains("has it; t-39 wait on it")),
        "{:?}",
        texts(&rt)
    );
    click(&mut rt, &key);
    assert_eq!(top_ticket(&mut rt).as_deref(), Some("t-39"));
}

#[test]
fn a_ticket_row_opens_the_ticket() {
    let (_, mut rt) = system(SYSTEM, WIDE);
    tab(&mut rt, "work");
    click(&mut rt, "work-parked");
    click(&mut rt, "parked-t-47");
    assert_eq!(top_ticket(&mut rt).as_deref(), Some("t-47"));
}

#[test]
fn ignored_conditions_and_capacity_leave_attention_empty_but_fuel_keeps_runway() {
    let body = edited(QUIET, |v| {
        v["conditions"] = json!(
            ["yardd:cpu", "yardd:memory", "github", "unknown:new"]
                .map(|name| json!({"name": name, "role": "surveyor", "tickets": [], "since": NOW}))
        );
        v["quota"][1]["rate_per_day"] = 20.0.into();
        v["quota"][1]["resets_at"] = (NOW + 3 * DAY).into();
        v["quota"][1]["at_reset"] = (-29).into();
        v["quota"][1]["runs_out_at"] = (NOW + 31 * DAY / 20).into();
        v["hosts"][0]["lanes_busy"] = 4.into();
    });
    let (_, mut rt) = system(&body, WIDE);
    assert!(shows(&rt, "Nothing needs attention."), "{:?}", texts(&rt));
    assert!(shows(&rt, "Yard is running."), "{:?}", texts(&rt));
    tab(&mut rt, "fuel");
    assert!(texts(&rt).iter().any(|t| t.contains("runs out")));
}

#[test]
fn a_machine_says_how_many_tickets_wait_to_merge_without_a_lane() {
    let body = edited(QUIET, |v| v["hosts"][0]["lanes_at_merge"] = 3.into());
    let (_, mut rt) = system(&body, WIDE);
    tab(&mut rt, "machines");
    assert!(shows(&rt, "3 waiting to merge"), "{:?}", texts(&rt));
}

#[test]
fn memory_is_watched_within_twice_the_hosts_own_floor() {
    // 64000 MB with 30% free is 18.75 GB: under twice a 20% floor (25 GB), over twice a 10% one.
    let free = |floor: u32| {
        let body = edited(QUIET, |v| {
            v["hosts"][0]["gauges"]["min_avail_mem_pct"] = floor.into();
            v["hosts"][0]["gauges"]["memory"]["avail_mb"] = 19_200.into();
        });
        let (_, mut rt) = system(&body, WIDE);
        tab(&mut rt, "machines");
        let all = crate::ui_tests::on_screen(&rt);
        let at = all
            .iter()
            .position(|e| e.text.as_deref() == Some("19 GB free"))
            .unwrap_or_else(|| panic!("no memory gauge: {:?}", texts(&rt)));
        all[..at]
            .iter()
            .rev()
            .find_map(|e| {
                e.label
                    .clone()
                    .filter(|l| ["Down", "Watch", "Fine"].contains(&l.as_str()))
            })
            .unwrap()
    };
    assert_eq!(free(20), "Watch");
    assert_eq!(free(10), "Fine");
}

#[test]
fn while_yardd_is_down_machines_work_and_fuel_stay_as_of_the_last_read() {
    let body = edited(SYSTEM, |v| {
        v["quota"][0]["rate_per_day"] = 5.0.into();
        v["quota"][0]["resets_at"] = (NOW + 2 * DAY).into();
        v["quota"][1]["rate_per_day"] = 20.0.into();
        v["quota"][1]["resets_at"] = (NOW + 3 * DAY).into();
        v["quota"][1]["at_reset"] = (-29).into();
        v["quota"][1]["runs_out_at"] = (NOW + 31 * DAY / 20).into();
    });
    let fake = Arc::new(Fake::console());
    fake.serve("/api/system", &body);
    CLOCK.store(NOW, std::sync::atomic::Ordering::SeqCst);
    let mut rt = runtime_on(&fake, kept(KEPT), WIDE, clock);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    let mut rt = opened(rt);
    fake.fall_silent();
    rt.update(|st, _| super::system::refresh(st));
    until(&mut rt, |st| {
        find_ref(st).is_some_and(|s| s.failed_at.is_some() && !s.busy())
    });
    rt.frame(1.0 / 60.0);
    tab(&mut rt, "fuel");
    let before = texts(&rt);
    assert!(before.iter().any(|t| t.contains("runs out")), "{before:?}");
    CLOCK.store(NOW + 3 * DAY, std::sync::atomic::Ordering::SeqCst);
    // What the periodic tick does: an update that changes nothing but draws again.
    rt.update(|_, _| {});
    rt.frame(1.0 / 60.0);
    assert_eq!(texts(&rt), before);
    CLOCK.store(NOW, std::sync::atomic::Ordering::SeqCst);
}

#[test]
fn a_parked_row_shows_its_cause_though_the_read_has_no_why() {
    let (_, mut rt) = system(SYSTEM, WIDE);
    tab(&mut rt, "work");
    click(&mut rt, "work-parked");
    assert!(
        texts(&rt)
            .iter()
            .any(|t| t.contains("Which disk takes the nightly backup")),
        "{:?}",
        texts(&rt)
    );
    assert!(
        texts(&rt)
            .iter()
            .any(|t| t.contains("The builder has questions before it can go on")),
        "{:?}",
        texts(&rt)
    );
}

/// The tooltip drawn after hovering the element keyed `key`.
fn hovered(rt: &mut Runtime<State>, key: &str) -> Option<String> {
    let target = key.to_owned();
    rt.update(move |_, tx| tx.scroll_into_view_in("system-list", &target));
    rt.frame(1.0 / 60.0);
    let [x, y, w, h] = rect(rt, key);
    rt.pointer_move(x + w / 2.0, y + h / 2.0);
    rt.frame(1.0 / 60.0);
    rt.frame(rt.help_delay);
    rt.frame(0.5);
    rt.help_tooltip().map(|(text, _)| text.to_owned())
}

/// The accessible name of the element keyed `key`.
pub(super) fn named(rt: &Runtime<State>, key: &str) -> Option<String> {
    crate::ui_tests::on_screen(rt)
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
        .and_then(|e| e.label)
}

#[test]
fn hovering_a_slot_count_or_a_burn_rate_shows_its_tooltip_and_keeps_its_name() {
    let body = edited(SYSTEM, |v| {
        v["quota"][0]["rate_per_day"] = 5.0.into();
        v["quota"][0]["resets_at"] = (NOW + 2 * DAY).into();
    });
    let (_, mut rt) = system(&body, WIDE);
    tab(&mut rt, "machines");
    for (key, says) in [
        (
            "machine-box-lanes",
            "3 lanes in use, limit 4, 2 tickets waiting",
        ),
        ("machine-box-builds", "1 build in use, limit 2"),
    ] {
        let name = named(&rt, key).unwrap_or_else(|| panic!("{key} has no name"));
        assert_eq!(name, says, "{key}");
        assert_eq!(hovered(&mut rt, key), Some(name), "{key}");
    }
    tab(&mut rt, "fuel");
    let name = named(&rt, "fuel-Claude").expect("Fuel's row keeps its name");
    let tip = hovered(&mut rt, "fuel-Claude").expect("no burn-rate tooltip");
    assert_eq!(tip, "5.0% a day over the last 24 hours");
    assert_ne!(tip, name);
}

#[test]
fn full_lanes_alone_do_not_need_attention() {
    let body = edited(QUIET, |v| {
        v["hosts"][0]["lanes_busy"] = v["hosts"][0]["lanes"].clone();
        v["hosts"][0]["waiting"]["lanes"] = 2.into();
    });
    let (_, rt) = system(&body, WIDE);
    assert!(shows(&rt, "Nothing needs attention."), "{:?}", texts(&rt));
}

#[test]
fn main_and_machine_conditions_still_make_attention_rows() {
    for name in ["main:demo", "host:box", "host:box:disk", "host:box:memory"] {
        let body = edited(QUIET, |v| {
            v["conditions"] = json!([{"name": name, "role": "surveyor", "tickets": [], "since": NOW, "detail": "Needs repair"}]);
        });
        let (_, rt) = system(&body, WIDE);
        assert!(shows(&rt, "Needs repair"), "{name}: {:?}", texts(&rt));
        assert!(!shows(&rt, "Yard is running."), "{name}");
    }
}

#[test]
fn ready_tickets_for_any_lane_are_shown_once_on_work() {
    let body = edited(QUIET, |v| {
        v["ready_any_lane"] = 43.into();
    });
    let (_, mut rt) = system(&body, WIDE);
    assert!(shows(&rt, "Nothing needs attention."));
    tab(&mut rt, "work");
    assert_eq!(
        texts(&rt)
            .iter()
            .filter(|t| t.as_str() == "43 ready and waiting for any lane.")
            .count(),
        1
    );
}

#[test]
fn each_stuck_ticket_has_its_trouble_row_that_opens_it_and_counts() {
    let body = edited(QUIET, |v| {
        v["stuck"] = 2.into();
        for r in v["running"].as_array_mut().unwrap() {
            r["stuck"] = true.into();
        }
    });
    let (_, mut rt) = system(&body, WIDE);
    assert!(
        shows(&rt, "Yard is running, with 2 things to watch."),
        "{:?}",
        texts(&rt)
    );
    for ticket in ["t-41", "t-49"] {
        let key = attention_row(&rt, &format!("{ticket} is running longer than it should"));
        click(&mut rt, &key);
        assert_eq!(top_ticket(&mut rt).as_deref(), Some(ticket));
        rt.update(|st, _| crate::ui::back(st));
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
    }
    // One stuck job whose ticket holds no lane is still counted, in one row of its own.
    let body = edited(QUIET, |v| {
        v["stuck"] = 1.into();
    });
    let (_, rt) = system(&body, WIDE);
    attention_row(&rt, "A job is running longer than it should");
}

#[test]
fn no_waits_moves_no_machine_row_and_changes_no_cards_height() {
    let frames = |body: &str, size| {
        let (_, mut rt) = system(body, size);
        tab(&mut rt, "machines");
        rt.update(|_, tx| tx.scroll_into_view_in("system-list", "machine-box"));
        rt.frame(1.0 / 60.0);
        let mut out: Vec<(String, [f32; 4])> = rt
            .elements()
            .into_iter()
            .filter(|e| !e.exiting)
            .filter_map(|e| {
                let key = e.key?;
                key.starts_with("machine-").then_some((key, e.rect))
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        // From the first card's corner: the page above Machines may change with the waits.
        let o = rect(&rt, "machine-box");
        for (_, r) in &mut out {
            r[0] -= o[0];
            r[1] -= o[1];
        }
        out
    };
    let waiting = edited(SYSTEM, |v| {
        v["hosts"][0]["lanes"] = 18.into();
        v["hosts"][0]["lanes_busy"] = 18.into();
        v["hosts"][0]["waiting"] = json!({"lanes": 14, "builds": 3, "jobs": 2});
    });
    let idle = edited(&waiting, |v| {
        for h in v["hosts"].as_array_mut().unwrap() {
            h["waiting"] = json!({"lanes": 0, "builds": 0, "jobs": 0});
        }
    });
    for size in [WIDE, PHONE] {
        let (a, b) = (frames(&waiting, size), frames(&idle, size));
        assert!(a.iter().any(|(k, _)| k == "machine-box-lanes"));
        assert_eq!(
            a, b,
            "{size:?}: a machine frame moved when the waits went to 0"
        );
    }
}

/// The frames of mac's Machines rows on a phone, each from the top of mac's block, and the
/// block's height, with `waiting` tickets waiting on its lanes.
fn mac_rows(fake: &Arc<Fake>, rt: &mut Runtime<State>, waiting: u32) -> (Vec<[f32; 4]>, f32) {
    mac_rows_of(fake, rt, waiting, None)
}

/// `mac_rows` with `lanes` slots on mac, when given.
fn mac_rows_of(
    fake: &Arc<Fake>,
    rt: &mut Runtime<State>,
    waiting: u32,
    lanes: Option<u32>,
) -> (Vec<[f32; 4]>, f32) {
    let body = edited(SYSTEM, |v| {
        v["hosts"][1]["waiting"]["lanes"] = waiting.into();
        if let Some(n) = lanes {
            v["hosts"][1]["lanes"] = n.into();
        }
    });
    fake.serve("/api/system", &body);
    rt.update(|st, _| super::system::refresh(st));
    until(rt, settled);
    tab(rt, "machines");
    rt.update(|_, tx| tx.scroll_into_view_in("system-list", "machine-mac"));
    rt.frame(1.0 / 60.0);
    let [x, y, _, h] = rect(rt, "machine-mac");
    let shown = texts(rt).contains(&format!("+{waiting} waiting"));
    assert_eq!(shown, waiting > 0, "{:?}", texts(rt));
    let rows = ["lanes", "builds", "jobs", "disk", "memory", "worker"]
        .map(|r| {
            let [rx, ry, w, rh] = rect(rt, &format!("machine-mac-row-{r}"));
            [rx - x, ry - y, w, rh]
        })
        .to_vec();
    (rows, h)
}

#[test]
fn a_phones_machines_rows_stay_put_as_waits_come_and_go() {
    let (fake, mut rt) = system(SYSTEM, PHONE);
    let (before, height) = mac_rows(&fake, &mut rt, 0);
    // Six rows, one under the other, with their values in one column.
    for pair in before.windows(2) {
        assert!(pair[1][1] >= pair[0][1] + pair[0][3], "{before:?}");
    }
    let value = |r: &str| rect(&rt, &format!("machine-mac-{r}"))[0];
    assert_eq!(value("lanes"), value("builds"));
    let (waits, waits_height) = mac_rows(&fake, &mut rt, 3);
    assert_eq!(waits_height, height, "the host's block changes height");
    assert_eq!(waits[0][3], before[0][3], "the Lanes row changes height");
    assert_eq!(waits[1..], before[1..], "a row below Lanes moves");
    let (after, after_height) = mac_rows(&fake, &mut rt, 0);
    assert_eq!((after, after_height), (before, height));
}

#[test]
fn a_phones_wait_text_does_not_wrap_even_with_many_dots() {
    let (fake, mut rt) = system(SYSTEM, PHONE);
    let (before, height) = mac_rows_of(&fake, &mut rt, 0, Some(22));
    let (waits, waits_height) = mac_rows_of(&fake, &mut rt, 1, Some(22));
    assert_eq!(waits_height, height, "the host's block changes height");
    assert_eq!(waits, before, "a row changes with the wait");
}

/// The colour at the point `(x, y)`, in points, of what is drawn.
fn pixel(rt: &mut Runtime<State>, at: [f32; 2]) -> [u8; 3] {
    let root = rect(rt, "kit-root");
    let (w, _, rgba) = rt
        .capture_subtree_pixels("kit-root")
        .expect("the screen renders with no window")
        .to_rgba()
        .expect("the render has pixels");
    let scale = w as f32 / root[2];
    let i = ((at[1] * scale) as usize * w as usize + (at[0] * scale) as usize) * 4;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

fn apart(a: [u8; 3], b: [u8; 3]) -> i32 {
    (0..3).map(|i| (a[i] as i32 - b[i] as i32).abs()).sum()
}

#[test]
fn a_watch_mark_is_a_triangle_holding_an_exclamation_mark() {
    for dark in [false, true] {
        let (_, mut rt) = system(TROUBLE, WIDE);
        rt.set_system_dark(dark);
        rt.frame(1.0 / 60.0);
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        let mark = crate::ui_tests::on_screen(&rt)
            .into_iter()
            .filter(|e| !e.exiting && e.label.as_deref() == Some("Watch"))
            .map(|e| e.rect)
            .find(|[_, y, _, h]| {
                let [_, top, _, list_h] = rect(&rt, "system-list");
                *y >= top && y + h <= top + list_h
            })
            .expect("a Watch mark on screen");
        assert_eq!(&mark[2..], &[14.0, 14.0]);
        let at = |rt: &mut Runtime<State>, x: f32, y: f32| pixel(rt, [mark[0] + x, mark[1] + y]);
        // Where the triangle is, the warning colour: its apex and its foot.
        let apex = at(&mut rt, 7.0, 3.6);
        let foot = at(&mut rt, 3.0, 11.5);
        assert!(
            apart(apex, foot) < 48,
            "{dark}: apex {apex:?}, foot {foot:?}"
        );
        // Where it is not, the page: the corners a disc or a rounded square would fill, and the
        // bar and dot of the "!".
        for (x, y) in [(1.5, 3.5), (12.5, 3.5), (0.5, 0.5), (13.5, 0.5)] {
            let out = at(&mut rt, x, y);
            assert!(
                apart(out, apex) > 120,
                "{dark}: ({x}, {y}) is {out:?}, drawn like the triangle {apex:?}"
            );
        }
        for (x, y) in [(7.0, 6.5), (7.0, 10.5)] {
            let sign = at(&mut rt, x, y);
            assert!(
                apart(sign, apex) > 120,
                "{dark}: the sign at ({x}, {y}) is {sign:?}, drawn like the triangle {apex:?}"
            );
        }
    }
}

/// A pause or resume whose reply is lost, then the read that follows it.
fn lost_write(
    body: &str,
    write: &str,
    then: &str,
    stored: bool,
    press: &[&str],
) -> (Arc<Fake>, Runtime<State>) {
    let (fake, mut rt) = system(body, WIDE);
    fake.lose_writes(stored);
    fake.after_write(write, "/api/system", then);
    for key in press {
        click(&mut rt, key);
    }
    until(&mut rt, |st| {
        settled(st) && find_ref(st).is_some_and(|s| s.unanswered.is_none())
    });
    rt.frame(1.0 / 60.0);
    (fake, rt)
}

#[test]
fn a_pause_whose_reply_was_lost_but_was_taken_shows_paused_and_closes_the_sheet() {
    let (_, mut rt) = lost_write(
        SYSTEM,
        "POST /api/actions/pause",
        PAUSED,
        true,
        &["system-more", "system-menu-pause", "pause-go"],
    );
    assert!(
        !has(&rt, "pause-why"),
        "the sheet is open: {:?}",
        texts(&rt)
    );
    assert!(has(&rt, "system-resume"), "{:?}", texts(&rt));
    assert!(!texts(&rt).iter().any(|t| t.starts_with("Not sent")));
    assert!(read(&mut rt, |st| find_ref(st).is_some_and(|s| s.note.is_none())));
}

#[test]
fn a_resume_whose_reply_was_lost_but_was_taken_shows_running() {
    let (_, mut rt) = lost_write(
        PAUSED,
        "POST /api/actions/resume",
        SYSTEM,
        true,
        &["system-resume"],
    );
    assert!(!has(&rt, "system-resume"), "{:?}", texts(&rt));
    assert!(!texts(&rt).iter().any(|t| t.starts_with("Not sent")));
    assert!(read(&mut rt, |st| find_ref(st).is_some_and(|s| s.note.is_none())));
}

#[test]
fn a_pause_that_never_arrived_says_so_once_the_read_shows_yard_still_running() {
    let (_, rt) = lost_write(
        SYSTEM,
        "POST /api/actions/pause",
        SYSTEM,
        false,
        &["system-more", "system-menu-pause", "pause-go"],
    );
    assert!(has(&rt, "pause-why"), "the sheet closed: {:?}", texts(&rt));
    assert!(
        shows(&rt, "Not sent: Yard did not answer"),
        "{:?}",
        texts(&rt)
    );
    assert!(!has(&rt, "system-resume"));
}

#[test]
fn system_opened_again_draws_the_last_read_at_once_and_keeps_it_when_the_read_fails() {
    let (fake, mut rt) = system(SYSTEM, PHONE);
    // Opened again while its read is held: the last page is drawn, not Loading.
    fake.hold_reads("/api/system");
    rt.update(|st, _| super::system::open(st));
    rt.frame(1.0 / 60.0);
    let drawn = |s: &super::system::System| matches!(s.read, Read::Ready(_)) && s.busy();
    assert!(read(&mut rt, move |st| find_ref(st).is_some_and(drawn)));
    assert!(has(&rt, "system-word") && has(&rt, "system-list"));
    assert!(!has(&rt, "system-error"));
    fake.release_reads();
    until(&mut rt, settled);
    // Opened again while yardd does not answer: still the last page, as not answering.
    fake.fall_silent();
    rt.update(|st, _| super::system::open(st));
    until(&mut rt, |st| {
        find_ref(st).is_some_and(|s| s.failed_at.is_some() && !s.busy())
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "system-start") && has(&rt, "system-last-known"));
    assert!(!has(&rt, "system-error"));
}

/// t-1255: the Pause sheet's "Why" hook gives nothing, and does not panic, with no System open.
#[test]
fn the_pause_why_hook_is_none_with_no_system_open() {
    let mut rt = crate::ui_tests::home_ready(crate::ui_tests::PHONE);
    assert!(super::pause::why_edit(&mut rt.state).is_none());
}

/// The words drawn on Fuel, top to bottom, that are one of `of`.
fn fuel_words(rt: &Runtime<State>, of: &[&str]) -> Vec<String> {
    texts(rt)
        .into_iter()
        .filter(|t| of.contains(&t.as_str()))
        .collect()
}

/// QUOTA with OpenCode Go's Monthly limit running out, after Codex's and before Muse's.
fn monthly_runs_out(v: &mut Value) {
    v["quota"][5]["left"] = 10.into();
    v["quota"][5]["rate_per_day"] = 8.0.into();
    v["quota"][5]["resets_at"] = (NOW + 3 * DAY).into();
    v["quota"][5]["at_reset"] = (-14).into();
    v["quota"][5]["runs_out_at"] = (NOW + 5 * DAY / 4).into();
}

#[test]
fn subscriptions_do_not_add_attention_rows_regardless_of_projection_order() {
    // Each service sorts against the order its row is expected in.
    let limit = |name: &str, service: &str, left: u32, rate: f64| {
        serde_json::json!({
            "name": name, "service": service, "limit": "Weekly", "left": left,
            "reset": "resets tomorrow", "resets_at": NOW + DAY, "rate_per_day": rate,
            "at_reset": -1, "runs_out_at": NOW + (f64::from(left) / rate * DAY as f64) as i64,
        })
    };
    let body = edited(QUOTA, |v| {
        v["quota"] = serde_json::json!([
            // The same rounded projection: -0.8 and -0.4 before rounding.
            limit("d weekly", "A", 20, 20.8),
            limit("c weekly", "B", 10, 10.4),
            // Equal in projection and in what is left.
            limit("b weekly", "C", 30, 30.5),
            limit("a weekly", "D", 30, 30.5),
        ]);
    });
    let (_, rt) = system(&body, WIDE);
    let rows: Vec<String> = texts(&rt)
        .into_iter()
        .filter(|t| t.ends_with(" before it resets"))
        .filter_map(|t| t.split_once(" runs out ").map(|(name, _)| name.to_owned()))
        .collect();
    assert!(rows.is_empty(), "{rows:?}");
}

#[test]
fn fuel_groups_limits_under_their_service_without_attention_rows() {
    let body = edited(QUOTA, monthly_runs_out);
    let (_, mut rt) = system(&body, WIDE);
    // By what is left at reset, least first, which is not the server's order.
    let rows: Vec<String> = texts(&rt)
        .into_iter()
        .filter(|t| t.contains(" runs out ") && t.ends_with(" before it resets"))
        .collect();
    assert!(rows.is_empty(), "{rows:?}");
    tab(&mut rt, "fuel");
    let words = [
        "Claude",
        "Codex",
        "Muse",
        "OpenCode Go",
        "Session",
        "Weekly",
        "Monthly",
    ];
    assert_eq!(
        fuel_words(&rt, &words),
        [
            "Claude",
            "Weekly",
            "Codex",
            "Weekly",
            "Muse",
            "Monthly",
            "OpenCode Go",
            "Session",
            "Weekly",
            "Monthly",
        ]
    );
    let said = crate::ui_tests::on_screen(&rt)
        .into_iter()
        .find(|e| e.key.as_deref() == Some("fuel-opencode-go time:Monthly"))
        .and_then(|e| e.label);
    assert_eq!(
        said.as_deref(),
        Some("OpenCode Go Monthly, 10% left, 8.0% a day over the last 24 hours")
    );
}

#[test]
fn a_console_without_the_service_and_limit_fields_is_drawn_by_name() {
    let body = edited(QUOTA, |v| {
        for q in v["quota"].as_array_mut().unwrap() {
            let q = q.as_object_mut().unwrap();
            q.remove("service");
            q.remove("limit");
        }
    });
    let (_, mut rt) = system(&body, PHONE);
    assert!(!texts(&rt).iter().any(|t| t.contains("Codex runs out ")));
    tab(&mut rt, "fuel");
    assert!(
        !texts(&rt)
            .iter()
            .any(|t| t == "OpenCode Go" || t == "Weekly")
    );
    assert!(has(&rt, "fuel-Claude-runway"));
    assert!(shows(&rt, "Claude") && shows(&rt, "opencode-go session"));
}
