//! The tests of closing a question card with only a note (t-1576): when the button shows, what
//! it sends, and what the card does after a refusal, a lost reply or the close.

use super::*;

/// The phone and the Mac, each tall enough for a whole card.
const SIZES: [(f32, f32); 2] = [TALL, (MAC.0, 2400.0)];

const CLOSE: &str = "/api/questions/18/close";

/// Thread 10 once the owner closed question 18 with `note`.
fn closed_with(note: &'static str) -> impl FnOnce(&mut Value) {
    move |t| {
        let mut post = post(t, 17).clone();
        post["id"] = json!(900);
        post["sender"] = json!("owner");
        post["kind"] = json!("post");
        post["at"] = json!(i64::MAX);
        post["text"] = json!(note);
        t["posts"].as_array_mut().unwrap().push(post);
        t["state"] = json!("resolved");
        t["owes"] = json!([]);
        t["resolution"] = json!("Closed by the owner with a note");
    }
}

fn disabled(rt: &Runtime<State>, key: &str) -> bool {
    crate::ui_tests::on_screen(rt)
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no {key}"))
        .disabled
}

#[test]
fn note_is_read_only_during_close_or_answer_and_editable_after_upload_failure() {
    for size in SIZES {
        for answer in [false, true] {
            let fake = Arc::new(Fake::console());
            let mut rt = opened(&fake, size, 10);
            let dir = std::env::temp_dir().join(format!("yard-card-note-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("note.txt");
            std::fs::write(&path, b"attachment").unwrap();
            crate::ui_tests::tap(&mut rt, "reply");
            rt.paste_content(rune::ClipboardContent::new("").with_files(vec![path]));
            rt.frame(1.0 / 60.0);
            click(&mut rt, "add-note-18");
            typed(&mut rt, "note-18", "Original");
            if answer {
                click(&mut rt, "pick-18-B");
            }
            fake.hold_uploads();
            fake.answer_uploads(Some((413, r#"{"error":"size"}"#)));
            crate::ui_tests::tap(
                &mut rt,
                if answer {
                    "send-answer-18"
                } else {
                    "close-note-18"
                },
            );
            fake.wait_for_half_sent();
            rt.frame(1.0 / 60.0);
            crate::ui_tests::tap(&mut rt, "note-18");
            press(&mut rt, Key::End);
            press(&mut rt, Key::Text("X".into()));
            assert_eq!(
                read(&mut rt, |st| shown(st).unwrap().cards.note(18)),
                "Original"
            );
            assert_eq!(
                read(&mut rt, |st| crate::prefs::get::<Vec<(u64, String)>>(
                    &st.prefs,
                    &notes_kept()
                )),
                Some(vec![(18, "Original".into())])
            );
            fake.release_uploads();
            until(&mut rt, settled);
            typed(&mut rt, "note-18", "X");
            assert_eq!(
                read(&mut rt, |st| shown(st).unwrap().cards.note(18)),
                "OriginalX"
            );
            assert_eq!(
                read(&mut rt, |st| crate::prefs::get::<Vec<(u64, String)>>(
                    &st.prefs,
                    &notes_kept()
                )),
                Some(vec![(18, "OriginalX".into())])
            );
            std::fs::remove_dir_all(dir).ok();
        }
    }
}

#[test]
fn newer_note_survives_a_successful_earlier_card_write() {
    for size in SIZES {
        for answer in [false, true] {
            let fake = Arc::new(Fake::console());
            let mut rt = opened(&fake, size, 10);
            click(&mut rt, "add-note-18");
            typed(&mut rt, "note-18", "Original");
            if answer {
                click(&mut rt, "pick-18-B");
                fake.after_write(
                    ANSWER,
                    "/api/topics/10",
                    edited(10, |t| {
                        answered_elsewhere(t);
                        let answer = t["posts"].as_array_mut().unwrap().last_mut().unwrap();
                        answer["text"] = json!("B. Only on the box\nOriginal");
                        answer["at"] = json!(i64::MAX / 2);
                    }),
                );
            } else {
                fake.after_write(
                    "POST /api/questions/18/close",
                    "/api/topics/10",
                    edited(10, closed_with("Original")),
                );
            }
            fake.hold_writes();
            crate::ui_tests::tap(
                &mut rt,
                if answer {
                    "send-answer-18"
                } else {
                    "close-note-18"
                },
            );
            until(&mut rt, |st| shown(st).is_some_and(|t| t.sending));
            // A reopened field can have a different note while the old write is still out.
            rt.update(|st, _| {
                let t = crate::ui::thread::find(st, 10).unwrap();
                t.cards.notes.insert(18, rune::TextEdit::new("Newer"));
                crate::ui::thread::keep_notes(st, 10);
            });
            let url = if answer {
                "/api/questions/18/answer"
            } else {
                CLOSE
            };
            assert!(fake.wait_for_handled(url, std::time::Duration::from_secs(30)));
            rt.update(|st, _| refresh(st, 10));
            until(&mut rt, |st| {
                shown(st).is_some_and(|t| !t.reading && matches!(&t.read, Read::Ready(thread) if thread.state == "resolved" || thread.posts.iter().any(|p| p.id == 18 && p.answered.is_some())))
            });
            assert_eq!(
                read(&mut rt, |st| shown(st).unwrap().cards.note(18)),
                "Newer"
            );
            assert_eq!(
                read(&mut rt, |st| crate::prefs::get::<Vec<(u64, String)>>(
                    &st.prefs,
                    &notes_kept()
                )),
                Some(vec![(18, "Newer".into())])
            );
            fake.release_writes();
            until(&mut rt, |st| {
                shown(st).is_some_and(|t| !t.sending && !t.reading)
            });
            assert_eq!(
                read(&mut rt, |st| shown(st).unwrap().cards.note(18)),
                "Newer"
            );
            assert_eq!(
                read(&mut rt, |st| crate::prefs::get::<Vec<(u64, String)>>(
                    &st.prefs,
                    &notes_kept()
                )),
                Some(vec![(18, "Newer".into())])
            );
            let url = if answer {
                "/api/questions/18/answer"
            } else {
                CLOSE
            };
            assert_eq!(sent(&fake, url)[0]["text"], "Original");
        }
    }
}

#[test]
fn readback_of_a_lost_card_write_keeps_a_newer_saved_note() {
    for size in SIZES {
        for answer in [false, true] {
            let fake = Arc::new(Fake::console());
            let mut rt = opened(&fake, size, 10);
            click(&mut rt, "add-note-18");
            typed(&mut rt, "note-18", "Newer");
            if answer {
                fake.serve(
                    "/api/topics/10",
                    edited(10, |t| {
                        answered_elsewhere(t);
                        let answer = t["posts"].as_array_mut().unwrap().last_mut().unwrap();
                        answer["text"] = json!("B. Only on the box\nOriginal");
                        answer["at"] = json!(i64::MAX / 2);
                    }),
                );
            } else {
                fake.serve("/api/topics/10", edited(10, closed_with("Original")));
            }
            rt.update(move |st, _| {
                unsure(
                    st,
                    10,
                    18,
                    Submitted {
                        note: "Original".into(),
                        close: !answer,
                        ..Submitted::default()
                    },
                );
            });
            until(&mut rt, |st| {
                shown(st).is_some_and(|t| !t.reading && t.cards.unsure.is_empty())
            });
            assert_eq!(
                read(&mut rt, |st| shown(st).unwrap().cards.note(18)),
                "Newer"
            );
            assert_eq!(
                read(&mut rt, |st| crate::prefs::get::<Vec<(u64, String)>>(
                    &st.prefs,
                    &notes_kept()
                )),
                Some(vec![(18, "Newer".into())])
            );
        }
    }
}

#[test]
fn reopening_and_editing_before_a_stored_card_write_is_read_keeps_the_new_note() {
    for size in SIZES {
        for answer in [false, true] {
            let fake = Arc::new(Fake::console());
            let mut rt = opened(&fake, size, 10);
            let dir = std::env::temp_dir().join(format!("yard-card-reopen-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("note.txt");
            std::fs::write(&path, b"attachment").unwrap();
            crate::ui_tests::tap(&mut rt, "reply");
            rt.paste_content(rune::ClipboardContent::new("").with_files(vec![path]));
            rt.frame(1.0 / 60.0);
            click(&mut rt, "add-note-18");
            typed(&mut rt, "note-18", "Original");
            if answer {
                click(&mut rt, "pick-18-B");
                fake.after_write(
                    ANSWER,
                    "/api/topics/10",
                    edited(10, |t| {
                        answered_elsewhere(t);
                        let a = t["posts"].as_array_mut().unwrap().last_mut().unwrap();
                        a["text"] = json!("B. Only on the box\nOriginal");
                        a["at"] = json!(i64::MAX / 2);
                    }),
                );
            } else {
                fake.after_write(
                    "POST /api/questions/18/close",
                    "/api/topics/10",
                    edited(10, closed_with("Original")),
                );
            }
            fake.hold_uploads();
            crate::ui_tests::tap(
                &mut rt,
                if answer {
                    "send-answer-18"
                } else {
                    "close-note-18"
                },
            );
            fake.wait_for_half_sent();
            rt.update(|st, _| crate::ui::back(st));
            rt.update(|st, _| open(st, KEPT.into(), 10, "Again".into()));
            until(&mut rt, settled);
            click(&mut rt, "note-18");
            press(&mut rt, Key::End);
            press(&mut rt, Key::Text("X".into()));
            assert_eq!(
                read(&mut rt, |st| shown(st).unwrap().cards.note(18)),
                "OriginalX"
            );
            fake.hold_writes();
            fake.release_uploads();
            let url = if answer {
                "/api/questions/18/answer"
            } else {
                CLOSE
            };
            assert!(fake.wait_for_handled(url, std::time::Duration::from_secs(30)));
            rt.update(|st, _| refresh(st, 10));
            until(&mut rt, |st| {
                shown(st).is_some_and(|t| !t.reading && matches!(&t.read, Read::Ready(thread) if thread.state == "resolved" || thread.posts.iter().any(|p| p.id == 18 && p.answered.is_some())))
            });
            assert_eq!(
                read(&mut rt, |st| shown(st).unwrap().cards.note(18)),
                "OriginalX"
            );
            assert_eq!(
                read(&mut rt, |st| crate::prefs::get::<Vec<(u64, String)>>(
                    &st.prefs,
                    &notes_kept()
                )),
                Some(vec![(18, "OriginalX".into())])
            );
            fake.release_writes();
            until(&mut rt, settled);
            assert_eq!(
                read(&mut rt, |st| shown(st).unwrap().cards.note(18)),
                "OriginalX"
            );
            std::fs::remove_dir_all(dir).ok();
        }
    }
}

#[test]
fn a_note_with_no_option_offers_close_with_note_and_an_option_swaps_it_for_send_answer() {
    for size in SIZES {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, size, 10);
        let neither = |rt: &Runtime<State>| !has(rt, "close-note-18") && !has(rt, "send-answer-18");
        assert!(neither(&rt), "no note, no option");
        click(&mut rt, "add-note-18");
        assert!(neither(&rt), "an empty note");
        typed(&mut rt, "note-18", "Not needed");
        assert!(has(&rt, "close-note-18") && !has(&rt, "send-answer-18"));
        compare(
            &mut rt,
            if size == TALL {
                "card-question-close"
            } else {
                "mac-card-question-close"
            },
        );
        click(&mut rt, "pick-18-B");
        assert!(has(&rt, "send-answer-18") && !has(&rt, "close-note-18"));
        click(&mut rt, "pick-18-B");
        assert!(has(&rt, "close-note-18") && !has(&rt, "send-answer-18"));
    }
}

#[test]
fn close_with_note_sends_the_note_alone_and_the_closed_card_has_no_controls() {
    for size in SIZES {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, size, 10);
        typed(&mut rt, "reply", "A draft of its own");
        click(&mut rt, "add-note-18");
        typed(&mut rt, "note-18", "Not needed");
        fake.after_write(
            "POST /api/questions/18/close",
            "/api/topics/10",
            edited(10, closed_with("Not needed")),
        );
        click(&mut rt, "close-note-18");
        assert_eq!(sent(&fake, CLOSE), [json!({"text": "Not needed"})]);
        assert!(sent(&fake, "/api/questions/18/answer").is_empty());
        until(&mut rt, |st| {
            shown(st).is_some_and(|t| !t.reading && t.cards.notes.is_empty())
        });
        assert!(has(&rt, "withdrawn-18") && shows(&rt, "Closed by the owner with a note"));
        assert!(shows(&rt, "Not needed"), "the note is the owner's message");
        for key in ["pick-18-A", "add-note-18", "note-18", "close-note-18"] {
            assert!(!has(&rt, key), "{key} on a closed card");
        }
        assert!(read(&mut rt, |st| !st.prefs.contains(&notes_kept())));
        let draft = read(&mut rt, |st| shown(st).unwrap().draft.text.clone());
        assert_eq!(draft, "A draft of its own");
    }
}

#[test]
fn a_refused_close_keeps_the_note_and_says_why_even_on_a_settled_question() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(409, r#"{"error":"question 18 is already settled"}"#);
    let mut rt = opened(&fake, TALL, 10);
    click(&mut rt, "add-note-18");
    typed(&mut rt, "note-18", "Not needed");
    click(&mut rt, "close-note-18");
    assert!(has(&rt, "card-error-18") && shows(&rt, "question 18 is already settled"));
    assert!(
        has(&rt, "close-note-18"),
        "still open: it can be tried again"
    );
    // The read after shows another client answered it.
    fake.serve("/api/topics/10", edited(10, answered_elsewhere));
    rt.update(|st, _| refresh(st, 10));
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| !t.reading && t.idle())
    });
    assert!(shows(&rt, "question 18 is already settled"));
    assert!(has(&rt, "note-18") && !has(&rt, "close-note-18"));
    assert_eq!(
        read(&mut rt, |st| shown(st).unwrap().cards.note(18)),
        "Not needed"
    );
}

#[test]
fn a_close_with_no_reply_holds_the_button_until_a_read_says_whether_it_went() {
    for taken in [false, true] {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, TALL, 10);
        click(&mut rt, "add-note-18");
        typed(&mut rt, "note-18", "Not needed");
        fake.lose_writes(taken);
        if taken {
            fake.after_write(
                "POST /api/questions/18/close",
                "/api/topics/10",
                edited(10, closed_with("Not needed")),
            );
        }
        click(&mut rt, "close-note-18");
        until(&mut rt, |st| {
            shown(st).is_some_and(|t| t.cards.unsure.is_empty() && !t.reading)
        });
        if taken {
            assert!(!has(&rt, "note-18") && !has(&rt, "card-error-18"));
            assert!(shows(&rt, "Closed by the owner with a note"));
        } else {
            assert!(shows(&rt, "This may not have sent."));
            assert!(!disabled(&rt, "close-note-18"));
        }
        // A write the console never stored leaves no record of itself in the fake.
        assert_eq!(
            sent(&fake, CLOSE).len(),
            usize::from(taken),
            "nothing is sent again"
        );
    }
}

#[test]
fn a_lost_close_on_a_question_settled_elsewhere_keeps_the_note_and_says_so() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, TALL, 10);
    click(&mut rt, "add-note-18");
    typed(&mut rt, "note-18", "Not needed");
    fake.lose_writes(false);
    // Another client answered while the close was out.
    fake.serve("/api/topics/10", edited(10, answered_elsewhere));
    click(&mut rt, "close-note-18");
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| t.cards.unsure.is_empty() && !t.reading)
    });
    let kept = |rt: &mut Runtime<State>| {
        assert!(shows(rt, "This may not have sent."));
        assert!(has(rt, "note-18") && !has(rt, "close-note-18"));
        assert_eq!(
            read(rt, |st| shown(st).unwrap().cards.note(18)),
            "Not needed"
        );
    };
    kept(&mut rt);
    rt.update(|st, _| refresh(st, 10));
    until(&mut rt, settled);
    kept(&mut rt);
}

