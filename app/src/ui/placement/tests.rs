//! The machine controls on the role's sheet and in the thread's menu, at both sizes, from the
//! console's fixtures.

use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};

use super::State;
use crate::fixtures::Fake;
use crate::ui::{Screen, home, sheet, thread};
use crate::ui_tests::{
    KEPT, MAC, PHONE, has, home_settled, kept, read, runtime, tap, texts, until,
};

const THREAD: &str = "/api/topics/10";

/// The fixtures' thread 10 with no subscribers, whose lines would push the iPhone sheet's
/// Machine row below the half it opens at.
fn subscriberless() -> Value {
    let mut thread: Value =
        serde_json::from_str(crate::fixtures::thread::serve(THREAD).unwrap()).unwrap();
    thread["subscribers"] = json!([]);
    thread.as_object_mut().unwrap().remove("members");
    thread
}

/// The fixtures' thread 10 with flywheel's machine fields: `own` saved for the thread and
/// `sessions` running for it.
fn thread_on(own: Option<&str>, sessions: Value) -> String {
    let mut thread = subscriberless();
    thread["role_machines"] = json!([{"role": "flywheel", "default_host": "box",
        "saved_override": own, "selected_host": own.unwrap_or("box"), "generation": 1,
        "sessions": sessions}]);
    thread.to_string()
}

fn session(state: &str, reason: Value) -> Value {
    json!([{"activation": 8, "machines": {"selected_host": "mac", "actual_host": "mac",
        "state": state, "blocking_reason": reason, "delivery_state": null}}])
}

fn started(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt
}

/// Thread 10, read, with its machines read too.
fn on_thread(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = started(fake, size);
    rt.update(|st, _| thread::open(st, KEPT.into(), 10, "Opened".into()));
    until(&mut rt, |st| {
        st.placement.hosts.is_some()
            && st.screens.iter().any(|(_, s)| {
                matches!(s, Screen::Thread(t) if t.idle() && !matches!(t.read, thread::Read::Loading))
            })
    });
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    rt
}

/// Opens the thread's ⋯.
fn menu(rt: &mut Runtime<State>) {
    tap(rt, "thread-more");
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
}

/// Opens flywheel's choice of machine from the thread's ⋯, Machine.
fn choose(rt: &mut Runtime<State>) {
    menu(rt);
    tap(rt, "thread-machine");
    // The iPhone's sheet leaves before the dialog takes a press.
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    says(rt, "Flywheel: ");
    press(rt, "placement-role-flywheel");
}

/// Presses `key` and waits for what it sends or reads to land.
fn press(rt: &mut Runtime<State>, key: &str) {
    tap(rt, key);
    until(rt, |st| {
        !st.placement.ask.as_ref().is_some_and(|a| a.acting)
    });
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
}

fn sent(fake: &Fake) -> Vec<(String, Value)> {
    fake.written()
        .into_iter()
        .filter(|(_, url, _)| url.contains("/api/roles/"))
        .map(|(_, url, body)| {
            let path = url[url.find("/api/").unwrap()..].to_owned();
            (path, serde_json::from_slice(&body).unwrap())
        })
        .collect()
}

#[track_caller]
fn says(rt: &Runtime<State>, part: &str) {
    let words = texts(rt);
    assert!(words.iter().any(|w| w.contains(part)), "{part}: {words:?}");
}

#[test]
fn the_default_is_changed_from_the_role_sheet() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        let mut rt = started(&fake, size);
        rt.update(|st, _| sheet::open(st, "flywheel"));
        until(&mut rt, |st| {
            st.placement.hosts.is_some() && matches!(st.top(), Screen::Sheet(s) if s.has_machines())
        });
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
        tap(&mut rt, "machines-default");
        rt.frame(1.0 / 60.0);
        says(&rt, "Default machine for Flywheel");
        fake.answer_writes(
            200,
            r#"{"ok":true,"text":"flywheel starts new threads on mac; threads that have a machine stay there"}"#,
        );
        press(&mut rt, "placement-to-mac");
        assert_eq!(
            sent(&fake),
            [(
                "/api/roles/flywheel/host".to_owned(),
                json!({"host": "mac"})
            )]
        );
        says(&rt, "flywheel starts new threads on mac");
    }
}

