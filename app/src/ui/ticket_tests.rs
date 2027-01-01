use std::sync::Arc;

use rune::Runtime;
use rune::rune_a11y::Action;
use serde_json::{Value, json};

use super::*;
use crate::client::Fetch;
use crate::fixtures::Fake;
use crate::fixtures::tickets::DETAILS;
use crate::ui::tickets;
use crate::ui_tests::{
    KEPT, MAC, PHONE, compare, has, home_settled, kept, read, rect, runtime, texts, until,
};

pub(super) fn settled(st: &State) -> bool {
    match st.top() {
        Screen::Ticket(t) => !matches!(t.read, Read::Loading),
        Screen::TicketSheet(s) => !s.busy,
        _ => true,
    }
}

pub(super) fn home(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    fake.set_token(KEPT, Some("tok".into()));
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt
}

/// Home read from `fake`, with ticket `id`'s page opened over it and read.
pub(super) fn opened(fake: &Arc<Fake>, size: (f32, f32), id: &str) -> Runtime<State> {
    let mut rt = home(fake, size);
    let id = id.to_owned();
    rt.update(move |st, _| open(st, id));
    until(&mut rt, settled);
    rt
}

pub(super) fn click(rt: &mut Runtime<State>, key: &str) {
    assert!(has(rt, key), "no {key}");
    crate::ui_tests::click(rt, key);
    until(rt, settled);
}

/// Clicks `key`, scrolled to first when it is under the page's foot.
fn reach(rt: &mut Runtime<State>, key: &str) {
    let ([x, y, w, h], at) = (rect(rt, "ticket-main"), rect(rt, key));
    if at[1] + at[3] > y + h {
        rt.wheel(x + w / 2.0, y + h / 2.0, y + h / 2.0 - at[1]);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
    }
    click(rt, key);
}

/// Opens `tab` of the ticket's page by a press.
pub(super) fn turn(rt: &mut Runtime<State>, tab: Tab) {
    click(rt, tab.key());
    rt.frame(1.0 / 60.0);
}

pub(super) fn shows(rt: &Runtime<State>, words: &str) -> bool {
    texts(rt).iter().any(|t| t == words)
}

pub(super) fn top_ticket(rt: &mut Runtime<State>) -> Option<String> {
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
pub(super) fn with_phases(fake: &Fake) {
    let mut d: Value =
        serde_json::from_str(DETAILS.iter().find(|(t, _, _)| *t == "t-38").unwrap().1).unwrap();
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
    crate::ui_tests::on_screen(rt)
        .into_iter()
        .find(|e| e.focused)
        .is_some_and(|e| {
            let [ex, ey, ew, eh] = e.rect;
            ex >= x && ey >= y && ex + ew <= x + w && ey + eh <= y + h
        })
}

/// The labels of the facts drawn in Details, in order.
pub(super) fn facts_order(rt: &Runtime<State>) -> Vec<String> {
    let order = [
        "State",
        "Pull request",
        "Changes",
        "Issue",
        "Milestone",
        "Review",
        "Priority",
        "Labels",
        "Filed",
        "On the shelf",
        "Waits on",
        "Holds up",
    ];
    let [x, y, w, h] = rect(rt, "ticket-facts");
    crate::ui_tests::on_screen(rt)
        .into_iter()
        .filter(|e| {
            let [ex, ey, _, _] = e.rect;
            ex >= x && ey >= y && ex < x + w && ey < y + h
        })
        .filter_map(|e| e.text)
        .filter(|t| order.contains(&t.as_str()))
        .collect()
}

/// A fixture's steps, every phase's, folded into one phase named Work.
fn phased(fake: &Fake, id: &str) -> usize {
    let mut d: Value =
        serde_json::from_str(DETAILS.iter().find(|(t, _, _)| *t == id).unwrap().1).unwrap();
    let steps: Vec<Value> = d["phases"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|p| p["steps"].as_array().unwrap().iter())
        .map(|s| json!({"at": s["at"], "source": "yard", "kind": "step", "text": s["text"], "stands_out": false}))
        .collect();
    let n = steps.len();
    let state = if d["group"] == "flight" {
        "now"
    } else {
        "done"
    };
    d["phases"] = json!([{"name": "Work", "state": state, "from": steps.first().map(|s| s["at"].clone()), "steps": steps}]);
    fake.serve(&format!("/api/tickets/{id}"), d.to_string());
    n
}

/// Everything a ticket's read holds is on one of its tabs, and a fact it lacks has no row.
#[test]
fn every_fixture_draws_what_it_holds_on_its_tabs() {
    for (id, _, _) in DETAILS {
        let fake = Arc::new(Fake::console());
        fake.set_token(KEPT, Some("tok".into()));
        let d = crate::client::ticket::get(&*fake, KEPT, id)
            .unwrap()
            .expect(id);
        let runs = crate::client::ticket::sessions(&*fake, KEPT, id).unwrap();
        let facts: Vec<&str> = [
            ("State", true),
            ("Pull request", d.pr.is_some()),
            ("Changes", d.pr_url.is_some()),
            ("Issue", d.issue.is_some() && d.issue_url.is_some()),
            (
                "Milestone",
                d.milestone().is_some() || super::picks::allowed(&d),
            ),
            ("Review", d.review.is_some()),
            (
                "Priority",
                d.priority_effective.as_deref() == Some("urgent") || super::picks::allowed(&d),
            ),
            ("Labels", !d.labels.is_empty() || super::picks::allowed(&d)),
            ("Filed", d.filed_at().is_some() || d.filed_by.is_some()),
            ("On the shelf", !d.shelves.is_empty()),
            ("Waits on", !d.blocked_by.is_empty()),
            ("Holds up", !d.blocks.is_empty()),
        ]
        .into_iter()
        .filter_map(|(label, held)| held.then_some(label))
        .collect();
        let spent = d
            .spend
            .as_ref()
            .is_some_and(|s| s.cost_jobs + s.no_cost_jobs.unwrap() > 0);
        for size in [PHONE, MAC] {
            let mut rt = opened(&fake, size, id);
            assert!(
                shows(&rt, &d.title) && has(&rt, "ticket-status"),
                "{id}: {:?}",
                texts(&rt)
            );
            assert_eq!(
                has(&rt, "ticket-answer"),
                Kind::of(&d) == Kind::Parked,
                "{id}"
            );
            assert_eq!(facts_order(&rt), facts, "{id} on {size:?}");
            assert_eq!(has(&rt, "ticket-problem"), d.problem.is_some(), "{id}");
            assert_eq!(
                has(&rt, "ticket-after"),
                d.after.is_some() || d.summary.is_some(),
                "{id}"
            );
            assert_eq!(
                has(&rt, "ticket-done-when"),
                !d.done_when.is_empty(),
                "{id}"
            );
            turn(&mut rt, Tab::Activity);
            for i in 0..d.phases.len() {
                assert!(has(&rt, &format!("phase-{i}")), "{id}: phase {i}");
            }
            turn(&mut rt, Tab::Decisions);
            for dec in &d.decisions {
                assert!(
                    has(&rt, &format!("decision-{}", dec.id)),
                    "{id}: {}",
                    dec.id
                );
            }
            for th in &d.threads {
                assert!(
                    has(&rt, &format!("ticket-thread-{}", th.topic)),
                    "{id}: {}",
                    th.title
                );
            }
            turn(&mut rt, Tab::Runs);
            for r in &runs {
                assert!(
                    has(&rt, &format!("session-{}", r.id)),
                    "{id}: session {}",
                    r.id
                );
            }
            assert_eq!(shows(&rt, "No sessions yet."), runs.is_empty(), "{id}");
            assert_eq!(has(&rt, "ticket-spend"), spent, "{id}");
        }
    }
}

#[test]
fn every_fixture_draws_its_phases_when_the_read_has_them() {
    for (id, _, _) in DETAILS {
        for size in [PHONE, MAC] {
            let fake = Arc::new(Fake::console());
            let steps = phased(&fake, id);
            let mut rt = opened(&fake, size, id);
            turn(&mut rt, Tab::Activity);
            assert!(has(&rt, "phase-0"), "{id}: {:?}", texts(&rt));
            assert!(shows(&rt, "Work"), "{id}");
            let held: Value =
                serde_json::from_str(DETAILS.iter().find(|(t, _, _)| t == id).unwrap().1).unwrap();
            let now = held["group"] == "flight";
            assert_eq!(
                has(&rt, "phase-0-steps"),
                now,
                "{id}: a phase starts open only when current"
            );
            if !now && steps > 0 {
                click(&mut rt, "phase-0");
                assert!(has(&rt, "phase-0-steps"), "{id}");
            }
            if steps > 0 {
                let first = read(&mut rt, |st| match st.top() {
                    Screen::Ticket(t) => match &t.read {
                        Read::Ready(d) => d.phases[0].steps[0].line(),
                        _ => String::new(),
                    },
                    _ => String::new(),
                });
                assert!(
                    shows(&rt, &first),
                    "{id}: step {first:?} in {:?}",
                    texts(&rt)
                );
            }
        }
    }
}

#[test]
fn the_page_is_one_centred_column_of_at_most_760_points() {
    let fake = Arc::new(Fake::console());
    for (width, column) in [(2000.0, 760.0), (899.0, 760.0), (PHONE.0, PHONE.0)] {
        let rt = opened(&fake, (width, 900.0), "t-38");
        let (page, title, facts) = (
            rect(&rt, "ticket"),
            rect(&rt, "ticket-title"),
            rect(&rt, "ticket-facts"),
        );
        let side = if page[2] >= crate::ui::WIDE {
            24.0
        } else {
            16.0
        };
        let wide = f32::min(column, page[2]) - 2.0 * side;
        assert!(
            (facts[2] - wide).abs() < 0.5,
            "{width}: the facts {facts:?} in {page:?}"
        );
        assert!(
            (facts[0] - title[0]).abs() < 0.5,
            "{width}: the head and the content share the column"
        );
        let (left, right) = (facts[0] - page[0], page[0] + page[2] - facts[0] - facts[2]);
        assert!(
            (left - right).abs() < 1.0,
            "{width}: centred, {left} left and {right} right"
        );
    }
}

#[test]
fn a_wrapped_title_has_room_between_its_lines() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        served(&fake, "t-44", |d| {
            d["title"] = json!(
                "Replay a Mac lane's events after a network break, in the order they were made, once each"
            );
        });
        let rt = opened(&fake, size, "t-44");
        let [_, _, _, h] = rect(&rt, "ticket-title");
        // The title takes two lines or more at both sizes, in 24 point type.
        assert!(
            h >= 2.0 * 24.0 * 1.2,
            "{size:?}: two lines of 24 point title are {h} high"
        );
    }
}

