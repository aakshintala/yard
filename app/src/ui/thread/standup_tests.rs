//! The tests of a stand-up's thread (`super`): its drawings before and after the summary and
//! closed without one, what folds, and where it opens.

use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};

use super::super::tests::opened;
use super::super::{Read, Thread, open_at, refresh};
use super::{NO_SUMMARY, ROW, WAITING};
use crate::fixtures::Fake;
use crate::ui::{Screen, State};
use crate::ui_tests::{KEPT, MAC, NOW, PHONE, compare, has, header_space, rect, tap, texts, until};

/// The stand-up of the console's fixtures, and the id the built threads take too.
const ID: u64 = 9;

/// A post of a stand-up's thread, `folded` under the row.
fn post(id: u64, sender: &str, text: &str, folded: bool) -> Value {
    json!({"id": id, "at": NOW - 3_600_000 + id as i64 * 60_000, "sender": sender,
        "kind": "reply", "text": text, "folded": folded})
}

/// The reports, one role's reply to them, the owner's question and the answer to it.
fn discussion() -> Vec<Value> {
    vec![
        post(9, "yardd", "Stand-up SU-1: read the reports", true),
        post(10, "surveyor", "A report to the others.", true),
        post(11, "owner", "Which disk is filling?", false),
        post(12, "surveyor", "The build box's, since Monday.", false),
    ]
}

/// A summary longer than a line, and `after` replies under it.
fn summarised(after: u64) -> Vec<Value> {
    let mut posts = vec![
        post(9, "yardd", "Stand-up SU-1: read the reports", true),
        post(10, "surveyor", "A report to the others.", true),
        post(
            11,
            "flywheel",
            "Builds now wait for a free slot, so two no longer run out of memory together.\n\n\
             One proposed lesson was dropped: nobody had seen the problem twice.",
            false,
        ),
    ];
    posts.extend((0..after).map(|i| {
        post(
            20 + i,
            "design",
            &format!(
                "Reply {i} after the summary, long enough to take a line or two of the screen."
            ),
            false,
        )
    }));
    posts
}

/// Thread [`ID`] of `posts`, with its summary's id and whether it is unread.
fn standup(posts: Vec<Value>, summary: Option<(u64, bool)>, closed_without: bool) -> String {
    let folded = posts.iter().filter(|p| p["folded"] == true).count();
    json!({"id": ID, "title": "Stand-up SU-1", "state": if closed_without { "closed" } else { "open" },
        "members": ["flywheel", "owner", "surveyor"],
        "standup": {
            "summary": summary.map(|(id, unread)| json!({"id": id, "unread": unread})),
            "folded": folded,
            "ended_without_summary": closed_without,
        },
        "posts": posts})
    .to_string()
}

fn served(body: String) -> Arc<Fake> {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/topics/9", body);
    fake
}

fn shown(st: &State) -> Option<&Thread> {
    match st.top() {
        Screen::Thread(t) => Some(t),
        _ => None,
    }
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
}

fn open(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = opened(fake, size, ID);
    settle(&mut rt);
    rt
}

/// Where the element keyed `key` starts, down the screen.
fn top(rt: &Runtime<State>, key: &str) -> f32 {
    rect(rt, key)[1]
}

/// Whether the element keyed `key` starts inside the posts' view.
fn in_view(rt: &Runtime<State>, key: &str) -> bool {
    let [_, from, _, height] = rect(rt, "thread-posts");
    has(rt, key) && top(rt, key) >= from - 0.5 && top(rt, key) < from + height
}

fn at_bottom(rt: &Runtime<State>) -> bool {
    rt.scroll_at_bottom("thread-posts") == Some(true)
}

fn says(rt: &Runtime<State>, words: &str) -> bool {
    texts(rt).iter().any(|t| t.contains(words))
}

#[test]
fn before_its_summary_a_stand_up_shows_the_line_over_the_folded_row() {
    for (size, name) in [
        (PHONE, "standup-waiting-390"),
        (MAC, "standup-waiting-1100"),
    ] {
        let fake = served(standup(discussion(), None, false));
        let mut rt = open(&fake, size);
        assert!(says(&rt, WAITING));
        assert!(says(&rt, "What the roles wrote · 2 posts"));
        assert!(!says(&rt, "A report to the others."));
        assert!(
            says(&rt, "Which disk is filling?"),
            "the owner's post never folds"
        );
        assert!(says(&rt, "since Monday"), "nor the reply to it");
        assert!(top(&rt, "standup-line") < top(&rt, ROW));
        assert!(top(&rt, ROW) < top(&rt, "post-11"));
        compare(&mut rt, name);

        tap(&mut rt, ROW);
        settle(&mut rt);
        assert!(says(&rt, "read the reports"), "the root unfolds as written");
        assert!(top(&rt, ROW) < top(&rt, "post-9"));
        assert!(top(&rt, "post-9") < top(&rt, "post-10"));
        assert!(top(&rt, "post-10") < top(&rt, "post-11"));
        tap(&mut rt, ROW);
        settle(&mut rt);
        assert!(!says(&rt, "A report to the others."));
    }
}

