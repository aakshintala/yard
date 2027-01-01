use std::sync::Arc;

use rune::{Key, Runtime, TouchPhase};

use super::*;
use crate::fixtures::Fake;
use crate::ui::{channel, thread, when};
use crate::ui_tests::{
    KEPT, MAC, PHONE, compare, element, has, home_settled, kept, on_screen, press as send_key,
    read, rect, runtime, tap, texts, until,
};

/// The narrowest window with the sheet beside the page.
const NARROWEST_WIDE: (f32, f32) = (900.0, 720.0);

/// The fixtures' clock: 2 h after flywheel began what it says it is doing.
const LATER: fn() -> i64 = || 1_796_219_760_000 + 7_230_000;

/// `role`'s sheet on the phone, read, at [`LATER`].
fn sheet(fake: &Arc<Fake>, role: &'static str) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(move |st, _| {
        st.device.now = LATER;
        open(st, role);
    });
    until(&mut rt, settled);
    rt.frame(1.0 / 60.0);
    rt
}

#[test]
fn a_visible_sheet_refreshes_role_changes() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        let mut rt = direct_page(&fake, size);
        open_from_name(&mut rt);
        let source = crate::fixtures::roles::ROLES
            .iter()
            .find(|(name, _)| *name == "flywheel")
            .unwrap()
            .1;
        let mut role: serde_json::Value = serde_json::from_str(source).unwrap();
        role["state"] = serde_json::json!("idle");
        role["running"] = serde_json::json!([]);
        role["doing"] = serde_json::json!("A newly changed role");
        role["posts"][0] = serde_json::json!({"id": 999, "at": 1796219880000_i64, "kind": "alert", "lines": ["A new alert arrived"], "decision": null});
        fake.serve("/api/roles/flywheel", role.to_string());
        rt.frame(11.0);
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Sheet(s) if matches!(&s.read, Read::Ready(role, _) if role.doing.as_deref() == Some("A newly changed role"))),
        );
        rt.frame(1.0 / 60.0);
        assert!(
            texts(&rt).iter().any(|t| t.contains("Idle")),
            "{:?}",
            texts(&rt)
        );
        assert!(
            !texts(&rt)
                .iter()
                .any(|t| t.contains("t-38 Split the panes"))
        );
        assert!(
            texts(&rt).iter().any(|t| t.contains("A new alert arrived")),
            "{:?}",
            texts(&rt)
        );
        rt.update(|st, _| thread::open(st, KEPT.into(), 10, "Opened".into()));
        until(&mut rt, |st| matches!(st.top(), Screen::Thread(_)));
        let before = fake
            .asked()
            .iter()
            .filter(|url| url.ends_with("/api/roles/flywheel"))
            .count();
        rt.frame(11.0);
        let after = fake
            .asked()
            .iter()
            .filter(|url| url.ends_with("/api/roles/flywheel"))
            .count();
        assert_eq!(after, before, "a covered sheet must not refresh");
    }
}

/// Flywheel's Direct page, read, as the owner opens it from Home, at [`LATER`].
pub(super) fn direct_page(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(|st, _| st.device.now = LATER);
    tap(&mut rt, "role-flywheel");
    rt.frame(1.0 / 60.0);
    until(&mut rt, |st| {
        st.open().any(|s| {
            matches!(s, Screen::Channel(c) if c.place == Place::Role("flywheel".into())
                && matches!(c.read, channel::Read::Ready))
        })
    });
    rt.frame(1.0 / 60.0);
    rt
}

/// Presses the name atop the Direct page and waits for the sheet's read.
pub(super) fn open_from_name(rt: &mut Runtime<State>) {
    press(rt, "channel-about");
    until(rt, settled);
    rt.frame(1.0 / 60.0);
}

/// Whether the sheet is on top, and the name atop the Direct page shows pressed.
fn shown_and_pressed(rt: &mut Runtime<State>) -> (bool, bool) {
    // A frame for the poll that marks the name.
    rt.frame(1.0 / 60.0);
    read(rt, |st| {
        let pressed = st
            .open()
            .any(|s| matches!(s, Screen::Channel(c) if c.about_open));
        (matches!(st.top(), Screen::Sheet(_)), pressed)
    })
}

/// A console whose Direct page with flywheel holds a message and its reply.
pub(super) fn talked() -> Arc<Fake> {
    let fake = Arc::new(Fake::console());
    let page = include_str!("../../../../yard/console/fixtures/direct/coordinator.json");
    fake.serve(
        "/api/direct/flywheel",
        page.replace("coordinator", "flywheel"),
    );
    fake
}

/// The conversation's texts and where they are.
fn conversation(rt: &Runtime<State>) -> Vec<(String, [f32; 4])> {
    let [x, y, w, h] = element(rt, "channel-list").expect("the conversation").rect;
    on_screen(rt)
        .into_iter()
        .filter_map(|e| Some((e.text?, e.rect)))
        .filter(|(t, r)| !t.is_empty() && r[0] >= x && r[0] < x + w && r[1] >= y && r[1] < y + h)
        .collect()
}

pub(super) fn back(rt: &mut Runtime<State>) {
    rt.update(|st, _| crate::ui::back(st));
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
}