#[test]
fn the_pages_are_drawn() {
    for (size, tag) in [(PHONE, "phone"), (MAC, "mac")] {
        let fake = Arc::new(Fake::console());
        with_phases(&fake);
        let mut rt = opened(&fake, size, "t-38");
        compare(&mut rt, &format!("ticket-parked-{tag}"));
        turn(&mut rt, Tab::Activity);
        compare(&mut rt, &format!("ticket-activity-{tag}"));
        let mut rt = opened(&fake, size, "t-49");
        compare(&mut rt, &format!("ticket-question-{tag}"));
        super::ruling_tests::with_runs(&fake);
        let mut rt = opened(&fake, size, "t-49");
        turn(&mut rt, Tab::Runs);
        compare(&mut rt, &format!("ticket-runs-{tag}"));
        let mut rt = opened(&fake, size, "t-44");
        compare(&mut rt, &format!("ticket-running-{tag}"));
        turn(&mut rt, Tab::Decisions);
        click(&mut rt, "decision-ask-D-44-2");
        compare(&mut rt, &format!("ticket-decisions-{tag}"));
    }
}

#[test]
fn a_parked_ticket_has_unpark_and_answer_and_move_to_a_role_in_more() {
    let fake = Arc::new(Fake::console());
    let mut detail: Value =
        serde_json::from_str(DETAILS.iter().find(|(t, _, _)| *t == "t-38").unwrap().1).unwrap();
    detail["park"]["sweep_wait"] = json!({"since": 0, "at": 900_000});
    fake.serve("/api/tickets/t-38", detail.to_string());
    let mut rt = opened(&fake, PHONE, "t-38");
    assert!(
        shows(
            &rt,
            "Waiting for the sweep at 1 Jan 00:15. Waiting since 1 Jan 00:00."
        ),
        "{:?}",
        texts(&rt)
    );
    assert!(
        shows(&rt, "Parked for Flywheel: merge conflict in 2 files."),
        "{:?}",
        texts(&rt)
    );
    assert!(has(&rt, "ticket-unpark") && has(&rt, "ticket-answer") && !has(&rt, "ticket-move"));
    crate::ui::icons::assert_glyph(&rt, "ticket-more", "More");
    click(&mut rt, "ticket-more");
    assert!(has(&rt, "ticket-move"));
    // A ticket in flight has no park actions, but still offers title/text editing.
    let mut rt = opened(&fake, PHONE, "t-44");
    assert!(!has(&rt, "ticket-unpark") && !has(&rt, "ticket-answer") && has(&rt, "ticket-more"));
    click(&mut rt, "ticket-more");
    assert!(has(&rt, "ticket-edit") && !has(&rt, "ticket-move"));
}

