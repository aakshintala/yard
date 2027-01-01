//! Search screen behavior and shared test helpers.

use std::sync::{Arc, Condvar, Mutex};

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};

use super::*;
use crate::client::{Answer, Fetch, NoAnswer};
use crate::fixtures::Fake;
use crate::ui_tests::{
    KEPT, PHONE, WIDE, compare, has, home_settled, kept, press, read, runtime, texts,
};

/// Draws frames until `done` holds. A read lands on the frame after it posts its answer, so
/// between frames the test waits on the post, or 5 ms when none comes: a change that needs
/// only another frame, with no post, is seen too. Fails after 10 s, naming `done`.
pub(super) fn until(rt: &mut Runtime<State>, done: impl Fn(&State) -> bool) {
    let start = std::time::Instant::now();
    loop {
        let seen = crate::ui::posted::count();
        rt.frame(1.0 / 60.0);
        if read(rt, &done) {
            rt.frame(1.0 / 60.0);
            return;
        }
        assert!(
            start.elapsed() < std::time::Duration::from_secs(10),
            "{} never held",
            std::any::type_name_of_val(&done)
        );
        crate::ui::posted::wait_past(seen, std::time::Duration::from_millis(5));
    }
}

pub(super) fn home(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt
}

pub(super) fn open(rt: &mut Runtime<State>, from: &str) {
    crate::ui_tests::tap(rt, from);
    rt.frame(1.0 / 60.0);
    assert!(
        read(rt, |st| matches!(st.top(), Screen::Search(_))),
        "{from} opens search"
    );
}

pub(super) fn typed(rt: &mut Runtime<State>, s: &str) {
    for c in s.chars() {
        press(rt, Key::Text(c.to_string()));
    }
}

/// Types `s` and waits for its answer.
pub(super) fn search(rt: &mut Runtime<State>, s: &str) {
    typed(rt, s);
    rt.frame(QUIET);
    until(rt, settled);
}

pub(super) fn searches(fake: &Fake) -> Vec<String> {
    fake.asked()
        .into_iter()
        .filter_map(|u| u.split_once("/api/search?").map(|(_, q)| q.to_owned()))
        .collect()
}

#[test]
fn thread_search_row_shows_queued_work_instead_of_the_matching_preview() {
    let fake = Arc::new(Fake::console());
    let mut page: Value = serde_json::from_str(crate::fixtures::search::SEARCH).unwrap();
    page["results"][0]["activity"] = json!([{"role":"flywheel", "state":"queued", "since":0}]);
    page["results"][1]["activity"] = json!([{"role":"switchyard", "state":"working", "since":0}]);
    // Held up on its machine: the reason, never "is working".
    page["results"][1]["role_machines"] = json!([{"role": "switchyard",
        "default_host": "box", "saved_override": null, "selected_host": "box",
        "generation": null, "sessions": [{"activation": 8, "machines": {
            "selected_host": "box", "actual_host": "box", "state": "stop pending",
            "blocking_reason": "waiting for confirmed termination",
            "delivery_state": null}}]}]);
    fake.serve("/api/search?q=box", page.to_string());
    let mut rt = home(&fake, PHONE);
    open(&mut rt, "bar-search");
    search(&mut rt, "box");
    let words = texts(&rt).join("\n");
    for line in [
        "Flywheel is waiting to start",
        "Switchyard: stop pending: waiting",
    ] {
        assert!(words.contains(line), "{line}: {words}");
    }
    assert!(!words.contains("is working"), "{words}");
}

#[test]
fn a_long_chip_sheet_on_the_phone_scrolls_to_its_last_row_and_a_drag_picks_nothing() {
    let fake = Arc::new(Fake::console());
    // Short, so the places do not all fit.
    let size = (PHONE.0, 420.0);
    let mut rt = home(&fake, size);
    open(&mut rt, "bar-search");
    let safe = [59.0, 0.0, 34.0, 0.0];
    rt.set_safe_area(safe);
    rt.frame(1.0 / 60.0);
    crate::ui_tests::click(&mut rt, "chip-in");
    let n = read(&mut rt, |st| {
        Search::options(Chip::In, home::nav_now(st)).len()
    });
    let last = format!("pick-in-{n}");
    let [_, top, _, height] = crate::ui_tests::rect(&rt, "picker-in-dialog");
    assert!(top >= safe[0] && top + height <= size.1 - safe[2]);
    let foot = |rt: &Runtime<State>| {
        let [_, y, _, h] = crate::ui_tests::rect(rt, &last);
        y + h
    };
    assert!(foot(&rt) > top + height, "the rows fit: nothing to scroll");
    for _ in 0..4 {
        let [x, y, w, h] = crate::ui_tests::rect(&rt, "picker-in-dialog");
        let (x, y) = (x + w / 2.0, y + h - 60.0);
        rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
        for step in 1..=8 {
            let at = y - 40.0 * step as f32;
            rt.touch(1, rune::TouchPhase::Moved, x, at, 0.05 * f64::from(step));
        }
        rt.touch(1, rune::TouchPhase::Ended, x, y - 320.0, 0.5);
        rt.settle_all();
        rt.frame(1.0 / 60.0);
    }
    assert!(has(&rt, "picker-in-dialog"), "a drag picked a row");
    assert!(foot(&rt) <= top + height, "{last} is not reached");
    crate::ui_tests::finger_tap(&mut rt, &last);
    assert!(!has(&rt, "picker-in-dialog"), "the sheet stays open");
    read(&mut rt, |st| {
        let want = Search::options(Chip::In, home::nav_now(st)).pop();
        assert_eq!(shown(st).unwrap().place, want, "{last} was not picked");
    });
}

fn ids(rt: &mut Runtime<State>) -> Vec<String> {
    read(rt, |st| {
        shown(st)
            .unwrap()
            .results
            .iter()
            .map(|f| match f {
                Found::Topic(t) => t.id.to_string(),
                Found::Ticket(t) => t.id.clone(),
                Found::Session(h) => super::super::session::hit_key(h),
            })
            .collect()
    })
}

pub(super) fn cmd(rt: &mut Runtime<State>, key: Key) {
    rt.key(KeyEvent {
        key,
        mods: Mods {
            cmd: true,
            ..Mods::default()
        },
    });
    rt.frame(1.0 / 60.0);
}

