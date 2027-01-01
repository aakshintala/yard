use std::sync::Arc;

use rune::{Key, Runtime};

use serde_json::json;

use super::*;
use crate::fixtures::Fake;
use crate::ui::search::{QUIET, settled as search_settled};
use crate::ui_tests::{
    KEPT, PHONE, WIDE, compare, has, home_settled, kept, press, read, runtime, texts, until,
};

pub(super) fn home(fake: &Arc<Fake>, size: (f32, f32), token: bool) -> Runtime<State> {
    if token {
        fake.set_token(KEPT, Some("tok".into()));
    }
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt
}

pub(super) fn page(st: &State) -> Option<&Session> {
    match st.top() {
        Screen::Session(s) => Some(s),
        _ => None,
    }
}

pub(super) fn settled(st: &State) -> bool {
    page(st).is_some_and(|s| !matches!(s.read, Read::Loading))
}

/// Home with run `run`'s page opened over it and read.
pub(super) fn opened(fake: &Arc<Fake>, size: (f32, f32), run: i64, token: bool) -> Runtime<State> {
    let mut rt = home(fake, size, token);
    rt.update(move |st, _| open(st, run, None));
    until(&mut rt, settled);
    rt
}

pub(super) fn shows(rt: &Runtime<State>, words: &str) -> bool {
    texts(rt).iter().any(|t| t == words)
}

fn numbers(rt: &mut Runtime<State>) -> Vec<i64> {
    read(rt, |st| match page(st).map(|s| &s.read) {
        Some(Read::Ready(log)) => log.events.iter().map(|e| e.n).collect(),
        _ => Vec::new(),
    })
}

fn asked(fake: &Fake, tail: &str) -> usize {
    fake.asked().iter().filter(|u| u.ends_with(tail)).count()
}

/// Reads the page again as the schedule does, and waits until `done` holds.
pub(super) fn ticked(rt: &mut Runtime<State>, done: impl Fn(&Session) -> bool) {
    rt.update(|st, _| {
        tick(st);
    });
    until(rt, |st| page(st).is_some_and(&done));
}

pub(super) fn last(s: &Session) -> i64 {
    match &s.read {
        Read::Ready(log) => log.events.last().map_or(-1, |e| e.n),
        _ => -1,
    }
}

#[test]
fn an_ended_run_draws_on_the_phone() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 12, true);
    for words in [
        "Session 12",
        "t-49",
        "claude-opus-5-5 on claude",
        "1 secret removed",
        "Context compacted",
    ] {
        assert!(
            texts(&rt).iter().any(|t| t.contains(words)),
            "{words}: {:?}",
            texts(&rt)
        );
    }
    assert!(has(&rt, "session-ticket"));
    assert_eq!(numbers(&mut rt), [0, 1, 2, 3, 4, 5]);
    compare(&mut rt, "session-390");
}

#[test]
fn an_ended_run_draws_wide() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 12, true);
    compare(&mut rt, "session-1200");
}

#[test]
fn a_role_run_names_its_role_in_place_of_a_ticket() {
    let fake = Arc::new(Fake::console());
    let rt = opened(&fake, PHONE, 9, true);
    assert!(!has(&rt, "session-ticket"));
    assert!(
        texts(&rt).iter().any(|t| t == "Surveyor"),
        "{:?}",
        texts(&rt)
    );
}

#[test]
fn the_ticket_link_opens_the_ticket() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 12, true);
    rt.click("session-ticket");
    rt.frame(1.0 / 60.0);
    assert!(read(
        &mut rt,
        |st| matches!(st.top(), Screen::Ticket(t) if t.id == "t-49")
    ));
}

#[test]
fn with_no_token_the_page_offers_sign_in() {
    let fake = Arc::new(Fake::console());
    let rt = opened(&fake, PHONE, 12, false);
    assert!(
        shows(&rt, "Sign in to read this session"),
        "{:?}",
        texts(&rt)
    );
    assert!(has(&rt, "session-sign-in"));
    assert!(!shows(&rt, "Could not reach yardd"));
}

