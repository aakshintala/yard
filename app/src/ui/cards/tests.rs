//! The tests of the cards: what a question's card and a form card show and send, pressed and
//! read through a thread. Edit it when what a card does or draws changes.

use std::sync::Arc;

use rune::{Key, Runtime};
use serde_json::{Value, json};

use super::super::home;
use super::super::thread::{Read, Thread, open};
use super::*;
use crate::fixtures::Fake;
use crate::fixtures::thread::THREADS;
use crate::ui_tests::{
    KEPT, MAC, PHONE, colours, compare, has, home_settled, kept, press, read, rect, runtime, texts,
    until,
};

#[cfg(target_os = "linux")]
#[test]
fn a_refused_question_card_link_shows_a_notice() {
    let fake = Arc::new(Fake::console());
    serve(&fake, 10, |thread| {
        post(thread, 18)["question"]["context"] = json!(["[Card link](javascript:bad)"]);
    });
    let mut rt = opened(&fake, TALL, 10);
    assert_eq!(
        rt.accessibility_action_by_role("link", "Card link", rune::rune_a11y::Action::Click, None),
        Ok(true)
    );
    rt.frame(1.0 / 60.0);
    assert_eq!(
        read(&mut rt, |st| st.notice.as_ref().map(|n| n.0.clone())).as_deref(),
        Some("Couldn't open the link.")
    );
}

/// Tall enough that a thread's last posts and the reply box are all in sight.
const TALL: (f32, f32) = (390.0, 2400.0);

/// Thread `id` from the console's fixture, changed by `change`, served in its place.
fn serve(fake: &Fake, id: u64, change: impl FnOnce(&mut Value)) {
    let body = THREADS.iter().find(|(t, _)| *t == id).unwrap().1;
    let mut thread: Value = serde_json::from_str(body).unwrap();
    change(&mut thread);
    fake.serve(&format!("/api/topics/{id}"), thread.to_string());
}

fn post(thread: &mut Value, id: u64) -> &mut Value {
    thread["posts"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|p| p["id"] == id)
        .unwrap()
}

fn shown(st: &State) -> Option<&Thread> {
    match st.top() {
        Screen::Thread(t) => Some(t),
        _ => None,
    }
}

/// The answers kept for topic 10 after a lost reply.
fn kept_answers(st: &State) -> Option<Vec<(u64, Submitted)>> {
    crate::prefs::get(&st.prefs, &crate::ui::thread::unsure_answers_key(KEPT, 10))
}

/// Nothing is out for the thread: its read, a card's answer, nor its Send. An option picked
/// on a question goes out through the thread's Send (`t.sending`), not `cards.sending`.
fn settled(st: &State) -> bool {
    shown(st).is_some_and(|t| {
        !matches!(t.read, Read::Loading) && t.idle() && !t.cards.sending && !t.sending
    })
}

fn opened(fake: &Arc<Fake>, size: (f32, f32), id: u64) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(move |st, _| open(st, KEPT.into(), id, "Opened".into()));
    until(&mut rt, settled);
    rt
}

fn click(rt: &mut Runtime<State>, key: &str) {
    assert!(has(rt, key), "no {key}");
    crate::ui_tests::click(rt, key);
    until(rt, settled);
}

/// Frames until the card's height stops moving: a growing note animates it.
fn still(rt: &mut Runtime<State>) {
    for _ in 0..120 {
        if !rt.frame(1.0 / 60.0) && rt.wake_deadline().is_none() {
            break;
        }
    }
}

fn typed(rt: &mut Runtime<State>, key: &str, words: &str) {
    click(rt, key);
    for c in words.chars() {
        press(rt, Key::Text(c.to_string()));
    }
}

/// The bodies sent to the address ending `tail`.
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

#[test]
fn a_picked_option_is_sent_by_the_cards_own_send_answer_not_the_composers_send() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, TALL, 10);
    click(&mut rt, "pick-18-B");
    assert!(
        has(&rt, "send-answer-18"),
        "the card draws its own Send answer"
    );
    click(&mut rt, "send");
    assert!(sent(&fake, "/api/questions/18/answer").is_empty());
}

/// With an option picked, the box's Send sends the draft as a plain reply and never the
/// answer; the card's own Send answer sends the option with the card's note, and leaves
/// the box's draft where it is.
fn only_the_cards_send_answer_answers(size: (f32, f32)) {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, size, 10);
    assert!(!has(&rt, "send-answer-18"), "no Send answer before a pick");
    click(&mut rt, "pick-18-B");
    assert!(
        has(&rt, "send-answer-18"),
        "the card draws its own Send answer"
    );
    let card = rect(&rt, "question-18");
    let go = rect(&rt, "send-answer-18");
    assert!(
        go[1] + go[3] <= card[1] + card[3],
        "in the card: {card:?} {go:?}"
    );
    let send = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("send"));
    assert!(
        send.is_none_or(|e| e.disabled),
        "the box offers no Send for a pick alone"
    );
    typed(&mut rt, "reply", "Thinking");
    click(&mut rt, "send");
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| !t.sending && t.draft.text.is_empty())
    });
    assert!(sent(&fake, "/api/questions/18/answer").is_empty());
    assert_eq!(
        sent(&fake, "/api/topics/10/reply").len(),
        1,
        "a plain reply"
    );
    assert_eq!(
        read(&mut rt, |st| shown(st).unwrap().cards.pick.clone()),
        Some((18, "B".into())),
        "the pick stays for its card's Send answer"
    );
    typed(&mut rt, "reply", "Still thinking");
    click(&mut rt, "add-note-18");
    typed(&mut rt, "note-18", "Only for approvals");
    click(&mut rt, "send-answer-18");
    assert_eq!(
        sent(&fake, "/api/questions/18/answer"),
        [json!({"option": "B", "text": "Only for approvals"})]
    );
    assert_eq!(sent(&fake, "/api/topics/10/reply").len(), 1);
    let draft = read(&mut rt, |st| shown(st).unwrap().draft.text.clone());
    assert_eq!(draft, "Still thinking", "the box's draft is not the note");
}

#[test]
fn on_iphone_only_the_cards_send_answer_answers_and_the_boxs_send_replies() {
    only_the_cards_send_answer_answers(PHONE);
}

#[test]
fn on_the_mac_only_the_cards_send_answer_answers_and_the_boxs_send_replies() {
    only_the_cards_send_answer_answers((MAC.0, 2400.0));
}

/// t-3351: two open questions of one thread are two cards, each with its own controls, and one's
/// answer or closing note names that one alone.
#[test]
fn each_open_question_of_a_thread_is_answered_or_closed_by_its_own_card() {
    for size in [TALL, (MAC.0, 2400.0)] {
        let fake = Arc::new(Fake::console());
        serve(&fake, 10, |thread| {
            let mut other = post(thread, 18).clone();
            other["id"] = 900.into();
            thread["posts"].as_array_mut().unwrap().push(other);
            // As the console gives a question another waits after: text to an older app.
            let earlier = post(thread, 18);
            earlier["open_question"] =
                json!({"text": earlier["text"], "question": earlier["question"]});
            earlier["question"] = Value::Null;
            earlier["text"] = "Update Yard to answer it here.".into();
        });
        let mut rt = opened(&fake, size, 10);
        assert!(has(&rt, "pick-18-A") && has(&rt, "pick-900-A"));
        assert!(!shows(&rt, "Update Yard to answer it here."));
        // The earlier one, though another was asked since.
        click(&mut rt, "pick-18-B");
        assert!(has(&rt, "send-answer-18") && !has(&rt, "send-answer-900"));
        click(&mut rt, "send-answer-18");
        assert_eq!(
            sent(&fake, "/api/questions/18/answer"),
            [json!({"option": "B"})]
        );
        assert!(sent(&fake, "/api/questions/900/answer").is_empty());
        click(&mut rt, "add-note-900");
        typed(&mut rt, "note-900", "Neither");
        click(&mut rt, "close-note-900");
        assert_eq!(
            sent(&fake, "/api/questions/900/close"),
            [json!({"text": "Neither"})]
        );
        assert!(sent(&fake, "/api/questions/18/close").is_empty());
    }
}

