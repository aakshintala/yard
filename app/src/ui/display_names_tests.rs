//! Roles typed and picked by display name in the reply box and the new-thread box, and the id
//! the role's sheet keeps under its name (app.md, Role names).

use std::sync::Arc;

use rune::{Key, Runtime};
use serde_json::{Value, json};

use super::thread::tests::opened;
use super::{State, rich, thread};
use crate::client::Method;
use crate::fixtures::Fake;
use crate::ui_tests::{MAC, PHONE, has, press, rect, texts, until};

/// The console's nav with a role `night` shown as "Night", and `design` as "Night Owl".
fn named() -> Arc<Fake> {
    let fake = Arc::new(Fake::console());
    let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
    nav["roles"]["night"] = json!({"mark": {"glyph": "key", "colour": "green"}, "picture": null});
    nav["roles"]["night"]["name"] = json!("Night");
    nav["roles"]["design"]["name"] = json!("Night Owl");
    fake.serve("/api/nav", nav.to_string());
    fake
}

fn reply(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = opened(fake, size, 10);
    crate::ui_tests::tap(&mut rt, "reply");
    rt.frame(1.0 / 60.0);
    rt
}

fn type_in(rt: &mut Runtime<State>, words: &str) {
    for c in words.chars() {
        press(rt, Key::Text(c.to_string()));
    }
}

fn draft(rt: &mut Runtime<State>) -> String {
    thread::draft(&mut rt.state, 10).text.clone()
}

/// The text and tags of the replies written.
fn sent(rt: &mut Runtime<State>, fake: &Fake) -> Vec<(String, Value)> {
    let replies = || -> Vec<(Method, String, Vec<u8>)> {
        fake.written()
            .into_iter()
            .filter(|(_, url, _)| url.ends_with("/api/topics/10/reply"))
            .collect()
    };
    until(rt, |_| !replies().is_empty());
    replies()
        .into_iter()
        .map(|(_, _, body)| {
            let body: Value = serde_json::from_slice(&body).unwrap();
            (
                body["text"].as_str().unwrap().to_owned(),
                body["tags"].clone(),
            )
        })
        .collect()
}

#[test]
fn the_reply_list_finds_a_role_by_its_name_or_its_id() {
    for typed in ["@Night o", "@des"] {
        let fake = named();
        let mut rt = reply(&fake, PHONE);
        type_in(&mut rt, typed);
        assert!(has(&rt, "reply-choice-design"), "{typed}");
        assert!(texts(&rt).contains(&"Night Owl".to_owned()), "{typed}");
        crate::ui_tests::tap(&mut rt, "reply-choice-design");
        assert_eq!(draft(&mut rt), "@Night Owl ", "{typed}");
    }
}

#[test]
fn the_plain_reply_box_keeps_the_name_and_sends_the_id() {
    for (typed, body, tags) in [
        ("@Night Owl go", "@design go", json!(["design"])),
        ("@night owl, go", "@design, go", json!(["design"])),
        ("@Night, go", "@night, go", json!(["night"])),
        ("@design go", "@design go", json!(["design"])),
        ("a@Night Owl", "a@Night Owl", json!([])),
        ("`@Night Owl`", "`@Night Owl`", json!([])),
    ] {
        let fake = named();
        let mut rt = reply(&fake, PHONE);
        type_in(&mut rt, typed);
        assert_eq!(draft(&mut rt), typed);
        crate::ui_tests::tap(&mut rt, "send");
        let sent = sent(&mut rt, &fake);
        assert_eq!((sent[0].0.as_str(), &sent[0].1), (body, &tags), "{typed}");
    }
}