#[test]
fn search_opens_from_the_bar_tab_on_the_iphone_with_the_three_chips() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, PHONE);
    open(&mut rt, "bar-search");
    for chip in ["chip-kind", "chip-in", "chip-from"] {
        assert!(has(&rt, chip), "{chip}");
    }
    search(&mut rt, "box");
    assert_eq!(searches(&fake), ["q=box"]);
    assert_eq!(ids(&mut rt), ["30", "50", "t-56"]);
    compare(&mut rt, "search-390");
    rt.set_system_dark(true);
    rt.frame(1.0 / 60.0);
    compare(&mut rt, "search-390-dark");
}

#[test]
fn search_opens_from_the_left_column_and_command_k_on_the_mac_and_escape_closes_it() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, WIDE);
    open(&mut rt, "side-search");
    press(&mut rt, Key::Escape);
    assert!(!has(&rt, "search"), "Escape closes the panel");
    cmd(&mut rt, Key::Text("k".into()));
    assert!(has(&rt, "search"), "Command-K opens it");
    search(&mut rt, "box");
    let [_, _, w, _] = crate::ui_tests::rect(&rt, "search-capsule");
    assert!(w <= PANEL, "the panel is at most 640 wide");
    compare(&mut rt, "search-1200");
}

#[test]
fn the_app_asks_200_ms_after_the_last_key() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, PHONE);
    open(&mut rt, "bar-search");
    typed(&mut rt, "bo");
    rt.frame(0.15);
    typed(&mut rt, "x");
    rt.frame(0.15);
    assert!(
        searches(&fake).is_empty(),
        "a key starts the quiet time again"
    );
    rt.frame(0.06);
    until(&mut rt, settled);
    assert_eq!(
        searches(&fake),
        ["q=box"],
        "only the words after the last key are asked"
    );
}

#[test]
fn on_the_phone_search_opens_over_the_channel_and_back_returns_to_it() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, PHONE);
    crate::ui_tests::tap(&mut rt, "channel-eval");
    rt.frame(1.0 / 60.0);
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Channel(_))));
    open(&mut rt, "bar-search");
    assert_eq!(
        read(&mut rt, |st| shown(st).unwrap().place.clone()),
        Some(("eval".to_owned(), "Eval".to_owned())),
        "In starts set to the channel"
    );
    rt.update(|st, _| super::super::back(st));
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        read(&mut rt, |st| matches!(st.top(), Screen::Channel(_))),
        "Back returns to the channel, not Home"
    );
}

#[test]
fn a_thread_row_and_a_ticket_row_are_ruled() {
    let fake = Arc::new(Fake::console());
    for size in [PHONE, WIDE] {
        let mut rt = home(&fake, size);
        if size == PHONE {
            open(&mut rt, "bar-search");
        } else {
            cmd(&mut rt, Key::Text("k".into()));
        }
        search(&mut rt, "box");
        assert_eq!(ids(&mut rt).len(), 3);
        assert!(!has(&rt, "search-rule-0"), "no rule above the first row");
        assert!(has(&rt, "search-rule-1") && has(&rt, "search-rule-2"));
        assert!(!has(&rt, "search-rule-3"));
    }
}

/// The text of the field.
fn field_text(rt: &mut Runtime<State>) -> String {
    read(rt, |st| shown(st).unwrap().edit.text.clone())
}

#[test]
fn the_field_takes_at_most_200_bytes_and_a_paste_is_cut_at_a_whole_character() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, PHONE);
    open(&mut rt, "bar-search");
    typed(&mut rt, &"a".repeat(200));
    typed(&mut rt, "b");
    rt.frame(1.0 / 60.0);
    assert_eq!(
        field_text(&mut rt),
        "a".repeat(200),
        "a key past the limit adds nothing"
    );
    // A paste of 201 bytes lands in the field.
    let paste = |rt: &mut Runtime<State>, text: String| {
        rt.update(move |st, _| {
            let e = &mut find(st).unwrap().edit;
            e.text = text;
            e.set_caret(e.text.len());
        });
        rt.frame(1.0 / 60.0);
        field_text(rt)
    };
    assert_eq!(paste(&mut rt, "a".repeat(201)), "a".repeat(200));
    // A two-byte character that starts at byte 199 does not fit: the cut is before it.
    let at_the_edge = format!("{}é", "a".repeat(199));
    assert_eq!(at_the_edge.len(), 201);
    assert_eq!(paste(&mut rt, at_the_edge), "a".repeat(199));
    // One that ends at byte 200 fits.
    let fits = format!("{}é", "a".repeat(198));
    assert_eq!(paste(&mut rt, fits.clone()), fits);
}

/// Answers every search with 400, and counts them.
struct Refuse(Arc<Fake>, Mutex<usize>);

impl Fetch for Refuse {
    fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
        if url.contains("/api/search") {
            *self.1.lock().unwrap() += 1;
            return Ok(Answer {
                status: 400,
                body: r#"{"error":"bad_request"}"#.into(),
            });
        }
        self.0.get(url)
    }
}

#[test]
fn a_search_the_console_refuses_for_length_says_so_and_offers_no_retry() {
    let refuse = Arc::new(Refuse(Arc::new(Fake::console()), Mutex::new(0)));
    let mut rt = crate::ui_tests::headless(
        crate::ui::app(
            Arc::clone(&refuse) as _,
            kept(KEPT),
            crate::ui_tests::device(PHONE, crate::profile::Profile::None),
        ),
        PHONE,
    );
    rt.frame(0.0);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    open(&mut rt, "bar-search");
    search(&mut rt, "box");
    assert!(has(&rt, "search-too-long"));
    assert!(
        texts(&rt)
            .iter()
            .any(|t| t == "Search is limited to 200 bytes")
    );
    assert!(!has(&rt, "search-error") && !has(&rt, "search-try-again"));
    rt.frame(1.0);
    assert_eq!(*refuse.1.lock().unwrap(), 1, "it is not asked again");
}

/// Holds the ask for `q=bo` until let through, then answers it with no results.
struct Held {
    fake: Arc<Fake>,
    open: Mutex<bool>,
    opened: Condvar,
}

impl Fetch for Held {
    fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
        if url.ends_with("q=bo") {
            let open = self.open.lock().unwrap();
            drop(self.opened.wait_while(open, |o| !*o));
            return Ok(Answer {
                status: 200,
                body: r#"{"results":[],"next_before":null}"#.into(),
            });
        }
        self.fake.get(url)
    }
}

