//! The Direct view as one conversation (t-844): the standing topic's posts are messages in time
//! order, its root is not drawn, and a split thread stays an entry with its fold at its root's
//! `at` (D-844-1).

use std::sync::Arc;

use rune::accesskit::Action;
use rune::{Key, Runtime};
use serde_json::{Value, json};

use super::super::{Check, Read, Screen, State, home, now_ms, tick};
use crate::fixtures::Fake;
use crate::ui_tests::{
    KEPT, PHONE, WIDE, compare, has, home_settled, kept, press, read, rect, runtime, until,
};

/// The root of standing topic 90.
const T0: i64 = 1_796_214_000_000;
const MINUTE: i64 = 60_000;

/// Thread 90, the coordinator's standing topic, with its opening note and `posts` (id, minutes
/// after the root, sender, text).
fn standing(posts: &[(u64, i64, &str, &str)]) -> String {
    let mut t: Value =
        serde_json::from_str(include_str!("../../../../yard/console/fixtures/threads/90.json"))
            .unwrap();
    let all = t["posts"].as_array_mut().unwrap();
    let template = all[1].clone();
    all[0]["sender"] = "yardd".into();
    all[0]["text"] = "The standing topic between the owner and coordinator.".into();
    all[0]["files"] = json!([]);
    all.truncate(1);
    for (id, after, sender, text) in posts {
        let mut p = template.clone();
        p["id"] = (*id).into();
        p["at"] = (T0 + after * MINUTE).into();
        p["sender"] = (*sender).into();
        p["text"] = (*text).into();
        p["files"] = json!([]);
        p["reactions"] = json!([]);
        all.push(p);
    }
    t["replies"] = posts.len().into();
    t.to_string()
}

const THREE: &[(u64, i64, &str, &str)] = &[
    (91, 1, "coordinator", "About two hours. The ticket is ready and ninth in line."),
    (92, 2, "owner", "Thanks. Tell me when it starts."),
    (93, 6, "coordinator", "It started."),
];

/// The coordinator's Direct page: standing topic 90 with `posts`, and thread 95, split out of it
/// at minute 4, with two replies, the last after every message.
fn serve(fake: &Fake, posts: &[(u64, i64, &str, &str)]) {
    let mut page: Value = serde_json::from_str(include_str!(
        "../../../../yard/console/fixtures/direct/coordinator.json"
    ))
    .unwrap();
    let topics = page["topics"].as_array_mut().unwrap();
    let mut split = topics[0].clone();
    split["id"] = 95.into();
    split["at"] = (T0 + 4 * MINUTE).into();
    split["last_at"] = (T0 + 30 * MINUTE).into();
    split["title"] = "Why is the prompt shown twice?".into();
    split["root_text"] = "Why is the prompt shown twice?".into();
    split["root_files"] = json!([]);
    split["replies"] = 2.into();
    split["last_id"] = 97.into();
    split["reactions"] = json!([]);
    topics.push(split);
    fake.serve("/api/direct/coordinator", page.to_string());
    fake.serve("/api/topics/90", standing(posts));
}

/// Home at `size`, then the coordinator's page, read.
fn opened(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.click("role-coordinator");
    rt.frame(1.0 / 60.0);
    until(&mut rt, |st| {
        st.screens.iter().any(|(_, s)| {
            matches!(s, Screen::Channel(c) if matches!(c.read, Read::Ready) && !c.messages.is_empty())
        })
    });
    rt.frame(1.0 / 60.0);
    rt
}

fn typed(rt: &mut Runtime<State>, s: &str) {
    for c in s.chars() {
        press(rt, Key::Text(c.to_string()));
    }
}

fn top(rt: &Runtime<State>, key: &str) -> f32 {
    rect(rt, key)[1]
}

