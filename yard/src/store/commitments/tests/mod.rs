//! Shared commitment test helpers and test modules. Edit for shared test setup.

use std::time::Duration;

use serde_json::json;

use super::*;
use crate::store::testing::{store, ticket};
use crate::store::{Held, PostFilter};

const CAP: u32 = 30;
const BUDGET: Option<u64> = Some(1_000_000);

fn note(store: &Store, from: &str, to: &str, ticket: Option<TicketId>) -> Post {
    store
        .new_post(&crate::store::NewPost {
            sender: from.into(),
            addressee: Some(to.into()),
            kind: PostKind::Post,
            ticket,
            reply_to: None,
            body: "hi".into(),
        })
        .unwrap()
}

fn parked(reason: &str) -> serde_json::Value {
    json!({"step": "build", "reason": reason, "seen": "x", "logs": []})
}

fn due(store: &Store, role: &str) -> Vec<Post> {
    store
        .read_posts(&PostFilter {
            addressee: role,
            after: 0,
            kind: Some(PostKind::Due),
            open_questions: false,
        })
        .unwrap()
}

/// A due post's text under its headline line and the blank line.
fn below(post: &Post) -> &str {
    post.body
        .split_once("\n\n")
        .map_or(&post.body[..], |(_, rest)| rest)
}

fn count(store: &Store) -> i64 {
    store
        .conn
        .query_row("SELECT count(*) FROM commitments", [], |row| row.get(0))
        .unwrap()
}

mod events;
mod operations;
mod repeating;

fn state(store: &Store, id: i64) -> CommitmentState {
    store
        .conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM commitments WHERE id = ?1"),
            [id],
            row_commitment,
        )
        .unwrap()
        .state
}