#[test]
fn a_thread_with_no_placement_is_given_a_machine() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        fake.serve(THREAD, thread_on(None, json!([])));
        let mut rt = on_thread(&fake, size);
        choose(&mut rt);
        fake.answer_writes(
            200,
            r#"{"ok":true,"text":"flywheel on topic:10 starts on mac"}"#,
        );
        press(&mut rt, "placement-to-mac");
        assert_eq!(
            sent(&fake),
            [(
                "/api/roles/flywheel/host".to_owned(),
                json!({"host": "mac", "subject": "topic:10"})
            )]
        );
        says(&rt, "flywheel on topic:10 starts on mac");
    }
}

#[test]
fn a_move_is_sent_again_only_once_its_confirmation_is_confirmed_and_shows_stop_pending() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        fake.serve(THREAD, thread_on(Some("box"), json!([])));
        let mut rt = on_thread(&fake, size);
        choose(&mut rt);
        fake.answer_writes(
            409,
            r#"{"error":"confirm","detail":["Logs already uploaded stay readable."]}"#,
        );
        press(&mut rt, "placement-to-mac");
        says(&rt, "Logs already uploaded stay readable.");
        says(&rt, "A move starts a fresh session and transfers no files.");
        assert_eq!(sent(&fake).len(), 1);

        fake.answer_writes(
            200,
            r#"{"ok":true,"text":"flywheel on topic:10: stop pending on box. It moves to mac"}"#,
        );
        fake.serve(
            THREAD,
            thread_on(Some("mac"), session("stop pending", Value::Null)),
        );
        press(&mut rt, "placement-confirm");
        let body = |confirm| {
            json!({"subject": "topic:10", "host": "mac", "abandon_lost": false,
                "confirm": confirm})
        };
        let path = "/api/roles/flywheel/move".to_owned();
        assert_eq!(
            sent(&fake),
            [(path.clone(), body(false)), (path, body(true))]
        );
        says(&rt, "stop pending on box. It moves to mac");
        press(&mut rt, "placement-cancel");
        until(&mut rt, |st| {
            st.screens
                .iter()
                .any(|(_, s)| matches!(s, Screen::Thread(t) if t.idle()))
        });
        rt.frame(1.0 / 60.0);
        says(&rt, "stop pending");
    }
}

#[test]
fn a_refusal_shows_the_servers_reason() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        fake.serve(THREAD, thread_on(None, json!([])));
        let mut rt = on_thread(&fake, size);
        choose(&mut rt);
        fake.answer_writes(
            409,
            r#"{"error":"placement","detail":"remote role placement is off"}"#,
        );
        press(&mut rt, "placement-to-mac");
        says(&rt, "remote role placement is off");
    }
}

#[test]
fn a_lost_machine_is_abandoned_with_its_own_warning_and_only_then() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        fake.serve(
            THREAD,
            thread_on(Some("mac"), session("running", Value::Null)),
        );
        let mut rt = on_thread(&fake, size);
        choose(&mut rt);
        assert!(!has(&rt, "placement-abandon-box"));
        press(&mut rt, "placement-cancel");

        let reason = json!("machine unreachable; session state unknown");
        fake.serve(THREAD, thread_on(Some("mac"), session("unknown", reason)));
        let mut rt = on_thread(&fake, size);
        choose(&mut rt);
        says(&rt, "its code may still run there");
        fake.answer_writes(
            409,
            r#"{"error":"confirm","detail":["mac is treated as lost."]}"#,
        );
        press(&mut rt, "placement-abandon-box");
        says(&rt, "mac is treated as lost.");
        says(&rt, "Its code may still run there.");
        assert!(!texts(&rt).iter().any(|w| w.contains("has stopped")));
        fake.answer_writes(200, r#"{"ok":true,"text":"moving"}"#);
        press(&mut rt, "placement-confirm");
        assert_eq!(
            sent(&fake)[1].1,
            json!({"subject": "topic:10", "host": "box", "abandon_lost": true,
                "confirm": true})
        );
    }
}