#[test]
fn activity_opens_only_the_phases_that_are_current_or_hold_a_failure_and_expand_all_opens_the_rest()
{
    let fake = Arc::new(Fake::console());
    with_phases(&fake);
    let mut rt = opened(&fake, MAC, "t-38");
    turn(&mut rt, Tab::Activity);
    assert!(!has(&rt, "phase-0-steps") && has(&rt, "phase-1-steps") && has(&rt, "phase-2-steps"));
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
    assert!(read(
        &mut rt,
        |st| matches!(st.top(), Screen::Thread(t) if t.id == 2)
    ));
    // No question: the newest linked thread, its box focused.
    let fake = Arc::new(Fake::console());
    let mut d: Value =
        serde_json::from_str(DETAILS.iter().find(|(t, _, _)| *t == "t-49").unwrap().1).unwrap();
    d["question"] = Value::Null;
    // A park opens no thread now: this one is a thread an old park opened.
    d["threads"] = json!([{"place": "General", "title": "t-49 stopped in questions", "topic": 1}]);
    fake.serve("/api/tickets/t-49", d.to_string());
    let mut rt = opened(&fake, PHONE, "t-49");
    click(&mut rt, "ticket-answer");
    assert!(read(
        &mut rt,
        |st| matches!(st.top(), Screen::Thread(t) if t.id == 1)
    ));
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
    assert_eq!(draft, "t-38: ");
    assert!(focused_in(&mut rt, "compose-text"));
}

#[test]
fn unpark_sends_the_note_signed_and_asks_again_over_open_blockers() {
    let fake = Arc::new(Fake::console());
    fake.answer_each(
        "/api/tickets/t-38/unpark",
        &[
            (
                409,
                r#"{"ok":false,"error":"confirm","detail":["t-36 is not merged"]}"#,
            ),
            (200, r#"{"ok":true,"text":"Unparked t-38"}"#),
        ],
    );
    let mut rt = opened(&fake, PHONE, "t-38");
    click(&mut rt, "ticket-unpark");
    assert!(
        has(&rt, "ticket-sheet") && sent(&fake, "/unpark").is_empty(),
        "nothing goes until Confirm"
    );
    rt.update(|st, _| {
        if let Screen::TicketSheet(s) = st.top_mut() {
            s.words.text = "the flake is fixed".into();
        }
    });
    click(&mut rt, "ticket-sheet-confirm");
    assert!(has(&rt, "ticket-sheet-blockers") && shows(&rt, "t-36 is not merged"));
    assert!(shows(&rt, "Unpark anyway"));
    click(&mut rt, "ticket-sheet-confirm");
    assert_eq!(
        sent(&fake, "/api/tickets/t-38/unpark"),
        [
            json!({"note": "the flake is fixed"}),
            json!({"note": "the flake is fixed", "confirm": true})
        ]
    );
    let asked: Value = serde_json::from_str(&fake.challenges()[0]).unwrap();
    assert_eq!(asked["path"], "/api/tickets/t-38/unpark");
    assert_eq!(
        top_ticket(&mut rt).as_deref(),
        Some("t-38"),
        "the sheet closes"
    );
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
    assert_eq!(
        sent(&fake, "/api/tickets/t-38/park-move"),
        [json!({"to": "switchyard", "why": "it is a host fault"})]
    );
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
    assert_eq!(
        rt.take_url_requests(),
        [pr.to_owned(), format!("{pr}/files")]
    );
    let mut rt = opened(&fake, MAC, "t-49");
    click(&mut rt, "ticket-issue");
    assert_eq!(
        rt.take_url_requests(),
        ["https://github.com/example/fiber/issues/5290"]
    );
}

#[test]
fn a_running_row_of_system_opens_its_ticket() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, PHONE);
    rt.update(|st, _| super::super::system::open(st));
    until(&mut rt, |_| true);
    let start = std::time::Instant::now();
    while !has(&rt, "system-tab-work") {
        assert!(start.elapsed().as_secs() < 10, "{:?}", texts(&rt));
        rt.frame(1.0 / 60.0);
    }
    click(&mut rt, "system-tab-work");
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

fn stub_named(rt: &mut Runtime<State>) -> Option<String> {
    read(rt, |st| match st.top() {
        Screen::Stub(s) => Some(s.name.clone()),
        _ => None,
    })
}

/// The run whose page is on top.
fn run_shown(rt: &mut Runtime<State>) -> Option<i64> {
    read(rt, |st| match st.top() {
        Screen::Session(s) => Some(s.run),
        _ => None,
    })
}

/// The ink of the first text element showing `words`.
fn ink_of(rt: &Runtime<State>, words: &str) -> rune::Color {
    crate::ui_tests::on_screen(rt)
        .into_iter()
        .find(|e| e.text.as_deref() == Some(words))
        .unwrap_or_else(|| panic!("no {words:?} in {:?}", texts(rt)))
        .text_color
        .expect("text has an ink")
}

pub(super) fn served(fake: &Fake, id: &str, edit: impl FnOnce(&mut Value)) {
    let mut d: Value =
        serde_json::from_str(DETAILS.iter().find(|(t, _, _)| *t == id).unwrap().1).unwrap();
    edit(&mut d);
    fake.serve(&format!("/api/tickets/{id}"), d.to_string());
}

#[test]
fn rental_waits_explain_why_claimed_and_ready_tickets_wait() {
    for (id, reason, cause, expected) in [
        (
            "t-47",
            "host_waking",
            "setup",
            "Waiting for box to finish setup.",
        ),
        (
            "t-51",
            "host_spend",
            "limit",
            "Waiting for box: its monthly spending limit does not leave enough to run.",
        ),
    ] {
        let fake = Arc::new(Fake::console());
        served(&fake, id, |d| {
            d["waiting"] = json!({"reason": reason, "cause": cause, "host": "box"})
        });
        let rt = opened(&fake, MAC, id);
        assert!(shows(&rt, expected), "{:?}", texts(&rt));
    }
}

#[test]
fn a_blocked_unclaimed_ticket_reads_blocked_not_ready() {
    let fake = Arc::new(Fake::console());
    let rt = opened(&fake, MAC, "t-51");
    assert!(shows(&rt, "Blocked"), "{:?}", texts(&rt));
    assert!(!shows(&rt, "Ready"));
    assert!(facts_order(&rt).first().is_some_and(|f| f == "State"));
}