/// Home's way to thread 10: Inbox, from the phone's tab bar or the Mac's left column, and its row.
#[test]
fn a_card_reached_from_home_closes_with_a_note() {
    for size in SIZES {
        let fake = Arc::new(Fake::console());
        let mut needs: Value = serde_json::from_str(crate::fixtures::needs_you::NEEDS_YOU).unwrap();
        needs["topics"][0]["id"] = json!(10);
        fake.serve("/api/needs-you", needs.to_string());
        let mut rt = runtime(&fake, kept(KEPT), size);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        let inbox = if size == TALL {
            "bar-inbox"
        } else {
            "needs-you"
        };
        click_on_home(&mut rt, inbox);
        click_on_home(&mut rt, "owed-10");
        until(&mut rt, settled);
        click(&mut rt, "add-note-18");
        typed(&mut rt, "note-18", "Not needed");
        click(&mut rt, "close-note-18");
        assert_eq!(sent(&fake, CLOSE), [json!({"text": "Not needed"})]);
    }
}

/// A press where no thread is open yet, so there is none to wait for.
fn click_on_home(rt: &mut Runtime<State>, key: &str) {
    until(rt, home_settled);
    assert!(has(rt, key), "no {key}");
    crate::ui_tests::click(rt, key);
}

#[test]
fn the_button_stays_off_while_a_lost_close_cannot_be_checked() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, TALL, 10);
    click(&mut rt, "add-note-18");
    typed(&mut rt, "note-18", "Not needed");
    fake.lose_writes(false);
    fake.fail_reads("/api/topics/10", Some(500));
    click(&mut rt, "close-note-18");
    until(&mut rt, |st| shown(st).is_some_and(|t| !t.reading));
    assert!(shows(&rt, "Checking whether it took this"));
    assert!(disabled(&rt, "close-note-18"));
    assert_eq!(
        read(&mut rt, |st| shown(st).unwrap().cards.note(18)),
        "Not needed"
    );
}

