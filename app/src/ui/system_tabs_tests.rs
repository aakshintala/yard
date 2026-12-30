//! System's five tabs and Work's "Rounds and waits" fold (console-api.md, "System"): each tab in
//! each state of Yard, what is kept, when the rounds report is read, and where links open.

use rune::Runtime;
use serde_json::{Value, json};

use super::State;
use super::system::{self, find};
use super::system_tests::{click, settled, system, tab};
use crate::fixtures::Fake;
use crate::fixtures::rounds::ROUNDS;
use crate::fixtures::system::{PAUSED, SYSTEM};
use crate::ui_tests::{PHONE, WIDE, has, on_screen, texts, until};

const TABS: [(&str, &str, &str); 5] = [
    ("overview", "Overview", "system-version"),
    ("work", "Work", "system-work"),
    ("machines", "Machines", "system-machines"),
    ("fuel", "Fuel", "system-fuel"),
    ("reports", "Reports", "reports-list"),
];

fn shows(rt: &Runtime<State>, words: &str) -> bool {
    texts(rt).iter().any(|t| t == words)
}

/// The name of the tab whose content is drawn.
fn open_tab(rt: &Runtime<State>) -> Option<String> {
    on_screen(rt)
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some("system-panel"))
        .and_then(|e| e.label)
}

fn edited(body: &str, edit: impl FnOnce(&mut Value)) -> String {
    let mut v: Value = serde_json::from_str(body).unwrap();
    edit(&mut v);
    v.to_string()
}

fn refresh(rt: &mut Runtime<State>) {
    rt.update(|st, _| system::refresh(st));
    until(rt, settled);
    rt.frame(1.0 / 60.0);
}

/// How often the rounds report was asked for.
fn report_reads(fake: &Fake) -> usize {
    fake.asked()
        .iter()
        .filter(|url| url.contains("/api/rounds"))
        .count()
}

/// Opens or shuts the fold and waits for what that reads.
fn fold(rt: &mut Runtime<State>) {
    click(rt, "rounds-fold");
    until(rt, settled);
    rt.frame(1.0 / 60.0);
}

#[test]
fn each_tab_in_each_state_of_yard_on_the_phone_and_the_mac() {
    let deploying = edited(SYSTEM, |v| v["draining"] = json!({"jobs": 6}));
    for (state, body) in [
        ("running", SYSTEM),
        ("paused", PAUSED),
        ("deploying", deploying.as_str()),
        ("not answering", SYSTEM),
    ] {
        for size in [PHONE, WIDE] {
            let (fake, mut rt) = system(body, size);
            let silent = state == "not answering";
            if silent {
                fake.fall_silent();
                rt.update(|st, _| system::refresh(st));
                until(&mut rt, |st| {
                    st.open().any(|s| {
                        matches!(s, super::Screen::System(s) if s.failed_at.is_some() && !s.busy())
                    })
                });
                rt.frame(1.0 / 60.0);
            }
            assert_eq!(open_tab(&rt).as_deref(), Some("Overview"), "{state}");
            assert_eq!(has(&rt, "system-attention"), !silent, "{state}");
            if state == "deploying" {
                assert!(
                    texts(&rt).iter().any(|t| t.starts_with("Deploying")),
                    "{:?}",
                    texts(&rt)
                );
            }
            for (name, label, section) in TABS {
                tab(&mut rt, name);
                let at = format!("{state} {} {label}", size.0);
                assert_eq!(open_tab(&rt).as_deref(), Some(label), "{at}");
                assert!(has(&rt, section), "{at}: {:?}", texts(&rt));
                for (.., other) in TABS.into_iter().filter(|t| t.2 != section) {
                    assert!(!has(&rt, other), "{at}: also draws {other}");
                }
                assert!(
                    has(&rt, "system-sentence") && has(&rt, "system-vitals"),
                    "{at}"
                );
                assert_eq!(has(&rt, "system-resume"), state == "paused", "{at}");
                assert_eq!(has(&rt, "system-start"), silent, "{at}");
                assert_eq!(
                    texts(&rt).iter().any(|t| t.contains("as of ")),
                    // Reports' sections are not the page's read, and carry no time.
                    silent && name != "reports",
                    "{at}: {:?}",
                    texts(&rt)
                );
            }
        }
    }
}

