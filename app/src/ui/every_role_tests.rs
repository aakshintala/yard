//! `@all` in the boxes (app.md, The box on the Mac): the "all" row of the `@` list, where it
//! stands and what picks it, and what a box sends.

use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};

use super::channel::tests::opened as channel_opened;
use super::compose::{Draft, Named, Names, with_all};
use super::display_names::Display;
use super::thread::tests::opened as thread_opened;
use super::{State, channel, mac_box, rich};
use crate::client::Method;
use crate::fixtures::Fake;
use crate::ui_tests::{KEPT, MAC, PHONE, has, kept, press, rect, runtime, until};

/// A role whose id starts with "all" beside one that does not.
fn names() -> Names {
    Names {
        roles: with_all(vec!["all-hands".into(), "surveyor".into()]),
        display: Display::new(),
        ..Names::default()
    }
}

fn typed(d: &mut Draft, s: &str) {
    for c in s.chars() {
        d.edit.insert(&c.to_string());
        d.changed(&names(), true);
    }
}

fn key(d: &mut Draft, key: Key) {
    d.key(
        &names(),
        &KeyEvent {
            key,
            mods: Default::default(),
        },
    );
}

/// The row each typing and then Return picks, with the keys between.
fn picks(letters: &str, moves: &[Key]) -> String {
    let mut d = Draft::new();
    typed(&mut d, letters);
    for k in moves {
        key(&mut d, k.clone());
    }
    key(&mut d, Key::Enter);
    d.text().trim_end().to_owned()
}

#[test]
fn all_is_last_and_only_its_exact_name_marks_it() {
    let mut d = Draft::new();
    typed(&mut d, "@al");
    let rows: Vec<Named> = d.choices(&names()).into_iter().map(|c| c.named).collect();
    assert_eq!(
        rows,
        [Named::Tag("all-hands".into()), Named::Tag("all".into())]
    );
    assert_eq!(picks("@", &[]), "@all-hands");
    assert_eq!(picks("@al", &[]), "@all-hands");
    assert_eq!(picks("@al", &[Key::Down]), "@all");
    assert_eq!(picks("@all", &[]), "@all");
    assert_eq!(picks("@ALL", &[]), "@all");
    // Moved from the exact name, the mark stays where it was put.
    assert_eq!(picks("@all", &[Key::Down]), "@all-hands");
    assert_eq!(picks("@all", &[Key::Up]), "@all-hands");
}

#[test]
fn all_is_a_mention_on_a_space_where_a_roles_name_is_one() {
    let mut d = Draft::new();
    let mut only = names();
    only.roles = with_all(vec!["surveyor".into()]);
    for c in "@all ".chars() {
        d.edit.insert(&c.to_string());
        d.changed(&only, true);
    }
    assert_eq!(
        d.new_thread().to,
        Some(crate::client::topics::To::One("all".into()))
    );

    let mut pasted = Draft::new();
    pasted.edit.insert("@all ");
    pasted.changed(&only, true);
    assert_eq!(pasted.new_thread().to, None, "pasted");

    // In code, `all` counts where a role's name does and nowhere else.
    for (around, mac) in [("`@_`", false), ("`@_`", true), ("```@_ hi", true)] {
        let tags = |name: &str| {
            let mut code = Draft::new();
            if mac {
                code.edit = rich::rich(code.edit);
            }
            for c in around.replace('_', name).chars() {
                code.edit.insert(&c.to_string());
                code.changed(&only, true);
            }
            code.new_thread().to
        };
        let role = tags("surveyor").is_some();
        assert_eq!(tags("all").is_some(), role, "{around} {mac}");
    }
}

fn frame(rt: &mut Runtime<State>) {
    rt.frame(1.0 / 60.0);
}

fn write(rt: &mut Runtime<State>, s: &str) {
    for c in s.chars() {
        press(rt, Key::Text(c.to_string()));
    }
    frame(rt);
}

/// The bodies written to `path`.
fn sent(fake: &Fake, path: &str) -> Vec<Value> {
    fake.written()
        .into_iter()
        .filter(|(m, url, _)| *m == Method::Json && url.ends_with(path))
        .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
        .collect()
}

