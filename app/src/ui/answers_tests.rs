//! The confirm cards, in Settings, "Answers recorded for you", and in Needs you.

use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};

use super::*;
use crate::fixtures::nav::NAV;
use crate::fixtures::needs_you::NEEDS_YOU;
use crate::fixtures::system::SYSTEM;
use crate::fixtures::{Fake, Passkeys};
use crate::platform::notify::Press;
use crate::ui_tests::{
    KEPT, PHONE, WIDE, compare, has, home_settled, kept, read, rect, runtime, texts, until,
};

#[cfg(target_os = "linux")]
#[test]
fn a_refused_answer_link_shows_a_notice() {
    let fake = Arc::new(Fake::console());
    let mut system: Value = serde_json::from_str(SYSTEM).unwrap();
    system["recorded_answers"][0]["text"] = json!("[Answer link](javascript:bad)");
    fake.serve("/api/system", system.to_string());
    let mut rt = opened(&fake);
    assert_eq!(
        rt.accessibility_action_by_role(
            "link",
            "Answer link",
            rune::rune_a11y::Action::Click,
            None
        ),
        Ok(true)
    );
    rt.frame(1.0 / 60.0);
    assert_eq!(
        read(&mut rt, |st| st.notice.as_ref().map(|n| n.0.clone())).as_deref(),
        Some("Couldn't open the link.")
    );
}

fn section(st: &State) -> Option<&Section> {
    match st.top() {
        Screen::Section(s) if s.kind == Kind::Answers => Some(s),
        _ => None,
    }
}

/// Answers is drawn from a read that landed, and no write or read is out.
fn settled(st: &State) -> bool {
    st.settings_landed == st.settings_read
        && section(st).is_some_and(|s| s.system().is_some() && !s.cards.sending)
}

fn home(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| super::super::home::refresh(st));
    until(&mut rt, home_settled);
    rt
}

/// Settings, then its Answers section.
fn open(st: &mut State) {
    settings::open(st);
    super::super::section::open(st, Kind::Answers);
}

/// Settings opened at Answers, read.
fn opened(fake: &Arc<Fake>) -> Runtime<State> {
    let mut rt = home(fake, WIDE);
    rt.update(|st, _| open(st));
    until(&mut rt, settled);
    rt
}

fn click(rt: &mut Runtime<State>, key: &str) {
    assert!(has(rt, key), "no {key}");
    press(rt, key);
    rt.frame(1.0 / 60.0);
    until(rt, |st| section(st).is_none() || settled(st));
}

/// Clicks `key` once it is scrolled into view.
fn press(rt: &mut Runtime<State>, key: &str) {
    let target = key.to_string();
    rt.update(move |_, tx| tx.scroll_into_view_in("section-list", &target));
    rt.frame(1.0 / 60.0);
    crate::ui_tests::click(rt, key);
}

fn shows(rt: &Runtime<State>, words: &str) -> bool {
    texts(rt).iter().any(|t| t == words)
}

fn sent(fake: &Fake, tail: &str) -> Vec<Value> {
    fake.written()
        .into_iter()
        .filter(|(_, url, _)| url.ends_with(tail))
        .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
        .collect()
}

fn asking(st: &State) -> bool {
    section(st).is_some_and(|s| s.cards.asking.is_some())
}

fn system_with(state: &str) -> String {
    let mut system: Value = serde_json::from_str(SYSTEM).unwrap();
    system["recorded_answers"][0]["state"] = json!(state);
    system.to_string()
}

fn error_under(rt: &Runtime<State>) -> Option<String> {
    crate::ui_tests::on_screen(rt)
        .into_iter()
        .find(|e| e.key.as_deref() == Some("confirm-error"))
        .and_then(|e| e.text)
}

fn state_of(st: &State, decision: &str) -> Option<String> {
    section(st)?
        .system()?
        .recorded_answers
        .iter()
        .find(|a| a.decision == decision)
        .map(|a| a.state.clone())
}

/// The text of the element keyed `key`.
fn text_of(rt: &Runtime<State>, key: &str) -> Option<String> {
    crate::ui_tests::on_screen(rt)
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .and_then(|e| e.text)
}

#[test]
fn settings_draws_a_card_for_each_recorded_answer() {
    for (size, name) in [(WIDE, "answers-1200"), (PHONE, "answers-phone")] {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, size);
        rt.update(|st, _| open(st));
        until(&mut rt, settled);
        assert!(
            has(&rt, "section") && !has(&rt, "system"),
            "{name}: Settings, not System"
        );
        assert!(shows(&rt, "Answers recorded for you"));
        assert!(has(&rt, "confirm-D-131-1-yes") && has(&rt, "confirm-D-131-1-no"));
        assert!(shows(&rt, "May I rotate the deploy key for the docs repo?"));
        assert!(shows(
            &rt,
            "rotating the docs repo's deploy key, once. Keep list: credentials."
        ));
        assert!(shows(&rt, "Once"));
        // Not pending: no Confirm, and its state as a tag.
        assert!(has(&rt, "confirm-state-D-118-2") && !has(&rt, "confirm-D-118-2-yes"));
        assert_eq!(
            text_of(&rt, "confirm-state-D-P412-1").as_deref(),
            Some("Not what I said")
        );
        assert!(
            !has(&rt, "confirm-D-P412-1-no"),
            "a retracted answer has no button"
        );
        compare(&mut rt, name);
    }
}