#[test]
fn a_tab_with_nothing_says_so_and_the_fold_stays_under_an_empty_list() {
    let body = edited(SYSTEM, |v| {
        v["running"] = json!([]);
        v["waiting"] = json!([]);
        v["hosts"] = json!([]);
        v["quota"] = json!([]);
    });
    let (_, mut rt) = system(&body, PHONE);
    for (name, line) in [
        ("work", "Nothing is running."),
        ("machines", "No machines."),
        ("fuel", "Not known"),
    ] {
        tab(&mut rt, name);
        assert!(shows(&rt, line), "{name}: {:?}", texts(&rt));
    }
    tab(&mut rt, "work");
    for (list, line) in [
        ("work-parked", "Nothing is parked."),
        ("work-waiting", "Nothing waits for a lane."),
    ] {
        click(&mut rt, list);
        assert!(shows(&rt, line), "{list}: {:?}", texts(&rt));
        assert!(has(&rt, "rounds-fold"), "{list}");
    }
    fold(&mut rt);
    assert!(has(&rt, "rounds-causes"), "{:?}", texts(&rt));
}

#[test]
fn the_report_is_read_only_while_its_fold_is_open_on_work() {
    for size in [PHONE, WIDE] {
        let (fake, mut rt) = system(SYSTEM, size);
        tab(&mut rt, "work");
        refresh(&mut rt);
        assert_eq!(report_reads(&fake), 0, "read while the fold is shut");
        assert!(has(&rt, "rounds-fold") && !has(&rt, "rounds-causes"));
        fold(&mut rt);
        assert_eq!(report_reads(&fake), 1);
        assert!(has(&rt, "rounds-causes"), "{:?}", texts(&rt));
        refresh(&mut rt);
        assert_eq!(report_reads(&fake), 2, "not read again while open");
        tab(&mut rt, "fuel");
        refresh(&mut rt);
        assert_eq!(report_reads(&fake), 2, "read with another tab open");
        // Back on Work the last report draws at once, and is read anew.
        tab(&mut rt, "work");
        assert!(has(&rt, "rounds-causes"));
        until(&mut rt, settled);
        assert_eq!(report_reads(&fake), 3);
        fold(&mut rt);
        refresh(&mut rt);
        assert_eq!(report_reads(&fake), 3, "read after it was shut");
    }
}

#[test]
fn a_first_read_that_fails_offers_try_again() {
    for size in [PHONE, WIDE] {
        let (fake, mut rt) = system(SYSTEM, size);
        fake.serve("/api/rounds", "not json");
        tab(&mut rt, "work");
        fold(&mut rt);
        assert!(has(&rt, "rounds-error") && !has(&rt, "rounds-causes"));
        fake.serve("/api/rounds", ROUNDS);
        click(&mut rt, "rounds-try-again");
        until(&mut rt, settled);
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "rounds-causes"), "{:?}", texts(&rt));
        assert!(!has(&rt, "rounds-error"));
    }
}

#[test]
fn the_open_tab_and_fold_are_kept_on_leaving_system_and_coming_back() {
    let (_, mut rt) = system(SYSTEM, PHONE);
    tab(&mut rt, "work");
    fold(&mut rt);
    tab(&mut rt, "machines");
    tab(&mut rt, "work");
    assert!(has(&rt, "rounds-causes"), "the fold shut on a tab switch");
    tab(&mut rt, "machines");
    crate::ui_tests::click(&mut rt, "back");
    until(&mut rt, |st| !matches!(st.top(), super::Screen::System(_)));
    rt.update(|st, _| system::open(st));
    until(&mut rt, settled);
    rt.frame(1.0 / 60.0);
    assert_eq!(open_tab(&rt).as_deref(), Some("Machines"));
    tab(&mut rt, "work");
    assert!(has(&rt, "rounds-causes"), "the fold shut on leaving System");
}

#[test]
fn a_link_to_a_section_opens_its_tab() {
    for (key, label, size) in [
        ("system-machines", "Machines", PHONE),
        ("system-fuel", "Fuel", WIDE),
        ("system-work", "Work", PHONE),
        ("rounds", "Work", PHONE),
        ("rounds", "Work", WIDE),
    ] {
        let (_, mut rt) = system(SYSTEM, size);
        rt.update(move |st, _| find(st).unwrap().to_section = Some(key));
        rt.frame(1.0 / 60.0);
        until(&mut rt, settled);
        rt.frame(1.0 / 60.0);
        assert_eq!(open_tab(&rt).as_deref(), Some(label), "{key}");
        assert!(has(&rt, key), "{key}: {:?}", texts(&rt));
        assert_eq!(
            has(&rt, "rounds-causes"),
            key == "rounds",
            "{key}: the fold"
        );
    }
}

#[test]
fn each_glance_row_opens_its_tab() {
    for size in [PHONE, WIDE] {
        for (row, label) in [
            ("glance-work", "Work"),
            ("glance-machines", "Machines"),
            ("glance-fuel", "Fuel"),
        ] {
            let (_, mut rt) = system(SYSTEM, size);
            click(&mut rt, row);
            until(&mut rt, settled);
            rt.frame(1.0 / 60.0);
            assert_eq!(open_tab(&rt).as_deref(), Some(label), "{row}");
        }
    }
}

