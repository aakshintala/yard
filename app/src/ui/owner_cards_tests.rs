use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};

use super::super::thread::{Read, open};
use super::*;
use crate::fixtures::Fake;
use crate::fixtures::thread::THREADS;
use crate::ui_tests::{KEPT, WIDE, compare, has, home_settled, kept, read, runtime, texts, until};

/// Tall enough that the card's controls and the reply box are all in sight.
const TALL: (f32, f32) = (390.0, 1400.0);

/// Thread 60 from the console's fixture, a card `yardd` wrote to the owner, changed by `change`.
fn serve(fake: &Fake, change: impl FnOnce(&mut Value)) {
    serve_topic(fake, 60, change);
}

/// The fixture's thread `id`, changed by `change`, served at its own address.
fn serve_topic(fake: &Fake, id: u64, change: impl FnOnce(&mut Value)) {
    let body = THREADS.iter().find(|(t, _)| *t == 60).unwrap().1;
    let mut thread: Value = serde_json::from_str(body).unwrap();
    thread["id"] = id.into();
    change(&mut thread);
    fake.serve(&format!("/api/topics/{id}"), thread.to_string());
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
        Screen::Thread(t) => {
            !matches!(t.read, Read::Loading) && t.idle() && t.owner.dismiss != Header::Sending
        }
        Screen::TicketSheet(s) => !s.busy,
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
    crate::ui_tests::click(rt, key);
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
fn an_alert_card_carries_dismiss_in_its_header_and_sends_it_in_one_write() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, TALL);
    assert!(has(&rt, "dismiss-60") && shows(&rt, "Dismiss"));
    assert!(!has(&rt, "owner-line-60"), "no line explains it");
    assert!(!has(&rt, "continue-60") && !has(&rt, "hand-60"));
    compare(&mut rt, "card-alert");
    compare(&mut opened(&fake, WIDE), "card-alert-mac");
    fake.answer_writes(
        200,
        r#"{"ok":true,"text":"Dismissed 1 alerts","dismissed":1}"#,
    );
    click(&mut rt, "dismiss-60");
    assert_eq!(
        sent(&fake, "/api/needs-you/dismiss"),
        [json!({"topics": [60]})]
    );
    assert!(shows(&rt, "Dismissed"), "{:?}", texts(&rt));
    // Once the thread shows the owner dismissed it, the header says so and sends nothing.
    serve(&fake, |t| {
        let mut event = t["posts"][0].clone();
        event["id"] = 99.into();
        event["sender"] = "owner".into();
        event["kind"] = "event".into();
        event["text"] = DISMISSED.into();
        t["posts"].as_array_mut().unwrap().push(event);
    });
    let mut rt = opened(&fake, TALL);
    assert!(shows(&rt, "Dismissed"));
    crate::ui_tests::tap(&mut rt, "dismiss-60");
    rt.frame(1.0 / 60.0);
    until(&mut rt, settled);
    assert_eq!(sent(&fake, "/api/needs-you/dismiss").len(), 1);
}

#[test]
fn a_second_owner_post_a_minute_after_the_alert_shows_its_own_time_and_the_alert_keeps_dismiss() {
    let fake = Arc::new(Fake::console());
    let at = 1_796_209_800_000_i64;
    serve(&fake, |t| {
        t["posts"][0]["at"] = at.into();
        t["posts"][0]["sender"] = "owner".into();
        let mut second = t["posts"][0].clone();
        second["id"] = 99.into();
        second["sender"] = "owner".into();
        second["kind"] = "reply".into();
        second["at"] = (at + 60_000).into();
        second["text"] = "A second owner post.".into();
        second.as_object_mut().unwrap().remove("question");
        t["posts"].as_array_mut().unwrap().push(second);
    });
    let rt = opened(&fake, TALL);
    // The alert root keeps its Dismiss; the second post has a header of its own. Dismiss only
    // ever sits on a thread's first post (`owner_cards::header`), so the second post has none.
    assert!(has(&rt, "dismiss-60") && shows(&rt, "Dismiss"));
    let name = crate::ui::home::name("owner");
    assert_eq!(
        texts(&rt).iter().filter(|t| **t == name).count(),
        2,
        "{:?}",
        texts(&rt)
    );
    assert!(
        texts(&rt).contains(&crate::ui::conversation::hm(at)),
        "the alert's time: {:?}",
        texts(&rt)
    );
    assert!(
        texts(&rt).contains(&crate::ui::conversation::hm(at + 60_000)),
        "the second post's time: {:?}",
        texts(&rt)
    );
}

#[test]
fn a_second_owner_card_a_minute_after_the_first_keeps_its_own_dismiss() {
    let fake = Arc::new(Fake::console());
    let at = 1_796_209_800_000_i64;
    // Two alert cards from the owner's own threads, a minute apart: each is the root of its
    // thread, so each shows its own Dismiss and its own time.
    let alert = move |id: u64, when: i64| {
        move |t: &mut Value| {
            t["posts"][0]["at"] = when.into();
            t["posts"][0]["sender"] = "owner".into();
            assert_eq!(t["id"], id);
        }
    };
    serve(&fake, alert(60, at));
    serve_topic(&fake, 61, alert(61, at + 60_000));
    let mut rt = opened(&fake, TALL);
    assert!(
        has(&rt, "dismiss-60") && shows(&rt, "Dismiss"),
        "{:?}",
        texts(&rt)
    );
    rt.update(|st, _| open(st, KEPT.into(), 61, "Opened".into()));
    until(&mut rt, settled);
    assert!(
        has(&rt, "dismiss-61") && shows(&rt, "Dismiss"),
        "{:?}",
        texts(&rt)
    );
    assert!(
        texts(&rt).contains(&crate::ui::conversation::hm(at + 60_000)),
        "the second card's time: {:?}",
        texts(&rt)
    );
}