#[test]
fn the_standing_topic_is_the_conversation_and_a_split_thread_keeps_its_fold() {
    for (size, name) in [(PHONE, "direct-phone"), (WIDE, "direct-wide")] {
        let fake = Arc::new(Fake::console());
        serve(&fake, THREE);
        let mut rt = opened(&fake, size);
        for id in [91, 92, 93] {
            assert!(has(&rt, &format!("message-{id}")), "{name}: message {id}");
        }
        assert!(!has(&rt, "message-90"), "{name}: the opening note is not drawn");
        assert!(!has(&rt, "entry-90") && !has(&rt, "replies-90"), "{name}");
        assert!(has(&rt, "entry-95") && has(&rt, "replies-95"), "{name}: split thread");
        // Thread 95 sits at its root's time, between 92 and 93, though its last reply is later.
        assert!(top(&rt, "message-91") < top(&rt, "message-92"), "{name}");
        assert!(top(&rt, "message-92") < top(&rt, "entry-95"), "{name}");
        assert!(top(&rt, "entry-95") < top(&rt, "message-93"), "{name}");
        // The page tells yardd the owner has seen the conversation's newest post.
        for _ in 0..100 { rt.frame(1.0/60.0); }
        rt.update(|st, _| for (_, s) in st.screens.iter() { if let Screen::Channel(c) = s { eprintln!("DBG {name} view={:?} foot={:?} marked={} marking={} standing={:?}", c.view, c.foot, c.marked, c.marking, c.standing); } });
        until(&mut rt, |_| seen_writes(&fake).contains(&93));
        compare(&mut rt, name);
    }
}

#[test]
fn a_send_from_the_box_shows_at_the_foot_of_the_conversation() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    let mut rt = opened(&fake, PHONE);
    // yardd stores the send as a reply in the standing topic: its page reads so only after.
    let mut after = THREE.to_vec();
    after.push((94, 8, "owner", "Good."));
    fake.after_write("POST /api/topics", "/api/topics/90", standing(&after));
    assert!(!has(&rt, "message-94"));
    rt.click("compose-text");
    rt.frame(1.0 / 60.0);
    press(&mut rt, Key::End);
    typed(&mut rt, "Good.");
    press(&mut rt, Key::Enter);
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.messages.iter().any(|p| p.id == 94)))
    });
    rt.frame(1.0 / 60.0);
    let sent: Vec<Value> = fake
        .written()
        .into_iter()
        .filter(|(_, url, _)| url == &format!("{KEPT}/api/topics"))
        .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!((&sent[0]["text"], &sent[0]["to"]), (&json!("Good."), &json!("coordinator")));
    assert!(top(&rt, "message-93") < top(&rt, "message-94"));
    assert!(!has(&rt, "entry-90"));
    compare(&mut rt, "direct-sent-phone");
}

/// The race the send test once lost (t-915): the page's `/seen` tell reaching the console after
/// the send's after-page is registered does not put the send's post in the standing topic.
#[test]
fn the_seen_tell_reaching_yardd_before_a_send_does_not_show_the_send() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    let mut after = THREE.to_vec();
    after.push((94, 8, "owner", "Good."));
    fake.after_write("POST /api/topics", "/api/topics/90", standing(&after));
    let mut rt = opened(&fake, PHONE);
    until(&mut rt, |_| seen_writes(&fake).contains(&93));
    // The page reads again on its schedule, after the tell was stored and before any send.
    rt.update(|st, _| {
        tick(st);
    });
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.fresh.is_none()))
    });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "message-94"), "the tell is not the send");
    rt.click("compose-text");
    rt.frame(1.0 / 60.0);
    typed(&mut rt, "Good.");
    press(&mut rt, Key::Enter);
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.messages.iter().any(|p| p.id == 94)))
    });
    rt.frame(1.0 / 60.0);
    assert!(top(&rt, "message-93") < top(&rt, "message-94"));
}

/// An after-page names its write's method too: a `DELETE` of the same path does not fire it.
#[test]
fn an_after_page_fires_only_on_the_method_it_names() {
    use crate::client::{Fetch, Method};
    let fake = Fake::console();
    fake.serve("/api/topics/90", "before");
    fake.after_write("POST /api/topics", "/api/topics/90", "after");
    let url = format!("{KEPT}/api/topics");
    let read = || fake.get(&format!("{KEPT}/api/topics/90")).unwrap().body;
    fake.send(Method::Delete, &url, b"").unwrap();
    assert_eq!(read(), "before");
    fake.send(Method::Json, &url, b"{}").unwrap();
    assert_eq!(read(), "after");
}

