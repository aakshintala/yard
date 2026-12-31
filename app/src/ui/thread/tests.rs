//! The tests of a thread (`super`): the helpers they share and the reply box's @ list here,
//! the rest by area in `tests/`.

use std::sync::Arc;

use rune::{Key, Runtime};

use super::*;
use crate::client::Method;
use crate::fixtures::Fake;
use crate::ui_tests::{
    KEPT, MAC, PHONE, WIDE, compare, element, has, home_settled, kept, placeholder, press, read,
    rect, runtime, texts, until,
};

mod activity;
mod draft;
mod edit;
mod escape;
mod files;
mod images;
mod pages;
mod read;
mod recipients;
mod saves;
mod select;
mod send;

pub(crate) use images::{image_open, with_files};

/// Home read from `fake`, with thread `id` opened over it and read.
pub(crate) fn opened(fake: &Arc<Fake>, size: (f32, f32), id: u64) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(move |st, _| open(st, KEPT.into(), id, "Opened".into()));
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| !matches!(t.read, Read::Loading) && t.idle())
    });
    rt
}

/// The writes to thread `id`, by the part of the address after `/api/topics/{id}/`.
fn writes(fake: &Fake, id: u64, what: &str) -> Vec<serde_json::Value> {
    let tail = format!("/api/topics/{id}/{what}");
    fake.written()
        .into_iter()
        .filter(|(_, url, _)| url.ends_with(&tail))
        .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
        .collect()
}

fn draft_text(rt: &mut Runtime<State>) -> String {
    read(rt, |st| {
        shown(st).map(|t| t.draft.text.clone()).unwrap_or_default()
    })
}

#[test]
fn recipients_on_adjacent_posts_keep_their_headers() {
    let fake = Arc::new(Fake::console());
    let mut nav: serde_json::Value =
        serde_json::from_str(crate::fixtures::nav::serve("/api/nav").unwrap()).unwrap();
    nav["roles"]["flywheel"]["name"] = serde_json::json!("Nyx");
    fake.serve("/api/nav", nav.to_string());
    let mut thread: serde_json::Value =
        serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap()).unwrap();
    let mut first = thread["posts"][0].clone();
    first["for"] = serde_json::json!(["unknown-role", "owner", "all"]);
    first["fyi"] = serde_json::json!(["flywheel"]);
    let mut second = first.clone();
    second["id"] = serde_json::json!(99001);
    second["for"] = serde_json::json!(["unknown-role"]);
    second["fyi"] = serde_json::json!([]);
    let mut third = first.clone();
    third["id"] = serde_json::json!(99002);
    third["for"] = serde_json::json!([]);
    thread["posts"] = serde_json::json!([first, second, third]);
    fake.serve("/api/topics/10", thread.to_string());
    for (size, device) in [(PHONE, "phone"), (WIDE, "mac")] {
        for (dark, theme) in [(false, "light"), (true, "dark")] {
            let mut rt = opened(&fake, size, 10);
            rt.set_system_dark(dark);
            rt.frame(1.0 / 60.0);
            let words = texts(&rt);
            let label = element(&rt, "acts-10")
                .and_then(|e| e.accessible_name)
                .unwrap();
            assert!(
                label.contains("to unknown-role, you, everyone") && label.contains("fyi Nyx"),
                "{label}"
            );
            assert!(
                words
                    .iter()
                    .any(|w| w.contains("to unknown-role, you, everyone") && w.contains("fyi Nyx")),
                "{words:?}"
            );
            assert!(words.iter().any(|w| w == "to unknown-role"), "{words:?}");
            compare(&mut rt, &format!("recipients-{device}-{theme}"));
            if device == "phone" {
                rt.set_system_text_scale(3.0);
                rt.frame(1.0 / 60.0);
                let platform = if !cfg!(target_os = "macos") {
                    "-linux"
                } else {
                    ""
                };
                compare(
                    &mut rt,
                    &format!("recipients-phone-largest-{theme}{platform}"),
                );
            }
        }
    }
}