#[test]
fn an_unanswered_send_reads_the_state_back_before_it_can_be_sent_again() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        fake.serve(THREAD, thread_on(None, json!([])));
        let mut rt = on_thread(&fake, size);
        choose(&mut rt);
        fake.lose_writes(true);
        fake.fail_reads(THREAD, Some(500));
        press(&mut rt, "placement-to-mac");
        says(&rt, "what it holds could not be read");
        tap(&mut rt, "placement-to-mac");
        assert_eq!(sent(&fake).len(), 1);

        fake.fail_reads(THREAD, None);
        press(&mut rt, "placement-check");
        says(&rt, "Yard did not answer. It now says: Thread 10 is on box");
        fake.answer_writes(200, r#"{"ok":true,"text":"placed"}"#);
        press(&mut rt, "placement-to-mac");
        assert_eq!(sent(&fake).len(), 2);
    }
}

#[test]
fn an_unanswered_send_is_still_held_back_after_the_dialog_is_closed_and_reopened() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        fake.serve(THREAD, thread_on(None, json!([])));
        let mut rt = on_thread(&fake, size);
        choose(&mut rt);
        fake.lose_writes(true);
        fake.fail_reads(THREAD, Some(500));
        press(&mut rt, "placement-to-mac");
        press(&mut rt, "placement-cancel");

        choose(&mut rt);
        says(&rt, "what it holds could not be read");
        tap(&mut rt, "placement-to-mac");
        assert_eq!(sent(&fake).len(), 1);
        press(&mut rt, "placement-cancel");

        fake.fail_reads(THREAD, None);
        choose(&mut rt);
        says(&rt, "Yard did not answer. It now says: Thread 10 is on box");
        fake.answer_writes(200, r#"{"ok":true,"text":"placed"}"#);
        press(&mut rt, "placement-to-mac");
        assert_eq!(sent(&fake).len(), 2);
    }
}

#[test]
fn an_answer_that_comes_after_its_dialog_is_closed_still_shows() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        fake.serve(THREAD, thread_on(None, json!([])));
        let mut rt = on_thread(&fake, size);
        choose(&mut rt);
        fake.hold_writes();
        fake.answer_writes(409, r#"{"error":"placement","detail":"not now"}"#);
        tap(&mut rt, "placement-to-mac");
        until(&mut rt, |_| !sent(&fake).is_empty());
        press(&mut rt, "placement-cancel");
        // Reopened while the send is still out: it waits, and is told the refusal.
        menu(&mut rt);
        tap(&mut rt, "thread-machine");
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        tap(&mut rt, "placement-role-flywheel");
        rt.frame(1.0 / 60.0);
        says(&rt, "Waiting for Yard to answer the last send");
        fake.release_writes();
        until(&mut rt, |st| {
            !st.placement.ask.as_ref().is_some_and(|a| a.acting)
        });
        rt.frame(1.0 / 60.0);
        says(&rt, "not now");

        // Closed for good: the thread is still read again once the server takes it.
        fake.hold_writes();
        fake.answer_writes(200, r#"{"ok":true,"text":"placed"}"#);
        tap(&mut rt, "placement-to-mac");
        until(&mut rt, |_| sent(&fake).len() == 2);
        press(&mut rt, "placement-cancel");
        fake.serve(
            THREAD,
            thread_on(Some("mac"), session("stop pending", Value::Null)),
        );
        fake.release_writes();
        until(&mut rt, |st| {
            matches!(st.top(), Screen::Thread(t) if matches!(&t.read, thread::Read::Ready(r)
                if r.role_machines.iter().any(|m| m.saved_override.is_some())))
        });
        rt.frame(1.0 / 60.0);
        says(&rt, "stop pending");
    }
}

