//! A post's actions (console-api.md, Screens, "A post's actions", "Reactions", "Quoting a part
//! of a post", "The thread's bar"), on the fixtures' thread 90 (the coordinator's direct
//! thread): post 90, the owner's root with the owner's "+1", and post 91, the coordinator's reply with none.

use std::sync::Arc;

use rune::{Key, Runtime, TouchPhase};
use serde_json::{Value, json};

use super::*;
use crate::client::Method;
use crate::fixtures::Fake;
use crate::ui::Screen;
use crate::ui::channel::Place;
use crate::ui::thread::tests::opened;
use crate::ui_tests::{KEPT, PHONE, WIDE, has, home_ready, inbox, press, read, rect, texts, until};

fn frames(rt: &mut Runtime<State>, n: usize) {
    for _ in 0..n {
        rt.frame(1.0 / 60.0);
    }
}

/// The writes whose address ends with `tail`, by method and body.
fn writes(fake: &Fake, tail: &str) -> Vec<(Method, Value)> {
    fake.written()
        .into_iter()
        .filter(|(_, url, _)| url.ends_with(tail))
        .map(|(m, _, body)| (m, serde_json::from_slice(&body).unwrap_or(Value::Null)))
        .collect()
}

/// Frames until a write ends with `tail`.
fn wrote(rt: &mut Runtime<State>, fake: &Fake, tail: &str) -> Vec<(Method, Value)> {
    for _ in 0..600 {
        let found = writes(fake, tail);
        if !found.is_empty() {
            return found;
        }
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("no write to {tail}: {:?}", fake.written());
}

fn hover(rt: &mut Runtime<State>, key: &str) {
    let [x, y, w, h] = rect(rt, key);
    rt.pointer_move(x + w / 2.0, y + h / 2.0);
    frames(rt, 2);
}

/// The tooltip drawn after hovering the element keyed `key`.
fn tooltip(rt: &mut Runtime<State>, key: &str) -> Option<String> {
    hover(rt, key);
    rt.frame(rt.help_delay);
    rt.frame(0.5);
    rt.help_tooltip().map(|(text, _)| text.to_owned())
}

fn name(rt: &Runtime<State>, key: &str) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .and_then(|e| e.accessible_name)
}

fn keys(rt: &Runtime<State>) -> Vec<String> {
    rt.elements().into_iter().filter_map(|e| e.key).collect()
}

fn thread(st: &State) -> Option<&crate::ui::thread::Thread> {
    st.screens.iter().find_map(|(_, s)| match s {
        Screen::Thread(t) => Some(t),
        _ => None,
    })
}

fn quoting(rt: &mut Runtime<State>) -> Option<u64> {
    read(rt, |st| thread(st).and_then(|t| t.quoting))
}

fn draft(rt: &mut Runtime<State>) -> String {
    read(rt, |st| {
        thread(st).map(|t| t.draft.text.clone()).unwrap_or_default()
    })
}

/// The key of the field holding focus: the keyed element whose path holds the focused one.
fn focused(rt: &Runtime<State>) -> Option<String> {
    let path = rt.elements().into_iter().find(|e| e.focused)?.path;
    ["reply", "compose-text", "emoji-search", "thread-title"]
        .into_iter()
        .find(|k| {
            path.split(|c: char| !(c.is_alphanumeric() || c == '-'))
                .any(|p| p == *k)
        })
        .map(str::to_owned)
}

/// A long press: held past half a second.
fn long_press(rt: &mut Runtime<State>, key: &str) {
    let [x, y, w, h] = rect(rt, key);
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.touch(1, TouchPhase::Started, x, y, 0.0);
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }
    rt.touch(1, TouchPhase::Ended, x, y, 0.8);
    frames(rt, 2);
}

/// A swipe right across `key`, starting `from` points in from its left, on its first line (an
/// image lower down takes a touch of its own).
fn swipe_right(rt: &mut Runtime<State>, key: &str, from: f32) {
    let [x, y, _, h] = rect(rt, key);
    let (x, y) = (x + from, y + (h / 2.0).min(20.0));
    rt.touch(1, TouchPhase::Started, x, y, 0.0);
    for i in 1..=15 {
        rt.touch(
            1,
            TouchPhase::Moved,
            x + 20.0 * i as f32,
            y,
            0.02 * i as f64,
        );
        rt.frame(1.0 / 60.0);
    }
    rt.touch(1, TouchPhase::Ended, x + 300.0, y, 0.3);
    frames(rt, 30);
}

