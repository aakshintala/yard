use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};

use super::super::needs::Needs;
use super::super::thread::{Read, open};
use super::*;
use crate::fixtures::Fake;
use crate::fixtures::thread::THREADS;
use crate::ui_tests::{
    KEPT, PHONE, WIDE, compare, has, home_settled, kept, read, runtime, texts, until,
};

/// Tall enough that the card's controls and the reply box are all in sight.
const TALL: (f32, f32) = (390.0, 1400.0);

/// Thread 60 from the console's fixture, a card `yardd` wrote to the owner, changed by `change`.
fn serve(fake: &Fake, change: impl FnOnce(&mut Value)) {
    let body = THREADS.iter().find(|(t, _)| *t == 60).unwrap().1;
    let mut thread: Value = serde_json::from_str(body).unwrap();
    change(&mut thread);
    fake.serve("/api/topics/60", thread.to_string());
}

/// The fixture's thread 60 made a park of t-38 that the owner takes.
fn park(offer: &str) -> impl FnOnce(&mut Value) {
    let offer = offer.to_owned();
    move |t: &mut Value| {
        t["kind"] = "park".into();
        t["ticket"] = "t-38".into();
        t["park_offer"] = offer.into();
        t["title"] = "t-38 stopped: merge conflict after updating from main".into();
    }
}

fn settled(st: &State) -> bool {
    match st.top() {
        Screen::Thread(t) => !matches!(t.read, Read::Loading) && t.idle() && !t.owner.sending,
        Screen::TicketSheet(s) => !s.busy,
        Screen::Needs(n) => !n.dismiss.sending,
        _ => true,
    }
}

fn home(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    fake.set_token(KEPT, Some("tok".into()));
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt
}

fn opened(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = home(fake, size);
    rt.update(|st, _| open(st, KEPT.into(), 60, "Opened".into()));
    until(&mut rt, settled);
    rt
}

fn click(rt: &mut Runtime<State>, key: &str) {
    assert!(has(rt, key), "no {key}: {:?}", texts(rt));
    rt.click(key);
    rt.frame(1.0 / 60.0);
    until(rt, settled);
}

fn sent(fake: &Fake, tail: &str) -> Vec<Value> {
    fake.written()
        .into_iter()
        .filter(|(_, url, _)| url.ends_with(tail))
        .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
        .collect()
}

fn shows(rt: &Runtime<State>, words: &str) -> bool {
    texts(rt).iter().any(|t| t.contains(words))
}

fn words(rt: &mut Runtime<State>, said: &str) {
    let said = said.to_owned();
    rt.update(move |st, _| {
        if let Screen::TicketSheet(s) = st.top_mut() {
            s.words.text = said;
        }
    });
}

fn top_thread(rt: &mut Runtime<State>) -> Option<u64> {
    read(rt, |st| match st.top() {
        Screen::Thread(t) => Some(t.id),
        _ => None,
    })
}

