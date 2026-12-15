use std::sync::Arc;

use rune::{Key, Runtime};

use super::*;
use crate::client::Method;
use crate::fixtures::{Fake, Passkeys};
use crate::platform::PasskeyError;
use crate::ui::{Screen, thread};
use crate::ui_tests::{
    KEPT, PHONE, compare, has, home_settled, kept, press, read, runtime, settings_open, texts,
    until,
};

const CREATE: &str = r#"{"publicKey":{"challenge":"c-make","rp":{"id":"yard.example.ts.net"}}}"#;
const LOGIN: &str = r#"{"publicKey":{"challenge":"c-login","rpId":"yard.example.ts.net"}}"#;
const ADDED: &str = "Passkey added. Sign in with it.";
const WRONG: &str = "That code is wrong, used or expired. Run yard owner enroll for a new one.";

/// A console that takes code `abcde-12345`, has the session sign-in gives, and refuses any
/// write without it.
fn console() -> Arc<Fake> {
    let fake = Arc::new(Fake::console());
    fake.answer_auth("/auth/enrol/options", 200, CREATE);
    fake.answer_auth(
        "/auth/enrol",
        200,
        r#"{"ok":true,"text":"Passkey registered: phone"}"#,
    );
    fake.answer_auth("/auth/login/options", 200, LOGIN);
    fake.answer_auth(
        "/auth/login",
        200,
        r#"{"ok":true,"text":"Signed in with phone","token":"tok-1","expires_at":1}"#,
    );
    fake.require_session("tok-1");
    fake.answer_writes(200, r#"{"ok":true,"text":"Sent"}"#);
    fake
}

fn app(fake: &Arc<Fake>, passkey: &Arc<Passkeys>) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), PHONE);
    let passkey = Arc::clone(passkey);
    rt.update(move |st, _| st.passkey = passkey);
    rt.update(|st, _| super::super::home::refresh(st));
    until(&mut rt, home_settled);
    rt
}

fn click(rt: &mut Runtime<State>, key: &str) {
    rt.click(key);
    rt.frame(1.0 / 60.0);
}

/// Sends a reply on thread 10, which is refused for want of a session: the sign-in sheet opens.
fn refused(rt: &mut Runtime<State>) {
    rt.update(|st, tx| thread::open(st, KEPT.into(), 10, "Opened".into(), tx));
    until(rt, |st| matches!(st.top(), Screen::Thread(t) if t.idle()));
    rt.update(|st, _| {
        if let Screen::Thread(t) = st.top_mut() {
            t.draft = rune::TextEdit::new("hello");
        }
    });
    rt.update(|st, _| thread::send(st, 10));
    until(rt, |st| st.signin.open);
}

fn replies(fake: &Fake) -> usize {
    fake.written()
        .iter()
        .filter(|w| w.1.ends_with("/api/topics/10/reply"))
        .count()
}

/// The body of the one enrol post, found by its path.
fn enrol_sent(fake: &Fake) -> serde_json::Value {
    enrol_body(&fake.written())
}

fn enrol_body(written: &[(Method, String, Vec<u8>)]) -> serde_json::Value {
    let enrols: Vec<_> = written
        .iter()
        .filter(|w| w.1.ends_with("/auth/enrol"))
        .collect();
    assert_eq!(enrols.len(), 1, "one enrol post");
    serde_json::from_slice(&enrols[0].2).unwrap()
}

fn typed(rt: &mut Runtime<State>, code: &str) {
    click(rt, "enrol-code");
    for c in code.chars() {
        press(rt, Key::Text(c.to_string()));
    }
}

fn code(rt: &mut Runtime<State>) -> String {
    read(rt, |st| st.enrol.code.text.clone())
}

fn idle(st: &State) -> bool {
    !st.enrol.busy
}

/// The sign-in sheet, its "Enrol with a code" pressed and a code typed.
fn enrolling(fake: &Arc<Fake>, passkey: Passkeys) -> Runtime<State> {
    let mut rt = app(fake, &Arc::new(passkey));
    refused(&mut rt);
    click(&mut rt, "signin-enrol");
    typed(&mut rt, "abcde-12345");
    rt
}