#[test]
fn a_run_yardd_does_not_hold_says_so() {
    let fake = Arc::new(Fake::console());
    let rt = opened(&fake, PHONE, 77, true);
    assert!(shows(&rt, "No session 77"), "{:?}", texts(&rt));
    assert!(!has(&rt, "session-sign-in"));
}

#[test]
fn a_running_run_reads_the_events_after_its_last_and_appends_them() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 14, true);
    assert_eq!(numbers(&mut rt), [0, 1, 2]);
    assert!(
        texts(&rt)
            .iter()
            .any(|t| t.ends_with("· running · 3 events")),
        "{:?}",
        texts(&rt)
    );

    let run =
        serde_json::from_str::<Value>(crate::fixtures::sessions::RUNS[2].1).unwrap()["run"].clone();
    let more = |ended: Option<i64>| {
        let mut run = run.clone();
        run["ended_at"] = ended.map_or(Value::Null, Value::from);
        let event = json!({"run": 14, "n": 3, "at": 1765380630000_i64, "kind": "said", "text": "One more look.", "meta": {}});
        json!({"run": run, "events": [event]}).to_string()
    };
    fake.serve("/api/sessions/14/events?after=2", more(None));
    ticked(&mut rt, |s| last(s) == 3);
    assert_eq!(asked(&fake, "/api/sessions/14/events?after=2"), 1);
    assert_eq!(numbers(&mut rt), [0, 1, 2, 3]);
    assert!(shows(&rt, "One more look."));

    // A read that fails keeps the events and says so above them; the next good one clears it.
    fake.fall_silent();
    ticked(&mut rt, |s| s.notice.is_some());
    assert!(has(&rt, "session-notice"));
    assert_eq!(numbers(&mut rt), [0, 1, 2, 3]);
    fake.come_back();
    fake.serve("/api/sessions/14/events?after=3", more(Some(1765380700000)));
    ticked(&mut rt, |s| s.notice.is_none());
    assert!(!has(&rt, "session-notice"));
    assert_eq!(
        numbers(&mut rt),
        [0, 1, 2, 3],
        "an event already held is not added twice"
    );
    assert!(
        !texts(&rt)
            .iter()
            .any(|t| t.ends_with("· running · 3 events")),
        "{:?}",
        texts(&rt)
    );

    // Ended: nothing more is asked.
    let before = fake.asked().len();
    rt.update(|st, _| {
        assert!(!tick(st));
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(fake.asked().len(), before);
}

fn searched(
    fake: &Arc<Fake>,
    size: (f32, f32),
    token: bool,
    kind: Option<&str>,
    words: &str,
) -> Runtime<State> {
    let mut rt = home(fake, size, token);
    let from = if size == PHONE {
        "bar-search"
    } else {
        "side-search"
    };
    rt.click(from);
    rt.frame(1.0 / 60.0);
    if let Some(kind) = kind {
        rt.click("chip-kind");
        rt.frame(1.0 / 60.0);
        rt.click(kind);
        rt.frame(1.0 / 60.0);
    }
    rt.click("search-field");
    for c in words.chars() {
        press(&mut rt, Key::Text(c.to_string()));
    }
    rt.frame(QUIET);
    until(&mut rt, search_settled);
    rt
}

#[test]
fn the_sessions_chip_searches_only_sessions_and_a_hit_opens_its_run_at_the_event() {
    let fake = Arc::new(Fake::console());
    let mut hits: serde_json::Value =
        serde_json::from_str(crate::fixtures::sessions::SEARCH).unwrap();
    hits["hits"][0]["at"] = crate::ui_tests::NOW.into();
    fake.serve("/api/sessions/search?q=parser", hits.to_string());
    let mut rt = searched(&fake, PHONE, true, Some("pick-kind-3"), "parser");
    assert!(shows(&rt, "Kind: Sessions"), "{:?}", texts(&rt));
    assert!(
        !has(&rt, "chip-in") && !has(&rt, "chip-from"),
        "In and From describe posts"
    );
    assert!(
        fake.asked()
            .iter()
            .any(|u| u.ends_with("/api/sessions/search?q=parser"))
    );
    assert!(!fake.asked().iter().any(|u| u.contains("/api/search?")));
    for key in ["result-s14-1", "result-s12-2", "result-s9-40"] {
        assert!(has(&rt, key), "no {key}");
    }
    assert!(shows(&rt, "Surveyor"), "{:?}", texts(&rt));
    let times: Vec<_> = rt
        .elements()
        .iter()
        .filter(|e| e.path.contains("result-s14-1/"))
        .filter_map(|e| e.text.clone())
        .collect();
    assert!(times.iter().any(|t| t == "12:00"), "{times:?}");

    rt.click("result-s12-2");
    rt.frame(1.0 / 60.0);
    until(&mut rt, settled);
    let (run, mark) = read(&mut rt, |st| page(st).map(|s| (s.run, s.mark)).unwrap());
    assert_eq!((run, mark), (12, Some(2)));
    assert!(has(&rt, "event-2"));
}

#[test]
fn a_sessions_search_with_no_token_offers_sign_in() {
    let fake = Arc::new(Fake::console());
    let rt = searched(&fake, PHONE, false, Some("pick-kind-3"), "parser");
    assert!(has(&rt, "search-sign-in"), "{:?}", texts(&rt));
    assert!(has(&rt, "search-sign-in-button"));
}

#[test]
fn any_kind_lists_session_hits_after_threads_and_tickets() {
    let fake = Arc::new(Fake::console());
    let mut rt = searched(&fake, PHONE, true, None, "parser");
    let keys = read(&mut rt, |st| match st.top() {
        Screen::Search(s) => s
            .results
            .iter()
            .map(|f| matches!(f, Found::Session(_)))
            .collect(),
        _ => Vec::new(),
    });
    let first = keys.iter().position(|s| *s).expect("session rows");
    assert!(first > 0, "threads and tickets first: {keys:?}");
    assert!(keys[first..].iter().all(|s| *s), "{keys:?}");
    assert_eq!(keys[first..].len(), 3);
}

#[test]
fn any_kind_with_no_token_lists_threads_and_tickets_and_offers_sign_in() {
    let fake = Arc::new(Fake::console());
    let mut rt = searched(&fake, PHONE, false, None, "parser");
    assert!(has(&rt, "search-sign-in"), "{:?}", texts(&rt));
    assert!(!has(&rt, "result-s14-1"));
    let kept = read(&mut rt, |st| match st.top() {
        Screen::Search(s) => s.results.len(),
        _ => 0,
    });
    assert!(kept > 0, "threads and tickets stay");
}

/// A run of `count` said events, `ended` or running, as the events read gives it.
fn long_run(run: i64, count: i64, ended: Option<i64>, from: i64) -> String {
    let base =
        serde_json::from_str::<Value>(crate::fixtures::sessions::RUNS[2].1).unwrap()["run"].clone();
    let mut meta = base;
    meta["id"] = json!(run);
    meta["ended_at"] = ended.map_or(Value::Null, Value::from);
    let events: Vec<Value> = (from..count)
        .map(|n| json!({"run": run, "n": n, "at": 1765380600000_i64 + n, "kind": "said", "text": format!("Line {n} of the log, long enough to take a row of its own."), "meta": {}}))
        .collect();
    json!({"run": meta, "events": events}).to_string()
}

pub(super) fn inside(rt: &Runtime<State>, key: &str) -> bool {
    let (view, e) = (
        crate::ui_tests::rect(rt, "session-events"),
        crate::ui_tests::rect(rt, key),
    );
    e[1] >= view[1] - 1.0 && e[1] + e[3] <= view[1] + view[3] + 1.0
}

#[test]
fn a_search_hit_opens_the_run_scrolled_to_its_event() {
    let fake = Arc::new(Fake::console());
    fake.serve(
        "/api/sessions/20/events",
        long_run(20, 80, Some(1765390000000), 0),
    );
    let mut rt = home(&fake, PHONE, true);
    rt.update(|st, _| open(st, 20, Some(50)));
    until(&mut rt, settled);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "event-50"));
    assert!(
        inside(&rt, "event-50"),
        "{:?}",
        crate::ui_tests::rect(&rt, "event-50")
    );
    assert!(
        !has(&rt, "event-0") || !inside(&rt, "event-0"),
        "an ended run holds its place, not its top"
    );
}