#[test]
fn a_question_to_the_owner_answers_with_the_option_picked_and_the_cards_note() {
    let fake = Arc::new(Fake::console());
    let rt = opened(&fake, PHONE, 10);
    assert!(has(&rt, "question-18") && has(&rt, "pick-18-A") && has(&rt, "option-18-B"));
    assert!(shows(&rt, "Design asks you") && shows(&rt, "Recommended"));
    assert!(!shows(&rt, "recommends this."));
    let mut rt = opened(&fake, TALL, 10);
    click(&mut rt, "pick-18-B");
    assert_eq!(
        read(&mut rt, |st| shown(st).unwrap().cards.pick.clone()),
        Some((18, "B".into()))
    );
    // Add a note and Send answer sit at the card's foot, under the choices, inside it. Add
    // a note opens the card's own note under the choices, focused, and goes; what it holds
    // goes with the answer as its note.
    let (picks, note) = (rect(&rt, "pick-18-B"), rect(&rt, "add-note-18"));
    assert!(note[1] >= picks[1] + picks[3], "{picks:?} {note:?}");
    let (card, go) = (rect(&rt, "question-18"), rect(&rt, "send-answer-18"));
    assert!(go[1] >= picks[1] + picks[3], "{picks:?} {go:?}");
    assert!(
        go[1] + go[3] <= card[1] + card[3],
        "in the card: {card:?} {go:?}"
    );
    click(&mut rt, "add-note-18");
    assert!(!has(&rt, "add-note-18"), "once open, Add a note is gone");
    let (picks, card, field) = (
        rect(&rt, "pick-18-B"),
        rect(&rt, "question-18"),
        rect(&rt, "note-18"),
    );
    assert!(field[1] >= picks[1] + picks[3], "{picks:?} {field:?}");
    assert!(
        field[1] + field[3] <= card[1] + card[3],
        "in the card: {card:?} {field:?}"
    );
    compare(&mut rt, "card-question-picked");
    typed(&mut rt, "note-18", "Only for approvals");
    click(&mut rt, "send-answer-18");
    assert_eq!(
        sent(&fake, "/api/questions/18/answer"),
        [json!({"option": "B", "text": "Only for approvals"})]
    );
    // Taken: the pick is gone, and no plain reply went with it.
    assert_eq!(
        read(&mut rt, |st| shown(st).unwrap().cards.pick.clone()),
        None
    );
    assert!(sent(&fake, "/api/topics/10/reply").is_empty());
}

#[test]
fn a_cleared_note_stays_open_and_sends_no_note() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, TALL, 10);
    click(&mut rt, "pick-18-B");
    click(&mut rt, "add-note-18");
    typed(&mut rt, "note-18", "x");
    rt.update(|st, _| {
        if let Some(c) = cards(st, 10) {
            c.notes.insert(18, TextEdit::default());
        }
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "note-18") && !has(&rt, "add-note-18"));
    click(&mut rt, "send-answer-18");
    assert_eq!(
        sent(&fake, "/api/questions/18/answer"),
        [json!({"option": "B"})]
    );
}

#[test]
fn a_note_not_sent_is_kept_after_leaving_the_thread_and_goes_once_the_card_is_answered() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, TALL, 10);
    click(&mut rt, "add-note-18");
    typed(&mut rt, "note-18", "Only for approvals");
    assert!(read(&mut rt, |st| {
        crate::prefs::get::<Vec<(u64, String)>>(&st.prefs, &notes_kept())
            == Some(vec![(18, "Only for approvals".into())])
    }));
    rt.update(|st, _| crate::ui::back(st));
    rt.update(|st, _| open(st, KEPT.into(), 10, "Again".into()));
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| !t.reading && t.idle())
    });
    assert_eq!(
        read(&mut rt, |st| shown(st).unwrap().cards.note(18)),
        "Only for approvals"
    );
    assert!(has(&rt, "note-18") && !has(&rt, "add-note-18"));
    // Another client answers it: the next read clears the note and its kept copy.
    fake.serve("/api/topics/10", edited(10, answered_elsewhere));
    rt.update(|st, _| refresh(st, 10));
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| !t.reading && t.cards.notes.is_empty())
    });
    assert!(read(&mut rt, |st| !st.prefs.contains(&notes_kept())));
}

fn notes_kept() -> String {
    format!("card-notes:thread:{KEPT}:10")
}

#[test]
fn a_long_note_grows_to_five_lines_then_scrolls() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, TALL, 10);
    click(&mut rt, "add-note-18");
    typed(&mut rt, "note-18", "one");
    let one = rect(&rt, "note-18")[3];
    for n in 2..=5 {
        press(&mut rt, Key::Enter);
        for c in format!("l{n}").chars() {
            press(&mut rt, Key::Text(c.to_string()));
        }
    }
    still(&mut rt);
    let five = rect(&rt, "note-18")[3];
    assert!(five > one, "grows with its lines: {one} {five}");
    for n in 6..=9 {
        press(&mut rt, Key::Enter);
        for c in format!("l{n}").chars() {
            press(&mut rt, Key::Text(c.to_string()));
        }
    }
    still(&mut rt);
    assert_eq!(
        read(&mut rt, |st| shown(st)
            .unwrap()
            .cards
            .note(18)
            .lines()
            .count()),
        9,
        "every line is kept, none clipped"
    );
    assert_eq!(
        rect(&rt, "note-18")[3],
        five,
        "past five lines it scrolls, not grows"
    );
    // The field's own viewport holds the last line, with the caret in it, and the text
    // above is scrolled out of sight, not cut off.
    let inside = |key: &str| {
        rt.elements()
            .into_iter()
            .find(|e| {
                !e.exiting
                    && e.key.as_deref() == Some(key)
                    && e.path.contains("question-18")
                    && e.path.contains("note-18")
            })
            .unwrap_or_else(|| panic!("no {key} in the note"))
    };
    let (view, input) = (inside("scroll"), inside("input"));
    let caret = input.caret.expect("the note's caret");
    assert!(
        caret[1] >= view.rect[1] - 0.5 && caret[1] + caret[3] <= view.rect[1] + view.rect[3] + 0.5,
        "the caret is in view: {caret:?} in {:?}",
        view.rect
    );
    assert!(
        input.rect[3] > view.rect[3] + 20.0 && input.rect[1] < view.rect[1] - 20.0,
        "the text is longer than its viewport and scrolled to the end: {:?} in {:?}",
        input.rect,
        view.rect
    );
}

#[test]
fn add_a_note_opens_a_focused_field_on_the_card() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, TALL, 10);
    click(&mut rt, "pick-18-B");
    click(&mut rt, "add-note-18");
    let focused = rt
        .elements()
        .into_iter()
        .find(|e| e.focused)
        .map(|e| e.path);
    assert!(
        focused
            .as_ref()
            .is_some_and(|p| p.contains("/note-18/") && p.ends_with("/input")),
        "focus is not on the note field: {focused:?}"
    );
}