/// The app on the phone reading through [`Held`], with Home read.
fn held_app() -> (Runtime<State>, Arc<Held>) {
    let held = Arc::new(Held {
        fake: Arc::new(Fake::console()),
        open: Mutex::new(false),
        opened: Condvar::new(),
    });
    let mut rt = crate::ui_tests::headless(
        crate::ui::app(
            Arc::clone(&held) as _,
            kept(KEPT),
            crate::ui_tests::device(PHONE, crate::profile::Profile::None),
        ),
        PHONE,
    );
    rt.frame(0.0);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    (rt, held)
}

#[test]
fn an_answer_to_an_older_ask_is_dropped() {
    let (mut rt, held) = held_app();
    open(&mut rt, "bar-search");
    typed(&mut rt, "bo");
    rt.frame(QUIET);
    let landed = read(&mut rt, |st| st.landed);
    typed(&mut rt, "x");
    rt.frame(QUIET);
    until(&mut rt, |st| st.landed == landed + 1);
    assert_eq!(ids(&mut rt), ["30", "50", "t-56"]);
    // The ask for "bo" lands after the one for "box": it changes nothing.
    *held.open.lock().unwrap() = true;
    held.opened.notify_all();
    until(&mut rt, |st| st.landed == landed + 2);
    assert_eq!(ids(&mut rt), ["30", "50", "t-56"]);
}

/// The nav with Eval hidden.
fn hidden_eval(fake: &Fake) {
    let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
    nav["works"][0]["hidden"] = json!(true);
    fake.serve("/api/nav", nav.to_string());
}

#[test]
fn the_pickers_list_what_the_nav_read_and_any_clears_a_chip() {
    let fake = Arc::new(Fake::console());
    hidden_eval(&fake);
    let mut rt = home(&fake, PHONE);
    open(&mut rt, "bar-search");
    search(&mut rt, "box");
    crate::ui_tests::tap(&mut rt, "chip-in");
    rt.frame(1.0 / 60.0);
    let shown = texts(&rt);
    for name in ["Any", "General", "Eval", "Flaky tests", "Surveyor's page"] {
        assert!(
            shown.iter().any(|t| t == name),
            "In lists {name}: {shown:?}"
        );
    }
    // Any, General, then Eval, hidden on Home.
    crate::ui_tests::tap(&mut rt, "pick-in-2");
    rt.frame(QUIET);
    until(&mut rt, settled);
    assert_eq!(searches(&fake).last().unwrap(), "q=box&in=eval");
    assert!(texts(&rt).iter().any(|t| t == "In: Eval"));
    crate::ui_tests::tap(&mut rt, "chip-from");
    rt.frame(1.0 / 60.0);
    let shown = texts(&rt);
    for name in ["Any", "Surveyor", "Design", "You"] {
        assert!(
            shown.iter().any(|t| t == name),
            "From lists {name}: {shown:?}"
        );
    }
    let owner = read(&mut rt, |st| {
        Search::options(Chip::From, home::nav_now(st)).len()
    });
    crate::ui_tests::tap(&mut rt, &format!("pick-from-{owner}"));
    rt.frame(QUIET);
    until(&mut rt, settled);
    assert_eq!(searches(&fake).last().unwrap(), "q=box&in=eval&from=owner");
    crate::ui_tests::tap(&mut rt, "chip-in");
    rt.frame(1.0 / 60.0);
    crate::ui_tests::tap(&mut rt, "pick-in-0");
    rt.frame(QUIET);
    until(&mut rt, settled);
    assert_eq!(searches(&fake).last().unwrap(), "q=box&from=owner");
}

#[test]
fn on_the_mac_a_chip_opens_a_menu() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, WIDE);
    open(&mut rt, "side-search");
    crate::ui_tests::tap(&mut rt, "chip-kind");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "chip-kind-menu"));
    crate::ui_tests::tap(&mut rt, "pick-kind-2");
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "chip-kind-menu"));
    crate::ui_tests::tap(&mut rt, "search-field");
    typed(&mut rt, "box");
    rt.frame(QUIET);
    until(&mut rt, settled);
    assert_eq!(searches(&fake), ["q=box&kind=ticket&in=general"]);
}

#[test]
fn nothing_found_says_so_with_the_chips_set() {
    let fake = Arc::new(Fake::console());
    fake.serve(
        "/api/search?q=box&kind=ticket",
        r#"{"results":[],"next_before":null}"#,
    );
    let mut rt = home(&fake, PHONE);
    open(&mut rt, "bar-search");
    crate::ui_tests::tap(&mut rt, "chip-kind");
    rt.frame(1.0 / 60.0);
    crate::ui_tests::tap(&mut rt, "pick-kind-2");
    rt.frame(1.0 / 60.0);
    crate::ui_tests::tap(&mut rt, "search-field");
    search(&mut rt, "box");
    let shown = texts(&rt);
    assert!(shown.iter().any(|t| t == "Nothing matches"), "{shown:?}");
    assert!(shown.iter().any(|t| t == "Kind: Tickets"), "{shown:?}");
}

fn find_count(rt: &mut Runtime<State>) -> String {
    crate::ui_tests::on_screen(rt)
        .into_iter()
        .find(|e| e.key.as_deref() == Some("find-count"))
        .and_then(|e| e.text)
        .unwrap_or_default()
}

/// The thread's read has landed.
fn thread_ready(st: &State) -> bool {
    st.open()
        .any(|s| matches!(s, Screen::Thread(t) if matches!(t.read, thread::Read::Ready(_))))
}