/// Needs you and the nav as yardd reads them while the records `waiting` wait: the fixture's
/// D-131-1, and D-132-1 recorded a minute after it.
fn reads_of(waiting: &[&str]) -> (String, String) {
    let mut needs: Value = serde_json::from_str(NEEDS_YOU).unwrap();
    let first = needs["recorded_answers"][0].clone();
    let mut second = first.clone();
    second["decision"] = json!("D-132-1");
    second["text"] = json!("Yes, delete the old bucket.");
    second["asked"] = json!("May I delete the old release bucket?");
    second["covers"] = json!("deleting the old release bucket, once");
    second["keep_list"] = json!("deletion");
    second["recorded_at"] = json!(1796211120000_i64);
    needs["recorded_answers"] = [first, second]
        .into_iter()
        .filter(|a| waiting.iter().any(|d| a["decision"] == *d))
        .collect();
    let mut nav: Value = serde_json::from_str(NAV).unwrap();
    // The fixture's counts hold its one record.
    nav["needs_you"] = json!(3 + waiting.len());
    nav["pending_answers"] = json!(waiting.len());
    (needs.to_string(), nav.to_string())
}

const BOTH: [&str; 2] = ["D-131-1", "D-132-1"];

fn serve_waiting(fake: &Fake, waiting: &[&str]) {
    let (needs, nav) = reads_of(waiting);
    fake.serve("/api/needs-you", needs);
    fake.serve("/api/nav", nav);
}

/// Once `write` is stored, the reads answer with the records `waiting` alone.
fn after(fake: &Fake, write: &str, waiting: &[&str]) {
    let (needs, nav) = reads_of(waiting);
    fake.after_write(write, "/api/needs-you", needs);
    fake.after_write(write, "/api/nav", nav);
}

/// Needs you's read is Home's, and no card's write or read of its own is out.
fn needs_settled(st: &State) -> bool {
    home_settled(st) && !st.confirms.sending && st.confirms.checking.is_none()
}

/// Needs you, opened over a settled Home with two records waiting.
fn needs_with_two(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = home(fake, size);
    crate::ui_tests::inbox(&mut rt);
    until(&mut rt, needs_settled);
    rt
}

/// Clicks `key` in Needs you once it is scrolled into view.
fn tap_card(rt: &mut Runtime<State>, key: &str) {
    assert!(has(rt, key), "no {key}");
    let target = key.to_string();
    rt.update(move |_, tx| tx.scroll_into_view_in("needs-list", &target));
    rt.frame(1.0 / 60.0);
    crate::ui_tests::click(rt, key);
    rt.frame(1.0 / 60.0);
    until(rt, needs_settled);
}

fn counts(rt: &Runtime<State>, needs: usize) -> bool {
    // The count on the Needs you pill.
    texts(rt)
        .windows(2)
        .any(|w| w[0] == "Needs you" && w[1] == needs.to_string())
}

fn drawn(rt: &Runtime<State>, key: &str) -> usize {
    crate::ui_tests::on_screen(rt)
        .iter()
        .filter(|e| e.key.as_deref() == Some(key))
        .count()
}

#[test]
fn needs_you_draws_each_record_that_waits_as_its_card_and_counts_it_once() {
    for (size, name) in [(WIDE, "needs-confirm-1200"), (PHONE, "needs-confirm-phone")] {
        let fake = Arc::new(Fake::console());
        serve_waiting(&fake, &BOTH);
        let rt = &mut needs_with_two(&fake, size);
        for d in BOTH {
            assert_eq!(drawn(rt, &format!("confirm-{d}")), 1, "{name}");
            assert!(has(rt, &format!("confirm-{d}-yes")), "{name}");
            assert!(has(rt, &format!("confirm-{d}-no")), "{name}");
        }
        let [_, first, _, _] = rect(rt, "confirm-D-131-1");
        let [_, second, _, _] = rect(rt, "confirm-D-132-1");
        assert!(first < second, "{name}: the longest waiting is first");
        assert!(shows(rt, "May I rotate the deploy key for the docs repo?"));
        assert!(shows(rt, "May I delete the old release bucket?"));
        assert!(shows(
            rt,
            "rotating the docs repo's deploy key, once. Keep list: credentials."
        ));
        // The three threads the nav counts beside the two records, each once.
        assert!(counts(rt, 5), "{name}: {:?}", texts(rt));
        assert!(
            !shows(
                rt,
                "An answer a role recorded in your name waits for you to confirm."
            ),
            "{name}: the cards take the line's place"
        );
        compare(rt, name);
    }
}

