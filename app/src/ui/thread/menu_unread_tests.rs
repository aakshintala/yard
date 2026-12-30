//! A thread's Mark unread and Mark read (t-1578): from the open thread and from a list row.

use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};

use crate::fixtures::Fake;
use crate::ui::{Screen, State};
use crate::ui_tests::{KEPT, PHONE, WIDE, has, read, rect, tap, texts, unread_filter, until};

/// The Inbox's read with thread 90 in its Unread list, or with the list empty.
fn served(row: bool) -> String {
    let unread = if row {
        r##"[{"id": 90, "kind": "thread", "title": "Row 90", "place": "#console", "work": null,
            "last_at": 1796219000000, "root_text": "A root.", "last_id": 95,
            "last": {"by": "surveyor", "line": "A line."}}]"##
    } else {
        "[]"
    };
    format!(r#"{{"needs": [], "unread": {unread}, "mark": 3}}"#)
}

/// Thread 90's read as an ordinary thread's: the console's own is a standing topic's.
fn ordinary() -> Value {
    let body = crate::fixtures::thread::serve("/api/topics/90").unwrap();
    let mut body: Value = serde_json::from_str(body).unwrap();
    body["direct_role"] = Value::Null;
    body
}

/// The Inbox at `size`, listing thread 90 as unread.
fn inbox_with_the_row(size: (f32, f32)) -> (Arc<Fake>, Runtime<State>) {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/inbox", served(true));
    fake.serve("/api/topics/90", ordinary().to_string());
    fake.serve(
        "/api/needs-you",
        r#"{"alerts": [], "recorded_answers": [], "topics": []}"#,
    );
    let mut rt = crate::ui_tests::runtime(&fake, crate::ui_tests::kept(KEPT), size);
    rt.update(|st, _| crate::ui::home::refresh(st));
    until(&mut rt, crate::ui_tests::home_and_beside_settled(size.0));
    unread_filter(&mut rt);
    frames(&mut rt);
    (fake, rt)
}

fn frames(rt: &mut Runtime<State>) {
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
}

/// The bodies of the writes to thread 90 whose address ends with `what`.
fn writes(fake: &Fake, what: &str) -> Vec<Value> {
    let tail = format!("/api/topics/90/{what}");
    fake.written()
        .into_iter()
        .filter(|(_, url, _)| url.ends_with(&tail))
        .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
        .collect()
}

fn thread_shown(st: &State) -> bool {
    matches!(st.top(), Screen::Thread(t)
        if !matches!(t.read, crate::ui::thread::Read::Loading) && t.idle())
}

#[test]
fn mark_unread_in_an_open_thread_goes_back_and_the_row_stays_unread() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/inbox", served(false));
    fake.after_write("POST /api/topics/90/unread", "/api/inbox", served(true));
    fake.serve("/api/topics/90", ordinary().to_string());
    fake.serve(
        "/api/needs-you",
        r#"{"alerts": [], "recorded_answers": [], "topics": []}"#,
    );
    let mut rt = crate::ui_tests::runtime(&fake, crate::ui_tests::kept(KEPT), PHONE);
    rt.update(|st, _| crate::ui::home::refresh(st));
    until(&mut rt, crate::ui_tests::home_and_beside_settled(PHONE.0));
    unread_filter(&mut rt);
    frames(&mut rt);
    assert!(!has(&rt, "unread-90"), "read before the mark");
    // The opening's own tell is held, so a later one waits behind it.
    fake.hold_writes();
    rt.update(|st, _| crate::ui::thread::open(st, KEPT.into(), 90, "Row 90".into()));
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Thread(t) if matches!(t.read, crate::ui::thread::Read::Ready(_))),
    );
    until(&mut rt, |_| !writes(&fake, "seen").is_empty());
    // A post arrives while that tell is out: it is queued to be told next.
    let mut body = ordinary();
    let mut post = body["posts"].as_array().unwrap().last().unwrap().clone();
    post["id"] = json!(9000);
    post["sender"] = json!("surveyor");
    body["posts"].as_array_mut().unwrap().push(post);
    fake.serve("/api/topics/90", body.to_string());
    rt.update(|st, _| crate::ui::thread::refresh(st, 90));
    until(&mut rt, |st| {
        matches!(st.top(), Screen::Thread(t)
            if matches!(&t.read, crate::ui::thread::Read::Ready(th)
                if th.posts.last().is_some_and(|p| p.id == 9000)))
    });
    frames(&mut rt);
    assert_eq!(writes(&fake, "seen").len(), 1, "the second tell waits");
    tap(&mut rt, "thread-more");
    frames(&mut rt);
    assert!(
        texts(&rt).contains(&"Mark unread".to_owned()),
        "{:?}",
        texts(&rt)
    );
    tap(&mut rt, "thread-unread");
    fake.release_writes();
    until(&mut rt, |st| !matches!(st.top(), Screen::Thread(_)));
    until(&mut rt, crate::ui_tests::home_settled);
    frames(&mut rt);
    assert_eq!(writes(&fake, "unread"), [json!({})]);
    assert_eq!(
        writes(&fake, "seen").len(),
        1,
        "a read from the screen left"
    );
    // The next read of the Inbox holds the row.
    assert!(has(&rt, "unread-90"), "{:?}", texts(&rt));
}

