//! Tests of the New channel sheet (`new_channel.rs`).

use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};

use super::*;
use crate::fixtures::Fake;
use crate::ui_tests::{
    KEPT, MAC, PHONE, compare, has, home_and_beside_settled, kept, read, runtime, texts, until,
};

fn settled(st: &State) -> bool {
    !matches!(st.top(), Screen::NewChannel(s) if s.busy)
}

fn home(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_and_beside_settled(size.0));
    rt
}

fn click(rt: &mut Runtime<State>, key: &str) {
    assert!(has(rt, key), "no {key}: {:?}", texts(rt));
    rt.click(key);
    rt.frame(1.0 / 60.0);
    until(rt, settled);
    rt.frame(1.0 / 60.0);
}

fn type_in(rt: &mut Runtime<State>, name: &str, scope: &str) {
    let (name, scope) = (name.to_owned(), scope.to_owned());
    rt.update(move |st, _| {
        if let Screen::NewChannel(s) = st.top_mut() {
            s.name.text = name;
            s.scope.text = scope;
        }
    });
    rt.frame(1.0 / 60.0);
}

fn shows(rt: &Runtime<State>, words: &str) -> bool {
    texts(rt).iter().any(|t| t == words)
}

fn sent(fake: &Fake) -> Vec<Value> {
    fake.written()
        .into_iter()
        .filter(|(_, url, _)| url.ends_with("/api/works"))
        .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
        .collect()
}

/// The nav fixture with `slug` added, as the console's read gives it once the channel is open.
fn nav_with(slug: &str, name: &str) -> String {
    let mut nav: Value =
        serde_json::from_str(crate::fixtures::nav::serve("/api/nav").unwrap()).unwrap();
    nav["works"].as_array_mut().unwrap().push(json!({
        "slug": slug, "name": name, "scope": "Notes for release 2.", "keeper": null, "kind": "work",
        "open": 0, "needs_you": 0, "unread": 0, "last_at": null, "hidden": false
    }));
    nav.to_string()
}

fn open_channel(rt: &mut Runtime<State>) -> Option<String> {
    read(rt, |st| {
        st.screens.iter().rev().find_map(|(_, s)| match s {
            Screen::Channel(c) => match &c.place {
                Place::Channel(Channel::Work(slug), _) => Some(slug.clone()),
                _ => None,
            },
            _ => None,
        })
    })
}

#[test]
fn the_plus_beside_channels_opens_the_sheet_and_a_channel_it_opens_is_listed_and_selected() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(
        200,
        r#"{"ok":true,"text":"Channel Release 2 opened","slug":"release-2"}"#,
    );
    fake.after_write(
        "POST /api/works",
        "/api/nav",
        nav_with("release-2", "Release 2"),
    );
    let mut rt = home(&fake, MAC);
    assert!(!has(&rt, "channel-release-2"));
    click(&mut rt, "channels-new");
    assert!(has(&rt, "new-channel"));
    compare(&mut rt, "new-channel-mac");
    type_in(&mut rt, "Release 2", "Notes for release 2.");
    click(&mut rt, "new-channel-open");
    assert_eq!(
        sent(&fake),
        [json!({"name": "Release 2", "scope": "Notes for release 2."})]
    );
    assert!(
        fake.challenges().is_empty(),
        "with no keeper it is a session write"
    );
    until(&mut rt, |st| !matches!(st.top(), Screen::NewChannel(_)));
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "new-channel"), "the sheet closes");
    assert!(
        has(&rt, "channel-release-2"),
        "the channel is in the list: {:?}",
        texts(&rt)
    );
    assert_eq!(
        open_channel(&mut rt).as_deref(),
        Some("release-2"),
        "and it is selected"
    );
}

#[test]
fn t1957_channel_sheets_offer_only_name_and_purpose() {
    let mut exposed = Vec::new();
    for (device, size) in [("Mac", MAC), ("phone", PHONE)] {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(
            200,
            r#"{"ok":true,"text":"Channel Release 2 opened","slug":"release-2"}"#,
        );
        let mut rt = home(&fake, size);
        click(&mut rt, "channels-new");
        if has(&rt, "keeper-none") || shows(&rt, "Keeper") {
            exposed.push(format!("{device} New channel exposes Keeper"));
        }
        type_in(&mut rt, "Release 2", "Notes for release 2.");
        click(&mut rt, "new-channel-open");
        on_a_channel(&mut rt);
        settings_filled(&mut rt);
        if has(&rt, "keeper-none") || shows(&rt, "Keeper") {
            exposed.push(format!("{device} Settings exposes Keeper"));
        }
    }
    assert!(exposed.is_empty(), "{}", exposed.join("; "));
}