#[test]
fn confirm_and_not_what_i_said_in_needs_you_ask_again_then_take_the_card_away() {
    for size in [WIDE, PHONE] {
        let fake = Arc::new(Fake::console());
        serve_waiting(&fake, &BOTH);
        after(&fake, "POST /api/decisions/D-131-1/confirm", &["D-132-1"]);
        after(&fake, "POST /api/decisions/D-132-1/retract", &[]);
        let rt = &mut needs_with_two(&fake, size);
        tap_card(rt, "confirm-D-131-1-yes");
        assert!(shows(rt, "Is this what you said?"));
        tap_card(rt, "confirm-cancel-D-131-1");
        assert!(!shows(rt, "Is this what you said?"));
        assert!(sent(&fake, "/api/decisions/D-131-1/confirm").is_empty());
        tap_card(rt, "confirm-D-131-1-yes");
        tap_card(rt, "confirm-send-D-131-1");
        assert_eq!(sent(&fake, "/api/decisions/D-131-1/confirm"), [json!({})]);
        assert!(!has(rt, "confirm-D-131-1") && has(rt, "confirm-D-132-1-yes"));
        assert!(counts(rt, 4), "{:?}", texts(rt));
        tap_card(rt, "confirm-D-132-1-no");
        assert!(shows(rt, "Not what you said?"));
        tap_card(rt, "confirm-send-D-132-1");
        assert_eq!(sent(&fake, "/api/decisions/D-132-1/retract"), [json!({})]);
        assert!(!has(rt, "confirm-D-132-1"));
        assert!(counts(rt, 3), "{:?}", texts(rt));
    }
}

#[test]
fn a_write_that_fails_in_needs_you_keeps_the_card_and_says_why() {
    for size in [WIDE, PHONE] {
        for button in ["yes", "no"] {
            // Refused.
            let fake = Arc::new(Fake::console());
            serve_waiting(&fake, &BOTH);
            fake.answer_writes(409, r#"{"error":"it is no longer pending"}"#);
            let rt = &mut needs_with_two(&fake, size);
            tap_card(rt, &format!("confirm-D-131-1-{button}"));
            tap_card(rt, "confirm-send-D-131-1");
            assert!(error_under(rt).is_some(), "{:?}", texts(rt));
            assert!(has(rt, "confirm-D-131-1") && has(rt, "confirm-D-132-1"));
            assert!(counts(rt, 5), "{:?}", texts(rt));
            // Never arrived: the read that follows shows it still waits.
            let fake = Arc::new(Fake::console());
            serve_waiting(&fake, &BOTH);
            fake.lose_writes(false);
            let rt = &mut needs_with_two(&fake, size);
            tap_card(rt, &format!("confirm-D-131-1-{button}"));
            tap_card(rt, "confirm-send-D-131-1");
            assert_eq!(
                error_under(rt).as_deref(),
                Some("Not sent: Yard did not answer")
            );
            assert!(has(rt, "confirm-D-131-1") && counts(rt, 5));
        }
    }
}

#[test]
fn a_confirm_from_needs_you_whose_reply_was_lost_takes_the_card_once_a_read_shows_it_taken() {
    let fake = Arc::new(Fake::console());
    serve_waiting(&fake, &BOTH);
    fake.lose_writes(true);
    after(&fake, "POST /api/decisions/D-131-1/confirm", &["D-132-1"]);
    let rt = &mut needs_with_two(&fake, PHONE);
    tap_card(rt, "confirm-D-131-1-yes");
    tap_card(rt, "confirm-send-D-131-1");
    assert!(!has(rt, "confirm-D-131-1") && has(rt, "confirm-D-132-1"));
    assert!(error_under(rt).is_none(), "{:?}", texts(rt));
    assert!(counts(rt, 4), "{:?}", texts(rt));
}

#[test]
fn a_press_on_the_notification_of_a_record_opens_needs_you_on_its_card() {
    for size in [WIDE, PHONE] {
        let fake = Arc::new(Fake::console());
        serve_waiting(&fake, &BOTH);
        let mut rt = home(&fake, size);
        rt.update(|st, _| {
            let press = Press {
                thread: None,
                question: None,
                confirm: Some("D-132-1".into()),
                device: None,
            };
            super::super::notify::pressed(st, press);
        });
        until(&mut rt, |st| {
            matches!(st.top(), Screen::Recent(_))
                && needs_settled(st)
                && st.confirms.reveal.is_none()
        });
        rt.frame(1.0 / 60.0);
        let [_, y, _, height] = rect(&rt, "confirm-D-132-1-yes");
        assert!(y >= 0.0 && y + height <= size.1, "{size:?}: {y} {height}");
    }
}

#[test]
fn settings_answers_row_opens_the_confirm_cards() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, WIDE);
    rt.update(|st, _| settings::open(st));
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Settings(s) if s.read.is_some()),
    );
    rt.update(|st, _| super::super::section::open(st, Kind::Answers));
    until(&mut rt, settled);
    assert!(has(&rt, "confirm-D-131-1-yes"));
}

#[test]
fn confirm_and_not_what_i_said_ask_again_then_send_and_read_again() {
    for (button, what) in [("yes", "confirm"), ("no", "retract")] {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake);
        click(&mut rt, &format!("confirm-D-131-1-{button}"));
        let asked = if what == "confirm" {
            "Is this what you said?"
        } else {
            "Not what you said?"
        };
        assert!(shows(&rt, asked));
        if what == "confirm" {
            assert!(shows(
                &rt,
                "Once confirmed it counts as your answer, the keep-list item credentials included, and Flywheel can act on it."
            ));
        }
        assert!(sent(&fake, "/api/decisions/D-131-1/confirm").is_empty());
        click(&mut rt, "confirm-cancel-D-131-1");
        assert!(!shows(&rt, asked));
        click(&mut rt, &format!("confirm-D-131-1-{button}"));
        click(&mut rt, "confirm-send-D-131-1");
        assert_eq!(
            sent(&fake, &format!("/api/decisions/D-131-1/{what}")),
            [json!({})]
        );
        assert!(!read(&mut rt, asking));
    }
}