#[test]
fn after_its_summary_a_stand_up_opens_on_it_with_the_reports_folded() {
    // The console's fixture: the reports, a post to the owner, the owner's question and its
    // answer, the summary and the close.
    for (size, name) in [(PHONE, "standup-390"), (MAC, "standup-1100")] {
        let fake = Arc::new(Fake::console());
        let mut rt = open(&fake, size);
        assert!(!says(&rt, WAITING) && !says(&rt, NO_SUMMARY));
        assert!(says(&rt, "What the roles wrote · 2 posts"));
        assert!(!says(&rt, "A report to the others."));
        // The summary leads, though it is the newest post but the close.
        assert!(top(&rt, "post-14") < top(&rt, ROW));
        for never_folded in ["post-11", "post-12", "post-13"] {
            assert!(top(&rt, ROW) < top(&rt, never_folded), "{never_folded}");
        }
        compare(&mut rt, name);
    }
}

#[test]
fn closed_with_no_summary_a_stand_up_says_so() {
    for (size, name) in [(PHONE, "standup-ended-390"), (MAC, "standup-ended-1100")] {
        let fake = served(standup(discussion(), None, true));
        let mut rt = open(&fake, size);
        assert!(says(&rt, NO_SUMMARY));
        assert!(!says(&rt, WAITING));
        assert!(!says(&rt, "A report to the others."));
        compare(&mut rt, name);
    }
}

#[test]
fn an_unread_summary_opens_at_its_top_and_a_read_one_at_the_newest_post() {
    for size in [PHONE, MAC] {
        let fake = served(standup(summarised(30), Some((11, true)), false));
        let rt = open(&fake, size);
        assert!(in_view(&rt, "post-11"), "the summary is on the screen");
        let from_the_top = top(&rt, "post-11") - top(&rt, "thread-posts");
        assert!(
            from_the_top < 60.0,
            "the summary is at the top: {from_the_top}"
        );
        assert!(!at_bottom(&rt));

        let fake = served(standup(summarised(30), Some((11, false)), false));
        let rt = open(&fake, size);
        assert!(at_bottom(&rt), "a read summary opens at the newest post");
        assert!(!in_view(&rt, "post-11"));

        // All of it fits: the thread sits at the bottom as any thread does.
        let fake = served(standup(summarised(1), Some((11, true)), false));
        let rt = open(&fake, size);
        assert!(at_bottom(&rt) && in_view(&rt, "post-11"));
        let [_, y, _, h] = rect(&rt, "post-20");
        let [_, from, _, height] = rect(&rt, "thread-posts");
        assert!(
            from + height - (y + h) < 40.0,
            "the last post is at the foot"
        );
    }
}

#[test]
fn with_no_summary_a_long_stand_up_opens_at_its_line() {
    for closed in [false, true] {
        let mut posts = discussion();
        posts.extend(
            (0..30).map(|i| post(20 + i, "owner", &format!("The owner's post {i}."), false)),
        );
        let fake = served(standup(posts, None, closed));
        let rt = open(&fake, PHONE);
        assert!(in_view(&rt, "standup-line") && in_view(&rt, ROW));
        assert!(!at_bottom(&rt));
    }
}

/// The head keyed `head` is at the top of the screen, and the first reply is right under the row.
fn at_head(rt: &Runtime<State>, head: &str) {
    let from = top(rt, head) - top(rt, "thread-posts");
    assert!((-0.5..60.0).contains(&from), "{head} is at the top: {from}");
    let [_, y, _, h] = rect(rt, ROW);
    let gap = top(rt, "post-20") - (y + h);
    assert!(
        (0.0..60.0).contains(&gap),
        "the first reply follows the row: {gap}"
    );
}

