//! `GET /api/topics/{id}`: one thread, and `POST /api/topics/{id}/reply`: the owner's reply in it.

use serde::Deserialize;

use super::picture::{WriteError, write};
use super::{Fetch, Method, ReadError};

/// `GET <origin>/api/topics/<id>`.
pub fn get(fetch: &dyn Fetch, origin: &str, id: u64) -> Result<Thread, ReadError> {
    super::read(fetch, &format!("{origin}/api/topics/{id}"))
}

/// `GET <origin>/api/topics/<id>?q=<words>`: the thread, with the posts that hold `words` in
/// `matches` (console-api.md, Amendment 2026-12-06 (11)).
pub fn find(fetch: &dyn Fetch, origin: &str, id: u64, words: &str) -> Result<Thread, ReadError> {
    let q = super::topics::escape(words.trim());
    super::read(fetch, &format!("{origin}/api/topics/{id}?q={q}"))
}

/// `POST <origin>/api/topics/<id>/reply` with `text`, quoting nothing.
pub fn reply(
    fetch: &dyn Fetch,
    origin: &str,
    id: u64,
    text: &str,
    files: &[u64],
) -> Result<(), WriteError> {
    let body = serde_json::json!({
        "text": text, "reply_to": null, "tags": [], "cc": [], "files": files,
    });
    let url = format!("{origin}/api/topics/{id}/reply");
    write(fetch, Method::Json, &url, body.to_string().as_bytes()).map(|_| ())
}

/// `POST <origin>/api/topics/<id>/seen` with the newest post the owner has seen: the thread is
/// then read, and `yardd` stops marking it unread.
pub fn seen(fetch: &dyn Fetch, origin: &str, id: u64, post: u64) -> Result<(), WriteError> {
    let body = serde_json::json!({ "post": post });
    let url = format!("{origin}/api/topics/{id}/seen");
    write(fetch, Method::Json, &url, body.to_string().as_bytes()).map(|_| ())
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Thread {
    pub id: u64,
    pub title: String,
    pub state: String,
    #[serde(default)]
    pub members: Vec<String>,
    pub posts: Vec<Post>,
    /// With `?q=`: the posts that hold the words, oldest first.
    #[serde(default)]
    pub matches: Vec<u64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Post {
    pub id: u64,
    /// Milliseconds since 1970 UTC.
    pub at: i64,
    pub sender: String,
    pub kind: String,
    pub text: String,
    /// A card's fold from `yardd`: a command and log names (Amendment 14, "The detail").
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub card: bool,
    /// On the owner's posts: each role that has picked it up, and when.
    #[serde(default)]
    pub picked_up: Vec<PickedUp>,
    #[serde(default)]
    pub picked_up_by_all: bool,
    /// Its files, in the order they were added, removed ones included.
    #[serde(default)]
    pub files: Vec<super::files::File>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PickedUp {
    pub role: String,
    pub at: i64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{Fake, thread::THREADS};

    const ORIGIN: &str = "https://yard.example.ts.net";

    #[test]
    fn every_thread_fixture_reads() {
        for (id, _) in THREADS {
            let fake = Fake::console();
            let t = get(&fake, ORIGIN, *id).unwrap();
            assert_eq!(t.id, *id);
            assert!(!t.posts.is_empty(), "thread {id} has posts");
        }
    }

    #[test]
    fn a_thread_read_with_words_lists_the_posts_that_hold_them() {
        let fake = Fake::console();
        let t = find(&fake, ORIGIN, 30, " the box ").unwrap();
        assert_eq!(
            fake.asked(),
            [format!("{ORIGIN}/api/topics/30?q=the%20box")]
        );
        assert_eq!(t.matches, [30, 32, 34, 35]);
        assert!(get(&fake, ORIGIN, 30).unwrap().matches.is_empty());
    }

    #[test]
    fn a_thread_reads_its_posts() {
        let t = get(&Fake::console(), ORIGIN, 1).unwrap();
        assert_eq!(t.posts[0].sender, "coordinator");
        assert_eq!(t.posts[0].at, 1_796_213_400_000);
        assert_eq!(t.posts[0].kind, "question");
    }

    #[test]
    fn a_thread_reads_its_members_and_pick_ups() {
        let t = get(&Fake::console(), ORIGIN, 10).unwrap();
        assert_eq!(t.members[..2], ["owner", "surveyor"]);
        let owner = &t.posts[0];
        assert!(owner.picked_up_by_all);
        assert_eq!(
            owner.picked_up,
            [PickedUp {
                role: "surveyor".into(),
                at: 1_796_209_810_000
            }]
        );
    }

    #[test]
    fn a_reply_is_json_with_nothing_quoted() {
        let fake = Fake::console();
        fake.answer_writes(200, r#"{"ok":true,"text":"Sent","post":99}"#);
        reply(&fake, ORIGIN, 10, "Yes \"A\"", &[3]).unwrap();
        let written = fake.written();
        assert_eq!(written.len(), 1);
        let (method, url, body) = &written[0];
        assert_eq!(*method, Method::Json);
        assert_eq!(url, &format!("{ORIGIN}/api/topics/10/reply"));
        let body: serde_json::Value = serde_json::from_slice(body).unwrap();
        assert_eq!(
            body,
            serde_json::json!({"text": "Yes \"A\"", "reply_to": null, "tags": [], "cc": [], "files": [3]})
        );
    }

    #[test]
    fn a_seen_mark_is_json_with_the_post() {
        let fake = Fake::console();
        seen(&fake, ORIGIN, 10, 18).unwrap();
        let written = fake.written();
        assert_eq!(written.len(), 1);
        assert_eq!(written[0].0, Method::Json);
        assert_eq!(written[0].1, format!("{ORIGIN}/api/topics/10/seen"));
        let body: serde_json::Value = serde_json::from_slice(&written[0].2).unwrap();
        assert_eq!(body, serde_json::json!({"post": 18}));
    }

    #[test]
    fn a_refused_reply_says_why() {
        let fake = Fake::console();
        fake.answer_writes(409, r#"{"ok":false,"error":"closed"}"#);
        assert_eq!(
            reply(&fake, ORIGIN, 10, "x", &[]),
            Err(WriteError::Refused("closed".into()))
        );
        fake.answer_writes(401, r#"{"ok":false,"error":"sign_in"}"#);
        assert_eq!(reply(&fake, ORIGIN, 10, "x", &[]), Err(WriteError::SignIn));
    }
}