#[test]
fn a_dismiss_the_console_refuses_says_so_in_the_header_until_the_next_tap() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, TALL);
    fake.answer_writes(
        400,
        r#"{"ok":false,"error":"topic 60 is not an alert to the owner"}"#,
    );
    click(&mut rt, "dismiss-60");
    assert!(shows(&rt, "Not sent"), "{:?}", texts(&rt));
    click(&mut rt, "dismiss-60");
    assert!(!shows(&rt, "Not sent") && shows(&rt, "Dismiss"));
    assert_eq!(
        sent(&fake, "/api/needs-you/dismiss").len(),
        1,
        "the tap only clears it"
    );
}

#[test]
fn a_dismiss_out_reads_dismissing_and_a_second_tap_sends_nothing() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, TALL);
    fake.hold_writes();
    crate::ui_tests::tap(&mut rt, "dismiss-60");
    until(&mut rt, |_| {
        sent(&fake, "/api/needs-you/dismiss").len() == 1
    });
    assert!(shows(&rt, "Dismissing"), "{:?}", texts(&rt));
    crate::ui_tests::tap(&mut rt, "dismiss-60");
    rt.frame(1.0 / 60.0);
    assert!(!shows(&rt, "Dismissed"), "yardd has not answered");
    fake.answer_writes(
        200,
        r#"{"ok":true,"text":"Dismissed 1 alerts","dismissed":1}"#,
    );
    fake.release_writes();
    until(&mut rt, settled);
    assert!(shows(&rt, "Dismissed"), "{:?}", texts(&rt));
    assert_eq!(sent(&fake, "/api/needs-you/dismiss").len(), 1);
}

/// The thread as the console writes it once the owner dismissed it.
fn dismissed_event(t: &mut Value) {
    let mut event = t["posts"][0].clone();
    event["id"] = 99.into();
    event["sender"] = "owner".into();
    event["kind"] = "event".into();
    event["text"] = DISMISSED.into();
    t["posts"].as_array_mut().unwrap().push(event);
}

#[test]
fn a_read_that_shows_the_dismissal_before_the_write_answers_keeps_dismissing_and_a_refusal() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, TALL);
    fake.hold_writes();
    crate::ui_tests::tap(&mut rt, "dismiss-60");
    until(&mut rt, |_| {
        sent(&fake, "/api/needs-you/dismiss").len() == 1
    });
    serve(&fake, dismissed_event);
    rt.update(|st, _| super::super::thread::refresh(st, 60));
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Thread(t) if !t.reading),
    );
    assert!(shows(&rt, "Dismissing"), "{:?}", texts(&rt));
    assert!(!shows(&rt, "Dismissed"), "yardd has not answered");
    fake.answer_writes(400, r#"{"ok":false,"error":"down"}"#);
    fake.release_writes();
    until(&mut rt, settled);
    assert!(shows(&rt, "Not sent"), "{:?}", texts(&rt));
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

#[test]
fn ask_a_role_is_found_in_the_cards_detail() {
    let fake = Arc::new(Fake::console());
    serve(&fake, |t| {
        t["posts"][0]["detail"] =
            "Ask flywheel: starts a thread to flywheel with this card quoted\ncard: k".into();
    });
    let rt = opened(&fake, TALL);
    assert!(has(&rt, "ask-60"), "{:?}", texts(&rt));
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

/// t-1177: the owner typed a ruling into the field, sent the move and the app closed. The ruling
/// is typed through the keyboard here, with a composition still open as the iPhone's keyboard
/// leaves one, the reply is the one `yardd` gives, and input still arriving for the field after
/// the sheet has closed is dropped: the thread stays, the card shows the move.
#[test]
fn a_move_typed_and_sent_from_a_park_card_lands_with_input_still_arriving() {
    use rune::{Ime, Key, KeyEvent, Mods};
    let fake = Arc::new(Fake::console());
    serve(&fake, park("plain"));
    let mut rt = opened(&fake, TALL);
    fake.answer_writes(
        200,
        r#"{"ok":true,"text":"t-38's park moved to switchyard"}"#,
    );
    click(&mut rt, "hand-60");
    click(&mut rt, "pick-switchyard");
    crate::ui_tests::click(&mut rt, "ticket-sheet-words");
    let key = |rt: &mut Runtime<State>, key: Key| {
        rt.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
    };
    for c in "Why is it parked?".chars() {
        key(&mut rt, Key::Text(c.to_string()));
    }
    rt.ime(Ime::Preedit("What".into(), Some((4, 4)), Vec::new()));
    rt.frame(1.0 / 60.0);
    click(&mut rt, "ticket-sheet-confirm");
    let sent = sent(&fake, "/api/tickets/t-38/park-move");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["to"], "switchyard");
    assert!(
        sent[0]["why"]
            .as_str()
            .unwrap()
            .starts_with("Why is it parked?")
    );
    assert_eq!(
        top_thread(&mut rt),
        Some(60),
        "the sheet closes on the thread"
    );

    // The field's lens, asked for after the sheet has gone: it answers None where it used to
    // panic.
    rt.update(|st, _| assert!(super::ticket_sheet::words(st).is_none()));
    // What the keyboard sends after the sheet has gone: a commit, a key, a delete.
    rt.ime(Ime::Commit("What".into()));
    rt.frame(1.0 / 60.0);
    rt.finish_composition();
    rt.frame(1.0 / 60.0);
    key(&mut rt, Key::Text("x".into()));
    key(&mut rt, Key::Backspace);
    until(&mut rt, settled);
    assert_eq!(top_thread(&mut rt), Some(60));
    assert!(has(&rt, "owner-line-60") && shows(&rt, "t-38's park moved to switchyard"));
}
