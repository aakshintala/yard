//! The Direct view as one conversation (t-844): the standing topic's posts are messages in time
//! order, its root is not drawn, and a split thread stays an entry with its fold at its root's
//! `at` (D-844-1).

use std::sync::Arc;

use rune::rune_a11y::Action;
use rune::{Key, Runtime};
use serde_json::{Value, json};

use super::super::{Check, Read, Screen, State, home, now_ms, tick};
use crate::fixtures::Fake;
use crate::ui_tests::{
    KEPT, MAC, PHONE, WIDE, compare, has, home_settled, kept, press, read, rect, runtime, tap,
    texts, until,
};

/// The root of standing topic 90.
const T0: i64 = 1_796_214_000_000;
const MINUTE: i64 = 60_000;

/// Thread 90, the coordinator's standing topic, with its opening note and `posts` (id, minutes
/// after the root, sender, text).
pub(in crate::ui::channel) fn standing(posts: &[(u64, i64, &str, &str)]) -> String {
    let mut t: Value = serde_json::from_str(include_str!(
        "../../../../yard/console/fixtures/threads/90.json"
    ))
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
    (
        91,
        1,
        "coordinator",
        "About two hours. The ticket is ready and ninth in line.",
    ),
    (92, 2, "owner", "Thanks. Tell me when it starts."),
    (93, 6, "coordinator", "It started."),
];

/// The coordinator's Direct page: standing topic 90 with `posts`, and thread 95, split out of it
/// at minute 4, with two replies, the last after every message.
pub(in crate::ui::channel) fn serve(fake: &Fake, posts: &[(u64, i64, &str, &str)]) {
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
pub(in crate::ui::channel) fn opened(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    crate::ui_tests::tap(&mut rt, "role-coordinator");
    rt.frame(1.0 / 60.0);
    until(&mut rt, |st| {
        st.screens.iter().any(|(_, s)| {
            matches!(s, Screen::Channel(c) if matches!(c.read, Read::Ready) && !c.messages.is_empty())
        })
    });
    rt.frame(1.0 / 60.0);
    rt
}

/// Direct entries hide the two participants, but retain every name when a third role is involved.
#[test]
fn direct_entries_show_recipients_only_when_they_add_information() {
    use crate::client::Fetch as _;

    for size in [PHONE, MAC] {
        for (for_names, fyi, expected) in [
            (json!(["coordinator"]), json!([]), None),
            (json!(["owner"]), json!(["coordinator"]), None),
            (
                json!(["owner", "visitor"]),
                json!(["coordinator"]),
                Some("to you, visitor · fyi coordinator"),
            ),
            (
                json!(["owner"]),
                json!(["visitor"]),
                Some("to you · fyi visitor"),
            ),
        ] {
            let fake = Arc::new(Fake::console());
            serve(&fake, THREE);
            let body = fake
                .get(&format!("{KEPT}/api/direct/coordinator"))
                .unwrap()
                .body;
            let mut page: Value = serde_json::from_str(&body).unwrap();
            page["topics"][1]["for"] = for_names;
            page["topics"][1]["fyi"] = fyi;
            fake.serve("/api/direct/coordinator", page.to_string());
            let rt = opened(&fake, size);
            let words = texts(&rt);
            let actual = words
                .iter()
                .find(|s| s.starts_with("to ") || s.starts_with("fyi "));
            assert_eq!(actual.map(String::as_str), expected, "{words:?}");
        }
    }
}

/// Sends the reply box's draft: Send on iPhone, where Return makes a new line (t-1141), and
/// Return on the Mac.
fn send_reply(rt: &mut Runtime<State>, phone: bool) {
    match phone {
        true => crate::ui_tests::tap(rt, "send"),
        false => press(rt, Key::Enter),
    }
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
        assert!(
            !has(&rt, "message-90"),
            "{name}: the opening note is not drawn"
        );
        assert!(!has(&rt, "entry-90") && !has(&rt, "replies-90"), "{name}");
        assert!(
            has(&rt, "entry-95") && has(&rt, "replies-95"),
            "{name}: split thread"
        );
        // Thread 95 sits at its root's time, between 92 and 93, though its last reply is later.
        assert!(top(&rt, "message-91") < top(&rt, "message-92"), "{name}");
        assert!(top(&rt, "message-92") < top(&rt, "entry-95"), "{name}");
        assert!(top(&rt, "entry-95") < top(&rt, "message-93"), "{name}");
        // The page tells yardd the owner has seen the conversation's newest post.
        until(&mut rt, |_| seen_writes(&fake).contains(&93));
        compare(&mut rt, name);
    }
}

#[test]
fn an_older_standalone_message_shows_its_day_in_text_and_accessibility() {
    let fake = Arc::new(Fake::console());
    serve(&fake, &[(91, -1439, "coordinator", "Yesterday's message")]);
    let rt = opened(&fake, PHONE);
    let elements = rt.elements();
    assert!(
        elements
            .iter()
            .any(|e| e.path.contains("message-91/") && e.text.as_deref() == Some("Tue 12:21")),
        "{elements:?}"
    );
    assert!(
        elements.iter().any(|e| e.path.contains("acts-91")
            && e.accessible_name.as_deref() == Some("Coordinator, Tue 12:21")),
        "{elements:?}"
    );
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
    crate::ui_tests::tap(&mut rt, "compose-text");
    rt.frame(1.0 / 60.0);
    press(&mut rt, Key::End);
    typed(&mut rt, "Good.");
    // On iPhone Return makes a new line; Send sends (t-1141).
    crate::ui_tests::tap(&mut rt, "compose-send");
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
    assert_eq!(
        (&sent[0]["text"], &sent[0]["to"]),
        (&json!("Good."), &json!("coordinator"))
    );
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
    crate::ui_tests::tap(&mut rt, "compose-text");
    rt.frame(1.0 / 60.0);
    typed(&mut rt, "Good.");
    // On iPhone Return makes a new line; Send sends (t-1141).
    crate::ui_tests::tap(&mut rt, "compose-send");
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
        .map(|(_, _, body)| {
            serde_json::from_slice::<Value>(body).unwrap()["post"]
                .as_u64()
                .unwrap()
        })
        .collect()
}

/// A send of "Good." that got no answer after yardd stored it as a reply in the standing topic.
fn lost_send(fake: &Arc<Fake>, stored_page: String) -> Runtime<State> {
    serve(fake, THREE);
    let mut rt = opened(fake, PHONE);
    fake.lose_writes(true);
    fake.after_write("POST /api/topics", "/api/topics/90", stored_page);
    crate::ui_tests::tap(&mut rt, "compose-text");
    rt.frame(1.0 / 60.0);
    press(&mut rt, Key::End);
    typed(&mut rt, "Good.");
    // On iPhone Return makes a new line; Send sends (t-1141).
    crate::ui_tests::tap(&mut rt, "compose-send");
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
    assert!(
        channel(&mut rt, |c| c.unsure.is_none()),
        "the send is settled"
    );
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
    assert!(
        channel(&mut rt, |c| c.checking()),
        "the uncertainty is kept"
    );
}

#[test]
fn a_standing_topic_that_cannot_be_read_on_the_first_visit_fails_the_page() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    fake.serve("/api/topics/90", "not json");
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    crate::ui_tests::tap(&mut rt, "role-coordinator");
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
        assert!(
            start.elapsed().as_secs() < 10,
            "no link t-844: {:?}",
            crate::ui_tests::texts(&rt)
        );
        rt.frame(1.0 / 60.0);
    }
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Ticket(t) if t.id == "t-844"),
    );
}

/// Fifty messages, enough that the list scrolls on both layouts.
pub(in crate::ui::channel) fn fifty() -> Vec<(u64, i64, &'static str, &'static str)> {
    (91..=140)
        .map(|i| (i, i as i64 - 90, "coordinator", "A line of the conversation, long enough to wrap over more than one line on a phone."))
        .collect()
}

/// Home's nav as the console gives it, with the coordinator's count of Direct threads holding an
/// unread post at `unread`.
fn nav_unread(unread: u32) -> String {
    nav_counts(unread, 0)
}

/// [`nav_unread`] with the design role's count at `design`, a count the open conversation's hold
/// does not touch.
fn nav_counts(unread: u32, design: u32) -> String {
    let mut nav: Value =
        serde_json::from_str(include_str!("../../../../yard/console/fixtures/nav.json")).unwrap();
    for d in nav["direct"].as_array_mut().unwrap() {
        match d["role"].as_str() {
            Some("coordinator") => d["unread"] = unread.into(),
            Some("design") => d["unread"] = design.into(),
            _ => {}
        }
    }
    nav.to_string()
}

