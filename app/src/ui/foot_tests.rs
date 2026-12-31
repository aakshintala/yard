//! A thread, a Direct thread and a channel too short to fill the screen draw their posts at
//! the foot, against the box (console-api.md, "The thread", "Where the thread stands").

use std::sync::Arc;

use rune::Runtime;
use serde_json::Value;

use super::{Screen, State, channel, home, thread};
use crate::fixtures::Fake;
use crate::ui_tests::{KEPT, PHONE, has, home_settled, kept, read, rect, runtime, until};

/// The Mac window the ticket names.
const MAC: (f32, f32) = (1200.0, 900.0);

/// The most the newest post may end above the foot of the list: the list's own padding and a
/// little for the post's.
const SLACK: f32 = 24.0;

fn home(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt
}

fn thread_idle(st: &State) -> bool {
    st.screens
        .iter()
        .any(|(_, s)| matches!(s, Screen::Thread(t) if t.idle()))
}

/// Draws frames until the elements keyed `keys` keep the same place for ten frames running,
/// and fails if they have not within 600.
fn settle(rt: &mut Runtime<State>, keys: &[&str]) {
    let mut last = Vec::new();
    let mut still = 0;
    for _ in 0..600 {
        rt.frame(1.0 / 60.0);
        let now: Vec<_> = keys
            .iter()
            .map(|k| has(rt, k).then(|| rect(rt, k)))
            .collect();
        still = if now == last { still + 1 } else { 0 };
        if still >= 10 {
            return;
        }
        last = now;
    }
    panic!("{keys:?} never came to rest");
}

/// Home, then thread `id` opened over it and read.
fn opened(fake: &Arc<Fake>, size: (f32, f32), id: u64) -> Runtime<State> {
    let mut rt = home(fake, size);
    rt.update(move |st, _| thread::open(st, KEPT.into(), id, "Opened".into()));
    until(&mut rt, thread_idle);
    settle(
        &mut rt,
        &[
            "thread-posts",
            &format!("post-{id}"),
            &format!("post-{}", id + 1),
        ],
    );
    rt
}

/// Asserts the element keyed `newest` ends at the foot of the list keyed `list`, and the one
/// keyed `first` sits in the lower half of it: the gap is above the posts, not under them.
fn at_foot(rt: &Runtime<State>, list: &str, first: &str, newest: &str, foot: &str, what: &str) {
    let view = rect(rt, list);
    let last = rect(rt, newest);
    let gap = view[1] + view[3] - (last[1] + last[3]);
    assert!(
        (0.0..=SLACK).contains(&gap),
        "{what}: the newest ends {gap} above the foot of {view:?}"
    );
    let top = rect(rt, first);
    assert!(
        top[1] > view[1] + view[3] / 2.0,
        "{what}: the first starts at {top:?} in {view:?}"
    );
    // The box is straight under the list.
    let foot = rect(rt, foot);
    assert!(
        (foot[1] - (view[1] + view[3])).abs() < 1.0,
        "{what}: the box at {foot:?}"
    );
}

#[test]
fn a_two_post_thread_and_direct_thread_draw_against_the_box() {
    // From the console's fixtures: 70 has three members, 90 is the owner and coordinator alone.
    for size in [PHONE, MAC] {
        for (id, what) in [(70, "a thread"), (90, "a Direct thread")] {
            let fake = Arc::new(Fake::console());
            let path = format!("/api/topics/{id}");
            let mut t: Value =
                serde_json::from_str(crate::fixtures::thread::serve(&path).unwrap()).unwrap();
            // This test checks the posts' foot alignment without an activity footer.
            t["activity"] = serde_json::json!([]);
            t["role_machines"] = serde_json::json!([]);
            if id == 90 {
                // Without its root's image: two short posts.
                t["posts"][0]["files"] = serde_json::json!([]);
                t["root_files"] = serde_json::json!([]);
            }
            fake.serve(&path, t.to_string());
            let rt = opened(&fake, size, id);
            let (first, newest) = (format!("post-{id}"), format!("post-{}", id + 1));
            assert!(has(&rt, &first) && has(&rt, &newest), "{what}: both posts");
            at_foot(
                &rt,
                "thread-posts",
                &first,
                &newest,
                "reply-box",
                &format!("{what} at {size:?}"),
            );
        }
    }
}

