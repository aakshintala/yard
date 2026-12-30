//! Activity in Recent replaces a misleading post preview on every filter.

use super::*;
use crate::fixtures::Fake;
use crate::ui_tests::{KEPT, PHONE, click, home_settled, kept, runtime, texts, until};
use serde_json::{Value, json};
use std::sync::Arc;

#[test]
fn each_filter_shows_its_threads_active_role() {
    let fake = Arc::new(Fake::console());
    let activity = json!([{"role":"flywheel","state":"queued","since":0}]);
    let mut recent: Value =
        serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap()).unwrap();
    recent["topics"][0]["activity"] = activity.clone();
    fake.serve("/api/recent", recent.to_string());
    let mut inbox: Value = serde_json::from_str(crate::fixtures::inbox::INBOX).unwrap();
    inbox["unread"][0]["activity"] = activity.clone();
    for entry in inbox["needs"].as_array_mut().unwrap() {
        entry["activity"] = activity.clone();
    }
    fake.serve("/api/inbox", inbox.to_string());
    let mut needs: Value = serde_json::from_str(crate::fixtures::needs_you::NEEDS_YOU).unwrap();
    for entry in needs["topics"].as_array_mut().unwrap() {
        entry["activity"] = activity.clone();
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
        assert!(
            words.contains("Flywheel is waiting to start"),
            "{filter:?}: {words}"
        );
    }
}
