//! Tests of a channel's Settings (`new_channel/edit.rs`).

use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};

use crate::fixtures::Fake;
use crate::ui::{Screen, State, home};
use crate::ui_tests::{
    KEPT, MAC, PHONE, compare, has, home_and_beside_settled, kept, read, runtime, tap, texts, until,
};

fn settled(st: &State) -> bool {
    !matches!(st.top(), Screen::NewChannel(s) if s.busy)
}

fn press(rt: &mut Runtime<State>, key: &str) {
    assert!(has(rt, key), "no {key}: {:?}", texts(rt));
    tap(rt, key);
    rt.frame(1.0 / 60.0);
    until(rt, settled);
    rt.frame(1.0 / 60.0);
}

/// The channel `slug` open from Home, its nav read.
fn channel(fake: &Arc<Fake>, size: (f32, f32), slug: &str) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_and_beside_settled(size.0));
    tap(&mut rt, &format!("channel-{slug}"));
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if c.nav.is_some()),
    );
    rt.frame(1.0 / 60.0);
    rt
}

/// The Settings sheet of `slug`, opened from its ⋯ menu.
fn sheet(fake: &Arc<Fake>, size: (f32, f32), slug: &str) -> Runtime<State> {
    let mut rt = channel(fake, size, slug);
    press(&mut rt, "channel-more");
    press(&mut rt, "channel-settings");
    assert!(has(&rt, "channel-save"), "{:?}", texts(&rt));
    rt
}

fn type_in(rt: &mut Runtime<State>, name: Option<&str>, scope: Option<&str>) {
    let (name, scope) = (name.map(str::to_owned), scope.map(str::to_owned));
    rt.update(move |st, _| {
        if let Screen::NewChannel(s) = st.top_mut() {
            if let Some(name) = name {
                s.name.text = name;
            }
            if let Some(scope) = scope {
                s.scope.text = scope;
            }
        }
    });
    rt.frame(1.0 / 60.0);
}

fn sent(fake: &Fake) -> Vec<Value> {
    fake.written()
        .into_iter()
        .filter(|(_, url, _)| url.contains("/api/works"))
        .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
        .collect()
}

fn shows(rt: &Runtime<State>, words: &str) -> bool {
    texts(rt).iter().any(|t| t == words)
}

/// The nav fixture with `change` written over the row of `slug`.
fn nav_with(slug: &str, change: Value) -> String {
    let mut nav: Value =
        serde_json::from_str(crate::fixtures::nav::serve("/api/nav").unwrap()).unwrap();
    for w in nav["works"].as_array_mut().unwrap() {
        if w["slug"] == slug {
            for (field, value) in change.as_object().unwrap() {
                w[field.as_str()] = value.clone();
            }
        }
    }
    nav.to_string()
}

/// Whether the sheet's Save can be pressed: a press on one that is off sends nothing.
fn save_sends(rt: &mut Runtime<State>, fake: &Fake) -> bool {
    let before = fake.written().len();
    press(rt, "channel-save");
    fake.written().len() > before
}

fn saved(rt: &mut Runtime<State>) {
    press(rt, "channel-save");
    until(rt, |st| !matches!(st.top(), Screen::NewChannel(_)));
    rt.frame(1.0 / 60.0);
}

#[test]
fn settings_opens_filled_and_save_is_off_until_something_changed() {
    for (size, drawing) in [
        (PHONE, "channel-settings-phone"),
        (MAC, "channel-settings-mac"),
    ] {
        let fake = Arc::new(Fake::console());
        let mut rt = sheet(&fake, size, "flaky-tests");
        read(&mut rt, |st| {
            let Screen::NewChannel(s) = st.top() else {
                return false;
            };
            assert_eq!(s.name.text, "Flaky tests");
            assert_eq!(
                s.scope.text,
                "One thread for each flaky test, by its test id."
            );
            true
        });
        assert!(shows(&rt, "Settings"), "{:?}", texts(&rt));
        compare(&mut rt, drawing);
        assert!(!save_sends(&mut rt, &fake), "nothing changed");
        // Outer spaces are no change, and neither is a change put back.
        type_in(&mut rt, Some(" Flaky tests "), None);
        assert!(!save_sends(&mut rt, &fake));
    }
}

#[test]
fn a_channel_that_is_hidden_has_settings_and_general_has_none() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/nav", nav_with("flaky-tests", json!({"hidden": true})));
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_and_beside_settled(PHONE.0));
    tap(&mut rt, "channels-hidden");
    rt.frame(1.0 / 60.0);
    tap(&mut rt, "hidden-flaky-tests");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if c.nav.is_some()),
    );
    rt.frame(1.0 / 60.0);
    press(&mut rt, "channel-more");
    assert!(has(&rt, "channel-settings") && !has(&rt, "channel-hide"));

    let general = channel(&Arc::new(Fake::console()), PHONE, "general");
    assert!(!has(&general, "channel-more"), "{:?}", texts(&general));
}

