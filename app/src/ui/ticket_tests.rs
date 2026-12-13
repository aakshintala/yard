use std::sync::Arc;

use rune::Runtime;
use rune::accesskit::Action;
use serde_json::{Value, json};

use super::*;
use crate::fixtures::Fake;
use crate::fixtures::tickets::DETAILS;
use crate::ui_tests::{KEPT, MAC, PHONE, compare, has, home_settled, kept, read, rect, runtime, texts, until};

fn settled(st: &State) -> bool {
    match st.top() {
        Screen::Ticket(t) => !matches!(t.read, Read::Loading),
        Screen::TicketSheet(s) => !s.busy,
        _ => true,
    }
}

fn home(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt
}

/// Home read from `fake`, with ticket `id`'s page opened over it and read.
fn opened(fake: &Arc<Fake>, size: (f32, f32), id: &str) -> Runtime<State> {
    let mut rt = home(fake, size);
    let id = id.to_owned();
    rt.update(move |st, _| open(st, id));
    until(&mut rt, settled);
    rt
}

fn click(rt: &mut Runtime<State>, key: &str) {
    assert!(has(rt, key), "no {key}");
    rt.click(key);
    rt.frame(1.0 / 60.0);
    until(rt, settled);
}

fn shows(rt: &Runtime<State>, words: &str) -> bool {
    texts(rt).iter().any(|t| t == words)
}

fn top_ticket(rt: &mut Runtime<State>) -> Option<String> {
    read(rt, |st| match st.top() {
        Screen::Ticket(t) => Some(t.id.clone()),
        _ => None,
    })
}

fn sent(fake: &Fake, tail: &str) -> Vec<Value> {
    fake.written()
        .into_iter()
        .filter(|(_, url, _)| url.ends_with(tail))
        .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
        .collect()
}

/// t-38 with the phases console ticket 73's read gives: a closed phase, one holding a failure,
/// and the current park. Its fixture carries none yet.
fn with_phases(fake: &Fake) {
    let mut d: Value = serde_json::from_str(DETAILS.iter().find(|(t, _, _)| *t == "t-38").unwrap().1).unwrap();
    let at = 1_796_200_000_000_i64;
    let step = |kind: &str, text: &str, out: bool| json!({"at": at, "source": "yard", "kind": kind, "text": text, "stands_out": out});
    d["phases"] = json!([
        {"name": "Plan", "state": "done", "from": at, "to": at, "outcome": "planned",
         "steps": [step("step", "The plan was written", false)]},
        {"name": "Build", "state": "done", "from": at, "to": at, "outcome": "failed once",
         "steps": [step("step", "Build started", false), step("failure", "The gate failed", true)]},
        {"name": "Parked", "state": "parked", "from": at, "outcome": "waits on flywheel",
         "steps": [step("park", "Parked: the job failed twice", true)]},
    ]);
    fake.serve("/api/tickets/t-38", d.to_string());
}

/// Whether the focused element sits inside `key`'s box, once the focus asked for is given.
fn focused_in(rt: &mut Runtime<State>, key: &str) -> bool {
    rt.frame(1.0 / 60.0);
    let [x, y, w, h] = rect(rt, key);
    rt.elements().into_iter().find(|e| e.focused).is_some_and(|e| {
        let [ex, ey, ew, eh] = e.rect;
        ex >= x && ey >= y && ex + ew <= x + w && ey + eh <= y + h
    })
}

/// The labels of the facts drawn in the rail or the panel, in order.
fn facts_order(rt: &Runtime<State>) -> Vec<String> {
    let order = ["State", "Milestone", "PR", "Review", "Cost", "Labels", "Threads", "Filed"];
    let within = if has(rt, "ticket-rail") { "ticket-rail" } else { "ticket-facts" };
    let [x, y, w, h] = rect(rt, within);
    rt.elements()
        .into_iter()
        .filter(|e| {
            let [ex, ey, _, _] = e.rect;
            ex >= x && ey >= y && ex < x + w && ey < y + h
        })
        .filter_map(|e| e.text)
        .filter(|t| order.contains(&t.as_str()))
        .collect()
}

#[test]
fn every_fixture_draws_on_the_phone_and_the_mac_with_its_facts_in_order() {
    let order = ["State", "Milestone", "PR", "Review", "Cost", "Labels", "Threads", "Filed"];
    for (id, _, _) in DETAILS {
        for size in [PHONE, MAC] {
            let fake = Arc::new(Fake::console());
            let rt = opened(&fake, size, id);
            assert!(has(&rt, "ticket-title") && has(&rt, "ticket-status"), "{id}: {:?}", texts(&rt));
            let drawn = facts_order(&rt);
            let at: Vec<usize> = drawn.iter().map(|f| order.iter().position(|o| o == f).unwrap()).collect();
            assert!(at.windows(2).all(|w| w[0] < w[1]), "{id}: {drawn:?}");
            assert_eq!(drawn.first().map(String::as_str), Some("State"), "{id}");
            assert!(has(&rt, "ticket-activity") && has(&rt, "ticket-sessions"), "{id}");
        }
    }
}

