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

fn settled(st: &State) -> bool {
    find_ref(st).is_some_and(|s| !matches!(s.read, Read::Loading) && !s.busy() && !s.acting)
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
fn system(body: &str, size: (f32, f32)) -> (Arc<Fake>, Runtime<State>) {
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
fn edited(body: &str, edit: impl FnOnce(&mut Value)) -> String {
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
    rt.elements()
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

fn click(rt: &mut Runtime<State>, key: &str) {
    assert!(has(rt, key), "no {key}: {:?}", texts(rt));
    let target = key.to_owned();
    rt.update(move |_, tx| tx.scroll_into_view_in("system-list", &target));
    rt.frame(1.0 / 60.0);
    rt.click(key);
    rt.frame(1.0 / 60.0);
}

fn shows(rt: &Runtime<State>, words: &str) -> bool {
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
fn each_read_is_drawn_on_the_phone_and_the_mac_light_and_dark() {
    for (body, name) in [
        (SYSTEM, "running"),
        (TROUBLE, "trouble"),
        (PAUSED, "paused"),
        (QUOTA, "quota"),
        (QUIET, "quiet"),
    ] {
        for (size, on) in [(PHONE, "phone"), (WIDE, "mac")] {
            for dark in [false, true] {
                let (_, mut rt) = system(body, size);
                rt.set_system_dark(dark);
                rt.frame(1.0 / 60.0);
                let shade = if dark { "dark" } else { "light" };
                for key in [
                    "system-word",
                    "system-more",
                    "system-sentence",
                    "system-vitals",
                    "system-facts",
                ] {
                    assert!(has(&rt, key), "{name} {on}: no {key}");
                }
                compare(&mut rt, &format!("system-{name}-{on}-{shade}"));
                // Each section is compared where it is on screen, not off it.
                for (key, part) in [
                    ("system-attention", "attention"),
                    ("system-machines", "machines"),
                    ("system-work", "work"),
                    ("system-fuel", "fuel"),
                ] {
                    let target = key.to_owned();
                    rt.update(move |_, tx| tx.scroll_into_view_in("system-list", &target));
                    rt.frame(1.0 / 60.0);
                    assert!(has(&rt, key), "{name} {on}: no {key}");
                    assert!(in_window(&rt, key), "{name} {on}: {key} is off screen");
                    compare(&mut rt, &format!("system-{name}-{on}-{shade}-{part}"));
                }
                if body == SYSTEM {
                    // Work's other two lists, each drawn while on screen.
                    for (button, part) in [("work-parked", "parked"), ("work-waiting", "waiting")] {
                        click(&mut rt, button);
                        compare(&mut rt, &format!("system-{name}-{on}-{shade}-work-{part}"));
                    }
                }
                assert_eq!(
                    has(&rt, "system-resume"),
                    name == "paused",
                    "{name} {on}: Resume only while paused"
                );
                assert!(!has(&rt, "system-start") && !has(&rt, "system-last-known"));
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
    let labels: Vec<String> = rt.elements().into_iter().filter_map(|e| e.label).collect();
    assert!(labels.iter().any(|l| l == "Why (optional)"), "{labels:?}");
    assert!(!has(&rt, "pause-over"));
    compare(&mut rt, "system-pause-sheet");

    rt.update(|st, _| find(st).unwrap().pause = Some(TextEdit::new("é".repeat(101))));
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "pause-over") && shows(&rt, "At most 200 bytes"));
    compare(&mut rt, "system-pause-over");
    rt.click("pause-go");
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
    rt.click("pause-why");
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
    rt.click("pause-go");
    until(&mut rt, |st| {
        settled(st) && find_ref(st).is_some_and(|s| s.pause.is_none())
    });
    assert_eq!(
        sent(&fake, "/api/actions/pause"),
        [json!({ "reason": "deploy window" })]
    );

    click(&mut rt, "system-more");
    click(&mut rt, "system-menu-pause");
    rt.click("pause-go");
    until(&mut rt, |st| {
        settled(st) && find_ref(st).is_some_and(|s| s.pause.is_none())
    });
    assert_eq!(sent(&fake, "/api/actions/pause")[1], json!({}));

    click(&mut rt, "system-more");
    click(&mut rt, "system-menu-pause");
    rt.click("pause-cancel");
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
    rt.click("resume-go");
    until(&mut rt, |st| {
        settled(st) && find_ref(st).is_some_and(|s| s.resume.is_none())
    });
    assert_eq!(
        sent(&fake, "/api/actions/resume"),
        [json!({}), json!({ "confirm": true })]
    );
}

#[test]
fn work_switches_between_running_parked_and_waiting() {
    let (_, mut rt) = system(SYSTEM, WIDE);
    let rows = |rt: &Runtime<State>, lead: &str| {
        rt.elements()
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
    for heading in ["Machines", "Work", "Fuel"] {
        assert!(all.iter().any(|t| t.contains(", as of ")), "{heading}");
    }
    assert_eq!(
        all.iter().filter(|t| t.contains(", as of ")).count(),
        3,
        "{all:?}"
    );
    compare(&mut rt, "system-not-answering");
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
    rt.click("channel-flaky-tests");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if c.nav.is_some()),
    );
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "channel-more") && !has(&rt, "channel-show"));
    rt.click("channel-more");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "channel-hide"));
    compare(&mut rt, "channel-hide-menu");
    rt.click("channel-hide");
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
fn the_hidden_channels_row_opens_the_list_and_a_hidden_channel_shows_in_sidebar() {
    let fake = Arc::new(Fake::console());
    hiding(&fake, "flaky-tests");
    let mut rt = home_on(&fake, PHONE);
    assert!(has(&rt, "channels-hidden") && !has(&rt, "channel-flaky-tests"));
    compare(&mut rt, "home-hidden-channels-row");
    rt.click("channels-hidden");
    rt.frame(1.0 / 60.0);
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Hidden(_))));
    until(&mut rt, |st| matches!(st.top(), Screen::Hidden(_)));
    rt.frame(1.0 / 60.0);
    rt.click("hidden-flaky-tests");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if c.nav.is_some()),
    );
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "channel-show") && shows(&rt, "Show in sidebar") && !has(&rt, "channel-more"));
    compare(&mut rt, "channel-show-in-sidebar");
    rt.click("channel-show");
    let mut tries = 0;
    while sent(&fake, "/hidden").is_empty() && tries < 200 {
        rt.frame(1.0 / 60.0);
        tries += 1;
    }
    assert_eq!(
        sent(&fake, "/api/works/flaky-tests/hidden"),
        [json!({ "hidden": false })]
    );
}