#[test]
fn a_thread_opens_at_its_first_match_marks_the_words_and_steps_through_them() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, PHONE);
    open(&mut rt, "bar-search");
    search(&mut rt, "the box");
    crate::ui_tests::tap(&mut rt, "result-30");
    until(&mut rt, thread_ready);
    assert_eq!(find_count(&mut rt), "1 of 4");
    assert!(
        fake.asked()
            .iter()
            .any(|u| u.ends_with("/api/topics/30?q=the%20box"))
    );
    assert!(has(&rt, "post-30") && has(&rt, "mark-30-0"));
    assert!(has(&rt, "find-previous") && has(&rt, "find-next") && has(&rt, "find-close"));
    crate::ui_tests::tap(&mut rt, "find-next");
    rt.frame(1.0 / 60.0);
    assert_eq!(find_count(&mut rt), "2 of 4");
    crate::ui_tests::tap(&mut rt, "find-previous");
    rt.frame(1.0 / 60.0);
    crate::ui_tests::tap(&mut rt, "find-previous");
    rt.frame(1.0 / 60.0);
    assert_eq!(
        find_count(&mut rt),
        "4 of 4",
        "Previous from the first goes to the last"
    );
    assert!(
        rt.accessibility_json().to_string().contains("4 of 4"),
        "the count is in the accessibility tree"
    );
    crate::ui_tests::tap(&mut rt, "find-close");
    rt.frame(1.0 / 60.0);
    assert!(
        !has(&rt, "find-bar") && !has(&rt, "mark-30-0"),
        "Close removes bar and marks"
    );
}

#[test]
fn on_the_mac_a_thread_opens_in_the_rail_beside_its_home() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, WIDE);
    open(&mut rt, "side-search");
    search(&mut rt, "box");
    crate::ui_tests::tap(&mut rt, "result-30");
    until(&mut rt, thread_ready);
    // A picked result goes to its thread's home, the thread beside it (D-1004-1).
    until(&mut rt, |st| {
        st.open().any(|s| matches!(s, Screen::Channel(_)))
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(find_count(&mut rt), "1 of 4");
    assert!(
        has(&rt, "rail") && !has(&rt, "search"),
        "the thread's home takes the main column"
    );
}

/// Thread 30 as the console answers a search for `q`: `matches` for it, `title` for its
/// title and `long` for the text of its first post when given.
fn found(fake: &Fake, q: &str, title: &str, matches: Value, long: Option<String>) {
    let (_, body) = crate::fixtures::thread::THREADS
        .iter()
        .find(|(id, _)| *id == 30)
        .unwrap();
    let mut thread: Value = serde_json::from_str(body).unwrap();
    thread["title"] = json!(title);
    thread["matches"] = matches;
    if let Some(long) = long {
        thread["posts"][0]["text"] = json!(long);
    }
    fake.serve(
        &format!("/api/topics/30?q={}", q.replace(' ', "%20")),
        thread.to_string(),
    );
}

/// Opens thread 30 from search for `q`, as the row does, and waits for its read.
fn open_found(rt: &mut Runtime<State>, q: &str) {
    let (origin, q) = (KEPT.to_owned(), q.to_owned());
    rt.update(move |st, _| thread::open_found(st, origin, 30, "Title".into(), &q));
    until(rt, thread_ready);
}

#[test]
fn a_title_only_hit_opens_at_the_newest_posts_and_says_it_matched_the_title() {
    let fake = Arc::new(Fake::console());
    found(
        &fake,
        "merge queue",
        "Moving the merge queue",
        json!([]),
        None,
    );
    // The search answers with thread 30 as a hit on its title alone: no post matches.
    let mut all: Value = serde_json::from_str(crate::fixtures::search::SEARCH).unwrap();
    let mut hit = all["results"][0].clone();
    hit["matches"] = json!(0);
    hit["in_title"] = json!(true);
    hit["title"] = json!("Moving the merge queue");
    all["results"] = json!([hit]);
    fake.serve("/api/search?q=merge%20queue", all.to_string());
    let mut rt = home(&fake, PHONE);
    open(&mut rt, "bar-search");
    search(&mut rt, "merge queue");
    assert_eq!(
        ids(&mut rt),
        ["30"],
        "the title-only hit stays in the results"
    );
    crate::ui_tests::tap(&mut rt, "result-30");
    until(&mut rt, thread_ready);
    rt.frame(1.0 / 60.0);
    assert_eq!(find_count(&mut rt), "Matched the title");
    assert!(
        !texts(&rt)
            .iter()
            .any(|t| t.contains("Moving the merge queue")),
        "the thread draws no title (D-734-1)"
    );
    assert!(!has(&rt, "mark-30-0"), "no post is marked");
    for key in ["find-previous", "find-next"] {
        let off = crate::ui_tests::on_screen(&rt)
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .is_some_and(|e| e.disabled);
        assert!(off, "{key} is off: no post to step to");
    }
    // The default window: the newest post is in it.
    assert!(has(&rt, "post-38"));
}

#[test]
fn a_title_that_holds_only_some_of_the_words_is_not_a_title_hit() {
    let fake = Arc::new(Fake::console());
    // "merge" is in the title, "tests" would be in a post, and no post holds both.
    found(
        &fake,
        "merge tests",
        "Moving the merge queue",
        json!([]),
        None,
    );
    let mut rt = home(&fake, PHONE);
    open_found(&mut rt, "merge tests");
    rt.frame(1.0 / 60.0);
    assert_eq!(find_count(&mut rt), "No matches");
}

#[test]
fn a_hit_on_the_posts_alone_marks_the_posts() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, PHONE);
    open_found(&mut rt, "tests");
    rt.frame(1.0 / 60.0);
    assert_eq!(find_count(&mut rt), "1 of 1");
    assert!(has(&rt, "mark-32-0"));
}

#[test]
fn a_hit_on_the_title_and_the_posts_opens_at_the_first_post_and_marks_it() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, PHONE);
    open_found(&mut rt, "box");
    rt.frame(1.0 / 60.0);
    assert_eq!(find_count(&mut rt), "1 of 4");
    assert!(has(&rt, "mark-30-0"));
}

#[test]
fn a_match_past_the_fold_of_a_long_post_opens_the_post_whole_and_marked() {
    let fake = Arc::new(Fake::console());
    let long = format!("{} zebra", "word ".repeat(600));
    found(&fake, "zebra", "Long", json!([30]), Some(long));
    let mut rt = home(&fake, PHONE);
    open_found(&mut rt, "zebra");
    rt.frame(1.0 / 60.0);
    assert_eq!(find_count(&mut rt), "1 of 1");
    assert!(has(&rt, "mark-30-0"), "the word past the fold is marked");
    assert!(has(&rt, "more-30"), "the post can be folded again");
}

/// `n` threads that hold "box", from `from` down.
fn page(from: u64, n: u64, next: Option<&str>) -> String {
    let all: Value = serde_json::from_str(crate::fixtures::search::SEARCH).unwrap();
    let results: Vec<Value> = (from..from + n)
        .map(|id| {
            let mut t = all["results"][0].clone();
            t["id"] = json!(id);
            t["title"] = json!(format!("Thread {id} about the box"));
            t
        })
        .collect();
    json!({"results": results, "next_before": next}).to_string()
}