pub(super) fn thread_read(id: u64) -> impl Fn(&State) -> bool {
    move |st| matches!(st.top(), Screen::Thread(t) if t.id == id && matches!(t.read, thread::Read::Ready(_)))
}

pub(super) fn press(rt: &mut Runtime<State>, key: &str) {
    tap(rt, key);
    rt.frame(1.0 / 60.0);
}

/// Scrolls the sheet down until all of `key` shows.
fn scroll_to(rt: &mut Runtime<State>, key: &str) {
    for _ in 0..80 {
        rt.settle_all();
        rt.frame(1.0 / 60.0);
        if element(rt, key).is_some_and(|e| e.visible[3] >= e.rect[3]) {
            return;
        }
        let [x, y, w, h] = element(rt, "sheet-list").expect("the list").rect;
        rt.wheel(x + w / 2.0, y + h / 2.0, -100.0);
    }
    panic!("{key} never came into view");
}

/// Draws a finger `dx` points across the element keyed `key`, from its centre.
fn swipe(rt: &mut Runtime<State>, key: &str, dx: f32) {
    let [x, y, w, h] = element(rt, key).expect(key).visible;
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.touch(1, TouchPhase::Started, x, y, 0.0);
    for n in 1..=6 {
        let at = x + dx * n as f32 / 6.0;
        rt.touch(1, TouchPhase::Moved, at, y, 0.05 * n as f64);
        rt.frame(0.05);
    }
    rt.touch(1, TouchPhase::Ended, x + dx, y, 0.35);
    rt.frame(0.0);
    rt.settle_all();
    rt.frame(1.0 / 60.0);
}

/// Each of `words` is shown, in this order.
fn in_order(rt: &Runtime<State>, words: &[&str]) {
    let shown = texts(rt);
    let at: Vec<usize> = words
        .iter()
        .map(|w| {
            shown
                .iter()
                .position(|t| t == w)
                .unwrap_or_else(|| panic!("{w} in {shown:?}"))
        })
        .collect();
    assert!(at.windows(2).all(|w| w[0] < w[1]), "in order: {shown:?}");
}

/// The keys on screen that start with `prefix`, in the order drawn.
fn keys(rt: &Runtime<State>, prefix: &str) -> Vec<String> {
    on_screen(rt)
        .into_iter()
        .filter_map(|e| e.key.filter(|k| k.starts_with(prefix)))
        .collect()
}

/// `fixture`'s role sheet with `change` made to it, served in its place.
fn serve(fake: &Fake, role: &str, change: impl Fn(&mut serde_json::Value)) {
    let path = format!("/api/roles/{role}");
    let body = crate::fixtures::roles::serve(&path).expect("a fixture");
    let mut body: serde_json::Value = serde_json::from_str(body).unwrap();
    change(&mut body);
    fake.serve(&path, body.to_string());
}

#[test]
fn a_working_roles_sheet_has_a_head_now_waiting_on_and_four_tabs_opening_on_today() {
    let fake = Arc::new(Fake::console());
    let rt = sheet(&fake, "flywheel");
    // Running since 1796220800000, at LATER: 1 h 43 min.
    in_order(
        &rt,
        &[
            "Flywheel",
            "Working for 1 h",
            "Now",
            "t-38 Split the panes",
            "1 queued",
            "Waiting on",
            "CI on t-41",
            "t-58's plan",
            "Today",
            "D-56-1: hold t-56 until t-38 lands: both touch the dispatcher.",
        ],
    );
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Working for 1 hour")
    );
    let shown = texts(&rt);
    assert!(
        !shown.contains(&"holding t-56 until t-38 lands".to_owned()),
        "the role's own line shows only with no job running"
    );
    assert!(!shown.iter().any(|t| t.starts_with("Next free slots")));
    // Each tab's count: 2 decisions and 2 alerts, 3 threads, 3 commitments and 2 repo
    // decisions, 3 lessons.
    let counts = ["Today", "4", "Threads", "3", "To do", "5", "Lessons", "3"];
    assert!(shown.windows(8).any(|w| w == counts), "{shown:?}");
    assert_eq!(keys(&rt, "sheet-post-").len(), 4);
    assert!(keys(&rt, "sheet-thread-").is_empty());
    assert!(fake.written().is_empty(), "the sheet sends nothing");
}

#[test]
fn the_head_says_each_state_and_nothing_for_none() {
    let at = 1_796_219_760_000_i64;
    for (state, cause, idle_since, words) in [
        (Some("idle"), None, Some(at), "Idle since 13:56"),
        (Some("idle"), None, None, "Idle"),
        (
            Some("stuck"),
            Some("failed"),
            None,
            "Stuck: its last job failed",
        ),
        (
            Some("stuck"),
            Some("timeout"),
            None,
            "Stuck: its last job ran out of time",
        ),
        (
            Some("stuck"),
            Some("waited"),
            None,
            "Stuck: a job has waited over 10 minutes",
        ),
        (Some("stuck"), Some("later"), None, "Stuck"),
    ] {
        let fake = Arc::new(Fake::console());
        serve(&fake, "switchyard", |r| {
            r["state"] = state.into();
            r["cause"] = cause.into();
            r["idle_since"] = idle_since.into();
        });
        let rt = sheet(&fake, "switchyard");
        in_order(&rt, &["Switchyard", words, "Now"]);
    }
    let fake = Arc::new(Fake::console());
    serve(&fake, "switchyard", |r| {
        r["state"] = serde_json::Value::Null
    });
    let rt = sheet(&fake, "switchyard");
    assert!(!has(&rt, "sheet-state"));
}