#[test]
fn from_900_points_the_facts_are_a_rail_and_narrower_a_tinted_panel() {
    let fake = Arc::new(Fake::console());
    let rt = opened(&fake, MAC, "t-38");
    assert_eq!(rect(&rt, "ticket-rail")[2], 240.0);
    assert!(!has(&rt, "ticket-facts"));
    let rt = opened(&fake, (899.0, 720.0), "t-38");
    assert!(has(&rt, "ticket-facts") && !has(&rt, "ticket-rail"));
}

#[test]
fn the_pages_are_drawn() {
    for (size, tag) in [(PHONE, "phone"), (MAC, "mac")] {
        let fake = Arc::new(Fake::console());
        with_phases(&fake);
        let mut rt = opened(&fake, size, "t-38");
        compare(&mut rt, &format!("ticket-parked-{tag}"));
        let mut rt = opened(&fake, size, "t-49");
        compare(&mut rt, &format!("ticket-question-{tag}"));
        let mut rt = opened(&fake, size, "t-44");
        compare(&mut rt, &format!("ticket-running-{tag}"));
    }
}

#[test]
fn a_parked_ticket_has_unpark_and_answer_and_move_to_a_role_in_more() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "t-38");
    assert!(shows(&rt, "Parked for Flywheel: merge conflict in 2 files."), "{:?}", texts(&rt));
    assert!(has(&rt, "ticket-unpark") && has(&rt, "ticket-answer") && !has(&rt, "ticket-move"));
    click(&mut rt, "ticket-more");
    assert!(has(&rt, "ticket-move"));
    // A ticket in flight has no buttons.
    let rt = opened(&fake, PHONE, "t-44");
    assert!(!has(&rt, "ticket-unpark") && !has(&rt, "ticket-answer") && !has(&rt, "ticket-more"));
}

#[test]
fn activity_opens_only_the_phases_that_are_current_or_hold_a_failure_and_expand_all_opens_the_rest() {
    let fake = Arc::new(Fake::console());
    with_phases(&fake);
    let mut rt = opened(&fake, MAC, "t-38");
    assert!(!has(&rt, "phase-0-steps") && has(&rt, "phase-1-steps") && has(&rt, "phase-2-steps"));
    assert!(shows(&rt, "4 steps, 1 failure"), "{:?}", texts(&rt));
    click(&mut rt, "phase-1");
    assert!(!has(&rt, "phase-1-steps"));
    click(&mut rt, "ticket-expand");
    assert!((0..3).all(|i| has(&rt, &format!("phase-{i}-steps"))));
    assert!(!has(&rt, "ticket-expand"), "nothing is left to expand");
}

#[test]
fn answer_opens_the_question_else_the_newest_thread_else_the_takers_direct_conversation() {
    // `question` set: that question.
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "t-49");
    click(&mut rt, "ticket-answer");
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Thread(t) if t.id == 2)));
    // No question: the newest linked thread, its box focused.
    let fake = Arc::new(Fake::console());
    let mut d: Value = serde_json::from_str(DETAILS.iter().find(|(t, _, _)| *t == "t-49").unwrap().1).unwrap();
    d["question"] = Value::Null;
    fake.serve("/api/tickets/t-49", d.to_string());
    let mut rt = opened(&fake, PHONE, "t-49");
    click(&mut rt, "ticket-answer");
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Thread(t) if t.id == 1)));
    assert!(focused_in(&mut rt, "reply"));
    // No thread: the Direct conversation with the park's taker, starting `t-38: `.
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "t-38");
    click(&mut rt, "ticket-answer");
    let (place, draft) = read(&mut rt, |st| match st.top() {
        Screen::Channel(c) => (Some(c.place.clone()), c.draft.text().to_owned()),
        _ => (None, String::new()),
    });
    assert_eq!(place, Some(Place::Role("flywheel".into())));
    assert_eq!(draft, "@flywheel t-38: ");
    assert!(focused_in(&mut rt, "compose-text"));
}