#[test]
fn a_row_read_before_another_devices_mark_offers_mark_read_once_the_thread_is_read() {
    let fake = Arc::new(Fake::console());
    let mut body = ordinary();
    body["marked"] = json!(true);
    body["mark"] = json!(7);
    let newest = body["posts"].as_array().unwrap().last().unwrap()["id"].clone();
    fake.serve("/api/topics/90", body.to_string());
    let mut rt = crate::ui_tests::runtime(&fake, crate::ui_tests::kept(KEPT), PHONE);
    frames(&mut rt);
    rt.update(|st, _| {
        let row = super::RowThread {
            inside: false,
            unread: None,
        };
        super::open_row_at(st, 90, "Row 90".into(), [200.0, 200.0], row);
    });
    until(&mut rt, |st| st.acts.thread.follow.contains_key(&90));
    frames(&mut rt);
    assert!(
        has(&rt, "thread-read") && !has(&rt, "thread-unread"),
        "{:?}",
        texts(&rt)
    );
    tap(&mut rt, "thread-read");
    until(&mut rt, |_| !writes(&fake, "seen").is_empty());
    assert_eq!(writes(&fake, "seen"), [json!({"post": newest})]);
}

#[test]
fn an_unread_rows_menu_says_mark_read_which_tells_its_newest_post_without_a_mark() {
    for size in [PHONE, WIDE] {
        let (fake, mut rt) = inbox_with_the_row(size);
        let [x, y, w, h] = rect(&rt, "unread-90");
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        if size == PHONE {
            rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
            for _ in 0..45 {
                rt.frame(1.0 / 60.0);
            }
            rt.touch(1, rune::TouchPhase::Ended, x, y, 0.8);
        } else {
            rt.secondary_down(x, y);
            rt.secondary_up(x, y);
        }
        frames(&mut rt);
        let shown = texts(&rt);
        assert!(shown.contains(&"Mark read".to_owned()), "{shown:?}");
        assert!(!shown.contains(&"Mark unread".to_owned()), "{shown:?}");
        tap(&mut rt, "thread-read");
        until(&mut rt, |_| !writes(&fake, "seen").is_empty());
        assert_eq!(writes(&fake, "seen"), [json!({"post": 95})]);
    }
}

#[test]
fn a_marked_thread_opened_tells_its_mark_and_marked_again_offers_mark_read() {
    let fake = Arc::new(Fake::console());
    let mut body = ordinary();
    body["marked"] = json!(true);
    body["mark"] = json!(7);
    fake.serve("/api/topics/90", body.to_string());
    let mut rt = crate::ui::thread::tests::opened(&fake, PHONE, 90);
    until(&mut rt, |_| !writes(&fake, "seen").is_empty());
    assert_eq!(writes(&fake, "seen")[0]["mark"], json!(7));
    // Opening cleared the mark it was read with.
    tap(&mut rt, "thread-more");
    frames(&mut rt);
    assert!(
        has(&rt, "thread-unread") && !has(&rt, "thread-read"),
        "{:?}",
        texts(&rt)
    );
    // A mark made since, on another device, is offered to be read.
    rt.update(|st, _| st.acts.thread.close());
    body["mark"] = json!(8);
    fake.serve("/api/topics/90", body.to_string());
    let landed = read(&mut rt, |st| st.ran);
    rt.update(|st, _| crate::ui::thread::refresh(st, 90));
    until(&mut rt, move |st| st.ran > landed);
    frames(&mut rt);
    tap(&mut rt, "thread-more");
    frames(&mut rt);
    assert!(
        has(&rt, "thread-read") && !has(&rt, "thread-unread"),
        "{:?}",
        texts(&rt)
    );
}

#[test]
fn a_refused_mark_unread_stays_in_the_thread_and_reads_it_again() {
    let (fake, mut rt) = inbox_with_the_row(PHONE);
    tap(&mut rt, "unread-90");
    until(&mut rt, thread_shown);
    fake.answer_writes(500, r#"{"error":"no"}"#);
    tap(&mut rt, "thread-more");
    frames(&mut rt);
    tap(&mut rt, "thread-unread");
    until(&mut rt, |st| {
        st.notice
            .as_ref()
            .is_some_and(|(line, _)| line == "Not sent: no")
    });
    let left = read(
        &mut rt,
        |st| matches!(st.top(), Screen::Thread(t) if t.left),
    );
    assert!(!left && read(&mut rt, |st| matches!(st.top(), Screen::Thread(_))));
}