/// The identities channel, whose entries are drawn as entries, with the owner's "+1" on thread
/// 75's root (the fixtures carry no reaction on a channel's entry).
fn general(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let query = "work=identities&state=any&order=started";
    let mut page: Value = serde_json::from_str(&crate::fixtures::topics::page(
        crate::fixtures::topics::THREADS,
        query,
    ))
    .expect("the fixture is JSON");
    for t in page["topics"].as_array_mut().unwrap() {
        if t["id"] == 75 {
            t["reactions"] = json!([{"emoji": "+1", "by": ["owner"]}]);
        }
    }
    fake.serve(&format!("/api/topics?{query}"), page.to_string());
    let mut rt = crate::ui_tests::runtime(fake, crate::ui_tests::kept(KEPT), size);
    rt.update(|st, _| crate::ui::home::refresh(st));
    until(&mut rt, crate::ui_tests::home_settled);
    rt.update(|st, _| {
        let place = Place::Channel(
            crate::client::topics::Channel::Work("identities".into()),
            "identities".into(),
        );
        crate::ui::channel::open(st, place)
    });
    for _ in 0..600 {
        if has(&rt, "acts-entry-75") {
            return rt;
        }
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("no entry 75: {:?}", keys(&rt));
}

#[test]
fn a_quote_puts_each_line_after_a_marker_and_ends_with_an_empty_line() {
    assert_eq!(quote("one\ntwo"), "> one\n> two\n\n");
    let long = "word ".repeat(1000);
    let cut = quote(&long);
    assert!(cut.len() <= 2000, "{}", cut.len());
    assert!(cut.ends_with("> …\n\n"), "{cut:?}");
}

#[test]
fn share_names_who_said_it_where_and_carries_no_link() {
    let shared = share_text("About two hours.", "Coordinator", "General");
    assert_eq!(shared, "> About two hours.\n\n— Coordinator, in General");
    assert!(!shared.contains("http"));
}

#[test]
fn forward_links_the_original_post() {
    let url = link(KEPT, 90, 91);
    assert_eq!(url, format!("{KEPT}/#inbox/topic/90/post/91"));
    assert_eq!(
        forwarded("> a\n\n", "Coordinator", "General", &url),
        format!("> a\n\n[Forwarded from Coordinator in General]({url})")
    );
}

#[test]
fn on_the_mac_hovering_a_post_shows_its_bar_each_button_named_with_a_tooltip() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    assert!(!has(&rt, "acts-91-bar"));
    hover(&mut rt, "acts-91");
    assert!(has(&rt, "acts-91-bar"), "{:?}", keys(&rt));
    for (key, named) in [
        ("react-+1", "React with +1"),
        ("react-thumbs up", "React with thumbs up"),
        ("react-eyes", "React with eyes"),
        ("add", "Add reaction"),
        ("reply", "Reply in thread"),
        ("forward", "Forward"),
        ("more", "More"),
    ] {
        assert_eq!(name(&rt, &format!("acts-91-{key}")).as_deref(), Some(named));
    }
    assert_eq!(
        tooltip(&mut rt, "acts-91-forward").as_deref(),
        Some("Forward")
    );
}

#[test]
fn a_quick_reaction_reacts_in_one_press_and_draws_a_chip() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    hover(&mut rt, "acts-91");
    rt.click("acts-91-react-thumbs up");
    frames(&mut rt, 2);
    let sent = wrote(&mut rt, &fake, "/api/posts/91/reactions");
    assert_eq!(sent, vec![(Method::Json, json!({"emoji": "👍"}))]);
    assert_eq!(
        name(&rt, "acts-91-chip-0").as_deref(),
        Some("👍 1, you reacted")
    );
}

#[test]
fn pressing_the_owners_chip_takes_the_reaction_away() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    assert_eq!(
        name(&rt, "acts-90-chip-0").as_deref(),
        Some("+1 1, you reacted")
    );
    rt.click("acts-90-chip-0");
    frames(&mut rt, 2);
    let sent = wrote(&mut rt, &fake, "/api/posts/90/reactions");
    assert_eq!(sent, vec![(Method::Delete, json!({"emoji": "+1"}))]);
    assert!(!has(&rt, "acts-90-chip-0"));
}

