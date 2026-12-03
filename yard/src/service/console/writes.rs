//! The topic writes of the console API: reply, close, answer and note
//! (`docs/design/console-api.md`, Write endpoints). Each is a post from
//! `owner` made through the same store calls as `yard post` and
//! `yard close`, so the board's rules are checked in one place. Retract
//! takes back an owner answer a role recorded from its session
//! (`docs/design/identities.md`, section 4a).

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::topics::OWNER;
use crate::store::{NewPost, PostKind, QuestionBody, Store, StoreError};

/// A write endpoint, with the id or name its path carries, unparsed.
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    Reply(String),
    Close(String),
    Answer(String),
    Note(String),
    /// `POST /api/decisions/{id}/retract`: `id` is the decision's name.
    Retract(String),
}

impl Target {
    /// The write a path names, or `None` for a path that is not a write.
    pub fn of(path: &str) -> Option<Target> {
        let rest = path.strip_prefix("/api/")?;
        let parts: Vec<&str> = rest.split('/').collect();
        let [base, id, action] = parts[..] else {
            return None;
        };
        let id = id.to_string();
        match (base, action) {
            ("topics", "reply") => Some(Target::Reply(id)),
            ("topics", "close") => Some(Target::Close(id)),
            ("questions", "answer") => Some(Target::Answer(id)),
            ("roles", "notes") => Some(Target::Note(id)),
            ("decisions", "retract") => Some(Target::Retract(id)),
            _ => None,
        }
    }
}

/// Why a request was refused, as a status and the reason the app shows:
/// `error`, and for a refusal the app acts on by its code (`sign_in`,
/// `assertion_required`, `challenge_required`, `confirm`) the code in
/// `error` and the reason in `detail`: a string, or for `confirm` one
/// string per reason.
#[derive(Debug)]
pub struct Refusal {
    pub status: u16,
    pub error: String,
    pub detail: Option<Value>,
}

impl Refusal {
    pub fn new(status: u16, error: impl Into<String>) -> Refusal {
        Refusal {
            status,
            error: error.into(),
            detail: None,
        }
    }

    /// A refusal the app acts on by its code.
    pub fn coded(status: u16, code: &str, detail: &str) -> Refusal {
        Refusal {
            status,
            error: code.to_string(),
            detail: Some(json!(detail)),
        }
    }

    /// 409 `confirm`: the action needs the owner to confirm, for each of
    /// `reasons`; it is sent again with `"confirm": true`.
    pub fn confirm(reasons: Vec<String>) -> Refusal {
        Refusal {
            status: 409,
            error: "confirm".to_string(),
            detail: Some(json!(reasons)),
        }
    }

    pub fn answer(&self) -> super::Answer {
        let mut value = json!({ "ok": false, "error": self.error });
        if let Some(detail) = &self.detail {
            value["detail"] = detail.clone();
        }
        super::Answer::json(self.status, &value)
    }
}

impl From<serde_json::Error> for Refusal {
    fn from(error: serde_json::Error) -> Refusal {
        Refusal::from(StoreError::Json(error))
    }
}