#[test]
fn direct_thread_hides_only_its_participants() {
    let fake = Arc::new(Fake::console());
    let mut thread: serde_json::Value =
        serde_json::from_str(crate::fixtures::thread::serve("/api/topics/90").unwrap()).unwrap();
    thread["direct_role"] = serde_json::json!("coordinator");
    thread["posts"][0]["for"] = serde_json::json!(["owner"]);
    thread["posts"][0]["fyi"] = serde_json::json!(["coordinator"]);
    thread["posts"][1]["for"] = serde_json::json!(["owner", "visitor"]);
    thread["posts"][1]["fyi"] = serde_json::json!(["coordinator"]);
    fake.serve("/api/topics/90", thread.to_string());
    let rt = opened(&fake, PHONE, 90);
    let first = element(&rt, "acts-90")
        .and_then(|e| e.accessible_name)
        .unwrap();
    let second = element(&rt, "acts-91")
        .and_then(|e| e.accessible_name)
        .unwrap();
    assert!(
        !first.contains("to you") && !first.contains("fyi coordinator"),
        "{first}"
    );
    assert!(
        second.contains("to you, visitor") && second.contains("fyi coordinator"),
        "{second}"
    );
    let words = texts(&rt);
    assert!(
        words
            .iter()
            .any(|w| w.contains("to you, visitor") && w.contains("fyi coordinator")),
        "{words:?}"
    );
}

#[test]
fn long_recipient_names_wrap_at_the_largest_text_size() {
    let fake = Arc::new(Fake::console());
    let mut thread: serde_json::Value =
        serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap()).unwrap();
    thread["posts"][0]["for"] = serde_json::json!(["BartholomewChandlerABCDE"]);
    fake.serve("/api/topics/10", thread.to_string());
    let mut rt = opened(&fake, PHONE, 10);
    rt.set_system_text_scale(3.0);
    rt.frame(1.0 / 60.0);
    let elements = rt.elements();
    let recipient = elements
        .iter()
        .find(|e| e.text.as_deref() == Some("to BartholomewChandlerABCDE"))
        .expect("recipient text");
    let [width, _] = recipient.text_size.expect("measured recipient text");
    assert!(
        width <= recipient.rect[2] + 0.5,
        "recipient width {width}, box {:?}",
        recipient.rect
    );
    crate::access_tests::check(&mut rt, "long recipient name");
}

#[test]
fn direct_recipients_and_owner_question_cards_omit_only_redundant_names() {
    let names = |words: &[&str]| words.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    use crate::ui::conversation::recipients;
    assert_eq!(
        recipients(&names(&["owner", "flywheel"]), &[], Some("flywheel"), false),
        None
    );
    assert_eq!(
        recipients(
            &names(&["owner", "flywheel", "other"]),
            &[],
            Some("flywheel"),
            false
        )
        .as_deref(),
        Some("to you, flywheel, other")
    );
    assert_eq!(
        recipients(&names(&["owner"]), &names(&["other"]), None, true).as_deref(),
        Some("fyi other")
    );
    assert_eq!(recipients(&[], &[], None, false), None);
}

#[test]
fn pulling_a_thread_starts_a_read_and_waits_for_it() {
    let fake = Arc::new(Fake::console());
    let mut thread: serde_json::Value =
        serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap()).unwrap();
    thread["posts"] = serde_json::json!([thread["posts"][0].clone()]);
    fake.serve("/api/topics/10", thread.to_string());
    let mut rt = opened(&fake, PHONE, 10);
    fake.hold_reads("/api/topics/10");
    let before = fake.asked().len();
    crate::ui_tests::pull_down(&mut rt);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
        if fake.blocked() > 0 {
            break;
        }
    }
    assert!(
        fake.blocked() > 0,
        "the gesture held its read within a few frames"
    );
    assert!(
        fake.asked().len() > before,
        "the gesture starts a thread read before its timer"
    );
    assert!(has(&rt, "thread-pull-spinner"));
    rt.update(|_, tx| tx.scroll_to_instant("thread-posts", 0.0, 0.0));
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
    let asked = fake.asked().len();
    crate::ui_tests::pull_down(&mut rt);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        fake.asked().len(),
        asked,
        "a second pull while busy starts no read"
    );
    assert!(
        has(&rt, "thread-pull-spinner"),
        "the first read remains visibly busy"
    );
    fake.release_reads();
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Thread(t) if !t.pull_busy),
    );
    assert!(!has(&rt, "thread-pull-spinner"));

    let posts_before = texts(&rt);
    rt.update(|_, tx| tx.scroll_to_instant("thread-posts", 0.0, 0.0));
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
    let asked_before_failure = fake.asked().len();
    fake.fail_reads("/api/topics/10", Some(500));
    crate::ui_tests::pull_down(&mut rt);
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Thread(t) if !t.pull_busy),
    );
    assert!(
        fake.asked().len() > asked_before_failure,
        "the failed pull issued a read"
    );
    assert!(!has(&rt, "thread-pull-spinner"));
    assert_eq!(
        texts(&rt),
        posts_before,
        "a failed refresh keeps the thread posts"
    );
}