#[test]
fn on_the_mac_hovering_a_chip_names_who_reacted() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    assert_eq!(tooltip(&mut rt, "acts-90-chip-0").as_deref(), Some("You"));
}

#[test]
fn a_right_click_more_and_the_menu_key_open_one_menu() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    let mac = ["menu-reply", "menu-copy", "menu-link", "menu-share"];
    // A right click.
    let [x, y, w, h] = rect(&rt, "acts-91");
    rt.secondary_down(x + w / 2.0, y + h / 2.0);
    rt.secondary_up(x + w / 2.0, y + h / 2.0);
    frames(&mut rt, 2);
    assert!(mac.iter().all(|k| has(&rt, k)), "{:?}", keys(&rt));
    // Quote only with text selected; Forward is on the bar, not in the menu.
    assert!(!has(&rt, "menu-quote") && !has(&rt, "menu-forward"));
    let shown: Vec<String> = texts(&rt);
    let at = |w: &str| shown.iter().position(|t| t == w).unwrap();
    assert!(at("Reply") < at("Copy text") && at("Copy text") < at("Copy link"));
    assert!(at("Copy link") < at("Share…"));
    press(&mut rt, Key::Escape);
    frames(&mut rt, 2);
    assert!(!has(&rt, "menu-reply"));
    // ⋮ on the bar opens the same menu.
    hover(&mut rt, "acts-91");
    rt.click("acts-91-more");
    frames(&mut rt, 2);
    assert!(mac.iter().all(|k| has(&rt, k)), "{:?}", keys(&rt));
    press(&mut rt, Key::Escape);
    frames(&mut rt, 2);
    assert!(!has(&rt, "menu-reply"));
    // The menu key opens it too, with focus in a post (here on post 90's chip).
    rt.update(|_, tx| tx.focus("acts-90-chip-0", true));
    frames(&mut rt, 2);
    // Focus in a post shows its bar, as hover does.
    assert!(has(&rt, "acts-90-bar"), "{:?}", keys(&rt));
    press(&mut rt, Key::ContextMenu);
    frames(&mut rt, 2);
    assert!(mac.iter().all(|k| has(&rt, k)), "{:?}", keys(&rt));
}

#[test]
fn with_text_selected_the_mac_offers_quote_above_it_and_in_the_menu() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    rt.update(|_, tx| tx.select_all_text("body-91"));
    frames(&mut rt, 2);
    assert!(has(&rt, "quote-91"), "{:?}", keys(&rt));
    assert!(rect(&rt, "quote-91")[1] < rect(&rt, "body-91")[1]);
    let [x, y, w, h] = rect(&rt, "acts-91");
    rt.secondary_down(x + w / 2.0, y + h / 2.0);
    rt.secondary_up(x + w / 2.0, y + h / 2.0);
    frames(&mut rt, 2);
    assert!(has(&rt, "menu-quote"));
    rt.click("menu-quote");
    frames(&mut rt, 2);
    assert_eq!(draft(&mut rt), "> About two hours.\n\n");
    assert_eq!(quoting(&mut rt), Some(91));
}

#[test]
fn quote_goes_after_what_the_box_holds_and_the_reply_answers_the_last_post_quoted() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 90);
    rt.update(|st, _| {
        if let Some(Screen::Thread(t)) = st.screens.iter_mut().map(|(_, s)| s).last() {
            t.draft.text = "Before".into();
        }
    });
    rt.update(|_, tx| tx.select_all_text("body-91"));
    frames(&mut rt, 2);
    // On the iPhone Quote sits just under the selection.
    assert!(rect(&rt, "quote-91")[1] > rect(&rt, "body-91")[1]);
    rt.click("quote-91");
    frames(&mut rt, 2);
    assert_eq!(draft(&mut rt), "Before\n\n> About two hours.\n\n");
    assert_eq!(quoting(&mut rt), Some(91));
    assert_eq!(focused(&rt).as_deref(), Some("reply"));
}