#[test]
fn punctuation_settles_a_name_in_the_plain_reply_box() {
    let fake = named();
    let mut rt = reply(&fake, PHONE);
    type_in(&mut rt, "@Night");
    assert!(has(&rt, "reply-panel"), "still waiting for Night Owl");
    type_in(&mut rt, ",");
    assert!(!has(&rt, "reply-panel"));
    crate::ui_tests::tap(&mut rt, "send");
    let sent = sent(&mut rt, &fake);
    assert_eq!(
        (sent[0].0.as_str(), &sent[0].1),
        ("@night,", &json!(["night"]))
    );
}

#[test]
fn a_picked_name_is_followed_and_a_pasted_copy_of_it_tags_nobody() {
    let paste = |rt: &mut Runtime<State>, at: usize, words: &str| {
        let edit = thread::draft(&mut rt.state, 10);
        edit.set_selection(at, at);
        edit.insert(words);
        rt.update(|st, _| thread::mention::pasted(st, 10));
        rt.frame(1.0 / 60.0);
    };
    let delete = |rt: &mut Runtime<State>, from: usize, to: usize| {
        thread::draft(&mut rt.state, 10).set_selection(from, to);
        press(rt, Key::Backspace);
    };
    for (pasted_at, deleted, left, tags) in [
        // The picked one goes, and the pasted one is left.
        (11, (0, 11), "@Night Owl", json!([])),
        // The pasted one goes, after and before the picked one.
        (11, (11, 21), "@Night Owl ", json!(["design"])),
        (0, (0, 11), "@Night Owl ", json!(["design"])),
    ] {
        let fake = named();
        let mut rt = reply(&fake, PHONE);
        type_in(&mut rt, "@des");
        crate::ui_tests::tap(&mut rt, "reply-choice-design");
        let words = if pasted_at == 0 {
            "@Night Owl "
        } else {
            "@Night Owl"
        };
        paste(&mut rt, pasted_at, words);
        delete(&mut rt, deleted.0, deleted.1);
        assert_eq!(draft(&mut rt), left);
        crate::ui_tests::tap(&mut rt, "send");
        let sent = sent(&mut rt, &fake);
        assert_eq!(
            sent[0].1, tags,
            "pasted at {pasted_at}, deleted {deleted:?}"
        );
    }
}

#[test]
fn a_name_in_an_active_code_mark_is_no_pill_in_the_macs_reply_box() {
    // At punctuation, while still waiting at the send, and with a longer name that ends.
    for typed in ["@Night, go", "@Night", "@Night Owl go", "@night go"] {
        let fake = named();
        let mut rt = reply(&fake, MAC);
        crate::ui_tests::tap(&mut rt, "reply-fmt-code");
        type_in(&mut rt, typed);
        crate::ui_tests::tap(&mut rt, "send");
        let sent = sent(&mut rt, &fake);
        assert_eq!(
            (sent[0].0.as_str(), &sent[0].1),
            (format!("`{typed}`").as_str(), &json!([])),
            "{typed}"
        );
    }
}

#[test]
fn a_role_picked_in_the_plain_reply_box_is_tagged_after_the_thread_is_left() {
    let fake = named();
    let mut rt = reply(&fake, PHONE);
    type_in(&mut rt, "@des");
    crate::ui_tests::tap(&mut rt, "reply-choice-design");
    type_in(&mut rt, "go");
    rt.update(|st, _| crate::ui::back(st));
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    let origin = rt.state.kept().unwrap();
    rt.update(|st, _| thread::open(st, origin, 10, String::new()));
    until(
        &mut rt,
        |st| matches!(st.top(), super::Screen::Thread(t) if !matches!(t.read, thread::Read::Loading)),
    );
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    crate::ui_tests::tap(&mut rt, "send");
    let sent = sent(&mut rt, &fake);
    assert_eq!(sent[0].0, "@design go");
    assert_eq!(sent[0].1, json!(["design"]));
}