#[test]
fn the_reply_box_starts_empty_with_its_empty_text() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    assert_eq!(draft_text(&mut rt), "");
    assert_eq!(
        placeholder(&rt, "reply").as_deref(),
        Some("Message #identities")
    );
}

/// Opens thread 10 on `size` with Home unread and every nav read failing.
fn opened_without_nav(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    fake.fail_reads("/api/nav", Some(500));
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(move |st, _| open(st, KEPT.into(), 10, "Opened".into()));
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| !matches!(t.read, Read::Loading) && t.idle())
    });
    rt
}

fn type_in_reply(rt: &mut Runtime<State>, words: &str) {
    crate::ui_tests::tap(rt, "reply");
    rt.frame(1.0 / 60.0);
    for c in words.chars() {
        press(rt, Key::Text(c.to_string()));
    }
}

#[test]
fn a_typed_at_on_the_phone_lists_the_roles_while_the_nav_is_missing_and_a_retry_reads_it() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened_without_nav(&fake, PHONE);
    assert!(
        read(&mut rt, |st| shown(st).unwrap().nav.is_none()),
        "the nav was to be missing"
    );
    type_in_reply(&mut rt, "@");
    // No nav: the console's role list stands in, and a row picks a role.
    assert!(
        has(&rt, "reply-panel"),
        "a typed @ opens no list on the phone"
    );
    assert!(
        has(&rt, "reply-choice-flywheel"),
        "the list does not name the roles of /api/roles"
    );
    crate::ui_tests::tap(&mut rt, "reply-choice-flywheel");
    assert_eq!(
        read(&mut rt, |st| shown(st).unwrap().draft.text.clone()),
        "@flywheel "
    );
    // The next scheduled refresh (every five seconds) reads the nav again and keeps the draft.
    let navs = |fake: &Fake| {
        fake.asked()
            .iter()
            .filter(|u| u.ends_with("/api/nav"))
            .count()
    };
    let before = navs(&fake);
    fake.fail_reads("/api/nav", None);
    rt.frame(5.5);
    until(&mut rt, |st| shown(st).is_some_and(|t| t.nav.is_some()));
    assert!(navs(&fake) > before, "no scheduled read of the nav");
    assert_eq!(
        read(&mut rt, |st| shown(st).unwrap().draft.text.clone()),
        "@flywheel "
    );
}

#[test]
fn the_at_control_opens_the_list_on_the_mac_while_the_nav_is_missing() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened_without_nav(&fake, MAC);
    rt.update(|st, _| mention::open(st, 10));
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "reply-choice-flywheel"));
}

#[test]
fn a_nav_home_reads_after_the_thread_opened_reaches_it_even_when_home_was_not_ready() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened_without_nav(&fake, PHONE);
    fake.fail_reads("/api/nav", None);
    rt.update(|st, _| {
        home::tick_nav(st);
    });
    until(&mut rt, |st| shown(st).is_some_and(|t| t.nav.is_some()));
}

