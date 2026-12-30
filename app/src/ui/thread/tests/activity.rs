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
    for (size, name) in [
        (PHONE, "thread-activity-phone"),
        ((1280.0, 720.0), "thread-activity-wide"),
    ] {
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