/// The coordinator's unread count as Home last read it, which its row and the sidebar draw.
fn drawn_unread(rt: &mut Runtime<State>) -> Option<u32> {
    drawn_role(rt, "coordinator")
}

/// `role`'s unread count as Home last read it.
fn drawn_role(rt: &mut Runtime<State>, role: &'static str) -> Option<u32> {
    read(rt, move |st| {
        home::nav_now(st)
            .and_then(|n| n.direct.iter().find(|d| d.role == role))
            .map(|d| d.unread)
    })
}

/// The id of the message the open conversation last laid out as its newest.
fn laid_out(st: &State) -> Option<u64> {
    st.screens.iter().find_map(|(_, s)| match s {
        Screen::Channel(c) => c.foot.map(|(id, _)| id),
        _ => None,
    })
}

/// Whether the open conversation has a tell out, and the newest post `yardd` has been told.
fn telling(rt: &mut Runtime<State>) -> (bool, u64) {
    read(rt, |st| {
        st.screens
            .iter()
            .find_map(|(_, s)| match s {
                Screen::Channel(c) => Some((c.marking, c.marked)),
                _ => None,
            })
            .unwrap()
    })
}

/// Serves the standing topic with `posts` and message 141 after them, reads it, and waits until
/// 141 is laid out.
fn arrives(rt: &mut Runtime<State>, fake: &Fake, posts: &[(u64, i64, &str, &str)]) {
    let mut more = posts.to_vec();
    more.push((141, 60, "coordinator", "New."));
    fake.serve("/api/topics/90", standing(&more));
    // As the app's poll does on its 10 s tick: Home's nav and the page start together.
    rt.update(|st, _| {
        home::tick(st);
        tick(st);
    });
    until(rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.messages.iter().any(|p| p.id == 141)))
    });
    rt.frame(1.0 / 60.0);
}

#[test]
fn a_post_that_arrives_while_the_owner_reads_further_up_is_not_marked_seen() {
    for size in [PHONE, WIDE] {
        let fake = Arc::new(Fake::console());
        let many = fifty();
        serve(&fake, &many);
        let mut rt = opened(&fake, size);
        until(&mut rt, |_| seen_writes(&fake).last() == Some(&140));
        // The owner reads further up.
        for _ in 0..12 {
            rt.wheel(size.0 - 195.0, 400.0, 400.0);
            rt.frame(1.0 / 60.0);
        }
        arrives(&mut rt, &fake, &many);
        assert!(
            !has(&rt, "message-141") || top(&rt, "message-141") > size_of(size),
            "{size:?}: message 141 is below the screen"
        );
        // 141 is laid out, and the check that follows that runs in the same frame.
        assert_eq!(
            telling(&mut rt),
            (false, 140),
            "{size:?}: no tell for the post below the screen"
        );
        assert_eq!(
            seen_writes(&fake).last(),
            Some(&140),
            "{size:?}: the new post is not marked seen"
        );
        // The owner scrolls down to it: then it is seen.
        for _ in 0..30 {
            rt.wheel(size.0 - 195.0, 400.0, -400.0);
            rt.frame(1.0 / 60.0);
        }
        until(&mut rt, |_| seen_writes(&fake).last() == Some(&141));
    }
}

#[test]
fn a_post_drawn_while_the_window_is_hidden_or_the_app_behind_is_seen_once_it_shows() {
    let _alone = crate::ended::FOCUS_TESTS
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    for size in [PHONE, WIDE] {
        for hidden in [true, false] {
            let fake = Arc::new(Fake::console());
            serve(&fake, THREE);
            let mut rt = opened(&fake, size);
            until(&mut rt, |_| seen_writes(&fake).last() == Some(&93));
            // Minimised or hidden on the Mac, in the background on iPhone: Rune tells the app
            // through the visibility hook it was built with. Or another app in front.
            if hidden {
                rt.set_live_visible(false);
            } else {
                rt.window_focus(false);
            }
            arrives(&mut rt, &fake, THREE);
            assert_eq!(
                telling(&mut rt),
                (false, 93),
                "{size:?} hidden={hidden}: no tell while the owner cannot see the window"
            );
            assert_eq!(
                seen_writes(&fake).last(),
                Some(&93),
                "{size:?} hidden={hidden}"
            );
            if hidden {
                rt.set_live_visible(true);
            } else {
                rt.window_focus(true);
            }
            until(&mut rt, |_| seen_writes(&fake).last() == Some(&141));
        }
    }
}

#[test]
fn a_post_drawn_while_a_tell_is_out_is_told_when_that_one_answers() {
    for size in [PHONE, WIDE] {
        let fake = Arc::new(Fake::console());
        serve(&fake, THREE);
        fake.hold_writes();
        let mut rt = opened(&fake, size);
        until(&mut rt, |_| seen_writes(&fake).last() == Some(&93));
        // The tell of 93 is taken in and not answered. Post 141 is drawn at the foot meanwhile.
        arrives(&mut rt, &fake, THREE);
        assert_eq!(
            telling(&mut rt),
            (true, 0),
            "{size:?}: the tell of 93 is out"
        );
        assert_eq!(seen_writes(&fake).last(), Some(&93), "{size:?}");
        fake.release_writes();
        until(&mut rt, |_| seen_writes(&fake).last() == Some(&141));
    }
}

#[test]
fn a_post_that_arrives_at_the_foot_is_marked_seen_when_drawn_and_never_counted_unread() {
    for (size, long) in [(PHONE, true), (PHONE, false), (WIDE, true)] {
        let fake = Arc::new(Fake::console());
        let many: Vec<(u64, i64, &str, &str)> = if long { fifty() } else { THREE.to_vec() };
        let last = many.last().unwrap().0;
        serve(&fake, &many);
        // The coordinator's post is unread until `yardd` has the tell, and then it is not.
        fake.serve("/api/nav", nav_unread(1));
        fake.after_write("POST /api/topics/90/seen", "/api/nav", nav_unread(0));
        let mut rt = opened(&fake, size);
        let t0 = read(&mut rt, |st| st.clock);
        // Opened with its post unread, the count drops once `seen` answers: not on Home's next
        // read, which is `home::EVERY` on.
        until(&mut rt, |_| seen_writes(&fake).last() == Some(&last));
        until(&mut rt, |st| home_settled(st) && telling_done(st));
        assert_eq!(
            drawn_unread(&mut rt),
            Some(0),
            "long={long} size={size:?}: count after seen"
        );
        let t = read(&mut rt, |st| st.clock);
        assert!(
            t - t0 < home::EVERY,
            "long={long} size={size:?}: only Home's own read took it down"
        );

        // A new post arrives. Home's nav, read with the page, lands first and counts it unread;
        // the page's own read of the topic is not answered yet.
        let navs = |fake: &Fake| {
            fake.asked()
                .iter()
                .filter(|u| u.ends_with("/api/nav"))
                .count()
        };
        let before = navs(&fake);
        let mut more = many.clone();
        more.push((last + 1, 60, "coordinator", "New."));
        fake.serve("/api/topics/90", standing(&more));
        fake.serve("/api/nav", nav_unread(1));
        // The nav read once the new post's tell has answered: the post is not unread, and the
        // design role's count is 2, a change the hold of the coordinator's count does not touch,
        // so it shows only if that read's answer is applied.
        fake.after_write("POST /api/topics/90/seen", "/api/nav", nav_counts(0, 2));
        fake.hold_reads("/api/topics/90");
        rt.update(|st, _| {
            home::tick(st);
            tick(st);
        });
        until(&mut rt, |st| !home::reading(st));
        assert!(
            navs(&fake) > before,
            "long={long} size={size:?}: the nav was read"
        );
        assert_eq!(
            drawn_unread(&mut rt),
            Some(0),
            "long={long} size={size:?}: the count went up for a post that is about to be seen"
        );
        // The post is drawn and marked seen: the count never goes up on the way.
        fake.release_reads();
        let start = std::time::Instant::now();
        loop {
            rt.frame(1.0 / 60.0);
            assert_eq!(
                drawn_unread(&mut rt),
                Some(0),
                "long={long} size={size:?}: count went up"
            );
            if seen_writes(&fake).last() == Some(&(last + 1)) && !telling(&mut rt).0 {
                break;
            }
            assert!(
                start.elapsed().as_secs() < 10,
                "long={long} size={size:?}: not marked seen"
            );
        }
        // And the nav is read again after the answer, and that answer is what Home draws: the
        // design role's count changed in it. Before the tell of the new post it was 0.
        assert_eq!(
            drawn_role(&mut rt, "design"),
            Some(0),
            "long={long} size={size:?}"
        );
        until(&mut rt, |st| {
            home::nav_now(st)
                .and_then(|n| n.direct.iter().find(|d| d.role == "design"))
                .is_some_and(|d| d.unread == 2)
        });
        assert_eq!(
            drawn_unread(&mut rt),
            Some(0),
            "long={long} size={size:?}: count at the end"
        );
        assert!(
            navs(&fake) > before + 1,
            "long={long} size={size:?}: nav read again after seen"
        );
        assert!(read(&mut rt, laid_out) == Some(last + 1));
    }
}