/// Opens the Settings of the channel on top from its ⋯ menu; what the form is filled with.
fn settings_filled(rt: &mut Runtime<State>) -> (String, String) {
    rt.frame(1.0 / 60.0);
    click(rt, "channel-more");
    click(rt, "channel-settings");
    read(rt, |st| match st.top() {
        Screen::NewChannel(s) => (s.name.text.clone(), s.scope.text.clone()),
        _ => panic!("no Settings"),
    })
}

#[test]
fn new_channel_fields_do_not_edit_settings_underneath() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(
        200,
        r#"{"ok":true,"text":"Channel New work opened","slug":"new-work"}"#,
    );
    let mut rt = home(&fake, MAC);
    click(&mut rt, "channel-flaky-tests");
    let settings = settings_filled(&mut rt);
    click(&mut rt, "channels-new");
    for (key, value) in [
        ("new-channel-name", "New work"),
        ("new-channel-scope", "A scope"),
    ] {
        crate::ui_tests::tap(&mut rt, key);
        for c in value.chars() {
            crate::ui_tests::press(&mut rt, rune::Key::Text(c.to_string()));
        }
    }
    let forms = read(&mut rt, |st| {
        st.screens
            .iter()
            .filter_map(|(_, screen)| match screen {
                Screen::NewChannel(s) => Some((s.name.text.clone(), s.scope.text.clone())),
                _ => None,
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(forms, [settings, ("New work".into(), "A scope".into())]);
    click(&mut rt, "new-channel-open");
    assert_eq!(
        sent(&fake),
        [json!({"name": "New work", "scope": "A scope"})]
    );
}

#[test]
fn settings_uses_the_open_channels_nav_when_home_lacks_the_channel() {
    let fake = Arc::new(Fake::console());
    let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
    nav["roles"]["flywheel"]["name"] = json!("Lantern");
    nav["roles"]["flywheel"]["takes_activations"] = json!(true);
    nav["works"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|w| w["slug"] == "identities")
        .unwrap()["answers"] = json!("flywheel");
    fake.serve("/api/nav", nav.to_string());
    let mut rt = home(&fake, PHONE);
    click(&mut rt, "channel-identities");
    rt.update(|st, _| {
        for (_, screen) in &mut st.screens {
            if let Screen::Home(home) = screen
                && let home::Read::Ready(lists) = &mut home.read
            {
                lists.nav.works.retain(|w| w.slug != "identities");
                lists.nav.roles.clear();
                lists.nav.direct.clear();
            }
        }
    });
    settings_filled(&mut rt);
    assert!(
        texts(&rt)
            .iter()
            .any(|s| s.contains("Who answers here: Lantern"))
    );
    click(&mut rt, "channel-answers-picker");
    assert!(has(&rt, "channel-answers-flywheel"));
    assert!(!texts(&rt).iter().any(|s| s.contains("Not set up")));
}

#[test]
fn settings_keeps_and_identifies_a_removed_answering_role() {
    let fake = Arc::new(Fake::console());
    let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
    nav["works"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|w| w["slug"] == "identities")
        .unwrap()["answers"] = json!("removed-role");
    fake.serve("/api/nav", nav.to_string());
    let mut rt = home(&fake, PHONE);
    click(&mut rt, "channel-identities");
    settings_filled(&mut rt);
    assert!(
        texts(&rt)
            .iter()
            .any(|s| s.contains("removed-role · Not set up"))
    );
    click(&mut rt, "channel-answers-picker");
    assert!(has(&rt, "channel-answers-removed-role"));
}

#[test]
fn settings_identifies_an_inactive_answering_role_and_can_clear_it() {
    for size in [PHONE, (834.0, 1194.0), MAC] {
        let fake = Arc::new(Fake::console());
        let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        nav["roles"]["flywheel"]["takes_activations"] = json!(false);
        let work = nav["works"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|w| w["slug"] == "identities")
            .unwrap();
        work["answers"] = json!("flywheel");
        fake.serve("/api/nav", nav.to_string());
        fake.answer_writes(200, r#"{"ok":true,"text":"Saved"}"#);
        let mut rt = home(&fake, size);
        click(&mut rt, "channel-identities");
        settings_filled(&mut rt);
        assert!(
            texts(&rt)
                .iter()
                .any(|s| s.contains("flywheel · Not set up"))
        );
        click(&mut rt, "channel-answers-picker");
        click(&mut rt, "channel-answers-none");
        click(&mut rt, "channel-save");
        let (_, url, body) = fake.written().last().unwrap().clone();
        assert!(url.ends_with("/api/works/identities"));
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            json!({"answers": null})
        );
    }
}

#[test]
fn settings_of_a_channel_just_made_is_filled_before_home_reads_again_and_saves_a_session_write() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(
        200,
        r#"{"ok":true,"text":"Channel Flakes opened","slug":"flakes"}"#,
    );
    let mut rt = home(&fake, PHONE);
    click(&mut rt, "channels-new");
    type_in(&mut rt, "Flakes", "Flaky tests.");
    click(&mut rt, "channel-answers-picker");
    click(&mut rt, "channel-answers-surveyor");
    // Every read of the nav from here fails: Settings has only what the sheet sent.
    fake.fail_reads("/api/nav", Some(500));
    click(&mut rt, "new-channel-open");
    on_a_channel(&mut rt);
    assert_eq!(
        sent(&fake),
        [json!({"name": "Flakes", "scope": "Flaky tests.", "answers": "surveyor"})]
    );
    let filled = settings_filled(&mut rt);
    assert_eq!(filled, ("Flakes".into(), "Flaky tests.".into()));
    let selected = read(&mut rt, |st| match st.top() {
        Screen::NewChannel(s) => s.answers.clone(),
        _ => panic!("settings must be open"),
    });
    assert_eq!(selected.as_deref(), Some("surveyor"));
    rt.update(|st, _| {
        if let Screen::NewChannel(s) = st.top_mut() {
            s.scope.text = "Flakes, one each.".into();
        }
    });
    rt.frame(1.0 / 60.0);
    click(&mut rt, "channel-save");
    let written = fake.written();
    let (_, url, body) = written.last().unwrap();
    assert!(url.ends_with("/api/works/flakes"), "{url}");
    assert_eq!(
        serde_json::from_slice::<Value>(body).unwrap(),
        json!({"scope": "Flakes, one each."})
    );
    assert!(
        fake.challenges().is_empty(),
        "a session write asks for no passkey"
    );
}

#[test]
fn settings_after_a_retry_holds_what_the_send_that_made_the_channel_sent() {
    // Whether the retry finds the channel of the first send, or makes it itself.
    for found in [true, false] {
        let fake = Arc::new(Fake::console());
        fake.lose_writes(found);
        fake.fail_reads("/api/works/", Some(if found { 0 } else { 404 }));
        let mut rt = sheet_ready(&fake);
        // A name no channel in the nav has.
        type_in(&mut rt, "Second cutover", "Again.");
        click(&mut rt, "new-channel-open");
        on_the_sheet(&mut rt);
        type_in(&mut rt, "SECOND CUTOVER", "Edited.");
        if found {
            fake.fail_reads("/api/works/", None);
            fake.serve("/api/works/second-cutover/shelf", "{}");
        } else {
            fake.answer_writes(
                200,
                r#"{"ok":true,"text":"Opened","slug":"second-cutover"}"#,
            );
        }
        fake.hold_reads("/api/nav");
        click(&mut rt, "new-channel-open");
        on_a_channel(&mut rt);
        let holds = if found {
            ("Second cutover".into(), "Again.".into())
        } else {
            ("SECOND CUTOVER".into(), "Edited.".into())
        };
        assert_eq!(settings_filled(&mut rt), holds, "found: {found}");
        fake.release_reads();
    }
}

#[test]
fn a_refused_name_shows_the_consoles_words_in_the_sheet() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(
        409,
        r#"{"ok":false,"error":"slug eval is taken: a channel has it"}"#,
    );
    let mut rt = home(&fake, PHONE);
    click(&mut rt, "channels-new");
    type_in(&mut rt, "Eval", "Measuring.");
    click(&mut rt, "new-channel-open");
    assert!(has(&rt, "new-channel"), "the sheet stays open");
    assert!(
        shows(&rt, "Not sent: slug eval is taken: a channel has it"),
        "{:?}",
        texts(&rt)
    );
    compare(&mut rt, "new-channel-refused-phone");
}

#[test]
fn a_blank_name_or_scope_is_refused_before_anything_is_sent() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, PHONE);
    click(&mut rt, "channels-new");
    click(&mut rt, "new-channel-open");
    assert!(shows(&rt, "Give it a name of one line"));
    type_in(&mut rt, "Release 2", "  ");
    click(&mut rt, "new-channel-open");
    assert!(shows(&rt, "Say in one line what belongs in it"));
    assert!(sent(&fake).is_empty());
}