#[test]
fn a_park_card_lets_it_continue_and_hands_to_a_role_through_the_ticket_sheet() {
    let fake = Arc::new(Fake::console());
    serve(&fake, park("plain"));
    let mut rt = opened(&fake, TALL);
    assert!(has(&rt, "continue-60") && has(&rt, "hand-60") && !has(&rt, "dismiss-60"));
    assert!(shows(&rt, CONTINUE) && shows(&rt, HAND));
    compare(&mut rt, "card-park");

    fake.answer_writes(200, r#"{"ok":true,"text":"Unparked t-38"}"#);
    click(&mut rt, "continue-60");
    assert!(
        has(&rt, "ticket-sheet") && sent(&fake, "/unpark").is_empty(),
        "nothing goes until Confirm"
    );
    words(&mut rt, "go on");
    click(&mut rt, "ticket-sheet-confirm");
    assert_eq!(
        sent(&fake, "/api/tickets/t-38/unpark"),
        [json!({"note": "go on"})]
    );
    assert_eq!(
        top_thread(&mut rt),
        Some(60),
        "the sheet closes on the thread"
    );
    assert!(has(&rt, "owner-line-60") && shows(&rt, "Unparked t-38"));

    fake.answer_writes(200, r#"{"ok":true,"text":"Moved t-38 to switchyard"}"#);
    click(&mut rt, "hand-60");
    click(&mut rt, "pick-switchyard");
    words(&mut rt, "a host fault");
    click(&mut rt, "ticket-sheet-confirm");
    assert_eq!(
        sent(&fake, "/api/tickets/t-38/park-move"),
        [json!({"to": "switchyard", "why": "a host fault"})]
    );
    assert_eq!(top_thread(&mut rt), Some(60));
    assert!(shows(&rt, "Moved t-38 to switchyard"));
}

#[test]
fn a_park_that_cannot_simply_continue_offers_only_hand_to_a_role() {
    let fake = Arc::new(Fake::console());
    serve(&fake, park("close"));
    let rt = opened(&fake, TALL);
    assert!(!has(&rt, "continue-60") && has(&rt, "hand-60"));
    assert!(shows(
        &rt,
        "t-38 cannot simply continue: the close's save changes a workflow"
    ));
    // Not the owner's to take: no controls.
    serve(&fake, |t| {
        park("plain")(t);
        t["owes"] = json!(["switchyard"]);
    });
    let rt = opened(&fake, TALL);
    assert!(!has(&rt, "owner-card-60"));
}

#[test]
fn an_alert_card_carries_dismiss_last_and_sends_it_in_one_write() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, TALL);
    assert!(has(&rt, "dismiss-60") && shows(&rt, DISMISS));
    assert!(!has(&rt, "continue-60") && !has(&rt, "hand-60"));
    compare(&mut rt, "card-alert");
    fake.answer_writes(
        200,
        r#"{"ok":true,"text":"Dismissed 1 alerts","dismissed":1}"#,
    );
    click(&mut rt, "dismiss-60");
    assert_eq!(
        sent(&fake, "/api/needs-you/dismiss"),
        [json!({"topics": [60]})]
    );
    assert!(shows(&rt, "Dismissed 1 alerts"));
    // Once the thread shows the owner dismissed it, Dismiss is gone.
    serve(&fake, |t| {
        let mut event = t["posts"][0].clone();
        event["id"] = 99.into();
        event["sender"] = "owner".into();
        event["kind"] = "event".into();
        event["text"] = DISMISSED.into();
        t["posts"].as_array_mut().unwrap().push(event);
    });
    let rt = opened(&fake, TALL);
    assert!(!has(&rt, "dismiss-60"));
}

#[test]
fn a_dismiss_the_console_refuses_says_so_on_the_card() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, TALL);
    fake.answer_writes(
        400,
        r#"{"ok":false,"error":"topic 60 is not an alert to the owner"}"#,
    );
    click(&mut rt, "dismiss-60");
    assert!(
        has(&rt, "owner-line-60") && shows(&rt, "Not sent"),
        "{:?}",
        texts(&rt)
    );
}

#[test]
fn ask_a_role_opens_its_page_with_the_cards_first_line_quoted() {
    let fake = Arc::new(Fake::console());
    serve(&fake, |t| {
        let text = t["posts"][0]["text"].as_str().unwrap().to_owned();
        t["posts"][0]["text"] = format!("{text}\n\nAsk flywheel: it is undoing the merge.").into();
    });
    let mut rt = opened(&fake, TALL);
    assert!(
        shows(&rt, "Ask Flywheel") && shows(&rt, ASK),
        "Ask has its line"
    );
    click(&mut rt, "ask-60");
    let (place, draft) = read(&mut rt, |st| match st.top() {
        Screen::Channel(c) => Some((
            matches!(&c.place, Place::Role(r) if r == "flywheel"),
            c.draft.text().to_owned(),
        )),
        _ => None,
    })
    .expect("the role's page is open");
    assert!(place, "Flywheel's page");
    assert_eq!(
        draft,
        "> Fiber's main has been red for 25 minutes, so nothing more merges into fiber.\n\n"
    );
    // Only a card from yardd draws it.
    serve(&fake, |t| {
        t["posts"][0]["sender"] = "surveyor".into();
        t["posts"][0]["text"] = "Ask flywheel: it knows.".into();
    });
    let rt = opened(&fake, TALL);
    assert!(!has(&rt, "ask-60"));
}

/// Home read, with Needs you opened over it on the phone.
fn needs(fake: &Arc<Fake>) -> Runtime<State> {
    let mut rt = home(fake, PHONE);
    rt.update(|st, _| {
        let Some(Screen::Home(h)) = st
            .screens
            .iter()
            .map(|(_, s)| s)
            .find(|s| matches!(s, Screen::Home(_)))
        else {
            return;
        };
        let home::Read::Ready(lists) = &h.read else {
            return;
        };
        let (owed, nav) = (lists.needs.clone().unwrap().topics, lists.nav.clone());
        super::super::open_place(st, Screen::Needs(Needs::new(owed, nav)));
    });
    until(&mut rt, settled);
    rt
}