#[test]
fn a_stand_up_longer_than_the_window_opens_on_its_head_and_stays_there() {
    for size in [PHONE, MAC] {
        // Past one window and past two.
        for replies in [150, 250] {
            let fake = served(standup(summarised(replies), Some((11, true)), false));
            at_head(&open(&fake, size), "post-11");
            for closed in [false, true] {
                let mut posts = summarised(replies);
                posts.remove(2);
                let fake = served(standup(posts, None, closed));
                at_head(&open(&fake, size), "standup-line");
            }
        }
    }
}

#[test]
fn scrolled_up_to_the_head_older_replies_show_under_it() {
    for size in [PHONE, MAC] {
        let fake = served(standup(summarised(250), Some((11, false)), false));
        let mut rt = open(&fake, size);
        assert!(
            at_bottom(&rt) && !has(&rt, "post-20"),
            "it opens on the last window"
        );
        let [x, y, w, h] = rect(&rt, "thread-posts");
        rt.wheel(x + w / 2.0, y + h / 2.0, 100_000.0);
        settle(&mut rt);
        at_head(&rt, "post-11");
    }
}

#[test]
fn a_reply_under_the_summary_on_the_same_day_keeps_the_later_post_space_of_16() {
    // The summary is drawn in its own part and the window after it; the window's first post is
    // no day's first, so it gets 16 points like any later post, not the 10 a day line's first gets.
    let name = crate::ui::home::name("design");
    for size in [PHONE, MAC] {
        let fake = served(standup(summarised(1), Some((11, false)), false));
        let rt = open(&fake, size);
        assert!(
            has(&rt, "post-20"),
            "the reply under the summary is on the screen"
        );
        assert_eq!(header_space(&rt, &name, 20), 16.0, "{:?}", texts(&rt));
    }
}

#[test]
fn a_press_that_names_a_folded_post_unfolds_the_row_and_goes_to_it() {
    for size in [PHONE, MAC] {
        let fake = served(standup(summarised(30), Some((11, false)), false));
        let mut rt = open(&fake, size);
        assert!(!has(&rt, "post-10"));
        rt.update(|st, _| open_at(st, KEPT.into(), ID, "Stand-up SU-1".into(), 10));
        until(&mut rt, |st| shown(st).is_some_and(|t| t.lit.is_some()));
        settle(&mut rt);
        assert!(in_view(&rt, "post-10"), "the folded post is on the screen");
        assert!(says(&rt, "A report to the others."));
    }
}

#[test]
fn named_long_standup_posts_open_whole() {
    for (id, index, marker) in [(10, 1, "FOLDED END"), (11, 2, "SUMMARY END")] {
        let mut posts = summarised(0);
        posts[index]["text"] = format!("{}\n\n{marker}", "A long report.\n\n".repeat(180)).into();
        let fake = served(standup(posts, Some((11, false)), false));
        let mut rt = open(&fake, PHONE);
        rt.update(move |st, _| open_at(st, KEPT.into(), ID, "Stand-up SU-1".into(), id));
        until(&mut rt, move |st| {
            shown(st).is_some_and(|t| t.lit.is_some_and(|(p, _)| p == id))
        });
        settle(&mut rt);
        assert!(says(&rt, marker), "the named post is opened whole: {id}");
    }
}

#[test]
fn a_summary_that_arrives_while_the_thread_is_open_does_not_move_the_reader() {
    let replies =
        || (0..30).map(|i| post(20 + i, "owner", &format!("The owner's post {i}."), false));
    let waiting = || {
        let mut posts = discussion();
        posts.extend(replies());
        posts
    };
    let fake = served(standup(waiting(), None, false));
    let mut rt = open(&fake, PHONE);
    let [x, y, w, h] = rect(&rt, "thread-posts");
    rt.wheel(x + w / 2.0, y + h / 2.0, -300.0);
    settle(&mut rt);
    assert!(
        !in_view(&rt, "standup-line") && !at_bottom(&rt),
        "the reader is down the thread"
    );
    let was = top(&rt, "post-30");

    let mut posts = waiting();
    posts.push(post(
        60,
        "flywheel",
        "Builds wait for a slot now.\n\nNothing else changed.",
        false,
    ));
    fake.serve("/api/topics/9", standup(posts, Some((60, true)), false));
    rt.update(|st, _| refresh(st, ID));
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| {
            matches!(&t.read, Read::Ready(th) if th.standup.as_ref().is_some_and(|s| s.summary.is_some()))
        })
    });
    settle(&mut rt);
    assert!(
        (top(&rt, "post-30") - was).abs() < 1.0,
        "{was} to {}",
        top(&rt, "post-30")
    );
    assert!(
        has(&rt, "post-60") && !has(&rt, "standup-line"),
        "the summary took the line's place"
    );
}
