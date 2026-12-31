use super::*;
use crate::store::testing::store;

fn note(sender: &str, to: &str, body: &str) -> NewPost {
    NewPost {
        sender: sender.to_string(),
        addressee: Some(to.to_string()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: body.to_string(),
    }
}

fn refused(result: Result<Post, StoreError>, words: &str) {
    match result {
        Err(StoreError::Board(why)) => assert!(why.contains(words), "{why}"),
        other => panic!("expected a refusal naming {words:?}, got {other:?}"),
    }
}

const LONG: &str = "First line.\nThe detail behind it.";

#[test]
fn a_posts_first_line_is_its_headline() {
    let (store, _clock) = store();
    let made = store.new_post(&note("surveyor", "owner", LONG)).unwrap();
    assert_eq!(made.headline(), "First line.");
    assert_eq!(made.body, LONG, "the body is kept whole");
    assert_eq!(store.post(made.id).unwrap().headline(), "First line.");
    let owner = store
        .new_post(&note("owner", "surveyor", "Merge it"))
        .unwrap();
    assert_eq!(owner.headline(), "Merge it");
    let at_limit = "y".repeat(140);
    let own = store
        .new_post(&note("surveyor", "owner", &at_limit))
        .unwrap();
    assert_eq!(own.headline(), at_limit);
}

#[test]
fn a_roles_or_lanes_long_first_line_is_stored_whole_and_its_headline_fitted() {
    let (store, _clock) = store();
    let long = format!("{}\nThe rest.", "x".repeat(141));
    // 141 bytes in 47 characters: counted in bytes, over.
    let wide = "…".repeat(47);
    for sender in ["surveyor", "lane-t-3"] {
        for body in [&long, &wide] {
            let made = store.new_post(&note(sender, "owner", body)).unwrap();
            let stored = store.post(made.id).unwrap();
            assert_eq!(&stored.body, body, "the body is stored whole");
            let first = body.lines().next().unwrap();
            assert_eq!(stored.headline(), fit_headline(first));
            assert!(stored.headline().len() <= HEADLINE_MAX);
            assert!(stored.headline().ends_with('…'));
        }
    }
}

#[test]
fn a_blank_post_is_refused_and_nothing_is_written() {
    let (store, _clock) = store();
    for sender in ["surveyor", "lane-t-3", "owner"] {
        let blank = store.new_post(&note(sender, "owner", " \n\t\n"));
        assert!(matches!(blank, Err(StoreError::BlankPost)), "{blank:?}");
    }
    assert_eq!(store.posts_since(Timestamp(0)).unwrap(), []);
}

#[test]
fn a_questions_headline_is_its_title_held_to_140_bytes() {
    let (store, _clock) = store();
    let question = |title: &str| NewPost {
        kind: PostKind::Question,
        ..note(
            "surveyor",
            "owner",
            &serde_json::json!({
                "topic": "t", "keep_list": false, "title": title,
                "context": [], "options": [], "recommendation": "r"
            })
            .to_string(),
        )
    };
    refused(store.new_post(&question(&"t".repeat(141))), "140 bytes");
    assert_eq!(store.posts_since(Timestamp(0)).unwrap(), []);
    let made = store.new_post(&question(&"t".repeat(140))).unwrap();
    assert_eq!(made.headline(), "t".repeat(140));
}

#[test]
fn a_template_is_fitted_not_refused_and_written_as_the_first_line() {
    assert_eq!(fit_headline("one\ntwo"), "one two");
    assert_eq!(fit_headline("one\r\ntwo"), "one  two");
    assert_eq!(
        fit_headline(&format!("{}\r\n{}", "x".repeat(135), "z".repeat(4000))),
        format!("{}…", "x".repeat(135))
    );
    assert_eq!(
        fit_headline(&format!("{}é{}", "x".repeat(136), "z".repeat(4000))),
        format!("{}…", "x".repeat(136))
    );
    assert_eq!(
        fit_headline(&format!("  {}  ", "x".repeat(140))),
        "x".repeat(140)
    );
    let fitted = fit_headline(&"é".repeat(100));
    assert!(fitted.len() <= HEADLINE_MAX, "{}", fitted.len());
    assert!(fitted.ends_with('…'));
    assert_eq!(fitted.len(), 136 + "…".len());
    let (store, _clock) = store();
    let alert = NewPost {
        kind: PostKind::Alert,
        ..note("yardd", "owner", "The check failed on abc.")
    };
    let made = store
        .new_post_headed(&alert, &[], MAIN_RED_HEADLINE)
        .unwrap();
    assert_eq!(made.headline(), MAIN_RED_HEADLINE);
    assert_eq!(
        made.body,
        format!("{MAIN_RED_HEADLINE}\n\nThe check failed on abc.")
    );
    // A template longer than 70 characters is cut, not refused.
    let long = "w".repeat(200);
    let made = store.new_post_headed(&alert, &[], &long).unwrap();
    assert_eq!(made.headline(), fit_template(&long));
    // A body already led by its headline is not led twice.
    let led = NewPost {
        kind: PostKind::Alert,
        ..note("yardd", "owner", "Same line\n\nMore.")
    };
    let made = store.new_post_headed(&led, &[], "Same line").unwrap();
    assert_eq!(made.body, "Same line\n\nMore.");
}

#[test]
fn a_resolution_is_an_event_whose_headline_is_its_text() {
    let (store, _clock) = store();
    let root = store
        .new_post(&note("flywheel", "surveyor", "look"))
        .unwrap()
        .id;
    let resolved = store
        .resolve_topic(root, crate::store::YARDD, Some("The cause ended"))
        .unwrap();
    assert_eq!(resolved.kind, PostKind::Event);
    assert!(crate::store::resolves(&resolved));
    assert_eq!(resolved.headline(), "The cause ended");
    let other = store
        .new_post(&note("flywheel", "surveyor", "x"))
        .unwrap()
        .id;
    assert_eq!(
        store
            .resolve_topic(other, crate::store::YARDD, None)
            .unwrap()
            .headline(),
        "Resolved"
    );
}

#[test]
fn an_owners_post_with_a_300_byte_first_line_is_stored_not_refused() {
    let (store, _clock) = store();
    let long = format!("{}\nThe rest.", "x".repeat(300));
    let made = store
        .new_post(&note("owner", "surveyor", &long))
        .expect("the owner's post is never refused for its headline");
    assert_eq!(made.body, long);
    assert_eq!(made.headline(), fit_headline(&"x".repeat(300)));
}

#[test]
fn a_posts_leading_blank_lines_are_dropped_so_the_first_non_blank_line_heads_it() {
    let (store, _clock) = store();
    for (sender, to) in [("owner", "surveyor"), ("surveyor", "owner")] {
        let made = store
            .new_post(&note(sender, to, "\n  \nMerge it\n\nThen tell me.\n\n"))
            .unwrap();
        assert_eq!(made.body, "Merge it\n\nThen tell me.\n\n");
        assert_eq!(made.headline(), "Merge it");
        assert_eq!(store.post(made.id).unwrap().headline(), "Merge it");
    }
}

#[test]
fn a_long_question_title_is_fitted_on_read() {
    // The owner writes no questions (a question is a root to the owner), so
    // a long title is read here from a role's question rewritten in hand.
    let (store, _clock) = store();
    let body = |title: &str| {
        serde_json::json!({
            "topic": "t", "keep_list": false, "title": title,
            "context": [], "options": [], "recommendation": "r"
        })
        .to_string()
    };
    let mut made = store
        .new_post(&NewPost {
            kind: PostKind::Question,
            ..note("surveyor", "owner", &body("Short"))
        })
        .unwrap();
    let title = "q".repeat(200);
    made.body = body(&title);
    assert_eq!(made.headline(), fit_headline(&title));
}

#[test]
fn an_owners_question_with_a_long_title_is_stored_and_a_roles_is_refused() {
    let (store, _clock) = store();
    let title = "q".repeat(200);
    let body = serde_json::json!({
        "topic": "t", "keep_list": false, "title": title,
        "context": [], "options": [], "recommendation": "r"
    })
    .to_string();
    let question = |sender: &str| NewPost {
        kind: PostKind::Question,
        ..note(sender, "owner", &body)
    };
    let made = store.new_post(&question("owner")).unwrap();
    assert_eq!(made.body, body, "the body is stored whole");
    assert_eq!(made.headline(), fit_headline(&title));
    assert_eq!(
        store.post(made.id).unwrap().headline(),
        fit_headline(&title)
    );
    assert!(store.new_post(&question("surveyor")).is_err());
}
