//! Each row of app.md's "Links in a post", pressed in a thread: where it opens.

use std::sync::Arc;

use rune::Runtime;
use rune::rune_a11y::Action;
use serde_json::json;

use crate::fixtures::Fake;
use crate::ui::channel::Place;
use crate::ui::{Screen, State, home};
use crate::ui_tests::{
    KEPT, MAC, PHONE, WIDE, compare, has, home_settled, kept, read, rect, runtime, texts, until,
};

const AT: i64 = 1_796_209_800_000;

/// A post of `sender` in a thread's JSON.
fn post(id: u64, sender: &str, text: &str) -> serde_json::Value {
    json!({"id": id, "at": AT + id as i64 * 60_000, "sender": sender, "kind": "reply", "text": text, "files": []})
}

/// Thread 700 in coordinator's place, whose one post says `text`, about a ticket in GitHub repo `acme/widgets`.
fn with_post(text: &str) -> Arc<Fake> {
    let fake = Arc::new(Fake::console());
    let p = post(1, "design", text);
    fake.serve(
        "/api/topics/700",
        json!({"id": 700, "title": "Links", "state": "open", "members": ["design"], "ticket": "t-38",
            "ticket_repo": "acme/widgets", "posts": [p]})
        .to_string(),
    );
    fake
}

/// Home read, with thread 700 opened over it and read.
fn opened(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(|st, _| super::super::open(st, KEPT.into(), 700, "Links".into()));
    until(&mut rt, |st| {
        top_thread(st).is_some_and(|t| !matches!(t.read, super::Read::Loading))
    });
    rt
}

fn top_thread(st: &State) -> Option<&super::Thread> {
    match st.top() {
        Screen::Thread(t) => Some(t),
        _ => None,
    }
}

/// Presses the link that reads `words`, as VoiceOver or a click would.
fn press(rt: &mut Runtime<State>, words: &str) {
    let start = std::time::Instant::now();
    while rt.accessibility_action_by_role("link", words, Action::Click, None) != Ok(true) {
        assert!(
            start.elapsed().as_secs() < 10,
            "no link {words:?} in {:?}",
            texts(rt)
        );
        rt.frame(1.0 / 60.0);
    }
    rt.frame(1.0 / 60.0);
}

fn is_link(rt: &mut Runtime<State>, words: &str) -> bool {
    rt.accessibility_action_by_role("link", words, Action::Click, None) == Ok(true)
}

/// Waits for `done`, a frame at a time, for up to 10 seconds.
fn wait(rt: &mut Runtime<State>, done: impl Fn(&State) -> bool) {
    until(rt, |st| done(st));
}

fn reads_of(fake: &Fake, path: &str) -> usize {
    fake.asked().iter().filter(|a| a.ends_with(path)).count()
}

#[test]
fn a_post_number_opens_the_thread_holding_it_in_another_place_scrolled_to_it_and_marked() {
    // 4469 is a reply in t-350's thread, in another place: the console answers its number with
    // that thread, and the thread opens, not a thread numbered 4469.
    let fake = with_post("Answered in #4469.");
    let posts: Vec<_> = (4400..=4470)
        .map(|i| post(i, "coordinator", &format!("Post {i}")))
        .collect();
    let root = json!({"id": 350, "title": "t-350", "state": "open", "members": ["coordinator"], "posts": posts})
        .to_string();
    fake.serve("/api/topics/4469", root.clone());
    fake.serve("/api/topics/350", root);
    let mut rt = opened(&fake, PHONE);
    press(&mut rt, "#4469");
    wait(&mut rt, |st| {
        top_thread(st).is_some_and(|t| t.id == 350 && t.lit.is_some())
    });
    assert_eq!(
        read(&mut rt, |st| top_thread(st)
            .and_then(|t| t.lit)
            .map(|l| l.0)),
        Some(4469)
    );
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let [_, y, _, h] = rect(&rt, "post-4469");
    let [_, top, _, height] = rect(&rt, "thread-posts");
    assert!(
        y >= top && y + h <= top + height,
        "post 4469 is in the window: {y} in {top}..{}",
        top + height
    );
    // The mark goes after 2 seconds.
    for _ in 0..150 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        read(&mut rt, |st| top_thread(st).map(|t| t.lit)),
        Some(None)
    );
}