#[test]
fn waits_on_lists_open_then_closed_and_a_closed_row_is_quiet_and_opens_its_ticket() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "t-51");
    assert!(shows(&rt, "Waits on") && !shows(&rt, "Holds up"));
    assert!(has(&rt, "edge-waits-t-50") && has(&rt, "edge-waits-t-39"));
    assert!(
        rect(&rt, "edge-waits-t-50")[1] < rect(&rt, "edge-waits-t-39")[1],
        "open first"
    );
    assert!(shows(&rt, "Copy mode") && shows(&rt, "Base-commit check"));
    assert_ne!(
        ink_of(&rt, "t-50"),
        ink_of(&rt, "t-39"),
        "the closed row is quiet"
    );
    assert_ne!(ink_of(&rt, "Copy mode"), ink_of(&rt, "Base-commit check"));
    click(&mut rt, "edge-waits-t-39");
    assert_eq!(top_ticket(&mut rt).as_deref(), Some("t-39"));
    // t-39 holds t-51 up: that group is drawn, and the other is not.
    assert!(shows(&rt, "Holds up") && !shows(&rt, "Waits on") && has(&rt, "edge-holds-t-51"));
    // A ticket with neither has no such row.
    let rt = opened(&fake, PHONE, "t-38");
    assert!(!shows(&rt, "Waits on") && !shows(&rt, "Holds up"));
}

#[test]
fn the_taker_is_the_role_the_park_names_else_surveyor() {
    let fake = Arc::new(Fake::console());
    // t-38's park is flywheel's: Answer opens flywheel's Direct, not surveyor's.
    let mut rt = opened(&fake, PHONE, "t-38");
    assert!(
        shows(&rt, "Parked for Flywheel: merge conflict in 2 files."),
        "{:?}",
        texts(&rt)
    );
    click(&mut rt, "ticket-answer");
    assert!(read(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if c.place == Place::Role("flywheel".into()))
    ));
    // A park that names nobody goes to surveyor.
    served(&fake, "t-38", |d| d["park"]["who"] = Value::Null);
    let mut rt = opened(&fake, PHONE, "t-38");
    click(&mut rt, "ticket-answer");
    assert!(read(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if c.place == Place::Role("surveyor".into()))
    ));
}

#[test]
fn answer_keeps_a_saved_draft_and_puts_the_tickets_reference_at_its_head() {
    let draft = |rt: &mut Runtime<State>| {
        read(rt, |st| match st.top() {
            Screen::Channel(c) => c.draft.text().to_owned(),
            _ => String::new(),
        })
    };
    let answered = |saved: &str| {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, PHONE);
        let saved: crate::ui::compose::Saved =
            serde_json::from_value(json!({"text": saved, "picks": []})).unwrap();
        rt.update(move |st, _| {
            crate::prefs::set(&mut st.prefs, "draft:role:flywheel", &saved).unwrap();
            open(st, "t-38".into());
        });
        until(&mut rt, settled);
        click(&mut rt, "ticket-answer");
        let first = draft(&mut rt);
        // Pressing Answer again does not add it twice.
        rt.update(|st, _| open(st, "t-38".into()));
        until(&mut rt, settled);
        click(&mut rt, "ticket-answer");
        assert_eq!(draft(&mut rt), first);
        first
    };
    assert_eq!(answered("@flywheel hello"), "@flywheel t-38: hello");
    assert_eq!(answered("hello"), "t-38: hello");
    assert_eq!(answered("@flywheel t-38: hello"), "@flywheel t-38: hello");
    assert_eq!(answered("t-38: hello"), "t-38: hello");
    assert_eq!(answered("@flywheel"), "@flywheel t-38: ");
}

/// The list on top: its tab, label and milestone, and whether the rest start empty.
fn listed(rt: &mut Runtime<State>) -> Option<tickets::Filters> {
    read(rt, |st| match st.top() {
        Screen::Tickets(t) => Some(tickets::filters(t)),
        _ => None,
    })
}

#[test]
fn the_milestone_and_each_label_open_tickets_filtered_and_back_returns() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        served(&fake, "t-44", |d| d["milestone"] = json!("App"));
        let mut rt = opened(&fake, size, "t-44");
        assert!(shows(&rt, "App") && shows(&rt, "improve"));
        let before = read(&mut rt, |st| st.screens.len());
        // t-44 is running: the list opens on Running.
        reach(&mut rt, "ticket-milestone");
        until(&mut rt, tickets::settled);
        assert_eq!(
            listed(&mut rt),
            Some((tickets::Tab::Running, None, Some(Some("App".into())), true))
        );
        assert_eq!(read(&mut rt, |st| st.screens.len()), before + 1);
        click(&mut rt, "back");
        assert_eq!(top_ticket(&mut rt).as_deref(), Some("t-44"));
        reach(&mut rt, "ticket-label-improve");
        until(&mut rt, tickets::settled);
        assert_eq!(
            listed(&mut rt),
            Some((tickets::Tab::Running, Some("improve".into()), None, true))
        );
        assert!(has(&rt, "tickets-row-t-44"));
        click(&mut rt, "back");
        assert_eq!(top_ticket(&mut rt).as_deref(), Some("t-44"));
        assert!(stub_named(&mut rt).is_none());
    }
    // A done ticket's label opens on Done; a ready one's on Open.
    for (id, label, tab) in [
        ("t-40", "area:panes", tickets::Tab::Done),
        ("t-58", "area:status", tickets::Tab::Open),
    ] {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, id);
        reach(&mut rt, &format!("ticket-label-{label}"));
        until(&mut rt, tickets::settled);
        assert_eq!(listed(&mut rt), Some((tab, Some(label.into()), None, true)));
        assert!(has(&rt, &format!("tickets-row-{id}")));
    }
}

/// t-38 with one step of each kind that stands out.
pub(super) fn with_standouts(fake: &Fake) {
    let mut d: Value =
        serde_json::from_str(DETAILS.iter().find(|(t, _, _)| *t == "t-38").unwrap().1).unwrap();
    let at = 1_796_200_000_000_i64;
    d["phases"] = json!([
        {"name": "Review", "state": "done", "from": at, "steps": [
            {"at": at, "source": "yard", "kind": "failure", "text": "The gate failed", "stands_out": true, "run": 12},
            {"at": at, "source": "yard", "kind": "finding", "text": "Unused import", "stands_out": "finding",
             "finding": {"severity": "p2", "file": "app/src/ui.rs", "text": "Unused import in the poll", "resolution": null}},
            {"at": at, "source": "yard", "kind": "finding", "text": "Late", "stands_out": "finding",
             "finding": {"severity": "p1", "file": "app/src/lib.rs", "text": "A panic on empty", "resolution": "fixed in round 2"}},
            {"at": at, "source": "flywheel", "kind": "decision", "stands_out": true, "post": {"text": "Keep going"}, "reason": "the flake is known"}
        ]}
    ]);
    fake.serve("/api/tickets/t-38", d.to_string());
}