/// "all" stands under every other row of the list whose rows are keyed `prefix`.
fn stands_last(rt: &Runtime<State>, prefix: &str) {
    let all = format!("{prefix}all");
    let last = rect(rt, &all)[1];
    let others: Vec<String> = rt
        .elements()
        .into_iter()
        .filter_map(|e| e.key)
        .filter(|k| k.starts_with(prefix) && *k != all)
        .collect();
    assert!(others.len() > 1, "{others:?}");
    for k in others {
        assert!(rect(rt, &k)[1] < last, "{k} is above all");
    }
}

#[test]
fn the_new_thread_box_offers_all_with_no_copy_and_sends_it_as_a_tag() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        let mut rt = channel_opened(&fake, size, "channel-identities");
        crate::ui_tests::tap(&mut rt, "compose-text");
        frame(&mut rt);
        write(&mut rt, "@");
        assert!(has(&rt, "choice-all"), "{size:?}");
        stands_last(&rt, "choice-");
        assert!(
            has(&rt, "copy-surveyor") && !has(&rt, "copy-all"),
            "{size:?}"
        );
        crate::ui_tests::tap(&mut rt, "choice-all");
        frame(&mut rt);
        write(&mut rt, "look");
        crate::ui_tests::tap(&mut rt, "compose-send");
        until(&mut rt, |_| !sent(&fake, "/api/topics").is_empty());
        let body = sent(&fake, "/api/topics").remove(0);
        assert_eq!(body["tags"], json!(["all"]), "{size:?} {body}");
        assert_eq!(body["text"], json!("@all look"), "{size:?}");
    }
}

#[test]
fn the_box_of_a_role_page_offers_no_all() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        let mut rt = channel_opened(&fake, size, "role-surveyor");
        crate::ui_tests::tap(&mut rt, "compose-text");
        frame(&mut rt);
        write(&mut rt, "@");
        assert!(
            has(&rt, "choice-surveyor") && !has(&rt, "choice-all"),
            "{size:?}"
        );
        write(&mut rt, "all look");
        crate::ui_tests::tap(&mut rt, "compose-send");
        until(&mut rt, |_| !sent(&fake, "/api/topics").is_empty());
        let body = sent(&fake, "/api/topics").remove(0);
        assert_eq!(body["to"], json!("surveyor"), "{size:?} {body}");
        assert_eq!(body["tags"], json!([]), "{size:?}");
    }
}

#[test]
fn the_reply_box_offers_all_and_tags_it_beside_a_role() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        let mut rt = thread_opened(&fake, size, 10);
        crate::ui_tests::tap(&mut rt, "reply");
        frame(&mut rt);
        write(&mut rt, "@");
        assert!(has(&rt, "reply-choice-all"), "{size:?}");
        stands_last(&rt, "reply-choice-");
        write(&mut rt, "all @surveyor look");
        fake.answer_writes(200, r#"{"ok":true,"text":"Sent","post":99}"#);
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, |_| !sent(&fake, "/api/topics/10/reply").is_empty());
        let body = sent(&fake, "/api/topics/10/reply").remove(0);
        assert_eq!(body["tags"], json!(["all", "surveyor"]), "{size:?} {body}");
    }
}

#[test]
fn a_direct_reply_box_offers_no_all() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        let mut rt = mac_box::tests::direct(&fake, size);
        crate::ui_tests::tap(&mut rt, "reply");
        frame(&mut rt);
        write(&mut rt, "@");
        assert!(has(&rt, "reply-panel"), "{size:?}");
        assert!(!has(&rt, "reply-choice-all"), "{size:?}");
        write(&mut rt, "all look");
        fake.answer_writes(200, r#"{"ok":true,"text":"Sent","post":99}"#);
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, |_| {
            !sent(&fake, "/api/topics/500/reply").is_empty()
        });
        let body = sent(&fake, "/api/topics/500/reply").remove(0);
        assert_eq!(body["tags"], json!([]), "{size:?} {body}");
    }
}