#[test]
fn a_name_or_scope_over_140_bytes_is_refused_by_its_own_words_as_the_console_does() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, PHONE);
    click(&mut rt, "channels-new");
    // 70 two-byte letters are 140 bytes and pass; 71 are 142 bytes though only 71 characters.
    let ok = "é".repeat(70);
    let long = "é".repeat(71);
    type_in(&mut rt, &long, "Measuring.");
    click(&mut rt, "new-channel-open");
    assert!(shows(&rt, "Give it a name of one line"), "{:?}", texts(&rt));
    type_in(&mut rt, "Eval", &long);
    click(&mut rt, "new-channel-open");
    assert!(
        shows(&rt, "Say in one line what belongs in it"),
        "{:?}",
        texts(&rt)
    );
    assert!(sent(&fake).is_empty());
    type_in(&mut rt, &ok, &ok);
    click(&mut rt, "new-channel-open");
    assert_eq!(sent(&fake).len(), 1, "140 bytes is sent");
}

#[test]
fn on_the_mac_the_plus_shows_while_the_channels_are_hovered_and_the_phone_always_draws_it() {
    let fake = Arc::new(Fake::console());
    let opacity = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("channels-new"))
            .map(|e| e.opacity)
    };
    let mut rt = home(&fake, MAC);
    rt.pointer_move(1.0, 1.0);
    until(&mut rt, |_| true);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(opacity(&rt), Some(0.0), "not drawn at rest");
    let [x, y, w, h] = {
        let e = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("channel-general"))
            .unwrap();
        e.rect
    };
    rt.pointer_move(x + w / 2.0, y + h / 2.0);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        opacity(&rt),
        Some(1.0),
        "drawn while a channel row is hovered"
    );
    let phone = home(&fake, PHONE);
    assert_eq!(opacity(&phone), Some(1.0));
    // A Mac window under 900 points draws the phone's layout but has a pointer: still hover-only.
    let mut narrow = home(&fake, (700.0, 800.0));
    narrow.pointer_move(1.0, 1.0);
    for _ in 0..30 {
        narrow.frame(1.0 / 60.0);
    }
    assert_eq!(
        opacity(&narrow),
        Some(0.0),
        "a narrow Mac window hides it at rest"
    );
}