#[test]
fn a_card_shown_beside_home_opens_a_focused_note_field_and_sends_the_note() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, (1200.0, 1400.0), 10);
    assert!(
        has(&rt, "rail") && has(&rt, "home"),
        "the card is not on Home"
    );
    click(&mut rt, "pick-18-B");
    click(&mut rt, "add-note-18");
    assert!(has(&rt, "note-18") && !has(&rt, "add-note-18"));
    let focused = rt
        .elements()
        .into_iter()
        .find(|e| e.focused)
        .map(|e| e.path);
    assert!(
        focused
            .as_ref()
            .is_some_and(|p| p.contains("/note-18/") && p.ends_with("/input")),
        "focus is not on the note field: {focused:?}"
    );
    typed(&mut rt, "note-18", "Only for approvals");
    click(&mut rt, "send-answer-18");
    let bodies = sent(&fake, "/api/questions/18/answer");
    assert_eq!(bodies.len(), 1);
    assert!(
        bodies[0].to_string().contains("Only for approvals"),
        "{:?}",
        bodies[0]
    );
}

#[test]
fn a_note_not_sent_is_there_when_the_app_opens_again_on_the_same_file() {
    let fake = Arc::new(Fake::console());
    let dir = std::env::temp_dir().join(format!("yard-app-note-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("prefs.json");
    let mut prefs = rune::prefs::Prefs::at(file.clone());
    prefs.set("origin", KEPT).unwrap();
    let mut first = runtime(&fake, prefs, TALL);
    first.update(|st, _| home::refresh(st));
    until(&mut first, home_settled);
    first.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
    until(&mut first, settled);
    click(&mut first, "add-note-18");
    typed(&mut first, "note-18", "Only for approvals");
    drop(first);
    // Another run, on the file the first one wrote.
    let mut second = runtime(&fake, rune::prefs::Prefs::at(file), TALL);
    second.update(|st, _| home::refresh(st));
    until(&mut second, home_settled);
    second.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
    until(&mut second, settled);
    assert!(has(&second, "note-18") && !has(&second, "add-note-18"));
    assert_eq!(
        read(&mut second, |st| shown(st).unwrap().cards.note(18)),
        "Only for approvals"
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_refused_answer_says_why_under_the_card() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(409, r#"{"error":"the question was answered"}"#);
    let mut rt = opened(&fake, TALL, 10);
    click(&mut rt, "pick-18-A");
    click(&mut rt, "send-answer-18");
    assert!(has(&rt, "card-error-18"));
}

#[test]
fn an_option_answers_files_remain_visible_when_folded_and_shown() {
    let fake = Arc::new(Fake::console());
    serve(&fake, 30, |t| {
        post(t, 35)["files"] = json!([
            {"id": 7, "name": "picture.png", "kind": "png", "size": 300, "width": 100, "height": 100, "removed": false, "missing": false},
            {"id": 8, "name": "plan.pdf", "kind": "pdf", "size": 300, "width": null, "height": null, "removed": false, "missing": false}
        ]);
    });
    let mut rt = opened(&fake, TALL, 30);
    assert!(
        read(
            &mut rt,
            |st| matches!(&shown(st).unwrap().read, Read::Ready(t) if t.posts.iter().any(|p| p.id == 35 && p.files.len() == 2))
        ),
        "both files were read on the answer"
    );
    let folded = (has(&rt, "file-7"), has(&rt, "file-8"));
    if folded == (true, true) {
        crate::ui_tests::tap(&mut rt, "file-8");
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.take_url_requests(), [format!("{KEPT}/files/8")]);
        crate::ui_tests::tap(&mut rt, "file-7");
        assert!(
            read(&mut rt, |st| matches!(st.top(), Screen::Image(_))),
            "the folded answer's image opens"
        );
        rt.update(|st, _| crate::ui::nav::back(st));
        until(&mut rt, settled);
    }
    click(&mut rt, "unfold-34");
    let shown = (has(&rt, "file-7"), has(&rt, "file-8"));
    assert_eq!(
        (folded, shown),
        ((true, true), (true, true)),
        "answer attachments must remain visible before and after Show"
    );
    crate::ui_tests::tap(&mut rt, "file-8");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.take_url_requests(), [format!("{KEPT}/files/8")]);
    crate::ui_tests::tap(&mut rt, "file-7");
    assert!(
        read(&mut rt, |st| matches!(st.top(), Screen::Image(_))),
        "the answer's image opens"
    );
}

#[test]
fn an_answered_question_folds_to_one_row_and_show_unfolds_it() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, TALL, 30);
    assert!(has(&rt, "question-34") && has(&rt, "chip-34") && has(&rt, "unfold-34"));
    assert!(shows(&rt, "A. Move now with 2 workers"));
    // The answer's own post is not drawn; its note shows under the row.
    assert!(!shows(&rt, "A, move now."));
    assert!(shows(&rt, "2 workers keep up with a normal day"));
    assert!(!has(&rt, "option-34-A"));
    compare(&mut rt, "card-question-folded");
    click(&mut rt, "unfold-34");
    assert!(has(&rt, "option-34-A") && has(&rt, "answered-34"));
    // The chosen option says who chose it, and is named nowhere else on the card.
    assert!(shows(&rt, "Switchyard's answer"));
    let named = |t: &&String| t.contains("Move now with 2 workers");
    assert_eq!(
        texts(&rt).iter().filter(named).count(),
        1,
        "the name is drawn once"
    );
    assert!(!has(&rt, "pick-34-A"));
    click(&mut rt, "unfold-34");
    assert!(!has(&rt, "option-34-A"));
}

#[test]
fn an_owner_option_answer_folded_into_its_card_shows_its_receipt_tick() {
    /// The labels of the elements whose key starts with `key` (other owner posts carry ticks).
    fn labels(rt: &Runtime<State>, key: &str) -> Vec<String> {
        crate::ui_tests::on_screen(rt)
            .into_iter()
            .filter(|e| e.key.as_deref().unwrap_or("").starts_with(key))
            .filter_map(|e| e.label)
            .collect()
    }
    /// The colours rendered on the tick: `bg=… ink=…`, as the kept drawings write them.
    fn tick_colours(rt: &mut Runtime<State>) -> String {
        let screen = rect(rt, "kit-root");
        let at = rect(rt, "tick-35");
        let (w, h, rgba) = rt
            .capture_subtree_pixels("kit-root")
            .expect("the screen renders with no window")
            .to_rgba()
            .expect("the render has pixels");
        colours(w, h, &rgba, w as f32 / screen[2], at)
    }
    // Stored, not yet picked up: grey, "Sent", and no plain Answered check beside it.
    let fake = Arc::new(Fake::console());
    serve(&fake, 30, |t| {
        let p = post(t, 35);
        p["sender"] = json!("owner");
        p["picked_up"] = json!([]);
        p["picked_up_by_all"] = json!(false);
    });
    let mut rt = opened(&fake, TALL, 30);
    assert!(has(&rt, "chip-34"), "the question is folded");
    assert!(
        has(&rt, "tick-35"),
        "the folded row carries the answer's receipt tick"
    );
    assert_eq!(labels(&rt, "tick-35"), ["Sent"]);
    assert!(
        !labels(&rt, "").contains(&"Answered".to_owned()),
        "the tick replaces the check"
    );
    let grey = tick_colours(&mut rt);

    // Picked up by every role: the tick says by whom and when.
    let fake = Arc::new(Fake::console());
    serve(&fake, 30, |t| {
        let p = post(t, 35);
        p["sender"] = json!("owner");
        p["picked_up"] = json!([{"role": "surveyor", "at": 1_796_209_810_000u64}]);
        p["picked_up_by_all"] = json!(true);
    });
    let mut rt = opened(&fake, TALL, 30);
    let own = labels(&rt, "tick-35").concat();
    // "Picked up by Surveyor, HH:MM": the role and the time, in the device's zone.
    let time_ok = |x: &String| {
        x.strip_prefix("Picked up by Surveyor, ").is_some_and(|t| {
            let b = t.as_bytes();
            b.len() == 5 && b[2] == b':' && [0, 1, 3, 4].iter().all(|&i| b[i].is_ascii_digit())
        })
    };
    assert!(time_ok(&own), "{own:?}");
    // Filled blue once every role has picked it up: not the grey of the stored tick.
    let blue = tick_colours(&mut rt);
    assert_ne!(blue, grey, "blue is not grey");
    assert!(!labels(&rt, "").contains(&"Answered".to_owned()));
}