/// Two pages for "box": 20 threads from 100, then 3 from 200.
fn two_pages(fake: &Fake) {
    two_pages_in(fake, "");
}

/// Two pages for "box" searched with `scope` (`&in=<place>`, or none for everywhere).
fn two_pages_in(fake: &Fake, scope: &str) {
    fake.serve(
        &format!("/api/search?q=box{scope}"),
        page(100, 20, Some("c1")),
    );
    fake.serve(
        &format!("/api/search?q=box{scope}&before=c1"),
        page(200, 3, None),
    );
}

fn result_count(st: &State) -> usize {
    shown(st).map_or(0, |s| s.results.len())
}

#[test]
fn the_next_page_is_read_on_reaching_the_end() {
    let fake = Arc::new(Fake::console());
    two_pages(&fake);
    let mut rt = home(&fake, PHONE);
    open(&mut rt, "bar-search");
    search(&mut rt, "box");
    assert_eq!(ids(&mut rt).len(), 20);
    assert_eq!(searches(&fake), ["q=box"], "the end is not reached yet");
    rt.wheel(195.0, 600.0, -20_000.0);
    until(&mut rt, |st| result_count(st) == 23);
    assert_eq!(searches(&fake), ["q=box", "q=box&before=c1"]);
    // The last page has no next: nothing more is asked or drawn.
    for _ in 0..10 {
        rt.wheel(195.0, 600.0, -600.0);
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(searches(&fake).len(), 2);
    assert!(!has(&rt, "search-more"));
}

#[test]
fn the_next_page_is_read_on_focusing_the_last_row_with_the_keyboard() {
    let fake = Arc::new(Fake::console());
    // The Mac opens on General, so Search starts in it.
    two_pages_in(&fake, "&in=general");
    let mut rt = home(&fake, WIDE);
    open(&mut rt, "side-search");
    search(&mut rt, "box");
    let focused = |rt: &Runtime<State>| {
        crate::ui_tests::on_screen(rt)
            .into_iter()
            .find(|e| e.focused)
            .and_then(|e| e.key)
    };
    // Tab walks the chips and then the rows to the last one.
    for _ in 0..40 {
        if focused(&rt).as_deref() == Some("result-119") {
            break;
        }
        press(&mut rt, Key::Tab);
        if focused(&rt).as_deref() == Some("result-100") {
            assert_eq!(searches(&fake).len(), 1, "the first row does not ask");
        }
    }
    assert_eq!(focused(&rt).as_deref(), Some("result-119"));
    until(&mut rt, |st| result_count(st) == 23);
    assert_eq!(
        searches(&fake),
        ["q=box&in=general", "q=box&in=general&before=c1"]
    );
}

#[test]
fn the_next_page_is_read_when_voiceover_focuses_the_last_row() {
    let fake = Arc::new(Fake::console());
    two_pages(&fake);
    let mut rt = home(&fake, PHONE);
    open(&mut rt, "bar-search");
    search(&mut rt, "box");
    assert!(rt.accessibility_action("result-118", rune::rune_a11y::Action::Focus, None));
    rt.frame(1.0 / 60.0);
    assert_eq!(
        searches(&fake).len(),
        1,
        "a row before the last does not ask"
    );
    assert!(rt.accessibility_action("result-119", rune::rune_a11y::Action::Focus, None));
    until(&mut rt, |st| result_count(st) == 23);
    assert_eq!(searches(&fake), ["q=box", "q=box&before=c1"]);
}

#[test]
fn a_next_page_that_fails_says_so_and_asks_again_on_try_again() {
    let fake = Arc::new(Fake::console());
    two_pages(&fake);
    fake.serve("/api/search?q=box&before=c1", "{");
    let mut rt = home(&fake, PHONE);
    open(&mut rt, "bar-search");
    search(&mut rt, "box");
    rt.wheel(195.0, 600.0, -20_000.0);
    until(&mut rt, |st| shown(st).is_some_and(|s| s.more_failed));
    rt.frame(1.0 / 60.0);
    assert!(texts(&rt).iter().any(|t| t == "Could not load more"));
    assert!(has(&rt, "search-more-retry"));
    assert_eq!(result_count_of(&mut rt), 20);
    // Reaching the end again does not ask again by itself.
    rt.wheel(195.0, 600.0, -600.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(searches(&fake).len(), 2);
    fake.serve("/api/search?q=box&before=c1", page(200, 3, None));
    crate::ui_tests::tap(&mut rt, "search-more-retry");
    until(&mut rt, |st| result_count(st) == 23);
    assert!(!has(&rt, "search-more-error"));
}

fn result_count_of(rt: &mut Runtime<State>) -> usize {
    read(rt, result_count)
}

fn row(rt: &mut Runtime<State>) -> Option<usize> {
    read(rt, |st| shown(st).and_then(|s| s.sel))
}

#[test]
fn on_the_mac_up_and_down_move_through_the_rows_and_return_opens_one() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, WIDE);
    open(&mut rt, "side-search");
    search(&mut rt, "box");
    assert_eq!(row(&mut rt), None, "the field has the focus");
    press(&mut rt, Key::Down);
    assert_eq!(row(&mut rt), Some(0));
    press(&mut rt, Key::Down);
    press(&mut rt, Key::Up);
    assert_eq!(row(&mut rt), Some(0));
    press(&mut rt, Key::Up);
    assert_eq!(
        row(&mut rt),
        None,
        "Up from the first row goes back to the field"
    );
    for _ in 0..5 {
        press(&mut rt, Key::Down);
    }
    assert_eq!(row(&mut rt), Some(2), "Down stops at the last row");
    press(&mut rt, Key::Up);
    press(&mut rt, Key::Up);
    press(&mut rt, Key::Enter);
    until(&mut rt, thread_ready);
    assert!(
        has(&rt, "rail"),
        "Return opens the row's thread in the rail"
    );
    assert!(read(
        &mut rt,
        |st| matches!(st.top(), Screen::Thread(t) if t.id == 30)
    ));
}