#[test]
fn a_direct_reply_keeps_another_roles_name_plain_text() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        fake.serve(
            "/api/topics/500",
            json!({
                "id": 500, "title": "T", "state": "open", "posts": [],
                "members": ["owner", "design"], "direct_role": "design",
                "direct_split": true,
            })
            .to_string(),
        );
        let mut rt = thread_opened(&fake, size, 500);
        crate::ui_tests::tap(&mut rt, "reply");
        frame(&mut rt);
        write(&mut rt, "@");
        assert!(has(&rt, "reply-choice-design"), "{size:?}");
        assert!(!has(&rt, "reply-choice-surveyor"), "{size:?}");
        write(&mut rt, "surveyor look");
        fake.answer_writes(200, r#"{"ok":true,"text":"Sent","post":99}"#);
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, |_| {
            !sent(&fake, "/api/topics/500/reply").is_empty()
        });
        let body = sent(&fake, "/api/topics/500/reply").remove(0);
        assert_eq!(body["text"], json!("@surveyor look"), "{size:?} {body}");
        assert_eq!(body["tags"], json!([]), "{size:?} {body}");
    }
}

#[test]
fn a_direct_reply_does_not_broadcast_a_name_typed_before_its_first_read() {
    let fake = Arc::new(Fake::console());
    fake.serve(
        "/api/topics/500",
        json!({
            "id": 500, "title": "T", "state": "open", "posts": [],
            "members": ["owner", "design"], "direct_role": "design", "direct_split": true,
        })
        .to_string(),
    );
    fake.hold_reads("/api/topics/500");
    let mut rt = runtime(&fake, kept(KEPT), MAC);
    rt.update(|st, _| super::home::refresh(st));
    until(&mut rt, crate::ui_tests::home_settled);
    rt.update(|st, _| super::thread::open(st, KEPT.into(), 500, "T".into()));
    until(&mut rt, |_| fake.blocked() > 0);
    crate::ui_tests::tap(&mut rt, "reply");
    write(&mut rt, "@all look");
    assert!(crate::ui_tests::read(&mut rt, |st| matches!(
        st.top(), super::Screen::Thread(t) if t.draft.pills().any(|(_, id)| id == "all")
    )));
    fake.release_reads();
    until(
        &mut rt,
        |st| matches!(st.top(), super::Screen::Thread(t) if matches!(t.read, super::thread::Read::Ready(_))),
    );
    assert!(crate::ui_tests::read(&mut rt, |st| matches!(
        st.top(), super::Screen::Thread(t) if t.draft.pills().next().is_none()
    )));
    fake.answer_writes(200, r#"{"ok":true,"text":"Sent","post":99}"#);
    crate::ui_tests::tap(&mut rt, "send");
    until(&mut rt, |_| {
        !sent(&fake, "/api/topics/500/reply").is_empty()
    });
    let body = sent(&fake, "/api/topics/500/reply").remove(0);
    assert_eq!(body["text"], json!("@all look"));
    assert_eq!(body["tags"], json!([]));
}

/// A console whose nav is the fixture's as `change` leaves it.
fn with_nav(change: impl FnOnce(&mut Value)) -> Arc<Fake> {
    let fake = Arc::new(Fake::console());
    let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
    change(&mut nav);
    fake.serve("/api/nav", nav.to_string());
    fake
}

/// The one new thread sent from the open box, once Send is pressed.
fn new_thread_sent(rt: &mut Runtime<State>, fake: &Fake) -> Value {
    crate::ui_tests::tap(rt, "compose-send");
    until(rt, |_| !sent(fake, "/api/topics").is_empty());
    sent(fake, "/api/topics").remove(0)
}

/// The one reply sent from the box of thread 10, once Send is pressed.
fn reply_sent(rt: &mut Runtime<State>, fake: &Fake) -> Value {
    fake.answer_writes(200, r#"{"ok":true,"text":"Sent","post":99}"#);
    crate::ui_tests::tap(rt, "send");
    until(rt, |_| !sent(fake, "/api/topics/10/reply").is_empty());
    sent(fake, "/api/topics/10/reply").remove(0)
}

fn new_thread_box(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = channel_opened(fake, size, "channel-identities");
    crate::ui_tests::tap(&mut rt, "compose-text");
    frame(&mut rt);
    rt
}

fn reply_box(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = thread_opened(fake, size, 10);
    crate::ui_tests::tap(&mut rt, "reply");
    frame(&mut rt);
    rt
}

#[test]
fn both_boxes_offer_and_send_all_when_the_nav_names_no_role() {
    for size in [PHONE, MAC] {
        let no_roles = || {
            with_nav(|nav| {
                nav["roles"] = json!({});
                nav["direct"] = json!([]);
            })
        };
        let fake = no_roles();
        let mut rt = new_thread_box(&fake, size);
        write(&mut rt, "@");
        assert!(has(&rt, "choice-all"), "{size:?}");
        write(&mut rt, "all look");
        let body = new_thread_sent(&mut rt, &fake);
        assert_eq!(body["tags"], json!(["all"]), "{size:?} {body}");

        let fake = no_roles();
        let mut rt = reply_box(&fake, size);
        write(&mut rt, "@");
        assert!(has(&rt, "reply-choice-all"), "{size:?}");
        write(&mut rt, "all look");
        let body = reply_sent(&mut rt, &fake);
        assert_eq!(body["tags"], json!(["all"]), "{size:?} {body}");
    }
}

#[test]
fn the_new_thread_box_offers_all_before_any_nav_is_read() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        fake.fail_reads("/api/nav", Some(500));
        let mut rt = runtime(&fake, kept(KEPT), size);
        rt.update(|st, _| {
            let general = crate::client::topics::Channel::General;
            channel::open(st, channel::Place::Channel(general, "General".into()));
        });
        frame(&mut rt);
        crate::ui_tests::tap(&mut rt, "compose-text");
        frame(&mut rt);
        write(&mut rt, "@");
        assert!(has(&rt, "choice-all"), "{size:?}");
        write(&mut rt, "all look");
        let body = new_thread_sent(&mut rt, &fake);
        // In General the explicitly typed role is a tag, not a Direct address.
        assert_eq!(body["to"], Value::Null, "{size:?} {body}");
        assert_eq!(body["tags"], json!(["all"]), "{size:?} {body}");
    }
}

