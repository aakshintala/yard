//! Refused writes keep the owner's work, show the updating line and finish once, through the
//! real screen send paths. A closed app leaves a draft, not a background resend on relaunch.

use super::*;
use crate::fixtures::Fake;
use crate::ui_tests::{
    KEPT, MAC, PHONE, compare, has, home_settled, kept, press, read, runtime, tap, texts, until,
};
use rune::{Key, Runtime};
use std::sync::Arc;

const REFUSED: &str = r#"{"ok":false,"error":"deploying","detail":"Yard is updating"}"#;
const REPLY: &str = "/api/topics/10/reply";
const ANSWER: &str = "/api/questions/18/answer";

fn replies(fake: &Fake, path: &str) -> Vec<serde_json::Value> {
    fake.written()
        .into_iter()
        .filter(|(_, u, _)| u.ends_with(path))
        .map(|(_, _, b)| serde_json::from_slice(&b).unwrap())
        .collect()
}

fn thread(st: &State) -> &thread::Thread {
    match st.top() {
        Screen::Thread(t) => t,
        _ => panic!("thread is open"),
    }
}

fn open_thread(rt: &mut Runtime<State>) {
    rt.update(|st, _| thread::open(st, KEPT.into(), 10, "Thread".into()));
    until(rt, |st| {
        thread(st).idle() && matches!(thread(st).read, thread::Read::Ready(_))
    });
}

fn type_in(rt: &mut Runtime<State>, key: &str, words: &str) {
    tap(rt, key);
    for c in words.chars() {
        press(rt, Key::Text(c.to_string()));
    }
}

fn pending(rt: &mut Runtime<State>) {
    until(rt, |st| st.updating > 0);
    assert!(has(rt, "updating"));
    assert!(
        texts(rt).contains(
            &"Yard is updating. Your write is kept and will be sent automatically.".into()
        )
    );
}