#[test]
fn a_question_never_answered_in_a_closed_thread_is_read_only_and_says_not_answered() {
    let fake = Arc::new(Fake::console());
    serve(&fake, 10, |t| {
        t["state"] = json!("closed");
        t["owes"] = json!([]);
    });
    let rt = opened(&fake, TALL, 10);
    assert!(has(&rt, "question-18") && has(&rt, "not-answered-18"));
    assert!(!has(&rt, "pick-18-A"));
}

#[test]
fn a_withdrawn_question_shows_its_resolution_with_no_answer_controls() {
    let fake = Arc::new(Fake::console());
    serve(&fake, 10, |t| {
        t["state"] = json!("closed");
        t["owes"] = json!([]);
        t["resolution"] = json!("Withdrawn: t-9 closed: buttons removed");
    });
    let rt = opened(&fake, TALL, 10);
    assert!(
        has(&rt, "question-18") && has(&rt, "withdrawn-18"),
        "the card says so"
    );
    assert!(!has(&rt, "not-answered-18") && !has(&rt, "pick-18-A"));
    assert!(shows(&rt, "Withdrawn: t-9 closed: buttons removed"));
    assert!(!shows(&rt, "asks you"));
}

#[test]
fn a_withdrawn_form_card_shows_its_resolution_and_neither_fields_nor_buttons() {
    let fake = Arc::new(Fake::console());
    serve(&fake, 10, |t| {
        with_card(every_field())(t);
        t["state"] = json!("closed");
        t["owes"] = json!([]);
        t["resolution"] = json!("Withdrawn: t-9 closed: buttons removed");
    });
    let rt = opened(&fake, TALL, 10);
    assert!(has(&rt, "question-18") && has(&rt, "withdrawn-18"));
    assert!(shows(&rt, "Withdrawn: t-9 closed: buttons removed"));
    assert!(
        !has(&rt, "form-18")
            && !has(&rt, "button-18-go")
            && !has(&rt, "button-18-skip")
            && !has(&rt, "field-18-why"),
        "no form and no buttons under the resolution line"
    );
}

/// One field of each kind, as console-cards.md version 1 draws them.
fn every_field() -> Value {
    json!({
        "v": 1,
        "fields": [
            {"type": "note", "text": "Pick a window for the restart."},
            {"key": "why", "type": "text", "label": "Anything to keep running", "lines": "many"},
            {"key": "hours", "type": "number", "label": "Hours", "min": 1, "max": 8, "step": 1},
            {"key": "lanes", "type": "number", "label": "Lanes to hold"},
            {"key": "day", "type": "date", "label": "Day"},
            {"key": "warn", "type": "check", "label": "Warn the roles first"},
            {"key": "host", "type": "pick", "label": "Machine",
             "options": [{"label": "The box", "value": "box"}, {"label": "The Mac", "value": "mac"}]},
            {"key": "hosts", "type": "pick", "label": "Machines to restart", "many": true,
             "options": [{"label": "The box", "value": "box"}, {"label": "The Mac", "value": "mac"}]}
        ],
        "buttons": [
            {"id": "go", "label": "Schedule it", "says": "Schedule the window", "primary": true},
            {"id": "skip", "label": "Not this week", "says": "No window this week"}
        ],
        "values": {"why": "", "hours": 2, "lanes": 3, "day": "2026-12-10", "warn": false,
                   "host": "box", "hosts": ["box", "mac"]}
    })
}

fn with_card(card: Value) -> impl FnOnce(&mut Value) {
    move |t| {
        let p = post(t, 18);
        p["question"]["options"] = json!([]);
        p["card"] = card;
        p["card_text"] =
            json!("Pick a window for the restart.\nDay: 2026-12-10\n[Schedule it] [Not this week]");
    }
}

#[test]
fn iphone_form_card_controls_have_44_point_targets() {
    for time in [false, true] {
        let fake = Arc::new(Fake::console());
        let mut card = every_field();
        card["fields"] = json!([{"key": "day", "type": "date", "label": "Day", "time": time}]);
        card["values"]["day"] = if time {
            json!("2026-12-10T09:00")
        } else {
            json!("2026-12-10")
        };
        serve(&fake, 10, with_card(card));
        let mut rt = opened(&fake, PHONE, 10);
        let keys = [
            "button-18-go",
            "button-18-skip",
            "close-with-18",
            "date-18-day",
            "date-18-day-picker",
        ];
        let sizes: Vec<_> = keys.iter().map(|key| (*key, rect(&rt, key))).collect();
        assert!(
            sizes.iter().all(|(_, r)| r[3] >= 44.0),
            "time={time}: {sizes:?}"
        );
        click(&mut rt, "close-with-18");
        for key in ["cancel-note-18", "close-note-18"] {
            assert!(
                rect(&rt, key)[3] >= 44.0,
                "time={time}, {key}: {:?}",
                rect(&rt, key)
            );
        }
    }
}

#[test]
fn conditional_field_and_length_error_follow_the_owners_edits() {
    let fake = Arc::new(Fake::console());
    let card = json!({"v":1,
        "fields":[
            {"type":"check","key":"more","label":"More"},
            {"type":"text","key":"reason","label":"Reason","required":true,"min_len":2,"max_len":3,
             "show_when":{"field":"more","equals":true}}
        ],
        "buttons":[{"id":"go","label":"Go","says":"Go"}],
        "values":{"more":false,"reason":""}
    });
    serve(&fake, 10, with_card(card));
    let mut rt = opened(&fake, TALL, 10);
    assert!(!has(&rt, "field-18-reason"));
    press_words(&mut rt, "field-18-more", "More");
    assert!(has(&rt, "field-18-reason"));
    assert!(shows(&rt, "Reason: required"));
    click(&mut rt, "button-18-go");
    assert!(sent(&fake, "/api/questions/18/answer").is_empty());
    typed(&mut rt, "field-18-reason", "a");
    assert!(shows(&rt, "Reason: enter at least 2 characters"));
    typed(&mut rt, "field-18-reason", "b");
    assert!(!has(&rt, "field-error-18-reason"));
    assert!(!has(&rt, "card-error-18"));
    typed(&mut rt, "field-18-reason", "cd");
    assert!(shows(&rt, "Reason: enter at most 3 characters"));
    press_words(&mut rt, "field-18-more", "More");
    assert!(!has(&rt, "field-18-reason"));
    click(&mut rt, "button-18-go");
    assert_eq!(
        sent(&fake, "/api/questions/18/answer"),
        [json!({"source":"go","values":{"more":false}})]
    );
}