#[test]
fn a_running_run_follows_its_end_unless_read_higher_up() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/sessions/20/events", long_run(20, 80, None, 0));
    let mut rt = opened(&fake, PHONE, 20, true);
    rt.frame(1.0 / 60.0);
    assert!(inside(&rt, "event-79"), "a running run opens at its end");
    fake.serve(
        "/api/sessions/20/events?after=79",
        long_run(20, 83, None, 80),
    );
    ticked(&mut rt, |s| last(s) == 82);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    assert!(
        inside(&rt, "event-82"),
        "the end stays in view as events are added"
    );

    // A reader who went up stays where they are when more arrives.
    rt.update(|_, tx| tx.scroll_into_view("event-10"));
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    assert!(inside(&rt, "event-10") && !inside(&rt, "event-82"));
    fake.serve(
        "/api/sessions/20/events?after=82",
        long_run(20, 85, None, 83),
    );
    ticked(&mut rt, |s| last(s) == 84);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    assert!(inside(&rt, "event-10"), "a reader higher up is not moved");
    assert!(!inside(&rt, "event-84"));
}

#[test]
fn a_late_answer_from_before_the_end_does_not_reopen_the_run() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 14, true);
    let (ended, older) = (
        long_run(14, 3, Some(1765380700000), 3),
        long_run(14, 3, None, 3),
    );
    let log = |body: &str| serde_json::from_str::<Log>(body).unwrap();
    let (ended, older) = (log(&ended), log(&older));
    rt.update(move |st, _| {
        landed(
            st,
            st.screens.last().unwrap().0,
            Ok(ended),
            &mut Tx::default(),
        );
        landed(
            st,
            st.screens.last().unwrap().0,
            Ok(older),
            &mut Tx::default(),
        );
        assert!(!tick(st), "an ended run is not read again");
    });
}