#[test]
fn the_second_press_puts_its_buttons_side_by_side_when_they_fit_and_under_each_other_when_not() {
    let fake = Arc::new(Fake::console());
    // The Mac's 115% on a wide window: room for both, so one line, as at the device's own size.
    let mut rt = opened(&fake);
    rt.update(|st, _| st.text_size = 115);
    click(&mut rt, "confirm-D-131-1-yes");
    let [_, send_y, _, _] = rect(&rt, "confirm-send-D-131-1");
    let [_, cancel_y, _, _] = rect(&rt, "confirm-cancel-D-131-1");
    assert_eq!(send_y, cancel_y, "the buttons are not on one line at 115%");
    // The largest text on a phone: no room, so Cancel goes under Send.
    let mut rt = home(&fake, PHONE);
    rt.update(|st, _| open(st));
    until(&mut rt, settled);
    rt.set_system_text_scale(3.0);
    rt.frame(1.0 / 60.0);
    click(&mut rt, "confirm-D-131-1-yes");
    let [_, send_y, _, _] = rect(&rt, "confirm-send-D-131-1");
    let [_, cancel_y, _, _] = rect(&rt, "confirm-cancel-D-131-1");
    assert!(cancel_y > send_y, "Cancel is not under Send at 300%");
}

#[test]
fn confirm_asks_for_a_challenge_over_its_own_request_and_retract_does_not() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake);
    click(&mut rt, "confirm-D-131-1-yes");
    click(&mut rt, "confirm-send-D-131-1");
    let asked: Value = serde_json::from_str(&fake.challenges()[0]).unwrap();
    assert_eq!(asked["path"], "/api/decisions/D-131-1/confirm");
    assert_eq!(asked["body"], "{}");
    assert_eq!(fake.headers()[0].1, "X-Yard-Challenge: c-1");
    assert!(!has(&rt, "confirm-error"));
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake);
    click(&mut rt, "confirm-D-131-1-no");
    click(&mut rt, "confirm-send-D-131-1");
    assert!(fake.challenges().is_empty());
}

#[test]
fn a_refused_confirm_says_why() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(409, r#"{"error":"it is no longer pending"}"#);
    let mut rt = opened(&fake);
    click(&mut rt, "confirm-D-131-1-yes");
    click(&mut rt, "confirm-send-D-131-1");
    assert!(has(&rt, "confirm-error"));
}

/// A card that is not pending shows its state as a tag, not as grey words that read as a
/// button; one that holds keeps "Not what I said" and has no Confirm, any other no button.
#[test]
fn each_state_but_pending_has_its_tag_and_only_one_that_holds_a_button() {
    let fake = Arc::new(Fake::console());
    let mut system: Value = serde_json::from_str(SYSTEM).unwrap();
    let first = system["recorded_answers"][0].clone();
    let states = [
        ("used", "Confirmed"),
        ("retracted", "Not what I said"),
        ("expired", "Expired 2 Dec 12:10"),
        ("ended", "Ended"),
        ("replaced", "Replaced by a later answer"),
        ("holds", "Holds"),
    ];
    system["recorded_answers"] = states
        .iter()
        .enumerate()
        .map(|(i, (state, _))| {
            let mut a = first.clone();
            a["decision"] = json!(format!("D-1-{i}"));
            a["state"] = json!(state);
            a["life"] = json!("until");
            a["until"] = json!(1796213400000_i64);
            a
        })
        .collect();
    fake.serve("/api/system", system.to_string());
    let mut rt = opened(&fake);
    for (i, (state, words)) in states.iter().enumerate() {
        let key = format!("confirm-state-D-1-{i}");
        let tag = crate::ui_tests::on_screen(&rt)
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key.as_str()));
        let tag = tag.unwrap_or_else(|| panic!("{state}: no tag"));
        assert_eq!(tag.text.as_deref(), Some(*words), "{state}");
        assert_ne!(tag.role, "button", "{state}: the tag is not a control");
        assert!(!has(&rt, &format!("confirm-D-1-{i}-yes")), "{state}");
        assert_eq!(
            has(&rt, &format!("confirm-D-1-{i}-no")),
            *state == "holds",
            "{state}"
        );
        assert_eq!(
            has(&rt, &format!("confirm-D-1-{i}-end")),
            *state == "holds",
            "{state}: only one that holds has End"
        );
    }
    // One that holds is taken back as a pending one is: asked first, then sent.
    click(&mut rt, "confirm-D-1-5-no");
    assert!(shows(&rt, "Not what you said?"));
    click(&mut rt, "confirm-send-D-1-5");
    assert_eq!(sent(&fake, "/api/decisions/D-1-5/retract"), [json!({})]);
}