#[test]
fn nothing_offers_a_choice_without_machine_fields_or_with_one_machine() {
    let mut system: Value =
        serde_json::from_str(crate::fixtures::system::serve("/api/system").unwrap()).unwrap();
    system["hosts"].as_array_mut().unwrap().truncate(1);
    for size in [PHONE, MAC] {
        // An older server: no read has machine fields.
        let fake = Arc::new(Fake::console());
        let source = crate::fixtures::roles::ROLES
            .iter()
            .find(|(name, _)| *name == "flywheel")
            .unwrap()
            .1;
        let mut role: Value = serde_json::from_str(source).unwrap();
        role.as_object_mut().unwrap().remove("machines");
        fake.serve("/api/roles/flywheel", role.to_string());
        let mut thread = subscriberless();
        thread.as_object_mut().unwrap().remove("role_machines");
        fake.serve(THREAD, thread.to_string());
        let mut old = system.clone();
        old["hosts"] =
            serde_json::from_str::<Value>(crate::fixtures::system::serve("/api/system").unwrap())
                .unwrap()["hosts"]
                .clone();
        for host in old["hosts"].as_array_mut().unwrap() {
            host.as_object_mut().unwrap().remove("role_readiness");
        }
        fake.serve("/api/system", old.to_string());
        let mut rt = started(&fake, size);
        rt.update(|st, _| thread::open(st, KEPT.into(), 10, "Opened".into()));
        until(&mut rt, |st| {
            matches!(st.top(), Screen::Thread(t)
                if t.idle() && matches!(t.read, thread::Read::Ready(_)))
        });
        rt.frame(1.0 / 60.0);
        menu(&mut rt);
        assert!(has(&rt, "thread-rename"), "the menu is open");
        assert!(!has(&rt, "thread-machine"));

        let mut rt = started(&fake, size);
        rt.update(|st, _| sheet::open(st, "flywheel"));
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Sheet(s) if sheet::loaded(s)),
        );
        rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "machines-default"));
        assert!(read(&mut rt, |st| st.placement.hosts.is_none()));

        // One machine.
        let fake = Arc::new(Fake::console());
        fake.serve("/api/system", system.to_string());
        fake.serve(THREAD, thread_on(None, json!([])));
        let mut rt = on_thread(&fake, size);
        menu(&mut rt);
        assert!(has(&rt, "thread-rename"), "the menu is open");
        assert!(!has(&rt, "thread-machine"));
    }
}

#[test]
fn the_menu_lists_each_roles_machine() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        let mut thread = subscriberless();
        let role = |role, own: Option<&str>| {
            json!({"role": role, "default_host": "box", "saved_override": own,
                "selected_host": own.unwrap_or("box"), "generation": null, "sessions": []})
        };
        thread["role_machines"] = json!([role("flywheel", None), role("surveyor", Some("mac")),
            {"role": "design", "default_host": null, "hosts": ["box", "mac"],
                "saved_override": null, "selected_host": null, "sessions": []}]);
        fake.serve(THREAD, thread.to_string());
        let mut rt = on_thread(&fake, size);
        menu(&mut rt);
        tap(&mut rt, "thread-machine");
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        says(&rt, "Flywheel: box");
        says(&rt, "Surveyor: mac");
        says(&rt, "Design: not placed yet");
        press(&mut rt, "placement-role-surveyor");
        fake.answer_writes(409, r#"{"error":"confirm","detail":["why"]}"#);
        press(&mut rt, "placement-to-box");
        assert_eq!(sent(&fake)[0].0, "/api/roles/surveyor/move");
    }
}
