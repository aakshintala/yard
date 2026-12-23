//! The owner removes a file from a sent post: the menu row for the file pressed, the question,
//! the one delete, and what the post shows after it.

use std::sync::Arc;

use rune::Runtime;

use crate::fixtures::Fake;
use crate::ui::State;
use crate::ui::thread::tests::{opened, with_files};
use crate::ui_tests::{MAC, compare, has, rect, tap, texts, until};

fn frames(rt: &mut Runtime<State>, n: usize) {
    for _ in 0..n {
        rt.frame(1.0 / 60.0);
    }
}

/// Opens thread 500 (with its files) on the Mac.
fn post(fake: &Arc<Fake>) -> Runtime<State> {
    with_files(fake);
    opened(fake, MAC, 500)
}

/// A secondary press and release at the centre of `key`, then the menu opens.
fn right_click(rt: &mut Runtime<State>, key: &str) {
    let [x, y, w, h] = rect(rt, key);
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    frames(rt, 2);
}

/// The DELETE requests sent, by address.
fn deletes(fake: &Fake) -> Vec<String> {
    fake.written()
        .into_iter()
        .filter(|(m, _, _)| matches!(m, crate::client::Method::Delete))
        .map(|(_, url, _)| url)
        .collect()
}

fn shows(rt: &Runtime<State>, line: &str) -> bool {
    texts(rt).iter().any(|t| t == line)
}

/// Removes `key` through its menu and the question's Remove.
fn remove_through_menu(rt: &mut Runtime<State>, key: &str) {
    right_click(rt, key);
    assert!(has(rt, "menu-remove-file"), "{:?}", texts(rt));
    tap(rt, "menu-remove-file");
    frames(rt, 2);
    tap(rt, "file-remove-confirm");
}