/// The sheet open over Home with its fields filled.
fn sheet_ready(fake: &Arc<Fake>) -> Runtime<State> {
    let mut rt = home(fake, PHONE);
    click(&mut rt, "channels-new");
    type_in(&mut rt, "Fiber cutover", "Again.");
    rt
}

fn posts(fake: &Fake) -> usize {
    fake.written()
        .iter()
        .filter(|(_, u, _)| u.ends_with("/api/works"))
        .count()
}

fn on_the_sheet(rt: &mut Runtime<State>) {
    until(
        rt,
        |st| matches!(st.top(), Screen::NewChannel(s) if !s.busy),
    );
}

fn on_a_channel(rt: &mut Runtime<State>) {
    until(rt, |st| matches!(st.top(), Screen::Channel(_)));
}

/// Waits for one more answer to land, whatever screen is on top.
fn until_landed(rt: &mut Runtime<State>, before: u32) {
    let start = std::time::Instant::now();
    while DONE.with(|n| n.get()) == before {
        rt.frame(1.0 / 60.0);
        assert!(
            start.elapsed() < std::time::Duration::from_secs(10),
            "the answer never landed"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    rt.frame(1.0 / 60.0);
}

#[test]
fn no_answer_and_the_channel_is_found_by_its_slug_opens_it() {
    let fake = Arc::new(Fake::console());
    fake.lose_writes(true);
    fake.serve("/api/works/fiber-cutover/shelf", "{}");
    let mut rt = sheet_ready(&fake);
    click(&mut rt, "new-channel-open");
    on_a_channel(&mut rt);
    assert_eq!(open_channel(&mut rt).as_deref(), Some("fiber-cutover"));
}

#[test]
fn no_answer_and_no_such_channel_keeps_the_form_with_not_sent() {
    let fake = Arc::new(Fake::console());
    fake.lose_writes(false);
    fake.fail_reads("/api/works/fiber-cutover/shelf", Some(404));
    let mut rt = sheet_ready(&fake);
    click(&mut rt, "new-channel-open");
    on_the_sheet(&mut rt);
    assert!(
        shows(&rt, "Not sent: Yard did not answer"),
        "{:?}",
        texts(&rt)
    );
    assert!(
        read(
            &mut rt,
            |st| matches!(st.top(), Screen::NewChannel(s) if s.name.text == "Fiber cutover")
        ),
        "the form is kept"
    );
}

#[test]
fn no_answer_and_no_read_back_says_it_may_have_been_made_and_retry_reads_back_first() {
    let fake = Arc::new(Fake::console());
    fake.lose_writes(true);
    fake.fail_reads("/api/works/", Some(0));
    let mut rt = sheet_ready(&fake);
    click(&mut rt, "new-channel-open");
    on_the_sheet(&mut rt);
    assert!(
        shows(&rt, "Yard did not answer; the channel may have been made"),
        "{:?}",
        texts(&rt)
    );
    assert_eq!(posts(&fake), 1);
    // The console is back, and the channel was made: Retry finds it and posts nothing.
    fake.fail_reads("/api/works/", None);
    fake.serve("/api/works/fiber-cutover/shelf", "{}");
    click(&mut rt, "new-channel-open");
    on_a_channel(&mut rt);
    assert_eq!(posts(&fake), 1, "Retry read back before it posted");
}

#[test]
fn a_slug_conflict_after_no_answer_opens_the_existing_channel() {
    let fake = Arc::new(Fake::console());
    fake.lose_writes(false);
    fake.fail_reads("/api/works/fiber-cutover/shelf", Some(404));
    let mut rt = sheet_ready(&fake);
    click(&mut rt, "new-channel-open");
    on_the_sheet(&mut rt);
    // It was made after all, and the retry's read-back is told so only by the conflict.
    fake.answer_writes(
        409,
        r#"{"ok": false, "error": "slug fiber-cutover is taken"}"#,
    );
    click(&mut rt, "new-channel-open");
    on_a_channel(&mut rt);
    assert_eq!(
        posts(&fake),
        1,
        "the first post never arrived; the retry posted and got the conflict"
    );
}

#[test]
fn a_retry_whose_read_back_gets_no_answer_still_posts_and_a_conflict_opens_the_channel() {
    let fake = Arc::new(Fake::console());
    fake.lose_writes(true);
    fake.fail_reads("/api/works/", Some(0));
    let mut rt = sheet_ready(&fake);
    click(&mut rt, "new-channel-open");
    on_the_sheet(&mut rt);
    // The read-back stays down; the post is answered with the conflict.
    fake.lose_writes(false);
    fake.answer_writes(
        409,
        r#"{"ok": false, "error": "slug fiber-cutover is taken"}"#,
    );
    click(&mut rt, "new-channel-open");
    on_a_channel(&mut rt);
    assert_eq!(
        posts(&fake),
        2,
        "the retry posted despite the failed read-back"
    );
}

#[test]
fn a_slug_conflict_on_a_first_send_is_a_refusal() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(
        409,
        r#"{"ok": false, "error": "slug fiber-cutover is taken"}"#,
    );
    let mut rt = sheet_ready(&fake);
    click(&mut rt, "new-channel-open");
    on_the_sheet(&mut rt);
    assert!(
        shows(&rt, "Not sent: slug fiber-cutover is taken"),
        "{:?}",
        texts(&rt)
    );
}

#[test]
fn editing_the_name_after_no_answer_is_a_new_request_not_a_read_back_of_the_old_one() {
    let fake = Arc::new(Fake::console());
    fake.lose_writes(false);
    fake.fail_reads("/api/works/fiber-cutover/shelf", Some(404));
    let mut rt = sheet_ready(&fake);
    click(&mut rt, "new-channel-open");
    on_the_sheet(&mut rt);
    // Another name whose slug already exists: it must be posted, not read back and opened.
    fake.answer_writes(200, r#"{"ok": true}"#);
    fake.serve("/api/works/other/shelf", "{}");
    type_in(&mut rt, "Other", "Again.");
    click(&mut rt, "new-channel-open");
    on_a_channel(&mut rt);
    assert_eq!(posts(&fake), 1, "the new name was posted");
}

#[test]
fn a_channel_made_under_another_screen_is_opened_by_open_after_back() {
    let fake = Arc::new(Fake::console());
    let mut rt = sheet_ready(&fake);
    fake.hold_writes();
    rt.click("new-channel-open");
    until(&mut rt, |_| {
        fake.written()
            .iter()
            .any(|(_, u, _)| u.ends_with("/api/works"))
    });
    // Search is opened over the sheet before the answer comes.
    rt.update(|st, _| crate::ui::search::open(st));
    rt.frame(1.0 / 60.0);
    let before = DONE.with(|n| n.get());
    fake.release_writes();
    until_landed(&mut rt, before);
    assert!(
        matches!(rt.state.top(), Screen::Search(_)),
        "nothing opens over Search"
    );
    rt.update(|st, _| crate::ui::back(st));
    rt.frame(1.0 / 60.0);
    assert!(
        shows(&rt, "The channel was made. Open opens it."),
        "{:?}",
        texts(&rt)
    );
    // Open reads the channel back by its slug and opens it, posting nothing more.
    fake.serve("/api/works/fiber-cutover/shelf", "{}");
    click(&mut rt, "new-channel-open");
    on_a_channel(&mut rt);
    assert_eq!(posts(&fake), 1);
}

#[test]
fn a_channel_found_after_a_retry_with_the_name_edited_keeps_the_name_first_sent() {
    let fake = Arc::new(Fake::console());
    fake.lose_writes(true);
    fake.fail_reads("/api/works/", Some(0));
    let mut rt = sheet_ready(&fake);
    click(&mut rt, "new-channel-open");
    on_the_sheet(&mut rt);
    // Same slug, other capitals; the read-back finds the channel the first send made.
    fake.fail_reads("/api/works/", None);
    fake.serve("/api/works/fiber-cutover/shelf", "{}");
    type_in(&mut rt, "FIBER CUTOVER", "Again.");
    click(&mut rt, "new-channel-open");
    on_a_channel(&mut rt);
    let place = read(&mut rt, |st| match st.top() {
        Screen::Channel(c) => c.place.clone(),
        _ => unreachable!(),
    });
    assert_eq!(
        place,
        Place::Channel(
            Channel::Work("fiber-cutover".into()),
            "Fiber cutover".into()
        )
    );
}

#[test]
fn a_sign_in_answer_for_a_closed_sheet_prompts_nothing_and_sends_nothing_again() {
    let fake = Arc::new(Fake::console());
    let mut rt = sheet_ready(&fake);
    fake.answer_writes(401, r#"{"ok":false,"error":"sign_in"}"#);
    fake.hold_writes();
    rt.click("new-channel-open");
    rt.frame(1.0 / 60.0);
    assert!(fake.wait_for_handled("/api/works", std::time::Duration::from_secs(10)));
    // The sheet is closed before the 401 comes.
    rt.update(|st, _| crate::ui::back(st));
    rt.frame(1.0 / 60.0);
    let before = DONE.with(|n| n.get());
    fake.release_writes();
    until_landed(&mut rt, before);
    assert!(
        read(&mut rt, |st| !st.signin.open),
        "no sign-in prompt over the screen now on top"
    );
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Home(_))));
    let handled = |f: &Fake| {
        f.handled()
            .iter()
            .filter(|u| u.ends_with("/api/works"))
            .count()
    };
    assert_eq!(handled(&fake), 1, "nothing is sent again");
}