#[test]
fn a_form_card_closes_with_a_note_and_cancel_brings_its_buttons_back() {
    for size in SIZES {
        let fake = Arc::new(Fake::console());
        serve(&fake, 10, with_card(every_field()));
        let mut rt = opened(&fake, size, 10);
        typed(&mut rt, "field-18-why", "the review lane");
        click(&mut rt, "close-with-18");
        assert!(has(&rt, "note-18") && has(&rt, "cancel-note-18"));
        for key in ["button-18-go", "button-18-skip", "close-with-18"] {
            assert!(!has(&rt, key), "{key} beside the note");
        }
        assert!(disabled(&rt, "close-note-18"), "an empty note");
        typed(&mut rt, "note-18", "Not this month");
        assert!(!disabled(&rt, "close-note-18"));
        click(&mut rt, "cancel-note-18");
        assert!(has(&rt, "button-18-go") && has(&rt, "close-with-18"));
        assert!(!has(&rt, "note-18") && shows(&rt, "the review lane"));
        // A read while the thread stays open leaves the buttons showing.
        rt.update(|st, _| refresh(st, 10));
        until(&mut rt, |st| {
            shown(st).is_some_and(|t| !t.reading && t.idle())
        });
        assert!(has(&rt, "button-18-go") && !has(&rt, "note-18"));
        click(&mut rt, "close-with-18");
        assert_eq!(
            read(&mut rt, |st| shown(st).unwrap().cards.note(18)),
            "Not this month"
        );
        compare(
            &mut rt,
            if size == TALL {
                "card-form-close"
            } else {
                "mac-card-form-close"
            },
        );
        click(&mut rt, "close-note-18");
        assert_eq!(sent(&fake, CLOSE), [json!({"text": "Not this month"})]);
        assert!(sent(&fake, "/api/questions/18/answer").is_empty());
    }
}

