use super::*;
use crate::store::testing::store;

fn note(sender: &str, to: &str, body: &str) -> NewPost {
    NewPost {
        sender: sender.to_string(),
        addressee: Some(to.to_string()),
        kind: PostKind::Note,
        ticket: None,
        reply_to: None,
        body: body.to_string(),
    }
}

fn headed(store: &Store, new: &NewPost, headline: Option<&str>) -> Result<Post, StoreError> {
    store.new_post_headed(new, &[], &[], headline)
}

fn refused(result: Result<Post, StoreError>, words: &str) {
    match result {
        Err(StoreError::Board(why)) => assert!(why.contains(words), "{why}"),
        other => panic!("expected a refusal naming {words:?}, got {other:?}"),
    }
}

const LONG: &str = "First line.\nThe detail behind it.";

#[test]
fn a_roles_post_needs_a_headline_unless_its_body_is_one_short_line() {
    let (store, _clock) = store();
    refused(
        headed(&store, &note("surveyor", "owner", LONG), None),
        "--headline",
    );
    let long_line = "x".repeat(141);
    refused(
        headed(&store, &note("surveyor", "owner", &long_line), None),
        "--headline",
    );
    // A lane is held to the role's rule.
    refused(
        headed(&store, &note("lane-t-3", "surveyor", LONG), None),
        "--headline",
    );
    assert_eq!(store.posts_since(Timestamp(0)).unwrap(), []);

    let given = headed(
        &store,
        &note("surveyor", "owner", LONG),
        Some("Merged the fix"),
    );
    assert_eq!(given.unwrap().headline.as_deref(), Some("Merged the fix"));
    let short = headed(&store, &note("surveyor", "owner", "Merged the fix"), None).unwrap();
    assert_eq!(short.headline.as_deref(), Some("Merged the fix"));
    let at_limit = "y".repeat(140);
    let own = headed(&store, &note("surveyor", "owner", &at_limit), None).unwrap();
    assert_eq!(own.headline.as_deref(), Some(at_limit.as_str()));
    assert_eq!(store.post(own.id).unwrap().headline, own.headline);
}

#[test]
fn a_body_with_surrounding_newlines_or_whitespace_past_the_limit_is_not_its_own_headline() {
    let (store, _clock) = store();
    for body in [
        "First line\n".to_string(),
        "\n\nDone\n\n".to_string(),
        "\nDone".to_string(),
        format!("{} ", "x".repeat(140)),
        format!(" {}", "x".repeat(140)),
    ] {
        refused(
            headed(&store, &note("surveyor", "owner", &body), None),
            "--headline",
        );
    }
    assert_eq!(store.posts_since(Timestamp(0)).unwrap(), []);
}

#[test]
fn a_role_questions_title_over_140_bytes_or_holding_a_newline_is_refused() {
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
    refused(
        headed(&store, &question(&"t".repeat(141)), None),
        "140 bytes",
    );
    refused(headed(&store, &question("two\nlines"), None), "newline");
    assert_eq!(store.posts_since(Timestamp(0)).unwrap(), []);
    let made = headed(&store, &question(&"t".repeat(140)), None).unwrap();
    assert_eq!(made.headline, Some("t".repeat(140)));
}

#[test]
fn a_given_headline_over_140_bytes_blank_or_holding_a_newline_is_refused() {
    let (store, _clock) = store();
    let new = note("surveyor", "owner", LONG);
    refused(headed(&store, &new, Some(&"z".repeat(141))), "140 bytes");
    refused(headed(&store, &new, Some("two\nlines")), "newline");
    refused(headed(&store, &new, Some("  ")), "blank");
    // 141 bytes in 47 characters: counted in bytes, over.
    let wide = "…".repeat(47);
    refused(headed(&store, &new, Some(&wide)), "140 bytes");
    assert_eq!(store.posts_since(Timestamp(0)).unwrap(), []);
}

#[test]
fn a_questions_headline_is_its_title_and_refuses_one_given() {
    let (store, _clock) = store();
    let body = r#"{"topic":"t","keep_list":false,"title":"Which tier?","context":[],"options":[],"recommendation":"r"}"#;
    let question = NewPost {
        kind: PostKind::Question,
        ..note("surveyor", "owner", body)
    };
    refused(headed(&store, &question, Some("Which tier?")), "its title");
    let made = headed(&store, &question, None).unwrap();
    assert_eq!(made.headline.as_deref(), Some("Which tier?"));
}

#[test]
fn the_owners_posts_carry_none() {
    let (store, _clock) = store();
    let made = headed(&store, &note("owner", "surveyor", LONG), None).unwrap();
    assert_eq!(made.headline, None);
    refused(
        headed(&store, &note("owner", "surveyor", LONG), Some("x")),
        "owner",
    );
}

#[test]
fn a_template_is_fitted_not_refused() {
    assert_eq!(fit_headline("one\ntwo"), "one two");
    let fitted = fit_headline(&"é".repeat(100));
    assert!(fitted.len() <= HEADLINE_MAX, "{}", fitted.len());
    assert!(fitted.ends_with('…'));
    assert_eq!(fitted.len(), 136 + "…".len());
    let (store, _clock) = store();
    let alert = NewPost {
        kind: PostKind::Alert,
        ..note(
            "yardd",
            "owner",
            "Main of a/b is red: merges into it are held\nmore",
        )
    };
    let made = headed(&store, &alert, Some(MAIN_RED_HEADLINE)).unwrap();
    assert_eq!(made.headline.as_deref(), Some(MAIN_RED_HEADLINE));
}

#[test]
fn closes_and_events_carry_template_headlines() {
    let (store, _clock) = store();
    let root = headed(&store, &note("owner", "surveyor", "look"), None)
        .unwrap()
        .id;
    let reply = NewPost {
        addressee: None,
        kind: PostKind::Reply,
        reply_to: Some(root),
        ..note("owner", "all", "and you")
    };
    store
        .new_post_headed(&reply, &["flywheel".to_string()], &[], None)
        .unwrap();
    let topic = store.topic(root).unwrap();
    let event = topic
        .replies
        .iter()
        .find(|post| post.kind == PostKind::Event)
        .unwrap();
    assert_eq!(event.headline.as_deref(), Some("flywheel added by owner"));
    let closed = store.close_topic(root, "owner", None).unwrap();
    assert_eq!(closed.headline.as_deref(), Some("You closed this"));

    let other = headed(&store, &note("flywheel", "surveyor", "x"), None)
        .unwrap()
        .id;
    let closed = store.close_topic(other, "flywheel", Some(LONG)).unwrap();
    assert_eq!(closed.headline.as_deref(), Some("flywheel closed this"));
    let third = headed(&store, &note("flywheel", "surveyor", "y"), None)
        .unwrap()
        .id;
    let noted = NewPost {
        addressee: None,
        kind: PostKind::Reply,
        reply_to: Some(third),
        ..note("surveyor", "all", "noted")
    };
    store.new_post(&noted).unwrap();
    let closed = store
        .close_topic(third, "surveyor", Some("Done here"))
        .unwrap();
    assert_eq!(closed.headline.as_deref(), Some("Done here"));
    assert_eq!(closed_headline("yardd", None), "This thread is closed");
}