/// The page's channel, whatever the screen.
fn channel<T: 'static>(
    rt: &mut Runtime<State>,
    f: impl FnOnce(&super::super::Channel) -> T + 'static,
) -> T {
    read(rt, |st| {
        let c = st
            .screens
            .iter()
            .find_map(|(_, s)| match s {
                Screen::Channel(c) => Some(c),
                _ => None,
            })
            .unwrap();
        f(c)
    })
}

fn size_of(size: (f32, f32)) -> f32 {
    size.1
}

fn seen_writes(fake: &Fake) -> Vec<u64> {
    // Only a write the fake has finished taking in counts: its after-pages are served by then.
    let done = fake.handled();
    fake.written()
        .iter()
        .filter(|(_, url, _)| url == &format!("{KEPT}/api/topics/90/seen") && done.contains(url))
        .map(|(_, _, body)| serde_json::from_slice::<Value>(body).unwrap()["post"].as_u64().unwrap())
        .collect()
}

/// A send of "Good." that got no answer after yardd stored it as a reply in the standing topic.
fn lost_send(fake: &Arc<Fake>, stored_page: String) -> Runtime<State> {
    serve(fake, THREE);
    let mut rt = opened(fake, PHONE);
    fake.lose_writes(true);
    fake.after_write("POST /api/topics", "/api/topics/90", stored_page);
    rt.click("compose-text");
    rt.frame(1.0 / 60.0);
    press(&mut rt, Key::End);
    typed(&mut rt, "Good.");
    press(&mut rt, Key::Enter);
    rt
}

#[test]
fn a_send_with_no_answer_that_is_in_the_standing_topic_counts_as_sent() {
    let fake = Arc::new(Fake::console());
    // The post is after the send, as the console stored it.
    let at = (now_ms() + 2 * MINUTE - T0) / MINUTE;
    let mut after = THREE.to_vec();
    after.push((94, at, "owner", "Good."));
    let mut rt = lost_send(&fake, standing(&after));
    until(&mut rt, |st| {
        st.screens.iter().any(|(_, s)| {
            matches!(s, Screen::Channel(c) if !c.sending && !c.checking() && c.messages.iter().any(|p| p.id == 94))
        })
    });
    assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "");
    assert!(channel(&mut rt, |c| c.unsure.is_none()), "the send is settled");
}

#[test]
fn a_send_with_no_answer_is_not_missing_when_the_standing_topic_cannot_be_read() {
    let fake = Arc::new(Fake::console());
    // The read after the send fails: whether it went through is not known, so Send stays off.
    let mut rt = lost_send(&fake, "not json".into());
    until(&mut rt, |st| {
        st.screens.iter().any(|(_, s)| {
            matches!(s, Screen::Channel(c) if c.unsure.as_ref().is_some_and(|u| u.check == Check::Failed))
        })
    });
    assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "Good.");
    assert!(channel(&mut rt, |c| c.checking()), "the uncertainty is kept");
}

#[test]
fn a_standing_topic_that_cannot_be_read_on_the_first_visit_fails_the_page() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    fake.serve("/api/topics/90", "not json");
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.click("role-coordinator");
    rt.frame(1.0 / 60.0);
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if matches!(c.read, Read::Failed)))
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "channel-error") && has(&rt, "channel-try-again"));
    assert!(!has(&rt, "channel-empty"));
}