#[test]
fn a_two_entry_channel_draws_against_the_box() {
    let mut all: Value = serde_json::from_str(crate::fixtures::topics::THREADS).unwrap();
    // Thread 90 joins eval, whose one thread is 1.
    for t in all["topics"].as_array_mut().unwrap() {
        if t["id"] == 90 {
            t["work"] = "eval".into();
            // Without its root's image: two short entries.
            t["root_files"] = serde_json::json!([]);
        }
    }
    let page = crate::fixtures::topics::page(&all.to_string(), "work=eval");
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        fake.serve(
            "/api/topics?work=eval&state=any&order=started",
            page.clone(),
        );
        let mut rt = home(&fake, size);
        crate::ui_tests::tap(&mut rt, "channel-eval");
        rt.frame(1.0 / 60.0);
        until(&mut rt, |st| {
            st.screens.iter().any(|(_, s)| {
                matches!(s, Screen::Channel(c) if !matches!(c.read, channel::Read::Loading))
            })
        });
        settle(&mut rt, &["channel-list", "entry-1", "entry-90"]);
        assert_eq!(
            read(&mut rt, |st| st
                .screens
                .iter()
                .filter_map(|(_, s)| match s {
                    Screen::Channel(c) => Some(c.rows.len()),
                    _ => None,
                })
                .sum::<usize>()),
            2
        );
        at_foot(
            &rt,
            "channel-list",
            "entry-1",
            "entry-90",
            "compose-foot",
            &format!("a channel at {size:?}"),
        );
    }
}

/// A thread of `n` short posts by two writers, a minute apart, ids 1 to `n`.
fn posts(n: u64) -> String {
    let posts: Vec<_> = (1..=n)
        .map(|i| {
            serde_json::json!({
                "id": i, "at": 1_796_209_800_000_i64 + i as i64 * 60_000,
                "sender": if i % 2 == 0 { "design" } else { "surveyor" },
                "kind": "reply", "text": format!("Post {i}"),
            })
        })
        .collect();
    serde_json::json!({"id": 500, "title": "A growing thread", "state": "open",
        "members": ["owner", "design", "surveyor"], "posts": posts})
    .to_string()
}

#[test]
fn a_new_post_moves_the_earlier_up_and_growing_past_the_screen_keeps_the_newest_in_view() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/topics/500", posts(2));
    let mut rt = opened(&fake, PHONE, 500);
    at_foot(
        &rt,
        "thread-posts",
        "post-1",
        "post-2",
        "reply-box",
        "two posts",
    );
    let view = rect(&rt, "thread-posts");
    let mut overflowed = false;
    for n in 3..=40u64 {
        let before = rect(&rt, &format!("post-{}", n - 1))[1];
        fake.serve("/api/topics/500", posts(n));
        rt.update(|st, _| thread::refresh(st, 500));
        // Every frame from the refresh on, the one that applies it included: the post before
        // never moves down, and the newest, once drawn, is in view. The read lands off the UI
        // thread, so a frame ends the wait only once the new post is drawn and the read is idle.
        let (mut last, mut landed, mut still) = (before, false, 0);
        let (prev, key) = (format!("post-{}", n - 1), format!("post-{n}"));
        let start = std::time::Instant::now();
        while still < 10 {
            rt.frame(1.0 / 60.0);
            let y = rect(&rt, &prev)[1];
            assert!(
                y <= last + 0.5,
                "post {} moved down from {last} to {y} when post {n} came",
                n - 1
            );
            if has(&rt, &key) {
                let newest = rect(&rt, &key);
                assert!(
                    newest[1] >= view[1] && newest[1] < view[1] + view[3],
                    "post {n} at {newest:?} out of {view:?}"
                );
                landed = true;
            }
            let idle = read(&mut rt, thread_idle);
            still = if landed && idle && (y - last).abs() < 0.01 {
                still + 1
            } else {
                0
            };
            last = y;
            assert!(
                start.elapsed() < std::time::Duration::from_secs(10),
                "post {n} never settled"
            );
        }
        assert!(last < before, "post {} moved up when post {n} came", n - 1);
        let newest = rect(&rt, &format!("post-{n}"));
        let gap = view[1] + view[3] - (newest[1] + newest[3]);
        assert!(
            (0.0..=SLACK).contains(&gap),
            "post {n} ends {gap} above the foot"
        );
        overflowed |=
            rt.scroll_at_bottom("thread-posts") == Some(true) && rect(&rt, "post-1")[1] < view[1];
    }
    assert!(overflowed, "forty posts fill the screen");
    assert_eq!(
        rt.scroll_at_bottom("thread-posts"),
        Some(true),
        "it stays at the newest"
    );
}
