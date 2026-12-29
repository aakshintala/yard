//! A post's edits (console-api.md, Posts): the write that replaces its text,
//! `POST /api/posts/{id}/edit`, and the read of the texts it held before,
//! `GET /api/posts/{id}/history`.

use serde::Deserialize;

use super::picture::{WriteError, read_reply};
use super::{Fetch, Method, NoAnswer, ReadError};

/// A text a post held before an edit replaced it.
#[derive(Deserialize, Debug, Clone, PartialEq, Eq)]
pub(crate) struct Version {
    pub(crate) revision: u64,
    pub(crate) text: String,
    /// Who made the edit that replaced it.
    pub(crate) by: String,
    /// When that edit replaced it, in milliseconds since 1970 UTC.
    pub(crate) at: i64,
}

/// What a Save did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Saved {
    /// The post holds the text, at this revision.
    Done(u64),
    /// Refused: the post changed since the revision sent. It is at `revision` now, holding `text`.
    Stale { revision: u64, text: String },
}

#[derive(Deserialize)]
struct Answered {
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    revision: u64,
    #[serde(default)]
    text: Option<String>,
}

/// `POST <origin>/api/posts/{post}/edit`: replaces the post's text with `text`, unless it is no
/// longer at revision `at`.
pub(crate) fn save(
    fetch: &dyn Fetch,
    origin: &str,
    post: u64,
    at: u64,
    text: &str,
) -> Result<Saved, WriteError> {
    let url = format!("{origin}/api/posts/{post}/edit");
    let body = serde_json::json!({ "at": at, "text": text }).to_string();
    let answer = fetch
        .send(Method::Json, &url, body.as_bytes())
        .map_err(|NoAnswer| WriteError::NoAnswer)?;
    let reply: Option<Answered> = serde_json::from_str(&answer.body).ok();
    match reply {
        Some(Answered {
            error: Some(error),
            revision,
            text: Some(text),
        }) if answer.status == 409 && error == "revision" => Ok(Saved::Stale { revision, text }),
        reply => {
            let revision = reply.map_or(0, |r| r.revision);
            read_reply(answer).map(|_| Saved::Done(revision))
        }
    }
}

/// `GET <origin>/api/posts/{post}/history`: the texts the post held before, oldest first.
pub(crate) fn history(
    fetch: &dyn Fetch,
    origin: &str,
    post: u64,
) -> Result<Vec<Version>, ReadError> {
    super::read(fetch, &format!("{origin}/api/posts/{post}/history"))
}