/// No tell of the open conversation is out.
fn telling_done(st: &State) -> bool {
    st.screens
        .iter()
        .all(|(_, s)| !matches!(s, Screen::Channel(c) if c.marking))
}

#[test]
fn a_new_unread_post_shows_in_the_count_while_the_owner_reads_further_up() {
    let fake = Arc::new(Fake::console());
    let many = fifty();
    serve(&fake, &many);
    fake.serve("/api/nav", nav_unread(0));
    let mut rt = opened(&fake, PHONE);
    until(&mut rt, |_| seen_writes(&fake).last() == Some(&140));
    for _ in 0..12 {
        rt.wheel(PHONE.0 - 195.0, 400.0, 400.0);
        rt.frame(1.0 / 60.0);
    }
    until(&mut rt, home_settled);
    // yardd counts the new post unread, and the owner is not at the foot: the count goes up.
    fake.serve("/api/nav", nav_unread(1));
    arrives(&mut rt, &fake, &many);
    until(&mut rt, home_settled);
    assert_eq!(drawn_unread(&mut rt), Some(1));
}

#[test]
fn a_reply_in_the_standing_topic_adds_a_message_and_opens_no_thread() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    let mut rt = opened(&fake, PHONE);
    let mut after = THREE.to_vec();
    after.push((94, 9, "coordinator", "It merged."));
    fake.serve("/api/topics/90", standing(&after));
    // As the app's poll does on its 10 s tick: Home's nav and the page start together.
    rt.update(|st, _| {
        home::tick(st);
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

/// Message 91's thread inside standing topic 90 (D-998-1), with `replies` (id, minutes after the
/// root, sender, text) after the message.
fn dm_thread(replies: &[(u64, i64, &str, &str)]) -> String {
    let mut t: Value =
        serde_json::from_str(&standing(&[(91, 1, "coordinator", THREE[0].3)])).unwrap();
    let all = t["posts"].as_array_mut().unwrap();
    all.remove(0);
    let template = all[0].clone();
    for (id, after, sender, text) in replies {
        let mut p = template.clone();
        p["id"] = (*id).into();
        p["at"] = (T0 + after * MINUTE).into();
        p["sender"] = (*sender).into();
        p["text"] = (*text).into();
        p["reply_to"] = 91.into();
        all.push(p);
    }
    t["id"] = 91.into();
    t["title"] = THREE[0].3.into();
    t["replies"] = replies.len().into();
    t["direct_in"] = 90.into();
    t["direct_role"] = "coordinator".into();
    t.to_string()
}

/// The conversation once message 91 has a thread of `replies`: the standing read names each
/// reply's thread, and the Direct read gives the thread's counts.
fn threaded(fake: &Fake, replies: &[(u64, i64, &str, &str)]) {
    let mut posts = THREE.to_vec();
    posts.extend_from_slice(replies);
    let mut t: Value = serde_json::from_str(&standing(&posts)).unwrap();
    for p in t["posts"].as_array_mut().unwrap() {
        if replies.iter().any(|r| p["id"] == r.0) {
            p["thread"] = 91.into();
        }
    }
    fake.serve("/api/topics/90", t.to_string());
    use crate::client::Fetch as _;
    let mut page: Value = serde_json::from_str(
        &fake
            .get(&format!("{KEPT}/api/direct/coordinator"))
            .unwrap()
            .body,
    )
    .unwrap();
    let last = replies.last().unwrap();
    page["threads"] = json!([{
        "root": 91,
        "replies": replies.len(),
        "last_at": T0 + last.1 * MINUTE,
        "repliers": ["coordinator"],
        "unread": 0,
    }]);
    fake.serve("/api/direct/coordinator", page.to_string());
    fake.serve("/api/topics/91", dm_thread(replies));
}

fn thread_on_top(rt: &mut Runtime<State>, id: u64) {
    until(
        rt,
        |st| matches!(st.top(), Screen::Thread(t) if t.id == id && matches!(t.read, crate::ui::thread::Read::Ready(_))),
    );
    rt.frame(1.0 / 60.0);
}

/// Reply under message `id` from its post menu: a long press on the iPhone, a right click on the
/// Mac.
fn reply_under(rt: &mut Runtime<State>, id: u64, phone: bool) {
    let key = format!("body-{id}");
    if phone {
        let [x, y, w, h] = rect(rt, &key);
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
        frames(rt, 45);
        rt.touch(1, rune::TouchPhase::Ended, x, y, 0.8);
        frames(rt, 2);
    } else {
        right_click(rt, &format!("acts-{id}"));
    }
    assert!(
        has(rt, "menu-reply"),
        "no Reply in the menu of message {id}"
    );
    crate::ui_tests::tap(rt, "menu-reply");
}

/// D-998-1 on the Mac and the iPhone: Reply under a message opens its thread, a reply there makes
/// the message an entry with its fold at its own place in time, and the fold opens the thread.
#[test]
fn a_reply_to_a_direct_message_starts_its_thread_at_the_messages_place() {
    for size in [PHONE, WIDE] {
        let fake = Arc::new(Fake::console());
        serve(&fake, THREE);
        fake.serve("/api/topics/91", dm_thread(&[]));
        let mut rt = opened(&fake, size);
        reply_under(&mut rt, 91, size == PHONE);
        rt.frame(1.0 / 60.0);
        thread_on_top(&mut rt, 91);
        // The reply in the thread's box goes to the message's thread.
        let replies = [(94, 7, "owner", "Which ticket?")];
        fake.after_write(
            "POST /api/topics/91/reply",
            "/api/topics/91",
            dm_thread(&replies),
        );
        crate::ui_tests::tap(&mut rt, "reply");
        rt.frame(1.0 / 60.0);
        typed(&mut rt, "Which ticket?");
        send_reply(&mut rt, size == PHONE);
        until(&mut rt, |_| {
            fake.written()
                .iter()
                .any(|(_, url, _)| url == &format!("{KEPT}/api/topics/91/reply"))
        });
        // A reply in a Direct thread is to its role (t-1147).
        let sent: Vec<Value> = fake
            .written()
            .into_iter()
            .filter(|(_, url, _)| url == &format!("{KEPT}/api/topics/91/reply"))
            .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
            .collect();
        assert_eq!(
            sent[0]["to"],
            json!("coordinator"),
            "{size:?}: a Direct reply names its role"
        );
        threaded(&fake, &replies);
        rt.update(|st, _| crate::ui::back(st));
        until(&mut rt, |st| matches!(st.top(), Screen::Channel(_)));
        rt.update(|st, _| {
            tick(st);
        });
        until(&mut rt, |st| {
            st.screens.iter().any(
                |(_, s)| matches!(s, Screen::Channel(c) if c.threads.iter().any(|t| t.root == 91)),
            )
        });
        rt.frame(1.0 / 60.0);
        assert!(
            has(&rt, "entry-91") && has(&rt, "replies-91"),
            "{size:?}: the fold"
        );
        assert!(
            !has(&rt, "message-91"),
            "{size:?}: drawn once, as its entry"
        );
        assert!(
            !has(&rt, "message-94"),
            "{size:?}: the reply is in the thread, not the conversation"
        );
        // Still in time order: the message keeps its place, though its reply is newer than 92.
        assert!(top(&rt, "entry-91") < top(&rt, "message-92"), "{size:?}");
        assert!(top(&rt, "message-92") < top(&rt, "entry-95"), "{size:?}");
        assert!(top(&rt, "entry-95") < top(&rt, "message-93"), "{size:?}");
        crate::ui_tests::tap(&mut rt, "replies-91");
        rt.frame(1.0 / 60.0);
        thread_on_top(&mut rt, 91);
        assert!(
            has(&rt, "thread-move"),
            "{size:?}: a Direct thread can be moved"
        );
        // A later reply, through the fold, goes to the same thread and shows in it.
        let both = [
            (94, 7, "owner", "Which ticket?"),
            (98, 9, "owner", "The second one."),
        ];
        fake.after_write(
            "POST /api/topics/91/reply",
            "/api/topics/91",
            dm_thread(&both),
        );
        crate::ui_tests::tap(&mut rt, "reply");
        rt.frame(1.0 / 60.0);
        typed(&mut rt, "The second one.");
        send_reply(&mut rt, size == PHONE);
        let url = format!("{KEPT}/api/topics/91/reply");
        until(&mut rt, |_| {
            fake.written().iter().filter(|(_, u, _)| u == &url).count() == 2
        });
        let sent: Vec<Value> = fake
            .written()
            .iter()
            .filter(|(_, u, _)| u == &url)
            .map(|(_, _, body)| serde_json::from_slice(body).unwrap())
            .collect();
        assert_eq!(sent[1]["text"], "The second one.", "{size:?}: {sent:?}");
        until(&mut rt, |st| {
            matches!(st.top(), Screen::Thread(t) if matches!(&t.read,
                crate::ui::thread::Read::Ready(th) if th.posts.iter().any(|p| p.id == 98)))
        });
    }
}

/// A message that has a thread keeps its Markdown and links, as it had them alone (D-998-1).
#[test]
fn a_direct_message_with_a_thread_keeps_its_markdown_and_its_links() {
    for size in [PHONE, WIDE] {
        let fake = Arc::new(Fake::console());
        serve(&fake, THREE);
        threaded(&fake, &[(94, 7, "owner", "Which ticket?")]);
        use crate::client::Fetch as _;
        let mut t: Value =
            serde_json::from_str(&fake.get(&format!("{KEPT}/api/topics/90")).unwrap().body)
                .unwrap();
        for p in t["posts"].as_array_mut().unwrap() {
            if p["id"] == 91 {
                p["text"] = "**urgent**: see t-844".into();
            }
        }
        fake.serve("/api/topics/90", t.to_string());
        let mut rt = opened(&fake, size);
        assert!(
            has(&rt, "entry-91") && has(&rt, "replies-91"),
            "{size:?}: the fold"
        );
        let texts = crate::ui_tests::texts(&rt);
        assert!(
            texts.iter().all(|t| !t.contains("**urgent**")),
            "{size:?}: {texts:?}"
        );
        let start = std::time::Instant::now();
        while rt.accessibility_action_by_role("link", "t-844", Action::Click, None) != Ok(true) {
            assert!(start.elapsed().as_secs() < 10, "{size:?}: no link t-844");
            rt.frame(1.0 / 60.0);
        }
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Ticket(t) if t.id == "t-844"),
        );
    }
}