#[test]
fn a_post_number_in_the_thread_drawn_goes_to_it_there() {
    let fake = Arc::new(Fake::console());
    let posts: Vec<_> = (1..=60)
        .map(|i| post(i, "design", &format!("Post {i}")))
        .collect();
    let mut posts = posts;
    posts[59] = post(60, "design", "Back to #2.");
    let thread = json!({"id": 700, "title": "Links", "state": "open", "members": ["design"], "posts": posts})
        .to_string();
    fake.serve("/api/topics/700", thread.clone());
    fake.serve("/api/topics/2", thread);
    let mut rt = opened(&fake, PHONE);
    let screens = read(&mut rt, |st| st.screens.len());
    press(&mut rt, "#2");
    wait(&mut rt, |st| {
        top_thread(st).is_some_and(|t| t.lit.is_some())
    });
    assert_eq!(
        read(&mut rt, |st| st.screens.len()),
        screens,
        "no second screen of the same thread"
    );
    assert_eq!(
        read(&mut rt, |st| top_thread(st)
            .and_then(|t| t.lit)
            .map(|l| l.0)),
        Some(2)
    );
}

#[test]
fn a_post_the_console_does_not_hold_opens_no_post() {
    let fake = with_post("See #9999.");
    let mut rt = opened(&fake, PHONE);
    press(&mut rt, "#9999");
    wait(&mut rt, |st| matches!(st.top(), Screen::NoPost(_)));
    until(&mut rt, |_| true);
    assert!(
        texts(&rt).iter().any(|t| t == "No post #9999"),
        "{:?}",
        texts(&rt)
    );
    crate::ui::icons::assert_glyph(&rt, "back", "Back");
}

#[test]
fn no_post() {
    let fake = with_post("See #9999.");
    let mut rt = opened(&fake, PHONE);
    press(&mut rt, "#9999");
    wait(&mut rt, |st| matches!(st.top(), Screen::NoPost(_)));
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    compare(&mut rt, "no-post");
}

#[test]
fn a_pull_request_number_opens_github_and_never_the_post() {
    let fake = with_post("Merged in PR #1589, see issue #12 and acme/tools#3.");
    let mut rt = opened(&fake, PHONE);
    rt.take_url_requests();
    press(&mut rt, "PR #1589");
    press(&mut rt, "issue #12");
    press(&mut rt, "acme/tools#3");
    assert_eq!(
        rt.take_url_requests(),
        [
            "https://github.com/acme/widgets/pull/1589",
            "https://github.com/acme/widgets/issues/12",
            "https://github.com/acme/tools/issues/3",
        ]
    );
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        reads_of(&fake, "/api/topics/1589"),
        0,
        "post 1589 is never read"
    );
    assert_eq!(read(&mut rt, |st| top_thread(st).map(|t| t.id)), Some(700));
}

/// Opens ticket t-38, with twenty decisions, from a link to `decision` in a post.
fn at_decision(decision: &str) -> rune::Runtime<State> {
    let fake = with_post(&format!("As {decision} says."));
    let (_, d, _) = crate::fixtures::tickets::DETAILS
        .iter()
        .find(|(t, _, _)| *t == "t-38")
        .unwrap();
    let mut d: serde_json::Value = serde_json::from_str(d).unwrap();
    let one = d["decisions"][0].clone();
    d["decisions"] = (1..=20)
        .map(|n| {
            let mut one = one.clone();
            one["id"] = format!("D-38-{n}").into();
            one
        })
        .collect();
    fake.serve("/api/tickets/t-38", d.to_string());
    let mut rt = opened(&fake, PHONE);
    press(&mut rt, decision);
    wait(
        &mut rt,
        |st| matches!(st.top(), Screen::Ticket(t) if t.id == "t-38" && !matches!(t.read, crate::ui::ticket::Read::Loading)),
    );
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    rt
}

/// Whether decision `id` is whole in the ticket page's scrolling area.
fn in_view(rt: &rune::Runtime<State>, id: &str) -> bool {
    let (d, main) = (rect(rt, &format!("decision-{id}")), rect(rt, "ticket-main"));
    d[1] >= main[1] && d[1] + d[3] <= main[1] + main[3]
}

#[test]
fn a_decision_opens_its_ticket_at_decisions_scrolled_to_it() {
    let rt = at_decision("D-38-19");
    assert!(in_view(&rt, "D-38-19") && !in_view(&rt, "D-38-1"));
}