#[test]
fn a_message_is_markdown_and_its_ticket_reference_opens_the_ticket() {
    let fake = Arc::new(Fake::console());
    serve(&fake, &[(91, 1, "coordinator", "**urgent**: see t-844")]);
    let rt = opened(&fake, PHONE);
    assert!(has(&rt, "body-91"));
    let texts = crate::ui_tests::texts(&rt);
    assert!(texts.iter().all(|t| !t.contains("**urgent**")), "{texts:?}");
    assert!(texts.iter().any(|t| t.contains("urgent")), "{texts:?}");
    let mut rt = rt;
    let start = std::time::Instant::now();
    while rt.accessibility_action_by_role("link", "t-844", Action::Click, None) != Ok(true) {
        assert!(start.elapsed().as_secs() < 10, "no link t-844: {:?}", crate::ui_tests::texts(&rt));
        rt.frame(1.0 / 60.0);
    }
    until(&mut rt, |st| matches!(st.top(), Screen::Ticket(t) if t.id == "t-844"));
}

#[test]
fn a_post_that_arrives_while_the_owner_reads_further_up_is_not_marked_seen() {
    let fake = Arc::new(Fake::console());
    // Enough messages that the list scrolls.
    let many: Vec<(u64, i64, &str, &str)> = (91..=140)
        .map(|i| (i, i as i64 - 90, "coordinator", "A line of the conversation, long enough to wrap over more than one line on a phone."))
        .collect();
    serve(&fake, &many);
    let mut rt = opened(&fake, PHONE);
    until(&mut rt, |_| !seen_writes(&fake).is_empty());
    assert_eq!(seen_writes(&fake).last(), Some(&140), "at the foot, the newest is seen");
    // The owner reads further up.
    for _ in 0..6 {
        rt.wheel(195.0, 400.0, 400.0);
        rt.frame(1.0 / 60.0);
    }
    let mut more = many.clone();
    more.push((141, 60, "coordinator", "New."));
    fake.serve("/api/topics/90", standing(&more));
    rt.update(|st, _| {
        tick(st);
    });
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.messages.iter().any(|p| p.id == 141)))
    });
    rt.frame(1.0 / 60.0);
    assert!(top(&rt, "message-141") > size_of(PHONE), "message 141 is below the screen");
    assert_eq!(seen_writes(&fake).last(), Some(&140), "the new post is not marked seen");
}

#[test]
fn a_reply_in_the_standing_topic_adds_a_message_and_opens_no_thread() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    let mut rt = opened(&fake, PHONE);
    let mut after = THREE.to_vec();
    after.push((94, 9, "coordinator", "It merged."));
    fake.serve("/api/topics/90", standing(&after));
    rt.update(|st, _| {
        tick(st);
    });
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.messages.iter().any(|p| p.id == 94)))
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "message-94"));
    assert!(top(&rt, "message-93") < top(&rt, "message-94"));
    assert!(!has(&rt, "replies-90") && !has(&rt, "entry-90"));
    let threads = read(&mut rt, |st| {
        st.screens
            .iter()
            .filter(|(_, s)| matches!(s, Screen::Thread(_)))
            .count()
    });
    assert_eq!(threads, 0, "no thread opened");
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Channel(_))));
}

/// t-1007: the owner long-pressed a message in a Direct conversation on the iPhone and got
/// Rune's text-selection menu, not the post menu: `direct::message` draws selectable Markdown
/// with no `post_actions::wrap` around it, so no row owns the press, and a swipe does nothing.
#[test]
fn on_the_iphone_a_long_press_on_a_direct_message_opens_the_post_menu() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    let mut rt = opened(&fake, PHONE);
    let [x, y, w, h] = rect(&rt, "body-91");
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }
    rt.touch(1, rune::TouchPhase::Ended, x, y, 0.8);
    for _ in 0..2 {
        rt.frame(1.0 / 60.0);
    }
    assert!(has(&rt, "post-menu-reactions"), "no reaction row after a long press on message 91");
    assert!(has(&rt, "menu-reply"), "no Reply in the post menu");
}

fn frames(rt: &mut Runtime<State>, n: usize) {
    for _ in 0..n {
        rt.frame(1.0 / 60.0);
    }
}

/// What the role's box holds.
fn box_text(rt: &mut Runtime<State>) -> String {
    read(rt, |st| {
        st.screens
            .iter()
            .find_map(|(_, s)| match s {
                Screen::Channel(c) => Some(c.draft.text().to_owned()),
                _ => None,
            })
            .unwrap_or_default()
    })
}