#[test]
fn a_failure_links_its_log_a_finding_is_a_card_and_a_role_action_has_the_roles_mark() {
    let fake = Arc::new(Fake::console());
    with_standouts(&fake);
    let mut rt = opened(&fake, MAC, "t-38");
    turn(&mut rt, Tab::Activity);
    assert!(has(&rt, "phase-0-steps"));
    for words in [
        "P2",
        "app/src/ui.rs",
        "Unused import in the poll",
        "Open",
        "P1",
        "app/src/lib.rs",
        "A panic on empty",
        "Resolved: fixed in round 2",
    ] {
        assert!(shows(&rt, words), "{words}: {:?}", texts(&rt));
    }
    assert!(has(&rt, "step-0-1") && has(&rt, "step-0-2"));
    assert!(shows(&rt, "Flywheel: Keep going") && shows(&rt, "the flake is known"));
    assert!(has(&rt, "step-0-3"));
    assert!(
        has(&rt, "mark-flywheel"),
        "{:?}",
        crate::ui_tests::on_screen(&rt)
            .into_iter()
            .filter_map(|e| e.key)
            .collect::<Vec<_>>()
    );
    let [x, y, w, h] = rect(&rt, "step-0-3");
    let mark = crate::ui_tests::on_screen(&rt)
        .into_iter()
        .filter(|e| e.key.as_deref() == Some("mark-flywheel"))
        .any(|e| {
            let [mx, my, mw, mh] = e.rect;
            mx >= x && my >= y && mx + mw <= x + w && my + mh <= y + h
        });
    assert!(mark, "the role's mark sits in its row");
    click(&mut rt, "step-log-0-0");
    assert_eq!(run_shown(&mut rt), Some(12));
}

#[test]
fn pressing_a_run_opens_its_page_which_says_when_it_ended_and_its_events() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "t-49");
    turn(&mut rt, Tab::Runs);
    assert!(
        !texts(&rt)
            .iter()
            .any(|t| t.contains("ended") || t.contains("events")),
        "{:?}",
        texts(&rt)
    );
    click(&mut rt, "session-12");
    assert_eq!(run_shown(&mut rt), Some(12));
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Session(s) if !matches!(s.read, crate::ui::session::Read::Loading)),
    );
    assert!(
        shows(&rt, "Session 12") && has(&rt, "event-5"),
        "{:?}",
        texts(&rt)
    );
    assert!(
        texts(&rt)
            .iter()
            .any(|t| t.contains("· ended ") && t.contains("· 6 events")),
        "{:?}",
        texts(&rt)
    );
    assert!(!shows(&rt, "Not built yet"));
}

#[test]
fn a_merged_tickets_done_boxes_say_who_claimed_it_and_which_review_confirmed_it() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, MAC, "t-39");
    assert!(has(&rt, "done-box-0"));
    rt.frame(1.0 / 60.0);
    let boxed = crate::ui_tests::on_screen(&rt)
        .into_iter()
        .find(|e| e.key.as_deref() == Some("done-box-0"))
        .unwrap();
    let said = boxed
        .description
        .clone()
        .or(boxed.help.clone())
        .expect("an accessible description");
    assert!(
        said.contains("Claimed by box") && said.contains("a-model") && said.contains("round 1"),
        "{said}"
    );
    assert_eq!(boxed.help.as_deref(), Some(said.as_str()));
    assert!(boxed.focusable, "focus can reach it");
    // A ticket not merged has unticked boxes with no such description.
    let rt = opened(&fake, MAC, "t-41");
    let open = crate::ui_tests::on_screen(&rt)
        .into_iter()
        .find(|e| e.key.as_deref() == Some("done-box-0"))
        .unwrap();
    assert!(open.description.is_none() && !open.focusable);
}

#[test]
fn an_open_ticket_page_reads_again_on_the_polling_schedule() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "t-44");
    assert!(shows(&rt, "Running"), "{:?}", texts(&rt));
    served(&fake, "t-44", |d| d["group"] = json!("done"));
    rt.frame(1.0 / 60.0);
    assert!(
        shows(&rt, "Running"),
        "nothing re-reads before the interval"
    );
    rt.frame(home::EVERY + 1.0);
    let start = std::time::Instant::now();
    while !shows(&rt, "Done") {
        assert!(start.elapsed().as_secs() < 10, "{:?}", texts(&rt));
        rt.frame(1.0 / 60.0);
    }
    assert!(!shows(&rt, "Running"));
}

#[test]
fn the_page_draws_markdown_in_its_problem_not_as_typed() {
    let fake = Arc::new(Fake::console());
    served(&fake, "t-51", |d| {
        d["problem"] = json!("It is **bold** and `code`.")
    });
    let rt = opened(&fake, MAC, "t-51");
    let shown = texts(&rt);
    assert!(
        !shown.iter().any(|t| t.contains("**") || t.contains('`')),
        "markdown drawn as typed: {shown:?}"
    );
}

/// A ticket whose text uses bold, code, a list, links and a checklist, as tickets are written.
fn written_in_markdown(fake: &Fake) {
    served(fake, "t-51", |d| {
        d["problem"] = json!(
            "The lease is **not** renewed by `yard wait`. See t-38 and [the doc](https://example.com/lease).\n\n\
             - a lane that stops\n- a lane that moves\n\n- [ ] read the lease\n- [x] write the test"
        );
        d["after"] = json!("A lease that lapses is **back** within a minute.");
        d["done_when"] = json!(["The `lease` is **renewed**", "t-39 says so"]);
        d["decisions"] = json!([{
            "id": "D-51-1", "text": "Renew in `wait`, not in **claim**", "kind": "owner",
            "decided_by": "flywheel", "ratified_by": null, "replaced_by": null, "at": 1796190000000_i64
        }]);
    });
}

#[test]
fn a_ticket_written_in_markdown_is_drawn_on_the_mac_and_phone_light_and_dark() {
    for (size, tag) in [(PHONE, "phone"), (MAC, "mac")] {
        for dark in [false, true] {
            let fake = Arc::new(Fake::console());
            written_in_markdown(&fake);
            let mut rt = opened(&fake, size, "t-51");
            rt.set_system_dark(dark);
            rt.frame(1.0 / 60.0);
            let shade = if dark { "dark" } else { "light" };
            let mut drawing = format!("ticket-markdown-{tag}-{shade}");
            // The partially clipped link samples different ink on macOS.
            if cfg!(target_os = "macos") && drawing == "ticket-markdown-phone-light" {
                drawing.push_str("-macos");
            }
            compare(&mut rt, &drawing);
        }
    }
}

