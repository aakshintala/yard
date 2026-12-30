//! Regression tests for closed-without-merge ticket status and checklist marks.

use std::sync::Arc;

use serde_json::{Value, json};

use super::tests::opened;
use crate::fixtures::{Fake, tickets::DETAILS};
use crate::ui_tests::{PHONE, on_screen, texts};

#[test]
fn a_duplicate_is_closed_not_merged_and_its_checklist_is_not_ticked() {
    let fake = Arc::new(Fake::console());
    let mut d: Value =
        serde_json::from_str(DETAILS.iter().find(|(id, _, _)| *id == "t-38").unwrap().1).unwrap();
    d["state"] = "done".into();
    d["group"] = "done".into();
    d["position"] = "closed: duplicate".into();
    d["park"] = Value::Null;
    d["rounds"] = 0.into();
    d["review"] = Value::Null;
    d["done_when"] = json!(["An unchecked requirement"]);
    d["phases"] = json!([{"name": "Closed", "state": "done", "steps": []}]);
    fake.serve("/api/tickets/t-38", d.to_string());
    let rt = opened(&fake, PHONE, "t-38");
    let status = on_screen(&rt)
        .into_iter()
        .find(|e| e.key.as_deref() == Some("ticket-status"))
        .unwrap()
        .text
        .unwrap();
    assert!(
        status.contains("Closed") && status.contains("duplicate"),
        "{status}"
    );
    assert!(
        !status.contains("Merged") && !status.contains("review round"),
        "{status}"
    );
    let box_mark = on_screen(&rt)
        .into_iter()
        .find(|e| e.key.as_deref() == Some("done-box-0"))
        .unwrap();
    assert_eq!(
        box_mark.label.as_deref(),
        Some("Not done"),
        "{:?}",
        texts(&rt)
    );
}