#[test]
fn all_kinds_ask_sessions_with_a_place_or_sender_set() {
    let fake = Arc::new(Fake::console());
    fake.set_token(KEPT, Some("tok".into()));
    let query = Query {
        words: "parser".into(),
        kind: None,
        place: Some("general".into()),
        from: Some("owner".into()),
    };
    let (_, held, _) = found(&*fake, KEPT, &query).unwrap();
    assert_eq!(held.len(), 3);
}

fn pages(fake: &Fake, next: Option<&str>) {
    let all: Value = serde_json::from_str(crate::fixtures::search::SEARCH).unwrap();
    let results: Vec<Value> = (100..103)
        .map(|id| {
            let mut t = all["results"][0].clone();
            t["id"] = json!(id);
            t
        })
        .collect();
    fake.serve(
        "/api/search?q=parser",
        json!({"results": results, "next_before": next}).to_string(),
    );
}

fn session_rows(rt: &mut Runtime<State>) -> (usize, usize) {
    read(rt, |st| match st.top() {
        Screen::Search(s) => (
            s.results
                .iter()
                .filter(|f| matches!(f, Found::Session(_)))
                .count(),
            s.results.len(),
        ),
        _ => (0, 0),
    })
}

#[test]
fn session_hits_show_before_the_other_pages_are_read_and_the_next_page_goes_before_them() {
    let fake = Arc::new(Fake::console());
    pages(&fake, Some("c1"));
    fake.serve(
        "/api/search?q=parser&before=c1",
        json!({"results": [], "next_before": null}).to_string(),
    );
    let mut rt = searched(&fake, PHONE, true, None, "parser");
    assert_eq!(
        session_rows(&mut rt),
        (3, 6),
        "sessions show with a next page still to read"
    );
    assert!(has(&rt, "result-s14-1"));
    rt.update(|st, _| {
        if let Screen::Search(s) = st.top() {
            assert!(
                s.results[..3]
                    .iter()
                    .all(|f| !matches!(f, Found::Session(_)))
            );
        }
    });
}