#[test]
fn reply_in_thread_on_a_post_answers_it_and_the_reply_carries_reply_to() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    hover(&mut rt, "acts-91");
    rt.click("acts-91-reply");
    frames(&mut rt, 2);
    assert_eq!(quoting(&mut rt), Some(91));
    assert_eq!(focused(&rt).as_deref(), Some("reply"));
    for c in "Thanks".chars() {
        press(&mut rt, Key::Text(c.to_string()));
    }
    press(&mut rt, Key::Enter);
    let sent = wrote(&mut rt, &fake, "/api/topics/90/reply");
    assert_eq!(sent[0].1["reply_to"], json!(91), "{sent:?}");
}

#[test]
fn on_the_iphone_a_swipe_right_on_a_post_replies() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 90);
    swipe_right(&mut rt, "acts-91", 60.0);
    assert_eq!(quoting(&mut rt), Some(91));
    // The system's back swipe from the edge still goes back.
    rt.touch(1, TouchPhase::Started, 5.0, 320.0, 0.0);
    rt.touch(1, TouchPhase::Moved, 105.0, 320.0, 0.4);
    rt.frame(0.4);
    rt.touch(1, TouchPhase::Moved, 205.0, 320.0, 0.8);
    rt.frame(0.4);
    rt.touch(1, TouchPhase::Ended, 205.0, 320.0, 1.0);
    frames(&mut rt, 60);
    assert!(read(&mut rt, |st| !matches!(st.top(), Screen::Thread(_))));
}

#[test]
fn a_swipe_inside_a_block_that_scrolls_sideways_scrolls_it_and_does_not_reply() {
    let fake = Arc::new(Fake::console());
    let wide = "x".repeat(400);
    let posts = json!({"id": 600, "title": "Code", "state": "open",
    "members": ["design", "owner"],
    "posts": [
        {"id": 601, "at": 1_796_209_800_000_i64, "sender": "owner", "kind": "note", "text": "Root"},
        {"id": 602, "at": 1_796_209_860_000_i64, "sender": "design", "kind": "reply",
         "text": format!("```\n{wide}\n```")},
    ]});
    fake.serve("/api/topics/600", posts.to_string());
    let mut rt = opened(&fake, PHONE, 600);
    let block = rt
        .elements()
        .into_iter()
        .filter(|e| e.scroll_axes[0] && e.rect[1] >= rect(&rt, "body-602")[1])
        .map(|e| e.rect)
        .next()
        .expect("a block that scrolls sideways");
    let (x, y) = (block[0] + block[2] - 40.0, block[1] + block[3] / 2.0);
    rt.touch(1, TouchPhase::Started, x, y, 0.0);
    for i in 1..=12 {
        rt.touch(
            1,
            TouchPhase::Moved,
            x - 20.0 * i as f32,
            y,
            0.02 * i as f64,
        );
        rt.frame(1.0 / 60.0);
    }
    for i in 1..=12 {
        rt.touch(
            1,
            TouchPhase::Moved,
            x - 240.0 + 20.0 * i as f32,
            y,
            0.3 + 0.02 * i as f64,
        );
        rt.frame(1.0 / 60.0);
    }
    rt.touch(1, TouchPhase::Ended, x, y, 0.6);
    frames(&mut rt, 30);
    assert_eq!(quoting(&mut rt), None);
}

#[test]
fn on_the_iphone_a_long_press_shows_the_reaction_row_above_the_menu() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 90);
    long_press(&mut rt, "acts-91");
    for k in [
        "post-menu-reactions",
        "menu-react-+1",
        "menu-react-thumbs up",
        "menu-react-eyes",
        "menu-react-add",
        "menu-reply",
        "menu-forward",
        "menu-copy",
        "menu-link",
        "menu-share",
    ] {
        assert!(has(&rt, k), "no {k}: {:?}", keys(&rt));
    }
    assert!(rect(&rt, "post-menu-reactions")[1] < rect(&rt, "menu-reply")[1]);
    rt.click("menu-react-eyes");
    let sent = wrote(&mut rt, &fake, "/api/posts/91/reactions");
    assert_eq!(sent, vec![(Method::Json, json!({"emoji": "👀"}))]);
}

#[test]
fn copy_text_copy_link_and_share_take_the_post() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 90);
    long_press(&mut rt, "acts-91");
    rt.click("menu-copy");
    frames(&mut rt, 2);
    long_press(&mut rt, "acts-91");
    rt.click("menu-link");
    frames(&mut rt, 2);
    long_press(&mut rt, "acts-91");
    rt.click("menu-share");
    frames(&mut rt, 2);
    let (copied, shared) = read(&mut rt, |st| {
        (st.acts.copied.clone(), st.acts.shared.clone())
    });
    assert_eq!(
        copied,
        vec!["About two hours.".to_owned(), "#91".to_owned()]
    );
    let who = crate::ui::home::name("coordinator");
    assert_eq!(
        shared,
        vec![format!("> About two hours.\n\n— {who}, in {who}")]
    );
}