#[test]
fn with_no_job_running_now_shows_the_roles_line_or_that_nothing_is() {
    let fake = Arc::new(Fake::console());
    let rt = sheet(&fake, "switchyard");
    in_order(
        &rt,
        &[
            "Now",
            "waiting on your answer to Q-2 before installing the boot service",
            "1 queued",
        ],
    );

    let fake = Arc::new(Fake::console());
    serve(&fake, "switchyard", |r| {
        r["doing"] = serde_json::Value::Null;
        r["waiting"] = serde_json::json!([]);
    });
    let rt = sheet(&fake, "switchyard");
    in_order(&rt, &["Now", "Nothing running", "1 queued", "Today"]);
    assert!(!texts(&rt).contains(&"Waiting on".to_owned()));
}

#[test]
fn running_jobs_show_one_line_each_oldest_first() {
    let fake = Arc::new(Fake::console());
    serve(&fake, "flywheel", |r| {
        r["running"] = serde_json::json!([
            {"subject": "newer", "started_at": 1_796_220_900_000_i64},
            {"subject": "older", "started_at": 1_796_219_700_000_i64},
        ]);
    });
    let rt = sheet(&fake, "flywheel");
    // The state counts from the earliest start.
    in_order(&rt, &["Working for 2 h", "older", "newer"]);
}

#[test]
fn a_closed_row_is_a_first_line_and_a_mark_and_a_press_opens_the_rest() {
    let fake = Arc::new(Fake::console());
    serve(&fake, "flywheel", |r| {
        r["posts"][0]["lines"] = serde_json::json!(["first", "second"]);
        r["posts"][0]["id"] = 20.into();
        r["posts"][0]["at"] = 1_796_219_880_000_i64.into();
        r["posts"][0]["kind"] = "decision".into();
        r["posts"][0]["decision"] = serde_json::json!({"id": "D-56-1", "ratified_by": "surveyor"});
    });
    let mut rt = sheet(&fake, "flywheel");
    let shown = texts(&rt);
    assert!(shown.contains(&"first".to_owned()));
    assert!(shown.contains(&"13:58 · Decision".to_owned()), "{shown:?}");
    assert!(
        !shown
            .iter()
            .any(|t| t.contains("second") || t.contains("ratified"))
    );
    press(&mut rt, "sheet-post-20");
    in_order(
        &rt,
        &[
            "first\nsecond",
            "13:58 · Decision",
            "D-56-1 · ratified by Surveyor",
        ],
    );
    press(&mut rt, "sheet-post-20");
    assert!(texts(&rt).contains(&"first".to_owned()));
}

#[test]
fn to_do_holds_commitments_and_repo_decisions_marked_when_fired_or_lapsed() {
    let fake = Arc::new(Fake::console());
    let mut rt = sheet(&fake, "flywheel");
    press(&mut rt, "sheet-tab-todo");
    in_order(
        &rt,
        &[
            "ticket:t-38:merged: start t-56",
            "ticket:t-58:parked: ask surveyor whether the plan covers the git watcher",
            "fired 1 hour ago",
            "ticket:*:parked:questions: read the questions and rule",
            "A worker never writes to the store directly; it goes through yardd.",
            "lapsed",
        ],
    );
    assert!(!texts(&rt).iter().any(|t| t.contains("tokens")));
    press(&mut rt, "sheet-commitment-C-5");
    in_order(&rt, &["1 fire, 0 tokens"]);
    press(&mut rt, "sheet-decision-P-1");
    in_order(&rt, &["example/yard · docs/design/worker.md"]);
}

#[test]
fn lessons_are_newest_first_under_the_weeks_count_marked_by_kind() {
    let fake = Arc::new(Fake::console());
    let mut rt = sheet(&fake, "flywheel");
    press(&mut rt, "sheet-tab-lessons");
    in_order(&rt, &["4 changed this week", "fact", "quirk", "command"]);
    assert_eq!(
        keys(&rt, "sheet-lesson-"),
        ["sheet-lesson-L-4", "sheet-lesson-L-2", "sheet-lesson-L-1"]
    );
    press(&mut rt, "sheet-lesson-L-2");
    in_order(&rt, &["tool:gh"]);
}

#[test]
fn each_empty_tab_says_so_in_words() {
    let fake = Arc::new(Fake::console());
    serve(&fake, "switchyard", |r| {
        for list in ["posts", "commitments", "repo_decisions", "lessons"] {
            r[list] = serde_json::json!([]);
        }
    });
    fake.serve(
        "/api/topics?state=any&role=switchyard",
        r#"{"topics": [], "total": 0}"#,
    );
    let mut rt = sheet(&fake, "switchyard");
    for (tab, words) in [
        ("sheet-tab-today", "No decisions or alerts today"),
        ("sheet-tab-threads", "No threads with you"),
        ("sheet-tab-todo", "Nothing to do"),
        ("sheet-tab-lessons", "No lessons yet"),
    ] {
        press(&mut rt, tab);
        assert!(texts(&rt).contains(&words.to_owned()), "{words}");
    }
}