#[test]
fn a_failed_sessions_search_keeps_the_threads_and_retries_only_sessions() {
    sessions_search_fails_then_retries(500);
}

#[test]
fn a_sessions_search_nothing_answers_keeps_the_threads_and_retries_only_sessions() {
    sessions_search_fails_then_retries(0);
}

fn sessions_search_fails_then_retries(status: u16) {
    let fake = Arc::new(Fake::console());
    fake.fail_reads("/api/sessions/search", Some(status));
    let mut rt = searched(&fake, PHONE, true, None, "parser");
    assert!(
        shows(&rt, "Sessions could not be searched"),
        "{:?}",
        texts(&rt)
    );
    assert!(has(&rt, "search-sessions-retry"));
    assert!(!has(&rt, "search-sign-in"));
    let (sessions, all) = session_rows(&mut rt);
    assert!(sessions == 0 && all > 0, "threads and tickets stay");
    let threads = asked(&fake, "/api/search?q=parser");
    fake.fail_reads("/api/sessions/search", None);
    rt.click("search-sessions-retry");
    rt.frame(1.0 / 60.0);
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Search(s) if s.sessions == crate::ui::search::Sessions::Ok),
    );
    assert!(!has(&rt, "search-sessions-failed"));
    assert_eq!(session_rows(&mut rt).0, 3);
    assert_eq!(
        asked(&fake, "/api/search?q=parser"),
        threads,
        "only sessions are asked again"
    );
}

#[test]
fn a_late_failure_after_the_run_ended_leaves_no_sign_in_notice() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 14, true);
    let ended = serde_json::from_str::<Log>(&long_run(14, 3, Some(1765380700000), 3)).unwrap();
    rt.update(move |st, _| {
        let at = st.screens.last().unwrap().0;
        landed(st, at, Ok(ended), &mut Tx::default());
        landed(st, at, Err(Failed::SignIn), &mut Tx::default());
        match st.top() {
            Screen::Session(s) => assert!(s.notice.is_none()),
            _ => panic!("no page"),
        }
    });
}

/// Run 21 as the events read gives it, with `events` (each `kind`, `text` and `meta`).
fn written(ended: Option<i64>, repo: Option<&str>, events: &[(i64, &str, &str)]) -> String {
    let mut run: Value =
        serde_json::from_str::<Value>(crate::fixtures::sessions::RUNS[2].1).unwrap()["run"].clone();
    run["id"] = json!(21);
    run["ended_at"] = json!(ended);
    run["repo"] = json!(repo);
    let events: Vec<Value> = events
        .iter()
        .map(|(n, kind, text)| {
            let meta = if *kind == "end" { json!({"status": "FAILED", "limit": "turns", "retries": 2}) } else { json!({}) };
            json!({"run": 21, "n": n, "at": 1765380600000_i64 + n, "kind": kind, "text": text, "meta": meta})
        })
        .collect();
    json!({"run": run, "events": events}).to_string()
}

pub(super) const ENDED: Option<i64> = Some(1765390000000);

pub(super) fn expanded(rt: &Runtime<State>, key: &str) -> Option<bool> {
    rt.elements()
        .into_iter()
        .find(|e| e.path.ends_with(key))
        .and_then(|e| e.expanded)
}