#[test]
fn the_macs_reply_box_waits_for_the_longest_name() {
    for (typed, text, body, tags) in [
        ("@Night Owl go", "@Night Owl go", "@design go", ["design"]),
        (
            "@NIGHT OWL, go",
            "@Night Owl, go",
            "@design, go",
            ["design"],
        ),
        ("@Night ok", "@Night ok", "@night ok", ["night"]),
        ("@night, go", "@Night, go", "@night, go", ["night"]),
        // Sent while the list still waits for a longer name.
        ("@Night", "@Night", "@night", ["night"]),
    ] {
        let fake = named();
        let mut rt = reply(&fake, MAC);
        type_in(&mut rt, typed);
        if typed == "@Night" {
            assert!(
                rich::tags(thread::draft(&mut rt.state, 10)).is_empty(),
                "still waiting"
            );
            assert!(has(&rt, "reply-panel"));
            // Return would pick the marked row: the button sends.
            crate::ui_tests::tap(&mut rt, "send");
        } else {
            assert_eq!(draft(&mut rt), text, "{typed}");
            press(&mut rt, Key::Enter);
        }
        let sent = sent(&mut rt, &fake);
        assert_eq!(sent[0].0, body, "{typed}");
        assert_eq!(sent[0].1, json!(tags), "{typed}");
    }
}

#[test]
fn a_hyphen_or_an_underscore_after_a_name_is_punctuation_in_the_reply_box() {
    for (size, typed) in [
        (PHONE, "@Night Owl- go"),
        (PHONE, "@Night Owl_ go"),
        (MAC, "@Night Owl- go"),
        (MAC, "@Night Owl_ go"),
    ] {
        let fake = named();
        let mut rt = reply(&fake, size);
        type_in(&mut rt, typed);
        crate::ui_tests::tap(&mut rt, "send");
        let sent = sent(&mut rt, &fake);
        // The text goes as markdown, which escapes an underscore in the Mac's box.
        let body = typed.replace("Night Owl", "design");
        assert_eq!(sent[0].0.replace('\\', ""), body, "{typed}");
        assert_eq!(sent[0].1, json!(["design"]), "{typed}");
    }
}