#[test]
fn needs_you_dismisses_every_alert_it_shows_after_asking() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake);
    assert!(has(&rt, "dismiss-alerts") && has(&rt, "dismiss-215"));
    assert!(
        !has(&rt, "dismiss-2") && !has(&rt, "dismiss-1"),
        "a question has no Dismiss"
    );
    click(&mut rt, "dismiss-alerts");
    assert!(shows(
        &rt,
        "Take 1 alert out of Needs you? Questions and stops stay."
    ));
    assert!(
        sent(&fake, "/api/needs-you/dismiss").is_empty(),
        "nothing goes until it is answered"
    );
    compare(&mut rt, "needs-dismiss");
    click(&mut rt, "dismiss-alerts-cancel");
    assert!(!has(&rt, "dismiss-alerts-ask"));
    fake.answer_writes(
        200,
        r#"{"ok":true,"text":"Dismissed 1 alerts","dismissed":1}"#,
    );
    click(&mut rt, "dismiss-alerts");
    click(&mut rt, "dismiss-alerts-confirm");
    until(&mut rt, home_settled);
    assert_eq!(
        sent(&fake, "/api/needs-you/dismiss"),
        [json!({"topics": [215]})]
    );
    assert!(shows(&rt, "Dismissed 1 alerts"));
}

#[test]
fn an_alerts_own_dismiss_in_needs_you_sends_it_alone() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake);
    click(&mut rt, "dismiss-215");
    assert_eq!(
        sent(&fake, "/api/needs-you/dismiss"),
        [json!({"topics": [215]})]
    );
    // On the Mac, the main column draws Needs you from Home's read, with the same controls.
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, WIDE);
    // The Mac opens the kept place or General: the Inbox row brings Needs you to the main column.
    click(&mut rt, "needs-you");
    assert!(has(&rt, "needs") && has(&rt, "dismiss-alerts"));
    click(&mut rt, "dismiss-alerts");
    click(&mut rt, "dismiss-alerts-confirm");
    until(&mut rt, home_settled);
    assert_eq!(
        sent(&fake, "/api/needs-you/dismiss"),
        [json!({"topics": [215]})]
    );
}

#[test]
fn a_held_push_offers_send_back_with_a_required_ruling() {
    let fake = Arc::new(Fake::console());
    serve(&fake, park("push"));
    let mut rt = opened(&fake, TALL);
    assert!(!has(&rt, "continue-60") && has(&rt, "hand-60") && has(&rt, "send-back-60"));
    assert!(shows(&rt, SEND_BACK));
    fake.answer_writes(200, r#"{"ok":true,"text":"Sent t-38 back"}"#);
    click(&mut rt, "send-back-60");
    click(&mut rt, "ticket-sheet-confirm");
    assert!(sent(&fake, "/unpark").is_empty(), "a ruling is needed");
    words(&mut rt, "edit it by hand");
    click(&mut rt, "ticket-sheet-confirm");
    assert_eq!(
        sent(&fake, "/api/tickets/t-38/unpark"),
        [json!({"note": "edit it by hand"})]
    );
    assert!(shows(&rt, "Sent t-38 back"));
}

#[test]
fn a_dismiss_question_lapses_when_the_alerts_change() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake);
    click(&mut rt, "dismiss-alerts");
    rt.update(|st, _| {
        if let Some(id) = dismissing_id(st) {
            // The alerts went from the list while the question waited, then another came.
            dismissing_at(st, id).unwrap().asking = Some(vec![999]);
        }
    });
    rt.frame(1.0 / 60.0);
    assert!(
        !has(&rt, "dismiss-alerts-ask"),
        "a stale question is not asked"
    );
    assert!(has(&rt, "dismiss-alerts"));
    click(&mut rt, "dismiss-alerts");
    assert!(
        has(&rt, "dismiss-alerts-ask"),
        "a fresh question can be asked"
    );
}