#[test]
fn the_sign_in_sheet_offers_enrol_and_opens_the_sheet_over_it() {
    let fake = console();
    let mut rt = app(&fake, &Arc::new(Passkeys::signing()));
    refused(&mut rt);
    assert!(has(&rt, "signin-go") && has(&rt, "signin-enrol"));
    assert!(texts(&rt).contains(&"Enrol with a code".to_owned()));
    click(&mut rt, "signin-enrol");
    let shown = texts(&rt);
    for words in [
        "Enrol with a code",
        "On the yard host, run yard owner enroll --label <name>, then type the code it prints.",
        "Code",
        "Enrol",
        "Cancel",
    ] {
        assert!(shown.contains(&words.to_owned()), "{words} in {shown:?}");
    }
    assert!(
        !has(&rt, "signin-go"),
        "the sign-in sheet is hidden under it"
    );
    assert!(!shown.contains(&"Name".to_owned()), "no label field");
    typed(&mut rt, "abcde-12345");
    compare(&mut rt, "enrol-phone");
}

#[test]
fn enrolled_from_sign_in_it_returns_to_sign_in_and_signs_in_only_when_pressed() {
    let fake = console();
    let passkey = Arc::new(Passkeys::signing());
    let mut rt = app(&fake, &passkey);
    refused(&mut rt);
    click(&mut rt, "signin-enrol");
    typed(&mut rt, "abcde-12345");
    click(&mut rt, "enrol-go");
    until(&mut rt, |st| !st.enrol.open);
    assert!(read(&mut rt, |st| st.signin.open));
    assert!(texts(&rt).contains(&ADDED.to_owned()));
    assert!(has(&rt, "signin-go"));
    // Enrolling did not sign in: no second prompt, and the write waits for the owner.
    assert_eq!(passkey.asked(), ["create:c-make"]);
    assert_eq!(replies(&fake), 1);
    assert_eq!(enrol_sent(&fake)["code"], "abcde-12345");
    click(&mut rt, "signin-go");
    until(&mut rt, |st| !st.signin.open);
    until(&mut rt, |_| replies(&fake) == 2);
    assert_eq!(passkey.asked(), ["create:c-make", "c-login"]);
    assert_eq!(
        replies(&fake),
        2,
        "the refused write is sent once more, once"
    );
}

