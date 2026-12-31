//! Ticket editor regressions: prevent lost drafts, unconfirmed running edits and false saved text.

use super::*;
use crate::fixtures::{Fake, tickets::DETAILS};
use crate::ui::ticket::tests::{opened, shows};
use crate::ui_tests::{MAC, PHONE, compare, has, press, until};
use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use std::sync::Arc;

fn serve(fake: &Fake, change: impl FnOnce(&mut Value)) {
    let mut d: Value =
        serde_json::from_str(DETAILS.iter().find(|(t, _, _)| *t == "t-38").unwrap().1).unwrap();
    d["body"] = json!("## Problem\nOld **Markdown**\n\n## Done when\n- [ ] Saved");
    d["revision"] = json!(7);
    change(&mut d);
    fake.serve("/api/tickets/t-38", d.to_string());
}

fn running(fake: &Fake) {
    serve(fake, |d| {
        d["group"] = json!("flight");
        d["position"] = json!("building");
    });
    fake.serve(
        "/api/tickets/t-38/sessions",
        r#"{"runs":[{"id":1,"kind":"build","started_at":1796200000000}]}"#,
    );
}

fn click(rt: &mut Runtime<State>, key: &str) {
    assert!(has(rt, key), "no {key}");
    crate::ui_tests::click(rt, key);
    until(rt, |st| match st.top() {
        Screen::Ticket(t) => t.edit.as_ref().is_none_or(|e| !e.busy),
        _ => true,
    });
}

fn start(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = opened(fake, size, "t-38");
    click(&mut rt, "ticket-more");
    click(&mut rt, "ticket-edit");
    rt
}

fn draft(rt: &mut Runtime<State>, title: Option<&str>, body: Option<&str>) {
    for (key, words) in [("ticket-edit-title", title), ("ticket-edit-body", body)] {
        let Some(words) = words else { continue };
        crate::ui_tests::click(rt, key);
        rt.key(KeyEvent {
            key: Key::Text("a".into()),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(1.0 / 60.0);
        press(rt, Key::Text(words.into()));
    }
}

fn sent(fake: &Fake) -> Vec<Value> {
    fake.written()
        .iter()
        .filter(|(_, url, _)| url.ends_with("/edit"))
        .map(|(_, _, body)| serde_json::from_slice(body).unwrap())
        .collect()
}

#[test]
fn success_sends_only_changed_fields_and_redraws_the_server_read() {
    for body_only in [false, true] {
        let fake = Arc::new(Fake::console());
        serve(&fake, |_| {});
        let mut rt = start(&fake, PHONE);
        assert!(sent(&fake).is_empty());
        if body_only {
            draft(&mut rt, None, Some("My **text**"));
        } else {
            draft(&mut rt, Some("My title"), None);
        }
        serve(&fake, |d| {
            d["title"] = json!("Server title");
            d["problem"] = json!("Server problem");
        });
        click(&mut rt, "ticket-edit-save");
        assert_eq!(
            sent(&fake),
            [if body_only {
                json!({"at":7,"body":"My **text**"})
            } else {
                json!({"at":7,"title":"My title"})
            }]
        );
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Ticket(t) if matches!(&t.read, Read::Ready(d) if d.title == "Server title")),
        );
        assert!(!has(&rt, "ticket-edit-save"));
        assert!(shows(&rt, "Server title"));
    }
}

