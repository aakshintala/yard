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
    assert!(shows(&rt, "Switchyard's answer: Move now with 2 workers"));
    assert!(!drawn(&rt).iter().any(|t| t == "move"));
}

#[test]
fn a_key_of_one_character_is_drawn_in_its_square_and_on_its_button() {
    let fake = Arc::new(Fake::console());
    let rt = opened(&fake, TALL, 10);
    let label = "Keep the touch for approvals and buttons only";
    assert!(texts(&rt).iter().any(|t| t == "B"), "the square");
    let button = format!("B, {label}");
    assert!(texts(&rt).contains(&button));
    assert_eq!(name(&rt, "pick-18-B"), button);
    assert_eq!(
        left(&rt, label),
        left(&rt, "Closes the gap in any browser.")
    );
}

#[test]
fn a_context_dot_is_centred_on_its_first_line_of_text() {
    for scale in [1.0, 3.0] {
        let fake = Arc::new(Fake::console());
        serve(&fake, 10, |t| {
            post(t, 18)["question"]["context"] = json!(["Short."]);
        });
        let mut rt = opened(&fake, TALL, 10);
        rt.set_system_text_scale(scale);
        still(&mut rt);
        let all = crate::ui_tests::on_screen(&rt);
        let line = all
            .iter()
            .find(|e| e.text.as_deref() == Some("Short."))
            .expect("the context entry")
            .rect;
        let middle = |r: [f32; 4]| r[1] + r[3] / 2.0;
        // The dot is the square icon left of the entry, on its line.
        let dot = all
            .iter()
            .map(|e| e.rect)
            .find(|r| {
                r[2] > 0.0
                    && r[2] == r[3]
                    && r[2] < line[3]
                    && r[0] + r[2] <= line[0]
                    && (middle(*r) - middle(line)).abs() < line[3] / 2.0
            })
            .expect("the dot");
        assert!(
            (middle(dot) - middle(line)).abs() <= 0.5,
            "text size {scale}: dot {dot:?} is not centred on line {line:?}"
        );
    }
}

#[test]
fn context_entries_share_a_left_edge_and_stand_closer_than_the_first_option() {
    for scale in [1.0, 3.0] {
        let fake = Arc::new(Fake::console());
        serve(&fake, 10, |t| {
            post(t, 18)["question"]["context"] = json!([
                "A context entry long enough to wrap over more than one line of a phone's card, \
                 so that its later lines can be seen.",
                "Short."
            ]);
        });
        let mut rt = opened(&fake, TALL, 10);
        rt.set_system_text_scale(scale);
        still(&mut rt);
        let [long, short, option] = ["ctx-18-0", "ctx-18-1", "option-18-B"].map(|key| {
            crate::ui_tests::on_screen(&rt)
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("no {key}"))
                .rect
        });
        // The entry is one block beside the dot, so its wrapped lines keep its left edge.
        assert_eq!(long[0], short[0], "text size {scale}");
        let between = short[1] - (long[1] + long[3]);
        let below = option[1] - (short[1] + short[3]);
        assert!(
            below > between,
            "text size {scale}: {below} below the context, {between} between entries"
        );
    }
}