#[test]
fn a_nav_that_lands_under_the_open_list_keeps_all_in_it() {
    let fake = Arc::new(Fake::console());
    let mut rt = new_thread_box(&fake, PHONE);
    write(&mut rt, "@");
    assert!(has(&rt, "choice-all"));
    rt.update(|st, _| channel::nav_landed(st));
    frame(&mut rt);
    assert!(has(&rt, "choice-surveyor") && has(&rt, "choice-all"));
}

#[test]
fn all_names_every_role_beside_a_role_shown_as_all() {
    let shown_as_all = || with_nav(|nav| nav["roles"]["surveyor"]["name"] = json!("All"));
    for size in [PHONE, MAC] {
        // Typed, in either case, and picked; then the row of the role shown by that name.
        for (typed, row, tag) in [
            ("@all ", None, "all"),
            ("@All ", None, "all"),
            ("@", Some("all"), "all"),
            ("@", Some("surveyor"), "surveyor"),
        ] {
            let at = format!("{size:?} {typed:?} {row:?}");
            let fake = shown_as_all();
            let mut rt = new_thread_box(&fake, size);
            write(&mut rt, typed);
            if let Some(row) = row {
                crate::ui_tests::tap(&mut rt, &format!("choice-{row}"));
                frame(&mut rt);
            }
            write(&mut rt, "look");
            let body = new_thread_sent(&mut rt, &fake);
            assert_eq!(body["tags"], json!([tag]), "new thread {at} {body}");

            let fake = shown_as_all();
            let mut rt = reply_box(&fake, size);
            write(&mut rt, typed);
            if let Some(row) = row {
                crate::ui_tests::tap(&mut rt, &format!("reply-choice-{row}"));
                frame(&mut rt);
            }
            write(&mut rt, "look");
            let body = reply_sent(&mut rt, &fake);
            assert_eq!(body["tags"], json!([tag]), "reply {at} {body}");
        }
    }
}