#[test]
fn a_nav_that_names_no_role_keeps_the_roles_the_thread_had() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, MAC, 10);
    rt.update(|st, _| {
        let empty = Nav {
            roles: Default::default(),
            ..shown(st).unwrap().nav.clone().unwrap()
        };
        nav_landed(st, KEPT, &empty);
    });
    assert!(!read(&mut rt, |st| roles(shown(st).unwrap().nav.as_ref())
        .is_empty()));
}

fn kept_draft(rt: &mut Runtime<State>, id: u64) -> Option<String> {
    read(rt, move |st| st.prefs.get::<String>(&draft_key(KEPT, id)))
}

/// Replaces the draft of the thread shown, as typing would.
fn set_draft(st: &mut State, words: &str) {
    let id = match st.top() {
        Screen::Thread(t) => t.id,
        _ => return,
    };
    if let Screen::Thread(t) = st.top_mut() {
        t.draft = TextEdit::new(words);
    }
    keep_draft(st, id);
}

fn shown(st: &State) -> Option<&Thread> {
    match st.top() {
        Screen::Thread(t) => Some(t),
        _ => None,
    }
}

/// A thread of `n` posts by two writers, a minute apart, ids 1 to `n`.
fn long(n: u64) -> String {
    let posts: Vec<_> = (1..=n)
        .map(|i| {
            serde_json::json!({
                "id": i, "at": 1_796_209_800_000_i64 + i as i64 * 60_000,
                "sender": if i % 2 == 0 { "design" } else { "surveyor" },
                "kind": "reply", "text": format!("Post {i}"),
            })
        })
        .collect();
    serde_json::json!({"id": 500, "title": "A long thread", "state": "open",
        "members": ["design", "surveyor"], "posts": posts})
    .to_string()
}

fn at_bottom(rt: &Runtime<State>) -> bool {
    rt.scroll_at_bottom("thread-posts") == Some(true)
}

/// Wheels the posts up by `dy` points.
fn wheel_up(rt: &mut Runtime<State>, dy: f32) {
    let [x, y, w, h] = rect(rt, "thread-posts");
    rt.wheel(x + w / 2.0, y + h / 2.0, dy);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
}

fn type_reply(rt: &mut Runtime<State>, words: &str) {
    crate::ui_tests::tap(rt, "reply");
    rt.frame(1.0 / 60.0);
    for c in words.chars() {
        press(rt, Key::Text(c.to_string()));
    }
}

fn png(w: u32, h: u32) -> Vec<u8> {
    crate::pictures::tests::picture(w, h, false, ::image::ImageFormat::Png)
}

/// Pastes an image into the reply box.
fn paste_image(rt: &mut Runtime<State>) {
    paste_png(rt, png(4, 4));
}

/// Pastes the PNG `bytes` into the reply box.
fn paste_png(rt: &mut Runtime<State>, bytes: Vec<u8>) {
    crate::ui_tests::tap(rt, "reply");
    rt.frame(1.0 / 60.0);
    let image = rune::ClipboardImage::from_png(bytes).unwrap();
    rt.paste_content(rune::ClipboardContent::new("").with_image(image));
    rt.frame(1.0 / 60.0);
}

fn files_sent(fake: &Fake) -> Vec<serde_json::Value> {
    writes(fake, 10, "reply")
        .into_iter()
        .map(|w| w["files"].clone())
        .collect()
}

fn sent_back(st: &State) -> bool {
    shown(st).is_some_and(|t| t.idle() && !t.sending)
}

/// The text of the element keyed `key`.
fn text_of(rt: &Runtime<State>, key: &str) -> Option<String> {
    crate::ui_tests::on_screen(rt)
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
        .and_then(|e| e.text)
}

/// Thread 10 with the owner's post `words` carrying file `file`, or none.
fn with_owner_files(words: &str, file: Option<u64>) -> String {
    let mut body: serde_json::Value =
        serde_json::from_str(&with_owner_post(words, crate::ui_tests::NOW + 1000)).unwrap();
    let files: Vec<_> = file
        .into_iter()
        .map(|id| {
            serde_json::json!({"id": id, "name": "pasted-1.png", "kind": "png", "size": 70,
            "width": 4, "height": 4, "removed": false, "missing": false})
        })
        .collect();
    body["posts"].as_array_mut().unwrap().last_mut().unwrap()["files"] = files.into();
    body.to_string()
}