pub(super) fn frames(rt: &mut Runtime<State>) {
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
}

#[test]
fn the_totals_are_under_the_title_and_usage_is_not_listed() {
    let fake = Arc::new(Fake::console());
    let rt = opened(&fake, PHONE, 12, true);
    let totals = "Done · 9 min · $1.84 · 1 command, 1 failed · 100,000 tokens, 96% read from cache";
    assert!(shows(&rt, totals), "{:?}", texts(&rt));
    assert!(
        !texts(&rt).iter().any(|t| t.contains("cache write")),
        "{:?}",
        texts(&rt)
    );
    assert!(!has(&rt, "event-4"), "a usage event has no row");
    assert!(shows(
        &rt,
        "Context compacted · 180,000 tokens before, 42,000 after"
    ));

    let rt = opened(&fake, PHONE, 14, true);
    assert!(
        texts(&rt)
            .iter()
            .any(|t| t.starts_with("Running · ") && t.ends_with("1 command, none failed")),
        "{:?}",
        texts(&rt)
    );
}

/// The texts inside the element whose key is `key`, in order, with each one's role.
fn within(rt: &Runtime<State>, key: &str) -> Vec<(String, &'static str)> {
    let inside = format!("{key}/");
    rt.elements()
        .into_iter()
        .filter(|e| e.path.contains(&inside))
        .filter_map(|e| e.text.map(|t| (t, e.role)))
        .collect()
}

#[test]
fn a_message_is_drawn_as_the_same_text_in_a_post_is_and_loads_nothing() {
    let words = "See [the notes](https://example.com/notes), t-38 and PR #12.\n\n![a chart](https://example.com/chart.png)\n\n<img src=\"https://example.com/raw.png\"> **bold** <b>raw</b>";
    let fake = Arc::new(Fake::console());
    let post = json!({"id": 700, "title": "Links", "state": "open", "members": ["design"], "ticket": null, "posts": [
        {"id": 1, "at": 1796209800000_i64, "sender": "design", "kind": "reply", "text": words, "files": [], "repo": "example/fiber"}
    ]});
    fake.serve("/api/topics/700", post.to_string());
    fake.serve(
        "/api/sessions/21/events",
        written(ENDED, Some("example/fiber"), &[(0, "said", words)]),
    );

    let mut rt = home(&fake, WIDE, true);
    rt.update(|st, _| crate::ui::thread::open(st, KEPT.into(), 700, "Links".into()));
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Thread(t) if matches!(t.read, crate::ui::thread::Read::Ready(_))),
    );
    let as_post = within(&rt, "body-1");

    let mut rt = opened(&fake, WIDE, 21, true);
    frames(&mut rt);
    let mut as_message = within(&rt, "event-0");
    assert_eq!(as_message.remove(0).0, crate::ui::when(1765380600000));
    assert!(as_post.len() > 1, "{as_post:?}");
    assert_eq!(as_message, as_post);
    let all = as_message
        .iter()
        .map(|(t, _)| t.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        !all.contains("**") && all.contains("<b>raw</b>") && all.contains("a chart"),
        "{all}"
    );
    assert!(
        !fake
            .asked()
            .iter()
            .any(|u| u.contains("example.com") || u.contains(".png")),
        "{:?}",
        fake.asked()
    );

    let press =
        rt.accessibility_action_by_role("link", "t-38", rune::rune_a11y::Action::Click, None);
    assert_eq!(press, Ok(true));
    rt.frame(1.0 / 60.0);
    assert!(read(
        &mut rt,
        |st| matches!(st.top(), Screen::Ticket(t) if t.id == "t-38")
    ));
}

