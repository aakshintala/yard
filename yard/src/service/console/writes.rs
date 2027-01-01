//! The topic writes of the console API: reply, answer and note
//! (`docs/design/console-api.md`, Write endpoints). Each is a post from
//! `owner` made through the same store calls as `yard post`, so the board's rules are checked in one place. The ticket
//! writes, unpark and park-move, are `yard unpark` and `yard park move` by
//! `owner`, through the same store calls. Retract takes back an owner answer
//! a role recorded from its session (`docs/design/identities.md`, section
//! 4a). The one post here that is not the owner's is the app's report, which
//! is `yardd`'s.

use super::picks::Pick;
use crate::StoreConfig;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::store::OWNER;
use crate::store::{
    ANSWER_MAX_BYTES, DecisionKind, NewPost, NewWork, Post, PostKind, PostSkill, QuestionBody,
    QuestionCard, QuestionState, ShelfPlace, Store, StoreError, WorkEdit, check_title,
};
use crate::types::TicketId;

/// A write endpoint, with the id or name its path carries, unparsed.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Target {
    /// `POST /api/app-reports`: the app's report of how it ended.
    AppReport,
    /// `POST /api/app-speed`: a daily app speed summary.
    AppSpeed,
    /// `POST /api/topics`: start a thread.
    Open,
    /// `POST /api/works`: open a channel.
    Works,
    /// `POST /api/works/{slug}/hidden`: hide or show a channel.
    Hidden(String),
    /// `POST /api/works/{slug}`: edit a channel, a session write.
    Work(String),
    /// `POST /api/topics/{id}/place`.
    Place(String),
    /// `POST /api/topics/{id}/subscribe`.
    Subscribe(String),
    /// `POST /api/topics/{id}/unsubscribe`.
    Unsubscribe(String),
    /// `POST /api/topics/{id}/seen`: the owner's last look.
    Seen(String),
    /// `POST /api/topics/{id}/unread`: keep the thread unread.
    Unread(String),
    /// `POST /api/seen?in=<channel>`: Mark all read. [`Target::of`] reads
    /// only the path, so it names an empty channel; the route fills it from
    /// the query.
    SeenIn(String),
    /// `POST /api/topics/{id}/title`: rename the thread.
    Title(String),
    Reply(String),
    /// `POST /api/topics/{id}/model`: the thread's model and effort pick.
    Model(String),
    /// `POST /api/posts/{id}/edit`: revision-checked author text edit.
    Edit(String),
    Answer(String),
    /// Close the question with only a note.
    Close(String),
    Note(String),
    Unpark(String),
    ParkMove(String),
    /// `POST /api/roles/{id}/host`: the machine a role, or one of its
    /// threads not yet started, runs on ([`super::role_hosts`]). Signed.
    RoleHost(String),
    /// `POST /api/roles/{id}/move`: a thread's move to another machine
    /// ([`super::role_hosts`]). Signed.
    RoleMove(String),
    /// `POST /api/tickets/{id}/comments` ([`super::comments`]).
    Comment(String),
    /// Owner's revision-checked ticket text edit.
    TicketEdit(String),
    TicketPriority(String),
    TicketMilestone(String),
    TicketLabels(String),
    TicketHold(String),
    TicketClose(String),
    /// `POST /api/decisions/{id}/retract`: `id` is the decision's name.
    Retract(String),
    /// `POST /api/decisions/{id}/confirm`: the owner confirms a pending
    /// record; `id` is the decision's name. Signed, as an answer to a
    /// keep-list question is.
    Confirm(String),
    /// `POST /api/decisions/{id}/end`: the owner ends a record that holds;
    /// `id` is the decision's name. A session write.
    End(String),
    /// `POST` or `DELETE /api/picture`: the owner's picture. Its body is
    /// bytes, so `Console::picture_write` answers it, not [`run`].
    Picture,
    /// `POST /api/files`: an upload, its bytes the body. `Console` answers
    /// it, not [`run`].
    Files,
    /// `DELETE /api/files/{id}`: remove a file. `Console` answers it.
    File(String),
    /// `POST /api/posts/{id}/reactions`: the owner reacts to a post
    /// (console-api.md Amendment 22).
    React(String),
    /// `DELETE /api/posts/{id}/reactions`: the owner takes a reaction back.
    /// [`Target::of`] names the path [`Target::React`]; the route makes a
    /// `DELETE` of it this.
    Unreact(String),
    /// `POST /api/settings`: the owner's `yard set` (console-api.md,
    /// Amendment 13). `Console` answers it, not [`run`].
    Settings,
    /// `POST /api/skills/set`: one owner-signed skill selection.
    SkillSet,
    /// `POST /api/passkeys/{id}`: rename or remove a passkey. `Console`
    /// answers it, not [`run`].
    Passkey(String),
    /// `POST /api/needs-you/dismiss`: the owner takes alerts out of Needs
    /// you (console-api.md, Needs you, Dismiss). A session write.
    Dismiss,
    /// `POST /api/works/{slug}/shelf`, or with `None` `/api/general/shelf`:
    /// put a ticket or a link on a channel's shelf. A session write.
    Shelve(Option<String>),
    /// `POST /api/direct/{role}/shelf`: put a ticket or a link on a role's
    /// Direct shelf. A session write.
    ShelveDirect(String),
    /// `POST /api/shelf/{id}/pin`: pin or unpin an item. A session write.
    ShelfPin(String),
    /// `/api/shelf/{id}`, which only `DELETE` writes: the route makes a
    /// `DELETE` of it [`Target::Unshelve`].
    ShelfItem(String),
    /// `DELETE /api/shelf/{id}`: remove an item. A session write.
    Unshelve(String),
}