/// Whether the thread shown holds Send, as its button does.
fn send_disabled(rt: &mut Runtime<State>) -> bool {
    read(rt, |st| {
        shown(st).is_some_and(|t| t.sending || t.checking())
    })
}

/// The thread 10 fixture with the owner's post `words` at `at` added.
fn with_owner_post(words: &str, at: i64) -> String {
    let mut body: serde_json::Value =
        serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap()).unwrap();
    body["posts"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "id": 99, "at": at, "sender": "owner", "kind": "reply", "text": words,
        }));
    body.to_string()
}

#[test]
fn opening_a_long_post_or_a_detail_keeps_the_top_of_its_post_at_the_foot() {
    let long = "A line of the post.\n".repeat(120);
    // How many posts the thread holds: a short thread's rows sit at its foot under a blank.
    for (size, count) in [(PHONE, 2), (MAC, 2), (PHONE, 30), (MAC, 30)] {
        for button in ["more", "show-detail"] {
            let case = format!("{size:?}, {count} posts, {button}");
            let fake = Arc::new(Fake::console());
            let mut thread: serde_json::Value =
                serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap())
                    .unwrap();
            let post = thread["posts"][0].clone();
            let posts: Vec<_> = (0..count)
                .map(|n| {
                    let mut post = post.clone();
                    post["id"] = (900 + n).into();
                    post["kind"] = "note".into();
                    post["text"] = "Short.".into();
                    if n + 1 == count && button == "more" {
                        post["text"] = long.clone().into();
                    } else if n + 1 == count {
                        post["kind"] = "alert".into();
                        post["detail"] = long.clone().into();
                        post["card_rule"] = true.into();
                    }
                    post
                })
                .collect();
            thread["posts"] = posts.into();
            fake.serve("/api/topics/10", thread.to_string());
            let mut rt = opened(&fake, size, 10);
            rt.frame(1.0 / 60.0);
            let id = 900 + count - 1;
            let post = format!("post-{id}");
            let top = rect(&rt, &post)[1];
            rt.click(&format!("{button}-{id}"));
            rt.frame(1.0 / 60.0);
            let after = rect(&rt, &post)[1];
            assert!(
                (top - after).abs() <= 1.0,
                "{case}: moved from {top} to {after}"
            );
            let shown = element(&rt, &format!("detail-{id}")).is_some();
            assert_eq!(shown, button == "show-detail", "{case}");
        }
    }
}

/// The thread 10 fixture as `count` short notes, ids 900 up, each changed by `edit`.
fn notes(count: u64, edit: impl Fn(u64, &mut serde_json::Value)) -> String {
    let mut thread: serde_json::Value =
        serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap()).unwrap();
    let post = thread["posts"][0].clone();
    let posts: Vec<_> = (0..count)
        .map(|n| {
            let mut post = post.clone();
            post["id"] = (900 + n).into();
            post["kind"] = "note".into();
            post["text"] = "Short.".into();
            edit(n, &mut post);
            post
        })
        .collect();
    thread["posts"] = posts.into();
    thread.to_string()
}

#[test]
fn closing_long_post_after_opening_short_post_releases_foot_alignment() {
    let fake = Arc::new(Fake::console());
    fake.serve(
        "/api/topics/10",
        notes(2, |n, post| {
            if n == 1 {
                post["text"] = "A line of the post.\n".repeat(110).into();
            }
        }),
    );
    let mut rt = opened(&fake, PHONE, 10);
    rt.update(|st, _| show(find(st, 10).unwrap(), 900));
    rt.frame(1.0 / 60.0);
    rt.update(|_, tx| tx.scroll_into_view("more-901"));
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    rt.click("more-901");
    rt.frame(1.0 / 60.0);
    rt.update(|_, tx| tx.scroll_into_view("more-901"));
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    rt.click("more-901");
    rt.frame(1.0 / 60.0);
    assert!(
        read(&mut rt, |st| shown(st).unwrap().blank.is_none()),
        "closing the only long post must restore foot alignment"
    );
}