/// The device's passkey (the one sign-in uses) signs a confirm's challenge when the console
/// asks for an assertion, and the write carries the credential it gave.
#[test]
fn a_confirm_is_signed_by_the_devices_passkey_when_the_console_asks_for_an_assertion() {
    let fake = Arc::new(Fake::console());
    fake.answer_challenges(
        200,
        r#"{"id":"c-9","assertion":true,"publicKey":{"challenge":"abc","rpId":"yard.example.ts.net"}}"#,
    );
    let mut rt = opened(&fake);
    let passkey = Arc::new(Passkeys::signing());
    let shared = Arc::clone(&passkey);
    rt.update(move |st, _| st.passkey = shared);
    click(&mut rt, "confirm-D-131-1-yes");
    click(&mut rt, "confirm-send-D-131-1");
    assert_eq!(passkey.asked(), ["abc"]);
    assert!(
        fake.headers()[0].1.starts_with("X-Yard-Assertion: "),
        "{:?}",
        fake.headers()
    );
    assert_eq!(sent(&fake, "/api/decisions/D-131-1/confirm"), [json!({})]);
    assert!(error_under(&rt).is_none());
    // Closed on the device's prompt: nothing is sent, and the card says why.
    let fake = Arc::new(Fake::console());
    fake.answer_challenges(
        200,
        r#"{"id":"c-9","assertion":true,"publicKey":{"challenge":"abc"}}"#,
    );
    let mut rt = opened(&fake);
    rt.update(|st, _| st.passkey = Arc::new(Passkeys::cancelling()));
    click(&mut rt, "confirm-D-131-1-yes");
    click(&mut rt, "confirm-send-D-131-1");
    assert!(error_under(&rt).unwrap().starts_with("Not sent: "));
    assert!(sent(&fake, "/api/decisions/D-131-1/confirm").is_empty());
}

fn needs_sign_in(fake: &Fake, rt: &mut Runtime<State>) {
    fake.answer_auth(
        "/auth/login/options",
        200,
        r#"{"publicKey":{"challenge":"c-login","rpId":"yard.example.ts.net"}}"#,
    );
    fake.answer_auth(
        "/auth/login",
        200,
        r#"{"ok":true,"text":"Signed in","token":"tok-1","expires_at":1}"#,
    );
    fake.require_session("tok-1");
    rt.update(|st, _| st.passkey = Arc::new(Passkeys::signing()));
}

#[test]
fn a_confirm_or_retraction_refused_for_want_of_a_session_opens_the_sheet_and_goes_once_after_sign_in()
 {
    for (button, what) in [("yes", "confirm"), ("no", "retract")] {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake);
        needs_sign_in(&fake, &mut rt);
        press(&mut rt, &format!("confirm-D-131-1-{button}"));
        rt.frame(1.0 / 60.0);
        press(&mut rt, "confirm-send-D-131-1");
        until(&mut rt, |st| st.signin.open);
        assert!(
            error_under(&rt).is_none(),
            "the sheet answers it, not a line"
        );
        crate::ui_tests::tap(&mut rt, "signin-go");
        until(&mut rt, |st| !st.signin.open && settled(st));
        let path = format!("/api/decisions/D-131-1/{what}");
        assert_eq!(sent(&fake, &path), [json!({}), json!({})], "{what}");
        let last = fake.heads().last().cloned().unwrap();
        assert!(last.contains(&("Authorization".into(), "Bearer tok-1".into())));
        assert!(error_under(&rt).is_none());
        assert!(!read(&mut rt, asking));
    }
    // Cancelled: the card says so and nothing more is sent.
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake);
    needs_sign_in(&fake, &mut rt);
    press(&mut rt, "confirm-D-131-1-no");
    rt.frame(1.0 / 60.0);
    press(&mut rt, "confirm-send-D-131-1");
    until(&mut rt, |st| st.signin.open);
    crate::ui_tests::tap(&mut rt, "signin-cancel");
    until(&mut rt, |st| !st.signin.open && settled(st));
    assert_eq!(
        error_under(&rt).as_deref(),
        Some("Not sent: sign in to Yard first")
    );
    assert_eq!(sent(&fake, "/api/decisions/D-131-1/retract").len(), 1);
}

#[test]
fn a_confirm_that_was_taken_but_whose_reply_was_lost_shows_its_state_and_not_not_sent() {
    let fake = Arc::new(Fake::console());
    fake.lose_writes(true);
    fake.after_write(
        "POST /api/decisions/D-131-1/confirm",
        "/api/system",
        system_with("used"),
    );
    let mut rt = opened(&fake);
    click(&mut rt, "confirm-D-131-1-yes");
    click(&mut rt, "confirm-send-D-131-1");
    until(&mut rt, |st| {
        state_of(st, "D-131-1").as_deref() == Some("used") && settled(st)
    });
    assert!(error_under(&rt).is_none(), "{:?}", texts(&rt));
    assert!(shows(&rt, "Confirmed") && !has(&rt, "confirm-D-131-1-yes"));
    assert!(!read(&mut rt, asking));
    // The same for a retraction.
    let fake = Arc::new(Fake::console());
    fake.lose_writes(true);
    fake.after_write(
        "POST /api/decisions/D-131-1/retract",
        "/api/system",
        system_with("retracted"),
    );
    let mut rt = opened(&fake);
    click(&mut rt, "confirm-D-131-1-no");
    click(&mut rt, "confirm-send-D-131-1");
    until(&mut rt, |st| {
        state_of(st, "D-131-1").as_deref() == Some("retracted") && settled(st)
    });
    assert!(error_under(&rt).is_none());
}