/// A message whose own post names a ticket says which, alone and with a thread, and the line opens
/// the ticket and not the thread (app.md, The ticket a thread is about).
#[test]
fn each_of_the_owners_direct_messages_has_its_own_tick_with_a_thread_or_without() {
    use crate::client::Fetch as _;
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    threaded(&fake, &[(94, 8, "coordinator", "Under the first.")]);
    let read = fake.get(&format!("{KEPT}/api/topics/90")).unwrap().body;
    let mut standing: Value = serde_json::from_str(&read).unwrap();
    for p in standing["posts"].as_array_mut().unwrap() {
        if p["id"] == 91 || p["id"] == 92 {
            let by_all = p["id"] == 91;
            p["sender"] = "owner".into();
            p["picked_up_by_all"] = by_all.into();
            p["picked_up"] = match by_all {
                true => json!([{"role": "coordinator", "at": T0}]),
                false => json!([]),
            };
        }
    }
    fake.serve("/api/topics/90", standing.to_string());
    let rt = opened(&fake, PHONE);
    let label = |key: &str| {
        crate::ui_tests::on_screen(&rt)
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .and_then(|e| e.label)
    };
    assert!(has(&rt, "replies-91"), "message 91 has its thread");
    assert!(label("tick-91").is_some_and(|l| l.starts_with("Picked up by ")));
    assert_eq!(label("tick-92").as_deref(), Some("Sent"));
    assert!(!has(&rt, "tick-93"), "a role's message carries none");
}

#[test]
fn a_direct_message_names_its_ticket_and_the_line_opens_it() {
    const LINE: &str = "About t-844: Panes keep their names";
    for size in [PHONE, WIDE] {
        for fold in [false, true] {
            let fake = Arc::new(Fake::console());
            serve(&fake, THREE);
            if fold {
                threaded(&fake, &[(94, 7, "owner", "Which ticket?")]);
            }
            use crate::client::Fetch as _;
            let mut t: Value =
                serde_json::from_str(&fake.get(&format!("{KEPT}/api/topics/90")).unwrap().body)
                    .unwrap();
            for p in t["posts"].as_array_mut().unwrap() {
                if p["id"] == 91 {
                    p["ticket"] = "t-844".into();
                    p["ticket_title"] = "Panes keep their names".into();
                }
            }
            fake.serve("/api/topics/90", t.to_string());
            let mut rt = opened(&fake, size);
            assert_eq!(has(&rt, "replies-91"), fold, "{size:?}: the fold");
            let texts = crate::ui_tests::texts(&rt);
            assert!(
                texts.iter().any(|t| t == LINE),
                "{size:?}, fold {fold}: {texts:?}"
            );
            assert!(
                !has(&rt, "about-92") && !has(&rt, "about-93"),
                "{size:?}, fold {fold}"
            );
            crate::ui_tests::tap(&mut rt, "about-91");
            until(
                &mut rt,
                |st| matches!(st.top(), Screen::Ticket(t) if t.id == "t-844"),
            );
            assert!(
                read(&mut rt, |st| !st
                    .screens
                    .iter()
                    .any(|(_, s)| matches!(s, Screen::Thread(_)))),
                "{size:?}, fold {fold}: the thread opened as well"
            );
        }
    }
}

/// Unread in a Direct conversation is per message thread: the pill counts the threads, its step
/// goes to the oldest root without asking for older pages, and reading one takes one off.
#[test]
fn unread_message_threads_are_counted_stepped_to_and_read_one_by_one() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    threaded(&fake, &[(94, 7, "owner", "Which ticket?")]);
    use crate::client::Fetch as _;
    let mut page: Value = serde_json::from_str(
        &fake
            .get(&format!("{KEPT}/api/direct/coordinator"))
            .unwrap()
            .body,
    )
    .unwrap();
    let thread = |root: i64, last: i64| {
        json!({"root": root, "replies": 1, "last_at": T0 + last * MINUTE,
            "repliers": ["coordinator"], "unread": 1})
    };
    // The split thread of the fixture is read: only the two message threads are unread.
    for t in page["topics"].as_array_mut().unwrap() {
        t["unread"] = false.into();
    }
    page["threads"] = json!([thread(91, 8), thread(93, 9)]);
    page["unread"] = json!({"count": 2, "oldest": 91});
    // An older page exists, as it does for a long conversation.
    page["next_before"] = 1.into();
    fake.serve("/api/direct/coordinator", page.to_string());
    let mut rt = opened(&fake, WIDE);
    assert_eq!(channel(&mut rt, |c| c.unseen()), vec![91, 93]);
    assert!(
        crate::ui_tests::texts(&rt)
            .iter()
            .any(|t| t == "2 unread threads"),
        "{:?}",
        crate::ui_tests::texts(&rt)
    );
    crate::ui::icons::assert_up_arrow(&mut rt, "new-replies");
    crate::ui_tests::tap(&mut rt, "new-replies");
    rt.frame(1.0 / 60.0);
    let seek = channel(&mut rt, |c| c.seek);
    assert_eq!(
        seek, None,
        "the oldest unread thread is loaded: no older page is asked for"
    );
    // Reading the first takes it from the list and the count.
    rt.update(|st, _| super::super::unread::read_one(st, 91));
    assert_eq!(channel(&mut rt, |c| c.unseen()), vec![93]);
    assert_eq!(channel(&mut rt, |c| c.unread()), 1);
}

/// D-1595-1: `threads[]` names no subscribers, so a message's reply line draws the owner and the
/// thread's repliers, and the owner alone when only the owner replied.
#[test]
fn a_direct_reply_line_draws_the_owners_mark_and_the_repliers_in_name_order() {
    for repliers in [json!([]), json!(["coordinator"])] {
        let fake = Arc::new(Fake::console());
        serve(&fake, THREE);
        threaded(&fake, &[(94, 7, "owner", "Which ticket?")]);
        use crate::client::Fetch as _;
        let mut page: Value = serde_json::from_str(
            &fake
                .get(&format!("{KEPT}/api/direct/coordinator"))
                .unwrap()
                .body,
        )
        .unwrap();
        page["threads"][0]["repliers"] = repliers.clone();
        fake.serve("/api/direct/coordinator", page.to_string());
        let rt = opened(&fake, PHONE);
        let line = rect(&rt, "replies-91");
        // The reply line's marks, left to right.
        let mut marks: Vec<(f32, String)> = crate::ui_tests::on_screen(&rt)
            .into_iter()
            .filter(|e| e.rect[1] >= line[1] && e.rect[1] < line[1] + line[3])
            .filter_map(|e| {
                e.key
                    .filter(|k| k.starts_with("mark-"))
                    .map(|k| (e.rect[0], k))
            })
            .collect();
        marks.sort_by(|a, b| a.0.total_cmp(&b.0));
        let marks: Vec<String> = marks.into_iter().map(|(_, k)| k).collect();
        // "Coordinator" comes before "You".
        let want: &[&str] = match repliers.as_array().unwrap().is_empty() {
            true => &["mark-owner"],
            false => &["mark-coordinator", "mark-owner"],
        };
        assert_eq!(marks, want);
    }
}