#[test]
fn conditional_fields_follow_number_values_and_unordered_selections() {
    let fake = Arc::new(Fake::console());
    let card = json!({"v":1,
        "fields":[
            {"type":"number","key":"n","label":"Number"},
            {"type":"pick","key":"p","label":"Pick","many":true,
             "options":[{"label":"A","value":"a"},{"label":"B","value":"b"}]},
            {"type":"text","key":"x","label":"X","show_when":{"field":"n","equals":1.0}},
            {"type":"text","key":"y","label":"Y","show_when":{"field":"p","equals":["a","b"]}},
            {"type":"text","key":"z","label":"Z","show_when":{"field":"n","equals":null}}
        ],
        "buttons":[{"id":"go","label":"Go","says":"Go"}],
        "values":{"n":1,"p":["b","a"],"x":"x","y":"y","z":"z"}
    });
    serve(&fake, 10, with_card(card));
    let mut rt = opened(&fake, TALL, 10);
    assert!(has(&rt, "field-18-x") && has(&rt, "field-18-y"));
    rt.update(|st, _| {
        let t = find(st, 10).unwrap();
        t.cards
            .forms
            .get_mut(&18)
            .unwrap()
            .edits
            .insert("n".into(), TextEdit::new("NaN"));
    });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "field-18-x") && !has(&rt, "field-18-z"));
    rt.update(|st, _| {
        let t = find(st, 10).unwrap();
        t.cards
            .forms
            .get_mut(&18)
            .unwrap()
            .edits
            .insert("n".into(), TextEdit::new("1"));
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "field-18-x"));
    click(&mut rt, "button-18-go");
    assert_eq!(
        sent(&fake, "/api/questions/18/answer"),
        [json!({"source":"go","values":{"n":1,"p":["b","a"],"x":"x","y":"y"}})]
    );
}

#[test]
fn restored_hidden_fields_keep_their_starting_values_when_revealed() {
    let fake = Arc::new(Fake::console());
    let card = json!({"v":1,
        "fields":[
            {"type":"check","key":"more","label":"More"},
            {"type":"check","key":"c","label":"Check","show_when":{"field":"more","equals":true}},
            {"type":"pick","key":"p","label":"Pick","many":true,"options":[{"label":"A","value":"a"},{"label":"B","value":"b"}],"show_when":{"field":"more","equals":true}},
            {"type":"date","key":"d","label":"Date","show_when":{"field":"more","equals":true}},
            {"type":"number","key":"n","label":"Number","min":1,"max":5,"show_when":{"field":"more","equals":true}}
        ],
        "buttons":[{"id":"go","label":"Go","says":"Go"}],
        "values":{"more":false,"c":true,"p":["a"],"d":"2026-12-10","n":3}
    });
    serve(&fake, 10, with_card(card));
    let mut rt = runtime(&fake, kept(KEPT), TALL);
    rt.update(|st, _| {
        let saved = std::collections::HashMap::from([(
            18u64,
            json!({"more":false}).as_object().unwrap().clone(),
        )]);
        st.put(&forms_key(KEPT, 10), &saved);
        home::refresh(st);
    });
    until(&mut rt, home_settled);
    rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
    until(&mut rt, settled);
    assert!(!has(&rt, "field-18-c"));
    press_words(&mut rt, "field-18-more", "More");
    click(&mut rt, "button-18-go");
    assert_eq!(
        sent(&fake, "/api/questions/18/answer"),
        [json!({"source":"go","values":{"more":true,"c":true,"p":["a"],"d":"2026-12-10","n":3}})]
    );
}

#[test]
fn a_form_card_draws_each_field_kind_and_sends_its_values_with_the_button() {
    let fake = Arc::new(Fake::console());
    serve(&fake, 10, with_card(every_field()));
    let mut rt = opened(&fake, TALL, 10);
    for key in ["why", "hours", "lanes", "day", "warn", "host", "hosts"] {
        assert!(has(&rt, &format!("field-18-{key}")), "no field {key}");
    }
    assert!(shows(&rt, "Pick a window for the restart."));
    // A card's question takes no option buttons: the card's buttons answer it.
    assert!(!has(&rt, "pick-18-A") && has(&rt, "button-18-go") && has(&rt, "button-18-skip"));
    compare(&mut rt, "card-form");
    typed(&mut rt, "field-18-why", "the review lane");
    rt.update(|st, _| {
        set_value(st, 10, 18, "warn", Value::Bool(true));
        set_value(st, 10, 18, "host", json!("mac"));
        set_value(st, 10, 18, "hosts", json!(["box"]));
    });
    click(&mut rt, "button-18-go");
    assert_eq!(
        sent(&fake, "/api/questions/18/answer"),
        [
            json!({"source": "go", "values": {"why": "the review lane", "hours": 2, "lanes": 3,
            "day": "2026-12-10", "warn": true, "host": "mac", "hosts": ["box"]}})
        ]
    );
}

#[test]
fn every_form_field_shows_its_label_as_text() {
    let mut card = every_field();
    card["fields"].as_array_mut().unwrap().extend([
        json!({"key": "at", "type": "date", "time": true, "label": "Restart at"}),
        json!({"key": "who", "type": "text", "label": "Who to tell"}),
    ]);
    card["values"]["at"] = json!("2026-12-10T09:00");
    card["values"]["who"] = json!("");
    let fake = Arc::new(Fake::console());
    serve(&fake, 10, with_card(card.clone()));
    let rt = opened(&fake, TALL, 10);
    let shown = texts(&rt);
    let missing: Vec<&str> = card["fields"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["label"].as_str())
        .filter(|label| !shown.iter().any(|t| t == label))
        .collect();
    assert!(missing.is_empty(), "labels not shown as text: {missing:?}");
}

#[test]
fn a_date_field_is_rune_s_picker_and_sends_the_day_picked_on_its_calendar() {
    let fake = Arc::new(Fake::console());
    serve(&fake, 10, with_card(every_field()));
    let mut rt = opened(&fake, TALL, 10);
    assert!(has(&rt, "date-18-day") && !has(&rt, "date-18-day-calendar"));
    click(&mut rt, "date-18-day-picker");
    // The calendar opens over the window, at the card's day.
    assert!(has(&rt, "date-18-day-calendar"));
    click(&mut rt, "date-18-day-calendar-day-2026-12-17");
    assert!(!has(&rt, "date-18-day-calendar"));
    click(&mut rt, "button-18-go");
    assert_eq!(sent(&fake, "/answer")[0]["values"]["day"], "2026-12-17");
}

/// A form whose day field has a time, starting at `at`.
fn with_time(at: &str) -> Value {
    let mut card = every_field();
    card["fields"][4] = json!({"key": "day", "type": "date", "label": "Day", "time": true,
        "min": "2026-12-01", "max": "2026-12-31T12:00"});
    card["values"]["day"] = json!(at);
    card
}