/// A page of `ids` as `state=any&role=` answers, of 25 threads in all.
fn page(ids: std::ops::Range<i64>, next_before: Option<i64>) -> String {
    let rows: Vec<_> = ids
        .rev()
        .map(|id| {
            serde_json::json!({"id": id, "kind": "note", "title": format!("thread {id}"),
                "state": "closed", "at": id, "last_at": id, "last_id": id, "from": "owner",
                "last_from": "owner", "replies": 0})
        })
        .collect();
    serde_json::json!({"topics": rows, "next_before": next_before, "total": 25}).to_string()
}

#[test]
fn refresh_removes_gone_threads_and_obsolete_cursor_after_show_older() {
    let fake = Arc::new(Fake::console());
    let path = "/api/topics?state=any&role=flywheel";
    fake.serve(path, page(6..26, Some(6)));
    fake.serve(&format!("{path}&before=6"), page(1..6, Some(1)));
    fake.serve(&format!("{path}&before=1"), page(0..1, None));
    let mut rt = sheet(&fake, "flywheel");
    press(&mut rt, "sheet-tab-threads");
    scroll_to(&mut rt, "sheet-older");
    press(&mut rt, "sheet-older");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Sheet(s) if s.older_loaded > 0),
    );
    rt.update(|st, _| {
        tick(st);
    });
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Sheet(s) if s.reading.is_none()),
    );
    rt.frame(1.0 / 60.0);
    in_order(&rt, &["thread 25", "thread 6", "thread 5", "thread 1"]);
    assert!(has(&rt, "sheet-older"), "the next page remains available");
    scroll_to(&mut rt, "sheet-older");
    press(&mut rt, "sheet-older");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Sheet(s) if matches!(&s.read, Read::Ready(_, Some(page)) if page.topics.iter().any(|row| row.id == 0))),
    );
    rt.frame(1.0 / 60.0);
    assert!(
        texts(&rt).contains(&"thread 0".to_owned()),
        "Show older follows the refreshed cursor"
    );
    fake.serve(path, page(20..26, None));
    rt.update(|st, _| {
        tick(st);
    });
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Sheet(s) if s.reading.is_none()),
    );
    rt.frame(1.0 / 60.0);
    assert!(
        !has(&rt, "sheet-older"),
        "the list no longer has another page"
    );
    assert_eq!(
        read(&mut rt, |st| match st.top() {
            Screen::Sheet(Sheet {
                read: Read::Ready(_, Some(page)),
                ..
            }) => page.topics.iter().map(|row| row.id).collect::<Vec<_>>(),
            _ => Vec::new(),
        }),
        vec![25, 24, 23, 22, 21, 20],
        "only current threads remain"
    );
}

#[test]
fn threads_count_the_total_and_show_older_adds_the_next_page() {
    let fake = Arc::new(Fake::console());
    let path = "/api/topics?state=any&role=flywheel";
    fake.serve(path, page(6..26, Some(6)));
    fake.serve(&format!("{path}&before=6"), page(1..6, None));
    let mut rt = sheet(&fake, "flywheel");
    in_order(&rt, &["Threads", "25"]);
    press(&mut rt, "sheet-tab-threads");
    let read_rows = |st: &State| match st.top() {
        Screen::Sheet(Sheet {
            read: Read::Ready(_, Some(p)),
            ..
        }) => p.topics.len(),
        _ => 0,
    };
    assert_eq!(read(&mut rt, read_rows), 20);
    let role = crate::fixtures::roles::ROLES
        .iter()
        .find(|(name, _)| *name == "flywheel")
        .unwrap()
        .1;
    fake.hold_next_read("/api/roles/flywheel", role);
    rt.frame(11.0);
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Sheet(s) if s.reading.is_some()),
    );
    scroll_to(&mut rt, "sheet-older");
    press(&mut rt, "sheet-older");
    until(&mut rt, move |st| read_rows(st) == 25);
    fake.release_next_read();
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Sheet(s) if s.reading.is_none()),
    );
    assert_eq!(
        read(&mut rt, read_rows),
        25,
        "refresh keeps loaded older threads"
    );
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "sheet-older"), "no more to show");
    in_order(&rt, &["thread 25", "thread 6", "thread 5", "thread 1"]);
}

#[test]
fn older_threads_that_could_not_be_read_say_so_and_can_be_asked_again() {
    let fake = Arc::new(Fake::console());
    let path = "/api/topics?state=any&role=flywheel";
    fake.serve(path, page(6..26, Some(6)));
    fake.serve(&format!("{path}&before=6"), "{");
    let mut rt = sheet(&fake, "flywheel");
    press(&mut rt, "sheet-tab-threads");
    rt.update(|st, _| older(st, "flywheel"));
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Sheet(s) if s.older == Older::Failed),
    );
    rt.frame(1.0 / 60.0);
    assert!(texts(&rt).contains(&"Could not read older threads".to_owned()));
    assert!(has(&rt, "sheet-older"));
}

#[test]
fn threads_that_could_not_be_read_say_so_and_the_rest_shows() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/topics?state=any&role=flywheel", "{");
    let mut rt = sheet(&fake, "flywheel");
    in_order(&rt, &["t-38 Split the panes", "Threads", "To do"]);
    press(&mut rt, "sheet-tab-threads");
    in_order(&rt, &["Could not read it"]);
}