#[test]
fn a_decision_the_ticket_lacks_opens_decisions_at_the_top() {
    let rt = at_decision("D-38-99");
    assert!(in_view(&rt, "D-38-1") && !in_view(&rt, "D-38-19"));
}

#[test]
fn a_known_channel_and_role_open_and_unknown_ones_are_text() {
    let fake = with_post("Ask @design in #eval, not @nobody in #nowhere.");
    let mut rt = opened(&fake, PHONE);
    assert!(!is_link(&mut rt, "@nobody") && !is_link(&mut rt, "#nowhere"));
    press(&mut rt, "#eval");
    wait(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if matches!(&c.place, Place::Channel(crate::client::topics::Channel::Work(s), _) if s == "eval")),
    );
    // On the Mac another place closes the thread, which is not its home (D-1004-1).
    let mut rt = opened(&fake, WIDE);
    press(&mut rt, "#eval");
    wait(&mut rt, |st| {
        st.open().any(|s| matches!(s, Screen::Channel(c) if matches!(&c.place, Place::Channel(crate::client::topics::Channel::Work(s), _) if s == "eval")))
    });
    assert_eq!(read(&mut rt, |st| top_thread(st).map(|t| t.id)), None);
    let mut rt = opened(&fake, PHONE);
    press(&mut rt, "@design");
    wait(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if c.place == Place::Role("design".into())),
    );
}

#[test]
fn a_web_link_opens_in_the_browser_and_code_stays_text() {
    let fake = with_post(
        "Read <https://example.com/a> or http://example.org/p#123 but not `#4469` or `PR #2`.",
    );
    let mut rt = opened(&fake, PHONE);
    rt.take_url_requests();
    press(&mut rt, "https://example.com/a");
    assert_eq!(rt.take_url_requests(), ["https://example.com/a"]);
    // A bare http:// address is one link, and its fragment is no post.
    press(&mut rt, "http://example.org/p#123");
    assert_eq!(rt.take_url_requests(), ["http://example.org/p#123"]);
    assert!(!is_link(&mut rt, "#123"));
    assert!(!is_link(&mut rt, "#4469") && !is_link(&mut rt, "PR #2"));
}

#[cfg(target_os = "linux")]
#[test]
fn a_refused_external_link_shows_a_notice() {
    let fake = with_post("Hello");
    let mut rt = opened(&fake, PHONE);
    rt.update(|st, tx| crate::ui::links::press(st, "javascript:bad", tx));
    assert_eq!(
        read(&mut rt, |st| st.notice.as_ref().map(|n| n.0.clone())).as_deref(),
        Some("Couldn't open the link.")
    );
}

#[test]
fn copy_link_copies_the_post_number_from_a_right_click_on_the_mac() {
    let fake = with_post("Hello");
    let mut rt = opened(&fake, MAC);
    let [x, y, _, h] = rect(&rt, "post-1");
    rt.secondary_down(x + 40.0, y + h / 2.0);
    rt.secondary_up(x + 40.0, y + h / 2.0);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "menu-link"), "{:?}", texts(&rt));
    crate::ui_tests::tap(&mut rt, "menu-link");
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.take_copy_request()
            .map(|c| c.content().text().to_owned())
            .as_deref(),
        Some("#1")
    );
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "menu-link"), "the menu closes");
}

#[test]
fn copy_link_copies_the_post_number_from_a_long_press_on_iphone() {
    let fake = with_post("Hello");
    let mut rt = opened(&fake, PHONE);
    let [x, y, _, h] = rect(&rt, "post-1");
    let (x, y) = (x + 40.0, y + h / 2.0);
    let t = 10.0;
    rt.touch(1, rune::TouchPhase::Started, x, y, t);
    for i in 1..=45 {
        rt.touch(1, rune::TouchPhase::Moved, x, y, t + i as f64 / 60.0);
        rt.frame(1.0 / 60.0);
    }
    rt.touch(1, rune::TouchPhase::Ended, x, y, t + 0.8);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "menu-link"), "{:?}", texts(&rt));
    crate::ui_tests::tap(&mut rt, "menu-link");
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.take_copy_request()
            .map(|c| c.content().text().to_owned())
            .as_deref(),
        Some("#1")
    );
}