#[test]
fn a_bare_pr_is_a_link_only_when_the_runs_repo_is_known() {
    let log = |repo| {
        serde_json::from_str::<Log>(&written(
            ENDED,
            repo,
            &[(0, "said", "In PR #12."), (1, "tool", "PR #12")],
        ))
        .unwrap()
    };
    let known = link(&log(Some("example/fiber")), None);
    assert!(
        known[&0].contains("(https://github.com/example/fiber/"),
        "{known:?}"
    );
    assert!(!known.contains_key(&1), "a command's input is not Markdown");
    assert_eq!(link(&log(None), None)[&0], "In PR #12.");
}

#[test]
fn instructions_fold_to_a_button_that_the_keyboard_opens() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 12, true);
    assert!(
        shows(&rt, "Instructions") && shows(&rt, "Build t-49"),
        "{:?}",
        texts(&rt)
    );
    let body = |rt: &Runtime<State>| {
        texts(rt)
            .iter()
            .any(|t| t.contains("Make the change the ticket asks for"))
    };
    assert!(!body(&rt));
    assert_eq!(expanded(&rt, "told-0"), Some(false));
    for _ in 0..30 {
        if rt
            .elements()
            .iter()
            .any(|e| e.focused && e.path.ends_with("told-0"))
        {
            break;
        }
        press(&mut rt, Key::Tab);
    }
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.focused && e.path.ends_with("told-0")),
        "Tab reaches it"
    );
    press(&mut rt, Key::Text(" ".into()));
    frames(&mut rt);
    assert!(body(&rt), "{:?}", texts(&rt));
    assert_eq!(expanded(&rt, "told-0"), Some(true));
    press(&mut rt, Key::Text(" ".into()));
    frames(&mut rt);
    assert!(!body(&rt));
    rt.accessibility_action_by_role(
        "button",
        "Instructions: Build t-49",
        rune::rune_a11y::Action::Click,
        None,
    )
    .unwrap();
    frames(&mut rt);
    assert_eq!(expanded(&rt, "told-0"), Some(true));
}

#[test]
fn a_search_hit_in_folded_instructions_opens_and_marks_them() {
    let fake = Arc::new(Fake::console());
    let events = [
        (0, "told", "First task.\n\nThe zebra part."),
        (1, "said", "Ok."),
        (2, "told", "Second task.\n\nAnother part."),
    ];
    fake.serve("/api/sessions/21/events", written(ENDED, None, &events));
    let mut rt = home(&fake, PHONE, true);
    rt.update(|st, _| open(st, 21, Some(0)));
    until(&mut rt, settled);
    frames(&mut rt);
    assert!(shows(&rt, "The zebra part."), "{:?}", texts(&rt));
    assert!(
        !shows(&rt, "Another part."),
        "other instructions stay folded"
    );
    assert_eq!(
        (expanded(&rt, "told-0"), expanded(&rt, "told-2")),
        (Some(true), Some(false))
    );
    assert_eq!(read(&mut rt, |st| page(st).unwrap().mark), Some(0));
    let (hit, other) = (
        crate::ui_tests::rect(&rt, "told-0"),
        crate::ui_tests::rect(&rt, "told-2"),
    );
    assert!(
        hit[0] > other[0],
        "the mark's fill sets it in: {hit:?} {other:?}"
    );
}

#[test]
fn a_refresh_keeps_what_was_opened() {
    let fake = Arc::new(Fake::console());
    fake.serve(
        "/api/sessions/21/events",
        written(
            None,
            None,
            &[(0, "told", "First.\n\nThe rest."), (1, "said", "Ok.")],
        ),
    );
    let mut rt = opened(&fake, PHONE, 21, true);
    rt.click("told-0");
    frames(&mut rt);
    assert!(shows(&rt, "The rest."));
    fake.serve(
        "/api/sessions/21/events?after=1",
        written(None, None, &[(2, "told", "More.\n\nLater.")]),
    );
    ticked(&mut rt, |s| last(s) == 2);
    frames(&mut rt);
    assert!(
        shows(&rt, "The rest.") && !shows(&rt, "Later."),
        "{:?}",
        texts(&rt)
    );
}

