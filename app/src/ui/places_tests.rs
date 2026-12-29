//! An open thread closes when the owner goes to another place, and comes back with the place
//! (app.md, On the Mac): `places.rs`.

use rune::Runtime;

use super::channel::{self, Place};
use super::thread::Read as ThreadRead;
use super::{Screen, State, home, thread};
use crate::fixtures::Fake;
use crate::ui_tests::{KEPT, PHONE, WIDE, has, home_settled, kept, read, rect, runtime, tap};

fn home(size: (f32, f32)) -> Runtime<State> {
    home_with(&std::sync::Arc::new(Fake::console()), size)
}

fn home_with(fake: &std::sync::Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt
}

/// The channel in the main column, read.
fn channel_ready(st: &State) -> bool {
    st.open()
        .any(|s| matches!(s, Screen::Channel(c) if matches!(c.read, channel::Read::Ready)))
}

/// Opens the place Home lists as `key` and waits for its threads.
fn go(rt: &mut Runtime<State>, key: &str) {
    tap(rt, key);
    rt.frame(1.0 / 60.0);
    until(rt, channel_ready);
    rt.frame(1.0 / 60.0);
}

/// The key of the place in the main column.
fn place(rt: &mut Runtime<State>) -> Option<String> {
    read(rt, |st| {
        st.open().find_map(|s| match s {
            Screen::Channel(c) => Some(match &c.place {
                Place::Role(r) => format!("role-{r}"),
                Place::Channel(crate::client::topics::Channel::General, _) => {
                    "channel-general".into()
                }
                Place::Channel(crate::client::topics::Channel::Work(w), _) => {
                    format!("channel-{w}")
                }
            }),
            _ => None,
        })
    })
}

/// The open thread's id, on top of the stack.
fn open(rt: &mut Runtime<State>) -> Option<u64> {
    read(rt, |st| match st.top() {
        Screen::Thread(t) => Some(t.id),
        _ => None,
    })
}

#[test]
fn recent_keeps_its_open_thread_across_a_place_switch_and_back() {
    let mut rt = home(WIDE);
    rt.update(|st, _| super::recent::open(st));
    until(&mut rt, |st| {
        st.open()
            .any(|s| matches!(s, Screen::Recent(r) if !super::recent::rows(r).is_empty()))
    });
    rt.update(|st, _| thread::open(st, KEPT.into(), 90, "Opened".into()));
    until(&mut rt, thread_ready(90));
    go(&mut rt, "channel-general");
    assert_eq!(open(&mut rt), None);
    rt.update(|st, _| super::back(st));
    until(&mut rt, thread_ready(90));
    assert!(rt.state.open().any(|s| matches!(s, Screen::Recent(_))));
}

fn first_row(rt: &mut Runtime<State>) -> u64 {
    read(rt, |st| {
        st.open()
            .find_map(|s| match s {
                Screen::Channel(c) => c.rows.first().map(|r| r.id),
                _ => None,
            })
            .expect("the channel lists a thread")
    })
}

fn thread_ready(id: u64) -> impl Fn(&State) -> bool {
    move |st| matches!(st.top(), Screen::Thread(t) if t.id == id && matches!(t.read, ThreadRead::Ready(_)))
}

/// Opens the first thread the channel on screen lists, and waits for its read.
fn open_first(rt: &mut Runtime<State>) -> u64 {
    let id = first_row(rt);
    let key = if has(rt, &format!("replies-{id}")) {
        format!("replies-{id}")
    } else {
        format!("acts-entry-{id}-reply")
    };
    tap(rt, &key);
    rt.frame(1.0 / 60.0);
    until(rt, thread_ready(id));
    rt.frame(1.0 / 60.0);
    id
}

