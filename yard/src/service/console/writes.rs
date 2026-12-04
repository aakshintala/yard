//! The topic writes of the console API: reply, close, answer and note
//! (`docs/design/console-api.md`, Write endpoints). Each is a post from
//! `owner` made through the same store calls as `yard post` and
//! `yard close`, so the board's rules are checked in one place. The ticket
//! writes, unpark and park-move, are `yard unpark` and `yard park move` by
//! `owner`, through the same store calls. Retract takes back an owner answer
//! a role recorded from its session (`docs/design/identities.md`, section
//! 4a).

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::topics::OWNER;
use crate::store::{DecisionKind, NewPost, PostKind, QuestionBody, Store, StoreError};
use crate::types::TicketId;

/// A write endpoint, with the id or name its path carries, unparsed.
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    Reply(String),
    Close(String),
    Answer(String),
    Note(String),
    Unpark(String),
    ParkMove(String),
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
            ("tickets", "unpark") => Some(Target::Unpark(id)),
            ("tickets", "park-move") => Some(Target::ParkMove(id)),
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

    /// 409 `confirm`: the write runs only when sent again with
    /// `"confirm": true`. It still consumes its challenge.
    pub fn confirm(reasons: Vec<String>) -> Refusal {
        Refusal {
            status: 409,
            error: "confirm".to_string(),
            detail: Some(json!(reasons)),
        }
    }

    /// Whether the write's transaction commits though it refused: a 409
    /// `confirm`, which consumes the challenge so the retry takes a new one.
    pub fn commits(&self) -> bool {
        self.error == "confirm"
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
            StoreError::BlankPost | StoreError::BlankWhy => 400,
            StoreError::NoTicket(_) => 404,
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Unpark {
    #[serde(default)]
    note: Option<String>,
    /// Unpark though a ticket it is blocked on is open.
    #[serde(default)]
    confirm: bool,
    /// The park topic the owner's sheet showed. Refused with 409 when it is
    /// no longer the ticket's open one.
    #[serde(default)]
    topic: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ParkMove {
    to: String,
    #[serde(default)]
    why: String,
    /// The park topic the owner's sheet showed, as for [`Unpark`].
    #[serde(default)]
    topic: Option<i64>,
}

/// Refuse with 409 when the owner pressed on `topic` and it is not the
/// ticket's open park topic: another actor moved or ended that park since.
fn current_park(store: &Store, ticket: TicketId, topic: Option<i64>) -> Result<(), Refusal> {
    let Some(topic) = topic else { return Ok(()) };
    match store.open_park(ticket)? {
        Some(park) if park.id == topic => Ok(()),
        _ => Err(Refusal::new(
            409,
            format!("the park on {ticket} changed since topic {topic} was shown"),
        )),
    }
}

fn ticket_id(id: &str) -> Result<TicketId, Refusal> {
    id.parse()
        .map_err(|_| Refusal::new(404, format!("ticket {id} does not exist")))
}

/// A refusal of the store's park checks: the ticket is not parked.
fn not_parked(error: StoreError) -> Refusal {
    match error {
        StoreError::Refused { reason, .. } => Refusal::new(409, reason),
        error => error.into(),
    }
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
        Target::Unpark(id) => {
            let Unpark {
                note,
                confirm,
                topic,
            } = parse(body)?;
            let ticket = ticket_id(id)?;
            store.ticket(ticket)?;
            if !store.parked(ticket)? {
                return Err(Refusal::new(409, format!("{ticket} is not parked")));
            }
            current_park(store, ticket, topic)?;
            let blockers = store.open_blockers(ticket)?;
            if !blockers.is_empty() && !confirm {
                let reasons = blockers
                    .iter()
                    .map(|blocker| format!("{ticket} is blocked on {blocker}, which is open"))
                    .collect();
                return Err(Refusal::confirm(reasons));
            }
            let Some(note) = note else {
                store.unpark(ticket, OWNER, || Ok(())).map_err(not_parked)?;
                let text = format!("{ticket} may run again");
                return Ok((json!({ "ok": true, "text": text }), None));
            };
            if note.chars().count() > crate::cli::NOTE_MAX {
                let max = crate::cli::NOTE_MAX;
                return Err(Refusal::new(
                    400,
                    format!("the note is over {max} characters"),
                ));
            }
            let note = note.trim();
            if note.is_empty() {
                return Err(Refusal::new(400, "the note is blank"));
            }
            // The owner's note is the owner's decision, in the owner's words
            // (D-114-2), and the ruling the unpark runs with, as a role's is.
            let unparked = |decision: &crate::store::Decision| {
                let payload = json!({ "by": OWNER, "ruling": decision.name() });
                vec![(crate::dispatcher::UNPARKED.to_string(), payload)]
            };
            let before = |rows: &[crate::store::EventRow]| {
                crate::store::round_limit_acknowledgement(rows, OWNER)
                    .map_err(|error| error.to_string())
            };
            let decision = store
                .record_answer(ticket, DecisionKind::Owner, OWNER, note, before, unparked)
                .map_err(not_parked)?;
            let text = format!("{} recorded; {ticket} may run again", decision.name());
            Ok((json!({ "ok": true, "text": text }), None))
        }
        Target::ParkMove(id) => {
            let ParkMove { to, why, topic } = parse(body)?;
            let ticket = ticket_id(id)?;
            store.ticket(ticket)?;
            if why.trim().is_empty() {
                return Err(StoreError::BlankWhy.into());
            }
            if !roles.contains(&to.as_str()) {
                return Err(Refusal::new(404, format!("no role is named {to}")));
            }
            current_park(store, ticket, topic)?;
            store
                .move_park(ticket, &to, OWNER, why.trim(), || Ok(()))
                .map_err(not_parked)?;
            let text = format!("{ticket}'s park moved to {to}");
            Ok((json!({ "ok": true, "text": text }), None))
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