#[test]
fn a_machine_not_connected_shows_in_at_a_glance_and_in_machines() {
    let body = edited(SYSTEM, |v| v["hosts"][1]["connected"] = json!(false));
    for size in [PHONE, WIDE] {
        let (_, mut rt) = system(&body, size);
        assert!(shows(&rt, "mac isn't connected"), "{:?}", texts(&rt));
        click(&mut rt, "glance-machines");
        until(&mut rt, settled);
        rt.frame(1.0 / 60.0);
        assert!(
            texts(&rt).iter().any(|t| t.starts_with("not connected")),
            "{:?}",
            texts(&rt)
        );
    }
}

#[test]
fn a_machine_shows_its_readiness_hold_and_members_connected_or_not() {
    for connected in [true, false] {
        let body = edited(SYSTEM, |v| {
            let h = &mut v["hosts"][1];
            h["connected"] = json!(connected);
            h["role_readiness"] = json!("remote placement disabled");
            h["last_seen"] = json!(crate::ui_tests::NOW);
            h["role_hold"] = json!({"failures": 3, "held": true,
                "remedy": "yard activation resume --host mac"});
            h["role_members"] = json!({
                "roles": [{"role": "flywheel", "activation": 8, "subject": "topic:10",
                    "machines": {"selected_host": "mac", "actual_host": null,
                        "state": "blocked", "blocking_reason": "startup failure hold",
                        "delivery_state": "pending"}}],
                "helpers": [{"job": 31, "kind": "helper", "state": null, "status": "running",
                    "blocking_reason": null, "selected_host": "mac", "actual_host": "mac",
                    "generation": 1, "activation": 8, "ticket": null, "role": "flywheel"}],
            });
        });
        let (_, mut rt) = system(&body, PHONE);
        tab(&mut rt, "machines");
        let seen = format!("last seen {}", crate::ui::when(crate::ui_tests::NOW));
        for line in [
            "remote placement disabled",
            &seen,
            "role starts held after 3 failed starts; to resume: yard activation resume --host mac",
            "Flywheel A-8 · selected machine mac · actual machine unknown · blocked: startup failure hold · delivery pending",
            "Helper job 31 for Flywheel · selected machine mac · actual machine mac · running",
        ] {
            assert!(shows(&rt, line), "{line}: {:?}", texts(&rt));
        }
    }
}

/// How often anything of the Reports tab's was asked for.
fn tab_reads(fake: &Fake) -> usize {
    fake.asked()
        .iter()
        .filter(|url| url.contains("/api/reports"))
        .count()
}

#[test]
fn reports_reads_only_while_it_is_the_open_tab() {
    for size in [PHONE, WIDE] {
        let (fake, mut rt) = system(SYSTEM, size);
        rt.frame(11.0);
        until(&mut rt, settled);
        assert_eq!(tab_reads(&fake), 0, "read with another tab open");
        tab(&mut rt, "reports");
        until(&mut rt, crate::ui::reports::settled);
        assert_eq!(tab_reads(&fake), 2, "the standing list and the week");
        tab(&mut rt, "overview");
        rt.frame(11.0);
        until(&mut rt, settled);
        assert_eq!(tab_reads(&fake), 2, "read after leaving the tab");
    }
}

#[test]
fn a_reports_read_that_fails_leaves_the_head_and_the_other_tabs() {
    for size in [PHONE, WIDE] {
        let (fake, mut rt) = system(SYSTEM, size);
        fake.serve("/api/reports/standing", "not json");
        fake.serve("/api/reports?range=week", "not json");
        tab(&mut rt, "reports");
        until(&mut rt, crate::ui::reports::settled);
        rt.frame(1.0 / 60.0);
        assert!(shows(&rt, "Could not read it"), "{:?}", texts(&rt));
        assert!(has(&rt, "system-sentence") && has(&rt, "system-vitals"));
        assert!(!shows(&rt, "No reports yet"));
        tab(&mut rt, "work");
        assert!(has(&rt, "system-work"), "{:?}", texts(&rt));
    }
}

#[test]
fn every_tab_can_be_reached_at_the_largest_text_size_on_the_phone() {
    let (_, mut rt) = system(SYSTEM, PHONE);
    rt.set_system_text_scale(3.0);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    for (name, label, _) in TABS.into_iter().rev() {
        let key = format!("system-tab-{name}");
        let target = key.clone();
        rt.update(move |_, tx| tx.scroll_into_view_in("system-tabs", &target));
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        let [x, _, w, _] = crate::ui_tests::rect(&rt, &key);
        assert!(x >= 0.0 && x + w <= PHONE.0 + 0.5, "{label}: {x} + {w}");
        crate::ui_tests::click(&mut rt, &key);
        rt.frame(1.0 / 60.0);
        assert_eq!(open_tab(&rt).as_deref(), Some(label));
    }
}