#[test]
fn a_receipt_finishing_while_kept_does_not_block_later_replies() {
    let fake = std::sync::Arc::new(Fake::console());
    let mut rt = home_with(&fake, WIDE);
    go(&mut rt, "channel-general");
    struct Release(std::sync::Arc<Fake>);
    impl Drop for Release {
        fn drop(&mut self) {
            self.0.release_writes();
        }
    }
    let guard = Release(fake.clone());
    fake.hold_writes();
    rt.update(|st, _| thread::open(st, KEPT.into(), 10, "Thread".into()));
    until(&mut rt, thread_ready(10));
    let seen = |fake: &Fake| {
        fake.written()
            .into_iter()
            .filter(|(_, u, _)| u.ends_with("/api/topics/10/seen"))
            .count()
    };
    until(&mut rt, |_| seen(&fake) == 1);
    go(&mut rt, "channel-eval");
    let before = read(&mut rt, |st| st.ran);
    fake.release_writes();
    drop(guard);
    until(&mut rt, |st| st.ran > before);
    let mut body: serde_json::Value =
        serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap()).unwrap();
    let mut post = body["posts"].as_array().unwrap().last().unwrap().clone();
    post["id"] = serde_json::json!(9000);
    body["posts"].as_array_mut().unwrap().push(post);
    fake.serve("/api/topics/10", body.to_string());
    go(&mut rt, "channel-general");
    until(&mut rt, thread_ready(10));
    crate::ui_tests::until(&mut rt, |_| seen(&fake) >= 2);
    assert!(
        fake.written()
            .iter()
            .any(|(_, u, b)| u.ends_with("/api/topics/10/seen")
                && serde_json::from_slice::<serde_json::Value>(b).unwrap()["post"] == 9000)
    );
}

#[test]
fn an_unread_write_completed_while_kept_closes_the_thread() {
    let fake = std::sync::Arc::new(Fake::console());
    let mut rt = home_with(&fake, WIDE);
    go(&mut rt, "channel-general");
    rt.update(|st, _| thread::open(st, KEPT.into(), 10, "Thread".into()));
    until(&mut rt, thread_ready(10));
    until(&mut rt, |_| {
        fake.written()
            .iter()
            .any(|(_, u, _)| u.ends_with("/api/topics/10/seen"))
    });
    fake.hold_writes();
    rt.update(|st, _| thread::menu::mark_unread(st, 10));
    until(&mut rt, |_| {
        fake.written()
            .iter()
            .any(|(_, u, _)| u.ends_with("/api/topics/10/unread"))
    });
    go(&mut rt, "channel-eval");
    let before = read(&mut rt, |st| st.ran);
    fake.release_writes();
    until(&mut rt, |st| st.ran > before);
    go(&mut rt, "channel-general");
    assert_eq!(
        open(&mut rt),
        None,
        "a deliberate unread closes the retained thread"
    );
    let before_seen = fake
        .written()
        .iter()
        .filter(|(_, u, _)| u.ends_with("/api/topics/10/seen"))
        .count();
    let mut body: serde_json::Value =
        serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap()).unwrap();
    let mut post = body["posts"].as_array().unwrap().last().unwrap().clone();
    post["id"] = serde_json::json!(9000);
    body["posts"].as_array_mut().unwrap().push(post);
    fake.serve("/api/topics/10", body.to_string());
    rt.update(|st, _| thread::open(st, KEPT.into(), 10, "Thread".into()));
    until(&mut rt, thread_ready(10));
    until(&mut rt, |_| {
        fake.written()
            .iter()
            .filter(|(_, u, _)| u.ends_with("/api/topics/10/seen"))
            .count()
            > before_seen
    });
    assert!(
        fake.written()
            .iter()
            .any(|(_, u, b)| u.ends_with("/api/topics/10/seen")
                && serde_json::from_slice::<serde_json::Value>(b).unwrap()["post"] == 9000)
    );
}