/// Move in a Direct thread's bar places it, as `yard topic place` does.
#[test]
fn move_in_a_direct_threads_bar_places_it_in_general() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    fake.serve(
        "/api/topics/91",
        dm_thread(&[(94, 7, "owner", "Which ticket?")]),
    );
    let mut rt = opened(&fake, WIDE);
    reply_under(&mut rt, 91, false);
    rt.frame(1.0 / 60.0);
    thread_on_top(&mut rt, 91);
    crate::ui_tests::tap(&mut rt, "thread-move");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "thread-move-0"), "General is offered");
    crate::ui_tests::tap(&mut rt, "thread-move-0");
    let url = format!("{KEPT}/api/topics/91/place");
    until(&mut rt, |_| {
        fake.written().iter().any(|(_, u, _)| u == &url)
    });
    let sent: Vec<Value> = fake
        .written()
        .into_iter()
        .filter(|(_, u, _)| u == &url)
        .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
        .collect();
    assert_eq!(sent, [json!({"general": true})]);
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
    assert!(
        has(&rt, "post-menu-reactions"),
        "no reaction row after a long press on message 91"
    );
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

/// t-1007, D-998-1: a swipe right across a message's text replies, as on a post in a channel: it
/// opens the thread rooted at the message, and the role's box is left as it was.
#[test]
fn on_the_iphone_a_swipe_right_on_a_direct_message_opens_its_thread() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    fake.serve("/api/topics/91", dm_thread(&[]));
    let mut rt = opened(&fake, PHONE);
    let [x, y, _, h] = rect(&rt, "body-91");
    let (x, y) = (x + 10.0, y + (h / 2.0).min(20.0));
    rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
    for i in 1..=15 {
        rt.touch(
            1,
            rune::TouchPhase::Moved,
            x + 20.0 * i as f32,
            y,
            0.02 * i as f64,
        );
        rt.frame(1.0 / 60.0);
    }
    rt.touch(1, rune::TouchPhase::Ended, x + 300.0, y, 0.3);
    frames(&mut rt, 30);
    thread_on_top(&mut rt, 91);
    assert_eq!(box_text(&mut rt), "");
    // t-1017: the thread's box is focused and empty; nothing of the message is pasted into it.
    frames(&mut rt, 2);
    let focused = rt
        .elements()
        .into_iter()
        .find(|e| e.focused)
        .map(|e| e.path);
    assert!(
        focused.as_deref().is_some_and(|p| p.contains("reply")),
        "focus is on {focused:?}"
    );
    let draft = read(&mut rt, |st| match st.top() {
        Screen::Thread(t) => t.draft.text.clone(),
        _ => "not a thread".into(),
    });
    assert_eq!(draft, "");
}

/// A finger on message 91: from its text's left, `moves` steps of (`dx`, `dy`) points, each
/// `dt` seconds apart, then lifted where the last step left it, with a frame after each. The
/// haptics heard before the finger lifted, those heard in all, and whether thread 91 opened.
fn swipe(rt: &mut Runtime<State>, moves: usize, step: (f32, f32), dt: f64) -> (usize, usize, bool) {
    let [x, y, _, h] = rect(rt, "body-91");
    let (x, y) = (x + 10.0, y + (h / 2.0).min(20.0));
    drop(rt.take_haptics());
    rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
    rt.frame(1.0 / 60.0);
    let mut at = (x, y);
    for i in 1..=moves {
        at = (x + step.0 * i as f32, y + step.1 * i as f32);
        rt.touch(1, rune::TouchPhase::Moved, at.0, at.1, dt * i as f64);
        rt.frame(1.0 / 60.0);
    }
    let held = rt.take_haptics().len();
    rt.touch(1, rune::TouchPhase::Ended, at.0, at.1, dt * moves as f64);
    frames(rt, 20);
    let haptics = held + rt.take_haptics().len();
    let opened = read(rt, |st| matches!(st.top(), Screen::Thread(t) if t.id == 91));
    (held, haptics, opened)
}

/// t-1017 (D-1017-1): a slow swipe right replies from 64 points of travel, with the haptic at
/// that point, and not short of it, whatever the row's width.
#[test]
fn on_the_iphone_a_slow_swipe_replies_from_64_points() {
    use crate::ui::post_actions::SWIPE_COMMIT;
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    fake.serve("/api/topics/91", dm_thread(&[]));
    let mut rt = opened(&fake, PHONE);
    assert_eq!(SWIPE_COMMIT, 64.0);
    // 4 points short of it, in 12 steps over a second and a fifth: about 50 points a second.
    let short = (SWIPE_COMMIT - 4.0) / 12.0;
    assert_eq!(
        swipe(&mut rt, 12, (short, 0.0), 0.1),
        (0, 0, false),
        "replied short of the point"
    );
    // 1 point past it, as slowly: one haptic and the thread.
    let past = (SWIPE_COMMIT + 1.0) / 13.0;
    assert_eq!(
        swipe(&mut rt, 13, (past, 0.0), 0.1),
        (1, 1, true),
        "no reply past the point"
    );
}

/// t-1017 (D-1017-1): a quick flick of 20 points replies; a flick under 16 points, a swipe left
/// and a mostly vertical drag do not.
#[test]
fn on_the_iphone_a_short_quick_flick_replies() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    fake.serve("/api/topics/91", dm_thread(&[]));
    let mut rt = opened(&fake, PHONE);
    // 12 points in 10 milliseconds: quick, but too short.
    assert_eq!(
        swipe(&mut rt, 2, (6.0, 0.0), 0.005),
        (0, 0, false),
        "a 12-point flick replied"
    );
    // Left, quick and long.
    assert_eq!(
        swipe(&mut rt, 4, (-20.0, 0.0), 0.01),
        (0, 0, false),
        "a swipe left replied"
    );
    // Down and a little right: a scroll, never a reply.
    assert_eq!(
        swipe(&mut rt, 4, (10.0, 30.0), 0.01),
        (0, 0, false),
        "a vertical drag replied"
    );
    // A two-step flick catches the vertical coast, without enough speed history to reply.
    assert_eq!(
        swipe(&mut rt, 2, (10.0, 0.0), 0.01),
        (0, 0, false),
        "a two-step flick on a coasting list replied"
    );
    // Wait a bounded time for the message's offset to stop changing, not a fixed delay.
    let mut stable = 0;
    let mut offset = rect(&rt, "body-91")[1];
    for _ in 0..600 {
        frames(&mut rt, 1);
        let next = rect(&rt, "body-91")[1];
        stable = if next == offset { stable + 1 } else { 0 };
        offset = next;
        if stable == 10 {
            break;
        }
    }
    assert_eq!(stable, 10, "the list never came to rest");
    // 20 points in 20 milliseconds: 1,000 points a second, with the list at rest.
    assert_eq!(
        swipe(&mut rt, 2, (10.0, 0.0), 0.01),
        (0, 1, true),
        "a 20-point flick did not reply"
    );
    // Each probe starts a fresh vertical coast; neither inherits the reply above.
    // Both a slow swipe past 64 points and an eight-step 20-point flick stop it, without reply.
    for (moves, step, dt) in [(13, (5.0, 0.0), 0.1), (8, (2.5, 0.0), 0.0025)] {
        let mut rt = opened(&fake, PHONE);
        assert_eq!(swipe(&mut rt, 4, (10.0, 30.0), 0.01), (0, 0, false));
        let result = swipe(&mut rt, moves, step, dt);
        assert_eq!(
            result,
            (0, 0, false),
            "coasting gesture: {moves} steps of {step:?}"
        );
    }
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
    crate::ui_tests::tap(&mut rt, "menu-react-thumbs up");
    frames(&mut rt, 2);
    assert_eq!(
        wrote(&mut rt, &fake, "/api/posts/91/reactions"),
        json!({"emoji": "👍"})
    );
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

