//! Update refusals must not lose a write, duplicate an accepted write or turn a stale answer
//! into an endless retry. All waits here are scripted, without a clock or a network.

use std::sync::Mutex;
use std::time::Duration;

use super::*;
use crate::client::{picture, signed, thread};
use crate::fixtures::{Fake, Passkeys};

const ORIGIN: &str = "https://yard.example";
const DEPLOYING: &str = r#"{"ok":false,"error":"deploying","detail":"Yard is updating"}"#;
const LEGACY: &str = r#"{"ok":false,"error":"deploy-1 is not finished, so nothing was done: try again once `yard deploy status` shows it finished"}"#;

#[test]
fn a_refused_write_keeps_its_body_waits_with_a_cap_and_stops_after_one_acceptance() {
    let fake = Fake::console();
    fake.answer_each(
        "/api/topics/10/reply",
        &[
            (409, DEPLOYING),
            (409, LEGACY),
            (409, DEPLOYING),
            (409, DEPLOYING),
            (409, DEPLOYING),
            (200, r#"{"ok":true}"#),
        ],
    );
    let pauses = Mutex::new(Vec::new());
    let notices = Mutex::new(Vec::new());
    let pause = |delay| {
        pauses.lock().unwrap().push(delay);
        true
    };
    let changed = |on| notices.lock().unwrap().push(on);
    {
        let fetch = Waiting::new(&fake, &pause, &changed);
        thread::reply(
            &fetch,
            ORIGIN,
            10,
            "Keep these words",
            &[7],
            Some(3),
            &["design".into()],
            &[],
            None,
        )
        .unwrap();
    }
    assert_eq!(
        *pauses.lock().unwrap(),
        [1, 2, 4, 5, 5].map(Duration::from_secs)
    );
    assert_eq!(*notices.lock().unwrap(), [true, false]);
    let writes = fake.written();
    assert_eq!(writes.len(), 6);
    for (_, url, body) in writes {
        assert_eq!(url, "https://yard.example/api/topics/10/reply");
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({
                "text":"Keep these words", "files":[7], "reply_to":3, "tags":["design"]
            })
        );
    }
}

#[test]
fn a_stale_answer_or_an_unknown_outcome_after_a_refusal_is_never_retried() {
    for status in [200, 409, 401, 500] {
        let fake = Fake::console();
        let terminal = if status == 200 {
            r#"{"ok":true}"#
        } else {
            r#"{"ok":false,"error":"closed"}"#
        };
        fake.answer_each(
            "/api/questions/18/answer",
            &[(409, DEPLOYING), (status, terminal)],
        );
        let pause = |_| true;
        let changed = |_| {};
        let fetch = Waiting::new(&fake, &pause, &changed);
        let result = thread::answer(&fetch, &Passkeys::signing(), ORIGIN, 18, "A", "Note", &[]);
        assert_eq!(fake.written().len(), 2);
        assert_eq!(result.is_ok(), status == 200);
        if status == 409 {
            assert_eq!(result, Err(picture::WriteError::Refused("closed".into())));
        }
    }
    let fake = Fake::console();
    fake.answer_writes(409, DEPLOYING);
    let pause = |_| {
        fake.lose_writes(true);
        true
    };
    let changed = |_| {};
    let fetch = Waiting::new(&fake, &pause, &changed);
    assert_eq!(
        thread::reply(&fetch, ORIGIN, 10, "Once", &[], None, &[], &[], None),
        Err(picture::WriteError::NoAnswer)
    );
    assert_eq!(
        fake.written().len(),
        2,
        "a missing answer may conceal a committed write"
    );
}