#[test]
fn a_confirm_that_never_arrived_says_not_sent_once_the_read_shows_it_still_pending() {
    let fake = Arc::new(Fake::console());
    fake.lose_writes(false);
    let mut rt = opened(&fake);
    click(&mut rt, "confirm-D-131-1-yes");
    click(&mut rt, "confirm-send-D-131-1");
    until(&mut rt, |st| {
        settled(st)
            && section(st).is_some_and(|s| s.cards.checking.is_none() && s.cards.error.is_some())
    });
    assert_eq!(
        error_under(&rt).as_deref(),
        Some("Not sent: Yard did not answer")
    );
    assert!(
        has(&rt, "confirm-D-131-1-yes") || has(&rt, "confirm-send-D-131-1"),
        "still pending"
    );
}

#[test]
fn a_retraction_of_a_held_answer_that_never_arrived_says_not_sent_while_it_still_holds() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/system", system_with("holds"));
    fake.lose_writes(false);
    let mut rt = opened(&fake);
    click(&mut rt, "confirm-D-131-1-no");
    click(&mut rt, "confirm-send-D-131-1");
    until(&mut rt, |st| {
        settled(st)
            && section(st).is_some_and(|s| s.cards.checking.is_none() && s.cards.error.is_some())
    });
    assert_eq!(
        error_under(&rt).as_deref(),
        Some("Not sent: Yard did not answer")
    );
    // A read that still shows it holding keeps the error and its button.
    rt.update(|st, _| st.due = Some(0.0));
    until(&mut rt, settled);
    assert!(error_under(&rt).is_some());
    assert!(has(&rt, "confirm-D-131-1-no") || has(&rt, "confirm-send-D-131-1"));
}

#[test]
fn a_confirm_whose_reply_was_lost_loses_its_error_when_the_read_shows_the_answer_holds() {
    let fake = Arc::new(Fake::console());
    fake.lose_writes(false);
    let mut rt = opened(&fake);
    click(&mut rt, "confirm-D-131-1-yes");
    click(&mut rt, "confirm-send-D-131-1");
    until(&mut rt, |st| {
        settled(st)
            && section(st).is_some_and(|s| s.cards.checking.is_none() && s.cards.error.is_some())
    });
    // It was confirmed elsewhere meanwhile: the next read says it holds.
    fake.serve("/api/system", system_with("holds"));
    rt.update(|st, _| st.due = Some(0.0));
    until(&mut rt, |st| {
        state_of(st, "D-131-1").as_deref() == Some("holds") && settled(st)
    });
    assert!(error_under(&rt).is_none(), "{:?}", texts(&rt));
    assert!(shows(&rt, "Holds") && !has(&rt, "confirm-D-131-1-yes"));
}

#[test]
fn a_confirm_with_no_reply_stays_uncertain_while_the_read_that_checks_it_fails() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake);
    click(&mut rt, "confirm-D-131-1-yes");
    // The write got no reply and the read that checks it fails as well.
    fake.fall_silent();
    rt.update(|st, _| {
        super::sent(
            st,
            At::Settings,
            "D-131-1".into(),
            Act::Confirm,
            String::new(),
            Err(WriteError::NoAnswer),
            false,
        )
    });
    until(&mut rt, |st| st.settings_landed == st.settings_read);
    let line = error_under(&rt).unwrap_or_default();
    assert!(
        line.starts_with("Yard did not answer"),
        "the card stays drawn and says so: {line}"
    );
    assert!(
        !line.contains("Not sent"),
        "not known not to have been taken: {line}"
    );
    assert!(read(&mut rt, |st| section(st)
        .is_some_and(|s| s.cards.checking.is_some())));
    // The console had taken it: the next read, on Home's schedule, shows it.
    fake.come_back();
    fake.serve("/api/system", system_with("used"));
    rt.update(|st, _| st.due = Some(0.0));
    until(&mut rt, |st| {
        state_of(st, "D-131-1").as_deref() == Some("used") && settled(st)
    });
    assert!(error_under(&rt).is_none(), "{:?}", texts(&rt));
    assert!(shows(&rt, "Confirmed"));
}

#[test]
fn an_open_answers_reads_again_and_a_card_answered_elsewhere_loses_its_buttons_and_its_error() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake);
    click(&mut rt, "confirm-D-131-1-yes");
    assert!(has(&rt, "confirm-send-D-131-1"));
    rt.update(|st, _| {
        if let Some(s) = find(st) {
            s.cards.error = Some(("D-131-1".into(), "Not sent: Yard did not answer".into()));
        }
    });
    // Another client confirms it. Nothing here asks again: the page's schedule does.
    fake.serve("/api/system", system_with("used"));
    rt.update(|st, _| st.due = Some(0.0));
    until(&mut rt, |st| {
        state_of(st, "D-131-1").as_deref() == Some("used")
    });
    assert!(shows(&rt, "Confirmed"));
    assert!(!has(&rt, "confirm-send-D-131-1") && !has(&rt, "confirm-D-131-1-yes"));
    assert!(read(&mut rt, |st| section(st).is_some_and(|s| s
        .cards
        .asking
        .is_none()
        && s.cards.error.is_none())));
    // A card that is new since the screen opened appears.
    let mut system: Value = serde_json::from_str(SYSTEM).unwrap();
    let mut fresh = system["recorded_answers"][0].clone();
    fresh["decision"] = json!("D-500-1");
    system["recorded_answers"]
        .as_array_mut()
        .unwrap()
        .push(fresh);
    fake.serve("/api/system", system.to_string());
    rt.update(|st, _| st.due = Some(0.0));
    until(&mut rt, |st| state_of(st, "D-500-1").is_some());
    assert!(has(&rt, "confirm-D-500-1-yes"));
}