#[test]
fn a_thread_opens_and_the_sheet_has_no_message_button() {
    let fake = Arc::new(Fake::console());
    let mut rt = sheet(&fake, "flywheel");
    assert!(!has(&rt, "sheet-message"));
    press(&mut rt, "sheet-tab-threads");
    assert_eq!(
        keys(&rt, "sheet-thread-"),
        ["sheet-thread-215", "sheet-thread-100", "sheet-thread-102"]
    );
    in_order(&rt, &[&when(1_796_219_700_000)]);
    press(&mut rt, "sheet-thread-215");
    assert!(read(
        &mut rt,
        |st| matches!(st.top(), Screen::Thread(t) if t.id == 215)
    ));
}

/// Four threads the role is in: its Direct conversation, a thread inside it, a thread split out of
/// it, and a channel's thread. The first three all carry `direct_role`, as `yardd` sends it, so a
/// row's menu can follow only its `place` (t-1517).
fn menu_page() -> String {
    let row = |id: i64, title: &str, place: &str, direct_role: Option<&str>| {
        serde_json::json!({"id": id, "kind": "note", "title": title, "state": "open",
            "at": id, "last_at": id, "last_id": id, "from": "owner", "last_from": "owner",
            "replies": 0, "place": place, "direct_role": direct_role})
    };
    serde_json::json!({"topics": [
        row(300, "flywheel", "Direct", Some("flywheel")),
        row(301, "A thread inside", "Direct · flywheel", Some("flywheel")),
        row(302, "A channel thread", "#console", None),
        row(303, "A split thread", "flywheel", Some("flywheel")),
    ], "next_before": null, "total": 4})
    .to_string()
}

/// A long press on a row, as the touch path sends it (post_actions' helper, for a list row).
fn long_press_row(rt: &mut Runtime<State>, key: &str) {
    let [x, y, w, h] = rect(rt, key);
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.touch(1, TouchPhase::Started, x, y, 0.0);
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }
    rt.touch(1, TouchPhase::Ended, x, y, 0.8);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
}

#[test]
fn a_long_press_on_a_thread_row_opens_its_menu_as_an_inbox_row_does() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/topics?state=any&role=flywheel", menu_page());
    // A Direct conversation's own row opens no menu.
    let mut rt = sheet(&fake, "flywheel");
    press(&mut rt, "sheet-tab-threads");
    long_press_row(&mut rt, "sheet-thread-300");
    assert!(
        !has(&rt, "thread-actions-sheet"),
        "a conversation has no menu"
    );
    // A thread inside the conversation offers Move alone.
    let mut rt = sheet(&fake, "flywheel");
    press(&mut rt, "sheet-tab-threads");
    long_press_row(&mut rt, "sheet-thread-301");
    assert!(has(&rt, "thread-move"), "a thread inside offers Move");
    assert!(!has(&rt, "thread-rename") && !has(&rt, "thread-unsubscribe"));
    // A channel's thread offers the full menu, and so does one split out of the conversation: it
    // is its own thread, whatever its `direct_role` says.
    for row in ["sheet-thread-302", "sheet-thread-303"] {
        let mut rt = sheet(&fake, "flywheel");
        press(&mut rt, "sheet-tab-threads");
        long_press_row(&mut rt, row);
        for item in ["thread-move", "thread-rename", "thread-unsubscribe"] {
            assert!(has(&rt, item), "{row} lacks {item}");
        }
    }
}

#[test]
fn under_900_points_the_name_opens_the_sheet_as_a_screen_and_back_returns() {
    let fake = talked();
    let mut rt = direct_page(&fake, PHONE);
    let before = conversation(&rt);
    assert!(!before.is_empty());
    open_from_name(&mut rt);
    assert!(has(&rt, "back") && !has(&rt, "sheet-close"));
    assert!(!has(&rt, "channel-list"), "the sheet is its own screen");
    press(&mut rt, "back");
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(shown_and_pressed(&mut rt), (false, false));
    assert_eq!(conversation(&rt), before);
}

#[test]
fn on_a_wide_window_the_sheet_opens_beside_the_page_until_the_name_close_or_escape() {
    let fake = talked();
    for size in [NARROWEST_WIDE, MAC] {
        let mut rt = direct_page(&fake, size);
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
        let before = conversation(&rt);
        assert!(!before.is_empty());
        for shut in ["channel-about", "sheet-close", "escape"] {
            open_from_name(&mut rt);
            assert_eq!(shown_and_pressed(&mut rt), (true, true), "{shut}");
            assert!(has(&rt, "sheet-close") && !has(&rt, "back"));
            for _ in 0..40 {
                rt.frame(1.0 / 60.0);
            }
            beside_the_sheet(&rt);
            // Only a card a thread could have has a boundary that drags.
            assert_eq!(has(&rt, "thread-line"), size == MAC, "{size:?}");
            match shut {
                "escape" => send_key(&mut rt, Key::Escape),
                key => press(&mut rt, key),
            }
            for _ in 0..40 {
                rt.frame(1.0 / 60.0);
            }
            assert_eq!(shown_and_pressed(&mut rt), (false, false), "{shut}");
            assert_eq!(conversation(&rt), before, "{shut}");
        }
    }
}

