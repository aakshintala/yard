//! Sending a reply, and a reply whose answer was lost being read back before it is sent again.

use super::*;

#[test]
fn a_reply_finishing_while_its_thread_is_kept_allows_another_reply() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(200, r#"{"ok":true,"text":"Sent","post":99}"#);
    let mut rt = crate::ui::channel::tests::opened(&fake, MAC, "channel-identities");
    rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
    until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
    fake.hold_writes();
    rt.update(|st, _| {
        set_draft(st, "First");
        send(st, 10);
        crate::ui::channel::open(
            st,
            crate::ui::channel::Place::Channel(
                crate::client::topics::Channel::General,
                "General".into(),
            ),
        );
    });
    fake.release_writes();
    until(&mut rt, |st| st.going.is_empty());
    rt.update(|st, _| {
        crate::ui::channel::open(
            st,
            crate::ui::channel::Place::Channel(
                crate::client::topics::Channel::Work("identities".into()),
                "identities".into(),
            ),
        )
    });
    until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
    assert!(
        !read(&mut rt, |st| shown(st).unwrap().sending),
        "the reply box is available again"
    );
    rt.update(|st, _| {
        set_draft(st, "Second");
        send(st, 10);
    });
    until(&mut rt, |st| shown(st).is_some_and(|t| !t.sending));
    assert_eq!(writes(&fake, 10, "reply").len(), 2);
}

#[test]
fn send_writes_the_reply_and_clears_the_draft() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(200, r#"{"ok":true,"text":"Sent","post":99}"#);
    let mut rt = opened(&fake, PHONE, 10);
    type_reply(&mut rt, "Yes");
    assert!(has(&rt, "send"));
    crate::ui_tests::tap(&mut rt, "send");
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| !t.sending && t.draft.text.is_empty())
    });
    let written = fake.written();
    let replies: Vec<_> = written
        .iter()
        .filter(|w| w.1.ends_with("/api/topics/10/reply"))
        .collect();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].0, Method::Json);
    assert_eq!(kept_draft(&mut rt, 10), None);
}

#[test]
fn command_r_quotes_the_last_post_and_the_reply_carries_it() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(200, r#"{"ok":true,"text":"Sent","post":99}"#);
    let mut rt = opened(&fake, PHONE, 10);
    let last = read(&mut rt, |st| match shown(st).map(|t| &t.read) {
        Some(Read::Ready(th)) => th
            .posts
            .iter()
            .rev()
            .find(|p| p.kind != "event")
            .map(|p| p.id),
        _ => None,
    })
    .expect("a post to quote");
    assert!(!has(&rt, "quoting"));
    rt.update(quote_last);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "quoting"), "the box shows what it answers");
    assert_eq!(
        read(&mut rt, |st| shown(st).and_then(|t| t.quoting)),
        Some(last)
    );
    type_reply(&mut rt, "Yes");
    crate::ui_tests::tap(&mut rt, "send");
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| !t.sending && t.draft.text.is_empty())
    });
    assert_eq!(writes(&fake, 10, "reply")[0]["reply_to"], last);
    assert_eq!(
        read(&mut rt, |st| shown(st).and_then(|t| t.quoting)),
        None,
        "sent: no longer quoted"
    );
    // Clear drops the quote and the reply answers the thread.
    rt.update(quote_last);
    rt.frame(1.0 / 60.0);
    crate::ui_tests::tap(&mut rt, "quoting-clear");
    assert_eq!(read(&mut rt, |st| shown(st).and_then(|t| t.quoting)), None);
}

#[test]
fn words_typed_while_a_reply_is_going_are_not_lost_when_it_is_taken() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    rt.update(|st, _| {
        set_draft(st, "A");
        send(st, 10);
        // The owner goes on typing before the console answers.
        set_draft(st, "AB");
    });
    until(&mut rt, |st| shown(st).is_some_and(|t| !t.sending));
    assert_eq!(writes(&fake, 10, "reply").len(), 1);
    assert_eq!(draft_text(&mut rt), "AB");
    assert_eq!(kept_draft(&mut rt, 10).as_deref(), Some("AB"));
}