#[test]
fn a_refused_unread_while_kept_allows_later_receipts() {
    let fake = std::sync::Arc::new(Fake::console());
    let mut rt = home_with(&fake, WIDE);
    go(&mut rt, "channel-general");
    rt.update(|st, _| thread::open(st, KEPT.into(), 10, "Thread".into()));
    crate::ui_tests::until(
        &mut rt,
        |st| matches!(st.top(), Screen::Thread(t) if t.id == 10 && t.idle()),
    );
    crate::ui_tests::until(&mut rt, |_| {
        fake.written()
            .iter()
            .any(|(_, u, _)| u.ends_with("/api/topics/10/seen"))
    });
    struct Release(std::sync::Arc<Fake>);
    impl Drop for Release {
        fn drop(&mut self) {
            self.0.release_writes();
        }
    }
    let guard = Release(fake.clone());
    fake.answer_writes(500, r#"{"error":"no"}"#);
    fake.hold_writes();
    rt.update(|st, _| thread::menu::mark_unread(st, 10));
    crate::ui_tests::until(&mut rt, |_| {
        fake.written()
            .iter()
            .any(|(_, u, _)| u.ends_with("/api/topics/10/unread"))
    });
    go(&mut rt, "channel-eval");
    fake.release_writes();
    drop(guard);
    crate::ui_tests::until(&mut rt, |st| {
        st.notice
            .as_ref()
            .is_some_and(|(line, _)| line == "Not sent: no")
    });
    fake.answer_writes(200, r#"{"ok":true}"#);
    let mut body: serde_json::Value =
        serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap()).unwrap();
    let mut post = body["posts"].as_array().unwrap().last().unwrap().clone();
    post["id"] = serde_json::json!(9000);
    body["posts"].as_array_mut().unwrap().push(post);
    fake.serve("/api/topics/10", body.to_string());
    go(&mut rt, "channel-general");
    crate::ui_tests::until(&mut rt, thread_ready(10));
    crate::ui_tests::until(&mut rt, |_| {
        fake.written().iter().any(|(_, u, b)| {
            u.ends_with("/api/topics/10/seen")
                && serde_json::from_slice::<serde_json::Value>(b).unwrap()["post"] == 9000
        })
    });
}

#[test]
fn a_thread_closes_in_another_channel_and_a_dm_and_comes_back_with_its_channel() {
    let mut rt = home(WIDE);
    go(&mut rt, "channel-general");
    let id = open_first(&mut rt);
    assert!(
        has(&rt, "thread-posts"),
        "the thread is open beside General"
    );

    go(&mut rt, "channel-eval");
    assert_eq!(open(&mut rt), None, "another channel opens with no thread");
    assert!(!has(&rt, "thread-posts"));

    go(&mut rt, "role-coordinator");
    assert_eq!(open(&mut rt), None, "a direct message opens with no thread");
    assert!(!has(&rt, "thread-posts"));

    go(&mut rt, "channel-general");
    until(&mut rt, thread_ready(id));
    assert_eq!(
        open(&mut rt),
        Some(id),
        "General opens with its thread again"
    );
    assert!(has(&rt, "thread-posts"));
}

#[test]
fn back_walks_the_places_left_each_with_its_own_thread() {
    let mut rt = home(WIDE);
    go(&mut rt, "channel-general");
    let general = open_first(&mut rt);
    go(&mut rt, "channel-eval");
    let eval = open_first(&mut rt);
    go(&mut rt, "role-coordinator");
    assert_eq!(open(&mut rt), None);

    rt.update(|st, _| super::back(st));
    until(&mut rt, thread_ready(eval));
    assert_eq!(place(&mut rt).as_deref(), Some("channel-eval"));
    assert_eq!(
        open(&mut rt),
        Some(eval),
        "Back returns to Eval with its thread"
    );

    // Back closes Eval's thread first, as it is on top, then returns to General.
    rt.update(|st, _| super::back(st));
    rt.frame(1.0 / 60.0);
    assert_eq!(open(&mut rt), None);
    rt.update(|st, _| super::back(st));
    until(&mut rt, thread_ready(general));
    assert_eq!(place(&mut rt).as_deref(), Some("channel-general"));
    assert_eq!(open(&mut rt), Some(general), "General keeps its own thread");
}

#[test]
fn choosing_the_place_on_screen_keeps_the_thread() {
    let mut rt = home(WIDE);
    go(&mut rt, "channel-general");
    let id = open_first(&mut rt);
    go(&mut rt, "channel-general");
    assert_eq!(open(&mut rt), Some(id));
}

#[test]
fn going_home_closes_the_thread_and_the_place_brings_it_back() {
    let mut rt = home(WIDE);
    go(&mut rt, "channel-general");
    let id = open_first(&mut rt);
    rt.update(|st, _| home::go_home(st));
    rt.frame(1.0 / 60.0);
    assert_eq!(open(&mut rt), None);
    go(&mut rt, "channel-general");
    until(&mut rt, thread_ready(id));
}

/// Thread `id` with `n` posts, long enough to scroll.
fn long(id: u64, n: u64) -> String {
    let posts: Vec<_> = (1..=n)
        .map(|i| {
            serde_json::json!({
                "id": i, "at": 1_796_209_800_000_i64 + i as i64 * 60_000,
                "sender": if i % 2 == 0 { "design" } else { "surveyor" },
                "kind": "reply", "text": format!("Post {i}"),
            })
        })
        .collect();
    serde_json::json!({"id": id, "title": "A long thread", "state": "open",
        "members": ["design", "surveyor"], "posts": posts})
    .to_string()
}

/// Frames until `done` holds of the runtime, for at most 600 frames: layout and scrolling are
/// driven by frames, not by the clock.
fn wait(rt: &mut Runtime<State>, what: &str, mut done: impl FnMut(&Runtime<State>) -> bool) {
    for _ in 0..600 {
        rt.frame(1.0 / 60.0);
        if done(rt) {
            return;
        }
    }
    panic!("never settled: {what}");
}

/// Every wait in this file counts frames: no clock and no sleep.
fn until(rt: &mut Runtime<State>, done: impl Fn(&State) -> bool) {
    wait_state(rt, "the read landed", done);
}

/// Draws frames until `done` holds on the state, by a count of frames and no clock: a read runs
/// off the UI thread, so the thread gives up its turn between frames and the cap is large.
fn wait_state(rt: &mut Runtime<State>, what: &str, done: impl Fn(&State) -> bool) {
    for _ in 0..200_000 {
        rt.frame(1.0 / 60.0);
        if read(rt, &done) {
            rt.frame(1.0 / 60.0);
            return;
        }
        std::thread::yield_now();
    }
    panic!("never settled: {what}");
}

#[test]
fn a_thread_comes_back_scrolled_where_it_was() {
    let fake = std::sync::Arc::new(Fake::console());
    let mut rt = home_with(&fake, WIDE);
    go(&mut rt, "channel-general");
    let first = first_row(&mut rt);
    fake.serve(&format!("/api/topics/{first}"), long(first, 60));
    let id = open_first(&mut rt);
    wait(&mut rt, "it scrolls", |rt| {
        rt.scroll_max_f64("thread-posts")
            .is_some_and(|m| m.1 > 100.0)
    });
    let [x, y, w, h] = rect(&rt, "thread-posts");
    let max = rt.scroll_max_f64("thread-posts").map_or(0.0, |m| m.1);
    assert!(max > 100.0, "the thread scrolls: {max}");
    rt.wheel(x + w / 2.0, y + h / 2.0, 200.0);
    wait(&mut rt, "wheel", |rt| {
        rt.scroll_offset_f64("thread-posts")
            .is_some_and(|o| o.1 < max - 30.0)
    });
    wait_state(
        &mut rt,
        "the thread is away from the foot",
        |st| matches!(st.top(), Screen::Thread(t) if thread::keep::is_away(t)),
    );
    let mut last = f64::NAN;
    wait(&mut rt, "the scroll stops", |rt| {
        let now = rt
            .scroll_offset_f64("thread-posts")
            .map_or(f64::NAN, |o| o.1);
        let still = now == last;
        last = now;
        still
    });
    let at = rt.scroll_offset_f64("thread-posts").unwrap().1;
    assert!(at < max - 30.0, "scrolled up from the foot: {at} of {max}");

    go(&mut rt, "channel-eval");
    go(&mut rt, "channel-general");
    wait_state(&mut rt, "the thread is read", thread_ready(id));
    wait(&mut rt, "restored", |rt| {
        rt.scroll_offset_f64("thread-posts")
            .is_some_and(|o| (o.1 - at).abs() < 1.0)
    });
    let back = rt.scroll_offset_f64("thread-posts").unwrap().1;
    assert!((back - at).abs() < 1.0, "where it was: {back}, not {at}");
}

/// A role's sheet stays between its Direct page and the thread. A thread a route replaced over
/// it is kept for the page; Close does not bring that one back.
#[test]
fn close_over_a_roles_sheet_does_not_reopen_the_thread_a_route_replaced() {
    let fake = std::sync::Arc::new(Fake::console());
    for id in [500, 501] {
        let body = serde_json::json!({
            "id": id, "title": "T", "state": "open", "direct_in": 80,
            "direct_role": "coordinator", "members": ["owner", "coordinator"], "posts": [],
        });
        fake.serve(&format!("/api/topics/{id}"), body.to_string());
    }
    let mut rt = home_with(&fake, WIDE);
    go(&mut rt, "role-coordinator");
    rt.update(|st, _| super::sheet::open(st, "coordinator"));
    rt.frame(1.0 / 60.0);
    for id in [500, 501] {
        rt.update(move |st, _| {
            let origin = st.kept().unwrap();
            super::places::route(st, id, |st| thread::open(st, origin, id, "T".into()));
        });
        until(&mut rt, thread_ready(id));
        rt.frame(1.0 / 60.0);
    }
    let kept = read(&mut rt, |st| {
        st.open().any(|s| matches!(s, Screen::Sheet(_)))
    });
    assert!(kept, "the sheet is under the thread");
    rt.click("thread-close");
    rt.frame(1.0 / 60.0);
    assert!(
        !has(&rt, "thread-bar"),
        "the replaced thread does not come back"
    );
    assert!(has(&rt, "sheet"), "the sheet is still there");
    assert_eq!(place(&mut rt).as_deref(), Some("role-coordinator"));
}

#[test]
fn a_route_opens_the_thread_beside_its_home() {
    let mut rt = home(WIDE);
    go(&mut rt, "channel-eval");
    let id = first_row(&mut rt);
    go(&mut rt, "channel-general");
    rt.update(move |st, _| {
        let origin = st.kept().unwrap();
        super::places::route(st, id, |st| thread::open(st, origin, id, "Title".into()));
    });
    until(&mut rt, |st| {
        matches!(st.top(), Screen::Thread(t) if t.id == id)
            && st.open().any(|s| matches!(s, Screen::Channel(c) if c.place != Place::Channel(crate::client::topics::Channel::General, "General".into())))
    });
    assert_eq!(place(&mut rt).as_deref(), Some("channel-eval"));
    assert!(has(&rt, "thread-posts"), "beside it");
}

#[test]
fn on_iphone_another_place_has_no_thread_over_it_and_back_goes_home() {
    let mut rt = home(PHONE);
    go(&mut rt, "channel-general");
    open_first(&mut rt);
    rt.update(|st, _| channel::open(st, Place::Role("coordinator".into())));
    until(&mut rt, channel_ready);
    assert_eq!(open(&mut rt), None, "the place is drawn, not the thread");
    assert_eq!(place(&mut rt).as_deref(), Some("role-coordinator"));
    rt.update(|st, _| super::back(st));
    rt.frame(1.0 / 60.0);
    assert!(
        read(&mut rt, |st| st.depth() == 1),
        "Back goes to Home, not the thread"
    );
}

#[test]
fn a_ticket_page_closes_the_thread_and_back_brings_it_back() {
    let mut rt = home(WIDE);
    go(&mut rt, "channel-general");
    let id = open_first(&mut rt);
    rt.update(|st, _| super::ticket::open(st, "t-1".into()));
    rt.frame(1.0 / 60.0);
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Ticket(_))));
    assert!(
        read(&mut rt, |st| !st
            .open()
            .any(|s| matches!(s, Screen::Thread(_)))),
        "the page opens with no thread under it"
    );
    rt.update(|st, _| super::back(st));
    until(&mut rt, thread_ready(id));
}