#[test]
fn a_dismiss_lands_on_the_screen_that_sent_it() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(
        200,
        r#"{"ok":true,"text":"Dismissed 1 alerts","dismissed":1}"#,
    );
    let mut rt = needs(&fake);
    let id = read(&mut rt, dismissing_id).unwrap();
    // Press Dismiss, and leave Needs you before the answer comes.
    rt.click("dismiss-215");
    rt.update(|st, _| super::super::back(st));
    until(&mut rt, home_settled);
    until(&mut rt, |st| {
        !fake.written().is_empty()
            && !st
                .screens
                .iter()
                .any(|(_, s)| matches!(s, Screen::Needs(_)))
    });
    assert_eq!(
        sent(&fake, "/api/needs-you/dismiss"),
        [json!({"topics": [215]})]
    );
    let line = read(&mut rt, |st| {
        st.screens.iter().find_map(|(_, s)| match s {
            Screen::Home(h) => Some(h.dismiss.line.clone()),
            _ => None,
        })
    });
    assert_eq!(line, Some(None), "the answer is not Home's: {id} sent it");
}

/// Opens Needs you again from Home's read.
fn reopen(rt: &mut Runtime<State>) {
    rt.update(|st, _| {
        let Some(Screen::Home(h)) = st.screens.iter().map(|(_, s)| s).next() else {
            return;
        };
        let home::Read::Ready(lists) = &h.read else {
            return;
        };
        let (owed, nav) = (lists.needs.clone().unwrap().topics, lists.nav.clone());
        super::super::open_place(st, Screen::Needs(Needs::new(owed, nav)));
    });
}

/// Presses Dismiss with the write held, and leaves Needs you once the write is out: the dismiss
/// is pending and no Needs you is open.
fn dismiss_and_leave(fake: &Arc<Fake>, rt: &mut Runtime<State>) {
    fake.hold_writes();
    rt.click("dismiss-215");
    until(rt, |_| !fake.written().is_empty());
    rt.update(|st, _| super::super::back(st));
    until(rt, |st| {
        !st.nav.entries().iter().any(|i| {
            st.screens
                .iter()
                .any(|(j, s)| i == j && matches!(s, Screen::Needs(_)))
        })
    });
    assert!(read(rt, |st| st.needs_out), "the dismiss is still pending");
}

fn needs_shows(rt: &mut Runtime<State>) -> Option<(bool, Option<String>)> {
    read(rt, |st| match st.top() {
        Screen::Needs(n) => Some((n.dismiss.sending, n.dismiss.line.clone())),
        _ => None,
    })
}

#[test]
fn a_dismiss_finished_after_leaving_shows_its_result_on_return() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(
        200,
        r#"{"ok":true,"text":"Dismissed 1 alerts","dismissed":1}"#,
    );
    let mut rt = needs(&fake);
    dismiss_and_leave(&fake, &mut rt);
    // The answer lands while no Needs you is open.
    fake.release_writes();
    until(&mut rt, |st| !st.needs_out);
    until(&mut rt, home_settled);
    reopen(&mut rt);
    until(&mut rt, settled);
    assert_eq!(
        needs_shows(&mut rt),
        Some((false, Some("Dismissed 1 alerts".into())))
    );
    assert!(has(&rt, "dismiss-215"));
    assert!(
        shows(&rt, "Dismissed 1 alerts"),
        "the result is shown: {:?}",
        texts(&rt)
    );
}

#[test]
fn a_dismiss_finished_after_returning_lands_on_the_screen_open_by_then() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(
        200,
        r#"{"ok":true,"text":"Dismissed 1 alerts","dismissed":1}"#,
    );
    let mut rt = needs(&fake);
    dismiss_and_leave(&fake, &mut rt);
    // Back in Needs you before the answer: it is sending, and sends no second dismiss.
    reopen(&mut rt);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        needs_shows(&mut rt),
        Some((true, Some("Sending".into()))),
        "the dismiss still out is in the new screen"
    );
    rt.click("dismiss-215");
    assert_eq!(sent(&fake, "/api/needs-you/dismiss").len(), 1);
    fake.release_writes();
    until(&mut rt, |st| !st.needs_out);
    until(&mut rt, settled);
    assert_eq!(
        needs_shows(&mut rt),
        Some((false, Some("Dismissed 1 alerts".into())))
    );
    assert!(read(&mut rt, |st| st.needs_said.is_none()));
    assert!(shows(&rt, "Dismissed 1 alerts"), "{:?}", texts(&rt));
}