#[test]
fn the_pages_markdown_shows_no_marks_as_typed_and_its_references_are_links() {
    let fake = Arc::new(Fake::console());
    written_in_markdown(&fake);
    let mut rt = opened(&fake, MAC, "t-51");
    let mut shown = texts(&rt);
    turn(&mut rt, Tab::Decisions);
    shown.extend(texts(&rt));
    turn(&mut rt, Tab::Overview);
    for typed in ["**", "`", "- ", "[ ]", "[x]", "](", "D\\-"] {
        assert!(
            !shown.iter().any(|t| t.contains(typed)),
            "{typed:?} drawn as typed: {shown:?}"
        );
    }
    assert!(shown.iter().any(|t| t.contains("D-51-1")), "{shown:?}");
    // The problem's task list draws a checkbox per task: `- [ ]` unchecked, `- [x]` checked.
    let boxes: Vec<_> = crate::ui_tests::on_screen(&rt)
        .into_iter()
        .filter(|e| e.role == "checkbox")
        .collect();
    let states: Vec<_> = boxes
        .iter()
        .map(|e| (e.label.clone().unwrap_or_default(), e.item_selected))
        .collect();
    assert_eq!(
        states,
        [
            ("read the lease".to_owned(), false),
            ("write the test".to_owned(), true)
        ],
        "task boxes: {states:?}"
    );
    // A `t-<n>` in the problem is a link to that ticket's page, as in a post.
    let start = std::time::Instant::now();
    while rt.accessibility_action_by_role("link", "t-38", Action::Click, None) != Ok(true) {
        assert!(
            start.elapsed().as_secs() < 10,
            "no t-38 link: {:?}",
            texts(&rt)
        );
        rt.frame(1.0 / 60.0);
    }
    rt.frame(1.0 / 60.0);
    until(&mut rt, settled);
    assert_eq!(top_ticket(&mut rt).as_deref(), Some("t-38"));
}

#[test]
fn a_decision_and_a_park_reason_are_markdown_of_their_own_and_done_when_items_draw_boxes() {
    let fake = Arc::new(Fake::console());
    served(&fake, "t-51", |d| {
        d["decisions"] = json!([{
            "id": "D-51-1", "text": "- first\n- second", "kind": "owner",
            "decided_by": "flywheel", "ratified_by": null, "replaced_by": null, "at": 1796190000000_i64
        }]);
        d["done_when"] = json!(["- [ ] read it", "- [x] write it"]);
    });
    let mut rt = opened(&fake, MAC, "t-51");
    turn(&mut rt, Tab::Decisions);
    let mut shown = texts(&rt);
    turn(&mut rt, Tab::Overview);
    shown.extend(texts(&rt));
    // The id is its own text, so the list in the decision is a list, not a literal "- first".
    assert!(shown.iter().any(|t| t == "D-51-1"), "{shown:?}");
    assert!(
        !shown
            .iter()
            .any(|t| t.contains("- first") || t.contains("D-51-1: ")),
        "{shown:?}"
    );
    assert!(
        shown.iter().any(|t| t.contains("first")) && shown.iter().any(|t| t.contains("second")),
        "{shown:?}"
    );
    // Each Done-when item draws a box, not brackets.
    for i in 0..2 {
        let b = crate::ui_tests::on_screen(&rt)
            .into_iter()
            .find(|e| e.key.as_deref() == Some(&format!("done-box-{i}")))
            .unwrap();
        let named = Some("Not done");
        assert_eq!(b.accessible_name.as_deref(), named, "box {i}");
        assert!(b.text.is_none(), "box {i} is drawn, not typed");
    }
    assert!(
        !shown.iter().any(|t| t.contains("[ ]") || t.contains("[x]")),
        "{shown:?}"
    );
}

#[test]
fn a_parked_reason_ending_in_a_fence_is_not_joined_to_the_since_words() {
    let fake = Arc::new(Fake::console());
    with_phases(&fake);
    served(&fake, "t-38", |d| {
        d["park"]["reason"] = json!("needs this:\n\n```\nyard wait\n```");
    });
    let rt = opened(&fake, MAC, "t-38");
    let shown = texts(&rt);
    assert!(
        shown
            .iter()
            .any(|t| t.contains("yard wait") && !t.contains("Since")),
        "{shown:?}"
    );
    assert!(
        shown
            .iter()
            .any(|t| t.starts_with("Since ") && !t.contains("yard wait")),
        "{shown:?}"
    );
}

/// Types the reason the Stop form sends.
fn reason(rt: &mut Runtime<State>, why: &str) {
    let why = why.to_owned();
    rt.update(move |st, _| {
        if let Screen::Act(a) = st.top_mut() {
            a.why.text = why.clone();
        }
    });
}

/// The reason the form on top holds, as typed.
fn typed(rt: &mut Runtime<State>) -> String {
    read(rt, |st| match st.top() {
        Screen::Act(a) => a.why.text.clone(),
        _ => String::new(),
    })
}

/// Once the Stop has landed: the form is still open and not busy, or the page is back on top
/// and its read has landed.
fn after_stop(st: &State) -> bool {
    match st.top() {
        Screen::Act(a) => !a.busy,
        Screen::Ticket(t) => !matches!(t.read, Read::Loading),
        _ => true,
    }
}

/// The page on top shows its ticket parked.
fn parked_read(st: &State) -> bool {
    matches!(st.top(), Screen::Ticket(t) if matches!(&t.read, Read::Ready(d) if Kind::of(d) == Kind::Parked))
}

#[test]
fn stop_shows_for_a_running_ticket_and_one_waiting_on_ci_and_not_for_the_rest() {
    let fake = Arc::new(Fake::console());
    served(&fake, "t-47", |d| d["position"] = json!("waiting on CI"));
    for id in ["t-41", "t-47"] {
        let rt = opened(&fake, PHONE, id);
        assert!(has(&rt, "ticket-stop"), "{id} is in flight");
        assert!(shows(&rt, "Stop"), "{id} is in flight");
    }
    for id in ["t-38", "t-55", "t-51", "t-39"] {
        let rt = opened(&fake, PHONE, id);
        assert!(!has(&rt, "ticket-stop"), "{id} is not in flight");
    }
}