#[test]
fn a_thread_kept_under_search_comes_back_after_going_home_and_choosing_the_place() {
    let mut rt = home(WIDE);
    go(&mut rt, "channel-general");
    let id = open_first(&mut rt);
    rt.update(|st, _| super::search::open(st));
    rt.frame(1.0 / 60.0);
    rt.update(|st, _| home::go_home(st));
    rt.frame(1.0 / 60.0);
    assert_eq!(open(&mut rt), None);
    go(&mut rt, "channel-general");
    until(&mut rt, thread_ready(id));
}

#[test]
fn a_ticket_page_keeps_the_thread_for_its_place_when_another_place_is_picked() {
    let mut rt = home(WIDE);
    go(&mut rt, "channel-general");
    let id = open_first(&mut rt);
    rt.update(|st, _| super::ticket::open(st, "t-1".into()));
    rt.frame(1.0 / 60.0);
    rt.update(|st, _| channel::open(st, Place::Role("coordinator".into())));
    until(&mut rt, channel_ready);
    go(&mut rt, "channel-general");
    until(&mut rt, thread_ready(id));
}

#[test]
fn a_thread_swapped_in_from_another_list_does_not_follow_to_its_home() {
    let mut rt = home(WIDE);
    go(&mut rt, "channel-eval");
    let eval = first_row(&mut rt);
    go(&mut rt, "channel-general");
    open_first(&mut rt);
    rt.update(move |st, _| {
        let origin = st.kept().unwrap();
        thread::open(st, origin, eval, "Title".into());
    });
    until(&mut rt, thread_ready(eval));
    go(&mut rt, "channel-eval");
    assert_eq!(
        open(&mut rt),
        None,
        "a move closes the thread, whatever its home"
    );
}

