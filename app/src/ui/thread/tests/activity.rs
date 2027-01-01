//! Activity is visible only while a thread-started job is queued or working.

use super::*;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicI64, Ordering};

static CLOCK: AtomicI64 = AtomicI64::new(0);
fn now() -> i64 {
    CLOCK.load(Ordering::Relaxed)
}

#[test]
fn elapsed_time_advances_while_the_thread_is_open() {
    CLOCK.store(120_000, Ordering::Relaxed);
    let fake = Arc::new(Fake::console());
    let mut thread: Value =
        serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap()).unwrap();
    thread["activity"] = json!([{"role":"flywheel","state":"working","since":60_000}]);
    fake.serve("/api/topics/10", thread.to_string());
    let mut rt = crate::ui_tests::runtime_on(&fake, kept(KEPT), PHONE, now);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| !matches!(t.read, Read::Loading) && t.idle())
    });
    assert!(texts(&rt).iter().any(|s| s.contains("is working, 1 min")));
    CLOCK.store(180_000, Ordering::Relaxed);
    rt.update(|st, _| {
        super::super::tick(st);
    });
    until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
    assert!(texts(&rt).iter().any(|s| s.contains("is working, 2 min")));
}

#[test]
fn activity_drawings_at_phone_and_wide_widths() {
    // On the phone the question's first line has scrolled up behind the header, so its place holds
    // the foot of the header's own glyphs, which the Mac and Linux shade differently (`#a0a0a0`
    // and `#808080`). Each host has its own exact drawing.
    let phone = if cfg!(target_os = "linux") {
        "thread-activity-phone-linux"
    } else {
        "thread-activity-phone"
    };
    for (size, name) in [(PHONE, phone), ((1280.0, 720.0), "thread-activity-wide")] {
        let fake = Arc::new(Fake::console());
        let mut thread: Value =
            serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap())
                .unwrap();
        thread["activity"] =
            json!([{"role":"flywheel","state":"working","since": crate::ui_tests::NOW - 720_000}]);
        fake.serve("/api/topics/10", thread.to_string());
        let mut rt = opened(&fake, size, 10);
        assert!(
            texts(&rt)
                .iter()
                .any(|s| s.contains("Flywheel is working, 12 min"))
        );
        compare(&mut rt, name);
    }
}

#[test]
fn queued_working_after_reply_two_roles_and_ended() {
    for (activity, expected) in [
        (
            json!([{"role":"flywheel","state":"queued","since":0}]),
            vec!["is waiting to start"],
        ),
        (
            json!([{"role":"flywheel","state":"working","since":0}, {"role":"switchyard","state":"working","since":0}]),
            vec!["Flywheel is working", "Switchyard is working"],
        ),
        (
            json!([{"role":"flywheel","state":"has_it","since":0}]),
            vec![],
        ),
        (json!([]), vec![]),
    ] {
        let fake = Arc::new(Fake::console());
        let mut thread: Value =
            serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap())
                .unwrap();
        thread["activity"] = activity;
        fake.serve("/api/topics/10", thread.to_string());
        let rt = opened(&fake, PHONE, 10);
        let words = texts(&rt).join(" ");
        assert_eq!(has(&rt, "thread-working"), !expected.is_empty(), "{words}");
        for line in expected {
            assert!(words.contains(line), "{words}");
        }
    }
}

#[test]
fn a_thread_tells_the_selected_machine_from_the_actual_one_and_never_calls_a_wait_working() {
    let fake = Arc::new(Fake::console());
    let mut thread: Value =
        serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap()).unwrap();
    thread["activity"] = json!([
        {"role": "flywheel", "state": "working", "since": 0},
        {"role": "switchyard", "state": "queued", "since": 0},
    ]);
    let role = |role: &str, own: Value, selected: &str, sessions: Value| {
        json!({"role": role, "default_host": "box", "saved_override": own,
            "selected_host": selected, "generation": 2, "sessions": sessions})
    };
    thread["role_machines"] = json!([
        role(
            "flywheel",
            json!("mac"),
            "mac",
            // Its session keeps the machine it was started for.
            json!([{"activation": 8, "machines": {
            "selected_host": "box", "actual_host": "box", "state": "stop pending",
            "blocking_reason": "waiting for confirmed termination",
            "delivery_state": "pending"}}])
        ),
        role(
            "switchyard",
            Value::Null,
            "box",
            json!([{"activation": 9, "machines": {
            "selected_host": "box", "actual_host": null, "state": "queued",
            "blocking_reason": null, "delivery_state": "pending"}}])
        ),
        role("surveyor", json!("mac"), "mac", json!([])),
        role("design", Value::Null, "box", json!([])),
        // Set to the default's own machine: it stays when the default changes.
        role("yard", json!("box"), "box", json!([])),
    ]);
    fake.serve("/api/topics/10", thread.to_string());
    let mut rt = opened(&fake, PHONE, 10);
    let words = texts(&rt).join("\n");
    for line in [
        "Flywheel A-8 · selected machine box · actual machine box · stop pending: waiting for confirmed termination · delivery pending",
        "Selected machine for Flywheel, Surveyor: mac, set for this thread (default box)",
        "Switchyard is waiting to start",
    ] {
        assert!(words.contains(line), "{line}: {words}");
    }
    assert!(!words.contains("Flywheel is working"), "{words}");
    assert!(!words.contains("Switchyard A-9"), "{words}");
    assert!(
        !words.contains("Selected machine for Switchyard"),
        "{words}"
    );
    assert!(!words.contains("Selected machine for Yard"), "{words}");
    compare(&mut rt, "thread-machines-phone");
}

/// A thread of a role with a list names the machine it is kept on and the list, and no default.
#[test]
fn a_thread_of_a_role_with_a_list_shows_the_list_and_no_default() {
    let fake = Arc::new(Fake::console());
    let mut thread: Value =
        serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap()).unwrap();
    thread["role_machines"] = json!([{"role": "flywheel", "default_host": null,
        "hosts": ["box", "mac"], "saved_override": "mac", "selected_host": "mac",
        "generation": 1, "sessions": []}]);
    fake.serve("/api/topics/10", thread.to_string());
    let words = texts(&opened(&fake, PHONE, 10)).join("\n");
    let line = "Selected machine for Flywheel: mac, kept for this thread \
                (new work: first free of box, mac)";
    assert!(words.contains(line), "{words}");
}

#[test]
fn normal_machine_routes_leave_no_foot_on_phone_or_mac() {
    for saved in [Value::Null, json!("box")] {
        for size in [PHONE, MAC] {
            let fake = Arc::new(Fake::console());
            let mut thread: Value =
                serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap())
                    .unwrap();
            thread["activity"] = json!([]);
            thread["role_machines"] = json!([{
                "role": "flywheel", "default_host": "box", "saved_override": saved,
                "selected_host": "box", "sessions": [{"activation": 8, "machines": {
                    "selected_host": "box", "actual_host": "box", "state": "running"
                }}]
            }]);
            fake.serve("/api/topics/10", thread.to_string());
            let rt = opened(&fake, size, 10);
            assert!(!has(&rt, "thread-machines"));
            assert!(!has(&rt, "thread-activity-foot"));
        }
    }
}