#[test]
fn closing_a_small_expansion_left_at_the_foot_follows_the_next_post() {
    for (size, button) in [
        (PHONE, "show-detail"),
        (MAC, "show-detail"),
        (PHONE, "more"),
        (MAC, "more"),
    ] {
        let card = |n: u64, post: &mut serde_json::Value| {
            if n == 29 && button == "more" {
                // Just past the cut, so "Show less" stays on the screen.
                let line = "A line of the post.\n";
                post["text"] = line.repeat(super::LONG / line.len() + 3).into();
            } else if n == 29 {
                post["kind"] = "alert".into();
                post["detail"] = "One.\nTwo.\nThree.".into();
                post["card_rule"] = true.into();
            }
        };
        let fake = Arc::new(Fake::console());
        fake.serve("/api/topics/10", notes(30, card));
        let mut rt = opened(&fake, size, 10);
        rt.frame(1.0 / 60.0);
        let closed = rt.scroll_max_f64("thread-posts").unwrap().1;
        let key = format!("{button}-929");
        rt.click(&key);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.scroll_at_bottom("thread-posts"), Some(false), "{button}");
        press_still(&mut rt, &key);
        let max = rt.scroll_max_f64("thread-posts").unwrap().1;
        assert!(
            (max - closed).abs() <= 1.0,
            "{button} {size:?}: did not close"
        );
        fake.serve("/api/topics/10", notes(31, card));
        for _ in 0..100 {
            rt.frame(10.1);
            if element(&rt, "post-930").is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        rt.frame(1.0 / 60.0);
        let at = rt.scroll_offset_f64("thread-posts").unwrap().1;
        let max = rt.scroll_max_f64("thread-posts").unwrap().1;
        assert!(
            (max - at).abs() <= 1.0,
            "{button} {size:?}: left {at} of {max}"
        );
    }
}

#[test]
fn show_less_on_a_long_post_brings_its_show_more_into_view_with_focus() {
    for size in [PHONE, MAC] {
        let long = |n: u64, post: &mut serde_json::Value| {
            if n == 10 {
                // Paragraphs, so that closing takes thousands of points out above "Show more".
                post["text"] = "A line of the post.\n\n".repeat(250).into();
            }
        };
        let fake = Arc::new(Fake::console());
        fake.serve("/api/topics/10", notes(30, long));
        let mut rt = opened(&fake, size, 10);
        rt.frame(1.0 / 60.0);
        let wheel = |rt: &mut Runtime<State>, by: f32| {
            rt.wheel(size.0 - 100.0, 400.0, by);
            for _ in 0..60 {
                rt.frame(1.0 / 60.0);
            }
        };
        // Up to the long post's "Show more", then down to its "Show less".
        let seen = |rt: &Runtime<State>| {
            let y = rect(rt, "more-910")[1];
            y > 150.0 && y < size.1 - 250.0
        };
        for (by, open) in [(100.0, true), (-100.0, false)] {
            for _ in 0..100 {
                if seen(&rt) {
                    break;
                }
                wheel(&mut rt, by);
            }
            assert!(seen(&rt), "{size:?}");
            if open {
                rt.click("more-910");
                rt.frame(1.0 / 60.0);
            } else {
                press_still(&mut rt, "more-910");
            }
        }
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        let more = element(&rt, "more-910").unwrap();
        assert!(more.focused, "{size:?}");
        let [_, top, _, height] = rect(&rt, "thread-posts");
        let y = more.rect[1];
        let below = top + height - y - more.rect[3];
        assert!(y >= top - 1.0 && below >= -1.0, "{size:?}: at {y}");
    }
}

/// A press on `key` with the pointer's own events: `rt.click` settles the screen first, which
/// lands a list near its foot back on it.
fn press_still(rt: &mut Runtime<State>, key: &str) {
    let [x, y, w, h] = element(rt, key).unwrap().visible;
    rt.pointer_move(x + w / 2.0, y + h / 2.0);
    rt.pointer_down(x + w / 2.0, y + h / 2.0);
    rt.pointer_up(x + w / 2.0, y + h / 2.0);
    rt.frame(1.0 / 60.0);
}