#[test]
fn a_reply_taken_after_the_owner_left_forgets_the_kept_draft() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    rt.update(|st, _| {
        set_draft(st, "On its way");
        send(st, 10);
        crate::ui::back(st);
    });
    until(&mut rt, |st| {
        st.prefs.get::<String>(&draft_key(KEPT, 10)).is_none()
    });
    rt.update(|st, _| open(st, KEPT.into(), 10, "Again".into()));
    assert_eq!(draft_text(&mut rt), "");
    assert_eq!(writes(&fake, 10, "reply").len(), 1);
}

#[test]
fn a_reply_with_no_answer_that_yardd_stored_is_read_back_and_not_sent_again() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    fake.lose_writes(true);
    fake.after_write(
        "POST /api/topics/10/reply",
        "/api/topics/10",
        with_owner_post("Yes", crate::ui_tests::NOW + 1000),
    );
    type_reply(&mut rt, "Yes");
    crate::ui_tests::tap(&mut rt, "send");
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| t.idle() && !t.sending && t.unsure.is_none())
    });
    assert_eq!(
        draft_text(&mut rt),
        "",
        "the post is there: the draft is done with"
    );
    assert!(has(&rt, "post-99"));
    assert!(!texts(&rt).contains(&"This may not have sent.".to_owned()));
    assert_eq!(writes(&fake, 10, "reply").len(), 1, "nothing is sent again");
}

#[test]
fn a_reply_with_no_answer_that_never_arrived_keeps_the_draft_under_a_line_and_sends_again_on_a_press()
 {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    fake.lose_writes(false);
    type_reply(&mut rt, "Yes");
    crate::ui_tests::tap(&mut rt, "send");
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| {
            t.idle() && !t.sending && t.unsure.as_ref().is_some_and(|u| u.check == Check::Missing)
        })
    });
    rt.frame(1.0 / 60.0);
    assert!(texts(&rt).contains(&"This may not have sent.".to_owned()));
    assert_eq!(draft_text(&mut rt), "Yes");
    assert!(
        read(&mut rt, |st| !shown(st).unwrap().checking()),
        "Send is offered"
    );
    fake.answer_writes(200, r#"{"ok":true}"#);
    crate::ui_tests::tap(&mut rt, "send");
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| t.idle() && t.draft.text.is_empty())
    });
    assert_eq!(writes(&fake, 10, "reply").len(), 1);
}

#[test]
fn a_read_back_that_fails_keeps_send_off_and_the_next_read_tries_again() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    fake.lose_writes(true);
    type_reply(&mut rt, "Yes");
    // No read can be made either.
    fake.serve("/api/topics/10", "not json");
    crate::ui_tests::tap(&mut rt, "send");
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| {
            t.idle() && !t.sending && t.unsure.as_ref().is_some_and(|u| u.check == Check::Failed)
        })
    });
    rt.frame(1.0 / 60.0);
    assert!(texts(&rt).contains(&"This may not have sent.".to_owned()));
    assert!(
        read(&mut rt, |st| shown(st).unwrap().checking()),
        "Send stays off"
    );
    // The thread reads again, and holds the post.
    fake.serve(
        "/api/topics/10",
        with_owner_post("Yes", crate::ui_tests::NOW + 1000),
    );
    rt.update(|st, _| refresh(st, 10));
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| t.idle() && t.unsure.is_none())
    });
    assert_eq!(draft_text(&mut rt), "");
}

#[test]
fn a_reply_yardd_took_whose_answer_was_lost_is_not_posted_again_by_a_press_before_the_read_back_finds_it()
 {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    fake.lose_writes(true);
    type_reply(&mut rt, "Yes");
    // The thread cannot be read yet, so the read-back has not seen the post.
    fake.serve("/api/topics/10", "not json");
    crate::ui_tests::tap(&mut rt, "send");
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| {
            t.idle() && !t.sending && t.unsure.as_ref().is_some_and(|u| u.check == Check::Failed)
        })
    });
    rt.frame(1.0 / 60.0);
    for _ in 0..2 {
        crate::ui_tests::tap(&mut rt, "send");
        rt.frame(1.0 / 60.0);
    }
    rt.update(|st, _| send(st, 10));
    assert!(
        !read(&mut rt, |st| shown(st).unwrap().sending),
        "a press does nothing"
    );
    assert_eq!(writes(&fake, 10, "reply").len(), 1, "no second post");
    assert_eq!(draft_text(&mut rt), "Yes");
    // The read-back reads the thread and finds the post.
    fake.serve(
        "/api/topics/10",
        with_owner_post("Yes", crate::ui_tests::NOW + 1000),
    );
    rt.update(|st, _| refresh(st, 10));
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| t.idle() && t.unsure.is_none())
    });
    assert_eq!(draft_text(&mut rt), "");
    assert!(has(&rt, "post-99"));
    assert_eq!(writes(&fake, 10, "reply").len(), 1, "still one post");
}