#[test]
fn refusal_keeps_both_fields_and_running_confirmation_is_explicit() {
    let fake = Arc::new(Fake::console());
    serve(&fake, |_| {});
    fake.answer_each(
        "/api/tickets/t-38/edit",
        &[
            (
                403,
                r#"{"error":"refused","detail":"You cannot edit this"}"#,
            ),
            (
                409,
                r#"{"error":"confirm","detail":["The job keeps the previous text"]}"#,
            ),
            (200, r#"{"ok":true,"revision":8,"text":"Edited"}"#),
        ],
    );
    let mut rt = start(&fake, PHONE);
    draft(&mut rt, Some("My title"), Some("My text"));
    click(&mut rt, "ticket-edit-save");
    assert!(shows(&rt, "Not sent: You cannot edit this"));
    assert!(shows(&rt, "My title") && shows(&rt, "My text"));
    click(&mut rt, "ticket-edit-save");
    assert!(shows(&rt, "The job keeps the previous text"));
    assert!(shows(&rt, "Save anyway"));
    assert_eq!(sent(&fake).len(), 2);
    click(&mut rt, "ticket-edit-save");
    assert_eq!(
        sent(&fake)[2],
        json!({"at":7,"title":"My title","body":"My text","running":true})
    );
}

#[test]
fn stale_offers_new_text_or_resends_mine_at_the_new_revision() {
    for see in [false, true] {
        let fake = Arc::new(Fake::console());
        serve(&fake, |_| {});
        fake.answer_each(
            "/api/tickets/t-38/edit",
            &[
                (
                    409,
                    r#"{"error":"stale","revision":9,"title":"Their title","body":"Their text"}"#,
                ),
                (200, r#"{"ok":true,"revision":10,"text":"Edited"}"#),
            ],
        );
        let mut rt = start(&fake, PHONE);
        draft(&mut rt, Some("My title"), Some("My text"));
        click(&mut rt, "ticket-edit-save");
        assert!(shows(&rt, "The ticket changed since it was opened."));
        assert!(shows(&rt, "My text"));
        if see {
            click(&mut rt, "ticket-edit-see-new");
            assert!(shows(&rt, "Their title") && shows(&rt, "Their text"));
            draft(&mut rt, None, Some("Merged text"));
            click(&mut rt, "ticket-edit-save");
            assert_eq!(sent(&fake)[1], json!({"at":9,"body":"Merged text"}));
        } else {
            click(&mut rt, "ticket-edit-save");
            assert_eq!(
                sent(&fake)[1],
                json!({"at":9,"title":"My title","body":"My text"})
            );
        }
    }
}

#[test]
fn closed_and_older_servers_offer_no_editor_and_running_warns_before_sending() {
    for mode in ["closed", "old", "running", "ci"] {
        let fake = Arc::new(Fake::console());
        serve(&fake, |d| match mode {
            "closed" => {
                d["closed_at"] = json!(123);
                d["group"] = json!("done");
            }
            "old" => {
                d.as_object_mut().unwrap().remove("body");
            }
            _ => {
                d["group"] = json!("flight");
            }
        });
        if mode == "running" {
            running(&fake);
        }
        let mut rt = opened(&fake, PHONE, "t-38");
        if has(&rt, "ticket-more") {
            click(&mut rt, "ticket-more");
        }
        assert_eq!(has(&rt, "ticket-edit"), mode == "running" || mode == "ci");
        if mode == "running" || mode == "ci" {
            click(&mut rt, "ticket-edit");
            assert_eq!(
                shows(&rt, "A build is running and keeps the old text."),
                mode == "running"
            );
            assert!(shows(
                &rt,
                if mode == "running" {
                    "Save anyway"
                } else {
                    "Save"
                }
            ));
            draft(&mut rt, Some("New"), None);
            click(&mut rt, "ticket-edit-save");
            assert_eq!(
                sent(&fake),
                [if mode == "running" {
                    json!({"at":7,"title":"New","running":true})
                } else {
                    json!({"at":7,"title":"New"})
                }]
            );
        } else {
            assert!(sent(&fake).is_empty());
        }
    }
}

#[test]
fn pending_save_cannot_send_twice_and_cancel_sends_nothing() {
    let fake = Arc::new(Fake::console());
    serve(&fake, |_| {});
    let mut rt = start(&fake, PHONE);
    draft(&mut rt, Some("Not sent"), None);
    click(&mut rt, "ticket-edit-cancel");
    assert!(sent(&fake).is_empty());
    click(&mut rt, "ticket-more");
    click(&mut rt, "ticket-edit");
    draft(&mut rt, Some("Once"), None);
    fake.hold_writes();
    crate::ui_tests::click(&mut rt, "ticket-edit-save");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Ticket(t) if t.edit.as_ref().is_some_and(|e| e.busy)),
    );
    crate::ui_tests::click(&mut rt, "ticket-edit-save");
    fake.release_writes();
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Ticket(t) if t.edit.is_none()),
    );
    assert_eq!(sent(&fake), [json!({"at":7,"title":"Once"})]);
}

#[test]
fn edit_sheets_on_phone_and_mac_in_light_and_dark() {
    for (size, tag) in [(PHONE, "phone"), (MAC, "mac")] {
        for dark in [false, true] {
            let fake = Arc::new(Fake::console());
            running(&fake);
            let mut rt = start(&fake, size);
            draft(&mut rt, Some("Keep claim leases current"), None);
            rt.set_system_dark(dark);
            rt.frame(1.0 / 60.0);
            let shade = if dark { "dark" } else { "light" };
            compare(&mut rt, &format!("ticket-edit-{tag}-{shade}"));
        }
    }
}
