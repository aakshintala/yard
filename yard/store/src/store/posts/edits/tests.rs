//! Post edit refusals, atomic revisions and the history readers consume.

use super::*;
use crate::store::testing::store;
use std::sync::{Arc, Barrier};
use std::time::Duration;

fn new(sender: &str, kind: PostKind, body: &str) -> NewPost {
    NewPost {
        sender: sender.into(),
        addressee: Some("owner".into()),
        kind,
        ticket: None,
        reply_to: None,
        body: body.into(),
    }
}

fn code(result: Result<Post, StoreError>) -> &'static str {
    match result {
        Err(StoreError::PostEdit { code, .. }) => code,
        other => panic!("expected edit refusal, got {other:?}"),
    }
}

#[test]
fn edits_keep_old_text_and_metadata_without_new_posts_or_delivery_changes() {
    let (store, clock) = store();
    let post = store
        .new_post(&new("surveyor", PostKind::Post, "first"))
        .unwrap();
    assert_eq!(post.revision, 1);
    assert!(!post.edited);
    assert!(store.post_history(post.id).unwrap().is_empty());
    let subscriptions = store.subscribers(post.id).unwrap();
    // All delivery-related tables stay byte-for-byte the same across edits.
    let snapshot = || {
        [
            "posts",
            "subscriptions",
            "post_recipients",
            "reads",
            "activations",
            "sends",
            "commitments",
        ]
        .map(|table| {
            let mut stmt = store
                .conn
                .prepare(&format!("SELECT * FROM {table}"))
                .unwrap();
            let n = stmt.column_count();
            stmt.query_map([], |row| {
                (0..n)
                    .map(|i| row.get::<_, rusqlite::types::Value>(i))
                    .collect::<Result<Vec<_>, _>>()
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
        })
    };
    let before = snapshot();
    clock.advance(Duration::from_millis(10));
    let edited_at = store.now();
    let changed = store.edit_post(post.id, 1, "surveyor", "second").unwrap();
    assert_eq!(changed.revision, 2);
    assert!(changed.edited);
    assert_eq!(changed.at, post.at);
    let mut expected = post.clone();
    expected.body = "second".into();
    expected.revision = 2;
    expected.edited = true;
    assert_eq!(changed, expected);
    assert_eq!(store.last_post_id().unwrap(), post.id);
    assert_eq!(store.subscribers(post.id).unwrap(), subscriptions);
    let after = snapshot();
    assert_eq!(&before[1..], &after[1..]);
    assert_eq!(before[0].len(), after[0].len());
    let event: String = store
        .conn
        .query_row("SELECT payload FROM post_events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        serde_json::from_str::<PostEdit>(&event).unwrap(),
        PostEdit {
            post: post.id,
            revision: 2,
            replaced_text: "first".into(),
            by: "surveyor".into(),
            at: edited_at,
        }
    );
    clock.advance(Duration::from_millis(10));
    store.edit_post(post.id, 2, "surveyor", "third").unwrap();
    let history = store.post_history(post.id).unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(
        history[0],
        PostVersion {
            revision: 1,
            text: "first".into(),
            by: "surveyor".into(),
            at: edited_at
        }
    );
    assert_eq!(history[1].revision, 2);
    assert_eq!(history[1].text, "second");
    assert_eq!(history[1].at, store.now());
    assert_eq!(store.topic(post.id).unwrap().root.body, "third");
    assert!(
        store
            .conn
            .execute("UPDATE post_events SET at = 0", [])
            .is_err()
    );
    assert!(store.conn.execute("DELETE FROM post_events", []).is_err());
}

#[test]
fn every_protected_post_refuses_and_keeps_its_text_and_revision() {
    let (store, _) = store();
    let cases = [
        ("surveyor", PostKind::Decision, "not ratified"),
        ("surveyor", PostKind::Decision, "ratified decision"),
        ("surveyor", PostKind::Post, "RATIFIED P-1\nconditions"),
        ("surveyor", PostKind::Post, "RATIFIED"),
        ("owner", PostKind::Answer, "owner answer to question"),
        ("yardd", PostKind::Post, "daemon words"),
        ("yardd", PostKind::Event, "daemon event"),
    ];
    for (sender, kind, text) in cases {
        let mut input = new(sender, kind, text);
        if matches!(kind, PostKind::Answer | PostKind::Event) {
            input.reply_to = Some(
                store
                    .insert_old_post(&new("surveyor", PostKind::Question, "question"))
                    .unwrap()
                    .id,
            );
        }
        let post = store.insert_old_post(&input).unwrap();
        let post = store.post(post.id).unwrap();
        assert_eq!(
            code(store.edit_post(post.id, 1, sender, "replacement")),
            "protected"
        );
        assert_eq!(store.post(post.id).unwrap(), post);
        assert!(store.post_history(post.id).unwrap().is_empty());
    }
    for column in ["card", "card_answer"] {
        let post = store
            .new_post(&new("surveyor", PostKind::Post, "card host"))
            .unwrap();
        store
            .conn
            .execute(
                &format!("UPDATE posts SET {column} = '{{}}' WHERE id = ?1"),
                [post.id],
            )
            .unwrap();
        assert_eq!(
            code(store.edit_post(post.id, 1, "surveyor", "replacement")),
            "protected"
        );
        assert_eq!(store.post(post.id).unwrap().revision, 1);
        assert!(store.post_history(post.id).unwrap().is_empty());
    }
}

#[test]
fn author_no_change_blank_size_question_and_missing_refusals_write_nothing() {
    let (store, _) = store();
    let post = store
        .new_post(&new("surveyor", PostKind::Post, "first"))
        .unwrap();
    assert_eq!(
        code(store.edit_post(post.id, 1, "flywheel", "replacement")),
        "author"
    );
    assert_eq!(
        code(store.edit_post(post.id, 1, "surveyor", "first")),
        "no_change"
    );
    assert!(matches!(
        store.edit_post(post.id, 1, "surveyor", " \n"),
        Err(StoreError::BlankPost)
    ));
    let max = crate::store::cards::POST_MAX_BYTES;
    let large = format!("headline\n{}", "é".repeat(max / 2));
    assert_eq!(
        code(store.edit_post(post.id, 1, "surveyor", &large)),
        "size"
    );
    assert!(matches!(
        store.edit_post(99999, 1, "surveyor", "replacement"),
        Err(StoreError::NoPost(_))
    ));
    assert!(matches!(
        store.post_history(99999),
        Err(StoreError::NoPost(_))
    ));
    assert_eq!(store.post(post.id).unwrap(), post);
    assert!(store.post_history(post.id).unwrap().is_empty());
    let limit = format!("h\n{}", "x".repeat(max - 2));
    assert_eq!(
        store
            .edit_post(post.id, 1, "surveyor", &limit)
            .unwrap()
            .body
            .len(),
        max
    );
    let question = store.insert_old_post(&new("surveyor", PostKind::Question,
        r#"{"topic":"t","keep_list":false,"title":"Question","context":[],"options":[],"recommendation":"r"}"#)).unwrap();
    assert!(matches!(
        store.edit_post(question.id, 1, "surveyor", "not JSON"),
        Err(StoreError::Board(_))
    ));
    let body = question.body.replace("Question", "Changed question");
    assert_eq!(
        store
            .edit_post(question.id, 1, "surveyor", &body)
            .unwrap()
            .body,
        body
    );
}

#[test]
fn edits_redact_and_identical_redacted_text_is_no_change() {
    let (store, _) = store();
    let store = store.with_redactor(Known::new(vec!["test-secret".into()], None, vec![]));
    let post = store
        .new_post(&new("surveyor", PostKind::Post, "original test-secret"))
        .unwrap();
    assert_eq!(post.body, "original [secret removed]");
    assert_eq!(
        code(store.edit_post(post.id, 1, "surveyor", "original test-secret")),
        "no_change"
    );
    let changed = store
        .edit_post(post.id, 1, "surveyor", "changed test-secret")
        .unwrap();
    assert_eq!(changed.body, "changed [secret removed]");
    assert_eq!(
        store.post_history(post.id).unwrap()[0].text,
        "original [secret removed]"
    );
    let owner = store
        .new_post(&new("owner", PostKind::Post, "text"))
        .unwrap();
    assert_eq!(
        store
            .edit_post(owner.id, 1, "owner", "\n\nchanged")
            .unwrap()
            .body,
        "changed"
    );
}

#[test]
fn text_edits_keep_attachments_and_allow_an_attachment_only_post() {
    let dir = crate::store::testing::TempDir::new("post-edits", "files");
    let clock = Arc::new(crate::values::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&dir.join("yard.db"), clock).unwrap();
    let limits = crate::store::FileLimits {
        floor_bytes: 0,
        ..Default::default()
    };
    let file = store
        .add_file("note.txt", b"attachment", "surveyor", &limits)
        .unwrap();
    let post = store
        .new_post_files(
            &new("surveyor", PostKind::Post, "caption"),
            &[],
            &[file.id],
            "surveyor",
            None,
        )
        .unwrap();
    let before = store.post_files(&[post.id]).unwrap();
    store.edit_post(post.id, 1, "surveyor", "").unwrap();
    assert_eq!(store.post_files(&[post.id]).unwrap(), before);
    assert_eq!(store.file_bytes(&file).unwrap(), b"attachment");
    assert_eq!(store.post_history(post.id).unwrap()[0].text, "caption");
}

#[test]
fn a_history_write_failure_rolls_back_the_text_and_revision() {
    let (store, _) = store();
    let post = store
        .new_post(&new("surveyor", PostKind::Post, "original"))
        .unwrap();
    store.conn.execute_batch("CREATE TRIGGER refuse_edit_history BEFORE INSERT ON post_events BEGIN SELECT RAISE(ABORT, 'test history failure'); END;").unwrap();
    assert!(store.edit_post(post.id, 1, "surveyor", "changed").is_err());
    assert_eq!(store.post(post.id).unwrap(), post);
    assert!(store.post_history(post.id).unwrap().is_empty());
}

#[test]
fn concurrent_edits_at_one_revision_have_one_winner_and_one_conflict() {
    let dir = crate::store::testing::TempDir::new("post-edits", "race");
    let path = dir.join("yard.db");
    let clock = Arc::new(crate::values::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&path, clock.clone()).unwrap();
    let post = store
        .new_post(&new("surveyor", PostKind::Post, "original"))
        .unwrap();
    let barrier = Arc::new(Barrier::new(3));
    let handles = ["one", "two"].map(|text| {
        let path = path.clone();
        let clock = clock.clone();
        let barrier = barrier.clone();
        std::thread::spawn(move || {
            let store = Store::open(&path, clock).unwrap();
            barrier.wait();
            store.edit_post(post.id, 1, "surveyor", text)
        })
    });
    barrier.wait();
    let results = handles.map(|h| h.join().unwrap());
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    let current = store.post(post.id).unwrap();
    assert_eq!(current.revision, 2);
    let conflict = results.into_iter().find_map(Result::err).unwrap();
    assert!(
        matches!(conflict, StoreError::PostRevision { revision: 2, text, .. } if text == current.body)
    );
    assert_eq!(store.post_history(post.id).unwrap().len(), 1);
    assert_eq!(store.post_history(post.id).unwrap()[0].text, "original");
}

#[test]
fn an_edit_takes_a_long_first_line_and_holds_a_roles_question_title_to_140_bytes() {
    let (store, _) = store();
    let post = store
        .new_post(&new("surveyor", PostKind::Post, "first"))
        .unwrap();
    let long = "x".repeat(141);
    let edited = store
        .edit_post(post.id, 1, "surveyor", &format!("\n{long}\nThe rest."))
        .unwrap();
    assert_eq!(edited.body, format!("{long}\nThe rest."));
    assert_eq!(edited.headline(), crate::store::fit_headline(&long));

    let question = |title: &str| {
        serde_json::json!({
            "topic": "t", "keep_list": false, "title": title,
            "context": [], "options": [], "recommendation": "r"
        })
        .to_string()
    };
    let asked = store
        .new_post(&NewPost {
            addressee: Some("owner".into()),
            ..new("surveyor", PostKind::Question, &question("Short"))
        })
        .unwrap();
    match store.edit_post(asked.id, 1, "surveyor", &question(&long)) {
        Err(StoreError::Board(why)) => assert!(why.contains("140 bytes"), "{why}"),
        other => panic!("expected the title refusal, got {other:?}"),
    }
    assert_eq!(store.post(asked.id).unwrap(), asked);
}