/// The conversation is in view left of the sheet, not under it.
fn beside_the_sheet(rt: &Runtime<State>) {
    assert!(!conversation(rt).is_empty(), "the conversation stays");
    let [x, _, w, _] = element(rt, "channel-list").expect("the conversation").rect;
    let sheet = element(rt, "rail").expect("the sheet").rect;
    assert!(w > 0.0 && x + w <= sheet[0], "{x}+{w} under {sheet:?}");
}

#[test]
fn a_message_can_be_sent_from_the_page_with_the_sheet_open() {
    for size in [NARROWEST_WIDE, MAC] {
        let fake = talked();
        let mut rt = direct_page(&fake, size);
        open_from_name(&mut rt);
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
        beside_the_sheet(&rt);
        press(&mut rt, "compose-text");
        for c in "Good.".chars() {
            send_key(&mut rt, Key::Text(c.to_string()));
        }
        press(&mut rt, "compose-send");
        let sent = || {
            fake.written()
                .into_iter()
                .filter(|(_, url, _)| url == &format!("{KEPT}/api/topics"))
                .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
                .collect::<Vec<serde_json::Value>>()
        };
        for _ in 0..200 {
            if !sent().is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
            rt.frame(1.0 / 60.0);
        }
        let sent = sent();
        assert_eq!(sent.len(), 1, "{size:?}");
        assert_eq!(sent[0]["text"], "Good.");
        assert_eq!(sent[0]["to"], "flywheel");
        assert_eq!(shown_and_pressed(&mut rt), (true, true));
    }
}

/// [`talked`], with the conversation several screens long.
fn talked_at_length() -> Arc<Fake> {
    let fake = Arc::new(Fake::console());
    let page = include_str!("../../../../yard/console/fixtures/direct/coordinator.json");
    let mut page: serde_json::Value =
        serde_json::from_str(&page.replace("coordinator", "flywheel")).expect("the fixture");
    let first = page["topics"][0].clone();
    page["topics"] = (0..30)
        .map(|i| {
            let mut t = first.clone();
            t["id"] = (1000 + i).into();
            t["at"] = (1_796_214_000_000_u64 + i * 1000).into();
            t["title"] = format!("Question {i}").into();
            t["root_text"] = format!("Question {i}").into();
            // Words only: a picture is shorter in a narrower column.
            t["root_files"] = serde_json::json!([]);
            t
        })
        .collect::<Vec<_>>()
        .into();
    fake.serve("/api/direct/flywheel", page.to_string());
    fake
}

/// Presses `key` as [`press`] does, without first ending what is moving: that would take the
/// conversation back to its foot.
fn click(rt: &mut Runtime<State>, key: &str) {
    let [x, y, w, h] = element(rt, key).expect(key).visible;
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

#[test]
fn a_scrolled_conversation_is_where_it_was_after_the_sheet_closes() {
    let fake = talked_at_length();
    for size in [PHONE, NARROWEST_WIDE, MAC] {
        let mut rt = direct_page(&fake, size);
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
        let foot = conversation(&rt);
        let [x, y, w, h] = element(&rt, "channel-list").expect("the conversation").rect;
        rt.wheel(x + w / 2.0, y + h / 2.0, h * 1.5);
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        let before = conversation(&rt);
        assert_ne!(before, foot, "{size:?}: scrolled away from the foot");
        click(&mut rt, "channel-about");
        until(&mut rt, settled);
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
        assert!(shown_and_pressed(&mut rt).0, "{size:?}");
        click(&mut rt, if size == PHONE { "back" } else { "sheet-close" });
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(shown_and_pressed(&mut rt), (false, false), "{size:?}");
        assert_eq!(conversation(&rt), before, "{size:?}");
    }
}

#[test]
fn a_thread_of_the_direct_page_goes_over_the_sheet_and_closing_it_brings_the_sheet_back() {
    let fake = Arc::new(Fake::console());
    // The console's thread 215, as a Direct thread of flywheel's.
    let thread = include_str!("../../../../yard/console/fixtures/topics/215.json");
    fake.serve(
        "/api/topics/215",
        thread.replace("\"direct_role\": null", "\"direct_role\": \"flywheel\""),
    );
    for size in [PHONE, MAC] {
        let mut rt = direct_page(&fake, size);
        open_from_name(&mut rt);
        press(&mut rt, "sheet-tab-threads");
        press(&mut rt, "sheet-thread-215");
        until(&mut rt, thread_read(215));
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
        back(&mut rt);
        assert!(read(&mut rt, |st| matches!(
            st.top(),
            Screen::Sheet(s) if s.tab == Tab::Threads
        )));
    }
}

/// The role's list holding its standing topic, as yardd gives it: titled by the role, rooted
/// by yardd, with no text.
pub(super) fn standing_list() -> String {
    let mut list: serde_json::Value = serde_json::from_str(&page(90..91, None)).unwrap();
    list["topics"][0]["title"] = "flywheel".into();
    list["topics"][0]["from"] = "yardd".into();
    list["topics"][0]["root_text"] = "".into();
    list.to_string()
}

#[test]
fn another_roles_direct_thread_opens_as_an_ordinary_thread() {
    for size in [PHONE, MAC] {
        let fake = talked();
        let mut list: serde_json::Value = serde_json::from_str(&page(90..91, None)).unwrap();
        list["topics"][0]["title"] = "A design conversation".into();
        list["topics"][0]["from"] = "design".into();
        list["topics"][0]["root_text"] = "Please look".into();
        list["topics"][0]["place"] = "design".into();
        list["topics"][0]["subscribers"] = serde_json::json!(["owner", "design", "flywheel"]);
        fake.serve("/api/topics?state=any&role=flywheel", list.to_string());
        let mut rt = direct_page(&fake, size);
        open_from_name(&mut rt);
        press(&mut rt, "sheet-tab-threads");
        press(&mut rt, "sheet-thread-90");
        assert!(
            read(&mut rt, |st| st
                .open()
                .any(|s| matches!(s, Screen::Thread(t) if t.id == 90))),
            "{size:?}"
        );
    }
}

/// D-1480-1: the standing topic's row is the role's own conversation, so it opens the Direct page.
#[test]
fn the_standing_topics_row_opens_the_direct_page_and_back_returns_to_the_sheet() {
    // Flywheel's Direct page, whose standing topic is thread 90.
    let fake = talked();
    fake.serve("/api/topics?state=any&role=flywheel", standing_list());
    let mut rt = direct_page(&fake, PHONE);
    open_from_name(&mut rt);
    press(&mut rt, "sheet-tab-threads");
    press(&mut rt, "sheet-thread-90");
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        read(&mut rt, |st| matches!(
            st.top(),
            Screen::Channel(c) if c.place == Place::Role("flywheel".into())
        )),
        "the row opens the Direct page, not a thread screen"
    );
    back(&mut rt);
    assert!(read(&mut rt, |st| matches!(
        st.top(),
        Screen::Sheet(s) if s.role == "flywheel" && s.tab == Tab::Threads
    )));
}