impl From<StoreError> for Refusal {
    fn from(error: StoreError) -> Refusal {
        let status = match &error {
            StoreError::NoPost(_) | StoreError::NotInTopic(_) | StoreError::NotAQuestion(_) => 404,
            StoreError::TopicClosed(_) => 409,
            StoreError::NotAParty { .. } | StoreError::MayNotClose { .. } => 403,
            StoreError::BlankPost => 400,
            _ => {
                eprintln!("yardd: console write: {error}");
                return Refusal::new(500, "Internal Server Error");
            }
        };
        Refusal::new(status, error.to_string())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Text {
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Close {
    /// Omitted is empty; `null` is not a string and is refused.
    #[serde(default)]
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Nothing {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    option: String,
}

/// The body as `T`. Serde reads a struct from an array too, by position, so
/// the body must first be an object.
fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, Refusal> {
    let bad =
        |error: String| Refusal::new(400, format!("the body is not the JSON asked for: {error}"));
    let value: Value = serde_json::from_slice(body).map_err(|error| bad(error.to_string()))?;
    if !value.is_object() {
        return Err(bad("it must be an object".into()));
    }
    serde_json::from_value(value).map_err(|error| bad(error.to_string()))
}

fn post_id(id: &str) -> Result<i64, Refusal> {
    id.parse()
        .map_err(|_| Refusal::new(404, format!("post {id} does not exist")))
}

/// Make the write `target` names with `body`: the reply, and the post it
/// wrote.
pub fn run(
    store: &Store,
    roles: &[&str],
    target: &Target,
    body: &[u8],
) -> Result<(Value, Option<i64>), Refusal> {
    match target {
        Target::Reply(id) => {
            let Text { text } = parse(body)?;
            let post = store.new_post(&NewPost {
                sender: OWNER.to_string(),
                addressee: None,
                kind: PostKind::Reply,
                ticket: None,
                reply_to: Some(post_id(id)?),
                body: text,
            })?;
            let reply = json!({
                "ok": true,
                "text": format!("Reply sent to {}", post.addressee),
                "post": post.id,
            });
            Ok((reply, Some(post.id)))
        }
        Target::Close(id) => {
            let Close { text } = parse(body)?;
            let post = store.close_topic(post_id(id)?, OWNER, Some(&text))?;
            Ok((json!({ "ok": true, "text": "Topic closed" }), Some(post.id)))
        }
        Target::Answer(id) => {
            let Choice { option } = parse(body)?;
            let id = post_id(id)?;
            let topic = store.topic(id).map_err(|error| match error {
                StoreError::NotInTopic(id) => StoreError::NotAQuestion(id),
                error => error,
            })?;
            if topic.root.kind != PostKind::Question {
                return Err(StoreError::NotAQuestion(id).into());
            }
            if !topic.open {
                return Err(StoreError::TopicClosed(topic.root.id).into());
            }
            // A question from before bodies were checked has no options.
            let options = QuestionBody::parse(&topic.root.body)
                .map(|question| question.options)
                .unwrap_or_default();
            let Some(chosen) = options.iter().find(|choice| choice.key == option) else {
                return Err(Refusal::new(
                    400,
                    format!("{option} is not an option of question {}", topic.root.id),
                ));
            };
            let post = store.new_post(&NewPost {
                sender: OWNER.to_string(),
                addressee: None,
                kind: PostKind::Answer,
                ticket: None,
                reply_to: Some(id),
                body: format!("{}. {}", chosen.key, chosen.label),
            })?;
            let reply = json!({
                "ok": true,
                "text": format!("Answered {} with {}", post.addressee, chosen.key),
            });
            Ok((reply, Some(post.id)))
        }
        Target::Note(name) => {
            let Text { text } = parse(body)?;
            if !roles.contains(&name.as_str()) {
                return Err(Refusal::new(404, format!("no role is named {name}")));
            }
            let post = store.new_post(&NewPost {
                sender: OWNER.to_string(),
                addressee: Some(name.clone()),
                kind: PostKind::Note,
                ticket: None,
                reply_to: None,
                body: text,
            })?;
            let reply = json!({
                "ok": true,
                "text": format!("Note delivered to {name}"),
                "topic": post.id,
            });
            Ok((reply, Some(post.id)))
        }
        Target::Retract(name) => {
            let Nothing {} = parse(body)?;
            let retraction = store
                .retract_decision(name, OWNER)
                .map_err(|error| match error {
                    StoreError::OwnerSaid(reason) if reason.starts_with("no decision") => {
                        Refusal::new(404, reason)
                    }
                    StoreError::OwnerSaid(reason) => Refusal::new(409, reason),
                    error => error.into(),
                })?;
            let reply = json!({
                "ok": true,
                "text": format!("{name} retracted"),
                "reparked": retraction.reparked,
            });
            Ok((reply, None))
        }
    }
}