#[test]
fn an_older_server_accepts_a_post_without_a_wait_and_other_conflicts_are_not_updates() {
    for (status, body) in [
        (200, r#"{"ok":true}"#),
        (409, r#"{"ok":false,"error":"revision"}"#),
        (409, r#"{"ok":false,"error":"confirm"}"#),
        (409, "not JSON"),
    ] {
        let fake = Fake::console();
        fake.answer_writes(status, body);
        let pause = |_| panic!("not an update refusal");
        let changed = |_| panic!("no updating line");
        let fetch = Waiting::new(&fake, &pause, &changed);
        let _ = thread::reply(&fetch, ORIGIN, 10, "Once", &[], None, &[], &[], None);
        assert_eq!(fake.written().len(), 1);
    }
}

#[test]
fn a_signed_answer_gets_a_fresh_challenge_after_each_update_refusal() {
    let fake = Fake::console();
    fake.answer_each(
        "/api/questions/18/answer",
        &[(409, DEPLOYING), (200, r#"{"ok":true}"#)],
    );
    let pause = |_| true;
    let changed = |_| {};
    let fetch = Waiting::new(&fake, &pause, &changed);
    signed::write(
        &fetch,
        &Passkeys::signing(),
        ORIGIN,
        "/api/questions/18/answer",
        br#"{"option":"A"}"#,
    )
    .unwrap();
    assert_eq!(fake.challenges().len(), 2);
    assert_eq!(
        fake.headers(),
        [
            (
                "https://yard.example/api/questions/18/answer".into(),
                "X-Yard-Challenge: c-1".into()
            ),
            (
                "https://yard.example/api/questions/18/answer".into(),
                "X-Yard-Challenge: c-2".into()
            ),
        ]
    );
}

#[test]
fn signed_actions_unpark_and_resume_wait_with_fresh_challenges_and_keep_confirm_replies() {
    use crate::client::{settings, system, ticket};
    for path in [
        "/api/actions/stop-lane",
        "/api/actions/restart-workers",
        "/api/actions/restart-role",
        "/api/tickets/t-1/unpark",
        "/api/actions/resume",
    ] {
        for refusal in [DEPLOYING, LEGACY] {
            let fake = Fake::console();
            let terminal = if path.ends_with("unpark") || path.ends_with("resume") {
                (409, r#"{"error":"confirm","detail":["Still blocked"]}"#)
            } else {
                (200, r#"{"ok":true,"text":"Done"}"#)
            };
            fake.answer_each(path, &[(409, refusal), terminal]);
            let notices = Mutex::new(Vec::new());
            let pauses = Mutex::new(Vec::new());
            let pause = |delay| {
                pauses.lock().unwrap().push(delay);
                true
            };
            let changed = |on| notices.lock().unwrap().push(on);
            {
                let fetch = Waiting::new(&fake, &pause, &changed);
                let passkey = Passkeys::signing();
                match path {
                    "/api/tickets/t-1/unpark" => assert_eq!(
                        ticket::unpark(&fetch, &passkey, ORIGIN, "t-1", "Keep note", false),
                        Ok(ticket::Unparked::Confirm(vec!["Still blocked".into()]))
                    ),
                    "/api/actions/resume" => assert_eq!(
                        system::resume(&fetch, &passkey, ORIGIN, false),
                        Ok(system::Resumed::Confirm(vec!["Still blocked".into()]))
                    ),
                    _ => {
                        let action = match path {
                            "/api/actions/stop-lane" => settings::Stop::Lane {
                                ticket: "t-1".into(),
                                why: "Keep note".into(),
                            },
                            "/api/actions/restart-workers" => settings::Stop::RestartWorkers,
                            _ => settings::Stop::RestartRole("chief".into()),
                        };
                        assert_eq!(
                            settings::stop(&fetch, &passkey, ORIGIN, &action),
                            Ok("Done".into())
                        );
                    }
                }
            }
            assert_eq!(*pauses.lock().unwrap(), [Duration::from_secs(1)]);
            assert_eq!(*notices.lock().unwrap(), [true, false]);
            assert_eq!(fake.challenges().len(), 2);
            let writes = fake.written();
            assert_eq!(writes.len(), 2);
            assert_eq!(writes[0].2, writes[1].2);
            assert_eq!(
                fake.headers(),
                [
                    (format!("{ORIGIN}{path}"), "X-Yard-Challenge: c-1".into()),
                    (format!("{ORIGIN}{path}"), "X-Yard-Challenge: c-2".into())
                ]
            );
        }
    }
}

#[test]
fn a_refused_upload_retains_its_bytes_and_a_closed_app_stops_retrying() {
    let fake = Fake::console();
    fake.answer_uploads(Some((409, DEPLOYING)));
    let pause = |_| {
        fake.answer_uploads(Some((200, r#"{"id":7}"#)));
        true
    };
    let changed = |_| {};
    let fetch = Waiting::new(&fake, &pause, &changed);
    assert_eq!(
        crate::client::files::upload(&fetch, ORIGIN, "note.txt", false, b"Kept", &|_| {}),
        Ok(7)
    );
    assert_eq!(
        fake.uploads(),
        [
            (
                "https://yard.example/api/files".into(),
                "note.txt".into(),
                b"Kept".to_vec()
            ),
            (
                "https://yard.example/api/files".into(),
                "note.txt".into(),
                b"Kept".to_vec()
            ),
        ]
    );
    fake.answer_writes(409, DEPLOYING);
    let pause = |_| false;
    let fetch = Waiting::new(&fake, &pause, &changed);
    assert!(thread::reply(&fetch, ORIGIN, 10, "Kept", &[], None, &[], &[], None).is_err());
    assert_eq!(fake.written().len(), 1);
}
