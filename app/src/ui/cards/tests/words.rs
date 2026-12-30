//! The tests of an option's key on a question card (t-1702): a key of one character is drawn,
//! a word key never is, and either is what the answer sends.

use super::*;

/// The phone and the Mac, each tall enough for a whole card.
const SIZES: [(f32, f32); 2] = [TALL, (MAC.0, 2400.0)];

/// Question 18 with the word keys "done", "failed" and "without".
fn word_keys(t: &mut Value) {
    post(t, 18)["question"]["recommendation"] = "The run ended as it should.".into();
    let options = &mut post(t, 18)["question"]["options"];
    let third = options[1].clone();
    options.as_array_mut().unwrap().push(third);
    for (i, (key, label)) in [
        ("done", "Done, it worked"),
        ("failed", "It failed"),
        ("without", "Carry on without it"),
    ]
    .into_iter()
    .enumerate()
    {
        options[i]["key"] = key.into();
        options[i]["label"] = label.into();
    }
}

/// The accessible name of the element keyed `key`.
fn name(rt: &Runtime<State>, key: &str) -> String {
    crate::ui_tests::on_screen(rt)
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .and_then(|e| e.label)
        .unwrap_or_else(|| panic!("no name on {key}"))
}

/// Where the text `words` starts.
fn left(rt: &Runtime<State>, words: &str) -> f32 {
    crate::ui_tests::on_screen(rt)
        .into_iter()
        .find(|e| e.text.as_deref() == Some(words))
        .unwrap_or_else(|| panic!("no text {words}"))
        .rect[0]
}

#[test]
fn recommendation_drops_only_a_key_followed_by_punctuation() {
    for (input, expected) in [
        ("A. Keep this.", "Keep this."),
        ("A: Keep this.", "Keep this."),
        ("A) Keep this.", "Keep this."),
        ("A new approach.", "A new approach."),
    ] {
        let fake = Arc::new(Fake::console());
        serve(&fake, 10, |t| {
            post(t, 18)["question"]["recommendation"] = input.into();
        });
        let rt = opened(&fake, TALL, 10);
        let drawn = texts(&rt);
        assert!(
            drawn.iter().any(|text| text == expected),
            "{input:?}: {drawn:?}"
        );
    }
}

#[test]
fn an_open_card_with_word_keys_names_each_option_by_its_label_and_sends_the_key() {
    for size in SIZES {
        let fake = Arc::new(Fake::console());
        serve(&fake, 10, word_keys);
        let mut rt = opened(&fake, size, 10);
        for (key, label) in [("done", "Done, it worked"), ("failed", "It failed")] {
            assert!(!texts(&rt).iter().any(|t| t == key), "{key} has a square");
            assert_eq!(name(&rt, &format!("pick-18-{key}")), label);
        }
        // The heading has no square, so the text under it starts where it does.
        assert_eq!(
            left(&rt, "It failed"),
            left(&rt, "Closes the gap in any browser.")
        );
        compare(
            &mut rt,
            if size == TALL {
                "card-question-words"
            } else {
                "mac-card-question-words"
            },
        );
        click(&mut rt, "pick-18-failed");
        assert_eq!(name(&rt, "pick-18-failed"), "It failed, chosen");
        click(&mut rt, "send-answer-18");
        assert_eq!(
            sent(&fake, "/api/questions/18/answer"),
            [json!({"option": "failed"})]
        );
    }
}

#[test]
fn an_answered_card_with_a_word_key_shows_the_label_alone_on_its_chip_and_answer_line() {
    let fake = Arc::new(Fake::console());
    serve(&fake, 30, |t| {
        post(t, 34)["question"]["options"][0]["key"] = "move".into();
        post(t, 35)["text"] = "move. Move now with 2 workers".into();
    });
    let mut rt = opened(&fake, TALL, 30);
    let drawn = |rt: &Runtime<State>| texts(rt);
    assert!(has(&rt, "chip-34"));
    assert!(drawn(&rt).iter().any(|t| t == "Move now with 2 workers"));
    assert!(!drawn(&rt).iter().any(|t| t.starts_with("move")));
    click(&mut rt, "unfold-34");
    assert!(shows(&rt, "Switchyard's answer"));
    assert!(drawn(&rt).iter().any(|t| t == "Move now with 2 workers"));
    assert!(!drawn(&rt).iter().any(|t| t == "move"));
}

#[test]
fn a_key_of_one_character_is_drawn_beside_the_name_and_each_name_is_drawn_once() {
    let fake = Arc::new(Fake::console());
    let rt = opened(&fake, TALL, 10);
    let label = "Keep the touch for approvals and buttons only";
    assert!(texts(&rt).iter().any(|t| t == "B"), "the key");
    assert_eq!(texts(&rt).iter().filter(|t| t.contains(label)).count(), 1);
    assert_eq!(name(&rt, "pick-18-B"), label, "named by the name alone");
    // The prose starts on the inset under the choice mark, left of the key and the name.
    assert!(left(&rt, "B") >= left(&rt, "Closes the gap in any browser."));
}