#[test]
fn leaving_for_another_place_before_a_routed_thread_is_read_keeps_the_place_thread() {
    let mut rt = home(WIDE);
    go(&mut rt, "channel-eval");
    let routed = first_row(&mut rt);
    go(&mut rt, "channel-general");
    let id = open_first(&mut rt);
    rt.update(move |st, _| {
        let origin = st.kept().unwrap();
        super::places::route(st, routed, |st| {
            thread::open(st, origin, routed, "T".into())
        });
        channel::open(st, Place::Role("coordinator".into()));
    });
    until(&mut rt, channel_ready);
    go(&mut rt, "channel-general");
    until(&mut rt, thread_ready(id));
}

/// t-1741: every thread's posts share one scroll state, so a thread left at its foot comes back
/// at the offset of the thread it replaces on screen, and a reply posted meanwhile is off view.
#[test]
fn a_thread_left_at_its_foot_comes_back_at_the_newest_reply() {
    let fake = std::sync::Arc::new(Fake::console());
    let mut rt = home_with(&fake, WIDE);
    go(&mut rt, "channel-general");
    let first = first_row(&mut rt);
    fake.serve(&format!("/api/topics/{first}"), long(first, 60));
    let id = open_first(&mut rt);
    let at_foot = |rt: &Runtime<State>| {
        let at = rt.scroll_offset_f64("thread-posts");
        let max = rt.scroll_max_f64("thread-posts");
        at.zip(max)
            .is_some_and(|(o, m)| m.1 > 100.0 && (m.1 - o.1).abs() < 1.0)
    };
    wait(&mut rt, "it opens at the foot", at_foot);

    go(&mut rt, "channel-eval");
    let other = first_row(&mut rt);
    fake.serve(&format!("/api/topics/{other}"), long(other, 30));
    open_first(&mut rt);
    wait(&mut rt, "the other thread opens at the foot", at_foot);
    let [x, y, w, h] = rect(&rt, "thread-posts");
    rt.wheel(x + w / 2.0, y + h / 2.0, 400.0);
    wait_state(
        &mut rt,
        "the other thread is scrolled up",
        |st| matches!(st.top(), Screen::Thread(t) if thread::keep::is_away(t)),
    );

    fake.serve(&format!("/api/topics/{id}"), long(id, 61));
    go(&mut rt, "channel-general");
    wait_state(&mut rt, "the new reply is read", |st| {
        matches!(st.top(), Screen::Thread(t) if t.id == id
            && matches!(&t.read, ThreadRead::Ready(th) if th.posts.len() == 61))
    });
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let at = rt.scroll_offset_f64("thread-posts").map(|o| o.1);
    let max = rt.scroll_max_f64("thread-posts").map(|m| m.1);
    assert!(
        at_foot(&rt),
        "the newest reply is in view: scrolled to {at:?} of {max:?}"
    );
}