/// Frames until a write's address ends with `tail`; its body.
fn wrote(rt: &mut Runtime<State>, fake: &Fake, tail: &str) -> Value {
    for _ in 0..600 {
        let found = fake
            .written()
            .into_iter()
            .find(|(_, url, _)| url.ends_with(tail));
        if let Some((_, _, body)) = found {
            return serde_json::from_slice(&body).unwrap_or(Value::Null);
        }
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("no write to {tail}: {:?}", fake.written());
}

fn right_click(rt: &mut Runtime<State>, key: &str) {
    let [x, y, w, h] = rect(rt, key);
    rt.secondary_down(x + w / 2.0, y + h / 2.0);
    rt.secondary_up(x + w / 2.0, y + h / 2.0);
    frames(rt, 2);
}

/// t-1007: a swipe right across a message's text replies, as on a post in a channel: the role's
/// box, which carries no `reply_to`, quotes the message and takes focus.
#[test]
fn on_the_iphone_a_swipe_right_on_a_direct_message_quotes_it_in_the_box() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    let mut rt = opened(&fake, PHONE);
    let [x, y, _, h] = rect(&rt, "body-91");
    let (x, y) = (x + 10.0, y + (h / 2.0).min(20.0));
    rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
    for i in 1..=15 {
        rt.touch(1, rune::TouchPhase::Moved, x + 20.0 * i as f32, y, 0.02 * i as f64);
        rt.frame(1.0 / 60.0);
    }
    rt.touch(1, rune::TouchPhase::Ended, x + 300.0, y, 0.3);
    frames(&mut rt, 30);
    assert_eq!(
        box_text(&mut rt),
        "> About two hours. The ticket is ready and ninth in line.\n\n"
    );
    assert!(read(&mut rt, |st| st.boxed == Some(crate::ui::attach::Target::NewThread)));
}

/// t-1007: the sheet's reaction row reacts to a message, and its chip draws under it.
#[test]
fn on_the_iphone_a_reaction_from_the_sheet_reacts_to_a_direct_message() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    let mut rt = opened(&fake, PHONE);
    let [x, y, w, h] = rect(&rt, "body-91");
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
    frames(&mut rt, 45);
    rt.touch(1, rune::TouchPhase::Ended, x, y, 0.8);
    frames(&mut rt, 2);
    rt.click("menu-react-thumbs up");
    frames(&mut rt, 2);
    assert_eq!(wrote(&mut rt, &fake, "/api/posts/91/reactions"), json!({"emoji": "👍"}));
    assert!(has(&rt, "acts-91-chip-0"), "no chip under message 91");
    assert!(!has(&rt, "post-menu-reactions"), "the sheet stays open");
}

/// t-1007: on the Mac a message has the hover bar, and a right click opens the post's menu.
#[test]
fn on_the_mac_a_direct_message_has_the_hover_bar_and_the_right_click_menu() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    let mut rt = opened(&fake, WIDE);
    let [x, y, w, h] = rect(&rt, "acts-91");
    rt.pointer_move(x + w / 2.0, y + h / 2.0);
    frames(&mut rt, 2);
    assert!(has(&rt, "acts-91-bar"), "no hover bar on message 91");
    right_click(&mut rt, "acts-91");
    for k in ["menu-reply", "menu-copy", "menu-link", "menu-share"] {
        assert!(has(&rt, k), "no {k} in the menu");
    }
}

/// t-1007: text selected in a message is offered Quote, which goes into the role's box.
#[test]
fn on_the_mac_quote_on_text_in_a_direct_message_goes_into_the_box() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    let mut rt = opened(&fake, WIDE);
    rt.update(|_, tx| tx.select_all_text("body-91"));
    frames(&mut rt, 2);
    assert!(has(&rt, "quote-91"), "no Quote beside the selection");
    right_click(&mut rt, "acts-91");
    rt.click("menu-quote");
    frames(&mut rt, 2);
    assert_eq!(
        box_text(&mut rt),
        "> About two hours. The ticket is ready and ninth in line.\n\n"
    );
}