/// Entry quotes open the right thread on both layouts, preserving a kept draft or edit.
#[test]
fn entry_quote_restores_the_thread_before_changing_its_box() {
    use crate::ui::post_actions::{self, At};
    for size in [PHONE, WIDE] {
        for (replies, editing) in [(0, false), (2, false), (2, true)] {
            let fake = Arc::new(Fake::console());
            let mut rt = super::super::tests::opened(&fake, size, "channel-identities");
            rt.update(move |st, tx| {
                let c = super::super::find(st).unwrap();
                c.rows.iter_mut().find(|r| r.id == 80).unwrap().replies = replies;
                st.put(&format!("draft:thread:{KEPT}:80"), "kept draft");
                if editing {
                    st.put(
                        &format!("edit:thread:{KEPT}:80"),
                        &json!({
                            "post":80,"at":1,"original":"original","text":"unfinished edit",
                            "files":false,"sent":null,"problem":null
                        }),
                    );
                }
                st.acts.selected = Some((
                    At {
                        thread: 80,
                        post: 80,
                        entry: true,
                        root: true,
                        direct: false,
                    },
                    "selected".into(),
                ));
                post_actions::quote_selected(st, tx);
            });
            rt.frame(1.0 / 60.0);
            let (draft, quoting, active) = read(&mut rt, |st| {
                let t = st
                    .screens
                    .iter()
                    .find_map(|(_, s)| match s {
                        Screen::Thread(t) if t.id == 80 => Some(t),
                        _ => None,
                    })
                    .expect("entry's thread did not open");
                (t.draft.text.clone(), t.quoting, t.editing())
            });
            if editing {
                assert!(active);
                assert_eq!(draft, "unfinished edit");
                assert!(
                    texts(&rt)
                        .iter()
                        .any(|s| s.contains("Finish or cancel your edit first"))
                );
            } else {
                assert_eq!(draft, "kept draft\n\n> selected\n\n");
                assert_eq!(quoting, Some(80));
            }
        }
    }
}

/// Selecting an entry's visible text and pressing its floating Quote reaches its reply box.
#[test]
fn channel_entry_floating_quote_opens_its_thread() {
    for size in [PHONE, WIDE] {
        let fake = Arc::new(Fake::console());
        let mut rt = super::super::tests::opened(&fake, size, "channel-identities");
        rt.update(|_, tx| tx.select_all_text("body-80"));
        frames(&mut rt, 2);
        assert!(has(&rt, "quote-80"), "no Quote on {size:?}");
        tap(&mut rt, "quote-80");
        frames(&mut rt, 2);
        assert!(thread_draft(&mut rt, 80).starts_with("> "));
    }
}

/// A quote into a thread already beside the channel keeps its live draft; a vanished entry does nothing.
#[test]
fn entry_quote_reuses_the_open_thread_and_ignores_a_missing_post() {
    use crate::ui::post_actions::{self, At};
    let fake = Arc::new(Fake::console());
    let mut rt = super::super::tests::opened(&fake, WIDE, "channel-identities");
    tap(&mut rt, "replies-80");
    rt.frame(1.0 / 60.0);
    rt.update(|st, tx| {
        let t = crate::ui::thread::find(st, 80).unwrap();
        t.draft.text = "live draft".into();
        let at = At {
            thread: 80,
            post: 80,
            entry: true,
            root: true,
            direct: false,
        };
        st.acts.selected = Some((at, "words".into()));
        post_actions::quote_selected(st, tx);
    });
    assert_eq!(thread_draft(&mut rt, 80), "live draft\n\n> words\n\n");
    rt.update(|st, tx| {
        let at = At {
            thread: 999999,
            post: 999999,
            entry: true,
            root: true,
            direct: false,
        };
        st.acts.selected = Some((at, "missing".into()));
        post_actions::quote_selected(st, tx);
    });
    assert_eq!(thread_draft(&mut rt, 80), "live draft\n\n> words\n\n");
    assert!(!read(&mut rt, |st| st
        .screens
        .iter()
        .any(|(_, s)| matches!(s, Screen::Thread(t) if t.id == 999999))));
}

/// Quoting a Direct message opens its thread instead of writing into the role's box.
#[test]
fn quoting_a_direct_message_opens_its_thread() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    let mut rt = opened(&fake, WIDE);
    rt.update(|_, tx| tx.select_all_text("body-91"));
    frames(&mut rt, 2);
    right_click(&mut rt, "acts-91");
    tap(&mut rt, "menu-quote");
    frames(&mut rt, 2);
    assert!(
        read(&mut rt, |st| st
            .screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Thread(t) if t.id == 91))),
        "Quote did not open the message's thread"
    );
}

fn thread_draft(rt: &mut Runtime<State>, id: u64) -> String {
    read(rt, move |st| {
        st.screens
            .iter()
            .find_map(|(_, s)| match s {
                Screen::Thread(t) if t.id == id => Some(t.draft.text.clone()),
                _ => None,
            })
            .expect("thread not open")
    })
}

/// t-1007: quoting a Direct message writes in its thread, not the role's box.
#[test]
fn on_the_mac_quote_on_text_in_a_direct_message_goes_into_the_thread() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    fake.serve("/api/topics/91", dm_thread(&[]));
    let mut rt = opened(&fake, WIDE);
    tap(&mut rt, "compose-text");
    typed(&mut rt, "role draft");
    rt.update(|_, tx| tx.select_all_text("body-91"));
    frames(&mut rt, 2);
    assert!(has(&rt, "quote-91"), "no Quote beside the selection");
    right_click(&mut rt, "acts-91");
    tap(&mut rt, "menu-quote");
    frames(&mut rt, 2);
    thread_on_top(&mut rt, 91);
    assert_eq!(box_text(&mut rt), "role draft");
    assert_eq!(
        thread_draft(&mut rt, 91),
        "> About two hours. The ticket is ready and ninth in line.\n\n"
    );
    send_reply(&mut rt, false);
    let sent = wrote(&mut rt, &fake, "/api/topics/91/reply");
    assert_eq!(sent["reply_to"], 91);
}

/// Long press on message 91 until the sheet is open.
fn long_press(rt: &mut Runtime<State>, key: &str) {
    let [x, y, w, h] = rect(rt, key);
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
    frames(rt, 45);
    rt.touch(1, rune::TouchPhase::Ended, x, y, 0.8);
    frames(rt, 2);
}

/// t-1007 (D-1007-1): on the iPhone a message's text is not selectable in the conversation, so
/// selecting it cannot take the press from the row.
#[test]
fn on_the_iphone_a_direct_messages_text_is_not_selectable_until_select_text() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    let mut rt = opened(&fake, PHONE);
    rt.update(|_, tx| tx.select_all_text("body-91"));
    frames(&mut rt, 2);
    assert!(!has(&rt, "quote-91"), "the body took a selection");
}

/// t-1709: a table in a Direct message wraps to the screen's width, and so does the same table
/// shown to select.
#[test]
fn on_the_iphone_a_direct_messages_table_wraps_in_the_row_and_in_select_text() {
    let sentence = "The deploy waits for the owner to approve the change before it starts.";
    let table = format!("| Step | What happens |\n|---|---|\n| Wait | {sentence} |");
    let fake = Arc::new(Fake::console());
    serve(&fake, &[(91, 1, "owner", table.as_str())]);
    let mut rt = opened(&fake, PHONE);
    // Every drawing of the sentence on screen wraps inside the window.
    let wrapped = |rt: &Runtime<State>| {
        let all = rt.elements();
        let of = |words: &str| {
            all.iter()
                .rev()
                .find(|e| e.text.as_deref() == Some(words))
                .map(|e| e.rect)
                .unwrap_or_else(|| panic!("no {words:?}"))
        };
        let ([x, _, w, h], [_, _, _, line]) = (of(sentence), of("Wait"));
        assert!(
            x >= 0.0 && x + w <= PHONE.0 && h > line * 1.5,
            "{w} by {h} at {x}"
        );
    };
    wrapped(&rt);
    long_press(&mut rt, "body-91");
    tap(&mut rt, "menu-select");
    frames(&mut rt, 3);
    assert!(has(&rt, "select-body-91"), "no selectable text shown");
    wrapped(&rt);
}

