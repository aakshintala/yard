//! `GET /api/topics/{id}`: one thread, and `POST /api/topics/{id}/reply`: the owner's reply in it.
//! The cards a thread carries, and their answers: `POST /api/questions/{id}/answer` for a
//! question's option or a form card's button (console-cards.md).

use serde::Deserialize;
use serde_json::{Map, Value};

use super::picture::{WriteError, write};
use super::{Fetch, Method, NoAnswer, ReadError, signed};
use crate::platform::Passkey;

/// `GET <origin>/api/topics/<id>`.
pub(crate) fn get(fetch: &dyn Fetch, origin: &str, id: u64) -> Result<Thread, ReadError> {
    super::read(fetch, &format!("{origin}/api/topics/{id}"))
}

/// `GET <origin>/api/topics/<post>` for any post, a reply too: the thread holding it, which the
/// answer names by its root, or `None` when there is no such post (app.md, Links in a post).
pub(crate) fn holding(
    fetch: &dyn Fetch,
    origin: &str,
    post: u64,
) -> Result<Option<Thread>, ReadError> {
    let answer = fetch
        .get(&format!("{origin}/api/topics/{post}"))
        .map_err(|NoAnswer| ReadError::NoAnswer)?;
    match answer.status {
        404 => Ok(None),
        200 => serde_json::from_str(&answer.body)
            .map(Some)
            .map_err(|_| ReadError::NotYard),
        _ => Err(ReadError::NotYard),
    }
}

/// `GET <origin>/api/topics/<id>?q=<words>`: the thread, with the posts that hold `words` in
/// `matches` (console-api.md, Amendment 2026-12-06 (11)).
pub(crate) fn find(
    fetch: &dyn Fetch,
    origin: &str,
    id: u64,
    words: &str,
) -> Result<Thread, ReadError> {
    let q = super::topics::escape(words.trim());
    super::read(fetch, &format!("{origin}/api/topics/{id}?q={q}"))
}

/// `POST <origin>/api/topics/<id>/reply` with `text`, quoting the post `reply_to` names, or
/// nothing, and tagging the roles `tags` names (the pills the owner picked; console-api.md)
/// and the skills `skills` names, left out when there are none.
/// Inside a Direct conversation `to` is its role (the thread's `direct_role`, t-1147).
#[allow(clippy::too_many_arguments)]
pub(crate) fn reply(
    fetch: &dyn Fetch,
    origin: &str,
    id: u64,
    text: &str,
    files: &[u64],
    reply_to: Option<u64>,
    tags: &[String],
    skills: &[String],
    to: Option<&str>,
) -> Result<(), WriteError> {
    let mut body = serde_json::json!({
        "text": text, "reply_to": reply_to, "tags": tags, "files": files,
    });
    if !skills.is_empty() {
        body["skills"] = serde_json::json!(skills);
    }
    if let Some(to) = to {
        body["to"] = to.into();
    }
    let url = format!("{origin}/api/topics/{id}/reply");
    write(fetch, Method::Json, &url, body.to_string().as_bytes()).map(|_| ())
}

/// A write from the thread's ⋯ (console-api.md, Screens, "The thread's bar"): `POST
/// <origin>/api/topics/<id>/<what>` with `body`, for `title`, `place` and
/// `unsubscribe`. The console's line for it, when it gives one.
pub(crate) fn act(
    fetch: &dyn Fetch,
    origin: &str,
    id: u64,
    what: &str,
    body: &serde_json::Value,
) -> Result<String, WriteError> {
    let url = format!("{origin}/api/topics/{id}/{what}");
    write(fetch, Method::Json, &url, body.to_string().as_bytes()).map(|w| w.text)
}

/// `POST <origin>/api/topics/<id>/seen` with the newest post the owner has seen: the thread is
/// then read. `mark` is, on opening, the opening read's `mark`, which clears the owner's unread
/// mark made before that read; a look that is no opening sends 0, which clears none.
pub(crate) fn seen(
    fetch: &dyn Fetch,
    origin: &str,
    id: u64,
    post: u64,
    mark: u64,
) -> Result<(), WriteError> {
    let body = serde_json::json!({ "post": post, "mark": mark });
    let url = format!("{origin}/api/topics/{id}/seen");
    write(fetch, Method::Json, &url, body.to_string().as_bytes()).map(|_| ())
}

/// The most a form card's answer may be as sent (console-cards.md, Pressing a button).
pub(crate) const CARD_BODY: usize = 24 * 1024;