#[test]
fn a_form_card_with_a_kept_note_opens_again_on_the_note() {
    let fake = Arc::new(Fake::console());
    serve(&fake, 10, with_card(every_field()));
    let mut rt = opened(&fake, TALL, 10);
    let again = |rt: &mut Runtime<State>| {
        rt.update(|st, _| crate::ui::back(st));
        rt.update(|st, _| open(st, KEPT.into(), 10, "Again".into()));
        until(rt, |st| shown(st).is_some_and(|t| !t.reading && t.idle()));
    };
    click(&mut rt, "close-with-18");
    again(&mut rt);
    assert!(has(&rt, "button-18-go") && !has(&rt, "note-18"), "blank");
    click(&mut rt, "close-with-18");
    typed(&mut rt, "note-18", "Not this month");
    click(&mut rt, "cancel-note-18");
    again(&mut rt);
    assert!(has(&rt, "note-18") && has(&rt, "cancel-note-18") && !has(&rt, "button-18-go"));
    click(&mut rt, "cancel-note-18");
    assert!(has(&rt, "button-18-go"));
}

#[test]
fn a_form_card_the_app_cannot_draw_closes_with_a_note_too() {
    for size in SIZES {
        let fake = Arc::new(Fake::console());
        let mut card = every_field();
        card["v"] = json!(2);
        serve(&fake, 10, with_card(card));
        let mut rt = opened(&fake, size, 10);
        assert!(has(&rt, "card-newer-18"));
        click(&mut rt, "close-with-18");
        assert!(disabled(&rt, "close-note-18"));
        click(&mut rt, "cancel-note-18");
        click(&mut rt, "close-with-18");
        typed(&mut rt, "note-18", "Not this month");
        click(&mut rt, "close-note-18");
        assert_eq!(sent(&fake, CLOSE), [json!({"text": "Not this month"})]);
    }
}