/// t-1007 (D-1007-1): the sheet's Select text shows the text selectable with Quote below the
/// selection; Quote closes the dialog and opens the message's thread.
#[test]
fn on_the_iphone_select_text_in_the_sheet_offers_quote_and_opens_the_thread() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    fake.serve("/api/topics/91", dm_thread(&[]));
    let mut rt = opened(&fake, PHONE);
    long_press(&mut rt, "body-91");
    assert!(
        has(&rt, "menu-copy") && has(&rt, "menu-select"),
        "no Copy text and Select text rows"
    );
    crate::ui_tests::tap(&mut rt, "menu-select");
    frames(&mut rt, 3);
    assert!(has(&rt, "select-body-91"), "no selectable text shown");
    assert!(!has(&rt, "post-menu-reactions"), "the sheet stays open");
    rt.update(|_, tx| tx.select_all_text("select-body-91"));
    frames(&mut rt, 2);
    assert!(has(&rt, "quote-91"), "no Quote below the selection");
    crate::ui_tests::tap(&mut rt, "quote-91");
    frames(&mut rt, 3);
    thread_on_top(&mut rt, 91);
    assert_eq!(
        thread_draft(&mut rt, 91),
        "> About two hours. The ticket is ready and ninth in line.\n\n"
    );
    assert_eq!(box_text(&mut rt), "");
    assert!(
        !has(&rt, "select-body-91"),
        "still in Select text after Quote"
    );
}

/// t-1707: a long message scrolls inside Select text, which stays inside the safe area.
#[test]
fn on_the_iphone_select_text_of_a_long_message_scrolls_inside_the_safe_area() {
    let fake = Arc::new(Fake::console());
    let long = "One more line of the answer.\n\n".repeat(60);
    serve(&fake, &[(91, 1, "coordinator", &long)]);
    let mut rt = opened(&fake, PHONE);
    let safe = [59.0, 0.0, 34.0, 0.0];
    rt.set_safe_area(safe);
    frames(&mut rt, 2);
    // The message is taller than the screen: press it where it shows.
    let [x, y, w, h] = crate::ui_tests::element(&rt, "body-91").unwrap().visible;
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
    frames(&mut rt, 45);
    rt.touch(1, rune::TouchPhase::Ended, x, y, 0.8);
    frames(&mut rt, 2);
    crate::ui_tests::tap(&mut rt, "menu-select");
    frames(&mut rt, 3);
    let [_, top, _, height] = rect(&rt, "select-text-dialog");
    assert!(
        top >= safe[0] && top + height <= PHONE.1 - safe[2],
        "the dialog at {top}, {height} tall, leaves the safe area"
    );
    let [x, y, w, h] = rect(&rt, "select-scroll");
    assert!(y + h <= top + height, "the text runs past the dialog");
    let before = rect(&rt, "select-body-91")[1];
    let (x, y) = (x + w / 2.0, y + h - 20.0);
    rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
    for n in 1..=8 {
        let at = y - 30.0 * n as f32;
        rt.touch(1, rune::TouchPhase::Moved, x, at, 0.05 * f64::from(n));
    }
    rt.touch(1, rune::TouchPhase::Ended, x, y - 240.0, 0.5);
    rt.settle_all();
    frames(&mut rt, 2);
    assert!(
        rect(&rt, "select-body-91")[1] < before,
        "the text did not scroll"
    );
    let done = rect(&rt, "select-done");
    assert!(done[1] >= top && done[1] + done[3] <= top + height);
    rt.update(|_, tx| tx.select_all_text("select-body-91"));
    frames(&mut rt, 2);
    // Quote comes under the text: it and Done both show whole, inside the dialog.
    let [_, top, _, height] = rect(&rt, "select-text-dialog");
    assert!(top >= safe[0] && top + height <= PHONE.1 - safe[2]);
    for key in ["select-done", "quote-91"] {
        let e = crate::ui_tests::element(&rt, key).unwrap_or_else(|| panic!("no {key}"));
        assert_eq!(e.visible, e.rect, "{key} is clipped");
        assert!(
            e.rect[1] >= top && e.rect[1] + e.rect[3] <= top + height,
            "{key} at {:?} runs past the dialog",
            e.rect
        );
    }
    crate::ui_tests::finger_tap(&mut rt, "quote-91");
    frames(&mut rt, 3);
    let quoted = thread_draft(&mut rt, 91);
    // A long quote is cut short, so only its start is checked.
    assert!(
        quoted.starts_with("> One more line of the answer.\n"),
        "{quoted:?}"
    );
    assert!(
        !has(&rt, "select-body-91"),
        "still in Select text after Quote"
    );
}

/// t-1007 (D-1007-1): Done leaves Select text, with no quote written.
#[test]
fn on_the_iphone_done_leaves_select_text() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    let mut rt = opened(&fake, PHONE);
    long_press(&mut rt, "body-91");
    crate::ui_tests::tap(&mut rt, "menu-select");
    frames(&mut rt, 3);
    rt.update(|_, tx| tx.select_all_text("select-body-91"));
    frames(&mut rt, 2);
    crate::ui_tests::tap(&mut rt, "select-done");
    frames(&mut rt, 3);
    assert!(!has(&rt, "select-body-91") && !has(&rt, "quote-91"));
    assert!(has(&rt, "body-91"), "the conversation is not back");
    assert_eq!(box_text(&mut rt), "");
}

/// D-943-1: a channel's unsure send saved by the old pin reads as `Unsure` after the move.
#[test]
fn old_unsure_send_reads() {
    let prefs = crate::prefs::tests::old_prefs("channel-unsure");
    let u = crate::prefs::get::<super::super::Unsure>(&prefs, "unsure:draft:work:eval")
        .expect("the kept send reads");
    assert_eq!(
        (u.text.as_str(), u.files.clone(), u.since),
        ("Sent once", vec![101], 1765900000)
    );
}

#[test]
fn opening_at_a_message_scrolls_the_conversation_to_it_not_to_its_foot() {
    // Forty messages overflow the phone: opened plain, the conversation sits at its foot and the
    // first message is off screen; opened at a message, that message is on screen (t-1169).
    let long: Vec<(u64, i64, &str, &str)> = (0..40u64)
        .map(|n| {
            (
                200 + n,
                1 + n as i64,
                "coordinator",
                "A line of the conversation.",
            )
        })
        .collect();
    let on_screen = |rt: &Runtime<State>, id: u64| {
        let key = format!("message-{id}");
        has(rt, &key) && {
            let [_, y, _, h] = rect(rt, &key);
            y >= 0.0 && y + h <= PHONE.1
        }
    };
    let fake = Arc::new(Fake::console());
    serve(&fake, &long);
    let mut rt = opened(&fake, PHONE);
    assert!(!on_screen(&rt, 205), "plain opens at the foot");
    rt.update(|st, _| crate::ui::back(st));
    rt.frame(1.0 / 60.0);
    rt.update(|st, _| {
        super::super::open_at(st, super::super::Place::Role("coordinator".into()), 205);
    });
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if matches!(c.read, Read::Ready) && c.goto.is_none()),
    );
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert!(on_screen(&rt, 205), "{:?}", rect(&rt, "message-205"));
}

/// A Direct message with a picture (t-1519): its menu offers Remove file… for the picture pressed.
#[test]
fn on_the_mac_a_file_on_a_direct_message_offers_its_removal() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    let mut posts: Value = serde_json::from_str(&standing(THREE)).unwrap();
    posts["posts"][1]["files"] = json!([{
        "id": 21, "name": "wide.png", "kind": "png", "size": 3000, "width": 1600,
        "height": 800, "removed": false, "missing": false,
    }]);
    fake.serve("/api/topics/90", posts.to_string());
    let mut rt = opened(&fake, WIDE);
    right_click(&mut rt, "file-21");
    assert!(
        has(&rt, "menu-remove-file"),
        "a Direct message's picture offers removal"
    );
}