#[test]
fn on_the_mac_down_to_the_last_row_reads_the_next_page() {
    let fake = Arc::new(Fake::console());
    // The Mac opens on General, so Search starts in it.
    two_pages_in(&fake, "&in=general");
    let mut rt = home(&fake, WIDE);
    open(&mut rt, "side-search");
    search(&mut rt, "box");
    for _ in 0..19 {
        press(&mut rt, Key::Down);
    }
    assert_eq!(row(&mut rt), Some(18));
    assert_eq!(searches(&fake).len(), 1, "not yet at the last row");
    press(&mut rt, Key::Down);
    until(&mut rt, |st| result_count(st) == 23);
    assert_eq!(
        searches(&fake),
        ["q=box&in=general", "q=box&in=general&before=c1"]
    );
}

#[test]
fn typing_again_leaves_the_rows() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, WIDE);
    open(&mut rt, "side-search");
    search(&mut rt, "box");
    press(&mut rt, Key::Down);
    assert_eq!(row(&mut rt), Some(0));
    typed(&mut rt, "e");
    assert_eq!(row(&mut rt), None);
}

#[test]
fn a_ticket_result_opens_its_page() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, PHONE);
    open(&mut rt, "bar-search");
    search(&mut rt, "box");
    crate::ui_tests::tap(&mut rt, "result-t-56");
    rt.frame(1.0 / 60.0);
    assert!(read(
        &mut rt,
        |st| matches!(st.top(), Screen::Ticket(t) if t.id == "t-56")
    ));
}

#[test]
fn an_answer_that_lands_while_the_words_are_changing_is_dropped() {
    let (mut rt, held) = held_app();
    open(&mut rt, "bar-search");
    typed(&mut rt, "bo");
    rt.frame(QUIET);
    let landed = read(&mut rt, |st| st.landed);
    // The ask for "bo" is out; a key comes, and its answer lands before the next ask.
    typed(&mut rt, "x");
    *held.open.lock().unwrap() = true;
    held.opened.notify_all();
    until(&mut rt, |st| st.landed == landed + 1);
    assert!(
        read(&mut rt, |st| !matches!(
            shown(st).unwrap().read,
            Read::Ready
        )),
        "the answer to the older words is not drawn under the new ones"
    );
    rt.frame(QUIET);
    until(&mut rt, settled);
    assert_eq!(ids(&mut rt), ["30", "50", "t-56"]);
}

#[test]
fn an_answer_to_a_closed_search_does_not_change_the_next_one() {
    let (mut rt, held) = held_app();
    open(&mut rt, "bar-search");
    typed(&mut rt, "bo");
    rt.frame(QUIET);
    let landed = read(&mut rt, |st| st.landed);
    press(&mut rt, Key::Escape);
    open(&mut rt, "bar-search");
    // Two keys and the ask: the same count of asks as the closed search had made.
    typed(&mut rt, "bx");
    rt.frame(QUIET);
    until(&mut rt, |st| st.landed == landed + 1);
    assert_eq!(ids(&mut rt), ["30", "50", "t-56"]);
    *held.open.lock().unwrap() = true;
    held.opened.notify_all();
    until(&mut rt, |st| st.landed == landed + 2);
    assert_eq!(
        ids(&mut rt),
        ["30", "50", "t-56"],
        "the closed search's answer is not this one's"
    );
}

/// Search opened before Home's nav read lands: its pickers list the nav once it has.
#[test]
fn a_picker_lists_the_nav_that_landed_after_search_opened() {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| open_search(st));
    assert!(read(&mut rt, |st| home::nav_now(st).is_none()));
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, |st| home::nav_now(st).is_some());
    crate::ui_tests::tap(&mut rt, "chip-in");
    rt.frame(1.0 / 60.0);
    let shown = texts(&rt);
    for name in ["General", "Flaky tests", "Surveyor's page"] {
        assert!(
            shown.iter().any(|t| t == name),
            "In lists {name}: {shown:?}"
        );
    }
}

fn open_search(st: &mut State) {
    super::open(st);
}

#[test]
fn command_k_keeps_the_panel_open_under_a_thread_in_the_rail() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, WIDE);
    open(&mut rt, "side-search");
    search(&mut rt, "box");
    crate::ui_tests::tap(&mut rt, "result-30");
    until(&mut rt, thread_ready);
    cmd(&mut rt, Key::Text("k".into()));
    let (text, n) = read(&mut rt, |st| {
        let s = shown(st).unwrap();
        (s.edit.text.clone(), s.results.len())
    });
    assert_eq!((text.as_str(), n), ("box", 3), "the panel is as it was");
    assert!(has(&rt, "rail"), "the thread stays open");
}

#[test]
fn opened_from_a_channel_or_a_role_in_sets_to_it() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, WIDE);
    crate::ui_tests::tap(&mut rt, "channel-eval");
    rt.frame(1.0 / 60.0);
    cmd(&mut rt, Key::Text("k".into()));
    assert_eq!(
        read(&mut rt, |st| shown(st).unwrap().place.clone()),
        Some(("eval".to_owned(), "Eval".to_owned()))
    );
    search(&mut rt, "box");
    assert_eq!(searches(&fake).last().unwrap(), "q=box&in=eval");
    press(&mut rt, Key::Escape);
    crate::ui_tests::tap(&mut rt, "role-surveyor");
    rt.frame(1.0 / 60.0);
    cmd(&mut rt, Key::Text("k".into()));
    assert_eq!(
        read(&mut rt, |st| shown(st).unwrap().place.clone()),
        Some(("role:surveyor".to_owned(), "Surveyor's page".to_owned()))
    );
    assert!(texts(&rt).iter().any(|t| t == "In: Surveyor's page"));
}

#[test]
fn the_mac_search_capsule_sits_under_yard_and_its_health_dot() {
    let fake = Arc::new(Fake::console());
    let rt = home(&fake, WIDE);
    let [title_x, title_y, title_w, title_h] = crate::ui_tests::rect(&rt, "home-title");
    let [dot_x, dot_y, _, dot_h] = crate::ui_tests::rect(&rt, "home-health");
    let [_, capsule_y, _, capsule_h] = crate::ui_tests::rect(&rt, "side-search");
    assert!(title_x + title_w <= dot_x, "the dot is after \"Yard\"");
    let foot = (title_y + title_h).max(dot_y + dot_h);
    assert!(foot <= capsule_y);
    assert!(capsule_y - foot < 16.0, "right under them");
    assert!(capsule_h <= 36.0, "a capsule, not a row");
    let [_, needs_y, _, _] = crate::ui_tests::rect(&rt, "recent");
    assert!(capsule_y < needs_y);
}

