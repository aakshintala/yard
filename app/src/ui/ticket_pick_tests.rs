//! The ticket detail pickers: a refusal must not lose the owner's choices, and an accepted
//! write must show the server's value rather than a guessed result.
use super::*;
use crate::fixtures::{Fake, tickets::DETAILS};
use crate::ui::ticket::tests::{opened, shows};
use crate::ui_tests::{MAC, PHONE, compare, has, press, rect, until};
use rune::{Key, Runtime};
use serde_json::{Value, json};
use std::sync::Arc;

fn serve(fake: &Fake, change: impl FnOnce(&mut Value)) {
    let mut d: Value =
        serde_json::from_str(DETAILS.iter().find(|(t, _, _)| *t == "t-38").unwrap().1).unwrap();
    d["body"] = json!("text");
    d["revision"] = json!(7);
    d["priority"] = json!("normal");
    d["priority_effective"] = json!("normal");
    d["milestone"] = json!(null);
    d["labels"] = json!(["old"]);
    d["repo_milestones"] = json!(["First", "Second"]);
    d["repo_labels"] = json!(["old", "other"]);
    change(&mut d);
    fake.serve("/api/tickets/t-38", d.to_string());
}
fn start(fake: &Arc<Fake>, size: (f32, f32), which: Which) -> Runtime<State> {
    let mut rt = opened(fake, size, "t-38");
    let key = match which {
        Which::Priority => "ticket-change-priority",
        Which::Milestone => "ticket-change-milestone",
        Which::Labels => "ticket-change-labels",
    };
    let [x, y, w, h] = rect(&rt, "ticket-main");
    let target = rect(&rt, key);
    if target[1] + target[3] > y + h {
        rt.wheel(x + w / 2.0, y + h / 2.0, y + h / 2.0 - target[1]);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
    }
    click(&mut rt, key);
    rt
}
fn click(rt: &mut Runtime<State>, key: &str) {
    crate::ui_tests::click(rt, key);
    until(
        rt,
        |st| matches!(st.top(), Screen::Ticket(t) if t.picks.as_ref().is_none_or(|p| !p.busy)),
    );
}
fn typed(rt: &mut Runtime<State>, words: &str) {
    click(rt, "ticket-pick-input");
    press(rt, Key::Text(words.into()));
}
#[test]
fn pickers_keep_refused_input_and_send_changes_then_read_server() {
    for (which, endpoint) in [
        (Which::Priority, "priority"),
        (Which::Milestone, "milestone"),
        (Which::Labels, "labels"),
    ] {
        let fake = Arc::new(Fake::console());
        serve(&fake, |_| {});
        fake.answer_each(
            &format!("/api/tickets/t-38/{endpoint}"),
            &[
                (403, r#"{"error":"refused","detail":"Not allowed"}"#),
                (200, r#"{"ok":true,"text":"Saved"}"#),
            ],
        );
        let mut rt = start(&fake, MAC, which);
        let expected = match which {
            Which::Priority => {
                click(&mut rt, "ticket-pick-option-urgent");
                click(&mut rt, "ticket-pick-save");
                assert!(fake.written().is_empty());
                typed(&mut rt, "Needs attention");
                json!({"level":"urgent","why":"Needs attention"})
            }
            Which::Milestone => {
                click(&mut rt, "ticket-pick-option-Second");
                json!({"milestone":"Second"})
            }
            Which::Labels => {
                click(&mut rt, "ticket-pick-label-old");
                click(&mut rt, "ticket-pick-label-other");
                typed(&mut rt, "new");
                json!({"add":["other","new"],"remove":["old"]})
            }
        };
        click(&mut rt, "ticket-pick-save");
        assert!(shows(&rt, "Not sent: Not allowed"));
        serve(&fake, |d| d["title"] = json!("Server answer"));
        click(&mut rt, "ticket-pick-save");
        let writes: Vec<Value> = fake
            .written()
            .into_iter()
            .filter(|(_, u, _)| u.ends_with(endpoint))
            .map(|(_, _, b)| serde_json::from_slice(&b).unwrap())
            .collect();
        assert_eq!(writes, vec![expected.clone(), expected]);
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Ticket(t) if matches!(&t.read, Read::Ready(d) if d.title == "Server answer")),
        );
        assert!(!has(&rt, "ticket-pick-save"));
    }
}
#[test]
fn closed_and_old_servers_do_not_offer_changes() {
    for old in [true, false] {
        let fake = Arc::new(Fake::console());
        serve(&fake, |d| {
            if old {
                d.as_object_mut().unwrap().remove("body");
            } else {
                d["closed_at"] = json!(1796200000000_i64);
            }
        });
        let mut rt = opened(&fake, MAC, "t-38");
        for which in [Which::Priority, Which::Milestone, Which::Labels] {
            rt.update(move |st, _| {
                let at = *st.nav.top();
                open(st, at, which);
            });
        }
        rt.frame(1.0 / 60.0);
        assert!(
            !has(&rt, "ticket-change-priority")
                && !has(&rt, "ticket-change-milestone")
                && !has(&rt, "ticket-change-labels")
                && !has(&rt, "ticket-pick-save")
        );
    }
}
#[test]
fn inherited_urgent_keeps_its_source_and_picker_edits_own_level() {
    let fake = Arc::new(Fake::console());
    serve(&fake, |d| {
        d["priority"] = json!("normal");
        d["priority_effective"] = json!("urgent");
        d["priority_from"] = json!("t-52");
    });
    let mut rt = start(&fake, MAC, Which::Priority);
    assert!(shows(&rt, "Urgent: ") || shows(&rt, "t-52"));
    click(&mut rt, "ticket-pick-option-low");
    click(&mut rt, "ticket-pick-save");
    let writes = fake.written();
    assert_eq!(
        serde_json::from_slice::<Value>(&writes.last().unwrap().2).unwrap(),
        json!({"level":"low"})
    );
}

#[test]
fn pickers_on_phone_and_mac_in_light_and_dark() {
    for (which, name) in [
        (Which::Priority, "priority"),
        (Which::Milestone, "milestone"),
        (Which::Labels, "labels"),
    ] {
        for (size, tag) in [(PHONE, "phone"), (MAC, "mac")] {
            for dark in [false, true] {
                let fake = Arc::new(Fake::console());
                serve(&fake, |_| {});
                let mut rt = start(&fake, size, which);
                if which == Which::Priority {
                    click(&mut rt, "ticket-pick-option-urgent");
                }
                rt.set_system_dark(dark);
                rt.frame(1.0 / 60.0);
                let mut drawing = format!(
                    "ticket-pick-{name}-{tag}-{}",
                    if dark { "dark" } else { "light" }
                );
                // The dimmed tab's sampled ink differs between rasterizers.
                if cfg!(target_os = "macos")
                    && matches!(
                        drawing.as_str(),
                        "ticket-pick-priority-phone-light" | "ticket-pick-priority-mac-dark"
                    )
                {
                    drawing.push_str("-macos");
                }
                compare(&mut rt, &drawing);
            }
        }
    }
}