#[test]
fn a_date_field_with_a_time_is_rune_s_date_and_time_picker_and_keeps_the_time_on_a_new_day() {
    let fake = Arc::new(Fake::console());
    serve(&fake, 10, with_card(with_time("2026-12-10T09:30")));
    let mut rt = opened(&fake, TALL, 10);
    assert!(has(&rt, "date-18-day") && !has(&rt, "date-18-day-calendar"));
    click(&mut rt, "date-18-day-picker");
    assert!(has(&rt, "date-18-day-calendar"));
    click(&mut rt, "date-18-day-calendar-day-2026-12-17");
    assert!(!has(&rt, "date-18-day-calendar"));
    click(&mut rt, "button-18-go");
    assert_eq!(
        sent(&fake, "/answer")[0]["values"]["day"],
        "2026-12-17T09:30"
    );
}

#[test]
fn a_day_and_time_outside_min_and_max_or_not_picked_is_not_sent() {
    for (at, ok) in [
        ("2026-12-31T12:00", true),
        ("2026-12-31T12:01", false),
        ("2026-11-30T23:59", false),
        ("10 Dec", false),
    ] {
        let fake = Arc::new(Fake::console());
        serve(&fake, 10, with_card(with_time(at)));
        let mut rt = opened(&fake, TALL, 10);
        click(&mut rt, "button-18-go");
        assert_eq!(sent(&fake, "/answer").len(), usize::from(ok), "{at}");
        if !ok {
            assert!(shows(&rt, "Day: write "), "{at}: {:?}", texts(&rt));
        }
    }
}

/// Presses the words `words` drawn inside the field `field`, in the middle of the text.
fn press_words(rt: &mut Runtime<State>, field: &str, words: &str) {
    let at = crate::ui_tests::on_screen(rt)
        .into_iter()
        .find(|e| e.path.contains(field) && e.text.as_deref() == Some(words))
        .unwrap_or_else(|| panic!("no {words:?} in {field}"))
        .rect;
    let (x, y) = (at[0] + at[2] / 2.0, at[1] + at[3] / 2.0);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    until(rt, settled);
}

#[test]
fn pressing_the_words_of_a_check_or_a_pick_option_toggles_it() {
    let fake = Arc::new(Fake::console());
    serve(&fake, 10, with_card(every_field()));
    let mut rt = opened(&fake, TALL, 10);
    let value = |rt: &mut Runtime<State>, key: &str| {
        let mut v = Value::Null;
        rt.update(|st, _| v = value_of(st, 10, 18, key));
        v
    };
    press_words(&mut rt, "field-18-warn", "Warn the roles first");
    assert_eq!(value(&mut rt, "warn"), json!(true));
    press_words(&mut rt, "field-18-hosts", "The Mac");
    assert_eq!(value(&mut rt, "hosts"), json!(["box"]));
}

#[test]
fn a_form_card_with_a_wrong_number_or_date_says_which_and_sends_nothing() {
    let fake = Arc::new(Fake::console());
    let mut card = every_field();
    card["values"]["lanes"] = json!(null);
    card["values"]["day"] = json!("10 Dec");
    serve(&fake, 10, with_card(card));
    let mut rt = opened(&fake, TALL, 10);
    click(&mut rt, "button-18-go");
    assert!(has(&rt, "card-error-18") && shows(&rt, "Lanes to hold: write a number"));
    typed(&mut rt, "field-18-lanes", "4");
    click(&mut rt, "button-18-go");
    assert!(shows(&rt, "Day: write it as YYYY-MM-DD"));
    assert!(sent(&fake, "/answer").is_empty());
}

#[test]
fn a_form_card_over_24_kb_is_refused_before_it_is_sent() {
    let fake = Arc::new(Fake::console());
    let mut card = every_field();
    card["values"]["why"] = json!("x".repeat(25 * 1024));
    serve(&fake, 10, with_card(card));
    let mut rt = opened(&fake, TALL, 10);
    click(&mut rt, "button-18-go");
    assert!(has(&rt, "card-error-18") && shows(&rt, "too long"));
    assert!(sent(&fake, "/answer").is_empty());
}

#[test]
fn an_answered_form_card_is_read_only_with_the_values_sent_and_the_button_named() {
    let fake = Arc::new(Fake::console());
    serve(&fake, 10, |t| {
        with_card(every_field())(t);
        post(t, 18)["answered"] = json!(19);
        t["owes"] = json!([]);
        let mut answer = post(t, 17).clone();
        answer["id"] = json!(19);
        answer["sender"] = json!("owner");
        answer["kind"] = json!("answer");
        answer["reply_to"] = json!(18);
        answer["text"] = json!("Schedule the window");
        answer["card_answer"] = json!({"source": "go", "values": {"why": "the review lane", "hours": 5,
            "lanes": 3, "day": "2026-12-11", "warn": true, "host": "mac", "hosts": []},
            "changed": ["why"], "signed": false});
        t["posts"].as_array_mut().unwrap().push(answer);
    });
    let mut rt = opened(&fake, TALL, 10);
    assert!(has(&rt, "pressed-18") && shows(&rt, "You pressed Schedule it."));
    compare(&mut rt, "card-form-answered");
    click(&mut rt, "button-18-skip");
    assert!(sent(&fake, "/answer").is_empty());
}

#[test]
fn a_card_of_a_later_version_or_an_unknown_field_shows_its_text_form() {
    for card in [
        json!({"v": 2, "fields": [], "buttons": [], "values": {}}),
        json!({"v": 1, "fields": [{"key": "c", "type": "colour", "label": "Colour"}],
               "buttons": [{"id": "go", "label": "Go", "says": "Go"}], "values": {}}),
    ] {
        let fake = Arc::new(Fake::console());
        serve(&fake, 10, with_card(card));
        let rt = opened(&fake, TALL, 10);
        assert!(has(&rt, "card-text-18") && has(&rt, "card-newer-18"));
        assert!(shows(&rt, "[Schedule it] [Not this week]"));
        assert!(shows(
            &rt,
            "This card needs a newer Yard to draw it. Answer it in a reply."
        ));
        assert!(!has(&rt, "button-18-go"));
    }
}

/// The thread `id` of the fixtures, changed by `change`, as the console would serve it.
fn edited(id: u64, change: impl FnOnce(&mut Value)) -> String {
    let body = THREADS.iter().find(|(t, _)| *t == id).unwrap().1;
    let mut thread: Value = serde_json::from_str(body).unwrap();
    change(&mut thread);
    thread.to_string()
}

/// Question 18 of thread 10, answered by `owner` with `text` in a post of its own.
fn answered_elsewhere(t: &mut Value) {
    let mut answer = post(t, 17).clone();
    answer["id"] = json!(900);
    answer["sender"] = json!("owner");
    answer["kind"] = json!("answer");
    answer["text"] = json!("B. Only on the box");
    post(t, 18)["answered"] = json!(900);
    t["posts"].as_array_mut().unwrap().push(answer);
    t["owes"] = json!([]);
}

const ANSWER: &str = "POST /api/questions/18/answer";
#[test]
fn an_answer_in_the_window_whose_question_is_above_it_is_still_drawn() {
    let fake = Arc::new(Fake::console());
    // 99 posts between question 34 and its answer 35, so the window of 100 starts after 34.
    fake.serve(
        "/api/topics/30",
        edited(30, |t| {
            let posts = t["posts"].as_array_mut().unwrap();
            let at = posts.iter().position(|p| p["id"] == 35).unwrap();
            let filler = posts[0].clone();
            for n in 0..99 {
                let mut p = filler.clone();
                p["id"] = json!(5000 + n);
                p["kind"] = json!("reply");
                p["question"] = json!(null);
                p["answered"] = json!(null);
                p["text"] = json!(format!("filler {n}"));
                posts.insert(at + n as usize, p);
            }
        }),
    );
    let rt = opened(&fake, TALL, 30);
    assert!(!has(&rt, "question-34"), "the question is above the window");
    assert!(
        shows(&rt, "2 workers keep up with a normal day"),
        "its answer is a post of the window: {:?}",
        texts(&rt)
    );
}

