//! The owner removes a file from a sent post: the menu row for the file pressed, the question,
//! the one delete, and what the post shows after it.

use std::sync::Arc;

use rune::rune_a11y::{Action, ActionData};
use rune::rune_json::Value;
use rune::{Key, Runtime, TouchPhase};

use super::{Removing, send};
use crate::fixtures::Fake;
use crate::ui::thread::Read;
use crate::ui::thread::tests::{opened, with_files};
use crate::ui::{Screen, State};
use crate::ui_tests::{KEPT, MAC, PHONE, compare, has, press, rect, tap, texts, until};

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
    assert!(
        shows(&rt, "Remove wide.png? It can't be put back."),
        "{:?}",
        texts(&rt)
    );
    assert!(
        deletes(&fake).is_empty(),
        "nothing is sent before the answer"
    );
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
    assert!(
        has(&rt, "menu-remove-file"),
        "the other file still offers removal"
    );
}

#[test]
fn a_refused_delete_keeps_the_file_and_shows_the_error() {
    let fake = Arc::new(Fake::console());
    let mut rt = post(&fake);
    fake.answer_writes(
        500,
        r#"{"ok":false,"error":"nope","detail":"the console would not"}"#,
    );
    remove_through_menu(&mut rt, "file-7");
    until(&mut rt, |_| !deletes(&fake).is_empty());
    frames(&mut rt, 2);
    assert!(
        shows(&rt, "Not sent: the console would not"),
        "{:?}",
        texts(&rt)
    );
    right_click(&mut rt, "file-7");
    assert!(
        has(&rt, "menu-remove-file"),
        "the file is still there to remove"
    );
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
    fake.answer_writes(
        404,
        r#"{"ok":false,"error":"missing","detail":"no file 7"}"#,
    );
    remove_through_menu(&mut rt, "file-7");
    until(&mut rt, |_| !deletes(&fake).is_empty());
    // The refused delete reads the post again: the file shows as removed, and its menu has no row.
    until(&mut rt, |st| {
        st.screens.iter().any(|(_, s)| {
            matches!(s, Screen::Thread(t) if matches!(&t.read, Read::Ready(th)
                if th.posts.iter().any(|p| p.files.iter().any(|f| f.id == 7 && f.removed))))
        })
    });
    frames(&mut rt, 2);
    right_click(&mut rt, "file-7");
    assert!(
        !has(&rt, "menu-remove-file"),
        "the post was read again: the file is removed"
    );
}

/// Only a channel is open, and the file is on an entry's root: the console's 404 for the removed
/// file shows it removed in the entry, where the channel is the only screen that holds it.
#[test]
fn a_file_removed_elsewhere_on_an_entry_shows_as_removed_with_only_the_channel_open() {
    let fake = Arc::new(Fake::console());
    crate::ui::channel::files_tests::serve_root_files(&fake, |_| {});
    fake.file(
        5,
        &crate::pictures::tests::picture(600, 800, false, ::image::ImageFormat::Png),
    );
    let mut rt = crate::ui::channel::files_tests::coordinator(&fake, PHONE);
    assert!(has(&rt, "file-5"), "{:?}", texts(&rt));
    right_click(&mut rt, "file-5");
    assert!(has(&rt, "menu-remove-file"), "{:?}", texts(&rt));
    fake.answer_writes(
        404,
        r#"{"ok":false,"error":"missing","detail":"no file 5"}"#,
    );
    tap(&mut rt, "menu-remove-file");
    frames(&mut rt, 2);
    tap(&mut rt, "file-remove-confirm");
    until(&mut rt, |_| !deletes(&fake).is_empty());
    frames(&mut rt, 2);
    assert!(shows(&rt, "Not sent: no file 5"), "{:?}", texts(&rt));
    right_click(&mut rt, "file-5");
    assert!(has(&rt, "menu-share"), "{:?}", texts(&rt));
    assert!(
        !has(&rt, "menu-remove-file"),
        "the entry shows the file as removed"
    );
}