#[test]
fn a_sign_in_answer_for_a_covered_sheet_prompts_nothing_and_leaves_the_sheet_ready() {
    let fake = Arc::new(Fake::console());
    let mut rt = sheet_ready(&fake);
    fake.answer_writes(401, r#"{"ok":false,"error":"sign_in"}"#);
    fake.hold_writes();
    rt.click("new-channel-open");
    rt.frame(1.0 / 60.0);
    assert!(fake.wait_for_handled("/api/works", std::time::Duration::from_secs(10)));
    // Search is opened over the sheet before the 401 comes.
    rt.update(|st, _| crate::ui::search::open(st));
    rt.frame(1.0 / 60.0);
    let before = DONE.with(|n| n.get());
    fake.release_writes();
    until_landed(&mut rt, before);
    assert!(
        read(&mut rt, |st| !st.signin.open),
        "no sign-in prompt over the covering screen"
    );
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Search(_))));
    let handled = |f: &Fake| {
        f.handled()
            .iter()
            .filter(|u| u.ends_with("/api/works"))
            .count()
    };
    assert_eq!(handled(&fake), 1, "nothing is sent again");
    // The sheet under it is not left sending, so Open works once it is on top again.
    rt.update(|st, _| crate::ui::back(st));
    rt.frame(1.0 / 60.0);
    assert!(read(
        &mut rt,
        |st| matches!(st.top(), Screen::NewChannel(s) if !s.busy)
    ));
}