impl Target {
    /// The write a path names, or `None` for a path that is not a write.
    pub(crate) fn of(path: &str) -> Option<Target> {
        let rest = path.strip_prefix("/api/")?;
        match rest {
            "topics" => return Some(Target::Open),
            "app-reports" => return Some(Target::AppReport),
            "app-speed" => return Some(Target::AppSpeed),
            "works" => return Some(Target::Works),
            "picture" => return Some(Target::Picture),
            "files" => return Some(Target::Files),
            "settings" => return Some(Target::Settings),
            "seen" => return Some(Target::SeenIn(String::new())),
            _ => {}
        }
        let parts: Vec<&str> = rest.split('/').collect();
        match parts[..] {
            ["skills", "set"] => return Some(Target::SkillSet),
            ["files", id] => return Some(Target::File(id.to_string())),
            ["passkeys", id] => return Some(Target::Passkey(id.to_string())),
            ["needs-you", "dismiss"] => return Some(Target::Dismiss),
            ["general", "shelf"] => return Some(Target::Shelve(None)),
            ["works", slug] => return Some(Target::Work(slug.to_string())),
            ["shelf", id] => return Some(Target::ShelfItem(id.to_string())),
            _ => {}
        }
        let [base, id, action] = parts[..] else {
            return None;
        };
        let id = id.to_string();
        match (base, action) {
            ("works", "hidden") => Some(Target::Hidden(id)),
            ("works", "shelf") => Some(Target::Shelve(Some(id))),
            ("direct", "shelf") => Some(Target::ShelveDirect(id)),
            ("shelf", "pin") => Some(Target::ShelfPin(id)),
            ("topics", "reply") => Some(Target::Reply(id)),
            ("topics", "place") => Some(Target::Place(id)),
            ("topics", "subscribe") => Some(Target::Subscribe(id)),
            ("topics", "unsubscribe") => Some(Target::Unsubscribe(id)),
            ("topics", "seen") => Some(Target::Seen(id)),
            ("topics", "unread") => Some(Target::Unread(id)),
            ("topics", "title") => Some(Target::Title(id)),
            ("topics", "model") => Some(Target::Model(id)),
            ("questions", "answer") => Some(Target::Answer(id)),
            ("questions", "close") => Some(Target::Close(id)),
            ("roles", "notes") => Some(Target::Note(id)),
            ("roles", "host") => Some(Target::RoleHost(id)),
            ("roles", "move") => Some(Target::RoleMove(id)),
            ("tickets", "unpark") => Some(Target::Unpark(id)),
            ("tickets", "park-move") => Some(Target::ParkMove(id)),
            ("tickets", "comments") => Some(Target::Comment(id)),
            ("tickets", "edit") => Some(Target::TicketEdit(id)),
            ("tickets", "priority") => Some(Target::TicketPriority(id)),
            ("tickets", "milestone") => Some(Target::TicketMilestone(id)),
            ("tickets", "labels") => Some(Target::TicketLabels(id)),
            ("tickets", "hold") => Some(Target::TicketHold(id)),
            ("tickets", "close") => Some(Target::TicketClose(id)),
            ("decisions", "retract") => Some(Target::Retract(id)),
            ("decisions", "confirm") => Some(Target::Confirm(id)),
            ("decisions", "end") => Some(Target::End(id)),
            ("posts", "edit") => Some(Target::Edit(id)),
            ("posts", "reactions") => Some(Target::React(id)),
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
pub(crate) struct Refusal {
    pub(crate) status: u16,
    pub(crate) error: String,
    pub(crate) detail: Option<Value>,
    /// Fields the body carries beside `error`: `newer` and `seen` of a
    /// stale reply.
    pub(crate) fields: serde_json::Map<String, Value>,
}

impl Refusal {
    pub(crate) fn new(status: u16, error: impl Into<String>) -> Refusal {
        Refusal {
            status,
            error: error.into(),
            detail: None,
            fields: serde_json::Map::new(),
        }
    }

    /// A refusal the app acts on by its code.
    pub(crate) fn coded(status: u16, code: &str, detail: &str) -> Refusal {
        Refusal {
            status,
            error: code.to_string(),
            detail: Some(json!(detail)),
            fields: serde_json::Map::new(),
        }
    }

    /// 409 `confirm`: the write runs only when sent again with
    /// `"confirm": true`. It still consumes its challenge.
    pub(crate) fn confirm(reasons: Vec<String>) -> Refusal {
        Refusal {
            status: 409,
            error: "confirm".to_string(),
            detail: Some(json!(reasons)),
            fields: serde_json::Map::new(),
        }
    }

    /// Whether the write's transaction commits though it refused: a 409
    /// `confirm`, which consumes the challenge so the retry takes a new one,
    /// and a 409 `answered`, whose refusal of a late answer keeps the
    /// request's expiry (an answer already given changed nothing to keep).
    pub(crate) fn commits(&self) -> bool {
        matches!(self.error.as_str(), "confirm" | "answered")
    }

    pub(crate) fn answer(&self) -> super::Answer {
        let mut value = json!({ "ok": false, "error": self.error });
        if let Some(detail) = &self.detail {
            value["detail"] = detail.clone();
        }
        for (key, field) in &self.fields {
            value[key] = field.clone();
        }
        super::Answer::json(self.status, &value)
    }
}

impl From<serde_json::Error> for Refusal {
    fn from(error: serde_json::Error) -> Refusal {
        Refusal::from(StoreError::Json(error))
    }
}

/// Whether post `post` is in the topic of root `root`. A post that is
/// missing or in no topic is `false`; a database error is the caller's to
/// report as the server failure it is, not as a bad request.
fn in_topic(store: &Store, root: i64, post: i64) -> Result<bool, StoreError> {
    in_root(store.topic(post), root)
}

/// [`in_topic`] for the answer of the lookup.
pub(super) fn in_root(
    found: Result<crate::store::Topic, StoreError>,
    root: i64,
) -> Result<bool, StoreError> {
    match found {
        Ok(topic) => Ok(topic.root.id == root),
        Err(StoreError::NoPost(_) | StoreError::NotInTopic(_)) => Ok(false),
        Err(error) => Err(error),
    }
}

impl From<StoreError> for Refusal {
    fn from(error: StoreError) -> Refusal {
        let status = match &error {
            StoreError::Sqlite(rusqlite::Error::SqliteFailure(code, _))
                if matches!(
                    code.code,
                    rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                ) =>
            {
                return Refusal::coded(503, "busy", "Yard is busy. Please try again.");
            }
            StoreError::NoPost(_) | StoreError::NotInTopic(_) | StoreError::NotAQuestion(_) => 404,
            StoreError::PostRevision {
                post,
                revision,
                text,
            } => {
                let mut refusal = Refusal::new(409, "revision");
                refusal.fields.extend([
                    ("post".into(), json!(post)),
                    ("revision".into(), json!(revision)),
                    ("text".into(), json!(text)),
                ]);
                return refusal;
            }
            StoreError::PostEdit { code, reason } => {
                let status = match *code {
                    "author" | "protected" => 403,
                    "size" => 413,
                    _ => 400,
                };
                return Refusal::coded(status, code, reason);
            }
            StoreError::Settled(_) | StoreError::QuestionSettled(_) | StoreError::Taken(_) => 409,
            StoreError::NotAParty { .. } => 403,
            StoreError::BlankPost | StoreError::BlankWhy | StoreError::BadSeen(_) => 400,
            // A board rule refused it: a tag of a name that is no role, say.
            StoreError::Board(_) | StoreError::BadName(_) => 400,
            StoreError::NoTicket(_) => 404,
            StoreError::Closed(_) => return Refusal::coded(409, "closed", "The ticket is closed"),
            StoreError::Refused { reason, .. } => return Refusal::new(400, reason),
            StoreError::AlreadyClaimed { .. } => 409,
            // A picture refused: `type`, `size` or `dimensions`.
            StoreError::Picture { code, reason } => return Refusal::coded(400, code, reason),
            // The session log's readers refused it (harness.md section 3).
            StoreError::SessionRefused(why) => return Refusal::coded(403, "forbidden", why),
            StoreError::Lookup(why) => return Refusal::coded(400, "bad_request", why),
            // A shelf write refused: 409 `duplicate`, 404 for a slug or
            // item not there, else 400 `ref` or `title`.
            StoreError::Shelf { code, reason } => {
                let status = match *code {
                    "duplicate" => 409,
                    "work" | "role" | "missing" => 404,
                    _ => 400,
                };
                return Refusal::coded(status, code, reason);
            }
            // A file refused: 413 `size`, 404 for one not there, else 400
            // `kind` or `files`.
            StoreError::File { code, reason } => {
                let status = match *code {
                    "size" => 413,
                    "missing" => 404,
                    _ => 400,
                };
                return Refusal::coded(status, code, reason);
            }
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
struct Reply {
    text: String,
    /// The post the reply quotes, in the same thread.
    #[serde(default)]
    reply_to: Option<i64>,
    #[serde(default)]
    tags: Vec<String>,
    /// The newest post of the thread the owner had read: the reply is
    /// refused, 409 `stale`, while a newer one by someone else is there.
    #[serde(default)]
    seen: Option<i64>,
    /// Uploads to put on the post.
    #[serde(default)]
    files: Vec<i64>,
    /// Whom the reply is to: in a Direct conversation, its role. `yardd`
    /// stores a reply in a Direct thread as to its role whatever this says
    /// (t-1147); in another thread a name here is refused.
    #[serde(default)]
    to: Option<String>,
    /// The thread's model and effort pick; left out, unchanged.
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    effort: Option<String>,
    /// Skills of the pack for the thread to follow.
    #[serde(default)]
    skills: Vec<String>,
}

/// The body of `POST /api/questions/{id}/close`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Close {
    text: String,
    /// Uploads to put on the note.
    #[serde(default)]
    files: Vec<i64>,
}

/// Close a question with only a note (console-api.md, Writes).
fn close_write(store: &Store, id: &str, body: &[u8]) -> Result<(Value, Option<i64>), Refusal> {
    let Close { text, files } = parse(body)?;
    let post = store.close_with_note(post_id(id)?, &text, &files)?;
    let reply = json!({ "ok": true, "text": "Closed with a note", "post": post.id });
    Ok((reply, Some(post.id)))
}

/// The body of `POST /api/app-reports`. It names no sender and no reader:
/// the route sets both.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AppReport {
    id: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    text: String,
    #[serde(default)]
    work: Option<String>,
    #[serde(default)]
    to: Option<To>,
    #[serde(default)]
    tags: Vec<String>,
    /// A thread this one continues.
    #[serde(default)]
    continues: Option<i64>,
    /// Uploads to put on the root.
    #[serde(default)]
    files: Vec<i64>,
    /// The thread's model and effort pick; left out, unchanged.
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    effort: Option<String>,
    /// Skills of the pack for the thread to follow.
    #[serde(default)]
    skills: Vec<String>,
}

/// `to` of `POST /api/topics`: one role, or a list of roles.
#[derive(Deserialize)]
#[serde(untagged)]
enum To {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Title {
    title: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Place {
    #[serde(default)]
    work: Option<String>,
    #[serde(default)]
    general: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Works {
    name: String,
    scope: String,
    #[serde(default)]
    answers: Option<String>,
    /// An older console's channel switch, read and ignored.
    #[serde(default, rename = "stream")]
    _stream: Option<bool>,
    #[serde(default, rename = "keeper")]
    _keeper: Option<Value>,
}

/// `POST /api/works/{slug}`: an absent field stays as it is; legacy keeper
/// values are ignored.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default, deserialize_with = "present_answer")]
    answers: Option<Option<String>>,
    #[serde(default, rename = "keeper")]
    _keeper: Option<Value>,
}

fn present_answer<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(deserializer).map(Some)
}

/// `POST /api/works/{slug}`, by `owner` (console-api.md, "Channels"). 404 for
/// a slug no channel has, 400 `general` for General, 409 for a name another
/// place shows.
fn edit_write(store: &Store, slug: &str, body: &[u8]) -> Result<(Value, Option<i64>), Refusal> {
    let Edit {
        name,
        scope,
        answers,
        ..
    } = parse(body)?;
    if slug == "general" {
        return Err(Refusal::coded(400, "general", "General cannot be edited"));
    }
    if store.find_work(slug)?.is_none() {
        return Err(Refusal::new(404, format!("no channel has slug {slug}")));
    }
    let edit = WorkEdit {
        name,
        scope,
        answers,
    };
    let edited = store.edit_work(slug, &edit, OWNER)?;
    let (text, staying, slug) = (edited.text(), edited.staying, edited.work.slug);
    let value = json!({ "ok": true, "text": text, "slug": slug, "staying": staying });
    Ok((value, None))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Hidden {
    hidden: bool,
}

/// `POST /api/needs-you/dismiss`: the alert roots to dismiss.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Dismiss {
    topics: Vec<i64>,
}

/// `POST /api/works/{slug}/hidden`: `yard work hide` or `show` by `owner`
/// (console-api.md, Amendment 2026-12-06 (10)). 404 for a slug no work has,
/// 400 `general` for General.
fn hidden_write(store: &Store, slug: &str, body: &[u8]) -> Result<(Value, Option<i64>), Refusal> {
    let Hidden { hidden } = parse(body)?;
    if slug == "general" {
        return Err(Refusal::coded(400, "general", "General cannot be hidden"));
    }
    if store.work(slug).is_err() {
        return Err(Refusal::new(404, format!("no channel has slug {slug}")));
    }
    let work = store.set_hidden(slug, hidden, OWNER)?;
    let text = match hidden {
        true => format!("{} is hidden", work.name),
        false => format!("{} is in the sidebar", work.name),
    };
    Ok((
        json!({ "ok": true, "text": text, "slug": work.slug, "hidden": work.hidden }),
        None,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reaction {
    emoji: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Seen {
    post: i64,
    /// The number of the newest unread mark the view saw, 0 when it is no
    /// opening; none, as an older app sends, clears any mark.
    #[serde(default)]
    mark: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Nothing {}

/// `POST /api/seen?in=inbox`: the newest post id the Inbox read held.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Through {
    through: i64,
    #[serde(default)]
    mark: Option<i64>,
}

/// `POST /api/decisions/{id}/end`: why it is over, when the owner says.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct End {
    #[serde(default)]
    why: Option<String>,
}

/// The reason recorded on `decision.ended` when the owner gives none.
const ENDED_BY_THE_OWNER: &str = "the owner ended it";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    option: String,
    /// The owner's words, stored after the option's key and label.
    #[serde(default)]
    text: Option<String>,
    /// Uploads to put on the answer.
    #[serde(default)]
    files: Vec<i64>,
}

/// A slug made from a name: lower case, each run of other characters a
/// `-`, none at either end.
pub(crate) fn slug_of(name: &str) -> String {
    let mut slug = String::new();
    for c in name.trim().chars().flat_map(char::to_lowercase) {
        match c.is_ascii_lowercase() || c.is_ascii_digit() {
            true => slug.push(c),
            false if !slug.ends_with('-') => slug.push('-'),
            false => {}
        }
    }
    slug.trim_matches('-').to_string()
}

/// The body as `T`. Serde reads a struct from an array too, by position, so
/// the body must first be an object.
pub(super) fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, Refusal> {
    let value: Value = serde_json::from_slice(body).map_err(|error| bad_body(error.to_string()))?;
    if !value.is_object() {
        return Err(bad_body("it must be an object".into()));
    }
    from_value(value)
}

/// Whether `POST /api/seen?in=<slug>` with this body is a channel's Mark all
/// read: no body or an empty object, and a channel has the slug.
fn marks_a_channel(store: &Store, slug: &str, body: &[u8]) -> Result<bool, Refusal> {
    if !body.iter().all(u8::is_ascii_whitespace) && parse::<Nothing>(body).is_err() {
        return Ok(false);
    }
    match store.work(slug) {
        Ok(_) => Ok(true),
        Err(StoreError::Board(_)) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// A body already read as an object, as `T`.
fn from_value<T: DeserializeOwned>(value: Value) -> Result<T, Refusal> {
    serde_json::from_value(value).map_err(|error| bad_body(error.to_string()))
}

fn bad_body(error: String) -> Refusal {
    Refusal::new(400, format!("the body is not the JSON asked for: {error}"))
}

/// The owner's press of a card's button.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Press {
    /// The button's id.
    source: String,
    /// Every field's value as the owner left it, by key.
    values: serde_json::Map<String, Value>,
}

/// Answer `question`, which carries `card`, with the press `asked`, whose
/// request body was `size` bytes (console-cards.md, Pressing a button):
/// the button's `says` and a line per changed field, and the press as
/// `card_answer`. A card is the only way to answer its question by button,
/// so an `option` is refused.
fn card_answer(
    store: &Store,
    question: &crate::store::Post,
    card: &Value,
    asked: Value,
    size: usize,
    signed: bool,
) -> Result<(Value, Option<i64>), Refusal> {
    if size > ANSWER_MAX_BYTES {
        return Err(Refusal::new(
            400,
            format!(
                "the answer is {size} bytes as sent, more than {ANSWER_MAX_BYTES}: shorten the text"
            ),
        ));
    }
    if asked.get("option").is_some() {
        return Err(Refusal::new(
            400,
            format!(
                "question {} has a card: answer it by a button, with source and values, not option",
                question.id
            ),
        ));
    }
    let Press { source, values } = from_value(asked)?;
    let card = QuestionCard::parse_stored(card).map_err(|why| {
        eprintln!(
            "yardd: console: the card on question {}: {why}",
            question.id
        );
        Refusal::new(500, "Internal Server Error")
    })?;
    let answer = card
        .answer(&source, &values)
        .map_err(|why| Refusal::new(400, why))?;
    let post = store.new_post(&NewPost {
        sender: OWNER.to_string(),
        addressee: None,
        kind: PostKind::Answer,
        ticket: None,
        reply_to: Some(question.id),
        body: answer.text.clone(),
    })?;
    store.put_card_answer(post.id, answer.stored(signed))?;
    let reply = json!({
        "ok": true,
        "text": format!("Answered {} with {}", post.addressee, source),
    });
    Ok((reply, Some(post.id)))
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

pub(super) fn ticket_id(id: &str) -> Result<TicketId, Refusal> {
    id.parse()
        .map_err(|_| Refusal::new(404, format!("ticket {id} does not exist")))
}

/// A refusal of the store's park checks: the ticket is not parked.
pub(super) fn not_parked(error: StoreError) -> Refusal {
    match error {
        StoreError::Refused { reason, .. } => Refusal::new(409, reason),
        error => error.into(),
    }
}

pub(super) fn post_id(id: &str) -> Result<i64, Refusal> {
    id.parse()
        .map_err(|_| Refusal::new(404, format!("post {id} does not exist")))
}

/// How the owner makes a write.
#[derive(Debug, Clone, Copy)]
pub(crate) struct By<'a> {
    /// The label of the passkey the session signed in with.
    pub(crate) label: &'a str,
    /// Whether the write itself is signed.
    pub(crate) signed: bool,
    /// `[console] signed_writes`: with it on, a keep-list approval needs a
    /// signature, so a typed one is only a reply.
    pub(crate) signed_writes: bool,
}

/// Make the write `target` names with `body`: the reply, and the post it
/// wrote.
pub(crate) fn run(
    store: &Store,
    roles: &[&str],
    triage: &str,
    target: &Target,
    body: &[u8],
    by: By<'_>,
) -> Result<(Value, Option<i64>), Refusal> {
    match target {
        Target::Picture => Err(Refusal::new(
            415,
            "send the picture's bytes as Content-Type: application/octet-stream",
        )),
        Target::Files
        | Target::File(_)
        | Target::Settings
        | Target::SkillSet
        | Target::Passkey(_) => Err(Refusal::new(405, "Method Not Allowed")),
        Target::Open => open_write(store, roles, triage, body),
        Target::AppReport => app_report_write(store, body),
        Target::AppSpeed => app_speed_write(store, body),
        Target::Works => works_write(store, roles, body),
        Target::Place(id) => place_write(store, id, body),
        Target::Title(id) => {
            let Title { title } = parse(body)?;
            check_title(&title).map_err(|reason| Refusal::coded(400, "title", &reason))?;
            let id = post_id(id)?;
            let event = store.rename_topic(id, OWNER, &title)?;
            Ok((json!({ "ok": true, "text": "Renamed" }), Some(event.id)))
        }
        Target::Hidden(slug) => hidden_write(store, slug, body),
        Target::Work(slug) => edit_write(store, slug, body),
        Target::Shelve(work) => super::shelf::put(store, work.as_deref().into(), body),
        Target::ShelveDirect(role) => {
            super::shelf::configured(roles, role)?;
            super::shelf::put(store, ShelfPlace::Direct(role), body)
        }
        Target::ShelfPin(id) => super::shelf::pin(store, id, body),
        Target::Unshelve(id) => super::shelf::remove(store, id, body),
        Target::ShelfItem(_) => Err(Refusal::new(405, "Method Not Allowed")),
        Target::Dismiss => {
            let Dismiss { topics } = parse(body)?;
            let dismissed = store.dismiss_waiting(&topics)?;
            let text = format!("Dismissed {dismissed} alerts");
            Ok((
                json!({ "ok": true, "text": text, "dismissed": dismissed }),
                None,
            ))
        }
        Target::Subscribe(id) => {
            let Nothing {} = parse(body)?;
            store.subscribe_topic(post_id(id)?, OWNER)?;
            Ok((json!({ "ok": true, "text": "Subscribed" }), None))
        }
        Target::Unsubscribe(id) => {
            let Nothing {} = parse(body)?;
            let id = post_id(id)?;
            store.unsubscribe_topic(id, OWNER)?;
            Ok((json!({ "ok": true, "text": "Unsubscribed" }), None))
        }
        Target::Edit(id) => {
            let super::post_edits::Edit { text, at } = parse(body)?;
            let post = store.edit_post(post_id(id)?, at, OWNER, &text)?;
            Ok((
                json!({"ok": true, "post": post.id, "text": post.body,
                "revision": post.revision, "edited": post.edited}),
                None,
            ))
        }
        Target::React(id) => {
            let Reaction { emoji } = parse(body)?;
            store.react(post_id(id)?, OWNER, &emoji)?;
            Ok((json!({ "ok": true, "text": "Reacted" }), None))
        }
        Target::Unreact(id) => {
            let Reaction { emoji } = parse(body)?;
            store.unreact(post_id(id)?, OWNER, &emoji)?;
            Ok((json!({ "ok": true, "text": "Removed" }), None))
        }
        Target::Seen(id) => {
            let Seen { post, mark } = parse(body)?;
            let topic = store.topic(post_id(id)?)?;
            let root = topic.root.id;
            // The post must be in the thread; a lower id than the one held
            // is accepted and changes nothing.
            let held = std::iter::once(&topic.root)
                .chain(&topic.replies)
                .any(|held| held.id == post);
            // An app that read the conversation before its messages became
            // threads still marks its root: there is nothing left to mark.
            if store.moved_role(root)?.is_some() {
                return Ok((json!({ "ok": true, "text": "Seen" }), None));
            }
            if !held {
                return Err(Refusal::new(
                    400,
                    format!("post {post} is not in topic {root}"),
                ));
            }
            store.see(root, post, mark)?;
            Ok((json!({ "ok": true, "text": "Seen" }), None))
        }
        Target::Unread(id) => {
            // The body is none; an empty object is taken too.
            if !body.iter().all(u8::is_ascii_whitespace) {
                let Nothing {} = parse(body)?;
            }
            let root = store.topic(post_id(id)?)?.root.id;
            if store.moved_role(root)?.is_some() {
                return Err(Refusal::coded(
                    409,
                    "standing",
                    "a Direct conversation cannot be marked unread; mark a thread in it",
                ));
            }
            store.mark_unread(root)?;
            Ok((json!({ "ok": true, "text": "Marked unread" }), None))
        }
        // The Inbox's Unread. A channel with that slug, opened before it was
        // refused, keeps its own Mark all read, which sends no `through`.
        Target::SeenIn(name) if name == "inbox" && !marks_a_channel(store, name, body)? => {
            let Through { through, mark } = parse(body)?;
            let newest = store.last_post_id()?;
            if through > newest {
                return Err(Refusal::new(
                    400,
                    format!("through {through} is past the newest post, {newest}"),
                ));
            }
            let marked = super::topics::inbox::mark(store, through, mark)?;
            let text = format!("Marked {marked} threads read");
            Ok((json!({ "ok": true, "text": text, "marked": marked }), None))
        }
        Target::SeenIn(name) => {
            // The body is none; an empty object is taken too.
            if !body.iter().all(u8::is_ascii_whitespace) {
                let Nothing {} = parse(body)?;
            }
            let channel = super::topics::channel::Channel::of(name);
            let Some(marked) = super::topics::channel::mark(store, roles, channel)? else {
                return Err(Refusal::new(
                    404,
                    format!("no channel or role is named {name}"),
                ));
            };
            let text = format!("Marked {marked} threads read");
            Ok((json!({ "ok": true, "text": text, "marked": marked }), None))
        }
        Target::Model(id) => super::picks::write(store, id, body),
        Target::Reply(id) => reply_write(store, roles, id, body, by),
        Target::Answer(id) => answer_write(store, id, body, by.signed),
        Target::Close(id) => close_write(store, id, body),
        Target::RoleHost(role) => super::role_hosts::choose(store, role, body),
        Target::RoleMove(role) => super::role_hosts::move_thread(store, role, body),
        Target::Note(name) => {
            let Text { text } = parse(body)?;
            if !roles.contains(&name.as_str()) {
                return Err(Refusal::new(404, format!("no role is named {name}")));
            }
            let post = store.new_post(&NewPost {
                sender: OWNER.to_string(),
                addressee: Some(name.clone()),
                kind: PostKind::Post,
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
        Target::Unpark(id) => unpark_write(store, id, body),
        Target::Comment(id) => super::comments::write(store, id, body, by),
        Target::TicketEdit(id) => super::tickets::edit(store, id, body),
        Target::TicketPriority(id) => super::tickets::changes::priority(store, id, body),
        Target::TicketMilestone(id) => super::tickets::changes::milestone(store, id, body),
        Target::TicketLabels(id) => super::tickets::changes::labels(store, id, body),
        Target::TicketHold(id) => super::tickets::changes::hold(store, id, body),
        Target::TicketClose(id) => store.with_write_history(ticket_id(id)?, || {
            super::tickets::changes::close(store, id, body)
        }),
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
                .move_park(ticket, &to, OWNER, Some(why.trim()), || Ok(()))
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
        Target::Confirm(name) => {
            let Nothing {} = parse(body)?;
            let confirmed = store
                .confirm_decision(name, OWNER)
                .map_err(|error| match error {
                    StoreError::OwnerSaid(reason) if reason.starts_with("no decision") => {
                        Refusal::new(404, reason)
                    }
                    StoreError::OwnerSaid(reason) => Refusal::new(409, reason),
                    error => error.into(),
                })?;
            let reply = json!({
                "ok": true,
                "text": format!("{name} confirmed"),
                "state": confirmed.state,
            });
            Ok((reply, None))
        }
        Target::End(name) => {
            let End { why } = parse(body)?;
            let why = why
                .map(|why| why.trim().to_string())
                .filter(|why| !why.is_empty())
                .unwrap_or_else(|| ENDED_BY_THE_OWNER.to_string());
            // `yard decision end` also takes a replaced record; the owner's
            // "End" is only for one that holds.
            let decision = store.decision_named(name).map_err(decision_refusal)?;
            if decision.kind == crate::store::DecisionKind::OwnerSession {
                let state = store.answer_state(&decision)?;
                if state != crate::store::LifeState::Holds {
                    return Err(Refusal::new(
                        409,
                        format!(
                            "{name} is {}: only a record that holds is ended",
                            state.word()
                        ),
                    ));
                }
            }
            let ended = store
                .end_decision(name, OWNER, &why)
                .map_err(decision_refusal)?;
            let reply = json!({
                "ok": true,
                "text": format!("{name} ended"),
                "state": ended.state,
            });
            Ok((reply, None))
        }
    }
}

/// A refusal for a decision write: 404 for no such decision, 409 for one
/// the write does not take.
fn decision_refusal(error: StoreError) -> Refusal {
    match error {
        StoreError::OwnerSaid(reason) if reason.starts_with("no decision") => {
            Refusal::new(404, reason)
        }
        StoreError::OwnerSaid(reason) => Refusal::new(409, reason),
        error => error.into(),
    }
}

/// Accept only small, strictly typed daily summaries from a signed-in client.
fn app_speed_write(store: &Store, body: &[u8]) -> Result<(Value, Option<i64>), Refusal> {
    if body.len() > 16 * 1024 {
        return Err(Refusal::new(413, "app speed summary is too large"));
    }
    let summary: crate::store::AppSpeedSummary = parse(body)?;
    store
        .save_app_speed_summary(&summary)
        .map_err(|error| match error {
            StoreError::Board(_) => Refusal::new(400, "invalid app speed summary"),
            other => other.into(),
        })?;
    Ok((json!({"ok": true, "text": "Summary taken"}), None))
}

/// [`run`]'s `Open` write, in its own frame (t-470).
/// The longest id a report may carry.
const APP_REPORT_ID_MAX: usize = 64;

/// The app's report of a launch that ended badly (console-api.md, "The
/// app's reports"): a post from `yardd`, so nothing in it is the owner's
/// message, answer or approval.
fn app_report_write(store: &Store, body: &[u8]) -> Result<(Value, Option<i64>), Refusal> {
    let AppReport { id, text } = parse(body)?;
    if id.is_empty() || id.len() > APP_REPORT_ID_MAX {
        return Err(Refusal::new(
            400,
            format!("`id` is 1 to {APP_REPORT_ID_MAX} bytes"),
        ));
    }
    if text.trim().is_empty() {
        return Err(Refusal::new(400, "`text` is empty"));
    }
    let Some(role) = store.app_reports_role() else {
        return Err(Refusal::new(
            409,
            "[console] app_reports is not set: it names the role that gets the app's reports",
        ));
    };
    let topic = store.post_app_report(&id, &text, role)?;
    // No post id goes back to the session's write: the record of the
    // owner's writes must not hold this one.
    Ok((
        json!({"ok": true, "text": "Report taken", "topic": topic}),
        None,
    ))
}

fn open_write(
    store: &Store,
    roles: &[&str],
    triage: &str,
    body: &[u8],
) -> Result<(Value, Option<i64>), Refusal> {
    let Open {
        text,
        work,
        to,
        tags,
        continues,
        files,
        model,
        effort,
        skills,
    } = parse(body)?;
    let pick = Pick { model, effort };
    pick.check()?;
    let skills = skills_of(store, &skills)?;
    let mut tags = every_role(tags, roles);
    if to.is_some() && work.is_some() {
        return Err(Refusal::new(
            400,
            "a thread to a role is Direct and has no piece of work: send `to` or `work`, not both",
        ));
    }
    // A list names each role once, in the order given. With several,
    // address the first and tag each, so only those named receive it.
    let named = match to {
        None => Vec::new(),
        Some(To::One(name)) => vec![name],
        Some(To::Many(names)) if names.is_empty() => {
            return Err(Refusal::new(400, "`to` is an empty list: name a role"));
        }
        Some(To::Many(names)) => once(names),
    };
    let named = every_role(named, roles);
    for name in &named {
        if !roles.contains(&name.as_str()) {
            return Err(Refusal::new(400, format!("no role is named {name}")));
        }
    }
    let to = match &named[..] {
        [] => None,
        [one] => Some(one.clone()),
        several => {
            for name in several.iter().rev() {
                if !tags.contains(name) {
                    tags.insert(0, name.clone());
                }
            }
            Some(several[0].clone())
        }
    };
    let channel = match &work {
        Some(slug) => Some(
            store
                .work(slug)
                .map_err(|_| Refusal::new(404, format!("no piece of work has slug {slug}")))?,
        ),
        None => None,
    };
    let answer = channel
        .as_ref()
        .and_then(|channel| channel.answers.as_ref())
        .filter(|role| store.role_takes_activations(role));
    // With no role named it goes to triage, which triages it (and
    // only it: a Direct note to the same role is not triaged,
    // D-125-1); with a piece of work and a tag, to the first role
    // tagged, so triage is not started.
    let (addressee, triaged) = match (&to, &work, tags.first(), answer) {
        (Some(to), _, _, _) => (to.clone(), false),
        (None, Some(_), Some(tagged), _) => (tagged.clone(), false),
        (None, Some(_), None, Some(role)) => (role.clone(), false),
        _ => (triage.to_string(), true),
    };
    let from = match continues {
        None => None,
        Some(id) => {
            let topic = store.topic(id).map_err(|error| match error {
                StoreError::NoPost(_) | StoreError::NotInTopic(_) => {
                    Refusal::new(404, format!("no topic {id} to continue"))
                }
                error => error.into(),
            })?;
            Some(topic.root.id)
        }
    };
    let post = store.joined(|| {
        let new = NewPost {
            sender: OWNER.to_string(),
            addressee: Some(addressee.clone()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: text,
        };
        let write = || {
            store.with_skills(OWNER, skills, || {
                store.with_pick(pick.model.clone(), pick.effort.clone(), || {
                    store.new_post_placed(&new, &tags, work.as_deref(), None)
                })
            })
        };
        // Triage and multi-role notes are not Direct; a note to one role is
        // Direct (roles.md section 10).
        let post = match triaged || named.len() > 1 {
            true => store.outside_standing(write)?,
            false => write()?,
        };
        if triaged {
            store.mark_triage(post.id)?;
        }
        if let Some(from) = from {
            if post.topic.is_none() {
                store.point_continues(post.id, from)?;
            }
            store.note_continued(from, post.id)?;
        }
        store.attach_files(post.id, &files, OWNER)?;
        pick.set(store, post.id)?;
        Ok::<_, Refusal>(post)
    })?;
    let reply = json!({
        "ok": true,
        "text": format!("Thread started with {}", match named.len() {
            0 | 1 => addressee,
            _ => named.join(", "),
        }),
        "topic": post.topic.unwrap_or(post.id),
    });
    Ok((reply, Some(post.id)))
}

/// `names` with each name once, in the order given.
fn once(names: Vec<String>) -> Vec<String> {
    names.into_iter().fold(Vec::new(), |mut once, name| {
        if !once.contains(&name) {
            once.push(name);
        }
        once
    })
}

/// The names of the owner's post, with `all` standing for every role
/// configured as the post is written, each once (console-api.md, Tags). The
/// server reads it, so an app whose nav is out of date misses no role.
fn every_role(names: Vec<String>, roles: &[&str]) -> Vec<String> {
    if !names.iter().any(|name| name == "all") {
        return names;
    }
    let spread = names.into_iter().flat_map(|name| match name.as_str() {
        "all" => roles.iter().map(|role| role.to_string()).collect(),
        _ => vec![name],
    });
    once(spread.collect())
}

/// [`run`]'s `Works` write, in its own frame (t-470).
fn works_write(
    store: &Store,
    _roles: &[&str],
    body: &[u8],
) -> Result<(Value, Option<i64>), Refusal> {
    let Works {
        name,
        scope,
        answers,
        ..
    } = parse(body)?;
    let slug = slug_of(&name);
    let work = store.joined(|| {
        let work = store.open_work(&NewWork {
            slug,
            name,
            scope,
            keeper: None,
            by: OWNER.to_string(),
        })?;
        if let Some(role) = answers {
            store.edit_work(
                &work.slug,
                &WorkEdit {
                    answers: Some(Some(role)),
                    ..WorkEdit::default()
                },
                OWNER,
            )?;
        }
        Ok::<_, StoreError>(work)
    })?;
    let reply = json!({
        "ok": true,
        "text": format!("Channel {} opened", work.name),
        "slug": work.slug,
    });
    Ok((reply, None))
}

/// [`run`]'s `Place` write, in its own frame (t-470).
fn place_write(store: &Store, id: &str, body: &[u8]) -> Result<(Value, Option<i64>), Refusal> {
    let Place { work, general } = parse(body)?;
    let to = match (work, general) {
        (Some(slug), false) => Some(slug),
        (None, true) => None,
        _ => {
            return Err(Refusal::new(
                400,
                "send {\"work\": \"<slug>\"} or {\"general\": true}",
            ));
        }
    };
    let id = post_id(id)?;
    store.topic(id)?;
    if let Some(slug) = &to {
        store
            .work(slug)
            .map_err(|_| Refusal::new(404, format!("no piece of work has slug {slug}")))?;
    }
    // What is left to refuse: a thread already there, and
    // a key the channel holds open already.
    let event = store
        .place_topic(id, to.as_deref(), OWNER)
        .map_err(|error| match error {
            StoreError::Board(reason) => Refusal::new(409, reason),
            error => error.into(),
        })?;
    Ok((json!({ "ok": true, "text": event.body }), Some(event.id)))
}

/// Write the owner's answer `body` to `question`, which has no card.
fn write_answer(store: &Store, question: i64, body: String) -> Result<Post, StoreError> {
    store.new_post(&NewPost {
        sender: OWNER.to_string(),
        addressee: None,
        kind: PostKind::Answer,
        ticket: None,
        reply_to: Some(question),
        body,
    })
}

/// [`run`]'s `Reply` write, in its own frame (t-470). A reply of only "yes"
/// or "no" also answers the open keep-list question it replies to, in the
/// same transaction, unless `signed_writes` is on (identities.md section 4).
fn reply_write(
    store: &Store,
    roles: &[&str],
    id: &str,
    body: &[u8],
    by: By<'_>,
) -> Result<(Value, Option<i64>), Refusal> {
    let Reply {
        text,
        reply_to,
        tags,
        seen,
        files,
        to,
        model,
        effort,
        skills,
    } = parse(body)?;
    let pick = Pick { model, effort };
    pick.check()?;
    let skills = skills_of(store, &skills)?;
    let tags = every_role(tags, roles);
    let id = post_id(id)?;
    // `reply_to` is named only after the Reply control, so it is the post the
    // owner chose to quote; without it the reply answers the root and quotes
    // nothing (console-cards.md, A quoted post).
    let quote = reply_to;
    let reply_to = match reply_to {
        None => id,
        Some(quoted) => {
            let root = store.topic(id)?.root.id;
            // An app that read the conversation before its messages
            // became threads names its old root with the post.
            let moved = match store.moved_role(root)? {
                Some(role) => store.in_direct_with(quoted, &role)?,
                None => false,
            };
            let found = moved || in_topic(store, root, quoted)?;
            if !found {
                return Err(Refusal::new(
                    400,
                    format!("post {quoted} is not in topic {root}"),
                ));
            }
            quoted
        }
    };
    // Files alone make a reply, as a screenshot on its own (D-319-1, 1).
    // The quote is stored in the reply's transaction.
    let new = NewPost {
        sender: OWNER.to_string(),
        addressee: to,
        kind: PostKind::Post,
        ticket: None,
        reply_to: Some(reply_to),
        body: text,
    };
    let (post, answered) = store.with_skills(OWNER, skills, || {
        send_reply(store, by, id, new, &tags, &files, seen, quote, &pick)
    })?;
    let reply = json!({
        "ok": true,
        "text": reply_text(&post, answered.as_ref()),
        "post": post.id,
    });
    Ok((reply, Some(post.id)))
}

/// The skills `names` asks for, or the 422 that says why not, before
/// anything is written.
pub(super) fn skills_of(store: &Store, names: &[String]) -> Result<Vec<PostSkill>, Refusal> {
    store
        .skills_for_post(names)
        .map_err(|reason| Refusal::new(422, reason))
}

/// What a reply or a comment says was done.
pub(super) fn reply_text(post: &Post, answered: Option<&Post>) -> String {
    match answered {
        Some(answer) => format!("Answered {} with {}", answer.addressee, answer.body),
        None => format!("Reply sent to {}", post.addressee),
    }
}

/// Write the owner's reply `new` in the thread of post `id`, answering the
/// keep-list question it types a yes or no to, in one transaction. Returns
/// the reply and that answer.
#[allow(clippy::too_many_arguments)]
pub(super) fn send_reply(
    store: &Store,
    by: By<'_>,
    id: i64,
    new: NewPost,
    tags: &[String],
    files: &[i64],
    seen: Option<i64>,
    quote: Option<i64>,
    pick: &Pick,
) -> Result<(Post, Option<Post>), Refusal> {
    store.joined(|| -> Result<_, Refusal> {
        let typed = match by.signed_writes {
            true => None,
            false => store.typed_answer(id, quote, &new.body)?,
        };
        let write = || {
            store.with_pick(pick.model.clone(), pick.effort.clone(), || {
                store.with_quote(quote, || {
                    store.new_post_files(&new, tags, files, OWNER, seen)
                })
            })
        };
        let post = match &typed {
            Some(typed) => store.before_answer(&typed.question.sender, write),
            None => write(),
        }
        .map_err(|error| match error {
            // A reply written against a stale read of its thread.
            StoreError::Stale { newest, newer, .. } => {
                match crate::cli::file::posts_json(store, &newer) {
                    Ok(newer) => {
                        let mut refusal = Refusal::new(409, "stale");
                        refusal.fields.insert("newer".into(), newer);
                        refusal.fields.insert("seen".into(), json!(newest));
                        refusal
                    }
                    Err(error) => error.into(),
                }
            }
            error => error.into(),
        })?;
        pick.set(store, post.id)?;
        let Some(typed) = typed else {
            return Ok((post, None));
        };
        let answer = write_answer(store, typed.question.id, typed.body)?;
        store.record_owner_write(answer.id, by.label, by.signed)?;
        Ok((post, Some(answer)))
    })
}

/// [`run`]'s `Answer` write, in its own frame (t-470).
fn answer_write(
    store: &Store,
    id: &str,
    body: &[u8],
    signed: bool,
) -> Result<(Value, Option<i64>), Refusal> {
    let asked: Value = parse(body)?;
    let id = post_id(id)?;
    let topic = store.topic(id).map_err(|error| match error {
        StoreError::NotInTopic(id) => StoreError::NotAQuestion(id),
        error => error,
    })?;
    // `{id}` names a question inside the thread, or any post of a
    // topic whose root is the question. Each is refused on its own state: a
    // root that ended stays so in a thread another question holds open.
    let named = store.post(id)?;
    let inside = named.kind == PostKind::Question && named.id != topic.root.id;
    let state = topic.question_state(match inside {
        true => &named,
        false => &topic.root,
    });
    // An answered one in an open thread is refused below, as answered.
    let ended = !matches!(state, QuestionState::Open | QuestionState::Answered);
    let settled = match inside {
        true => ended,
        false => !topic.open || (topic.root.kind == PostKind::Question && ended),
    };
    if settled {
        let question = if inside { named.id } else { topic.root.id };
        // A card its ticket's close or its role withdrew is told apart from
        // one an answer settled (console-api.md, Errors, 409).
        if state == QuestionState::Withdrawn {
            return Err(Refusal::coded(
                409,
                "withdrawn",
                &format!("question {question} was withdrawn"),
            ));
        }
        return Err(match inside {
            true => StoreError::QuestionSettled(question),
            false => StoreError::Settled(question),
        }
        .into());
    }
    let question = match (named.kind, topic.root.kind) {
        (PostKind::Question, _) => named,
        (_, PostKind::Question) => topic.root.clone(),
        _ => return Err(StoreError::NotAQuestion(id).into()),
    };
    if let Some(card) = &question.card {
        // A second answer is refused (console-cards.md, Pressing a button).
        if topic.is_answered(&question) {
            return Err(Refusal::coded(
                409,
                "answered",
                &format!("question {} is answered already", question.id),
            ));
        }
        return card_answer(store, &question, card, asked, body.len(), signed);
    }
    let Choice {
        option,
        text,
        files,
    } = from_value(asked)?;
    // A question from before bodies were checked has no options.
    let options = QuestionBody::parse(&question.body)
        .map(|question| question.options)
        .unwrap_or_default();
    let Some(chosen) = options.iter().find(|choice| choice.key == option) else {
        return Err(Refusal::new(
            400,
            format!("{option} is not an option of question {}", question.id),
        ));
    };
    let words = text
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let body = match words {
        Some(words) => format!("{}. {}\n\n{words}", chosen.key, chosen.label),
        None => format!("{}. {}", chosen.key, chosen.label),
    };
    let post = write_answer(store, question.id, body)?;
    store.attach_files(post.id, &files, OWNER)?;
    let reply = json!({
        "ok": true,
        "text": format!("Answered {} with {}", post.addressee, chosen.key),
    });
    Ok((reply, Some(post.id)))
}

/// [`run`]'s `Unpark` write, in its own frame (t-470).
fn unpark_write(store: &Store, id: &str, body: &[u8]) -> Result<(Value, Option<i64>), Refusal> {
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
    let decision = store
        .unpark_with_ruling(
            ticket,
            DecisionKind::Owner,
            OWNER,
            note,
            None,
            None,
            false,
            None,
            || Ok(()),
        )
        .map_err(not_parked)?;
    let text = format!("{} recorded; {ticket} may run again", decision.name());
    Ok((json!({ "ok": true, "text": text }), None))
}