#[test]
fn a_refused_reply_stays_visible_and_is_sent_once_after_the_update_on_phone_and_mac() {
    for (size, drawing) in [(PHONE, "updating-phone"), (MAC, "updating-mac")] {
        let fake = Arc::new(Fake::console());
        let mut rt = runtime(&fake, kept(KEPT), size);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        open_thread(&mut rt);
        fake.answer_each(REPLY, &[(409, REFUSED)]);
        type_in(&mut rt, "reply", "Please keep these words");
        tap(&mut rt, "send");
        pending(&mut rt);
        assert_eq!(
            read(&mut rt, |st| thread(st).draft.text.clone()),
            "Please keep these words"
        );
        assert_eq!(
            read(&mut rt, |st| st
                .prefs
                .get::<String>(&format!("draft:thread:{KEPT}:10"))),
            Some("Please keep these words".into())
        );
        rt.update(|st, _| thread::send(st, 10));
        compare(&mut rt, drawing);
        fake.answer_each(REPLY, &[(200, r#"{"ok":true}"#)]);
        until(&mut rt, |st| !thread(st).sending && st.updating == 0);
        assert_eq!(read(&mut rt, |st| thread(st).draft.text.clone()), "");
        assert!(!has(&rt, "updating"));
        let sent = replies(&fake, REPLY);
        assert!(sent.len() >= 2);
        assert!(
            sent.iter()
                .all(|body| body["text"] == "Please keep these words")
        );
        let before = sent.len();
        rt.frame(60.0);
        until(&mut rt, |st| thread(st).idle());
        assert_eq!(
            replies(&fake, REPLY).len(),
            before,
            "acceptance ends the retry loop"
        );
    }
}

#[test]
fn a_refused_question_answer_keeps_its_note_and_either_finishes_once_or_shows_the_usual_stale_error()
 {
    for (status, body) in [
        (200, r#"{"ok":true}"#),
        (409, r#"{"ok":false,"error":"closed"}"#),
    ] {
        let fake = Arc::new(Fake::console());
        let mut rt = runtime(&fake, kept(KEPT), (390.0, 2400.0));
        open_thread(&mut rt);
        fake.answer_each(ANSWER, &[(409, REFUSED)]);
        tap(&mut rt, "pick-18-B");
        tap(&mut rt, "add-note-18");
        type_in(&mut rt, "note-18", "Only for approvals");
        tap(&mut rt, "send-answer-18");
        pending(&mut rt);
        assert_eq!(
            read(&mut rt, |st| thread(st).cards.note(18)),
            "Only for approvals"
        );
        fake.answer_each(ANSWER, &[(status, body)]);
        until(&mut rt, |st| !thread(st).sending && st.updating == 0);
        let writes = replies(&fake, ANSWER);
        assert!(writes.len() >= 2);
        assert!(writes.iter().all(|body| body == &serde_json::json!({"option":"B", "text":"Only for approvals"})));
        let before = writes.len();
        if status == 200 {
            assert_eq!(read(&mut rt, |st| thread(st).cards.note(18)), "");
        } else {
            assert!(texts(&rt).contains(&"Not sent: closed".into()));
            assert_eq!(
                read(&mut rt, |st| thread(st).cards.note(18)),
                "Only for approvals"
            );
        }
        rt.frame(60.0);
        until(&mut rt, |st| thread(st).idle());
        assert_eq!(replies(&fake, ANSWER).len(), before);
    }
}

#[test]
fn a_new_post_waits_in_its_channel_and_is_sent_once() {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    tap(&mut rt, "channel-identities");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if matches!(c.read, channel::Read::Ready)),
    );
    fake.answer_each("/api/topics", &[(409, REFUSED)]);
    tap(&mut rt, "compose-text");
    press(&mut rt, Key::End);
    for c in "Keep this new post".chars() {
        press(&mut rt, Key::Text(c.to_string()));
    }
    tap(&mut rt, "compose-send");
    pending(&mut rt);
    assert!(read(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if c.draft.text().contains("Keep this new post"))
    ));
    rt.update(|st, _| channel::send(st));
    fake.answer_each("/api/topics", &[(200, r#"{"ok":true}"#)]);
    until(&mut rt, |st| {
        st.updating == 0 && matches!(st.top(), Screen::Channel(c) if !c.sending)
    });
    let before = replies(&fake, "/api/topics").len();
    assert!(before >= 2);
    rt.frame(60.0);
    assert_eq!(replies(&fake, "/api/topics").len(), before);
    assert!(read(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if c.draft.text().is_empty())
    ));
}

fn draft_file(label: &str) -> (std::path::PathBuf, std::path::PathBuf, Prefs) {
    let dir =
        std::env::temp_dir().join(format!("yard-update-draft-{}-{label}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("prefs.json");
    let mut prefs = Prefs::at(&file);
    prefs.set("origin", KEPT).unwrap();
    (dir, file, prefs)
}

#[test]
fn closing_the_app_while_a_reply_or_answer_waits_keeps_its_text_as_a_draft() {
    for answer in [false, true] {
        let (dir, file, prefs) = draft_file(if answer { "answer" } else { "reply" });
        let fake = Arc::new(Fake::console());
        let mut rt = runtime(&fake, prefs, (390.0, 2400.0));
        open_thread(&mut rt);
        let path = if answer { ANSWER } else { REPLY };
        fake.answer_each(path, &[(409, REFUSED)]);
        if answer {
            tap(&mut rt, "pick-18-B");
            tap(&mut rt, "add-note-18");
            type_in(&mut rt, "note-18", "Keep my note");
            tap(&mut rt, "send-answer-18");
        } else {
            type_in(&mut rt, "reply", "Keep my reply");
            tap(&mut rt, "send");
        }
        pending(&mut rt);
        let before = replies(&fake, path).len();
        drop(rt);
        fake.answer_each(path, &[(200, r#"{"ok":true}"#)]);
        let mut rt = runtime(&fake, Prefs::at(&file), (390.0, 2400.0));
        open_thread(&mut rt);
        if answer {
            assert_eq!(
                read(&mut rt, |st| thread(st).cards.note(18)),
                "Keep my note"
            );
        } else {
            assert_eq!(
                read(&mut rt, |st| thread(st).draft.text.clone()),
                "Keep my reply"
            );
        }
        assert!(
            !has(&rt, "updating"),
            "a relaunch restores a draft, not an automatic send"
        );
        assert_eq!(replies(&fake, path).len(), before);
        drop(rt);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[test]
fn reopening_a_waiting_card_cannot_send_it_twice_and_completion_updates_the_new_screen() {
    for kind in ["form", "answer", "close"] {
        let fake = Arc::new(Fake::console());
        if kind == "form" {
            let mut fixture: serde_json::Value =
                serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap())
                    .unwrap();
            let post = fixture["posts"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|p| p["id"] == 18)
                .unwrap();
            post["question"]["options"] = serde_json::json!([]);
            post["card"] = serde_json::json!({"v":1,"fields":[{"key":"why","type":"text","label":"Note"}],"buttons":[{"id":"go","label":"Send","says":"Send the note","primary":true}],"values":{"why":""}});
            fake.serve("/api/topics/10", fixture.to_string());
        }
        let mut rt = runtime(&fake, kept(KEPT), (390.0, 2400.0));
        open_thread(&mut rt);
        let old_uid = read(&mut rt, |st| thread(st).uid());
        let path = if kind == "close" {
            "/api/questions/18/close"
        } else {
            ANSWER
        };
        fake.answer_each(path, &[(409, REFUSED)]);
        if kind == "form" {
            type_in(&mut rt, "field-18-why", "Keep this form text");
            tap(&mut rt, "button-18-go");
        } else {
            tap(&mut rt, "add-note-18");
            type_in(&mut rt, "note-18", "Keep my note");
            if kind == "answer" {
                tap(&mut rt, "pick-18-B");
                tap(&mut rt, "send-answer-18");
            } else {
                rt.update(|st, tx| thread::send_close(st, 10, 18, tx));
            }
        }
        pending(&mut rt);
        rt.update(|st, _| super::back(st));
        open_thread(&mut rt);
        assert_ne!(read(&mut rt, |st| thread(st).uid()), old_uid);
        // Even a second send dispatched directly cannot bypass the pending-write guard.
        if kind == "form" {
            tap(&mut rt, "button-18-go");
        } else {
            if kind == "answer" {
                tap(&mut rt, "pick-18-B");
            }
            rt.update(|st, tx| {
                if kind == "answer" {
                    thread::send_answer(st, 10, tx);
                } else {
                    thread::send_close(st, 10, 18, tx);
                }
            });
        }
        assert!(
            read(&mut rt, |st| !thread(st).sending
                && !thread(st).cards.sending),
            "reopening and pressing again does not start another send"
        );
        let reads = read(&mut rt, |st| st.thread_answers);
        fake.answer_each(path, &[(200, r#"{"ok":true}"#)]);
        until(&mut rt, |st| {
            st.updating == 0
                && !thread(st).sending
                && !thread(st).cards.sending
                && thread(st).idle()
        });
        assert!(
            read(&mut rt, |st| st.thread_answers) > reads,
            "completion refreshes the reopened thread"
        );
        if kind == "form" {
            assert!(read(&mut rt, |st| st
                .prefs
                .get::<String>(&cards::forms_key(KEPT, 10))
                .is_none()));
            // The fixture still offers the form: its restored field is now blank.
            tap(&mut rt, "button-18-go");
            until(&mut rt, |st| !thread(st).cards.sending);
            assert_eq!(replies(&fake, path).last().unwrap()["values"]["why"], "");
        } else {
            assert_eq!(read(&mut rt, |st| thread(st).cards.note(18)), "");
        }
        let before = replies(&fake, path).len();
        rt.frame(60.0);
        until(&mut rt, |st| thread(st).idle());
        assert_eq!(replies(&fake, path).len(), before);
    }
}

#[test]
fn a_form_refused_during_an_update_keeps_its_text_after_a_relaunch() {
    let (dir, file, prefs) = draft_file("form");
    let fake = Arc::new(Fake::console());
    let mut fixture: serde_json::Value =
        serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap()).unwrap();
    let post = fixture["posts"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|p| p["id"] == 18)
        .unwrap();
    post["question"]["options"] = serde_json::json!([]);
    post["card"] = serde_json::json!({"v":1, "fields":[{"key":"why", "type":"text", "label":"Note"}],
        "buttons":[{"id":"go", "label":"Send", "says":"Send the note", "primary":true}], "values":{"why":""}});
    fake.serve("/api/topics/10", fixture.to_string());
    let mut rt = runtime(&fake, prefs, (390.0, 2400.0));
    open_thread(&mut rt);
    fake.answer_each(ANSWER, &[(409, REFUSED)]);
    type_in(&mut rt, "field-18-why", "Keep this form text");
    tap(&mut rt, "button-18-go");
    pending(&mut rt);
    drop(rt);
    let before = replies(&fake, ANSWER).len();
    assert!(before >= 1);
    fake.answer_each(ANSWER, &[(200, r#"{"ok":true}"#)]);
    let mut rt = runtime(&fake, Prefs::at(&file), (390.0, 2400.0));
    open_thread(&mut rt);
    assert!(!has(&rt, "updating"));
    assert_eq!(replies(&fake, ANSWER).len(), before);
    tap(&mut rt, "button-18-go");
    until(&mut rt, |st| !thread(st).cards.sending);
    let writes = replies(&fake, ANSWER);
    assert_eq!(writes.len(), before + 1);
    assert!(
        writes.iter().all(|body| body
            == &serde_json::json!({"source":"go", "values":{"why":"Keep this form text"}}))
    );
    assert!(read(&mut rt, |st| st
        .prefs
        .get::<String>(&cards::forms_key(KEPT, 10))
        .is_none()));
    drop(rt);
    std::fs::remove_dir_all(&dir).unwrap();
}