#[test]
fn a_host_with_no_job_cap_and_a_worker_with_no_threads_yet_is_drawn() {
    let body = edited(SYSTEM, |v| {
        v["hosts"][0]["jobs"] = Value::Null;
        v["hosts"][0]["worker"]["threads"] = Value::Null;
    });
    let (_, mut rt) = system(&body, WIDE);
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
    assert!(shows(&rt, "0.1.0"), "{:?}", texts(&rt));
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
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Stub(_))));
    assert!(shows(&rt, "Ticket t-39"), "{:?}", texts(&rt));
}

#[test]
fn a_ticket_row_opens_the_ticket_stub_until_the_ticket_screen_is_built() {
    let (_, mut rt) = system(SYSTEM, WIDE);
    click(&mut rt, "work-parked");
    click(&mut rt, "parked-t-47");
    assert!(shows(&rt, "Ticket t-47"), "{:?}", texts(&rt));
}

#[test]
fn a_fuel_shortage_row_and_a_full_host_row_scroll_to_their_sections() {
    let body = edited(SYSTEM, |v| {
        v["quota"][1]["rate"] = 20.0.into();
        v["quota"][1]["resets_at"] = (NOW + 3 * DAY).into();
        v["hosts"][0]["lanes_busy"] = 4.into();
    });
    for (says, section) in [
        ("Codex runs out", "system-fuel"),
        ("All 4 lanes on box are taken", "system-machines"),
    ] {
        // A window too short to hold the page, so each section starts off screen.
        let (_, mut rt) = system(&body, (PHONE.0, 420.0));
        let key = attention_row(&rt, says);
        assert!(!in_window(&rt, section), "{section} starts on screen");
        click(&mut rt, &key);
        rt.frame(1.0 / 60.0);
        assert!(in_window(&rt, section), "{says}: {section} is off screen");
    }
}

#[test]
fn memory_is_watched_within_twice_the_hosts_own_floor() {
    // 64000 MB with 30% free is 18.75 GB: under twice a 20% floor (25 GB), over twice a 10% one.
    let free = |floor: u32| {
        let body = edited(QUIET, |v| {
            v["hosts"][0]["gauges"]["min_avail_mem_pct"] = floor.into();
            v["hosts"][0]["gauges"]["memory"]["avail_mb"] = 19_200.into();
        });
        let (_, rt) = system(&body, WIDE);
        let all = rt.elements();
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
        v["quota"][0]["rate"] = 5.0.into();
        v["quota"][0]["resets_at"] = (NOW + 2 * DAY).into();
        v["quota"][1]["rate"] = 20.0.into();
        v["quota"][1]["resets_at"] = (NOW + 3 * DAY).into();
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