#[test]
fn stop_sends_the_ticket_and_reason_signed_and_a_blank_reason_sends_nothing() {
    let fake = Arc::new(Fake::console());
    fake.answer_each(
        "/api/actions/stop-lane",
        &[(200, r#"{"ok":true,"text":"Stopped t-41; it is parked"}"#)],
    );
    let mut rt = opened(&fake, PHONE, "t-41");
    click(&mut rt, "ticket-stop");
    assert!(
        has(&rt, "act-why") && has(&rt, "pick-t-41"),
        "the form opens with the ticket picked"
    );
    click(&mut rt, "act-confirm");
    assert!(
        shows(&rt, "Say why you are stopping it"),
        "{:?}",
        texts(&rt)
    );
    assert!(
        sent(&fake, "/api/actions/stop-lane").is_empty(),
        "a blank reason sends nothing"
    );
    reason(&mut rt, "wrong plan");
    click(&mut rt, "act-confirm");
    until(&mut rt, after_stop);
    assert_eq!(
        sent(&fake, "/api/actions/stop-lane"),
        [json!({"ticket": "t-41", "why": "wrong plan"})]
    );
    let asked: Value = serde_json::from_str(&fake.challenges()[0]).unwrap();
    assert_eq!(asked["path"], "/api/actions/stop-lane");
}

#[test]
fn an_accepted_stop_closes_the_form_and_the_head_says_stopping_until_a_read_shows_it_parked() {
    let fake = Arc::new(Fake::console());
    fake.answer_each(
        "/api/actions/stop-lane",
        &[(200, r#"{"ok":true,"text":"Stopped t-41; it is parked"}"#)],
    );
    let mut rt = opened(&fake, PHONE, "t-41");
    let mut parked: Value =
        serde_json::from_str(DETAILS.iter().find(|(t, _, _)| *t == "t-41").unwrap().1).unwrap();
    parked["group"] = json!("parked");
    fake.hold_next_read("/api/tickets/t-41", parked.to_string());
    click(&mut rt, "ticket-stop");
    reason(&mut rt, "wrong plan");
    click(&mut rt, "act-confirm");
    // The page reads the ticket again once the Stop lands (6373): that GET is held until released,
    // so the test waits for it to be asked, and for the form to close, before it looks at the page.
    let watch = Arc::clone(&fake);
    until(&mut rt, move |st| {
        asked_ticket(&watch, "t-41") == 2 && matches!(st.top(), Screen::Ticket(_))
    });
    assert_eq!(
        top_ticket(&mut rt).as_deref(),
        Some("t-41"),
        "the form closes"
    );
    assert!(
        shows(&rt, "Stopping…") && has(&rt, "ticket-stop"),
        "{:?}",
        texts(&rt)
    );
    assert!(
        !has(&rt, "ticket-warning"),
        "an answer with no warning adds no line"
    );
    fake.release_next_read();
    until(&mut rt, parked_read);
    assert!(!shows(&rt, "Stopping…") && !has(&rt, "ticket-stop") && has(&rt, "ticket-unpark"));
}

#[test]
fn an_accepted_stop_with_a_warning_shows_it_under_the_head_until_it_is_closed_or_the_ticket_parks()
{
    let fake = Arc::new(Fake::console());
    fake.answer_each(
        "/api/actions/stop-lane",
        &[(200, "{\"ok\":true,\"text\":\"Stopped t-41; it is parked\\nthe box kept a half-written commit\"}")],
    );
    let mut rt = opened(&fake, PHONE, "t-41");
    click(&mut rt, "ticket-stop");
    reason(&mut rt, "wrong plan");
    let (before, gets) = (read(&mut rt, |st| st.ran), asked_ticket(&fake, "t-41"));
    click(&mut rt, "act-confirm");
    until(&mut rt, move |st| st.ran > before && after_stop(st));
    assert!(
        asked_ticket(&fake, "t-41") > gets,
        "the accepted Stop reads the ticket again"
    );
    assert!(
        shows(&rt, "the box kept a half-written commit"),
        "{:?}",
        texts(&rt)
    );
    assert!(has(&rt, "ticket-warning") && has(&rt, "ticket-warning-close"));
    click(&mut rt, "ticket-warning-close");
    assert!(!has(&rt, "ticket-warning"), "closing it removes the line");
}

#[test]
fn a_warning_goes_when_a_read_shows_the_ticket_parked() {
    let fake = Arc::new(Fake::console());
    fake.answer_each(
        "/api/actions/stop-lane",
        &[(
            200,
            "{\"ok\":true,\"text\":\"Stopped t-41; it is parked\\nagain\"}",
        )],
    );
    let mut rt = opened(&fake, PHONE, "t-41");
    click(&mut rt, "ticket-stop");
    reason(&mut rt, "still wrong");
    let before = read(&mut rt, |st| st.ran);
    click(&mut rt, "act-confirm");
    until(&mut rt, move |st| st.ran > before && after_stop(st));
    assert!(has(&rt, "ticket-warning"));
    served(&fake, "t-41", |d| d["group"] = json!("parked"));
    rt.update(|st, _| {
        tick(st);
    });
    until(&mut rt, parked_read);
    assert!(
        !has(&rt, "ticket-warning"),
        "a read that shows it parked clears the line"
    );
}

#[test]
fn a_refused_stop_keeps_the_form_and_its_reason_and_reads_the_ticket_again_when_it_closes() {
    let fake = Arc::new(Fake::console());
    fake.answer_each(
        "/api/actions/stop-lane",
        &[(409, r#"{"ok":false,"error":"t-41 is not running"}"#)],
    );
    let mut rt = opened(&fake, PHONE, "t-41");
    click(&mut rt, "ticket-stop");
    reason(&mut rt, "wrong plan");
    click(&mut rt, "act-confirm");
    until(&mut rt, after_stop);
    assert!(
        has(&rt, "act-why") && shows(&rt, "Not sent: t-41 is not running"),
        "{:?}",
        texts(&rt)
    );
    assert_eq!(
        typed(&mut rt),
        "wrong plan",
        "the reason stays typed after a refusal"
    );
    served(&fake, "t-41", |d| d["group"] = json!("parked"));
    rt.update(|st, _| crate::ui::back(st));
    until(&mut rt, parked_read);
    assert_eq!(top_ticket(&mut rt).as_deref(), Some("t-41"));
    assert!(
        has(&rt, "ticket-unpark") && !has(&rt, "ticket-stop"),
        "the page read the ticket again"
    );
}

#[test]
fn a_stop_on_a_ticket_that_parked_before_the_press_says_so_and_reads_it_again() {
    let fake = Arc::new(Fake::console());
    fake.answer_each(
        "/api/actions/stop-lane",
        &[(409, r#"{"ok":false,"error":"t-41 is already parked"}"#)],
    );
    let mut rt = opened(&fake, PHONE, "t-41");
    click(&mut rt, "ticket-stop");
    reason(&mut rt, "wrong plan");
    click(&mut rt, "act-confirm");
    until(&mut rt, after_stop);
    assert!(
        shows(&rt, "Not sent: t-41 is already parked"),
        "{:?}",
        texts(&rt)
    );
    served(&fake, "t-41", |d| d["group"] = json!("parked"));
    rt.update(|st, _| crate::ui::back(st));
    until(&mut rt, parked_read);
    assert!(!has(&rt, "ticket-stop") && has(&rt, "ticket-unpark"));
}

#[test]
fn a_stop_the_owner_backs_out_of_still_lands_on_the_page_with_its_warning() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(
        200,
        r#"{"ok":true,"text":"Stopped t-41; it is parked\nagain"}"#,
    );
    let mut rt = opened(&fake, PHONE, "t-41");
    click(&mut rt, "ticket-stop");
    reason(&mut rt, "wrong plan");
    fake.hold_writes();
    crate::ui_tests::click(&mut rt, "act-confirm");
    until(&mut rt, |st| matches!(st.top(), Screen::Act(a) if a.busy));
    rt.update(|st, _| crate::ui::back(st));
    assert_eq!(
        top_ticket(&mut rt).as_deref(),
        Some("t-41"),
        "Back leaves the page on top"
    );
    fake.release_writes();
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Ticket(t) if t.stopping && t.warning.is_some()),
    );
    assert_eq!(sent(&fake, "/api/actions/stop-lane").len(), 1);
    assert!(
        has(&rt, "ticket-warning"),
        "the accepted answer's warning reaches the page"
    );
    assert!(
        shows(&rt, "Stopping…"),
        "the page shows the stop until a read says parked"
    );
}

#[test]
fn a_stop_the_console_does_not_answer_keeps_the_form_and_says_so() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "t-41");
    click(&mut rt, "ticket-stop");
    reason(&mut rt, "wrong plan");
    fake.fall_silent();
    click(&mut rt, "act-confirm");
    until(&mut rt, after_stop);
    assert!(
        has(&rt, "act-why") && shows(&rt, "Not sent: Yard did not answer"),
        "{:?}",
        texts(&rt)
    );
    assert_eq!(
        typed(&mut rt),
        "wrong plan",
        "the reason stays typed after no answer"
    );
}

/// How many reads of ticket `id` the console has been asked for.
fn asked_ticket(fake: &Fake, id: &str) -> usize {
    let tail = format!("/api/tickets/{id}");
    fake.asked()
        .iter()
        .filter(|url| url.ends_with(&tail))
        .count()
}

#[test]
fn a_read_begun_before_an_accepted_stop_does_not_put_back_the_running_ticket() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(200, r#"{"ok":true,"text":"Stopped t-41; it is parked"}"#);
    let running = DETAILS
        .iter()
        .find(|(t, _, _)| *t == "t-41")
        .unwrap()
        .1
        .to_owned();
    let mut rt = opened(&fake, PHONE, "t-41");
    served(&fake, "t-41", |d| d["group"] = json!("parked"));
    fake.hold_next_read("/api/tickets/t-41", running);
    rt.update(|st, _| {
        tick(st);
    });
    let watch = Arc::clone(&fake);
    until(&mut rt, move |_| asked_ticket(&watch, "t-41") == 2);
    click(&mut rt, "ticket-stop");
    reason(&mut rt, "wrong plan");
    click(&mut rt, "act-confirm");
    until(&mut rt, parked_read);
    assert!(
        has(&rt, "ticket-unpark") && !has(&rt, "ticket-stop"),
        "{:?}",
        texts(&rt)
    );
    let before = read(&mut rt, |st| st.ran);
    fake.release_next_read();
    until(&mut rt, move |st| st.ran > before);
    assert!(
        read(&mut rt, parked_read),
        "a read begun before the Stop put back the running ticket"
    );
    assert!(
        has(&rt, "ticket-unpark") && !has(&rt, "ticket-stop"),
        "{:?}",
        texts(&rt)
    );
}

#[test]
fn a_warning_goes_when_another_ticket_is_opened_over_its_page() {
    let fake = Arc::new(Fake::console());
    fake.answer_each(
        "/api/actions/stop-lane",
        &[(
            200,
            "{\"ok\":true,\"text\":\"Stopped t-41; it is parked\\nagain\"}",
        )],
    );
    let mut rt = opened(&fake, PHONE, "t-41");
    click(&mut rt, "ticket-stop");
    reason(&mut rt, "still wrong");
    click(&mut rt, "act-confirm");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Ticket(t) if t.warning.is_some()),
    );
    assert!(has(&rt, "ticket-warning"));
    rt.update(|st, _| crate::ui::ticket::open(st, "t-47".into()));
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Ticket(t) if t.id == "t-47"),
    );
    until(&mut rt, settled);
    rt.update(|st, _| crate::ui::back(st));
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Ticket(t) if t.id == "t-41"),
    );
    until(&mut rt, settled);
    assert!(
        !has(&rt, "ticket-warning"),
        "a page another ticket was opened over loses its warning"
    );
}