#[test]
fn opening_the_last_instructions_keeps_their_line_in_view() {
    let fake = Arc::new(Fake::console());
    let long = (0..80)
        .map(|i| format!("Step {i}."))
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut events: Vec<(i64, &str, &str)> =
        (0..40).map(|n| (n, "said", "A line of the log.")).collect();
    events.push((40, "told", &long));
    fake.serve("/api/sessions/21/events", written(None, None, &events));
    let mut rt = opened(&fake, PHONE, 21, true);
    frames(&mut rt);
    let before = crate::ui_tests::rect(&rt, "told-40");
    assert!(inside(&rt, "told-40"));
    rt.click("told-40");
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert!(shows(&rt, "Step 0."));
    let after = crate::ui_tests::rect(&rt, "told-40");
    assert!((after[1] - before[1]).abs() < 1.5, "{before:?} {after:?}");
}

#[test]
fn the_end_says_how_it_ended_and_its_text_only_when_it_is_new() {
    let fake = Arc::new(Fake::console());
    fake.serve(
        "/api/sessions/21/events",
        written(
            ENDED,
            None,
            &[(0, "said", "All **done**.\n"), (1, "end", "All **done**.")],
        ),
    );
    let rt = opened(&fake, PHONE, 21, true);
    assert!(
        shows(&rt, "FAILED · stopped by turns · 2 retries"),
        "{:?}",
        texts(&rt)
    );
    assert_eq!(
        texts(&rt).iter().filter(|t| t.contains("done")).count(),
        1,
        "{:?}",
        texts(&rt)
    );

    let fake = Arc::new(Fake::console());
    fake.serve(
        "/api/sessions/21/events",
        written(
            ENDED,
            None,
            &[
                (0, "said", "Working."),
                (1, "end", "The *model* is overloaded."),
            ],
        ),
    );
    let rt = opened(&fake, PHONE, 21, true);
    assert!(
        shows(&rt, "The *model* is overloaded."),
        "the harness's words are plain: {:?}",
        texts(&rt)
    );
}

#[test]
fn the_last_events_of_a_run_are_followed_only_when_the_end_was_in_view() {
    for higher in [false, true] {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/sessions/20/events", long_run(20, 80, None, 0));
        let mut rt = opened(&fake, PHONE, 20, true);
        frames(&mut rt);
        if higher {
            rt.update(|_, tx| tx.scroll_into_view("event-10"));
            frames(&mut rt);
        }
        fake.serve(
            "/api/sessions/20/events?after=79",
            long_run(20, 90, Some(1765390000000), 80),
        );
        ticked(&mut rt, |s| last(s) == 89);
        frames(&mut rt);
        assert_eq!(inside(&rt, "event-89"), !higher);
        assert_eq!(inside(&rt, "event-10"), higher);
    }
}

#[test]
fn a_run_shows_the_machine_it_ran_on_apart_from_the_selected_one() {
    let fake = Arc::new(Fake::console());
    let mut log: Value = serde_json::from_str(crate::fixtures::sessions::RUNS[2].1).unwrap();
    log["run"]["machines"] = json!({"selected_host": "mac", "actual_host": "box",
        "generation": 1, "account_label": "role account", "state": "unknown",
        "blocking_reason": "machine unreachable; session state unknown",
        "delivery_state": "uncertain"});
    fake.serve("/api/sessions/14/events", log.to_string());
    let rt = opened(&fake, PHONE, 14, true);
    assert!(
        shows(
            &rt,
            "selected machine mac · actual machine box · state unknown: machine unreachable; session state unknown · delivery uncertain · generation 1 · role account"
        ),
        "{:?}",
        texts(&rt)
    );
    assert!(
        !texts(&rt).iter().any(|t| t.contains("· running")),
        "{:?}",
        texts(&rt)
    );
}