#[test]
fn a_role_with_no_direct_row_is_in_both_pickers() {
    let fake = Arc::new(Fake::console());
    let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
    nav["roles"]["scout"] = nav["roles"]["design"].clone();
    fake.serve("/api/nav", nav.to_string());
    let mut rt = home(&fake, PHONE);
    open(&mut rt, "bar-search");
    for chip in ["chip-in", "chip-from"] {
        crate::ui_tests::tap(&mut rt, chip);
        rt.frame(1.0 / 60.0);
        let shown = texts(&rt);
        let name = if chip == "chip-in" {
            "Scout's page"
        } else {
            "Scout"
        };
        assert_eq!(
            shown.iter().filter(|t| *t == name).count(),
            1,
            "{chip} lists {name} once: {shown:?}"
        );
        let design = if chip == "chip-in" {
            "Design's page"
        } else {
            "Design"
        };
        assert_eq!(
            shown.iter().filter(|t| *t == design).count(),
            1,
            "a role with a Direct row is listed once"
        );
        crate::ui_tests::tap(
            &mut rt,
            if chip == "chip-in" {
                "pick-in-0"
            } else {
                "pick-from-0"
            },
        );
        rt.frame(1.0 / 60.0);
    }
}

#[test]
fn a_space_after_the_words_starts_the_quiet_time_again() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, PHONE);
    open(&mut rt, "bar-search");
    typed(&mut rt, "box");
    rt.frame(0.15);
    typed(&mut rt, " ");
    rt.frame(0.15);
    assert!(
        searches(&fake).is_empty(),
        "a trailing space is a key: 150 ms after it is too soon"
    );
    rt.frame(0.06);
    until(&mut rt, settled);
    assert_eq!(searches(&fake), ["q=box"]);
}

#[test]
fn pressing_a_set_chip_s_cross_clears_it_in_one_press() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, PHONE);
    open(&mut rt, "bar-search");
    assert!(!has(&rt, "chip-kind-clear"), "an unset chip has no cross");
    crate::ui_tests::tap(&mut rt, "chip-kind");
    rt.frame(1.0 / 60.0);
    crate::ui_tests::tap(&mut rt, "pick-kind-2");
    rt.frame(1.0 / 60.0);
    assert!(texts(&rt).iter().any(|t| t == "Kind: Tickets"));
    crate::ui::icons::assert_glyph(&rt, "chip-kind-clear", "Clear Kind");
    crate::ui_tests::tap(&mut rt, "chip-kind-clear");
    rt.frame(1.0 / 60.0);
    assert!(read(&mut rt, |st| shown(st).unwrap().kind.is_none()));
    assert!(!has(&rt, "chip-kind-clear"));
    assert!(!read(&mut rt, |st| shown(st).unwrap().picker.is_some()));
}

/// A window of `width` points with a thread open in the rail over a search for "box".
fn rail_over_search(width: f32) -> Runtime<State> {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, (width, 800.0));
    open(&mut rt, "side-search");
    search(&mut rt, "box");
    crate::ui_tests::tap(&mut rt, "result-30");
    until(&mut rt, thread_ready);
    rt
}

#[test]
fn command_k_shows_search_when_the_rail_would_cover_it() {
    let mut rt = rail_over_search(1000.0);
    assert!(
        !read(&mut rt, |st| drawn(st).is_some()),
        "the rail covers search"
    );
    cmd(&mut rt, Key::Text("k".into()));
    assert!(
        read(&mut rt, |st| matches!(st.top(), Screen::Search(_))),
        "Command-K brings search to the top"
    );
    assert!(has(&rt, "search-capsule"));
}

#[test]
fn escape_up_down_and_return_work_on_the_panel_beside_a_rail_thread() {
    let mut rt = rail_over_search(1200.0);
    cmd(&mut rt, Key::Text("k".into()));
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Thread(_))));
    press(&mut rt, Key::Down);
    assert_eq!(row(&mut rt), Some(0));
    press(&mut rt, Key::Down);
    press(&mut rt, Key::Up);
    assert_eq!(row(&mut rt), Some(0), "Down and Up move through the rows");
    press(&mut rt, Key::Down);
    press(&mut rt, Key::Enter);
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Thread(t) if t.id == 50),
    );
    // The thread went to its channel: show the panel beside it again.
    cmd(&mut rt, Key::Text("k".into()));
    assert!(has(&rt, "search"), "the panel is beside the thread");
    press(&mut rt, Key::Escape);
    assert!(!has(&rt, "search"), "Escape closes the panel");
    assert!(has(&rt, "rail"), "the thread stays in the rail");
    press(&mut rt, Key::Escape);
    assert!(!has(&rt, "thread-bar"), "the next Escape closes the thread");
}

#[test]
fn a_match_at_the_start_of_a_long_thread_draws_one_window_and_goes_on_by_button() {
    let fake = Arc::new(Fake::console());
    let (_, body) = crate::fixtures::thread::THREADS
        .iter()
        .find(|(id, _)| *id == 30)
        .unwrap();
    let mut thread: Value = serde_json::from_str(body).unwrap();
    let base = thread["posts"][0].clone();
    let n = 5000u64;
    thread["posts"] = (0..n)
        .map(|i| {
            let mut p = base.clone();
            p["id"] = json!(1000 + i);
            p["at"] = json!(1_796_205_600_000u64 + i * 1000);
            p["text"] = json!(format!("post {i}"));
            p
        })
        .collect();
    thread["matches"] = json!([1000]);
    fake.serve("/api/topics/30?q=post", thread.to_string());
    let mut rt = home(&fake, PHONE);
    open_found(&mut rt, "post");
    rt.frame(1.0 / 60.0);
    let posts = |rt: &Runtime<State>| {
        crate::ui_tests::on_screen(rt)
            .iter()
            .filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("post-")))
            .count()
    };
    assert!(has(&rt, "post-1000"), "the match is drawn");
    assert!(
        posts(&rt) <= thread::WINDOW,
        "one window of posts is built, not the {n} since the match"
    );
    assert!(has(&rt, "newer-posts"));
    crate::ui_tests::tap(&mut rt, "newer-posts");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "post-1100"), "Newer posts adds the next window");
    assert!(posts(&rt) <= 2 * thread::WINDOW);
    crate::ui_tests::tap(&mut rt, "newest-posts");
    rt.frame(1.0 / 60.0);
    assert!(
        has(&rt, &format!("post-{}", 1000 + n - 1)),
        "Newest goes to the newest post"
    );
    assert!(!has(&rt, "newer-posts"));
}