#[test]
fn a_save_sends_what_changed_and_the_sidebar_and_top_show_the_new_name() {
    for (size, hash) in [(PHONE, "# "), (MAC, "#")] {
        let fake = Arc::new(Fake::console());
        // The console still sends `staying`; a save must not show the tickets line it used to.
        fake.answer_writes(
            200,
            r#"{"ok":true,"text":"Channel Flakes saved","slug":"flaky-tests","staying":2}"#,
        );
        let mut rt = sheet(&fake, size, "flaky-tests");
        // No nav read lands, so what is drawn is what the save put there.
        fake.hold_reads("/api/nav");
        type_in(&mut rt, Some("Flakes"), None);
        saved(&mut rt);
        assert_eq!(sent(&fake), [json!({"name": "Flakes"})]);
        assert!(fake.challenges().is_empty(), "a name is a session write");
        let top = format!("{hash}Flakes");
        assert!(shows(&rt, &top), "{top:?}: {:?}", texts(&rt));
        assert!(
            !shows(&rt, "Channel Flakes saved"),
            "an ordinary save says nothing more"
        );
        if size == PHONE {
            tap(&mut rt, "back");
            rt.frame(1.0 / 60.0);
        }
        assert!(shows(&rt, "Flakes"), "the sidebar: {:?}", texts(&rt));
        assert!(!shows(&rt, "Flaky tests"), "{:?}", texts(&rt));
        assert!(
            !texts(&rt)
                .iter()
                .any(|t| t.contains("stay in this channel")),
            "a save shows no tickets-staying line: {:?}",
            texts(&rt)
        );
        fake.release_reads();
    }
}

#[test]
fn a_change_of_purpose_is_a_session_write_with_no_keeper_and_no_passkey() {
    let fake = Arc::new(Fake::console());
    let mut rt = sheet(&fake, PHONE, "flaky-tests");
    type_in(&mut rt, None, Some("Flakes, one each."));
    saved(&mut rt);
    assert_eq!(sent(&fake), [json!({"scope": "Flakes, one each."})]);
    assert!(
        fake.challenges().is_empty(),
        "a session write asks for no passkey"
    );
}

#[test]
fn a_refusal_shows_the_consoles_words_and_keeps_what_was_typed() {
    for (size, drawing) in [(PHONE, Some("channel-settings-refused-phone")), (MAC, None)] {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(409, r#"{"ok":false,"error":"Eval is already a channel"}"#);
        let mut rt = sheet(&fake, size, "flaky-tests");
        type_in(&mut rt, Some("Eval"), None);
        press(&mut rt, "channel-save");
        assert!(
            shows(&rt, "Not sent: Eval is already a channel"),
            "{:?}",
            texts(&rt)
        );
        assert!(read(&mut rt, |st| matches!(
            st.top(),
            Screen::NewChannel(s) if s.name.text == "Eval" && !s.busy
        )));
        if let Some(drawing) = drawing {
            compare(&mut rt, drawing);
        }
    }
}

#[test]
fn a_blank_name_is_refused_before_anything_is_sent() {
    let fake = Arc::new(Fake::console());
    let mut rt = sheet(&fake, PHONE, "flaky-tests");
    type_in(&mut rt, Some(" "), None);
    press(&mut rt, "channel-save");
    assert!(shows(&rt, "Give it a name of one line"), "{:?}", texts(&rt));
    assert!(sent(&fake).is_empty());
}

#[test]
fn with_no_answer_the_sheet_closes_when_the_channel_already_holds_the_change() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        let mut rt = sheet(&fake, size, "flaky-tests");
        fake.lose_writes(true);
        fake.serve(
            "/api/nav",
            nav_with("flaky-tests", json!({"name": "Flakes"})),
        );
        type_in(&mut rt, Some("Flakes"), None);
        saved(&mut rt);
        let top = if size == PHONE { "# Flakes" } else { "#Flakes" };
        assert!(shows(&rt, top), "{:?}", texts(&rt));
    }
}

#[test]
fn with_no_answer_and_no_change_read_back_the_sheet_stays_and_says_which() {
    for size in [PHONE, MAC] {
        for (reads_fail, line) in [
            (false, "Not sent: Yard did not answer"),
            (true, "Yard did not answer; the change may have been saved"),
        ] {
            let fake = Arc::new(Fake::console());
            let mut rt = sheet(&fake, size, "flaky-tests");
            fake.lose_writes(false);
            if reads_fail {
                fake.fail_reads("/api/nav", Some(500));
            }
            type_in(&mut rt, Some("Flakes"), None);
            press(&mut rt, "channel-save");
            assert!(shows(&rt, line), "{:?}", texts(&rt));
            assert!(has(&rt, "channel-save"), "the sheet stays");
        }
    }
}