#[test]
fn the_question_names_the_file_on_the_mac() {
    let fake = Arc::new(Fake::console());
    let mut rt = post(&fake);
    // The wide picture is read and decoded off the UI thread. Until it is, its placeholder
    // colour wins the post's background in the drawing, so wait for the decoded picture.
    until(&mut rt, |_| crate::ui::image::loaded(KEPT, 7));
    right_click(&mut rt, "file-8");
    tap(&mut rt, "menu-remove-file");
    frames(&mut rt, 2);
    // The dimmed channel's text samples a different ink shade on macOS.
    let drawing = if cfg!(target_os = "macos") {
        "file-remove-mac-macos"
    } else {
        "file-remove-mac"
    };
    compare(&mut rt, drawing);
}

/// Opens the question for file 7 of thread 500 as the menu's row would.
fn wide(origin: &str) -> Removing {
    Removing {
        origin: origin.to_owned(),
        thread: 500,
        file: 7,
        name: "wide.png".to_owned(),
    }
}

#[test]
fn an_open_full_size_view_closes_when_its_file_is_removed() {
    let fake = Arc::new(Fake::console());
    let mut rt = post(&fake);
    fake.answer_writes(200, r#"{"ok":true,"text":"wide.png was removed"}"#);
    tap(&mut rt, "file-7");
    frames(&mut rt, 4);
    assert!(
        matches!(rt.state.top(), Screen::Image(i) if i.id == 7),
        "the full-size view opened"
    );
    let origin = rt
        .state
        .screens
        .iter()
        .find_map(|(_, s)| match s {
            Screen::Thread(t) => Some(t.origin.clone()),
            _ => None,
        })
        .expect("thread 500 is open");
    send(&mut rt.state, wide(&origin));
    until(&mut rt, |_| !deletes(&fake).is_empty());
    frames(&mut rt, 2);
    assert!(
        !matches!(rt.state.top(), Screen::Image(_)),
        "the full-size view closed"
    );
    assert!(shows(&rt, "wide.png was removed"), "{:?}", texts(&rt));
}

#[test]
fn a_full_size_view_opened_while_a_removal_is_in_flight_keeps_its_image() {
    let fake = Arc::new(Fake::console());
    let mut rt = post(&fake);
    fake.answer_writes(200, r#"{"ok":true,"text":"wide.png was removed"}"#);
    let origin = rt
        .state
        .screens
        .iter()
        .find_map(|(_, s)| match s {
            Screen::Thread(t) => Some(t.origin.clone()),
            _ => None,
        })
        .expect("thread 500 is open");
    let file = rt
        .state
        .screens
        .iter()
        .find_map(|(_, s)| match s {
            Screen::Thread(t) => match &t.read {
                Read::Ready(th) => th
                    .posts
                    .iter()
                    .flat_map(|p| p.files.iter())
                    .find(|f| f.id == 11)
                    .cloned(),
                _ => None,
            },
            _ => None,
        })
        .expect("file 11 is on the post");
    // File 7 is removed from the thread, with no full-size view of it open. Before any frame
    // runs, the owner opens file 11 full size, so the delete is still in flight.
    send(&mut rt.state, wide(&origin));
    crate::ui::image::open(&mut rt.state, origin.clone(), &file);
    assert!(
        matches!(rt.state.top(), Screen::Image(i) if i.id == 11),
        "file 11 is open"
    );
    until(&mut rt, |_| !deletes(&fake).is_empty());
    frames(&mut rt, 2);
    assert!(shows(&rt, "wide.png was removed"), "{:?}", texts(&rt));
    assert!(
        crate::ui::image::full_held(&origin, 11),
        "the image shown since still holds its full-size handle"
    );
}

/// The id the platform is given for the custom action `label` on the node keyed `key`.
fn custom_action_id(rt: &Runtime<State>, key: &str, label: &str) -> i32 {
    fn node<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
        if v["key"] == key {
            return Some(v);
        }
        v["children"].as_array()?.iter().find_map(|c| node(c, key))
    }
    let dump = rt.accessibility_json();
    let found = node(&dump, key).unwrap_or_else(|| panic!("{key} is in the tree"));
    let actions = found["customActions"]
        .as_array()
        .expect("custom actions on the node");
    let action = actions
        .iter()
        .find(|a| a["description"] == label)
        .unwrap_or_else(|| panic!("{label} is a custom action of {key}"));
    action["id"].as_i64().expect("an id") as i32
}

#[test]
fn voiceover_removes_a_file_through_its_remove_file_action() {
    let fake = Arc::new(Fake::console());
    let mut rt = post(&fake);
    frames(&mut rt, 2);
    let id = custom_action_id(&rt, "file-7", "Remove file");
    assert!(rt.accessibility_action(
        "file-7",
        Action::CustomAction,
        Some(ActionData::CustomAction(id))
    ));
    frames(&mut rt, 2);
    assert!(
        shows(&rt, "Remove wide.png? It can't be put back."),
        "{:?}",
        texts(&rt)
    );
    assert!(
        deletes(&fake).is_empty(),
        "nothing is sent before the answer"
    );
}

#[test]
fn the_menu_key_with_a_file_focused_offers_its_removal() {
    let fake = Arc::new(Fake::console());
    let mut rt = post(&fake);
    assert!(
        rt.accessibility_action("file-8", Action::Focus, None),
        "the file takes focus"
    );
    frames(&mut rt, 2);
    press(&mut rt, Key::ContextMenu);
    frames(&mut rt, 2);
    assert!(has(&rt, "menu-remove-file"), "{:?}", texts(&rt));
    tap(&mut rt, "menu-remove-file");
    frames(&mut rt, 2);
    assert!(
        shows(&rt, "Remove plan.pdf? It can't be put back."),
        "{:?}",
        texts(&rt)
    );
}

/// Thread 500 with one short post that holds only the document, so its menu opens under the post
/// and clear of the tab bar. Only this test uses it.
fn with_a_short_post(fake: &Fake) {
    fake.serve(
        "/api/topics/500",
        serde_json::json!({"id": 500, "title": "Files", "state": "open",
            "members": ["design"], "posts": [{
                "id": 1, "at": 1_796_209_800_000_i64, "sender": "design", "kind": "reply",
                "text": "Here", "files": [
                    {"id": 8, "name": "plan.pdf", "kind": "pdf", "size": 182_044, "width": null, "height": null,
                     "removed": false, "missing": false},
                ]}]})
        .to_string(),
    );
}

#[test]
fn on_the_iphone_a_long_press_on_a_file_offers_its_removal_under_a_separator() {
    let fake = Arc::new(Fake::console());
    with_a_short_post(&fake);
    let mut rt = opened(&fake, PHONE, 500);
    let [x, y, w, h] = rect(&rt, "file-8");
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.touch(1, TouchPhase::Started, x, y, 0.0);
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }
    rt.touch(1, TouchPhase::Ended, x, y, 0.8);
    frames(&mut rt, 2);
    assert!(has(&rt, "menu-remove-file"), "{:?}", texts(&rt));
    let [_, share_y, _, share_h] = rect(&rt, "menu-share");
    let [_, remove_y, _, _] = rect(&rt, "menu-remove-file");
    assert!(
        remove_y > share_y + share_h,
        "the remove row sits below Share, with a separator between"
    );
    let [rx, ry, rw, rh] = rect(&rt, "menu-remove-file");
    let [bx, by, bw, bh] = rect(&rt, "bar-home");
    assert!(
        ry + rh <= by || by + bh <= ry || rx + rw <= bx || bx + bw <= rx,
        "the remove row must not meet the Home tab: {:?} against {:?}",
        [rx, ry, rw, rh],
        [bx, by, bw, bh]
    );
    compare(&mut rt, "file-remove-phone");
}