#[test]
fn a_reply_lost_after_the_owner_left_is_still_held_until_a_read_back_finds_it() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    fake.lose_writes(true);
    fake.after_write(
        "POST /api/topics/10/reply",
        "/api/topics/10",
        with_owner_post("Yes", crate::ui_tests::NOW + 1000),
    );
    rt.update(|st, _| {
        set_draft(st, "Yes");
        send(st, 10);
        crate::ui::back(st);
    });
    // The answer is lost with no thread open to hear it.
    until(&mut rt, |st| {
        crate::prefs::get::<Unsure>(&st.prefs, &unsure_key(KEPT, 10)).is_some()
    });
    assert_eq!(kept_draft(&mut rt, 10).as_deref(), Some("Yes"));
    rt.update(|st, _| open(st, KEPT.into(), 10, "Again".into()));
    assert!(
        read(&mut rt, |st| shown(st).unwrap().checking()),
        "Send is held on reopening"
    );
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| t.idle() && t.unsure.is_none())
    });
    assert_eq!(
        draft_text(&mut rt),
        "",
        "the post is there: the draft is done with"
    );
    assert_eq!(kept_draft(&mut rt, 10), None);
    assert_eq!(writes(&fake, 10, "reply").len(), 1);
}

/// Sends "Yes" from thread 10 and opens the thread again before the send's answer can
/// arrive: the answer lands on a later frame than this update.
fn send_and_reopen(rt: &mut Runtime<State>) {
    rt.update(|st, _| {
        set_draft(st, "Yes");
        send(st, 10);
        crate::ui::back(st);
        open(st, KEPT.into(), 10, "Again".into());
        let t = find(st, 10).unwrap();
        assert!(
            t.sending && t.unsure.is_some(),
            "the reopened screen starts with Send held"
        );
        // A press on the reopened screen before the answer posts nothing.
        send(st, 10);
    });
}

#[test]
fn a_screen_reopened_before_a_lost_answer_of_a_reply_yardd_stored_holds_send_and_finds_it() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    fake.lose_writes(true);
    fake.after_write(
        "POST /api/topics/10/reply",
        "/api/topics/10",
        with_owner_post("Yes", crate::ui_tests::NOW + 1000),
    );
    send_and_reopen(&mut rt);
    rt.frame(1.0 / 60.0);
    assert!(send_disabled(&mut rt), "Send is held");
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| t.idle() && !t.sending && t.unsure.is_none())
    });
    assert!(has(&rt, "post-99"), "the read-back found the post");
    assert_eq!(draft_text(&mut rt), "");
    assert!(
        read(&mut rt, |st| crate::prefs::get::<Unsure>(
            &st.prefs,
            &unsure_key(KEPT, 10)
        )
        .is_none()),
        "the kept send is settled"
    );
    rt.update(|st, _| send(st, 10));
    rt.frame(1.0 / 60.0);
    assert_eq!(
        writes(&fake, 10, "reply").len(),
        1,
        "a second press posts nothing"
    );
}

#[test]
fn a_screen_reopened_before_a_lost_answer_of_a_reply_yardd_lost_offers_send_again_with_the_draft() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    fake.lose_writes(false);
    send_and_reopen(&mut rt);
    rt.frame(1.0 / 60.0);
    assert!(send_disabled(&mut rt), "Send is held");
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| {
            t.idle() && !t.sending && t.unsure.as_ref().is_some_and(|u| u.check == Check::Missing)
        })
    });
    rt.frame(1.0 / 60.0);
    assert!(texts(&rt).contains(&"This may not have sent.".to_owned()));
    assert_eq!(draft_text(&mut rt), "Yes");
    assert!(!send_disabled(&mut rt), "Send is offered again");
    fake.answer_writes(200, r#"{"ok":true}"#);
    crate::ui_tests::tap(&mut rt, "send");
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| t.idle() && t.draft.text.is_empty())
    });
    assert_eq!(writes(&fake, 10, "reply").len(), 1, "the retry posts once");
}
