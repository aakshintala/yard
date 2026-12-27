//! Tests of a channel's Settings (`new_channel/edit.rs`).

use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};

use crate::fixtures::Fake;
use crate::ui::channel::Place;
use crate::ui::{Screen, State, home};
use crate::ui_tests::{
    KEPT, MAC, PHONE, compare, has, home_and_beside_settled, kept, read, runtime, selected, tap,
    texts, until,
};

const PATH: &str = "/api/works/flaky-tests";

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
            assert_eq!(s.keeper.as_deref(), Some("switchyard"));
            true
        });
        assert!(
            shows(&rt, "Settings") && selected(&rt, "Switchyard"),
            "{:?}",
            texts(&rt)
        );
        compare(&mut rt, drawing);
        assert!(!save_sends(&mut rt, &fake), "nothing changed");
        // Outer spaces are no change, and neither is a change put back.
        type_in(&mut rt, Some(" Flaky tests "), None);
        press(&mut rt, "keeper-surveyor");
        press(&mut rt, "keeper-switchyard");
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
        fake.answer_writes(
            200,
            r#"{"ok":true,"text":"Channel Flakes saved","slug":"flaky-tests","staying":0}"#,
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
        fake.release_reads();
    }
}

#[test]
fn a_change_of_keeper_is_signed_and_no_keeper_sends_null() {
    for (pick, keeper) in [
        ("keeper-surveyor", json!("surveyor")),
        ("keeper-none", Value::Null),
    ] {
        let fake = Arc::new(Fake::console());
        let mut rt = sheet(&fake, PHONE, "flaky-tests");
        type_in(&mut rt, None, Some("Flakes, one each."));
        press(&mut rt, pick);
        saved(&mut rt);
        let body = json!({"scope": "Flakes, one each.", "keeper": keeper});
        assert_eq!(sent(&fake), [body]);
        let asked: Value = serde_json::from_str(&fake.challenges()[0]).unwrap();
        assert_eq!(asked["path"], PATH);
    }
}

/// Saves a keeper for `eval`, which has none, with the write answering `answer`.
fn keeper_given(size: (f32, f32), answer: &str) -> Runtime<State> {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(200, answer);
    let mut rt = sheet(&fake, size, "eval");
    press(&mut rt, "keeper-surveyor");
    saved(&mut rt);
    rt
}

const STAYS: &str = "2 tickets stay in this channel; new ones can't be added";

#[test]
fn a_save_that_leaves_tickets_in_the_channel_says_so_on_its_page_until_it_is_left() {
    let answer = format!(r#"{{"ok":true,"text":"{STAYS}","slug":"eval","staying":2}}"#);
    let mut phone = keeper_given(PHONE, &answer);
    assert!(shows(&phone, STAYS), "{:?}", texts(&phone));
    assert!(announced(&mut phone), "it is announced");
    assert!(has(&phone, "channel-line") && !has(&phone, "compose-line"));
    compare(&mut phone, "channel-staying-phone");
    // A line that replaces it is drawn as its own.
    phone.update(|st, _| {
        if let Screen::Channel(c) = st.top_mut() {
            c.line = Some("Not sent: Yard did not answer".into());
        }
    });
    phone.frame(1.0 / 60.0);
    assert!(!shows(&phone, STAYS));
    assert!(has(&phone, "compose-line") && !has(&phone, "channel-line"));
    tap(&mut phone, "back");
    phone.frame(1.0 / 60.0);
    tap(&mut phone, "channel-eval");
    until(
        &mut phone,
        |st| matches!(st.top(), Screen::Channel(c) if c.nav.is_some()),
    );
    phone.frame(1.0 / 60.0);
    assert!(!shows(&phone, STAYS), "it is not kept: {:?}", texts(&phone));

    let mac = keeper_given(MAC, &answer);
    assert!(shows(&mac, STAYS), "{:?}", texts(&mac));
}

/// Whether the line about tickets was announced since this was last asked.
fn announced(rt: &mut Runtime<State>) -> bool {
    rt.take_announcements()
        .iter()
        .any(|(said, _)| said == STAYS)
}

/// Settings of `eval` opened over the screen drawn, and a keeper that leaves tickets saved.
fn eval_given_from_here(rt: &mut Runtime<State>, fake: &Fake) {
    let answer = format!(r#"{{"ok":true,"text":"{STAYS}","slug":"eval","staying":2}}"#);
    fake.answer_writes(200, &answer);
    rt.update(|st, _| super::open(st, "eval"));
    rt.frame(1.0 / 60.0);
    press(rt, "keeper-surveyor");
    saved(rt);
}

#[test]
fn the_line_about_tickets_shows_on_the_page_the_sheet_closes_to_or_not_at_all() {
    for size in [PHONE, MAC] {
        // Another channel's page has the line.
        let fake = Arc::new(Fake::console());
        let mut rt = channel(&fake, size, "flaky-tests");
        eval_given_from_here(&mut rt, &fake);
        assert!(read(&mut rt, |st| matches!(
            st.top(),
            Screen::Channel(c) if matches!(&c.place, Place::Channel(_, name) if name == "Flaky tests")
        )));
        assert!(
            has(&rt, "channel-line") && shows(&rt, STAYS),
            "{:?}",
            texts(&rt)
        );
        assert!(announced(&mut rt));

        // So has a role's page.
        let fake = Arc::new(Fake::console());
        let mut rt = channel(&fake, size, "flaky-tests");
        rt.update(|st, _| crate::ui::channel::open(st, Place::Role("surveyor".into())));
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Channel(c) if c.nav.is_some()),
        );
        eval_given_from_here(&mut rt, &fake);
        assert!(
            has(&rt, "channel-line") && shows(&rt, STAYS),
            "{:?}",
            texts(&rt)
        );
    }
    // Home has none.
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_and_beside_settled(PHONE.0));
    eval_given_from_here(&mut rt, &fake);
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Home(_))));
    assert!(
        !shows(&rt, STAYS) && !announced(&mut rt),
        "{:?}",
        texts(&rt)
    );
}

#[test]
fn the_line_about_tickets_shows_beside_an_open_thread_and_not_under_one_that_covers() {
    for (size, shown) in [((1600.0, 900.0), true), (PHONE, false)] {
        let fake = Arc::new(Fake::console());
        let mut rt = channel(&fake, size, "eval");
        rt.update(|st, _| crate::ui::thread::open(st, KEPT.into(), 60, "A thread".into()));
        rt.frame(1.0 / 60.0);
        eval_given_from_here(&mut rt, &fake);
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::Thread(_))));
        assert_eq!(shows(&rt, STAYS), shown, "{size:?}: {:?}", texts(&rt));
        assert_eq!(announced(&mut rt), shown, "{size:?}");
    }
}

#[test]
fn an_ordinary_save_and_an_answer_without_staying_show_no_line() {
    for answer in [
        r#"{"ok":true,"text":"Channel eval saved","slug":"eval","staying":0}"#,
        r#"{"ok":true,"text":"Channel eval saved","slug":"eval"}"#,
    ] {
        let mut rt = keeper_given(PHONE, answer);
        assert!(!shows(&rt, "Channel eval saved"), "{:?}", texts(&rt));
        assert!(read(&mut rt, |st| matches!(
            st.top(),
            Screen::Channel(c) if c.line.is_none() && matches!(c.place, Place::Channel(..))
        )));
    }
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