#[test]
fn two_unanswered_sends_keep_the_name_first_sent_for_the_channel_a_read_back_finds() {
    let fake = Arc::new(Fake::console());
    fake.lose_writes(false);
    fake.fail_reads("/api/works/fiber-cutover/shelf", Some(404));
    let mut rt = sheet_ready(&fake);
    click(&mut rt, "new-channel-open");
    on_the_sheet(&mut rt);
    // Only the capitals change, so it is the same channel; again no answer, and none found.
    type_in(&mut rt, "FIBER CUTOVER", "Again.");
    click(&mut rt, "new-channel-open");
    on_the_sheet(&mut rt);
    assert!(
        shows(&rt, "Not sent: Yard did not answer"),
        "{:?}",
        texts(&rt)
    );
    // Now the read-back finds it: the channel opens under the first name.
    fake.fail_reads("/api/works/fiber-cutover/shelf", None);
    fake.serve("/api/works/fiber-cutover/shelf", "{}");
    click(&mut rt, "new-channel-open");
    on_a_channel(&mut rt);
    let place = read(&mut rt, |st| match st.top() {
        Screen::Channel(c) => c.place.clone(),
        _ => unreachable!(),
    });
    assert_eq!(
        place,
        Place::Channel(
            Channel::Work("fiber-cutover".into()),
            "Fiber cutover".into()
        )
    );
}