#[test]
fn with_no_passkey_registered_the_sheet_offers_enrol_and_not_sign_in() {
    let fake = console();
    fake.answer_auth("/auth/login/options", 409, r#"{"ok":false}"#);
    let mut rt = app(&fake, &Arc::new(Passkeys::signing()));
    refused(&mut rt);
    click(&mut rt, "signin-go");
    until(&mut rt, |st| st.signin.failed.is_some());
    assert!(texts(&rt).contains(&"No passkey is registered for Yard yet.".to_owned()));
    assert!(!has(&rt, "signin-go"));
    assert!(has(&rt, "signin-enrol"));
    // Once a passkey is enrolled, Sign in is offered again.
    fake.answer_auth("/auth/login/options", 200, LOGIN);
    click(&mut rt, "signin-enrol");
    typed(&mut rt, "abcde-12345");
    click(&mut rt, "enrol-go");
    until(&mut rt, |st| !st.enrol.open);
    assert!(has(&rt, "signin-go"));
    assert!(texts(&rt).contains(&ADDED.to_owned()));
}

#[test]
fn each_failure_says_its_line_and_keeps_the_code() {
    for (path, status, line) in [
        ("/auth/enrol/options", 401, WRONG),
        ("/auth/enrol", 401, WRONG),
        (
            "/auth/enrol",
            400,
            "This device's passkey wasn't accepted. Try again.",
        ),
        (
            "/auth/enrol/options",
            503,
            "Yard can't enrol right now. Try again in a minute.",
        ),
    ] {
        let fake = console();
        fake.answer_auth(path, status, r#"{"ok":false}"#);
        let mut rt = enrolling(&fake, Passkeys::signing());
        click(&mut rt, "enrol-go");
        until(&mut rt, |st| st.enrol.failed.is_some());
        assert!(texts(&rt).contains(&line.to_owned()), "{path} {status}");
        assert!(read(&mut rt, |st| st.enrol.open), "{path} {status}");
        assert_eq!(code(&mut rt), "abcde-12345", "{path} {status}");
        assert!(has(&rt, "enrol-line"));
    }
    let fake = console();
    let mut rt = enrolling(&fake, Passkeys::signing());
    fake.fall_silent();
    click(&mut rt, "enrol-go");
    until(&mut rt, |st| st.enrol.failed.is_some());
    let unreachable = "Can't reach yard. Check this device is on the tailnet.";
    assert!(texts(&rt).contains(&unreachable.to_owned()));
    assert_eq!(code(&mut rt), "abcde-12345");
}

#[test]
fn a_cancelled_prompt_leaves_the_sheet_as_it_was() {
    let fake = console();
    let passkey = Passkeys::signing();
    passkey.answer(Some(PasskeyError::Cancelled));
    let mut rt = enrolling(&fake, passkey);
    let before = texts(&rt);
    click(&mut rt, "enrol-go");
    until(&mut rt, |st| {
        idle(st) && fake.written().iter().any(|w| w.1.ends_with("/options"))
    });
    assert!(read(&mut rt, |st| st.enrol.open && st.enrol.failed.is_none()));
    assert!(!has(&rt, "enrol-line"));
    assert_eq!(texts(&rt), before);
    assert_eq!(code(&mut rt), "abcde-12345");
}

#[test]
fn cancel_returns_to_the_sign_in_sheet_as_it_was() {
    let fake = console();
    let mut rt = enrolling(&fake, Passkeys::signing());
    click(&mut rt, "enrol-cancel");
    assert!(read(&mut rt, |st| st.signin.open && !st.enrol.open));
    assert!(has(&rt, "signin-go"));
    assert!(!texts(&rt).contains(&ADDED.to_owned()));
    assert!(fake.written().iter().all(|w| !w.1.contains("/auth/enrol")));
    // Opened again, the field is empty.
    click(&mut rt, "signin-enrol");
    assert_eq!(code(&mut rt), "");
}

#[test]
fn enrol_is_not_sent_with_no_code() {
    let fake = console();
    let mut rt = app(&fake, &Arc::new(Passkeys::signing()));
    refused(&mut rt);
    click(&mut rt, "signin-enrol");
    click(&mut rt, "enrol-go");
    rt.frame(1.0 / 60.0);
    assert!(read(&mut rt, idle));
    assert!(fake.written().iter().all(|w| !w.1.contains("/auth/enrol")));
}

#[test]
fn add_a_device_opens_the_sheet_and_reads_the_passkeys_again_once_added() {
    let fake = console();
    let passkey = Arc::new(Passkeys::signing());
    let mut rt = app(&fake, &passkey);
    settings_open(&mut rt);
    rt.click("settings-add-device");
    rt.frame(1.0 / 60.0);
    assert!(read(&mut rt, |st| st.enrol.open
        && st.enrol.from == From::Settings));
    assert!(texts(&rt).contains(&"Enrol with a code".to_owned()));
    assert!(!read(&mut rt, |st| st.signin.open));
    // The console's list, once the passkey is added, holds a third.
    let mut list: serde_json::Value =
        serde_json::from_str(crate::fixtures::system::SYSTEM).unwrap();
    let mut third = list["passkeys"][0].clone();
    third["id"] = 3.into();
    third["label"] = "tablet".into();
    list["passkeys"].as_array_mut().unwrap().push(third);
    fake.serve("/api/system", list.to_string());
    typed(&mut rt, "abcde-12345");
    click(&mut rt, "enrol-go");
    until(&mut rt, |st| !st.enrol.open);
    until(&mut rt, |_| {
        fake.answered()
            .iter()
            .filter(|p| p.ends_with("/api/system"))
            .count()
            >= 2
    });
    until(&mut rt, |st| {
        matches!(st.top(), Screen::Settings(s)
            if s.read.as_ref().and_then(|r| r.1.as_ref()).is_some_and(|r| r.passkeys.len() == 3))
    });
    rt.frame(1.0 / 60.0);
    assert!(texts(&rt).contains(&"tablet".to_owned()));
    assert!(
        !read(&mut rt, |st| st.signin.open),
        "no sign-in after Add a device"
    );
    assert_eq!(passkey.asked(), ["create:c-make"]);
}

#[test]
fn a_cancelled_prompt_keeps_the_line_an_earlier_attempt_left() {
    let fake = console();
    let passkey = Passkeys::signing();
    passkey.answer(Some(PasskeyError::Failed("no".into())));
    let mut rt = enrolling(&fake, passkey);
    fake.answer_auth("/auth/enrol/options", 503, r#"{"ok":false}"#);
    click(&mut rt, "enrol-go");
    until(&mut rt, |st| st.enrol.failed.is_some());
    let line = "Yard can't enrol right now. Try again in a minute.";
    assert!(texts(&rt).contains(&line.to_owned()));
    // The next attempt reaches the prompt and the owner closes it.
    fake.answer_auth("/auth/enrol/options", 200, CREATE);
    rt.update(|st, _| st.passkey = Arc::new(Passkeys::cancelling()));
    click(&mut rt, "enrol-go");
    until(&mut rt, |st| {
        idle(st)
            && fake
                .written()
                .iter()
                .filter(|w| w.1.ends_with("/options"))
                .count()
                == 2
    });
    assert!(texts(&rt).contains(&line.to_owned()));
    assert!(read(&mut rt, |st| st.enrol.failed.is_some()));
}

#[test]
fn cancel_while_the_prompt_is_up_does_not_spend_the_code() {
    let fake = console();
    let (passkey, answer) = Passkeys::held();
    let mut rt = enrolling(&fake, passkey);
    click(&mut rt, "enrol-go");
    until(&mut rt, |st| st.enrol.busy);
    until(&mut rt, |_| {
        fake.written().iter().any(|w| w.1.ends_with("/options"))
    });
    click(&mut rt, "enrol-cancel");
    answer.send(()).unwrap();
    for _ in 0..50 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        rt.frame(1.0 / 60.0);
    }
    assert!(fake.written().iter().all(|w| !w.1.ends_with("/auth/enrol")));
}

#[test]
fn the_write_the_sign_in_test_reads_by_index_is_the_enrol_post() {
    let fake = console();
    let passkey = Arc::new(Passkeys::signing());
    let mut rt = app(&fake, &passkey);
    refused(&mut rt);
    click(&mut rt, "signin-enrol");
    typed(&mut rt, "abcde-12345");
    click(&mut rt, "enrol-go");
    until(&mut rt, |st| !st.enrol.open);
    // The thread's tell of what was seen is a write too, made off the UI thread and made again
    // when the view moves: how many land, and where among these, is not fixed. The sign-in test
    // so reads the enrol post by its path, not by its place.
    let paths: Vec<String> = fake
        .written()
        .iter()
        .map(|w| path_of(&w.1))
        .filter(|p| p != "/api/topics/10/seen")
        .collect();
    assert_eq!(
        paths,
        ["/api/topics/10/reply", "/auth/enrol/options", "/auth/enrol"],
    );
    assert_eq!(enrol_sent(&fake)["code"], "abcde-12345");
}

fn path_of(url: &str) -> String {
    url.find("/api/")
        .or_else(|| url.find("/auth/"))
        .map_or_else(|| url.to_owned(), |i| url[i..].to_owned())
}

#[test]
fn the_enrol_post_is_found_wherever_the_seen_writes_land() {
    let w = |url: &str, body: &str| {
        (
            Method::Post,
            format!("http://h{url}"),
            body.as_bytes().to_vec(),
        )
    };
    let seen = || w("/api/topics/10/seen", r#"{"post":4}"#);
    let reply = || w("/api/topics/10/reply", r#"{"text":"hello"}"#);
    let options = || w("/auth/enrol/options", r#"{"code":"abcde-12345"}"#);
    let enrol = || w("/auth/enrol", r#"{"code":"abcde-12345","credential":{}}"#);
    // Early, late (the order that put the seen body at index 2), repeated, and absent.
    let orders = [
        vec![seen(), reply(), options(), enrol()],
        vec![reply(), options(), seen(), enrol()],
        vec![reply(), seen(), options(), enrol(), seen()],
        vec![seen(), reply(), seen(), options(), enrol(), seen()],
        vec![reply(), options(), enrol()],
    ];
    for order in orders {
        assert_eq!(enrol_body(&order)["code"], "abcde-12345");
    }
}
