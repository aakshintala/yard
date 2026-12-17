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
    // The owner's posts are held to the same rule.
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
fn a_first_line_over_140_bytes_or_blank_is_refused_and_nothing_is_written() {
    let (store, _clock) = store();
    for sender in ["surveyor", "owner", "lane-t-3"] {
        let to = if sender == "owner" {
            "surveyor"
        } else {
            "owner"
        };
        let long = format!("{}\nThe rest.", "x".repeat(141));
        refused(store.new_post(&note(sender, to, &long)), "140 bytes");
    }
    // 141 bytes in 47 characters: counted in bytes, over.
    refused(
        store.new_post(&note("surveyor", "owner", &"…".repeat(47))),
        "140 bytes",
    );
    refused(
        store.new_post(&note("surveyor", "owner", "\n\nDone")),
        "blank",
    );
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
    // A template longer than 140 bytes is cut, not refused.
    let long = "w".repeat(200);
    let made = store.new_post_headed(&alert, &[], &long).unwrap();
    assert_eq!(made.headline(), fit_headline(&long));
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