/// From 900 points the Direct page is already beside the sheet: the standing row leaves both.
#[test]
fn from_900_points_the_standing_topics_row_opens_no_thread_screen() {
    let fake = talked();
    fake.serve("/api/topics?state=any&role=flywheel", standing_list());
    let mut rt = direct_page(&fake, MAC);
    open_from_name(&mut rt);
    press(&mut rt, "sheet-tab-threads");
    let depth = read(&mut rt, |st| st.depth());
    press(&mut rt, "sheet-thread-90");
    assert_eq!(read(&mut rt, |st| st.depth()), depth);
    assert!(read(&mut rt, |st| matches!(
        st.top(),
        Screen::Sheet(s) if s.role == "flywheel" && s.tab == Tab::Threads
    )));
}

/// The Direct page's read and the sheet's are apart: the standing row opens the page while its
/// read is still out, and after it failed.
#[test]
fn the_standing_topics_row_opens_the_direct_page_before_its_read_and_after_it_failed() {
    for failed in [false, true] {
        let fake = talked();
        fake.serve("/api/topics?state=any&role=flywheel", standing_list());
        if failed {
            fake.fail_reads("/api/direct/flywheel", Some(500));
        } else {
            fake.hold_reads("/api/direct/flywheel");
        }
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        tap(&mut rt, "role-flywheel");
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
        if failed {
            until(&mut rt, |st| {
                st.open().any(
                    |s| matches!(s, Screen::Channel(c) if matches!(c.read, channel::Read::Failed)),
                )
            });
        }
        press(&mut rt, "channel-about");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Sheet(s) if !matches!(s.read, Read::Loading)),
        );
        rt.frame(1.0 / 60.0);
        press(&mut rt, "sheet-tab-threads");
        press(&mut rt, "sheet-thread-90");
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
        assert!(
            read(&mut rt, |st| matches!(
                st.top(),
                Screen::Channel(c) if c.place == Place::Role("flywheel".into())
            )),
            "the Direct page, not a thread screen (read failed: {failed})"
        );
        fake.release_reads();
        back(&mut rt);
        assert!(read(&mut rt, |st| matches!(
            st.top(),
            Screen::Sheet(s) if s.role == "flywheel" && s.tab == Tab::Threads
        )));
    }
}

/// D-1426-1: a thread homed in a channel opens there, and the Direct page keeps its sheet.
#[test]
fn back_from_a_channels_thread_returns_to_the_direct_page_with_the_sheet_on_its_tab() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/topics?state=any&role=flywheel", page(50..51, None));
    let mut rt = direct_page(&fake, MAC);
    open_from_name(&mut rt);
    press(&mut rt, "sheet-tab-threads");
    press(&mut rt, "sheet-thread-50");
    until(&mut rt, thread_read(50));
    until(&mut rt, |st| {
        st.open()
            .any(|s| matches!(s, Screen::Channel(c) if matches!(c.place, Place::Channel(..))))
    });
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    assert!(read(&mut rt, |st| !st
        .open()
        .any(|s| matches!(s, Screen::Sheet(_)))));

    // The thread closes first, then the channel gives way to the Direct page.
    back(&mut rt);
    back(&mut rt);
    until(&mut rt, settled);
    assert_eq!(shown_and_pressed(&mut rt), (true, true));
    assert!(read(&mut rt, |st| matches!(
        st.top(),
        Screen::Sheet(s) if s.role == "flywheel" && s.tab == Tab::Threads
    )));
    assert!(has(&rt, "sheet-thread-50"));
}