/// `POST <origin>/api/questions/<id>/answer` with the option chosen, the note under it when one
/// was written, and the files uploaded for it. A question that holds a keep-list item is
/// answered signed ([`signed::write_if_asked`]).
pub(crate) fn answer(
    fetch: &dyn Fetch,
    passkey: &dyn Passkey,
    origin: &str,
    id: u64,
    option: &str,
    note: &str,
    files: &[u64],
) -> Result<(), WriteError> {
    let mut body = serde_json::json!({ "option": option });
    if !note.trim().is_empty() {
        body["text"] = note.trim().into();
    }
    if !files.is_empty() {
        body["files"] = files.into();
    }
    let path = format!("/api/questions/{id}/answer");
    signed::write_if_asked(fetch, passkey, origin, &path, body.to_string().as_bytes()).map(|_| ())
}

/// `POST <origin>/api/questions/<id>/answer` with the button pressed on a form card and its
/// values. A body over [`CARD_BODY`] is not sent.
pub(crate) fn answer_card(
    fetch: &dyn Fetch,
    passkey: &dyn Passkey,
    origin: &str,
    id: u64,
    source: &str,
    values: &Map<String, Value>,
) -> Result<(), WriteError> {
    let body = serde_json::json!({ "source": source, "values": values }).to_string();
    if body.len() > CARD_BODY {
        return Err(WriteError::Refused(
            "your answers are too long. Shorten them".into(),
        ));
    }
    let path = format!("/api/questions/{id}/answer");
    signed::write_if_asked(fetch, passkey, origin, &path, body.as_bytes()).map(|_| ())
}

/// Closes question `id` to the owner with only `note`, choosing nothing (console-api.md, Writes):
/// a session write, never a signed one.
pub(crate) fn close(
    fetch: &dyn Fetch,
    origin: &str,
    id: u64,
    note: &str,
    files: &[u64],
) -> Result<(), WriteError> {
    let mut body = serde_json::json!({ "text": note.trim() });
    if !files.is_empty() {
        body["files"] = files.into();
    }
    let url = format!("{origin}/api/questions/{id}/close");
    write(fetch, Method::Json, &url, body.to_string().as_bytes()).map(|_| ())
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Thread {
    pub(crate) id: u64,
    pub(crate) title: String,
    pub(crate) state: String,
    /// The thread's subscribers (the console's `subscribers`; `members` before subscriptions).
    #[serde(default, alias = "subscribers")]
    pub(crate) members: Vec<String>,
    /// Who owes the next move: `owner` among them while a question waits for the owner.
    #[serde(default)]
    pub(crate) owes: Vec<String>,
    #[serde(deserialize_with = "posts")]
    pub(crate) posts: Vec<Post>,
    #[serde(default)]
    pub(crate) activity: Vec<Activity>,
    /// Where each role taking part is to run and runs, for this thread.
    #[serde(default)]
    pub(crate) role_machines: Vec<super::machines::InThread>,
    /// It holds the owner's unread mark.
    #[serde(default)]
    pub(crate) marked: bool,
    /// The number of its newest unread mark, which the seen write of an opening sends.
    #[serde(default)]
    pub(crate) mark: u64,
    /// The thread's kind: `park` for a stop's thread, whose bar offers the owner's park writes.
    #[serde(default)]
    pub(crate) kind: String,
    /// Whom the root is addressed to: `owner` for a card to the owner.
    #[serde(default)]
    pub(crate) to: Option<String>,
    /// On a park thread, what the owner may do (`plain`, `push`, `unknown`, `close`); else null.
    #[serde(default)]
    pub(crate) park_offer: Option<String>,
    /// With `?q=`: the posts that hold the words, oldest first.
    #[serde(default)]
    pub(crate) matches: Vec<u64>,
    /// The slug of its channel; none for General and Direct.
    #[serde(default)]
    pub(crate) work: Option<String>,
    /// On a thread inside a Direct conversation, the standing topic it is in (D-998-1).
    #[serde(default)]
    pub(crate) direct_in: Option<u64>,
    /// On a standing topic or a thread inside one, its role: the `to` of a reply in it (t-1147).
    #[serde(default)]
    pub(crate) direct_role: Option<String>,
    /// A topic split out of a Direct conversation, rather than the conversation itself.
    #[serde(default)]
    pub(crate) direct_split: bool,
    /// The clearing line when a withdrawal or dismissal, not an answer, settled the thread
    /// (console-api.md, `resolution`): the card shows it, though the event is outside the loaded
    /// posts.
    #[serde(default)]
    pub(crate) resolution: Option<String>,
    /// The ticket it is about.
    #[serde(default)]
    pub(crate) ticket: Option<String>,
    /// The current title of the root's ticket; none without a ticket the console can read.
    #[serde(default)]
    pub(crate) ticket_title: Option<String>,
    /// The repo of the ticket it is about, `<owner>/<name>`: where a bare `PR #<n>` goes.
    #[serde(default)]
    pub(crate) ticket_repo: Option<String>,
    /// Sent with no role named, so it went to the triage role.
    #[serde(default)]
    pub(crate) triage_note: bool,
    /// The names the root tagged.
    #[serde(default)]
    pub(crate) root_tags: Vec<String>,
    /// The thread its root points at.
    #[serde(default)]
    pub(crate) continues: Option<Linked>,
    /// The threads that continue it.
    #[serde(default)]
    pub(crate) continued_in: Vec<Linked>,
    /// Each ticket the thread names or filed (console-api.md, `refs[]`), for its rail.
    #[serde(default)]
    pub(crate) refs: Vec<Ref>,
    /// The items on its channel's shelf that came from it (console-api.md, `shelf[]`), oldest
    /// first, for its rail.
    #[serde(default)]
    pub(crate) shelf: Vec<super::shelf::Item>,
    /// The roles a reply would reach on this read; absent on older servers.
    #[serde(default)]
    pub(crate) reply_goes_to: Option<ReplyGoesTo>,
    /// On a stand-up's thread, what stands at its head (console-api.md, Stand-ups).
    #[serde(default)]
    pub(crate) standup: Option<Standup>,
    /// The owner's model pick for the thread; `None` where the thread takes none.
    #[serde(default)]
    pub(crate) model_pick: Option<String>,
    /// The owner's effort pick, likewise.
    #[serde(default)]
    pub(crate) effort_pick: Option<String>,
}

/// The server's current lead and roles waiting on the owner.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct ReplyGoesTo {
    pub(crate) lead: Vec<String>,
    pub(crate) waiting: Vec<String>,
}