#[test]
fn unpark_sends_the_note_signed_and_asks_again_over_open_blockers() {
    let fake = Arc::new(Fake::console());
    fake.answer_each(
        "/api/tickets/t-38/unpark",
        &[
            (409, r#"{"ok":false,"error":"confirm","detail":["t-36 is not merged"]}"#),
            (200, r#"{"ok":true,"text":"Unparked t-38"}"#),
        ],
    );
    let mut rt = opened(&fake, PHONE, "t-38");
    click(&mut rt, "ticket-unpark");
    assert!(has(&rt, "ticket-sheet") && sent(&fake, "/unpark").is_empty(), "nothing goes until Confirm");
    rt.update(|st, _| {
        if let Screen::TicketSheet(s) = st.top_mut() {
            s.words.text = "the flake is fixed".into();
        }
    });
    click(&mut rt, "ticket-sheet-confirm");
    assert!(has(&rt, "ticket-sheet-blockers") && shows(&rt, "• t-36 is not merged"));
    assert!(shows(&rt, "Unpark anyway"));
    click(&mut rt, "ticket-sheet-confirm");
    assert_eq!(
        sent(&fake, "/api/tickets/t-38/unpark"),
        [json!({"note": "the flake is fixed"}), json!({"note": "the flake is fixed", "confirm": true})]
    );
    let asked: Value = serde_json::from_str(&fake.challenges()[0]).unwrap();
    assert_eq!(asked["path"], "/api/tickets/t-38/unpark");
    assert_eq!(top_ticket(&mut rt).as_deref(), Some("t-38"), "the sheet closes");
    assert!(shows(&rt, "Unparked t-38"));
}

#[test]
fn move_to_a_role_needs_a_role_and_a_why_then_sends_them_signed() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "t-38");
    click(&mut rt, "ticket-more");
    click(&mut rt, "ticket-move");
    click(&mut rt, "ticket-sheet-confirm");
    assert!(shows(&rt, "Pick a role first"));
    click(&mut rt, "pick-switchyard");
    click(&mut rt, "ticket-sheet-confirm");
    assert!(shows(&rt, "Say why you are moving it"));
    rt.update(|st, _| {
        if let Screen::TicketSheet(s) = st.top_mut() {
            s.words.text = "it is a host fault".into();
        }
    });
    click(&mut rt, "ticket-sheet-confirm");
    assert_eq!(sent(&fake, "/api/tickets/t-38/park-move"), [json!({"to": "switchyard", "why": "it is a host fault"})]);
    assert!(!fake.challenges().is_empty(), "the write is signed");
    assert_eq!(top_ticket(&mut rt).as_deref(), Some("t-38"));
}

#[test]
fn an_id_the_console_does_not_hold_reads_no_ticket_with_back() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "t-999");
    assert!(has(&rt, "ticket-missing") && shows(&rt, "No ticket t-999") && has(&rt, "back"));
    click(&mut rt, "back");
    assert_eq!(top_ticket(&mut rt), None);
}

#[test]
fn the_pr_and_the_changes_and_issue_links_open_in_the_browser() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, MAC, "t-38");
    click(&mut rt, "ticket-pr");
    click(&mut rt, "ticket-changes");
    let pr = "https://github.com/example/yard/pull/45";
    assert_eq!(rt.take_url_requests(), [pr.to_owned(), format!("{pr}/files")]);
    let mut rt = opened(&fake, MAC, "t-49");
    click(&mut rt, "ticket-issue");
    assert_eq!(rt.take_url_requests(), ["https://github.com/example/fiber/issues/5290"]);
}

#[test]
fn a_running_row_of_system_opens_its_ticket() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, PHONE);
    rt.update(|st, _| super::super::system::open(st));
    until(&mut rt, |_| true);
    let start = std::time::Instant::now();
    while !has(&rt, "running-t-41") {
        assert!(start.elapsed().as_secs() < 10, "{:?}", texts(&rt));
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.accessibility_action("running-t-41", Action::Click, None));
    until(&mut rt, settled);
    assert_eq!(top_ticket(&mut rt).as_deref(), Some("t-41"));
}

#[test]
fn a_ticket_id_in_a_post_opens_its_page() {
    let fake = Arc::new(Fake::console());
    fake.serve(
        "/api/topics/700",
        json!({"id": 700, "title": "Links", "state": "open", "members": ["design"], "posts": [{
            "id": 1, "at": 1_796_209_800_000_i64, "sender": "design", "kind": "reply",
            "text": "See t-38, not `t-40`.", "files": []}]})
        .to_string(),
    );
    let mut rt = home(&fake, PHONE);
    rt.update(|st, _| thread::open(st, KEPT.into(), 700, "Links".into()));
    let start = std::time::Instant::now();
    while rt.accessibility_action_by_role("link", "t-38", Action::Click, None) != Ok(true) {
        assert!(start.elapsed().as_secs() < 10, "{:?}", texts(&rt));
        rt.frame(1.0 / 60.0);
    }
    rt.frame(1.0 / 60.0);
    until(&mut rt, settled);
    assert_eq!(top_ticket(&mut rt).as_deref(), Some("t-38"));
    assert!(has(&rt, "ticket-title"));
}