#[test]
fn an_answer_for_a_closed_sheet_does_not_touch_the_screen_on_top() {
    let fake = Arc::new(Fake::console());
    let mut rt = sheet_ready(&fake);
    fake.hold_writes();
    rt.click("new-channel-open");
    until(&mut rt, |_| {
        fake.written()
            .iter()
            .any(|(_, u, _)| u.ends_with("/api/works"))
    });
    // Back out of the sheet, and open a second one with a draft.
    rt.click("back");
    rt.frame(1.0 / 60.0);
    rt.update(|st, _| open(st));
    rt.frame(1.0 / 60.0);
    type_in(&mut rt, "Second", "Draft.");
    let depth = read(&mut rt, State::depth);
    let before = DONE.with(|n| n.get());
    fake.release_writes();
    until_landed(&mut rt, before);
    assert_eq!(read(&mut rt, State::depth), depth);
    assert!(
        read(
            &mut rt,
            |st| matches!(st.top(), Screen::NewChannel(s) if s.name.text == "Second" && !s.busy)
        ),
        "the second form keeps its draft"
    );
}

/// t-1255: a field's edit hook gives nothing, and does not panic, with no sheet open; it
/// never picks from a sheet that is not there.
#[test]
fn the_field_hook_is_none_with_no_sheet_open() {
    fn never(_: &mut NewChannel) -> &mut TextEdit {
        unreachable!("there is no sheet to pick from")
    }
    let mut rt = crate::ui_tests::home_ready(crate::ui_tests::PHONE);
    assert!(field_edit(&mut rt.state, never).is_none());
}
