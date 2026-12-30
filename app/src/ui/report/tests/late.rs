//! Answers to the Reports tab's standing-list reads that land out of order.

use super::*;

const LIST: &str = "/api/reports/standing";

/// Waits until the held standing-list read is out, past being asked.
fn held(rt: &mut Runtime<State>, fake: &Arc<Fake>, before: usize) {
    let watch = fake.clone();
    until(rt, move |_| {
        watch.asked().iter().filter(|u| u.ends_with(LIST)).count() > before
    });
}

/// Lets the held read go and waits for its answer to be taken in.
fn release(rt: &mut Runtime<State>, fake: &Arc<Fake>) {
    let ran = read(rt, |st| st.ran);
    fake.release_next_read();
    until(rt, move |st| st.ran > ran);
    rt.frame(1.0 / 60.0);
}

#[test]
fn a_reopened_report_ignores_an_older_refresh() {
    let fake = Arc::new(Fake::console());
    let mut rt = list(&fake, PHONE);
    open(&mut rt, "reports-example-yard");
    let path = "/api/reports/standing?repo=example%2Fyard";
    let mut stale: serde_json::Value =
        serde_json::from_str(crate::fixtures::reports::YARD).unwrap();
    stale["title"] = "Stale report".into();
    let before = fake.asked().iter().filter(|u| u.ends_with(path)).count();
    fake.hold_next_read(path, stale.to_string());
    rt.update(|st, _| {
        super::super::super::report::tick(st);
    });
    let watch = fake.clone();
    until(&mut rt, move |_| {
        watch.asked().iter().filter(|u| u.ends_with(path)).count() > before
    });
    rt.update(|st, _| crate::ui::back(st));
    rt.frame(1.0 / 60.0);
    open(&mut rt, "reports-example-yard");
    release(&mut rt, &fake);
    assert!(!texts(&rt).contains(&"Stale report".to_owned()));
}

#[test]
fn covered_reports_do_not_poll() {
    let fake = Arc::new(Fake::console());
    let mut rt = list(&fake, (1000.0, 720.0));
    open(&mut rt, "reports-example-yard");
    assert!(read(&mut rt, crate::ui::rail_covers));
    let before = fake.asked().len();
    rt.update(|st, _| {
        super::super::super::reports::tick(st);
    });
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let asked = fake.asked();
    assert!(
        !asked[before..]
            .iter()
            .any(|u| u.ends_with(LIST) || u.contains("/api/reports?range=")),
        "covered list and week polled: {:?}",
        &asked[before..]
    );
}

#[test]
fn a_list_asked_for_by_an_earlier_opening_does_not_overwrite_the_tab() {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| super::super::super::home::refresh(st));
    until(&mut rt, home_settled);
    fake.hold_next_read(LIST, "[]");
    rt.update(|st, _| super::super::super::reports::open(st));
    held(&mut rt, &fake, 0);
    until(&mut rt, crate::ui::system_tests::settled);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    // Left and come back while the first read is still out.
    crate::ui_tests::tap(&mut rt, "system-tab-overview");
    rt.frame(1.0 / 60.0);
    crate::ui_tests::tap(&mut rt, "system-tab-reports");
    until(&mut rt, super::super::super::reports::settled);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert!(has(&rt, "reports-example-yard"), "{:?}", texts(&rt));
    release(&mut rt, &fake);
    assert!(has(&rt, "reports-example-yard"), "{:?}", texts(&rt));
}

#[test]
fn a_list_read_that_lands_after_a_newer_one_is_dropped() {
    let fake = Arc::new(Fake::console());
    let mut rt = list(&fake, PHONE);
    let before = fake.asked().iter().filter(|u| u.ends_with(LIST)).count();
    fake.hold_next_read(LIST, "[]");
    rt.update(|st, _| {
        super::super::super::reports::tick(st);
    });
    held(&mut rt, &fake, before);
    fake.serve(
        LIST,
        r#"[{"repo":"example/new","title":"Newly written","by":"flywheel","at":0,"state":"good","line":"New."}]"#,
    );
    rt.update(|st, _| {
        super::super::super::reports::tick(st);
    });
    until(&mut rt, |st| {
        st.screens.iter().any(|(_, s)| {
            matches!(s, Screen::System(s) if s.reports.as_ref().is_some_and(|r| {
                matches!(&r.list, super::super::super::reports::List::Ready(l) if l.len() == 1)
            }))
        })
    });
    release(&mut rt, &fake);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert!(shows(&rt, "Newly written"), "{:?}", texts(&rt));
}