/// A role working on this thread or holding its newest owner post.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Activity {
    pub(crate) role: String,
    pub(crate) state: String,
    pub(crate) since: i64,
}

/// The `standup` of a stand-up's thread.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Standup {
    /// The chair's summary; none until there is one.
    #[serde(default)]
    pub(crate) summary: Option<StandupSummary>,
    /// How many posts go under "What the roles wrote".
    #[serde(default)]
    pub(crate) folded: u64,
    /// Closed with no summary.
    #[serde(default)]
    pub(crate) ended_without_summary: bool,
}

/// The post that is a stand-up's summary.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct StandupSummary {
    pub(crate) id: u64,
    /// Newer than the thread's read mark.
    #[serde(default)]
    pub(crate) unread: bool,
}

impl Thread {
    /// The post a list entry's text is from: the one the entry names (`Row::text_post`), as a
    /// stand-up's does; else the thread's first. None for a stand-up's entry that names none.
    pub(crate) fn entry_post(self, named: Option<u64>) -> Option<Post> {
        match named {
            Some(id) => self.posts.into_iter().find(|p| p.id == id),
            None if self.standup.is_none() => self.posts.into_iter().next(),
            None => None,
        }
    }
}

/// Another thread named by this one.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Linked {
    pub(crate) id: u64,
    pub(crate) title: String,
}

/// A ticket named in the thread or filed from it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Ref {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) state: String,
    /// Filed from this thread: its `topic` is this thread.
    #[serde(default)]
    pub(crate) made_here: bool,
    /// Parked on the owner (parks.md).
    #[serde(default)]
    pub(crate) waits_on_owner: bool,
    /// The text to show: `t-<n>`, or `#<issue>`.
    #[serde(rename = "ref")]
    pub(crate) shown: String,
}

impl Ref {
    pub(crate) fn done(&self) -> bool {
        self.state == "done"
    }
}