#[test]
fn forward_opens_a_thread_there_with_the_post_quoted_and_linked_unsent() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    hover(&mut rt, "acts-91");
    rt.click("acts-91-forward");
    frames(&mut rt, 2);
    assert!(has(&rt, "forward-picker-dialog"), "{:?}", keys(&rt));
    rt.click("forward-0");
    frames(&mut rt, 4);
    let text = read(&mut rt, |st| {
        st.screens.iter().find_map(|(_, s)| match s {
            Screen::Channel(c) => Some(c.draft.edit.text.clone()),
            _ => None,
        })
    })
    .expect("a channel is open");
    let who = crate::ui::home::name("coordinator");
    assert!(text.starts_with("> About two hours.\n\n"), "{text:?}");
    assert!(
        text.ends_with(&format!(
            "[Forwarded from {who} in {who}]({KEPT}/#inbox/topic/90/post/91)"
        )),
        "{text:?}"
    );
    assert!(
        writes(&fake, "/api/topics").is_empty(),
        "sent: {:?}",
        fake.written()
    );
}

#[test]
fn add_reaction_opens_a_picker_of_every_emoji_with_a_search_field() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    hover(&mut rt, "acts-91");
    rt.click("acts-91-add");
    frames(&mut rt, 2);
    assert!(
        has(&rt, "emoji-search") && has(&rt, "emoji-rocket"),
        "{:?}",
        keys(&rt)
    );
    rt.update(|st, _| st.acts.search.text = "rock".into());
    frames(&mut rt, 2);
    assert!(has(&rt, "emoji-rocket") && !has(&rt, "emoji-eyes"));
    rt.click("emoji-rocket");
    let sent = wrote(&mut rt, &fake, "/api/posts/91/reactions");
    assert_eq!(sent, vec![(Method::Json, json!({"emoji": "🚀"}))]);
}

#[test]
fn on_a_channel_entry_chips_draw_and_reply_opens_the_thread_with_its_box_in_focus() {
    let fake = Arc::new(Fake::console());
    let mut rt = general(&fake, WIDE);
    assert_eq!(
        name(&rt, "acts-entry-75-chip-0").as_deref(),
        Some("+1 1, you reacted")
    );
    rt.click("acts-entry-75-chip-0");
    let sent = wrote(&mut rt, &fake, "/api/posts/75/reactions");
    assert_eq!(sent, vec![(Method::Delete, json!({"emoji": "+1"}))]);
    hover(&mut rt, "acts-entry-75");
    assert!(has(&rt, "acts-entry-75-bar"));
    rt.click("acts-entry-75-reply");
    for _ in 0..600 {
        if has(&rt, "reply") {
            break;
        }
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    frames(&mut rt, 2);
    assert!(read(&mut rt, |st| thread(st).is_some_and(|t| t.id == 75)));
    assert_eq!(focused(&rt).as_deref(), Some("reply"));
}

#[test]
fn on_the_iphone_a_swipe_right_on_an_entry_opens_its_thread() {
    let fake = Arc::new(Fake::console());
    let mut rt = general(&fake, PHONE);
    swipe_right(&mut rt, "acts-entry-75", 60.0);
    for _ in 0..600 {
        if has(&rt, "reply") {
            break;
        }
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(read(&mut rt, |st| thread(st).is_some_and(|t| t.id == 75)));
}

#[test]
fn rows_in_lists_have_no_swipe_and_a_long_press_opens_the_threads_menu() {
    let mut rt = home_ready(PHONE);
    // Inbox's rows are the list (t-786: Home's left column holds Inbox on top).
    inbox(&mut rt);
    assert!(!keys(&rt).iter().any(|k| k.starts_with("acts-")));
    long_press(&mut rt, "owed-2");
    for k in [
        "thread-rename",
        "thread-move",
        "thread-summarise",
        "thread-unsubscribe",
    ] {
        assert!(has(&rt, k), "no {k}: {:?}", keys(&rt));
    }
}