#[test]
fn a_stop_in_flight_sends_once_and_the_form_is_busy_until_it_lands() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(200, r#"{"ok":true,"text":"Stopped t-41; it is parked"}"#);
    let mut rt = opened(&fake, PHONE, "t-41");
    click(&mut rt, "ticket-stop");
    reason(&mut rt, "wrong plan");
    fake.hold_writes();
    crate::ui_tests::click(&mut rt, "act-confirm");
    until(&mut rt, |st| matches!(st.top(), Screen::Act(a) if a.busy));
    rt.frame(1.0 / 60.0);
    assert_eq!(
        sent(&fake, "/api/actions/stop-lane").len(),
        1,
        "the first press is in flight"
    );
    assert!(shows(&rt, "Sending"), "{:?}", texts(&rt));
    crate::ui_tests::click(&mut rt, "act-confirm");
    rt.frame(1.0 / 60.0);
    assert_eq!(
        sent(&fake, "/api/actions/stop-lane").len(),
        1,
        "a second press while in flight sends nothing"
    );
    fake.release_writes();
    until(&mut rt, after_stop);
    assert_eq!(sent(&fake, "/api/actions/stop-lane").len(), 1);
}

#[test]
fn the_stop_form_from_a_running_ticket_and_the_stopping_page_are_drawn() {
    for (size, tag) in [(PHONE, "phone"), (MAC, "mac")] {
        let fake = Arc::new(Fake::console());
        fake.answer_each(
            "/api/actions/stop-lane",
            &[(200, "{\"ok\":true,\"text\":\"Stopped t-41; it is parked\\nthe box kept a half-written commit\"}")],
        );
        let mut rt = opened(&fake, size, "t-41");
        click(&mut rt, "ticket-stop");
        reason(&mut rt, "wrong plan");
        compare(&mut rt, &format!("ticket-stop-form-{tag}"));
        click(&mut rt, "act-confirm");
        until(&mut rt, after_stop);
        compare(&mut rt, &format!("ticket-stopping-{tag}"));
    }
}
