//! Holds and close must not lose drafts, skip confirmation, or claim a write succeeded on refusal.
use super::*;
use crate::fixtures::{Fake, tickets::DETAILS};
use crate::ui::ticket::tests::{opened, shows};
use crate::ui_tests::{MAC, PHONE, compare, has, press, until};
use rune::{Key, Runtime};
use serde_json::{Value, json};
use std::sync::Arc;

fn serve(fake: &Fake, change: impl FnOnce(&mut Value)) {
    let mut d: Value =
        serde_json::from_str(DETAILS.iter().find(|(t, _, _)| *t == "t-38").unwrap().1).unwrap();
    d["body"] = json!("text");
    d["revision"] = json!(7);
    change(&mut d);
    fake.serve("/api/tickets/t-38", d.to_string());
}
fn click(rt: &mut Runtime<State>, key: &str) {
    assert!(has(rt, key), "no {key}");
    crate::ui_tests::click(rt, key);
    until(
        rt,
        |st| matches!(st.top(), Screen::Ticket(t) if t.actions.as_ref().is_none_or(|f| !f.busy)),
    );
}
fn start(fake: &Arc<Fake>, size: (f32, f32), key: &str) -> Runtime<State> {
    let mut rt = opened(fake, size, "t-38");
    if key == "ticket-hold" || key == "ticket-close-action" {
        click(&mut rt, "ticket-more");
    }
    click(&mut rt, key);
    rt
}
fn typed(rt: &mut Runtime<State>, key: &str, value: &str) {
    click(rt, key);
    press(rt, Key::Text(value.into()));
}
fn sent(fake: &Fake, action: &str) -> Vec<Value> {
    fake.written()
        .iter()
        .filter(|(_, url, _)| url.ends_with(&format!("/{action}")))
        .map(|(_, _, b)| serde_json::from_slice(b).unwrap())
        .collect()
}
#[test]
fn hold_choices_keep_refused_input_and_redraw_after_success() {
    for merge in [false, true] {
        let fake = Arc::new(Fake::console());
        serve(&fake, |_| {});
        fake.answer_each(
            "/api/tickets/t-38/hold",
            &[
                (403, r#"{"error":"refused","detail":"Not allowed"}"#),
                (200, r#"{"ok":true,"text":"Held"}"#),
            ],
        );
        let mut rt = start(&fake, PHONE, "ticket-hold");
        if merge {
            click(&mut rt, "ticket-action-merge");
        }
        let value = if merge {
            "Waiting for release"
        } else {
            "2027-04-01"
        };
        typed(&mut rt, "ticket-action-input", value);
        click(&mut rt, "ticket-action-save");
        assert!(shows(&rt, "Not sent: Not allowed") && shows(&rt, value));
        serve(&fake, |d| d["title"] = json!("Server result"));
        click(&mut rt, "ticket-action-save");
        let expected = if merge {
            json!({"merge_only":true,"why":value})
        } else {
            json!({"until":value})
        };
        assert_eq!(sent(&fake, "hold"), vec![expected.clone(), expected]);
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Ticket(t) if matches!(&t.read, Read::Ready(d) if d.title == "Server result")),
        );
    }
}
#[test]
fn removing_each_hold_confirms_server_reasons_and_never_clears_the_other() {
    for merge in [false, true] {
        let fake = Arc::new(Fake::console());
        serve(&fake, |d| {
            if merge {
                d["merge_hold"] = json!({"why":"release"});
            } else {
                d["position"] = json!("blocked by t-2");
                d["group"] = Value::Null;
                d["hold"] = json!({"kind":"date","until":1800000000000_i64});
            }
        });
        fake.answer_each(
            "/api/tickets/t-38/hold",
            &[
                (403, r#"{"error":"refused","detail":"Not allowed"}"#),
                (409, r#"{"error":"confirm","detail":["Still waiting"]}"#),
                (200, r#"{"ok":true,"text":"Removed"}"#),
            ],
        );
        let mut rt = start(
            &fake,
            MAC,
            if merge {
                "ticket-clear-merge-hold"
            } else {
                "ticket-clear-hold"
            },
        );
        click(&mut rt, "ticket-action-save");
        assert!(shows(&rt, "Not sent: Not allowed"));
        click(&mut rt, "ticket-action-save");
        assert!(shows(&rt, "Still waiting"));
        click(&mut rt, "ticket-action-confirm");
        assert_eq!(
            sent(&fake, "hold"),
            if merge {
                vec![
                    json!({"clear":true,"merge_only":true,"confirm":false}),
                    json!({"clear":true,"merge_only":true,"confirm":false}),
                    json!({"clear":true,"merge_only":true,"confirm":true}),
                ]
            } else {
                vec![
                    json!({"clear":true,"confirm":false}),
                    json!({"clear":true,"confirm":false}),
                    json!({"clear":true,"confirm":true}),
                ]
            }
        );
    }
}
#[test]
fn close_duplicate_requires_another_ticket_and_retains_note_through_refusal_and_confirmation() {
    let fake = Arc::new(Fake::console());
    serve(&fake, |_| {});
    fake.answer_each(
        "/api/tickets/t-38/close",
        &[
            (403, r#"{"error":"refused","detail":"Not allowed"}"#),
            (
                409,
                r#"{"error":"confirm","detail":["An open PR will stop"]}"#,
            ),
            (200, r#"{"ok":true,"text":"Closed"}"#),
        ],
    );
    let mut rt = start(&fake, PHONE, "ticket-close-action");
    click(&mut rt, "ticket-action-duplicate");
    typed(&mut rt, "ticket-action-input", "Keep this note");
    click(&mut rt, "ticket-action-save");
    assert!(sent(&fake, "close").is_empty());
    typed(&mut rt, "ticket-action-into", "t-39");
    click(&mut rt, "ticket-action-save");
    assert!(shows(&rt, "Not sent: Not allowed") && shows(&rt, "Keep this note"));
    click(&mut rt, "ticket-action-save");
    assert!(shows(&rt, "An open PR will stop"));
    serve(&fake, |d| {
        d["title"] = json!("Closed on server");
        d["closed_at"] = json!(1);
        d["group"] = json!("done");
    });
    click(&mut rt, "ticket-action-confirm");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Ticket(t) if matches!(&t.read, Read::Ready(d) if d.title == "Closed on server")),
    );
    assert_eq!(
        sent(&fake, "close"),
        vec![
            json!({"reason":"duplicate","text":"Keep this note","into":"t-39","confirm":false}),
            json!({"reason":"duplicate","text":"Keep this note","into":"t-39","confirm":false}),
            json!({"reason":"duplicate","text":"Keep this note","into":"t-39","confirm":true})
        ]
    );
}
#[test]
fn duplicate_can_select_another_ticket_and_pending_write_cannot_send_twice() {
    let fake = Arc::new(Fake::console());
    serve(&fake, |_| {});
    fake.serve(
        "/api/tickets",
        r#"{"tickets":[{"id":"t-38","title":"This ticket"},{"id":"t-41","title":"Other ticket"}]}"#,
    );
    let mut rt = start(&fake, MAC, "ticket-close-action");
    click(&mut rt, "ticket-action-duplicate");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Ticket(t) if t.actions.as_ref().is_some_and(|f| !f.candidates.is_empty())),
    );
    click(&mut rt, "ticket-action-target-t-41");
    fake.hold_writes();
    crate::ui_tests::click(&mut rt, "ticket-action-save");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Ticket(t) if t.actions.as_ref().is_some_and(|f| f.busy)),
    );
    crate::ui_tests::click(&mut rt, "ticket-action-save");
    fake.release_writes();
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Ticket(t) if t.actions.is_none()),
    );
    assert_eq!(
        sent(&fake, "close"),
        [json!({"reason":"duplicate","text":"","into":"t-41","confirm":false})]
    );
}