/// Draws frames that do not move the clock until `done`: no timed read comes due, so only a
/// read made at once can satisfy it (t-1741). The wait for the worker is timed by the wall.
fn at_once(rt: &mut Runtime<State>, what: &str, mut done: impl FnMut(&mut Runtime<State>) -> bool) {
    let start = std::time::Instant::now();
    while start.elapsed() < std::time::Duration::from_secs(10) {
        rt.frame(0.0);
        if done(rt) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("never read at once: {what}");
}

fn at_foot(rt: &Runtime<State>) -> bool {
    let at = rt.scroll_offset_f64("thread-posts");
    let max = rt.scroll_max_f64("thread-posts");
    at.zip(max)
        .is_some_and(|(o, m)| m.1 > 100.0 && (m.1 - o.1).abs() < 1.0)
}

/// General with its first thread, of 60 posts, open at its foot.
fn long_open() -> (std::sync::Arc<Fake>, Runtime<State>, u64) {
    let fake = std::sync::Arc::new(Fake::console());
    let mut rt = home_with(&fake, WIDE);
    go(&mut rt, "channel-general");
    let first = first_row(&mut rt);
    fake.serve(&format!("/api/topics/{first}"), long(first, 60));
    let id = open_first(&mut rt);
    wait(&mut rt, "it opens at the foot", at_foot);
    (fake, rt, id)
}

fn reply_at_foot(rt: &mut Runtime<State>) {
    at_once(rt, "the reply at the foot", |rt| {
        has(rt, "post-61") && at_foot(rt)
    });
}

#[test]
fn choosing_the_channel_again_reads_its_thread_at_once() {
    let (fake, mut rt, id) = long_open();
    go(&mut rt, "channel-eval");
    fake.serve(&format!("/api/topics/{id}"), long(id, 61));
    tap(&mut rt, "channel-general");
    reply_at_foot(&mut rt);
    assert_eq!(open(&mut rt), Some(id));
}

#[test]
fn back_to_a_channel_reads_its_thread_at_once() {
    let (fake, mut rt, id) = long_open();
    go(&mut rt, "channel-eval");
    fake.serve(&format!("/api/topics/{id}"), long(id, 61));
    rt.update(|st, _| super::back(st));
    reply_at_foot(&mut rt);
    assert_eq!(open(&mut rt), Some(id));
}

#[test]
fn a_thread_carried_beside_another_place_reads_at_once() {
    let (fake, mut rt, id) = long_open();
    fake.serve(&format!("/api/topics/{id}"), long(id, 61));
    rt.update(|st, _| {
        super::places::go(st, Place::Role("coordinator".into()));
    });
    reply_at_foot(&mut rt);
    assert_eq!(open(&mut rt), Some(id));
    assert_eq!(place(&mut rt).as_deref(), Some("role-coordinator"));
}

/// The thread between is left at its foot, so the one gone back to is first drawn there.
#[test]
fn a_thread_left_scrolled_up_stays_and_says_there_are_newer_posts() {
    let (fake, mut rt, id) = long_open();
    let [x, y, w, h] = rect(&rt, "thread-posts");
    rt.wheel(x + w / 2.0, y + h / 2.0, 400.0);
    wait_state(
        &mut rt,
        "the thread is scrolled up",
        |st| matches!(st.top(), Screen::Thread(t) if thread::keep::is_away(t)),
    );
    let mut last = f64::NAN;
    wait(&mut rt, "the scroll stops", |rt| {
        let now = rt
            .scroll_offset_f64("thread-posts")
            .map_or(f64::NAN, |o| o.1);
        let still = now == last;
        last = now;
        still
    });
    let at = last;

    go(&mut rt, "channel-eval");
    let other = first_row(&mut rt);
    fake.serve(&format!("/api/topics/{other}"), long(other, 30));
    open_first(&mut rt);
    wait(&mut rt, "the other thread opens at the foot", at_foot);

    fake.serve(&format!("/api/topics/{id}"), long(id, 61));
    tap(&mut rt, "channel-general");
    at_once(&mut rt, "newer posts are said", |rt| {
        has(rt, "new-messages")
            && rt
                .scroll_offset_f64("thread-posts")
                .is_some_and(|o| (o.1 - at).abs() < 1.0)
    });
    assert_eq!(open(&mut rt), Some(id));
}

#[test]
fn a_read_still_out_when_the_place_was_left_does_not_delay_the_next() {
    let (fake, mut rt, id) = long_open();
    let path = format!("/api/topics/{id}");
    let asked = || fake.asked().iter().filter(|u| u.ends_with(&path)).count();
    let before = asked();
    fake.hold_next_read(&path, long(id, 60));
    wait_state(&mut rt, "the timed read is out", |_| asked() > before);
    go(&mut rt, "channel-eval");
    fake.serve(&path, long(id, 61));
    tap(&mut rt, "channel-general");
    reply_at_foot(&mut rt);
    let answers = read(&mut rt, |st| st.thread_answers);
    fake.release_next_read();
    // The clock stands still, so the one answer still to come is the held one.
    at_once(&mut rt, "the older answer is taken in", |rt| {
        read(rt, |st| st.thread_answers) > answers
    });
    rt.frame(0.0);
    assert!(has(&rt, "post-61"), "the older answer changes nothing");
}

/// A thread opened at an early post draws one window that stops short of the newest.
#[test]
fn a_thread_left_at_the_foot_of_an_older_window_comes_back_at_the_newest_reply() {
    let fake = std::sync::Arc::new(Fake::console());
    let mut rt = home_with(&fake, WIDE);
    go(&mut rt, "channel-general");
    let id = first_row(&mut rt);
    let path = format!("/api/topics/{id}");
    let n = thread::WINDOW as u64 + 50;
    fake.serve(&path, long(id, n));
    rt.update(move |st, _| thread::open_at(st, KEPT.to_owned(), id, "A long thread".into(), 1));
    until(&mut rt, thread_ready(id));
    wait(&mut rt, "it opens at the early post", |rt| {
        has(rt, "newer-posts")
    });
    let [x, y, w, h] = rect(&rt, "thread-posts");
    rt.wheel(x + w / 2.0, y + h / 2.0, -100_000.0);
    wait(&mut rt, "the foot of that window", at_foot);
    assert!(
        has(&rt, "newer-posts"),
        "the window stops short of the newest"
    );

    go(&mut rt, "channel-eval");
    fake.serve(&path, long(id, n + 1));
    tap(&mut rt, "channel-general");
    let newest = format!("post-{}", n + 1);
    at_once(&mut rt, "the newest reply at the foot", |rt| {
        has(rt, &newest) && at_foot(rt)
    });
    assert!(!has(&rt, "newer-posts"));
}