#[test]
fn removing_a_picture_asks_first_then_sends_one_delete_and_shows_it_removed() {
    let fake = Arc::new(Fake::console());
    let mut rt = post(&fake);
    fake.answer_writes(200, r#"{"ok":true,"text":"wide.png was removed"}"#);
    right_click(&mut rt, "file-7");
    tap(&mut rt, "menu-remove-file");
    frames(&mut rt, 2);
    assert!(shows(&rt, "Remove wide.png? It can't be put back."), "{:?}", texts(&rt));
    assert!(deletes(&fake).is_empty(), "nothing is sent before the answer");
    tap(&mut rt, "file-remove-confirm");
    until(&mut rt, |_| !deletes(&fake).is_empty());
    assert_eq!(deletes(&fake).len(), 1);
    assert!(deletes(&fake)[0].ends_with("/api/files/7"));
    frames(&mut rt, 2);
    assert!(shows(&rt, "wide.png was removed"), "{:?}", texts(&rt));
}

#[test]
fn removing_a_document_asks_first_then_sends_one_delete_and_shows_it_removed() {
    let fake = Arc::new(Fake::console());
    let mut rt = post(&fake);
    fake.answer_writes(200, r#"{"ok":true,"text":"plan.pdf was removed"}"#);
    remove_through_menu(&mut rt, "file-8");
    until(&mut rt, |_| !deletes(&fake).is_empty());
    assert_eq!(deletes(&fake).len(), 1);
    assert!(deletes(&fake)[0].ends_with("/api/files/8"));
    frames(&mut rt, 2);
    assert!(shows(&rt, "plan.pdf was removed"), "{:?}", texts(&rt));
}

#[test]
fn cancel_sends_nothing_and_the_file_stays() {
    let fake = Arc::new(Fake::console());
    let mut rt = post(&fake);
    remove_through_menu_cancel(&mut rt, "file-7");
    frames(&mut rt, 4);
    assert!(deletes(&fake).is_empty());
    assert!(!has(&rt, "file-remove-dialog"));
    assert!(has(&rt, "file-7"));
}

fn remove_through_menu_cancel(rt: &mut Runtime<State>, key: &str) {
    right_click(rt, key);
    tap(rt, "menu-remove-file");
    frames(rt, 2);
    tap(rt, "file-remove-cancel");
}

#[test]
fn a_post_with_two_files_keeps_the_other_when_one_is_removed() {
    let fake = Arc::new(Fake::console());
    let mut rt = post(&fake);
    fake.answer_writes(200, r#"{"ok":true,"text":"a.png was removed"}"#);
    remove_through_menu(&mut rt, "file-11");
    until(&mut rt, |_| !deletes(&fake).is_empty());
    frames(&mut rt, 2);
    assert_eq!(deletes(&fake).len(), 1);
    assert!(deletes(&fake)[0].ends_with("/api/files/11"));
    right_click(&mut rt, "file-12");
    assert!(has(&rt, "menu-remove-file"), "the other file still offers removal");
}

#[test]
fn a_refused_delete_keeps_the_file_and_shows_the_error() {
    let fake = Arc::new(Fake::console());
    let mut rt = post(&fake);
    fake.answer_writes(500, r#"{"ok":false,"error":"nope","detail":"the console would not"}"#);
    remove_through_menu(&mut rt, "file-7");
    until(&mut rt, |_| !deletes(&fake).is_empty());
    frames(&mut rt, 2);
    assert!(shows(&rt, "Not sent: the console would not"), "{:?}", texts(&rt));
    right_click(&mut rt, "file-7");
    assert!(has(&rt, "menu-remove-file"), "the file is still there to remove");
}

#[test]
fn a_removed_or_missing_file_offers_no_removal() {
    let fake = Arc::new(Fake::console());
    for key in ["file-9", "file-10"] {
        let mut rt = post(&fake);
        right_click(&mut rt, key);
        assert!(has(&rt, "menu-share"), "{key} still opens the post's menu");
        assert!(!has(&rt, "menu-remove-file"), "{key} offers no removal");
    }
}

#[test]
fn a_press_on_the_text_of_a_post_offers_no_removal() {
    let fake = Arc::new(Fake::console());
    let mut rt = post(&fake);
    // The top of the post, where its text is; its files lie below.
    let [x, y, _, _] = rect(&rt, "post-1");
    rt.secondary_down(x + 20.0, y + 8.0);
    rt.secondary_up(x + 20.0, y + 8.0);
    frames(&mut rt, 2);
    assert!(has(&rt, "menu-share"), "{:?}", texts(&rt));
    assert!(!has(&rt, "menu-remove-file"));
}

#[test]
fn a_file_removed_elsewhere_is_read_again_and_offers_no_removal() {
    let fake = Arc::new(Fake::console());
    let mut rt = post(&fake);
    // Meanwhile the file was removed elsewhere: the console refuses the delete and reads show it.
    fake.serve(
        "/api/topics/500",
        serde_json::json!({"id": 500, "title": "Files", "state": "open", "members": ["design"],
            "posts": [{"id": 1, "at": 1_796_209_800_000_i64, "sender": "design", "kind": "reply",
                "text": "Here", "files": [
                    {"id": 7, "name": "wide.png", "kind": "png", "size": 3000, "width": 1600,
                     "height": 800, "removed": true, "missing": false},
                    {"id": 11, "name": "a.png", "kind": "png", "size": 300, "width": 100,
                     "height": 100, "removed": false, "missing": false}]}]})
        .to_string(),
    );
    fake.answer_writes(404, r#"{"ok":false,"error":"not_found"}"#);
    remove_through_menu(&mut rt, "file-7");
    until(&mut rt, |_| !deletes(&fake).is_empty());
    for _ in 0..300 {
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    right_click(&mut rt, "file-7");
    assert!(!has(&rt, "menu-remove-file"), "the post was read again: the file is removed");
}

#[test]
fn the_question_names_the_file_on_the_mac() {
    let fake = Arc::new(Fake::console());
    let mut rt = post(&fake);
    right_click(&mut rt, "file-8");
    tap(&mut rt, "menu-remove-file");
    frames(&mut rt, 2);
    compare(&mut rt, "file-remove-mac");
}