#[test]
fn the_tabs_stay_on_one_line_with_three_digit_counts_at_the_largest_text_size() {
    let fake = Arc::new(Fake::console());
    serve(&fake, "flywheel", |r| {
        let lesson = r["lessons"][0].clone();
        r["lessons"] = (0..120)
            .map(|i| {
                let mut l = lesson.clone();
                l["id"] = format!("L-{i}").into();
                l
            })
            .collect::<Vec<_>>()
            .into();
    });
    fake.serve(
        "/api/topics?state=any&role=flywheel",
        r#"{"topics": [], "total": 345}"#,
    );
    let mut rt = sheet(&fake, "flywheel");
    for scale in crate::access_tests::SIZES {
        rt.set_system_text_scale(scale);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        let tops: Vec<i64> = ["today", "threads", "todo", "lessons"]
            .iter()
            .map(|t| element(&rt, &format!("sheet-tab-{t}")).expect(t).rect[1] as i64)
            .collect();
        assert!(tops.windows(2).all(|w| w[0] == w[1]), "{scale}: {tops:?}");
        // Each name is one line: no taller than a line of its size.
        for name in ["Today", "Threads", "To do", "Lessons"] {
            let tall = rt
                .elements()
                .into_iter()
                .find(|e| e.text.as_deref() == Some(name))
                .expect(name)
                .rect[3];
            assert!(tall < 24.0 * scale, "{name} at {scale}: {tall}");
        }
    }
    // At the largest size the last tab is off the side; swiping the tabs brings it in, and a
    // press on it opens its rows.
    scroll_to(&mut rt, "sheet-tabs");
    let whole = |rt: &Runtime<State>| {
        element(rt, "sheet-tab-lessons").is_some_and(|e| e.visible[2] >= e.rect[2])
    };
    assert!(!whole(&rt), "the tabs do not fit");
    for _ in 0..10 {
        if whole(&rt) {
            break;
        }
        swipe(&mut rt, "sheet-tabs", -250.0);
    }
    assert!(whole(&rt), "a swipe brings the last tab in");
    press(&mut rt, "sheet-tab-lessons");
    assert!(!keys(&rt, "sheet-lesson-").is_empty());
}

#[test]
fn the_sheet_is_drawn_on_the_phone_and_the_mac() {
    let fake = Arc::new(Fake::console());
    for (size, name) in [(PHONE, "sheet-phone"), (MAC, "sheet-mac")] {
        let mut rt = direct_page(&fake, size);
        open_from_name(&mut rt);
        compare(&mut rt, name);
        press(&mut rt, "sheet-tab-threads");
        compare(&mut rt, &format!("{name}-threads"));
        press(&mut rt, "sheet-tab-todo");
        press(&mut rt, "sheet-commitment-C-5");
        compare(&mut rt, &format!("{name}-todo"));
        press(&mut rt, "sheet-tab-lessons");
        compare(&mut rt, &format!("{name}-lessons"));
    }
}

#[test]
fn the_sheet_shows_the_default_the_placements_and_where_each_activation_runs() {
    let fake = Arc::new(Fake::console());
    let source = crate::fixtures::roles::ROLES
        .iter()
        .find(|(name, _)| *name == "flywheel")
        .unwrap()
        .1;
    let mut role: serde_json::Value = serde_json::from_str(source).unwrap();
    role["machines"] = serde_json::json!({
        "default_host": "box",
        "placements": [{"subject": "topic:10", "host": "mac", "generation": 2}],
        "active": [
            {"activation": 7, "subject": "improve", "machines": {
                "selected_host": "box", "actual_host": "box", "generation": 1,
                "account_label": "role account", "state": "running",
                "blocking_reason": null, "delivery_state": null}},
            {"activation": 8, "subject": "topic:10", "machines": {
                "selected_host": "mac", "actual_host": null, "generation": 2,
                "account_label": null, "state": "waiting for machine",
                "blocking_reason": null, "delivery_state": "waiting for machine"}},
        ],
    });
    fake.serve("/api/roles/flywheel", role.to_string());
    let words = texts(&sheet(&fake, "flywheel"));
    for line in [
        "Default machine box",
        "Thread 10",
        "selected machine mac · generation 2",
        "A-7 · improve",
        "selected machine box · actual machine box · running · no pending delivery · generation 1 · role account",
        "A-8 · Thread 10",
        "selected machine mac · actual machine unknown · waiting for machine · delivery waiting for machine · generation 2 · account unknown",
    ] {
        assert!(words.iter().any(|w| w == line), "{line}: {words:?}");
    }

    role["machines"]["default_host"] = serde_json::Value::Null;
    role["machines"]["hosts"] = serde_json::json!(["box", "mac"]);
    fake.serve("/api/roles/flywheel", role.to_string());
    let words = texts(&sheet(&fake, "flywheel"));
    let list = "New work: first free of box, mac";
    assert!(words.iter().any(|w| w == list), "{words:?}");
    assert!(
        !words.iter().any(|w| w.contains("Default machine")),
        "{words:?}"
    );
}