#[test]
fn a_role_renamed_while_its_page_is_open_renames_what_it_already_said() {
    let fake = Arc::new(Fake::console());
    let nav = |name: &str, design: &str| {
        let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        nav["roles"]["coordinator"]["name"] = json!(name);
        nav["roles"]["design"]["name"] = json!(design);
        nav.to_string()
    };
    fake.serve("/api/nav", nav("Lantern", "Night Owl"));
    serve(&fake, &[(91, 1, "coordinator", "Ask @design about it.")]);
    let mut rt = opened(&fake, PHONE);
    let said = |rt: &mut Runtime<State>, word: &str| {
        crate::ui_tests::texts(rt).iter().any(|t| t.contains(word))
    };
    until(&mut rt, home_settled);
    rt.frame(1.0 / 60.0);
    assert!(
        said(&mut rt, "Lantern") && said(&mut rt, "@Night Owl"),
        "{:?}",
        crate::ui_tests::texts(&rt)
    );
    fake.serve("/api/nav", nav("Beacon", "Heron"));
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    let seen = crate::ui_tests::texts(&rt);
    assert!(
        said(&mut rt, "Beacon") && said(&mut rt, "@Heron"),
        "{seen:?}"
    );
    assert!(
        !said(&mut rt, "Lantern") && !said(&mut rt, "Night Owl"),
        "{seen:?}"
    );
    // What is stored is the id, and nothing is written but that it was seen.
    let stored = read(&mut rt, |st| {
        st.screens.iter().find_map(|(_, s)| match s {
            Screen::Channel(c) => Some(
                c.messages
                    .iter()
                    .map(|p| p.text.clone())
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
    });
    assert_eq!(stored, Some(vec!["Ask @design about it.".to_owned()]));
    assert!(
        fake.written()
            .iter()
            .all(|(_, url, _)| url.ends_with("/seen"))
    );
}

/// A right press on the centre of `key`, then two frames for its menu.
fn secondary_at(rt: &mut Runtime<State>, key: &str) {
    let [x, y, w, h] = rect(rt, key);
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
}

/// Only the coordinator's Direct page is open, and a message's file was removed elsewhere: the
/// console's 404 for it shows the file as removed in the message, with no removal offered.
#[test]
fn a_direct_message_file_removed_elsewhere_shows_as_removed_with_only_the_page_open() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    let mut t: Value = serde_json::from_str(&standing(THREE)).unwrap();
    t["posts"][3]["files"] = json!([{"id": 8, "name": "plan.pdf", "kind": "pdf",
        "size": 182_044, "removed": false, "missing": false}]);
    fake.serve("/api/topics/90", t.to_string());
    let mut rt = opened(&fake, PHONE);
    secondary_at(&mut rt, "file-8");
    assert!(has(&rt, "menu-remove-file"));
    fake.answer_writes(
        404,
        r#"{"ok":false,"error":"missing","detail":"no file 8"}"#,
    );
    tap(&mut rt, "menu-remove-file");
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    tap(&mut rt, "file-remove-confirm");
    until(&mut rt, |_| {
        fake.written()
            .iter()
            .any(|(m, _, _)| matches!(m, crate::client::Method::Delete))
    });
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    secondary_at(&mut rt, "file-8");
    assert!(has(&rt, "menu-share"));
    assert!(
        !has(&rt, "menu-remove-file"),
        "the message shows the file as removed"
    );
}

#[test]
fn a_marked_message_with_no_new_reply_shows_the_unread_sign_and_no_number() {
    let fake = Arc::new(Fake::console());
    serve(&fake, THREE);
    let mut page: Value = serde_json::from_str(include_str!(
        "../../../../yard/console/fixtures/direct/coordinator.json"
    ))
    .unwrap();
    page["marked"] = json!([92]);
    fake.serve("/api/direct/coordinator", page.to_string());
    let mut rt = opened(&fake, PHONE);
    let sign = crate::ui_tests::element(&rt, "new-92").and_then(|e| e.accessible_name);
    assert_eq!(sign.as_deref(), Some("Unread"));
    assert!(
        !has(&rt, "replies-92") && !has(&rt, "new-91"),
        "one sign, and no line of replies"
    );
    // Reading on screen leaves it.
    rt.frame(2.0);
    assert!(has(&rt, "new-92"));
    assert!(
        !seen_writes(&fake).contains(&92),
        "{:?}",
        seen_writes(&fake)
    );
    compare(&mut rt, "direct-unread-mark");
}

#[test]
fn a_direct_folds_and_messages_menus_mark_unread_and_read() {
    let posts: Vec<_> = THREE
        .iter()
        .copied()
        .chain([
            (94, 8, "coordinator", "Done."),
            (96, 9, "coordinator", "One more."),
        ])
        .collect();
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        serve(&fake, &posts);
        let mut page: Value = serde_json::from_str(include_str!(
            "../../../../yard/console/fixtures/direct/coordinator.json"
        ))
        .unwrap();
        // 91 is marked with no reply, 92 marked with two new replies, 94 marked with no thread.
        let fold = |root: u64, replies: u32| {
            json!({"root": root, "replies": replies, "last_at": T0 + 20 * MINUTE,
                "repliers": [], "unread": replies, "marked": true})
        };
        page["marked"] = json!([91, 92, 94]);
        page["threads"] = json!([fold(91, 0), fold(92, 2)]);
        fake.serve("/api/direct/coordinator", page.to_string());
        let thread: Value =
            serde_json::from_str(&standing(&[(400, 9, "coordinator", "Last.")])).unwrap();
        fake.serve("/api/topics/92", thread.to_string());
        let mut rt = opened(&fake, size);
        frames(&mut rt, 30);
        let label = |rt: &Runtime<State>| {
            crate::ui_tests::element(rt, "replies-91").and_then(|e| e.accessible_name)
        };
        assert_eq!(
            label(&rt).as_deref(),
            Some("Open thread, Unread"),
            "a mark alone"
        );
        assert!(has(&rt, "replies-91"), "a marked thread has a bubble");
        assert!(has(&rt, "replies-92") && has(&rt, "new-92"));
        assert!(
            texts(&rt).contains(&"2 replies".to_owned()),
            "{:?}",
            texts(&rt)
        );

        let menu = |rt: &mut Runtime<State>, key: &str| {
            if size == PHONE {
                long_press(rt, key);
            } else {
                let [x, y, w, h] = rect(rt, key);
                rt.secondary_down(x + w / 2.0, y + h / 2.0);
                rt.secondary_up(x + w / 2.0, y + h / 2.0);
            }
            frames(rt, 30);
        };
        let sent = |what: &str| {
            let tail = format!("{KEPT}/api/topics/{what}");
            fake.written()
                .into_iter()
                .filter(|(_, url, _)| *url == tail)
                .map(|(_, _, body)| serde_json::from_slice::<Value>(&body).unwrap())
                .collect::<Vec<_>>()
        };
        // A message with no thread and no mark.
        menu(&mut rt, "message-96");
        assert!(
            has(&rt, "menu-unread") && !has(&rt, "menu-read"),
            "{:?}",
            texts(&rt)
        );
        if size == PHONE {
            compare(&mut rt, "direct-message-menu");
        }
        crate::ui_tests::tap(&mut rt, "menu-unread");
        until(&mut rt, |_| !sent("96/unread").is_empty());
        frames(&mut rt, 30);
        // A marked message with no thread is its own newest post.
        menu(&mut rt, "message-94");
        crate::ui_tests::tap(&mut rt, "menu-read");
        until(&mut rt, |_| !sent("94/seen").is_empty());
        assert_eq!(sent("94/seen"), [json!({"post": 94})]);
        frames(&mut rt, 30);
        // A fold's page says no newest post: the thread is read for it.
        menu(&mut rt, "acts-entry-92-row");
        assert!(
            has(&rt, "menu-read") && !has(&rt, "menu-unread"),
            "{:?}",
            texts(&rt)
        );
        crate::ui_tests::tap(&mut rt, "menu-read");
        until(&mut rt, |_| !sent("92/seen").is_empty());
        assert_eq!(sent("92/seen"), [json!({"post": 400})]);
    }
}

/// A Direct page's threads keep the large picture, both a split thread and a message with a
/// thread: only a channel's list draws thumbnails.
#[test]
fn both_kinds_of_thread_on_a_direct_page_keep_the_large_picture() {
    let fake = Arc::new(Fake::console());
    let replies: &[(u64, i64, &str, &str)] = &[(94, 7, "owner", "Which prompt?")];
    serve(&fake, THREE);
    threaded(&fake, replies);
    let file = |id: u64| {
        json!([{"id": id, "name": "a.png", "kind": "png", "size": 3059, "width": 600,
            "height": 800, "removed": false, "missing": false}])
    };
    use crate::client::Fetch as _;
    let body = |path: &str| fake.get(&format!("{KEPT}{path}")).unwrap().body;
    // Message 91, which has the thread, and split thread 95.
    let mut standing: Value = serde_json::from_str(&body("/api/topics/90")).unwrap();
    standing["posts"][1]["files"] = file(5);
    fake.serve("/api/topics/90", standing.to_string());
    let mut page: Value = serde_json::from_str(&body("/api/direct/coordinator")).unwrap();
    let split = page["topics"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|t| t["id"] == 95);
    split.expect("thread 95")["root_files"] = file(6);
    fake.serve("/api/direct/coordinator", page.to_string());
    let rt = opened(&fake, PHONE);
    for key in ["file-5", "file-6"] {
        let [_, _, w, h] = rect(&rt, key);
        assert!(w > 200.0 && (w / h - 0.75).abs() < 0.01, "{key}: {w}x{h}");
    }
}