#[test]
fn closed_and_old_servers_hide_actions_and_running_job_warns_before_close() {
    for mode in ["closed", "old", "running"] {
        let fake = Arc::new(Fake::console());
        serve(&fake, |d| match mode {
            "closed" => {
                d["group"] = json!("done");
                d["closed_at"] = json!(1);
            }
            "old" => {
                d.as_object_mut().unwrap().remove("body");
            }
            _ => {
                d["group"] = json!("flight");
                d["pr"] = json!(5302);
            }
        });
        if mode == "running" {
            fake.serve(
                "/api/tickets/t-38/sessions",
                r#"{"runs":[{"id":1,"kind":"build","started_at":1796200000000}]}"#,
            );
            fake.answer_each(
                "/api/tickets/t-38/close",
                &[
                    (409, r#"{"error":"confirm","detail":["The running job will stop","The open PR will close"]}"#),
                    (200, r#"{"ok":true,"text":"Close requested"}"#),
                ],
            );
        }
        let mut rt = opened(&fake, PHONE, "t-38");
        if has(&rt, "ticket-more") {
            click(&mut rt, "ticket-more");
        }
        assert_eq!(has(&rt, "ticket-close-action"), mode == "running");
        if mode == "running" {
            click(&mut rt, "ticket-close-action");
            assert!(shows(
                &rt,
                "This stops the running build. Its work so far is saved."
            ));
            typed(&mut rt, "ticket-action-input", "Keep this note");
            click(&mut rt, "ticket-action-save");
            assert_eq!(sent(&fake, "close")[0]["confirm"], false);
            assert!(shows(&rt, "The running job will stop"));
            assert!(shows(&rt, "The open PR will close"));
            assert!(shows(&rt, "Keep this note"));
            click(&mut rt, "ticket-action-confirm");
            assert_eq!(
                sent(&fake, "close")[1],
                json!({"reason":"wont-do","text":"Keep this note","confirm":true})
            );
        }
    }
}
#[test]
fn sheets_on_phone_and_mac_in_light_and_dark() {
    for (size, tag) in [(PHONE, "phone"), (MAC, "mac")] {
        for dark in [false, true] {
            for (key, name) in [("ticket-hold", "hold"), ("ticket-close-action", "close")] {
                let fake = Arc::new(Fake::console());
                serve(&fake, |d| {
                    if tag == "mac" && name == "close" {
                        // Avoid a rasterizer-sensitive glyph edge under the dimmed close sheet.
                        d["done_when"][1] = d["done_when"][0].clone();
                    }
                });
                let mut rt = start(&fake, size, key);
                rt.set_system_dark(dark);
                rt.frame(1.0 / 60.0);
                compare(
                    &mut rt,
                    &format!(
                        "ticket-{name}-{tag}-{}",
                        if dark { "dark" } else { "light" }
                    ),
                );
            }
        }
    }
}