#[test]
fn a_pick_and_its_error_go_when_another_client_answers_the_question() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, TALL, 10);
    click(&mut rt, "pick-18-A");
    assert!(has(&rt, "send-answer-18"));
    fake.serve("/api/topics/10", edited(10, answered_elsewhere));
    rt.update(|st, _| refresh(st, 10));
    until(&mut rt, settled);
    assert_eq!(
        read(&mut rt, |st| shown(st).unwrap().cards.pick.clone()),
        None
    );
    assert!(!has(&rt, "send-answer-18"), "no Send answer for it now");
    assert!(has(&rt, "chip-18"), "the question is its folded row");
}

#[test]
fn an_answer_the_console_took_but_did_not_confirm_settles_to_answered_on_the_next_read() {
    let fake = Arc::new(Fake::console());
    fake.lose_writes(true);
    fake.after_write(ANSWER, "/api/topics/10", edited(10, answered_elsewhere));
    let mut rt = opened(&fake, TALL, 10);
    click(&mut rt, "pick-18-B");
    click(&mut rt, "send-answer-18");
    assert!(
        !has(&rt, "card-error-18"),
        "no 'Not sent' for an answer that was taken"
    );
    assert!(has(&rt, "chip-18"));
}

#[test]
fn an_answer_that_never_arrived_says_so_once_the_read_shows_it_still_waits() {
    let fake = Arc::new(Fake::console());
    fake.lose_writes(false);
    let mut rt = opened(&fake, TALL, 10);
    click(&mut rt, "pick-18-A");
    click(&mut rt, "send-answer-18");
    assert!(has(&rt, "card-error-18"));
    assert!(
        shows(&rt, "Not sent: Yard did not answer"),
        "{:?}",
        texts(&rt)
    );
    assert!(!shows(&rt, "Checking"));
}

#[test]
fn a_keep_list_answer_is_signed_for_its_body_before_it_is_taken() {
    let fake = Arc::new(Fake::console());
    fake.require_signing("/api/questions/18/answer");
    let mut rt = opened(&fake, TALL, 10);
    click(&mut rt, "pick-18-A");
    click(&mut rt, "send-answer-18");
    let asked: Value = serde_json::from_str(&fake.challenges()[0]).unwrap();
    assert_eq!(asked["path"], "/api/questions/18/answer");
    assert_eq!(asked["body"], r#"{"option":"A"}"#);
    assert!(fake.headers()[0].1.starts_with("X-Yard-Challenge: "));
    assert!(!has(&rt, "card-error-18"));
    assert_eq!(
        read(&mut rt, |st| shown(st).unwrap().cards.pick.clone()),
        None
    );
}

/// A console that wants a session: sign-in gives `tok-1`, a write without it is 401
/// `sign_in`, and the app's device passkey signs.
fn needs_sign_in(fake: &Fake, rt: &mut Runtime<State>) -> Arc<crate::fixtures::Passkeys> {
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
    let passkey = Arc::new(crate::fixtures::Passkeys::signing());
    let shared = Arc::clone(&passkey);
    rt.update(move |st, _| st.passkey = shared);
    passkey
}

fn signing_in(st: &State) -> bool {
    st.signin.open
}

#[test]
fn a_form_answer_refused_for_want_of_a_session_opens_the_sheet_and_sends_the_same_values_once_more()
{
    let fake = Arc::new(Fake::console());
    serve(&fake, 10, with_card(every_field()));
    let mut rt = opened(&fake, TALL, 10);
    needs_sign_in(&fake, &mut rt);
    typed(&mut rt, "field-18-why", "the review lane");
    crate::ui_tests::tap(&mut rt, "button-18-go");
    until(&mut rt, signing_in);
    assert!(
        !has(&rt, "card-error-18"),
        "the sheet answers it, not a line"
    );
    // What the owner changes while the sheet is up is not what is sent: the submission is.
    rt.update(|st, _| set_value(st, 10, 18, "warn", Value::Bool(true)));
    crate::ui_tests::tap(&mut rt, "signin-go");
    until(&mut rt, |st| !signing_in(st) && settled(st));
    let answers = sent(&fake, "/api/questions/18/answer");
    assert_eq!(
        answers.len(),
        2,
        "the refused write, then the one sent by itself"
    );
    assert_eq!(answers[0], answers[1]);
    assert_eq!(answers[1]["values"]["why"], "the review lane");
    assert_eq!(answers[1]["values"]["warn"], false);
    assert!(!has(&rt, "card-error-18"));
    let last = fake.heads().last().cloned().unwrap();
    assert!(last.contains(&("Authorization".into(), "Bearer tok-1".into())));
}

/// Thread 10 with question 18 answered, by the owner, in the words an option answer with a
/// note is written as.
fn answered_with_note(t: &mut Value) {
    answered_elsewhere(t);
    let answer = t["posts"].as_array_mut().unwrap().last_mut().unwrap();
    answer["text"] = json!("B. Only on the box\nOnly for approvals");
    answer["at"] = json!(i64::MAX / 2);
}

#[test]
fn an_option_answer_taken_whose_reply_was_lost_clears_the_note_it_sent_from_the_card() {
    let fake = Arc::new(Fake::console());
    fake.lose_writes(true);
    fake.after_write(ANSWER, "/api/topics/10", edited(10, answered_with_note));
    let mut rt = opened(&fake, TALL, 10);
    click(&mut rt, "pick-18-B");
    click(&mut rt, "add-note-18");
    typed(&mut rt, "note-18", "Only for approvals");
    click(&mut rt, "send-answer-18");
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| t.cards.unsure.is_empty() && !t.reading)
    });
    assert_eq!(sent(&fake, "/api/questions/18/answer").len(), 1);
    assert!(
        read(&mut rt, |st| shown(st).unwrap().cards.notes.is_empty()),
        "the note was sent with the answer: it is not a note to send again"
    );
    assert!(!has(&rt, "card-error-18"));
}

#[test]
fn an_option_answer_not_taken_after_a_lost_reply_keeps_its_note_and_a_different_answer_does_not_clear_it()
 {
    let fake = Arc::new(Fake::console());
    fake.lose_writes(false);
    let mut rt = opened(&fake, TALL, 10);
    click(&mut rt, "pick-18-B");
    click(&mut rt, "add-note-18");
    typed(&mut rt, "note-18", "Only for approvals");
    click(&mut rt, "send-answer-18");
    assert!(
        shows(&rt, "Not sent: Yard did not answer"),
        "{:?}",
        texts(&rt)
    );
    let note = read(&mut rt, |st| shown(st).unwrap().cards.note(18));
    assert_eq!(note, "Only for approvals");

    // Another client answered it, in other words: the owner's note was not sent.
    let fake = Arc::new(Fake::console());
    fake.lose_writes(true);
    fake.after_write(ANSWER, "/api/topics/10", edited(10, answered_elsewhere));
    let mut rt = opened(&fake, TALL, 10);
    click(&mut rt, "pick-18-B");
    typed(&mut rt, "reply", "Only for approvals");
    click(&mut rt, "send-answer-18");
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| t.cards.unsure.is_empty() && !t.reading)
    });
    // The answer sent no draft, so the box keeps it whoever answered.
    let draft = read(&mut rt, |st| shown(st).unwrap().draft.text.clone());
    assert_eq!(draft, "Only for approvals");
}