impl Thread {
    /// The role of a Direct thread. A standing topic and a thread inside one (`direct_in`) carry
    /// the conversation's role as `direct_role`, whatever its replies were addressed to or who
    /// else subscribes (t-1257): that recorded role is the answer. Inside a conversation with no
    /// `direct_role` there is no role, never a guess at one. Any other thread: no channel, the
    /// owner and one role, and not a triage note whose root tags a role (console-api.md,
    /// `topics[].triage_note`).
    pub(crate) fn direct_role(&self) -> Option<&str> {
        if let Some(role) = self.direct_role.as_deref().filter(|r| !r.is_empty()) {
            return Some(role);
        }
        if self.direct_in.is_some() {
            return None;
        }
        let tagged = self.triage_note && self.root_tags.iter().any(|n| n != "owner");
        if self.work.is_some() || self.members.len() != 2 || tagged {
            return None;
        }
        if !self.members.iter().any(|m| m == "owner") {
            return None;
        }
        self.members
            .iter()
            .find(|m| *m != "owner")
            .map(String::as_str)
    }

    /// Whether `post` is the thread's root, which has no Reply: replying to the thread is the box
    /// itself. A Direct conversation has no root in this sense; every message keeps Reply, but a thread under one of its messages has its first post as root
    /// (console-api.md, Screens, "A post's actions", row "The root").
    pub(crate) fn is_root(&self, post: u64) -> bool {
        (self.direct_in.is_some() || self.direct_split || self.direct_role().is_none())
            && self.posts.first().is_some_and(|p| p.id == post)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Post {
    pub(crate) id: u64,
    /// The model that wrote a role's post, by its name; `None` where none is stored.
    #[serde(default)]
    pub(crate) model: Option<String>,
    /// Under a stand-up's row "What the roles wrote" (console-api.md, Stand-ups).
    #[serde(default)]
    pub(crate) folded: bool,
    /// Its reactions, each emoji with who used it, in the order first used.
    #[serde(default)]
    pub(crate) reactions: Vec<super::reactions::Reaction>,
    /// Milliseconds since 1970 UTC.
    pub(crate) at: i64,
    pub(crate) sender: String,
    /// Names explicitly addressed and informed; absent on older servers.
    #[serde(default, rename = "for")]
    pub(crate) for_names: Vec<String>,
    #[serde(default)]
    pub(crate) fyi: Vec<String>,
    pub(crate) kind: String,
    pub(crate) text: String,
    /// Skills explicitly selected for this post, rather than slash words in its text.
    #[serde(default)]
    pub(crate) skills: Vec<String>,
    /// Its first line, as `yardd` keeps it; the text's first line when absent.
    #[serde(default)]
    pub(crate) headline: Option<String>,
    /// It has a page, read on its own (board.md, "A post's page"); false while pages are off.
    #[serde(default)]
    pub(crate) page: bool,
    /// The page's plain form, exactly as `text` (or a question's last context entry) holds it.
    #[serde(default)]
    pub(crate) page_text: Option<String>,
    /// A card's fold from `yardd`: a command and log names (Amendment 14, "The detail").
    #[serde(default)]
    pub(crate) detail: Option<String>,
    /// `yardd` wrote this post by the card rule (Amendment 14).
    #[serde(default)]
    pub(crate) card_rule: bool,
    /// A role's form card on a question (console-cards.md), drawn when [`FormCard::of`] reads it;
    /// null on any other post.
    #[serde(default)]
    pub(crate) card: Value,
    /// A form card's text form, for a client that does not draw its version.
    #[serde(default)]
    pub(crate) card_text: Option<String>,
    /// On the owner's answer to a form card: the button pressed and the values sent.
    #[serde(default)]
    pub(crate) card_answer: Option<CardAnswer>,
    #[serde(default)]
    pub(crate) question: Option<Question>,
    /// On a question: the post that answered it.
    #[serde(default)]
    pub(crate) answered: Option<u64>,
    /// On a question: whom it asks, `owner` or a role.
    #[serde(default)]
    pub(crate) to: Option<String>,
    /// On the owner's posts: each role that has picked it up, and when.
    #[serde(default)]
    pub(crate) picked_up: Vec<PickedUp>,
    #[serde(default)]
    pub(crate) picked_up_by_all: bool,
    /// Its files, in the order they were added, removed ones included.
    #[serde(default)]
    pub(crate) files: Vec<super::files::File>,
    /// The repo the post names, when it has one: a `PR #<n>` in it goes to that repo's GitHub
    /// when it is written `<owner>/<name>` (app.md, Links in a post).
    #[serde(default)]
    pub(crate) repo: Option<String>,
    /// In a standing topic's read, the top-level message whose thread holds this post; none for
    /// a top-level message and outside a standing topic (console-api.md, Direct; D-998-1).
    #[serde(default)]
    pub(crate) thread: Option<u64>,
    /// The ticket the post itself names, and that ticket's current title (app.md, The ticket a
    /// thread is about).
    #[serde(default)]
    pub(crate) ticket: Option<String>,
    #[serde(default)]
    pub(crate) ticket_title: Option<String>,
    /// Which text of the post this is: 1, and one more for each edit.
    #[serde(default)]
    pub(crate) revision: u64,
    /// Its text was edited: `GET /api/posts/{id}/history` holds what it said before.
    #[serde(default)]
    pub(crate) edited: bool,
}

/// `posts[].open_question`: a waiting question whose post reads as text, for an app that answers
/// only a thread's latest one (console-api/board.md, One question's own state).
#[derive(Deserialize)]
struct OpenQuestion {
    text: String,
    question: Question,
}

/// A thread's posts, each `open_question` put back as the card it is.
fn posts<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Vec<Post>, D::Error> {
    #[derive(Deserialize)]
    struct Read {
        #[serde(flatten)]
        post: Post,
        #[serde(default)]
        open_question: Option<OpenQuestion>,
    }
    let read = Vec::<Read>::deserialize(from)?;
    Ok(read
        .into_iter()
        .map(
            |Read {
                 mut post,
                 open_question,
             }| {
                if let Some(open) = open_question {
                    post.text = open.text;
                    post.question = Some(open.question);
                }
                post
            },
        )
        .collect())
}

impl Post {
    /// A card `yardd` wrote, with its detail.
    pub(crate) fn alert(&self) -> bool {
        self.card_rule
    }

    /// A role's form card, whatever its version.
    pub(crate) fn form(&self) -> Option<&Value> {
        self.card.as_object().map(|_| &self.card)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct PickedUp {
    pub(crate) role: String,
    pub(crate) at: i64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Question {
    #[serde(default)]
    pub(crate) context: Vec<String>,
    #[serde(default)]
    pub(crate) options: Vec<QuestionOption>,
    #[serde(default)]
    pub(crate) recommendation: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct QuestionOption {
    pub(crate) key: String,
    pub(crate) label: String,
    #[serde(default)]
    pub(crate) recommended: bool,
    /// The option's prose; an older option has `for` and `against` lines instead.
    #[serde(default)]
    pub(crate) body: Vec<String>,
    #[serde(default, rename = "for")]
    pub(crate) pros: Vec<String>,
    #[serde(default)]
    pub(crate) against: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct CardAnswer {
    pub(crate) source: String,
    #[serde(default)]
    pub(crate) values: Map<String, Value>,
}

/// The form card version the app draws (console-cards.md, The format).
pub(crate) const CARD_VERSION: u64 = 1;

/// A form card the app draws: version [`CARD_VERSION`], every field of a kind it knows.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct FormCard {
    pub(crate) v: u64,
    pub(crate) fields: Vec<Field>,
    pub(crate) buttons: Vec<CardButton>,
    #[serde(default)]
    pub(crate) values: Map<String, Value>,
}

impl FormCard {
    /// The card in `card`, or `None` when its version is not [`CARD_VERSION`] or a field is of a
    /// kind the app does not know: it then shows its text form.
    pub(crate) fn of(card: &Value) -> Option<FormCard> {
        serde_json::from_value::<FormCard>(card.clone())
            .ok()
            .filter(|c| c.v == CARD_VERSION)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Default)]
pub(crate) struct FieldRules {
    #[serde(default)]
    pub(crate) required: bool,
    pub(crate) show_when: Option<ShowWhen>,
    pub(crate) min_len: Option<usize>,
    pub(crate) max_len: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct ShowWhen {
    pub(crate) field: String,
    pub(crate) equals: Value,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub(crate) enum Field {
    Note {
        text: String,
    },
    Text {
        key: String,
        label: String,
        /// `one` (the default) or `many`.
        #[serde(default)]
        lines: Option<String>,
        #[serde(flatten)]
        rules: FieldRules,
    },
    Number {
        key: String,
        label: String,
        #[serde(default)]
        min: Option<f64>,
        #[serde(default)]
        max: Option<f64>,
        #[serde(default)]
        step: Option<f64>,
        #[serde(flatten)]
        rules: FieldRules,
    },
    Date {
        key: String,
        label: String,
        #[serde(default)]
        time: bool,
        #[serde(default)]
        min: Option<String>,
        #[serde(default)]
        max: Option<String>,
        #[serde(flatten)]
        rules: FieldRules,
    },
    Check {
        key: String,
        label: String,
        #[serde(flatten)]
        rules: FieldRules,
    },
    Pick {
        key: String,
        label: String,
        options: Vec<PickOption>,
        #[serde(default)]
        many: bool,
        #[serde(flatten)]
        rules: FieldRules,
    },
}

impl Field {
    pub(crate) fn rules(&self) -> Option<&FieldRules> {
        match self {
            Self::Note { .. } => None,
            Self::Text { rules, .. }
            | Self::Number { rules, .. }
            | Self::Date { rules, .. }
            | Self::Check { rules, .. }
            | Self::Pick { rules, .. } => Some(rules),
        }
    }

    /// The key and label of a field that takes a value.
    pub(crate) fn named(&self) -> Option<(&str, &str)> {
        match self {
            Field::Note { .. } => None,
            Field::Text { key, label, .. }
            | Field::Number { key, label, .. }
            | Field::Date { key, label, .. }
            | Field::Check { key, label, .. }
            | Field::Pick { key, label, .. } => Some((key, label)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct PickOption {
    pub(crate) label: String,
    pub(crate) value: Value,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct CardButton {
    pub(crate) id: String,
    pub(crate) label: String,
    #[serde(default)]
    pub(crate) primary: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{Fake, Passkeys, thread::THREADS};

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
    fn a_thread_under_a_direct_message_has_a_root_and_names_its_role_only_from_the_read() {
        let post = |id: u64| {
            serde_json::json!({"id": id, "at": 1, "sender": "owner",
            "kind": "message", "text": "x"})
        };
        let read = |extra: serde_json::Value| -> Thread {
            let mut b = serde_json::json!({"id": 9, "title": "T", "state": "open",
                "direct_in": 80, "members": ["owner", "flywheel", "design"],
                "posts": [post(1), post(2)]});
            b.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            serde_json::from_value(b).unwrap()
        };
        let t = read(serde_json::json!({"direct_role": "design"}));
        assert!(
            t.posts[0].for_names.is_empty() && t.posts[0].fyi.is_empty(),
            "older servers have no recipient fields"
        );
        assert_eq!(t.direct_role(), Some("design"));
        assert!(
            t.is_root(1) && !t.is_root(2),
            "the thread's first post is its root"
        );
        // An older server sends no role: no guess from the subscribers.
        for members in [
            serde_json::json!(["owner", "flywheel", "design"]),
            serde_json::json!(["owner", "flywheel"]),
            serde_json::json!([]),
        ] {
            let old = read(serde_json::json!({ "members": members }));
            assert_eq!(old.direct_role(), None, "{members}");
        }
    }

    #[test]
    fn split_direct_topic_keeps_its_role_and_has_a_root() {
        let t: Thread = serde_json::from_value(serde_json::json!({
            "id": 9, "title": "T", "state": "open", "direct_split": true,
            "direct_role": "flywheel", "members": ["owner", "flywheel", "design"],
            "posts": [{"id": 1, "at": 1, "sender": "owner", "kind": "message", "text": "x"}]
        }))
        .unwrap();
        assert_eq!(t.direct_role(), Some("flywheel"));
        assert!(t.is_root(1));
    }

    #[test]
    fn a_thread_reads_its_refs_and_a_fixture_without_them_reads_none() {
        let fake = Fake::console();
        let older = serde_json::json!({"id": 501, "title": "T", "state": "open", "posts": []});
        fake.serve("/api/topics/501", older.to_string());
        assert!(get(&fake, ORIGIN, 501).unwrap().refs.is_empty());
        let body = serde_json::json!({"id": 500, "title": "T", "state": "open", "posts": [], "refs": [
            {"id": "t-9", "title": "Nine", "state": "parked", "made_here": true,
             "waits_on_owner": true, "ref": "t-9"},
            {"id": "t-12", "title": "Twelve", "state": "done", "ref": "#40"},
        ]});
        fake.serve("/api/topics/500", body.to_string());
        let refs = get(&fake, ORIGIN, 500).unwrap().refs;
        assert_eq!(refs.len(), 2);
        assert!(refs[0].made_here && refs[0].waits_on_owner && !refs[0].done());
        assert_eq!(
            (refs[1].shown.as_str(), refs[1].made_here, refs[1].done()),
            ("#40", false, true)
        );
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
        let fake = Fake::console();
        let t = get(&fake, ORIGIN, 1).unwrap();
        assert_eq!(t.posts[0].sender, "coordinator");
        assert_eq!(t.posts[0].at, 1_796_213_400_000);
        assert_eq!(t.posts[0].kind, "question");
        assert!(t.posts[0].skills.is_empty());

        fake.serve(
            "/api/topics/500",
            serde_json::json!({
                "id": 500, "title": "T", "state": "open", "posts": [
                    {"id": 1, "at": 1, "sender": "owner", "kind": "message",
                     "text": "/review /ordinary", "skills": ["review"]},
                    {"id": 2, "at": 1, "sender": "owner", "kind": "message", "text": "/review"}
                ]
            })
            .to_string(),
        );
        let t = get(&fake, ORIGIN, 500).unwrap();
        assert_eq!(t.posts[0].skills, ["review"]);
        assert!(
            t.posts[1].skills.is_empty(),
            "older posts have no selected skills"
        );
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
        reply(&fake, ORIGIN, 10, "Yes \"A\"", &[3], None, &[], &[], None).unwrap();
        let written = fake.written();
        assert_eq!(written.len(), 1);
        let (method, url, body) = &written[0];
        assert_eq!(*method, Method::Json);
        assert_eq!(url, &format!("{ORIGIN}/api/topics/10/reply"));
        let body: serde_json::Value = serde_json::from_slice(body).unwrap();
        assert_eq!(
            body,
            serde_json::json!({"text": "Yes \"A\"", "reply_to": null, "tags": [], "files": [3]})
        );
    }

    #[test]
    fn a_reply_names_its_roles_and_skills() {
        let fake = Fake::console();
        fake.answer_writes(200, r#"{"ok":true,"text":"Sent","post":99}"#);
        let tags = ["surveyor".to_owned(), "design".to_owned()];
        reply(
            &fake,
            ORIGIN,
            10,
            "@surveyor @design",
            &[],
            None,
            &tags,
            &["diagnose".into()],
            None,
        )
        .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&fake.written()[0].2).unwrap();
        assert_eq!(body["tags"], serde_json::json!(["surveyor", "design"]));
        assert_eq!(body["skills"], serde_json::json!(["diagnose"]));
    }

    #[test]
    fn a_reply_carries_the_post_it_quotes() {
        let fake = Fake::console();
        fake.answer_writes(200, r#"{"ok":true,"text":"Sent","post":99}"#);
        reply(&fake, ORIGIN, 10, "Yes", &[], Some(18), &[], &[], None).unwrap();
        let body: serde_json::Value = serde_json::from_slice(&fake.written()[0].2).unwrap();
        assert_eq!(body["reply_to"], 18);
    }

    #[test]
    fn a_seen_mark_is_json_with_the_post() {
        let fake = Fake::console();
        seen(&fake, ORIGIN, 10, 18, 4).unwrap();
        let written = fake.written();
        assert_eq!(written.len(), 1);
        assert_eq!(written[0].0, Method::Json);
        assert_eq!(written[0].1, format!("{ORIGIN}/api/topics/10/seen"));
        let body: serde_json::Value = serde_json::from_slice(&written[0].2).unwrap();
        assert_eq!(body, serde_json::json!({"post": 18, "mark": 4}));
    }

    #[test]
    fn a_refused_reply_says_why() {
        let fake = Fake::console();
        fake.answer_writes(409, r#"{"ok":false,"error":"closed"}"#);
        assert_eq!(
            reply(&fake, ORIGIN, 10, "x", &[], None, &[], &[], None),
            Err(WriteError::Refused("closed".into()))
        );
        fake.answer_writes(401, r#"{"ok":false,"error":"sign_in"}"#);
        assert_eq!(
            reply(&fake, ORIGIN, 10, "x", &[], None, &[], &[], None),
            Err(WriteError::SignIn)
        );
    }

    fn bodies(fake: &Fake) -> Vec<(String, serde_json::Value)> {
        fake.written()
            .into_iter()
            .map(|(m, url, body)| {
                assert_eq!(m, Method::Json);
                (url, serde_json::from_slice(&body).unwrap())
            })
            .collect()
    }

    #[test]
    fn a_question_reads_its_options_and_whom_it_asks() {
        let t = get(&Fake::console(), ORIGIN, 10).unwrap();
        assert_eq!(t.owes, ["owner"]);
        let q = t.posts.iter().find(|p| p.id == 18).unwrap();
        assert_eq!(q.to.as_deref(), Some("owner"));
        assert_eq!(q.answered, None);
        let question = q.question.as_ref().unwrap();
        assert_eq!(question.options[0].key, "A");
        assert!(question.options[0].recommended);
        assert_eq!(question.options[0].pros, ["No touches after sign-in."]);
        let t = get(&Fake::console(), ORIGIN, 30).unwrap();
        assert_eq!(
            t.posts.iter().find(|p| p.id == 34).unwrap().answered,
            Some(35)
        );
    }

    #[test]
    fn an_answer_sends_the_option_and_a_note_when_there_is_one() {
        let fake = Fake::console();
        answer(&fake, &Passkeys::signing(), ORIGIN, 18, "A", "  ", &[]).unwrap();
        answer(
            &fake,
            &Passkeys::signing(),
            ORIGIN,
            18,
            "B",
            " Only this week. ",
            &[],
        )
        .unwrap();
        let sent = bodies(&fake);
        assert_eq!(sent[0].0, format!("{ORIGIN}/api/questions/18/answer"));
        assert_eq!(sent[0].1, serde_json::json!({"option": "A"}));
        assert_eq!(
            sent[1].1,
            serde_json::json!({"option": "B", "text": "Only this week."})
        );
    }

    #[test]
    fn an_answer_carries_the_files_and_a_keep_list_answer_is_signed_for_its_body() {
        let fake = Fake::console();
        answer(&fake, &Passkeys::signing(), ORIGIN, 18, "A", "", &[7, 9]).unwrap();
        assert_eq!(
            bodies(&fake)[0].1,
            serde_json::json!({"option": "A", "files": [7, 9]})
        );
        let fake = Fake::console();
        fake.require_signing("/api/questions/18/answer");
        answer(&fake, &Passkeys::signing(), ORIGIN, 18, "A", "ok", &[]).unwrap();
        let asked: serde_json::Value = serde_json::from_str(&fake.challenges()[0]).unwrap();
        assert_eq!(asked["path"], "/api/questions/18/answer");
        assert_eq!(asked["body"], r#"{"option":"A","text":"ok"}"#);
        assert_eq!(fake.headers()[0].1, "X-Yard-Challenge: c-1");
        let mut values = Map::new();
        values.insert("day".into(), "2026-12-10".into());
        let fake = Fake::console();
        fake.require_signing("/api/questions/40/answer");
        answer_card(&fake, &Passkeys::signing(), ORIGIN, 40, "go", &values).unwrap();
        assert_eq!(fake.headers().len(), 1);
    }

    #[test]
    fn a_card_answer_sends_the_button_and_values_up_to_24_kb() {
        let fake = Fake::console();
        let mut values = Map::new();
        values.insert("day".into(), "2026-12-10".into());
        answer_card(&fake, &Passkeys::signing(), ORIGIN, 40, "go", &values).unwrap();
        let sent = bodies(&fake);
        assert_eq!(sent[0].0, format!("{ORIGIN}/api/questions/40/answer"));
        assert_eq!(
            sent[0].1,
            serde_json::json!({"source": "go", "values": {"day": "2026-12-10"}})
        );
        // `{"source":"go","values":{"note":""}}` is 36 bytes around the note.
        values.insert("note".into(), "x".repeat(CARD_BODY - 36 - 25).into());
        assert!(
            answer_card(&fake, &Passkeys::signing(), ORIGIN, 40, "go", &values).is_ok(),
            "24 KB is sent"
        );
        values.insert("note".into(), "\"".repeat(CARD_BODY / 2).into());
        let refused =
            answer_card(&fake, &Passkeys::signing(), ORIGIN, 40, "go", &values).unwrap_err();
        assert!(refused.line().contains("too long"), "{refused:?}");
        assert_eq!(fake.written().len(), 2, "the long one is not sent");
    }

    #[test]
    fn a_form_card_of_another_version_or_an_unknown_field_is_not_drawn() {
        let card = serde_json::json!({"v": 1, "fields": [{"type": "check", "key": "k", "label": "K"}],
            "buttons": [{"id": "go", "label": "Go", "says": "Go"}], "values": {"k": false}});
        assert!(FormCard::of(&card).is_some());
        let mut later = card.clone();
        later["v"] = 2.into();
        assert!(FormCard::of(&later).is_none());
        let mut unknown = card.clone();
        unknown["fields"][0]["type"] = "colour".into();
        assert!(FormCard::of(&unknown).is_none());
    }
}