#[test]
fn a_name_settled_by_a_send_is_still_tagged_on_a_retry_after_a_restart() {
    for (size, which) in [(PHONE, "phone"), (MAC, "mac")] {
        let dir =
            std::env::temp_dir().join(format!("yard-names-retry-{which}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("prefs.json");
        let open = |fake: &Arc<Fake>| {
            let mut prefs = rune::prefs::Prefs::at(&file);
            prefs.set("origin", crate::ui_tests::KEPT).unwrap();
            let mut rt = crate::ui_tests::runtime(fake, prefs, size);
            rt.update(|st, _| super::home::refresh(st));
            until(&mut rt, |st| super::home::nav_now(st).is_some());
            let origin = crate::ui_tests::KEPT.to_owned();
            rt.update(move |st, _| thread::open(st, origin, 10, String::new()));
            until(&mut rt, |st| {
                matches!(st.top(), super::Screen::Thread(t)
                    if !matches!(t.read, thread::Read::Loading) && t.idle())
            });
            rt.frame(1.0 / 60.0);
            rt
        };
        // No answer comes, and the app is left while the name still waits for a longer one.
        let fake = named();
        fake.lose_writes(false);
        let mut rt = open(&fake);
        crate::ui_tests::tap(&mut rt, "reply");
        rt.frame(1.0 / 60.0);
        type_in(&mut rt, "@Night");
        crate::ui_tests::tap(&mut rt, "send");
        drop(rt);
        assert!(fake.wait_for_writes(1, std::time::Duration::from_secs(30)));
        // The read back says the post is missing, and Send goes again.
        let fake = named();
        let mut rt = open(&fake);
        until(
            &mut rt,
            |st| matches!(st.top(), super::Screen::Thread(t) if t.idle() && !t.checking()),
        );
        rt.frame(1.0 / 60.0);
        crate::ui_tests::tap(&mut rt, "send");
        let sent = sent(&mut rt, &fake);
        assert_eq!(sent[0].1, json!(["night"]), "{which}");
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[test]
fn a_roles_sheet_keeps_its_id_under_its_name() {
    let fake = Arc::new(Fake::console());
    let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
    nav["roles"]["flywheel"]["name"] = json!("Lantern");
    fake.serve("/api/nav", nav.to_string());
    let mut rt =
        crate::ui_tests::runtime(&fake, crate::ui_tests::kept(crate::ui_tests::KEPT), PHONE);
    rt.update(|st, _| super::home::refresh(st));
    until(&mut rt, |st| super::home::nav_now(st).is_some());
    rt.update(|st, _| super::sheet::open(st, "flywheel"));
    until(&mut rt, super::sheet::settled);
    rt.frame(1.0);
    let seen = texts(&rt);
    assert!(seen.contains(&"Lantern".to_owned()), "{seen:?}");
    let [_, y, _, h] = rect(&rt, "sheet-id");
    assert!(h > 0.0 && y > 0.0);
    crate::ui_tests::compare(&mut rt, "sheet-named-phone");
}

#[test]
fn a_direct_row_reads_with_the_display_name() {
    let fake = named();
    let mut rt =
        crate::ui_tests::runtime(&fake, crate::ui_tests::kept(crate::ui_tests::KEPT), PHONE);
    rt.update(|st, _| super::home::refresh(st));
    until(&mut rt, |st| super::home::nav_now(st).is_some());
    rt.frame(1.0);
    let seen = texts(&rt);
    assert!(seen.contains(&"Night Owl".to_owned()), "{seen:?}");
    assert!(!seen.contains(&"Design".to_owned()), "{seen:?}");
    crate::ui_tests::compare(&mut rt, "home-named-phone");
}

#[test]
fn the_reply_list_is_drawn_with_names() {
    let fake = named();
    let mut rt = reply(&fake, PHONE);
    type_in(&mut rt, "@");
    rt.frame(1.0);
    crate::ui_tests::compare(&mut rt, "reply-named-phone");
}

#[test]
fn a_word_of_a_name_names_its_role_on_both_boxes() {
    for (size, typed, body, tags) in [
        (PHONE, "@owl go", "@design go", json!(["design"])),
        (PHONE, "@OWL, go", "@design, go", json!(["design"])),
        (PHONE, "@Owlet go", "@Owlet go", json!([])),
        (MAC, "@owl go", "@design go", json!(["design"])),
        (MAC, "@OWL, go", "@design, go", json!(["design"])),
        (MAC, "@Owlet go", "@Owlet go", json!([])),
    ] {
        let fake = named();
        let mut rt = reply(&fake, size);
        type_in(&mut rt, typed);
        crate::ui_tests::tap(&mut rt, "send");
        let sent = sent(&mut rt, &fake);
        assert_eq!((sent[0].0.as_str(), &sent[0].1), (body, &tags), "{typed}");
    }
}

#[test]
fn the_list_finds_a_role_by_a_later_word_but_not_by_letters_inside_one() {
    let fake = named();
    let mut rt = reply(&fake, PHONE);
    type_in(&mut rt, "@owl");
    assert!(has(&rt, "reply-choice-design"));
    crate::ui_tests::compare(&mut rt, "reply-word-phone");
    crate::ui_tests::tap(&mut rt, "reply-choice-design");
    assert_eq!(draft(&mut rt), "@Night Owl ");

    let fake = named();
    let mut rt = reply(&fake, PHONE);
    type_in(&mut rt, "@wl");
    assert!(!has(&rt, "reply-choice-design"));
}

/// The console's nav, as `edit` leaves it.
fn nav_with(edit: impl FnOnce(&mut Value)) -> Arc<Fake> {
    let fake = Arc::new(Fake::console());
    let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
    edit(&mut nav);
    fake.serve("/api/nav", nav.to_string());
    fake
}

/// Roles `night` as "Night", `design` as "Chief Night Owl" and `keeper` as "Keeper Owl": "owl"
/// is a word of two of them, "night" a full name and a word, "chief" a word of one.
fn shared() -> Arc<Fake> {
    nav_with(|nav| {
        for (id, name) in [("night", "Night"), ("keeper", "Keeper Owl")] {
            nav["roles"][id] = nav["roles"]["design"].clone();
            nav["roles"][id]["name"] = json!(name);
        }
        nav["roles"]["design"]["name"] = json!("Chief Night Owl");
    })
}

/// Role `design` as "Chief Night Owl", and a role whose id is `owl`, with no display name.
fn owl_id() -> Arc<Fake> {
    nav_with(|nav| {
        nav["roles"]["owl"] = nav["roles"]["design"].clone();
        nav["roles"]["design"]["name"] = json!("Chief Night Owl");
        nav["roles"]["owl"].as_object_mut().unwrap().remove("name");
    })
}

#[test]
fn a_shared_word_names_nobody_and_both_roles_are_listed_on_both_boxes() {
    for size in [PHONE, MAC] {
        let fake = shared();
        let mut rt = reply(&fake, size);
        type_in(&mut rt, "@owl");
        assert!(has(&rt, "reply-choice-design"), "{size:?}");
        assert!(has(&rt, "reply-choice-keeper"), "{size:?}");
        type_in(&mut rt, " go");
        crate::ui_tests::tap(&mut rt, "send");
        let sent = sent(&mut rt, &fake);
        assert_eq!(
            (sent[0].0.as_str(), &sent[0].1),
            ("@owl go", &json!([])),
            "{size:?}"
        );
    }
}

#[test]
fn a_word_names_its_role_and_the_post_carries_the_id_on_both_boxes() {
    for (size, typed, body) in [
        (PHONE, "@chief go", "@design go"),
        (MAC, "@CHIEF go", "@design go"),
    ] {
        let fake = shared();
        let mut rt = reply(&fake, size);
        type_in(&mut rt, typed);
        crate::ui_tests::tap(&mut rt, "send");
        let sent = sent(&mut rt, &fake);
        assert_eq!(
            (sent[0].0.as_str(), &sent[0].1),
            (body, &json!(["design"])),
            "{typed}"
        );
    }
}

#[test]
fn a_full_name_wins_over_a_longer_run_on_both_boxes() {
    for size in [PHONE, MAC] {
        let fake = shared();
        let mut rt = reply(&fake, size);
        type_in(&mut rt, "@Night Owl go");
        crate::ui_tests::tap(&mut rt, "send");
        let sent = sent(&mut rt, &fake);
        assert_eq!(
            (sent[0].0.as_str(), &sent[0].1),
            ("@night Owl go", &json!(["night"])),
            "{size:?}"
        );
    }
}

#[test]
fn an_id_beats_another_roles_word_on_both_boxes() {
    for size in [PHONE, MAC] {
        let fake = owl_id();
        let mut rt = reply(&fake, size);
        type_in(&mut rt, "@owl go");
        crate::ui_tests::tap(&mut rt, "send");
        let sent = sent(&mut rt, &fake);
        assert_eq!(
            (sent[0].0.as_str(), &sent[0].1),
            ("@owl go", &json!(["owl"])),
            "{size:?}"
        );
    }
}

#[test]
fn a_name_settled_as_a_word_keeps_its_tag_before_a_hyphen_or_an_underscore() {
    for (typed, body) in [("@owl-go", "@design-go"), ("@owl_go", "@design_go")] {
        let fake = named();
        let mut rt = reply(&fake, PHONE);
        type_in(&mut rt, typed);
        crate::ui_tests::tap(&mut rt, "send");
        let sent = sent(&mut rt, &fake);
        assert_eq!(
            (sent[0].0.as_str(), &sent[0].1),
            (body, &json!(["design"])),
            "{typed}"
        );
    }
}