#[test]
fn an_option_answer_whose_reply_was_lost_is_still_known_after_leaving_the_thread() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, TALL, 10);
    click(&mut rt, "pick-18-B");
    typed(&mut rt, "reply", "Only for approvals");
    // The answer got no reply, and the read that checks it cannot be made either.
    fake.fall_silent();
    rt.update(|st, _| {
        let sent = Submitted {
            draft: "Only for approvals".into(),
            note: "Only for approvals".into(),
            files: Vec::new(),
            at: 0,
            close: false,
        };
        unsure(st, 10, 18, sent);
    });
    until(&mut rt, |st| shown(st).is_some_and(|t| !t.reading));
    rt.update(|st, _| crate::ui::back(st));
    // The console had taken it. Reopened, the thread settles it and clears the reply box.
    fake.come_back();
    fake.serve("/api/topics/10", edited(10, answered_with_note));
    rt.update(|st, _| open(st, KEPT.into(), 10, "Again".into()));
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| t.cards.unsure.is_empty() && !t.reading)
    });
    let draft = read(&mut rt, |st| shown(st).unwrap().draft.text.clone());
    assert_eq!(draft, "", "its note went with the answer");
    assert!(read(&mut rt, |st| { kept_answers(st).is_none() }));
}

#[test]
fn an_option_answer_whose_reply_was_lost_after_leaving_the_thread_clears_its_note_on_reopening() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, TALL, 10);
    click(&mut rt, "pick-18-B");
    click(&mut rt, "add-note-18");
    typed(&mut rt, "note-18", "Only for approvals");
    // The console stores the answer, but its reply is lost, and the owner leaves first.
    fake.lose_writes(true);
    fake.after_write(ANSWER, "/api/topics/10", edited(10, answered_with_note));
    fake.hold_writes();
    crate::ui_tests::tap(&mut rt, "send-answer-18");
    rt.frame(1.0 / 60.0);
    rt.update(|st, _| crate::ui::back(st));
    // The write runs on a worker: only once the console has stored this answer and served
    // its after-page may it fall silent. (The thread's own /seen write does not count.)
    assert!(
        fake.wait_for_handled(
            "/api/questions/18/answer",
            std::time::Duration::from_secs(30)
        ),
        "the answer reached the console"
    );
    fake.fall_silent();
    fake.release_writes();
    until(&mut rt, |st| {
        kept_answers(st).is_some_and(|k| {
            k.iter()
                .any(|(p, s)| *p == 18 && s.note == "Only for approvals")
        })
    });
    fake.come_back();
    rt.update(|st, _| open(st, KEPT.into(), 10, "Again".into()));
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| t.cards.unsure.is_empty() && !t.reading)
    });
    assert!(
        read(&mut rt, |st| shown(st).unwrap().cards.notes.is_empty()),
        "its note went with the answer"
    );
}

/// Each of `typed` in a form with `field` as its lanes field, pressed with Schedule it.
fn lanes_with(field: Value, typed_in: &str) -> (Arc<Fake>, Runtime<State>) {
    let fake = Arc::new(Fake::console());
    let mut card = every_field();
    card["fields"][3] = field;
    serve(&fake, 10, with_card(card));
    let mut rt = opened(&fake, TALL, 10);
    rt.update(|st, _| {
        if let Some(f) = cards(st, 10).and_then(|c| c.forms.get_mut(&18)) {
            f.edits.insert("lanes".into(), TextEdit::new(""));
        }
    });
    typed(&mut rt, "field-18-lanes", typed_in);
    click(&mut rt, "button-18-go");
    (fake, rt)
}

#[test]
fn a_number_outside_the_one_bound_it_has_is_not_sent() {
    let min = json!({"key": "lanes", "type": "number", "label": "Lanes to hold", "min": 1});
    let (fake, rt) = lanes_with(min.clone(), "0");
    assert!(
        shows(&rt, "Lanes to hold: write a number of at least 1"),
        "{:?}",
        texts(&rt)
    );
    assert!(sent(&fake, "/answer").is_empty());
    let (fake, _) = lanes_with(min, "1");
    assert_eq!(sent(&fake, "/answer")[0]["values"]["lanes"], 1);
    let max = json!({"key": "lanes", "type": "number", "label": "Lanes to hold", "max": 5});
    let (fake, rt) = lanes_with(max.clone(), "6");
    assert!(
        shows(&rt, "Lanes to hold: write a number of at most 5"),
        "{:?}",
        texts(&rt)
    );
    assert!(sent(&fake, "/answer").is_empty());
    let (fake, _) = lanes_with(max, "5");
    assert_eq!(sent(&fake, "/answer")[0]["values"]["lanes"], 5);
}

#[test]
fn a_date_that_is_not_on_the_calendar_or_outside_its_bounds_is_not_sent() {
    for (day, ok) in [
        ("2026-12-10", true),
        ("2026-99-99", false),
        ("2026-02-29", false),
        ("2028-02-29", true),
        ("2026-04-31", false),
        ("2026-00-10", false),
    ] {
        assert_eq!(is_date(day, false), ok, "{day}");
    }
    assert!(is_date("2026-12-10T23:59", true));
    assert!(!is_date("2026-12-10T24:00", true));
    assert!(!is_date("2026-12-10T12:60", true));
    let fake = Arc::new(Fake::console());
    let mut card = every_field();
    card["values"]["day"] = json!("2026-99-99");
    serve(&fake, 10, with_card(card));
    let mut rt = opened(&fake, TALL, 10);
    click(&mut rt, "button-18-go");
    assert!(
        shows(&rt, "Day: write it as YYYY-MM-DD"),
        "{:?}",
        texts(&rt)
    );
    assert!(sent(&fake, "/answer").is_empty());
    // Inside its bounds, a day is sent; outside, it is not.
    for (day, ok) in [
        ("2026-12-10", true),
        ("2026-11-30", false),
        ("2027-01-01", false),
    ] {
        let fake = Arc::new(Fake::console());
        let mut card = every_field();
        card["fields"][4]["min"] = json!("2026-12-01");
        card["fields"][4]["max"] = json!("2026-12-31");
        card["values"]["day"] = json!(day);
        serve(&fake, 10, with_card(card));
        let mut rt = opened(&fake, TALL, 10);
        click(&mut rt, "button-18-go");
        assert_eq!(sent(&fake, "/answer").len(), usize::from(ok), "{day}");
        if !ok {
            assert!(
                shows(&rt, "Day: write a date of 2026-1"),
                "{day}: {:?}",
                texts(&rt)
            );
        }
    }
}

mod close;
mod decimal;
mod layout;
mod words;

#[test]
fn a_word_key_is_not_drawn_on_the_card() {
    let fake = Arc::new(Fake::console());
    serve(&fake, 10, |t| {
        let options = &mut post(t, 18)["question"]["options"];
        options[0]["key"] = "done".into();
        options[0]["label"] = "Done, it worked".into();
    });
    let rt = opened(&fake, TALL, 10);
    assert!(has(&rt, "pick-18-done"), "the card offers the option");
    let drawn: Vec<String> = texts(&rt)
        .into_iter()
        .filter(|t| t == "done" || t.starts_with("done, "))
        .collect();
    assert!(drawn.is_empty(), "the key is drawn: {drawn:?}");
}