/// The ink of the last word of the text `whole`: the columns after its last gap.
fn last_word_ink(rt: &mut Runtime<State>, whole: &str) -> u32 {
    let screen = crate::ui_tests::rect(rt, "kit-root");
    let (w, _, rgba) = rt
        .capture_subtree_pixels("kit-root")
        .expect("renders")
        .to_rgba()
        .expect("has pixels");
    let scale = w as f32 / screen[2];
    let e = crate::ui_tests::on_screen(rt)
        .into_iter()
        .find(|e| e.text.as_deref() == Some(whole))
        .expect(whole);
    let [x, y, rw, rh] = e.rect.map(|v| v * scale);
    let light = |px: u32, py: u32| {
        let i = ((py * w + px) * 4) as usize;
        rgba[i] as u32 + rgba[i + 1] as u32 + rgba[i + 2] as u32
    };
    let rows = y as u32..(y + rh) as u32;
    let paper = light(x as u32, y as u32);
    let ink: Vec<u32> = (x as u32..(x + rw) as u32)
        .map(|px| {
            rows.clone()
                .map(|py| paper.saturating_sub(light(px, py)))
                .sum()
        })
        .collect();
    let end = ink.iter().rposition(|&c| c > 0).expect("drawn");
    let gap = (0..end - 2)
        .rev()
        .find(|&i| ink[i..i + 3].iter().all(|&c| c == 0));
    ink[gap.expect("a gap before the last word")..=end]
        .iter()
        .sum()
}

#[test]
fn the_matched_words_draw_bold() {
    let title = "Moving the merge queue to the box";
    let ink = |q: &str| {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, PHONE);
        open(&mut rt, "bar-search");
        search(&mut rt, q);
        last_word_ink(&mut rt, title)
    };
    let (matched, plain) = (ink("box"), ink("merge"));
    assert!(
        matched * 10 > plain * 12,
        "\"box\" matched draws heavier: {matched} against {plain}"
    );
}

/// t-1255: the field's edit hook gives nothing, and does not panic, with no Search open.
#[test]
fn the_field_hook_is_none_with_no_search_open() {
    let mut rt = crate::ui_tests::home_ready(crate::ui_tests::PHONE);
    assert!(edit(&mut rt.state).is_none());
}

#[test]
fn a_direct_result_reads_with_the_display_name() {
    let fake = Arc::new(Fake::console());
    let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
    nav["roles"]["coordinator"]["name"] = json!("Lantern");
    nav["roles"]["switchyard"]["name"] = json!("Shunter");
    fake.serve("/api/nav", nav.to_string());
    let mut found: Value = serde_json::from_str(crate::fixtures::search::SEARCH).unwrap();
    let t = &mut found["results"][0];
    t["title"] = json!("coordinator");
    t["place"] = json!({"kind": "direct", "name": "Direct", "slug": null, "hidden": false});
    t["line"]["sender"] = json!("switchyard");
    t["line"]["text"] = json!("merge is running");
    t["matches"] = json!(1);
    fake.serve("/api/search?q=merge", found.to_string());
    let mut rt = home(&fake, PHONE);
    open(&mut rt, "bar-search");
    search(&mut rt, "merge");
    let seen = texts(&rt);
    assert!(seen.iter().any(|t| t.contains("Lantern")), "{seen:?}");
    assert!(seen.iter().any(|t| t == "Direct"), "{seen:?}");
    assert!(seen.iter().any(|t| t.contains("Shunter: ")), "{seen:?}");
    assert!(!seen.iter().any(|t| t == "coordinator"), "{seen:?}");
}

/// With no display name, the conversation with a role is titled with the role's id.
#[test]
fn a_direct_result_with_no_display_name_reads_with_the_id() {
    let fake = Arc::new(Fake::console());
    let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
    nav["roles"]["coordinator"]["name"] = Value::Null;
    fake.serve("/api/nav", nav.to_string());
    let mut found: Value = serde_json::from_str(crate::fixtures::search::SEARCH).unwrap();
    let t = &mut found["results"][0];
    t["title"] = json!("coordinator");
    t["place"] = json!({"kind": "direct", "name": "Direct", "slug": null, "hidden": false});
    t["matches"] = json!(0);
    fake.serve("/api/search?q=merge", found.to_string());
    let mut rt = home(&fake, PHONE);
    open(&mut rt, "bar-search");
    search(&mut rt, "merge");
    let seen = texts(&rt);
    assert!(seen.iter().any(|t| t == "coordinator"), "{seen:?}");
    assert!(seen.iter().any(|t| t == "Direct"), "{seen:?}");
}

/// A result's line is a post's own text: its mentions read by name, and a post that says
/// only the title keeps its words.
#[test]
fn a_results_line_is_the_posts_text_with_its_mentions_by_name() {
    for (said, shown) in [
        (
            "ask @switchyard, not `@switchyard`",
            "Shunter: ask @Shunter, not `@switchyard`",
        ),
        ("coordinator", "Shunter: coordinator"),
    ] {
        let fake = Arc::new(Fake::console());
        let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        nav["roles"]["coordinator"]["name"] = json!("Lantern");
        nav["roles"]["switchyard"]["name"] = json!("Shunter");
        fake.serve("/api/nav", nav.to_string());
        let mut found: Value = serde_json::from_str(crate::fixtures::search::SEARCH).unwrap();
        let t = &mut found["results"][0];
        t["title"] = json!("coordinator");
        t["place"] = json!({"kind": "direct", "name": "Direct", "slug": null, "hidden": false});
        t["line"]["sender"] = json!("switchyard");
        t["line"]["text"] = json!(said);
        fake.serve("/api/search?q=merge", found.to_string());
        let mut rt = home(&fake, PHONE);
        open(&mut rt, "bar-search");
        search(&mut rt, "merge");
        let seen = texts(&rt);
        assert!(seen.iter().any(|t| t == shown), "{said}: {seen:?}");
    }
}