/// End on an answer that holds asks first, with its effect and an optional why, reads
/// "Ending…" while the write is out, and the read after it draws the card ended with no
/// button (D-1099-1).
#[test]
fn end_on_a_held_answer_asks_then_sends_and_the_card_shows_it_ended() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/system", system_with("holds"));
    fake.after_write(
        "POST /api/decisions/D-131-1/end",
        "/api/system",
        system_with("ended"),
    );
    let mut rt = opened(&fake);
    assert!(
        has(&rt, "confirm-D-131-1-no"),
        "a held answer keeps Not what I said"
    );
    click(&mut rt, "confirm-D-131-1-end");
    assert!(shows(&rt, "End this answer?"));
    assert!(shows(
        &rt,
        "The record stops holding; nothing is parked or undone."
    ));
    assert!(sent(&fake, "/api/decisions/D-131-1/end").is_empty());
    click(&mut rt, "confirm-cancel-D-131-1");
    assert!(!shows(&rt, "End this answer?"));
    click(&mut rt, "confirm-D-131-1-end");
    press(&mut rt, "confirm-why-D-131-1");
    super::super::settings::tests::fill(&mut rt, "confirm-why-D-131-1", "the rotation is done");
    fake.hold_writes();
    press(&mut rt, "confirm-send-D-131-1");
    until(&mut rt, |st| section(st).is_some_and(|s| s.cards.sending));
    rt.frame(1.0 / 60.0);
    assert!(shows(&rt, "Ending…"), "{:?}", texts(&rt));
    fake.release_writes();
    until(&mut rt, |st| {
        settled(st) && state_of(st, "D-131-1").as_deref() == Some("ended")
    });
    assert_eq!(
        sent(&fake, "/api/decisions/D-131-1/end"),
        [json!({"why": "the rotation is done"})]
    );
    assert!(fake.challenges().is_empty(), "End is a session write");
    assert_eq!(
        text_of(&rt, "confirm-state-D-131-1").as_deref(),
        Some("Ended")
    );
    for button in ["yes", "no", "end"] {
        assert!(!has(&rt, &format!("confirm-D-131-1-{button}")), "{button}");
    }
}

/// End with the why left empty sends no `why`, so the server's default applies; a refusal
/// shows the server's message under the card.
#[test]
fn end_with_no_why_sends_none_and_a_refusal_says_the_servers_words() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/system", system_with("holds"));
    fake.answer_writes(
        409,
        r#"{"error":"D-131-1 is ended: only a record that holds is ended"}"#,
    );
    let mut rt = opened(&fake);
    click(&mut rt, "confirm-D-131-1-end");
    click(&mut rt, "confirm-send-D-131-1");
    assert_eq!(sent(&fake, "/api/decisions/D-131-1/end"), [json!({})]);
    let error = error_under(&rt).unwrap_or_default();
    assert!(
        error.contains("D-131-1 is ended: only a record that holds is ended"),
        "{error}"
    );
}

/// Only an answer that holds has End: a pending one is confirmed or retracted, not ended.
#[test]
fn a_pending_answer_has_no_end() {
    let fake = Arc::new(Fake::console());
    let rt = opened(&fake);
    assert!(has(&rt, "confirm-D-131-1-yes"));
    assert!(!has(&rt, "confirm-D-131-1-end"));
}

/// A second press of End while the first write is out sends nothing more (D-1099-1: the same
/// guard as the other writes).
#[test]
fn a_second_press_of_end_while_the_first_is_out_sends_one_end() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/system", system_with("holds"));
    let mut rt = opened(&fake);
    click(&mut rt, "confirm-D-131-1-end");
    fake.hold_writes();
    press(&mut rt, "confirm-send-D-131-1");
    until(&mut rt, |st| section(st).is_some_and(|s| s.cards.sending));
    rt.frame(1.0 / 60.0);
    if has(&rt, "confirm-send-D-131-1") {
        press(&mut rt, "confirm-send-D-131-1");
        rt.frame(1.0 / 60.0);
    }
    fake.release_writes();
    until(&mut rt, |st| {
        section(st).is_some_and(|s| !s.cards.sending) && settled(st)
    });
    assert_eq!(sent(&fake, "/api/decisions/D-131-1/end").len(), 1);
}

