//! Activity in Recent replaces a misleading post preview on every filter.

use super::*;
use crate::fixtures::Fake;
use crate::ui_tests::{KEPT, PHONE, click, home_settled, kept, runtime, texts, until};
use serde_json::{Value, json};
use std::sync::Arc;

#[test]
fn each_filter_shows_its_threads_active_role() {
    each_filter_shows(json!([]), "Flywheel is waiting to start");
    // A session held up on its machine says so, not that it is about to start.
    let machines = json!([{"role": "flywheel", "default_host": "box", "saved_override": "mac",
        "selected_host": "mac", "generation": 2, "sessions": [{"activation": 8, "machines": {
            "selected_host": "mac", "actual_host": null, "state": "waiting for machine",
            "blocking_reason": null, "delivery_state": "waiting for machine"}}]}]);
    each_filter_shows(machines, "Flywheel: waiting for machine");
}

fn each_filter_shows(machines: Value, expected: &str) {
    let fake = Arc::new(Fake::console());
    let activity = json!([{"role":"flywheel","state":"queued","since":0}]);
    let mut recent: Value =
        serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap()).unwrap();
    recent["topics"][0]["activity"] = activity.clone();
    recent["topics"][0]["role_machines"] = machines.clone();
    fake.serve("/api/recent", recent.to_string());
    let mut inbox: Value = serde_json::from_str(crate::fixtures::inbox::INBOX).unwrap();
    inbox["unread"][0]["activity"] = activity.clone();
    inbox["unread"][0]["role_machines"] = machines.clone();
    for entry in inbox["needs"].as_array_mut().unwrap() {
        entry["activity"] = activity.clone();
        entry["role_machines"] = machines.clone();
    }
    fake.serve("/api/inbox", inbox.to_string());
    let mut needs: Value = serde_json::from_str(crate::fixtures::needs_you::NEEDS_YOU).unwrap();
    for entry in needs["topics"].as_array_mut().unwrap() {
        entry["activity"] = activity.clone();
        entry["role_machines"] = machines.clone();
    }
    fake.serve("/api/needs-you", needs.to_string());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(|st, _| open(st));
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Recent(r) if !r.busy),
    );
    for filter in [
        None,
        Some("recent-filter-unread"),
        Some("recent-filter-needs"),
    ] {
        if let Some(key) = filter {
            click(&mut rt, key);
        }
        let words = texts(&rt).join(" ");
        assert!(words.contains(expected), "{filter:?}: {words}");
    }
}