/// An End refused for want of a session opens the sign-in sheet and goes once more, with the
/// same why, after sign-in; a second refusal after that is not retried again.
#[test]
fn an_end_refused_for_want_of_a_session_goes_again_with_its_why_and_only_once() {
    let why = json!({"why": "the rotation is done"});
    let fake = Arc::new(Fake::console());
    fake.serve("/api/system", system_with("holds"));
    let mut rt = opened(&fake);
    needs_sign_in(&fake, &mut rt);
    click_end_with(&mut rt, "the rotation is done");
    until(&mut rt, |st| st.signin.open);
    assert!(error_under(&rt).is_none(), "the sheet answers it");
    rt.click("signin-go");
    until(&mut rt, |st| !st.signin.open && settled(st));
    assert_eq!(
        sent(&fake, "/api/decisions/D-131-1/end"),
        [why.clone(), why.clone()]
    );
    let last = fake.heads().last().cloned().unwrap();
    assert!(last.contains(&("Authorization".into(), "Bearer tok-1".into())));
    assert!(error_under(&rt).is_none());

    // Signed in, the console still refuses: the one retry is spent and nothing more is sent.
    let fake = Arc::new(Fake::console());
    fake.serve("/api/system", system_with("holds"));
    let mut rt = opened(&fake);
    needs_sign_in(&fake, &mut rt);
    fake.require_session("tok-other");
    click_end_with(&mut rt, "the rotation is done");
    until(&mut rt, |st| st.signin.open);
    rt.click("signin-go");
    until(&mut rt, |st| !st.signin.open && settled(st));
    assert_eq!(
        sent(&fake, "/api/decisions/D-131-1/end"),
        [why.clone(), why]
    );
    assert!(error_under(&rt).is_some(), "the second refusal is shown");
}

fn click_end_with(rt: &mut Runtime<State>, why: &str) {
    click(rt, "confirm-D-131-1-end");
    press(rt, "confirm-why-D-131-1");
    super::super::settings::tests::fill(rt, "confirm-why-D-131-1", why);
    rt.frame(1.0 / 60.0);
    press(rt, "confirm-send-D-131-1");
}

/// An End whose reply is lost is settled by the read after it: ended shows Ended with no error,
/// a request that never arrived says Not sent while the answer still holds, and a failing read
/// leaves it uncertain until one lands.
#[test]
fn an_end_with_no_reply_is_settled_by_the_read_that_follows() {
    // Taken, reply lost.
    let fake = Arc::new(Fake::console());
    fake.serve("/api/system", system_with("holds"));
    fake.lose_writes(true);
    fake.after_write(
        "POST /api/decisions/D-131-1/end",
        "/api/system",
        system_with("ended"),
    );
    let mut rt = opened(&fake);
    click(&mut rt, "confirm-D-131-1-end");
    click(&mut rt, "confirm-send-D-131-1");
    until(&mut rt, |st| {
        state_of(st, "D-131-1").as_deref() == Some("ended") && settled(st)
    });
    assert!(error_under(&rt).is_none(), "{:?}", texts(&rt));
    assert!(shows(&rt, "Ended") && !has(&rt, "confirm-D-131-1-end"));

    // Never arrived: the read shows it still holds.
    let fake = Arc::new(Fake::console());
    fake.serve("/api/system", system_with("holds"));
    fake.lose_writes(false);
    let mut rt = opened(&fake);
    click(&mut rt, "confirm-D-131-1-end");
    click(&mut rt, "confirm-send-D-131-1");
    until(&mut rt, |st| {
        settled(st)
            && section(st).is_some_and(|s| s.cards.checking.is_none() && s.cards.error.is_some())
    });
    assert_eq!(
        error_under(&rt).as_deref(),
        Some("Not sent: Yard did not answer")
    );
    assert!(has(&rt, "confirm-D-131-1-end") || has(&rt, "confirm-send-D-131-1"));

    // The read that checks it fails: still uncertain, then the next read settles it.
    let fake = Arc::new(Fake::console());
    fake.serve("/api/system", system_with("holds"));
    let mut rt = opened(&fake);
    click(&mut rt, "confirm-D-131-1-end");
    fake.fall_silent();
    rt.update(|st, _| {
        super::sent(
            st,
            At::Settings,
            "D-131-1".into(),
            Act::End,
            String::new(),
            Err(WriteError::NoAnswer),
            false,
        )
    });
    until(&mut rt, |st| st.settings_landed == st.settings_read);
    let line = error_under(&rt).unwrap_or_default();
    assert!(line.starts_with("Yard did not answer"), "{line}");
    assert!(!line.contains("Not sent"), "{line}");
    assert!(read(&mut rt, |st| section(st)
        .is_some_and(|s| s.cards.checking.is_some())));
    fake.come_back();
    fake.serve("/api/system", system_with("ended"));
    rt.update(|st, _| st.due = Some(0.0));
    until(&mut rt, |st| {
        state_of(st, "D-131-1").as_deref() == Some("ended") && settled(st)
    });
    assert!(error_under(&rt).is_none(), "{:?}", texts(&rt));
    assert!(shows(&rt, "Ended"));
}

/// t-1255: End's "Why" hook gives nothing, and does not panic, with no Answers section open.
#[test]
fn the_why_hook_is_none_with_no_answers_open() {
    let mut rt = crate::ui_tests::home_ready(crate::ui_tests::PHONE);
    assert!(why(&mut rt.state).is_none());
}

#[path = "answers_press_tests.rs"]
mod press_tests;
