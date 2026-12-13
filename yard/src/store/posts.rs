//! The board: posts an agent or the owner writes on purpose. A post is not an
//! event and the conductor never reads one.
//!
//! A topic is a root post, a question or a note, and every `reply`, `answer`
//! and `closed` post that replies into it. Each of those carries the root's
//! id in `topic`. A topic is open until an `answer` or a `closed` post is in
//! it, and open again once a reopen `event` answers that post.

use std::collections::HashMap;

use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use super::{Store, StoreError, parsed};
use crate::ports::github::redact::Known;
use crate::types::{TicketId, Timestamp};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PostKind {
    Question,
    Answer,
    Decision,
    Alert,
    Report,
    Note,
    Reply,
    Closed,
    /// A commitment fired: written by `yardd` only.
    Due,
    /// A ticket parked: a topic from `yardd` to the park's taker, written
    /// and closed by `yardd` only (`docs/design/parks.md`, section 2).
    Park,
    /// A fact about a topic, such as a member added: written by `yardd`
    /// only, inside a topic. It makes no one owe and starts nothing.
    Event,
    /// The owner pressed a console button: written by the console only, to
    /// `all`, one plain line. It opens no topic and makes no one owe.
    Action,
    /// A role's session asks the owner for a tool call (harness.md,
    /// Amendment 2026-12-05): written by `yardd` only, from the role to the
    /// owner. It opens a topic the owner owes until the request is answered
    /// or expires, which closes it.
    Permission,
}

impl PostKind {
    /// The word the kind is written as: the same word it has in JSON and in
    /// the table.
    pub fn word(self) -> &'static str {
        match self {
            PostKind::Question => "question",
            PostKind::Answer => "answer",
            PostKind::Decision => "decision",
            PostKind::Alert => "alert",
            PostKind::Report => "report",
            PostKind::Note => "note",
            PostKind::Reply => "reply",
            PostKind::Closed => "closed",
            PostKind::Due => "due",
            PostKind::Park => "park",
            PostKind::Event => "event",
            PostKind::Action => "action",
            PostKind::Permission => "permission",
        }
    }

    /// A question, a note, a park or a permission: the kinds that open a
    /// topic.
    pub(super) fn opens_topic(self) -> bool {
        matches!(
            self,
            PostKind::Question | PostKind::Note | PostKind::Park | PostKind::Permission
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Post {
    pub id: i64,
    pub at: Timestamp,
    pub sender: String,
    /// A name, or `all` for everyone.
    pub addressee: String,
    pub kind: PostKind,
    pub ticket: Option<TicketId>,
    /// The post this one replies to. A reply's, answer's or close's is in its
    /// topic.
    pub reply_to: Option<i64>,
    /// Kept exactly as written.
    pub body: String,
    /// The root's id, on a reply, answer or close; none on any other post.
    /// Left out of JSON when none, so a post outside a reply keeps the shape
    /// it had before topics.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topic: Option<i64>,
    /// The names the post tagged: each must answer.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// The names the post copied in: each may want to read it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cc: Vec<String>,
    /// A decision's reach, document and what it replaces; none on posts of
    /// other kinds. In JSON its fields sit beside the post's.
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub decision: Option<super::reach::Reach>,
    /// One line of at most 140 bytes saying what the post changes for its
    /// reader. None for the owner's posts and posts from before the column.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headline: Option<String>,
    /// A reply that asks nothing (`yard post --quiet`): addressed to `all`,
    /// it makes no one owe and starts no activation.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
    /// What `yardd` puts under "Show the detail", apart from the text it
    /// composes: a park's `seen`, commands, log names. None on every post
    /// but `yardd`'s, and on posts from before the column.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// On a role's question to the owner: its card as the role wrote it,
    /// with `v` (`docs/design/console-cards.md`). None on every other post.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub card: Option<serde_json::Value>,
    /// The card's text form, derived when the post was written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub card_text: Option<String>,
    /// On the owner's answer by a card's button: `source`, `values`,
    /// `changed` and `signed`. None on every other post.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub card_answer: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPost {
    pub sender: String,
    /// Needed for a post that opens no topic. A reply's or answer's is the
    /// other party of its topic; when given, it must be that.
    pub addressee: Option<String>,
    pub kind: PostKind,
    pub ticket: Option<TicketId>,
    pub reply_to: Option<i64>,
    pub body: String,
}

/// Which posts a read returns: those for `addressee` or `all`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PostFilter<'a> {
    pub addressee: &'a str,
    /// Only posts with an id above this.
    pub after: i64,
    pub kind: Option<PostKind>,
    /// Only questions whose topic is open.
    pub open_questions: bool,
}

/// The body of a question: a JSON object, checked by `yard post --kind
/// question`. Every other kind's body is plain text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionBody {
    /// A short label: the repo, or a few words.
    pub topic: String,
    /// It asks approval for a keep-list matter.
    pub keep_list: bool,
    /// The question in one sentence.
    pub title: String,
    /// Facts the owner needs.
    pub context: Vec<String>,
    pub options: Vec<QuestionOption>,
    /// The recommendation and why.
    pub recommendation: String,
    /// The whole change the question is about, file by file, drawn under
    /// "The whole change" (console-api.md Amendment 14). Most questions
    /// carry none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diffs: Vec<QuestionDiff>,
}

/// One file's diff in a question: all of it, and how many of its lines the
/// card draws before "<n> more lines", which opens the rest in place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionDiff {
    pub path: String,
    pub text: String,
    pub shown: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionOption {
    /// `A`, `B`, …
    pub key: String,
    pub label: String,
    pub recommended: bool,
    /// The option argued in prose, one string a paragraph (console-api.md
    /// Amendment 20). A new option carries it, or `for` and `against`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub body: Vec<String>,
    /// Arguments for and against: the older form, still read for the
    /// questions stored with it.
    #[serde(rename = "for", default, skip_serializing_if = "Option::is_none")]
    pub for_: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub against: Option<Vec<String>>,
}

impl QuestionBody {
    /// The body of a question post, or why it is not one.
    pub fn parse(body: &str) -> Result<QuestionBody, String> {
        // Serde reads a struct from an array too, by position; the body is an
        // object, and so is each option.
        let value: serde_json::Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
        let options = value.get("options").and_then(|options| options.as_array());
        let objects = value.is_object()
            && options.is_none_or(|options| options.iter().all(|option| option.is_object()));
        if !objects {
            return Err("the body and each option must be a JSON object, not an array".into());
        }
        serde_json::from_value(value).map_err(|error| error.to_string())
    }

    /// The body of a new question post: [`QuestionBody::parse`], then each
    /// option's `body`, if given, holds a paragraph (an empty list is not
    /// an absent one), then [`QuestionBody::check_options`].
    pub fn parse_new(body: &str) -> Result<QuestionBody, String> {
        let question = QuestionBody::parse(body)?;
        let value: serde_json::Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
        let raw = value["options"].as_array().into_iter().flatten();
        for (option, raw) in question.options.iter().zip(raw) {
            if raw
                .get("body")
                .is_some_and(|body| body == &serde_json::json!([]))
            {
                return Err(format!(
                    "option {} has an empty body: write at least one paragraph, or leave body out",
                    option.key
                ));
            }
        }
        question.check_options()?;
        Ok(question)
    }

    /// Whether a new question's options are each written in one form: a
    /// `body` of at least one paragraph, or both `for` and `against`, never
    /// both forms. Stored questions are read whatever they hold.
    pub fn check_options(&self) -> Result<(), String> {
        for option in &self.options {
            let key = &option.key;
            let argued = option.for_.is_some() && option.against.is_some();
            let paired = option.for_.is_some() || option.against.is_some();
            match (option.body.is_empty(), argued, paired) {
                (false, _, true) => {
                    return Err(format!(
                        "option {key} has both body and for/against: write its prose in body only"
                    ));
                }
                (true, false, _) => {
                    return Err(format!(
                        "option {key} needs body (its prose, at least one paragraph), or both for and against"
                    ));
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// A root post and every post in its topic after it, oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Topic {
    pub root: Post,
    pub replies: Vec<Post>,
    pub open: bool,
    /// Who owes the next post while the topic is open, comma-separated in
    /// join order (contracts.md, Board): a name with an unanswered question
    /// to it, and a name a post addressed or tagged that has not written
    /// since. None once closed, and while nobody owes.
    pub owes: Option<String>,
    /// The topic's members in join order, ties broken by name.
    pub members: Vec<String>,
    /// The title a rename stored on the root, if any. Read [`Topic::title`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stored_title: Option<String>,
}

impl Topic {
    fn new(root: Post, replies: Vec<Post>, members: Vec<String>) -> Topic {
        let open = !replies.iter().any(|post| closes(post, &root, &replies));
        let owes = match (open, root.kind) {
            (false, _) => None,
            // An open park stays with its taker, whoever writes in it.
            // A reopened park owes nothing: a reopen adds nothing owed.
            (true, PostKind::Park) if last_reopen(&replies).is_none() => {
                Some(root.addressee.clone())
            }
            (true, _) => owing(&root, &replies, &members),
        };
        Topic {
            root,
            replies,
            open,
            owes,
            members,
            stored_title: None,
        }
    }

    /// The thread's title: the one a rename stored, else the root
    /// question's title, else the first line of the root's text.
    pub fn title(&self) -> String {
        if let Some(title) = &self.stored_title {
            return title.clone();
        }
        let first_line = || self.root.body.lines().next().unwrap_or("").to_string();
        match self.root.kind {
            PostKind::Question => QuestionBody::parse(&self.root.body)
                .map_or_else(|_| first_line(), |question| question.title),
            _ => first_line(),
        }
    }

    /// The members other than `name`, comma-separated in join order. In a
    /// topic for `all` only its author and those who have written count,
    /// not names merely tagged or copied in; for every viewer it is `all`
    /// while nobody but its author has written.
    pub fn others(&self, name: &str) -> String {
        if self.root.addressee != "all" {
            let others: Vec<&str> = self
                .members
                .iter()
                .map(String::as_str)
                .filter(|member| *member != name)
                .collect();
            return others.join(",");
        }
        let wrote = |member: &str| {
            member == self.root.sender
                || self
                    .replies
                    .iter()
                    .any(|post| post.kind != PostKind::Event && post.sender == member)
        };
        let writers: Vec<&str> = self
            .members
            .iter()
            .map(String::as_str)
            .filter(|member| wrote(member))
            .collect();
        match writers.iter().all(|writer| *writer == self.root.sender) {
            true => "all".to_string(),
            false => writers
                .into_iter()
                .filter(|writer| *writer != name)
                .collect::<Vec<_>>()
                .join(","),
        }
    }

    /// Whether `name` owes the next post.
    pub fn owed_by(&self, name: &str) -> bool {
        self.owes
            .as_deref()
            .is_some_and(|owes| owes.split(',').any(|owing| owing == name))
    }

    /// The oldest post in the open topic that `name` still owes for: the
    /// one that has waited longest. `None` when `name` owes nothing. The
    /// topic must hold its `event` posts: the last reopen is one, and it
    /// settles what came before.
    pub fn owed_since(&self, name: &str) -> Option<&Post> {
        if !self.owed_by(name) {
            return None;
        }
        // An open park the owner took is owed from its root; a reopened one
        // owes only what a post since the reopen adds.
        if self.root.kind == PostKind::Park && last_reopen(&self.replies).is_none() {
            return Some(&self.root);
        }
        let posts: Vec<&Post> = std::iter::once(&self.root)
            .chain(&self.replies)
            .filter(|post| post.kind != PostKind::Event && !post.quiet)
            .collect();
        let reopened = last_reopen(&self.replies).unwrap_or(0);
        posts.iter().enumerate().find_map(|(i, post)| {
            let later = &posts[i + 1..];
            owes_for(
                post,
                later,
                &self.root,
                &self.replies,
                &self.members,
                reopened,
            )
            .contains(&name)
            .then_some(*post)
        })
    }

    /// Whether post `id` made `name` owe the next post: `name` owed it just
    /// after `id`, as the topic stood then, and did not just before. False
    /// when `id` is not in the topic, or when `name` already owed an earlier
    /// post, which `id` leaves owed.
    pub fn entered_owing_at(&self, id: i64, name: &str) -> bool {
        let upto = match id == self.root.id {
            true => 0,
            false => match self.replies.iter().position(|post| post.id == id) {
                Some(index) => index + 1,
                None => return false,
            },
        };
        let owed_upto = |upto: usize| {
            Topic::new(
                self.root.clone(),
                self.replies[..upto].to_vec(),
                self.members.clone(),
            )
            .owed_by(name)
        };
        owed_upto(upto) && (upto == 0 || !owed_upto(upto - 1))
    }

    /// The roles that owed the next post once the post `id` was written: who
    /// [`owing`] names for the topic as it stood at that post, by the same
    /// rule as `owes`, with `all` read as the members in a topic of two
    /// (console-api.md, "Whose pick-up counts"). Empty for an id not in the
    /// topic. The owner is not a role and is left out.
    pub fn owing_at(&self, id: i64) -> Vec<String> {
        let upto = match id == self.root.id {
            true => 0,
            false => match self.replies.iter().position(|post| post.id == id) {
                Some(index) => index + 1,
                None => return Vec::new(),
            },
        };
        let Some(owes) = owing(&self.root, &self.replies[..upto], &self.members) else {
            return Vec::new();
        };
        let mut names: Vec<String> = Vec::new();
        for name in owes.split(',') {
            let named = match name {
                "all" => self.members.clone(),
                name => vec![name.to_string()],
            };
            for name in named {
                if name != OWNER && name != "all" && !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        names
    }

    /// Whether `name` waits on another in this open topic: someone else owes,
    /// or `name`'s newest post went to the owner and the owner has not written
    /// since. The owner owes nothing for it but is still the one who writes
    /// next, whatever a third role posts in between (roles.md section 3,
    /// `waiting`).
    pub fn waits_on_other(&self, name: &str) -> bool {
        if !self.open || self.owed_by(name) {
            return false;
        }
        let posts: Vec<&Post> = std::iter::once(&self.root)
            .chain(&self.replies)
            .filter(|post| post.kind != PostKind::Event && !post.quiet)
            .collect();
        let mine = posts.iter().rposition(|post| post.sender == name);
        self.owes.is_some()
            || mine.is_some_and(|i| {
                posts[i].addressee == OWNER
                    && posts[i + 1..].iter().all(|post| post.sender != OWNER)
            })
    }
}

/// The longest title a rename stores, in bytes after trimming.
pub const TITLE_MAX: usize = 120;

/// A thread title trimmed, or why it is refused: empty, over
/// [`TITLE_MAX`] bytes, or more than one line.
pub fn check_title(title: &str) -> Result<String, String> {
    let title = title.trim();
    if title.is_empty() {
        return Err("the title is empty".to_string());
    }
    if title.len() > TITLE_MAX {
        return Err(format!("the title is over {TITLE_MAX} bytes"));
    }
    if title.contains(['\n', '\r']) {
        return Err("the title is more than one line".to_string());
    }
    Ok(title.to_string())
}

/// The question an answer answers: the question inside the topic its
/// `reply_to` names, else the root.
fn answered_by(answer: &Post, root: &Post, replies: &[Post]) -> i64 {
    replies
        .iter()
        .find(|post| Some(post.id) == answer.reply_to && post.kind == PostKind::Question)
        .map_or(root.id, |question| question.id)
}

/// Whether `post` closes its topic: a `closed` post, or an answer to the
/// root's question, that no reopen has undone.
fn closes(post: &Post, root: &Post, replies: &[Post]) -> bool {
    let closing = match post.kind {
        PostKind::Closed => true,
        PostKind::Answer => answered_by(post, root, replies) == root.id,
        _ => false,
    };
    closing && !replies.iter().any(|later| reopens(later, post))
}

/// The event text of the owner's reopen; a role's reads
/// "<Role name> reopened this thread: <why>" (D-274-1, 3; console-api.md,
/// Amendment 2026-12-06 (10)). [`CLOSES`] and the idle sweep spell both in
/// SQL.
const OWNER_REOPENED: &str = "The owner reopened this thread";

/// The owner's reopen as written before Done replaced Archive: stored
/// events still say it, and still mark a reopen.
const OWNER_UNARCHIVED: &str = "The owner unarchived this thread";

/// What marks an event as a reopen, beside its `reply_to`: only
/// `reopen_topic` writes these texts. A member added, a placement and a
/// continuation are events too, and a member added names the post that
/// brought it in, which may be an answer that closes the topic.
fn reopen_text(body: &str) -> bool {
    body == OWNER_REOPENED || body == OWNER_UNARCHIVED || body.contains(" reopened this thread: ")
}

/// Whether `event` is the reopen of the close `close`: a reopen `event`
/// whose `reply_to` names that close (console-api.md, Amendment 2026-12-05
/// (3)).
fn reopens(event: &Post, close: &Post) -> bool {
    matches!(close.kind, PostKind::Closed | PostKind::Answer)
        && event.kind == PostKind::Event
        && reopen_text(&event.body)
        && event.reply_to == Some(close.id)
        && event.id > close.id
}

/// The id of the last reopen event among `replies`, if any.
fn last_reopen(replies: &[Post]) -> Option<i64> {
    replies
        .iter()
        .rfind(|event| replies.iter().any(|close| reopens(event, close)))
        .map(|event| event.id)
}

/// SQL: post `c`, in a topic, closes it, and no reopen `event` names it
/// since. An answer to a question inside the topic closes only that
/// question.
pub(super) const CLOSES: &str = "((c.kind = 'closed' OR (c.kind = 'answer' AND NOT EXISTS
     (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL)))
     AND NOT EXISTS (SELECT 1 FROM posts o WHERE o.topic = c.topic AND o.kind = 'event'
                     AND o.reply_to = c.id AND o.id > c.id
                     AND (o.body IN ('The owner reopened this thread',
                                     'The owner unarchived this thread')
                          OR o.body LIKE '% reopened this thread: %')))";

/// Whether being the addressee of `post` makes its addressee owe. The owner
/// owes only for what asks it something: a question or a tag (counted
/// elsewhere), a park it takes, and an alert or a permission request that is the topic's root
/// (console-api.md, "Who owes"; D-193-1). A plain post addressed to the owner
/// is read when the owner reads it. Every other name owes for any post.
///
/// In a decision's topic (roles.md section 2b) the ratifier owes for a
/// major decision, and no one for a minor one, which stands as recorded;
/// a ratification makes no one owe, and an objection makes the one it goes
/// to owe.
fn owed_by_address(post: &Post, root: &Post) -> bool {
    if root.kind == PostKind::Decision {
        if post.id == root.id {
            return root.decision.as_ref().is_some_and(|reach| reach.major);
        }
        let ratifies = post.kind == PostKind::Reply
            && matches!(
                super::major::verdict_line(&post.body),
                Some(Ok((super::major::DecisionVerdict::Ratified, id))) if id == root.id
            );
        if ratifies {
            return false;
        }
    }
    post.addressee != OWNER
        || (post.id == root.id && matches!(post.kind, PostKind::Alert | PostKind::Permission))
}

/// Who owes in an open topic, by the two rules, in join order with names
/// that are not members (`all`) last. An `event` makes no one owe and
/// answers nothing. A post to `all` makes `all` owe only while the topic has
/// at most two members, until anyone writes after it. A quiet reply asks
/// nothing and answers nothing: it is left out, so it neither makes anyone
/// owe nor clears anyone's owing (console-api.md ticket 21). Before the
/// last reopen only an unanswered question counts: the close settled every
/// other hand-off, and a reopen adds nothing owed (D-274-1, 2).
fn owing(root: &Post, replies: &[Post], members: &[String]) -> Option<String> {
    let reopened = last_reopen(replies).unwrap_or(0);
    let posts: Vec<&Post> = std::iter::once(root)
        .chain(replies)
        .filter(|post| post.kind != PostKind::Event && !post.quiet)
        .collect();
    let mut owes: Vec<&str> = Vec::new();
    for (i, post) in posts.iter().enumerate() {
        owes.extend(owes_for(
            post,
            &posts[i + 1..],
            root,
            replies,
            members,
            reopened,
        ));
    }
    let rank = |name: &&str| {
        members
            .iter()
            .position(|member| member == name)
            .unwrap_or(usize::MAX)
    };
    owes.sort_by_key(rank);
    owes.dedup();
    (!owes.is_empty()).then(|| owes.join(","))
}

/// The names `post` makes owe, with `later` the counted posts after it and
/// `reopened` the id of the last reopen (0 if none).
fn owes_for<'a>(
    post: &'a Post,
    later: &[&Post],
    root: &Post,
    replies: &[Post],
    members: &[String],
    reopened: i64,
) -> Vec<&'a str> {
    let mut owes: Vec<&str> = Vec::new();
    let answered = |question: &Post| {
        replies.iter().any(|answer| {
            answer.kind == PostKind::Answer && answered_by(answer, root, replies) == question.id
        })
    };
    if post.kind == PostKind::Question && post.addressee != "all" && !answered(post) {
        owes.push(&post.addressee);
    }
    // Before the reopen only a question still open counts: the close
    // settled every other hand-off, and the close itself is not a post
    // written after the question.
    let settled = post.id < reopened;
    if post.addressee == "all" {
        let open_question = post.kind == PostKind::Question && !answered(post);
        let after = later.iter().filter(|next| next.kind != PostKind::Closed);
        if members.len() <= 2 && (!settled || open_question) && after.count() == 0 {
            owes.push("all");
        }
    } else if !settled {
        let written = later.iter().any(|next| next.sender == post.addressee);
        if post.addressee != post.sender && !written && owed_by_address(post, root) {
            owes.push(&post.addressee);
        }
    }
    if settled {
        return owes;
    }
    for tag in &post.tags {
        if *tag != post.sender && !later.iter().any(|next| next.sender == *tag) {
            owes.push(tag);
        }
    }
    owes
}

/// Who a post by `sender` in the topic of `root` is addressed to. In a topic
/// between two names it is the other one, and no one else may write. In a
/// topic for `all`, anyone may: the author writes to `all` and everyone else
/// to the author.
fn other_party(root: &Post, sender: &str) -> Result<String, StoreError> {
    if root.addressee == "all" {
        return Ok(match sender == root.sender {
            true => "all".to_string(),
            false => root.sender.clone(),
        });
    }
    if sender == root.sender {
        Ok(root.addressee.clone())
    } else if sender == root.addressee {
        Ok(root.sender.clone())
    } else {
        Err(StoreError::NotAParty {
            name: sender.to_string(),
            topic: root.id,
        })
    }
}

/// A name is lowercase letters, digits, hyphens and underscores, starting
/// with a letter: what a configured role name is, so every role can be
/// addressed.
pub(super) fn check_name(name: &str) -> Result<(), StoreError> {
    let mut chars = name.chars();
    let starts = chars.next().is_some_and(|c| c.is_ascii_lowercase());
    let rest =
        chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'));
    match starts && rest {
        true => Ok(()),
        false => Err(StoreError::BadName(name.to_string())),
    }
}

/// A name that may send: well formed and not `all`.
pub(super) fn check_sender(name: &str) -> Result<(), StoreError> {
    check_name(name)?;
    match name {
        "all" => Err(StoreError::ReservedSender),
        _ => Ok(()),
    }
}

/// The most bytes a headline holds.
pub const HEADLINE_MAX: usize = 140;

/// The start of the headline of a topic holding comments from outside the
/// team (`docs/design/move.md`, section 5).
const OUTSIDE_COMMENTS: &str = "Outside comments on #";

/// The headline, and the body's first words, of the topic the issue poll
/// opens with new comments on `issue` from outside the team.
pub fn outside_comments_headline(issue: crate::types::IssueNumber) -> String {
    format!("{OUTSIDE_COMMENTS}{}", issue.0)
}

/// The start of the headline of a topic holding the text of an issue that
/// yard wrote over (`docs/design/move.md`, section 5).
const REPLACED_TEXT: &str = "Outside text replaced on #";

/// The headline of the topic the issue poll opens when it writes yard's
/// text over an edit of `issue`'s title or body.
pub fn replaced_text_headline(issue: crate::types::IssueNumber) -> String {
    format!("{REPLACED_TEXT}{}", issue.0)
}

impl Post {
    /// The body a brief shows. A topic of outside comments is text from
    /// outside the team, which never enters a brief: its headline and where
    /// to read it stand in for it.
    pub fn brief_body(&self) -> std::borrow::Cow<'_, str> {
        let outside = self.sender == super::commitments::YARDD
            && self.kind == PostKind::Note
            && self.headline.as_deref().is_some_and(|headline| {
                headline.starts_with(OUTSIDE_COMMENTS) || headline.starts_with(REPLACED_TEXT)
            });
        match outside {
            true => format!(
                "{}: text from outside the team, left out of briefs; read it with \
                 `yard read --topic {}`.",
                self.headline.as_deref().unwrap_or_default(),
                self.topic.unwrap_or(self.id)
            )
            .into(),
            false => self.body.as_str().into(),
        }
    }
}

/// A headline `yardd` writes from a template: newlines become spaces, and
/// one over 140 bytes is cut at a character boundary to at most 137 bytes
/// with "…" appended. A template is never refused.
pub fn fit_headline(text: &str) -> String {
    let line = text.trim().replace(['\r', '\n'], " ");
    if line.len() <= HEADLINE_MAX {
        return line;
    }
    let mut end = HEADLINE_MAX - "…".len();
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", line[..end].trim_end())
}

/// Why a headline a writer gave is refused: blank, holding a newline, or
/// over 140 bytes.
pub fn check_headline(headline: &str) -> Result<(), String> {
    if headline.trim().is_empty() {
        return Err("the headline is blank".into());
    }
    if headline.contains(['\n', '\r']) {
        return Err("a headline is one line: it holds a newline".into());
    }
    if headline.len() > HEADLINE_MAX {
        return Err(format!(
            "a headline is at most {HEADLINE_MAX} bytes; this one is {}",
            headline.len()
        ));
    }
    Ok(())
}

/// The text trimmed, when it is one line of at most 140 bytes.
fn one_line(text: &str) -> Option<&str> {
    let text = text.trim();
    (!text.contains(['\n', '\r']) && text.len() <= HEADLINE_MAX).then_some(text)
}

/// The body itself, when the body as written is non-blank, holds no newline
/// and is at most 140 bytes: such a body is its own headline. Nothing is
/// trimmed first: "First line\n" is two lines' worth of body, not one.
fn own_headline(body: &str) -> Option<&str> {
    check_headline(body).ok().map(|()| body)
}

/// The headline a post by `sender` carries, or why it is refused
/// (console-api.md, Headlines). The owner's posts carry none, and a
/// question's is its title: neither takes one. `yardd`'s comes from its
/// template, fitted. Every other writer's, a role's or a lane's, is the one
/// given, held to [`check_headline`], or else a body of one line of at most
/// 140 bytes.
pub fn post_headline(
    sender: &str,
    kind: PostKind,
    body: &str,
    given: Option<&str>,
) -> Result<Option<String>, String> {
    if sender == OWNER {
        return match given {
            Some(_) => Err("the owner's posts carry no headline: leave --headline off".into()),
            None => Ok(None),
        };
    }
    if kind == PostKind::Question {
        if given.is_some() {
            return Err(
                "a question's headline is its title: put it in the body's title and leave \
                 --headline off"
                    .into(),
            );
        }
        let Ok(question) = QuestionBody::parse(body) else {
            return Ok(None);
        };
        // A role's title is its headline, so it is held to the headline
        // rules; `yardd`'s own question is fitted.
        if sender != super::commitments::YARDD {
            check_headline(&question.title)
                .map_err(|why| format!("the question's title is its headline: {why}"))?;
        }
        return Ok(Some(fit_headline(&question.title)));
    }
    if sender == super::commitments::YARDD {
        return Ok(Some(fit_headline(given.unwrap_or(body))));
    }
    match given {
        Some(headline) => {
            check_headline(headline)?;
            Ok(Some(headline.to_string()))
        }
        None => own_headline(body)
            .map(|line| Some(line.trim().to_string()))
            .ok_or_else(|| {
                format!(
                    "{sender}'s post needs --headline: one line of at most {HEADLINE_MAX} bytes \
                 saying what it changes for its reader (a body of one such line is its own)"
                )
            }),
    }
}

/// The headline of a `closed` post by `by` with closing `text`: the text
/// itself when it is one line of at most 140 bytes; else "You closed this"
/// for the owner, "This thread is closed" for `yardd`, and "<by> closed
/// this" for a role.
pub fn closed_headline(by: &str, text: Option<&str>) -> String {
    if let Some(line) = text.and_then(one_line).filter(|line| !line.is_empty()) {
        return line.to_string();
    }
    match by {
        OWNER => "You closed this".to_string(),
        super::commitments::YARDD => "This thread is closed".to_string(),
        role => fit_headline(&format!("{role} closed this")),
    }
}

/// A role's name as a sentence starts it: "surveyor" is "Surveyor".
fn role_name(role: &str) -> String {
    let mut chars = role.chars();
    chars.next().map_or(String::new(), |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// The owner's name on the board.
pub const OWNER: &str = "owner";

pub(super) const COLUMNS: &str = "id, at, sender, addressee, kind, ticket, reply_to, body, topic, tags, cc, headline, reach, repo, doc, doc_ticket, replaces, quiet, detail, card, card_text, card_answer, major";

/// How many columns [`COLUMNS`] names, so a query may select more after.
pub(super) const COLUMN_COUNT: usize = 23;

/// A column holding JSON text, or NULL.
fn json_column(row: &Row<'_>, index: usize) -> rusqlite::Result<Option<serde_json::Value>> {
    let text: Option<String> = row.get(index)?;
    text.map(|text| {
        serde_json::from_str(&text).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                index,
                rusqlite::types::Type::Text,
                error.into(),
            )
        })
    })
    .transpose()
}

pub(super) fn row_post(row: &Row<'_>) -> rusqlite::Result<Post> {
    let kind: PostKind = parsed(row, 4)?;
    let names = |index: usize| -> rusqlite::Result<Vec<String>> {
        let text: String = row.get(index)?;
        serde_json::from_str(&text).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                index,
                rusqlite::types::Type::Text,
                error.into(),
            )
        })
    };
    Ok(Post {
        id: row.get(0)?,
        at: Timestamp(row.get(1)?),
        sender: row.get(2)?,
        addressee: row.get(3)?,
        kind,
        ticket: row.get::<_, Option<i64>>(5)?.map(TicketId),
        reply_to: row.get(6)?,
        body: row.get(7)?,
        topic: row.get(8)?,
        tags: names(9)?,
        cc: names(10)?,
        headline: row.get(11)?,
        decision: super::reach::row_reach(row, 12, kind == PostKind::Decision)?,
        quiet: row.get(17)?,
        detail: row.get(18)?,
        card: json_column(row, 19)?,
        card_text: row.get(20)?,
        card_answer: json_column(row, 21)?,
    })
}

impl Store {
    /// Write `body` as an alert from `yardd` to `owner` unless an earlier
    /// one's body holds `key`, so a condition alerts once across restarts.
    /// Returns whether it wrote.
    pub fn alert_owner_once(
        &self,
        ticket: Option<TicketId>,
        key: &str,
        body: &str,
    ) -> Result<bool, StoreError> {
        self.alert_once(OWNER, ticket, key, body)
    }

    /// Write `body` as an alert from `yardd` to `addressee` unless an
    /// earlier one to it holds `key` in its body. Returns whether it wrote.
    pub fn alert_once(
        &self,
        addressee: &str,
        ticket: Option<TicketId>,
        key: &str,
        body: &str,
    ) -> Result<bool, StoreError> {
        // The check and the write are one transaction: two passes at the
        // same key cannot both see no alert.
        let tx = self.join()?;
        let sent: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM posts WHERE sender = 'yardd'
             AND addressee = ?2 AND kind = 'alert' AND instr(body, ?1) > 0)",
            params![key, addressee],
            |row| row.get(0),
        )?;
        if sent {
            return Ok(false);
        }
        self.new_post(&NewPost {
            sender: "yardd".to_string(),
            addressee: Some(addressee.to_string()),
            kind: PostKind::Alert,
            ticket,
            reply_to: None,
            body: body.to_string(),
        })?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(true)
    }

    /// Write a post and return it with its id: [`Store::new_post_with`]
    /// with no tags, no copies and no reach.
    pub fn new_post(&self, new: &NewPost) -> Result<Post, StoreError> {
        self.new_post_with(new, &[], &[], None, (None, None), None)
    }

    /// [`Store::new_post`], with tags and copies: [`Store::new_post_with`]
    /// with no reach.
    pub fn new_post_tagged(
        &self,
        new: &NewPost,
        tags: &[String],
        cc: &[String],
    ) -> Result<Post, StoreError> {
        self.new_post_with(new, tags, cc, None, (None, None), None)
    }

    /// [`Store::new_post_tagged`], opening the topic already placed in the
    /// piece of work or stream `work` names, with `key` when it is a
    /// stream's (console-api.md, "Pieces of work and streams"). Fails,
    /// writing nothing, when `work` names no row or the post is no topic
    /// root, on a `key` without a stream, and on a `key` the stream holds
    /// an open thread with already.
    pub fn new_post_placed(
        &self,
        new: &NewPost,
        tags: &[String],
        cc: &[String],
        work: Option<&str>,
        key: Option<&str>,
    ) -> Result<Post, StoreError> {
        self.new_post_with(new, tags, cc, None, (work, key), None)
    }

    /// [`Store::new_post_tagged`] with the headline the writer gave, held to
    /// the rules of [`post_headline`]: [`Store::new_post_with`] with no
    /// reach.
    pub fn new_post_headed(
        &self,
        new: &NewPost,
        tags: &[String],
        cc: &[String],
        headline: Option<&str>,
    ) -> Result<Post, StoreError> {
        self.new_post_with(new, tags, cc, headline, (None, None), None)
    }

    /// [`Store::new_post`], with a decision's reach (section 2b of
    /// `docs/design/roles.md`) checked and, for a `repo` decision with no
    /// document ticket, the ticket filed, all in the post's transaction.
    /// A decision given none has reach `ticket`.
    pub fn new_post_reaching(
        &self,
        new: &NewPost,
        asked: Option<&super::reach::NewReach>,
    ) -> Result<Post, StoreError> {
        self.new_post_with(new, &[], &[], None, (None, None), asked)
    }

    /// Write a post that tags the names in `tags`, copies in those in `cc`,
    /// has the headline the writer gave, held to the rules of
    /// [`post_headline`], opens the topic placed in the piece of work or stream
    /// `work` names (with `key` for a stream's), and, on a decision, has the reach `asked`, and
    /// return it with its id. Fails, writing nothing, on a bad
    /// name, a blank body, an unknown ticket or post, a reply, answer or
    /// question inside a topic that the topic rules refuse (one that names
    /// no post in a topic, one on a closed topic, one by a name that may not
    /// write there, one with an addressee other than the derived one), a
    /// tag or copy the rules refuse (contracts.md, Board), a headline the
    /// rules refuse, a `work` or `key` [`Store::new_post_placed`] refuses,
    /// and a reach the rules refuse. A `closed` post
    /// is written by [`Store::close_topic`] only, and an `event` by `yardd`
    /// only.
    pub fn new_post_with(
        &self,
        new: &NewPost,
        tags: &[String],
        cc: &[String],
        headline: Option<&str>,
        (work, key): (Option<&str>, Option<&str>),
        asked: Option<&super::reach::NewReach>,
    ) -> Result<Post, StoreError> {
        self.write_post(new, tags, cc, headline, (work, key), asked, false)
    }

    /// [`Store::new_post_with`], and with `quiet` a reply that asks nothing
    /// (`yard post --quiet`, console-api.md ticket 21): addressed to `all`
    /// whatever the member count, it makes no one owe and starts no
    /// activation. Only a configured role may write one, only as a `reply`,
    /// with no tag or copy, not to a question, and not while the topic holds an
    /// unanswered question addressed to the writer.
    #[allow(clippy::too_many_arguments)]
    pub fn write_post(
        &self,
        new: &NewPost,
        tags: &[String],
        cc: &[String],
        headline: Option<&str>,
        (work, key): (Option<&str>, Option<&str>),
        asked: Option<&super::reach::NewReach>,
        quiet: bool,
    ) -> Result<Post, StoreError> {
        self.write_post_seen(
            new,
            tags,
            cc,
            headline,
            (work, key),
            asked,
            quiet,
            None,
            &[],
        )
    }

    /// [`Store::new_post_tagged`] with the uploads `files` put on the post
    /// in the same transaction (console-api.md, Amendment 2026-12-06 (12)),
    /// and `seen` checked as [`Store::write_post_seen`] does. A post that
    /// carries files may have a blank body, as a reply of a screenshot alone
    /// does (D-319-1, 1); without files a blank body is refused as ever.
    pub fn new_post_files(
        &self,
        new: &NewPost,
        tags: &[String],
        cc: &[String],
        files: &[i64],
        by: &str,
        seen: Option<i64>,
    ) -> Result<Post, StoreError> {
        self.joined(|| {
            let post =
                self.write_post_seen(new, tags, cc, None, (None, None), None, false, seen, files)?;
            self.attach_files(post.id, files, by)?;
            Ok(post)
        })
    }

    /// [`Store::write_post`], refused with [`StoreError::Stale`] when the
    /// post goes into a topic that holds a post after `seen` that is not an
    /// `event` and not the writer's own (`yard post --seen`, contracts.md,
    /// Board). With no `seen`, a post from an activation is checked against
    /// what its session was shown ([`Store::activation_seen`]). A root post
    /// is never refused as stale, and `seen` on one is refused. A blank body
    /// is taken when `files` is not empty, as the caller puts them on the
    /// post.
    #[allow(clippy::too_many_arguments)]
    pub fn write_post_seen(
        &self,
        new: &NewPost,
        tags: &[String],
        cc: &[String],
        headline: Option<&str>,
        (work, key): (Option<&str>, Option<&str>),
        asked: Option<&super::reach::NewReach>,
        quiet: bool,
        seen: Option<i64>,
        files: &[i64],
    ) -> Result<Post, StoreError> {
        check_sender(&new.sender)?;
        if quiet {
            self.check_quiet(new, tags, cc)?;
        }
        // A decision's `Read at` line, whether it is major and who ratifies
        // it (roles.md section 2b).
        let (decided, major) = match new.kind {
            PostKind::Decision => {
                let (decided, major) = self.check_major(new, asked)?;
                (Some(decided), major)
            }
            _ => (None, false),
        };
        let new = decided.as_ref().unwrap_or(new);
        let mut verdict = None;
        let mut tagged = tags.to_vec();
        let headline =
            post_headline(&new.sender, new.kind, &new.body, headline).map_err(StoreError::Board)?;
        if let Some(addressee) = &new.addressee
            && addressee != "all"
        {
            check_name(addressee)?;
            // A removed role's name is no addressee (roles.md, Amendment
            // 2026-12-09): a post to it would sit unread.
            if !self.is_role(addressee) && self.role_was_removed(addressee)? {
                return Err(StoreError::Board(format!(
                    "{addressee} was removed as a role: it is not a configured role"
                )));
            }
        }
        for name in tags.iter().chain(cc) {
            check_name(name)?;
        }
        if new.body.trim().is_empty() && files.is_empty() {
            return Err(StoreError::BlankPost);
        }
        self.check_lane_note(new, tags, cc)?;
        let tx = self.join()?;
        if let Some(ticket) = new.ticket {
            self.ticket(ticket)?;
        }
        // A reply in a stand-up's topic, and its first line when it objects
        // or withdraws (roles.md section 4).
        let standup = match (new.kind, new.reply_to) {
            (PostKind::Reply, Some(id)) => match self.topic_root(id) {
                Ok(root) => self.standup_of_topic(root.id)?,
                Err(_) => None,
            },
            _ => None,
        };
        let standup_word = standup.and_then(|_| super::standup::standup_line(&new.body));
        // The chair's summary of a stand-up.
        let summary = self.check_summary(new)?;
        let given = work.is_some();
        let work = match work {
            Some(slug) => Some(self.work(slug)?),
            None => self.alert_work(new)?,
        };
        if let Some(key) = key {
            self.check_key(work.as_ref(), key, None)?;
        }
        let (addressee, topic) = match (new.kind, new.reply_to) {
            (PostKind::Closed, _) => return Err(StoreError::CloseByPost),
            (PostKind::Due, _) => return Err(StoreError::DueByPost),
            (PostKind::Park, _) => return Err(StoreError::ParkByPost),
            (PostKind::Event, _) => {
                return Err(StoreError::Board(
                    "only yardd writes a post of kind event, inside a topic".into(),
                ));
            }
            (PostKind::Action, _) => return Err(StoreError::ActionByPost),
            (PostKind::Permission, _) => return Err(StoreError::PermissionByPost),
            (PostKind::Answer, None) => return Err(StoreError::AnswerWithoutQuestion),
            (PostKind::Reply, None) if quiet => {
                return Err(StoreError::Board(
                    "--quiet is a reply to a post: name it with --reply-to".into(),
                ));
            }
            (PostKind::Reply, None) => return Err(StoreError::ReplyWithoutPost),
            (PostKind::Answer, Some(id)) => {
                let (addressee, root) = self.answer_rules(new, id, seen)?;
                (addressee, Some(root))
            }
            (PostKind::Reply, Some(id)) if let Some(standup) = standup => {
                let root = self.topic_root(id)?;
                self.refuse_closed_seen(root.id, seen)?;
                self.may_write(&root, &new.sender)?;
                if let Some(said) = &standup_word {
                    let said = said.clone().map_err(StoreError::Board)?;
                    self.check_standup_word(standup, &new.sender, said, quiet)?;
                }
                let derived = match quiet {
                    true => {
                        self.check_quiet_in(&root, id, &new.sender)?;
                        "all".to_string()
                    }
                    false => self.addressee_in(&root, &new.sender, tags)?,
                };
                check_given(new.addressee.as_deref(), &derived, root.id)?;
                (derived, Some(root.id))
            }
            (PostKind::Reply, Some(id))
                if let Some(said) = super::major::verdict_line(&new.body) =>
            {
                let said = said.map_err(StoreError::Board)?;
                let root = self.topic_root(id)?;
                let derived = self.verdict_addressee(new, &root, said, quiet)?;
                check_given(new.addressee.as_deref(), &derived, root.id)?;
                // Before the reopening event: a refusal rolls it back, and
                // its id must not be offered as the retry's `--seen`.
                self.check_seen(&new.sender, Some(root.id), seen)?;
                self.reopen_for_verdict(&root, &new.sender, said.0)?;
                verdict = Some(said.0);
                (derived, Some(root.id))
            }
            (PostKind::Reply, Some(id)) => {
                let root = self.topic_root(id)?;
                self.refuse_closed_seen(root.id, seen)?;
                self.may_write(&root, &new.sender)?;
                let derived = match quiet {
                    true => {
                        self.check_quiet_in(&root, id, &new.sender)?;
                        "all".to_string()
                    }
                    // `yardd` reads nothing: the owner's reply in its thread
                    // goes to a role, tagged so it owes an answer
                    // (console-api.md Amendment 14, "A reply to yardd").
                    false if root.sender == super::commitments::YARDD && new.sender == OWNER => {
                        let reader = self.yardd_reader(&root)?;
                        if !tagged.contains(&reader) {
                            tagged.push(reader.clone());
                        }
                        reader
                    }
                    false => self.addressee_in(&root, &new.sender, tags)?,
                };
                check_given(new.addressee.as_deref(), &derived, root.id)?;
                (derived, Some(root.id))
            }
            (PostKind::Question, Some(id)) if self.topic_root(id).is_ok() => {
                let root = self.topic_root(id)?;
                self.refuse_closed_seen(root.id, seen)?;
                self.may_write(&root, &new.sender)?;
                let addressee = new.addressee.clone().ok_or(StoreError::NoAddressee)?;
                if addressee == "all" {
                    return Err(StoreError::Board(
                        "a question in a thread names a role or owner, not all".into(),
                    ));
                }
                (addressee, Some(root.id))
            }
            (_, reply_to) => {
                if let Some(id) = reply_to {
                    self.post(id)?;
                }
                let addressee = new.addressee.clone().ok_or(StoreError::NoAddressee)?;
                (addressee, None)
            }
        };
        let tags = tagged.as_slice();
        let reach = match new.kind {
            PostKind::Decision => Some(super::reach::Reach {
                major,
                ..self.check_reach(new, asked)?
            }),
            _ if asked.is_some() => return Err(StoreError::ReachNotDecision),
            _ => None,
        };
        // From an activation, refused while another session recorded a
        // decision it has not read (roles.md section 5).
        if let Some(reach) = &reach {
            let repo = (reach.reach == super::ReachKind::Repo)
                .then_some(reach.repo.as_deref())
                .flatten();
            self.guard_decision(&new.sender, new.ticket, repo)?;
        }
        self.check_seen(&new.sender, topic, seen)?;

        let at = match new.kind {
            PostKind::Decision => self.decision_at()?,
            _ => self.now(),
        };
        let post = self.insert_post(Post {
            id: 0,
            at,
            sender: new.sender.clone(),
            addressee,
            kind: new.kind,
            ticket: new.ticket,
            reply_to: new.reply_to,
            body: new.body.clone(),
            topic,
            tags: tags.to_vec(),
            cc: cc.to_vec(),
            decision: reach,
            headline,
            quiet,
            detail: None,
            card: None,
            card_text: None,
            card_answer: None,
        })?;
        let post = self.file_doc_ticket(post)?;
        if let Some(verdict) = verdict {
            self.record_verdict(&post, verdict)?;
        }
        if let (Some(standup), Some(Ok(said))) = (standup, &standup_word) {
            self.record_standup_word(standup, &post, *said)?;
        }
        if let Some(standup) = summary {
            self.record_summary(standup, post.id)?;
        }
        if let Some(root) = topic {
            let root = self.post(root)?;
            // The owner joins any open topic, and anyone a topic for `all`,
            // by writing in it.
            if (post.sender == OWNER || root.addressee == "all")
                && !self.is_member(root.id, &post.sender)?
            {
                self.add_member(root.id, &post.sender, &post.sender)?;
            }
            // A question inside a thread brings a new addressee in; one who
            // is a member already is only asked. It is not a tag, so a role
            // with no budget may be asked: the post is stored and starts
            // nothing.
            if post.kind == PostKind::Question {
                match self.is_member(root.id, &post.addressee)? {
                    true => self.check_known(&post.addressee)?,
                    false => self.bring_in(&root, &post, &post.addressee, false)?,
                }
            }
        }
        if !tags.is_empty() || !cc.is_empty() {
            let root = match post.topic {
                Some(root) => self.post(root)?,
                None if self.is_root(&post)? => post.clone(),
                None => {
                    return Err(StoreError::Board(
                        "--tag and --cc are valid only on a topic root or a reply".into(),
                    ));
                }
            };
            for name in tags {
                self.bring_in(&root, &post, name, true)?;
            }
            for name in cc {
                self.bring_in(&root, &post, name, false)?;
            }
        }
        if let Some(work) = &work {
            match self.is_root(&post)? {
                true => self.start_in(post.id, work, key)?,
                false if given => {
                    return Err(StoreError::Board(
                        "--work is valid only on a topic root".into(),
                    ));
                }
                false => {}
            }
        }
        self.fire_on_post(&post)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(post)
    }

    /// A post to `lane` is a note on a ticket, for the job doing its work
    /// now (`docs/design/harness.md` section 2): only a role or the owner
    /// writes one, never with a lane's token, outside any topic and with no
    /// tag or copy.
    fn check_lane_note(
        &self,
        new: &NewPost,
        tags: &[String],
        cc: &[String],
    ) -> Result<(), StoreError> {
        if new.addressee.as_deref() != Some(super::LANE) {
            return Ok(());
        }
        let refuse = |why: &str| Err(StoreError::Board(format!("a post to lane {why}")));
        if new.kind != PostKind::Note {
            return refuse("is a note: --kind note");
        }
        if new.ticket.is_none() {
            return refuse("names the ticket whose job it is for: --ticket");
        }
        if new.reply_to.is_some() || !tags.is_empty() || !cc.is_empty() {
            return refuse("replies to nothing and tags or copies no one");
        }
        let by_lane = self
            .caller
            .as_deref()
            .is_some_and(|caller| caller.starts_with("lane:"));
        if by_lane || (new.sender != OWNER && !self.routing.roles.contains(&new.sender)) {
            return refuse("is written by a role or the owner, never a lane");
        }
        Ok(())
    }

    /// The addressee and topic of an answer replying to post `id`, or why
    /// it is refused. An answer naming a question inside a topic answers
    /// that question: its addressee or the owner answers it, once. Any
    /// other answer answers the root's question, and closes the topic.
    fn answer_rules(
        &self,
        new: &NewPost,
        id: i64,
        seen: Option<i64>,
    ) -> Result<(String, i64), StoreError> {
        let target = self.post(id)?;
        let root = match self.topic_root(id) {
            Err(StoreError::NotInTopic(_)) => return Err(StoreError::NotAQuestion(id)),
            root => root?,
        };
        self.refuse_closed_seen(root.id, seen)?;
        let inner = target.kind == PostKind::Question && target.topic.is_some();
        let question = match (inner, root.kind) {
            (true, _) => target,
            (false, PostKind::Question) => root.clone(),
            (false, _) => return Err(StoreError::NotAQuestion(id)),
        };
        if inner {
            let answered: bool = self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM posts WHERE kind = 'answer' AND reply_to = ?1)",
                [question.id],
                |row| row.get(0),
            )?;
            if answered {
                return Err(StoreError::Board(format!(
                    "question {} is answered already",
                    question.id
                )));
            }
            if new.sender != question.addressee && new.sender != OWNER {
                return Err(StoreError::Board(format!(
                    "{} may not answer question {}: its addressee or the owner answers it",
                    new.sender, question.id
                )));
            }
        } else {
            // An answer to the root closes the topic, so only who may close
            // it may give it.
            if root.addressee == "all" && new.sender != root.sender {
                return Err(StoreError::MayNotClose {
                    name: new.sender.clone(),
                    topic: root.id,
                });
            }
            self.may_write(&root, &new.sender)?;
            self.check_may_close(&root, &new.sender)?;
            // A reopen leaves the root question answered: it takes no second answer.
            let replies = self.topic_replies(root.id)?;
            if replies.iter().any(|post| {
                post.kind == PostKind::Answer && answered_by(post, &root, &replies) == root.id
            }) {
                return Err(StoreError::Board(format!(
                    "question {} is answered already",
                    root.id
                )));
            }
        }
        let derived = match new.sender == question.sender {
            true => self.addressee_in(&root, &new.sender, &[])?,
            false => question.sender.clone(),
        };
        check_given(new.addressee.as_deref(), &derived, root.id)?;
        Ok((derived, root.id))
    }

    /// The rules of `--quiet` that need no topic: only a configured role,
    /// only on a reply, and never with a tag or a copy: a copy adds a member,
    /// and a member count above two would take `all`'s owing away.
    fn check_quiet(&self, new: &NewPost, tags: &[String], cc: &[String]) -> Result<(), StoreError> {
        if new.kind != PostKind::Reply {
            return Err(StoreError::Board(format!(
                "--quiet is valid only with --kind reply, not on a {}",
                new.kind.word()
            )));
        }
        if !tags.is_empty() {
            return Err(StoreError::Board(
                "--quiet asks no one, so it takes no --tag".into(),
            ));
        }
        if !cc.is_empty() {
            return Err(StoreError::Board(
                "--quiet changes no one's owing, so it takes no --cc: a copy adds a member".into(),
            ));
        }
        if !self.routing.roles.contains(&new.sender) {
            return Err(StoreError::Board(format!(
                "--quiet is for a configured role, and {} is not one: a lane's post \
                 always reaches the role it reports to, and the owner's reply is never quiet",
                new.sender
            )));
        }
        Ok(())
    }

    /// The rules of `--quiet` inside the topic of `root`: the post it
    /// replies to, `reply_to`, is no question, and the topic holds no
    /// unanswered question addressed to `sender`. A role that owes an
    /// answer cannot clear its owing with a quiet line.
    fn check_quiet_in(&self, root: &Post, reply_to: i64, sender: &str) -> Result<(), StoreError> {
        if self.post(reply_to)?.kind == PostKind::Question {
            return Err(StoreError::Board(format!(
                "--quiet may not reply to question {reply_to}: a question needs an answer"
            )));
        }
        let topic = self.topic(root.id)?;
        if let Some(question) = unanswered(&topic).find(|question| question.addressee == sender) {
            return Err(StoreError::Board(format!(
                "--quiet is refused while question {} to {sender} is unanswered",
                question.id
            )));
        }
        Ok(())
    }

    /// Whether `name` may write in the topic of `root`: a member, the
    /// owner, or anyone in a topic for `all`.
    fn may_write(&self, root: &Post, name: &str) -> Result<(), StoreError> {
        if name == OWNER || root.addressee == "all" || self.is_member(root.id, name)? {
            return Ok(());
        }
        Err(StoreError::NotAParty {
            name: name.to_string(),
            topic: root.id,
        })
    }

    /// The role that reads the owner's reply in a thread `yardd` started:
    /// the role that handed the card on when one did (console-api.md
    /// Amendment 15); else the taker of the open park of the thread's
    /// ticket when that is a role; else `[console] yardd_replies_to`, else
    /// `unknown_filer`.
    fn yardd_reader(&self, root: &Post) -> Result<String, StoreError> {
        if let Some(role) = self.handed_by(root.id)? {
            return Ok(role);
        }
        if let Some(ticket) = root.ticket
            && let Some(park) = self.open_park(ticket)?
            && self.routing.roles.contains(&park.addressee)
        {
            return Ok(park.addressee);
        }
        let routing = &self.routing;
        Ok(routing
            .yardd_replies_to
            .clone()
            .unwrap_or_else(|| routing.unknown_filer.clone()))
    }

    /// Who a reply by `sender` in the topic of `root` goes to: `all` once
    /// the topic has more than two members, counting the sender and the
    /// names the reply tags in (`joining`; a copy changes no one's owing), else the
    /// other party. So a line that tags a role into a thread of two goes to
    /// `all`, and only the tagged role owes (console-api.md ticket 16).
    fn addressee_in(
        &self,
        root: &Post,
        sender: &str,
        joining: &[String],
    ) -> Result<String, StoreError> {
        let mut names = self.members(root.id)?;
        names.push(sender.to_string());
        names.extend(joining.iter().cloned());
        names.sort();
        names.dedup();
        match names.len() > 2 {
            true => Ok("all".to_string()),
            false => other_party(root, sender),
        }
    }

    /// Bring `name` into the topic of `root` by `post`'s tag (`tag`), copy,
    /// or question: only a role or the owner may, as a member; `name` must
    /// be a configured role or the owner; and a role's tag of a role that
    /// starts activations with no daily budget is refused. A name not yet a
    /// member joins, with an `event` saying who added it.
    fn bring_in(&self, root: &Post, post: &Post, name: &str, tag: bool) -> Result<(), StoreError> {
        let by = post.sender.as_str();
        let roles = &self.routing.roles;
        let is_role = |name: &str| roles.iter().any(|role| role == name);
        let what = match (post.kind, tag) {
            (PostKind::Question, _) if post.topic.is_some() && name == post.addressee => {
                "ask a new member"
            }
            (_, true) => "tag",
            (_, false) => "copy in",
        };
        if by != OWNER && !is_role(by) {
            return Err(StoreError::Board(format!(
                "{by} may not {what} {name}: only a role or the owner may"
            )));
        }
        if !self.is_member(root.id, by)? {
            return Err(StoreError::Board(format!(
                "{by} may not {what} {name}: {by} is not a member of topic {}",
                root.id
            )));
        }
        self.check_known(name)?;
        if tag && by != OWNER && self.routing.unbudgeted.iter().any(|role| role == name) {
            return Err(StoreError::Board(format!(
                "{by} may not {what} {name}: role {name} starts activations and has no \
                 max_tokens_per_day; set max_tokens_per_day in [roles.{name}]"
            )));
        }
        if self.is_member(root.id, name)? {
            return Ok(());
        }
        self.add_member(root.id, name, by)?;
        self.insert_post(Post {
            id: 0,
            at: self.now(),
            sender: super::commitments::YARDD.to_string(),
            addressee: "all".to_string(),
            kind: PostKind::Event,
            ticket: root.ticket,
            reply_to: Some(post.id),
            body: format!("{name} added by {by}"),
            topic: Some(root.id),
            tags: Vec::new(),
            cc: Vec::new(),
            decision: None,
            headline: Some(fit_headline(&format!("{name} added by {by}"))),
            quiet: false,
            detail: None,
            card: None,
            card_text: None,
            card_answer: None,
        })?;
        Ok(())
    }

    /// Whether `by` may close the topic of `root`, by a `closed` post or by
    /// answering its root question: the root's author, and in a topic of two
    /// names its recipient; the owner, any topic; `yardd`, by its own rules.
    /// Here a topic the owner started is closed only by the owner or
    /// `yardd`; `close_topic` lets a member role finish one too
    /// ([`Self::check_role_may_finish`]), but not by answering its root.
    fn check_may_close(&self, root: &Post, by: &str) -> Result<(), StoreError> {
        let two_names = root.addressee != "all" && self.members(root.id)?.len() <= 2;
        let may = by == OWNER
            || by == super::commitments::YARDD
            || (root.sender != OWNER && (by == root.sender || (two_names && by == root.addressee)));
        match may {
            true => Ok(()),
            false => Err(StoreError::MayNotClose {
                name: by.to_string(),
                topic: root.id,
            }),
        }
    }

    /// A member role closes a thread, the owner's or a role's, once it owes
    /// nothing in it, no question to the owner in it is unanswered, and its ticket,
    /// if any, is merged or closed. Refused naming the first that fails.
    fn check_role_may_finish(&self, root: &Post, by: &str) -> Result<(), StoreError> {
        let topic = self.read_topic(root.clone())?;
        let reason = if topic.owed_by(by) || topic.owed_by("all") {
            Some("you owe a reply in it".to_string())
        } else if unanswered(&topic).any(|question| question.addressee == OWNER) {
            Some("a question to the owner is open".to_string())
        } else {
            match root.ticket {
                Some(ticket) if self.ticket(ticket)?.state != super::TicketState::Closed => {
                    Some(format!("{ticket} is not merged or closed"))
                }
                _ => None,
            }
        };
        match reason {
            None => Ok(()),
            Some(reason) => Err(StoreError::Board(format!(
                "{by} may not mark thread {} done yet: {reason}",
                root.id
            ))),
        }
    }

    /// `name` must be a configured role or the owner.
    pub(super) fn check_known(&self, name: &str) -> Result<(), StoreError> {
        match name == OWNER || self.routing.roles.iter().any(|role| role == name) {
            true => Ok(()),
            false => Err(StoreError::Board(format!(
                "{name} is not a configured role or owner"
            ))),
        }
    }

    /// The members of topic `root`, in join order, ties broken by name.
    pub fn members(&self, root: i64) -> Result<Vec<String>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT name FROM topic_members WHERE topic = ?1 ORDER BY since, name")?;
        let rows = statement.query_map([root], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Whether `name` muted the topic of root `root`.
    pub fn muted(&self, root: i64, name: &str) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT muted FROM topic_members WHERE topic = ?1 AND name = ?2",
                params![root, name],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    /// Set `name`'s mute on the topic `id` is in, making `name` a member
    /// when it is not one. A mute writes no post. Returns the root's id.
    pub fn set_muted(&self, id: i64, name: &str, muted: bool) -> Result<i64, StoreError> {
        check_name(name)?;
        let tx = self.join()?;
        let root = self.topic_root(id)?;
        self.add_member(root.id, name, name)?;
        self.conn.execute(
            "UPDATE topic_members SET muted = ?3 WHERE topic = ?1 AND name = ?2",
            params![root.id, name, muted],
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(root.id)
    }

    /// Every topic, open or closed, whoever its members are, oldest first.
    // debt: reads every topic with its posts; read a page in SQL once the
    // board holds thousands of topics.
    pub fn all_topics(&self) -> Result<Vec<Topic>, StoreError> {
        let _snapshot = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Deferred,
        )?;
        let roots: Vec<Post> = self
            .conn
            .prepare(&format!(
                "SELECT {COLUMNS} FROM posts r WHERE r.topic IS NULL
                   AND EXISTS (SELECT 1 FROM topic_members m WHERE m.topic = r.id)
                 ORDER BY r.id"
            ))?
            .query_map([], row_post)?
            .collect::<Result<_, _>>()?;
        roots
            .into_iter()
            .map(|root| self.read_topic(root))
            .collect()
    }

    /// The roots of the topics that continue the topic of root `root`:
    /// each root whose `reply_to` is a post of that topic, oldest first.
    pub fn continued_in(&self, root: i64) -> Result<Vec<i64>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT r.id FROM posts r WHERE r.topic IS NULL
               AND EXISTS (SELECT 1 FROM topic_members m WHERE m.topic = r.id)
               AND r.reply_to IN (SELECT id FROM posts WHERE id = ?1 OR topic = ?1)
             ORDER BY r.id",
        )?;
        let rows = statement.query_map([root], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Write the `event` in the closed topic of root `from` that says the
    /// topic of root `to` continues it.
    pub fn note_continued(&self, from: i64, to: i64) -> Result<Post, StoreError> {
        let root = self.post(from)?;
        self.topic_event(&root, Some(to), format!("Continues in #{to}"))
    }

    /// Write an `event` from `yardd` in the topic of `root`, open or closed:
    /// one plain sentence that makes no one owe and starts nothing.
    pub(super) fn topic_event(
        &self,
        root: &Post,
        reply_to: Option<i64>,
        body: String,
    ) -> Result<Post, StoreError> {
        self.insert_post(Post {
            id: 0,
            at: self.now(),
            sender: super::commitments::YARDD.to_string(),
            addressee: "all".to_string(),
            kind: PostKind::Event,
            ticket: root.ticket,
            reply_to,
            headline: Some(fit_headline(&body)),
            body,
            topic: Some(root.id),
            tags: Vec::new(),
            cc: Vec::new(),
            decision: None,
            quiet: false,
            detail: None,
            card: None,
            card_text: None,
            card_answer: None,
        })
    }

    pub(super) fn is_member(&self, root: i64, name: &str) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM topic_members WHERE topic = ?1 AND name = ?2)",
            params![root, name],
            |row| row.get(0),
        )?)
    }

    pub(super) fn add_member(&self, root: i64, name: &str, by: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT OR IGNORE INTO topic_members (topic, name, since, added_by)
             VALUES (?1, ?2, ?3, ?4)",
            params![root, name, self.now().0, by],
        )?;
        Ok(())
    }

    /// Whether `post`, in no topic, is a root: a question, a note or a
    /// park, an alert to the owner written since topics had members, or an
    /// alert from `yardd` to a role written since Amendment 15.
    pub(super) fn is_root(&self, post: &Post) -> Result<bool, StoreError> {
        Ok(post.topic.is_none()
            && match post.kind {
                kind if kind.opens_topic() => true,
                // A decision written since R19 (roles.md section 2b) is a
                // root: its ratification and objections reply in it.
                PostKind::Decision => self.is_member(post.id, &post.sender)?,
                PostKind::Alert
                    if post.addressee == OWNER || post.sender == super::commitments::YARDD =>
                {
                    self.is_member(post.id, &post.sender)?
                }
                _ => false,
            })
    }

    /// Close the topic `id` is in, by appending a `closed` post with `text`
    /// (empty when none) that replies to `id` and carries the root's ticket.
    /// The root's author closes a topic; in a topic of two names its
    /// recipient may too. The owner may close any topic, and `yardd` closes
    /// by its own rules. A member role closes a topic once its work there is
    /// finished ([`Self::check_role_may_finish`]), which
    /// appends the event "<Role> marked this thread done". Fails, writing nothing, on a closed topic and on a
    /// post in no topic.
    pub fn close_topic(&self, id: i64, by: &str, text: Option<&str>) -> Result<Post, StoreError> {
        self.close_topic_seen(id, by, text, None)
    }

    /// [`Store::close_topic`], refused with [`StoreError::Stale`] when the
    /// topic holds a post after `seen` that is not an `event` and not
    /// `by`'s own. With no `seen`, an activation's close is checked against
    /// what its session has read ([`Store::activation_seen`]).
    pub fn close_topic_seen(
        &self,
        id: i64,
        by: &str,
        text: Option<&str>,
        seen: Option<i64>,
    ) -> Result<Post, StoreError> {
        check_sender(by)?;
        let tx = self.join()?;
        let root = self.topic_root(id)?;
        self.refuse_closed_seen(root.id, seen)?;
        let yardd = by == super::commitments::YARDD;
        // A park's topic lives as long as the park: only `yardd` closes it.
        if root.kind == PostKind::Park && !yardd {
            return Err(StoreError::ParkClosedByHand(root.id));
        }
        // A stand-up is closed by its chair (roles.md section 4).
        let standup = self.standup_of_topic(root.id)?;
        // A member role finishes a thread the owner started (console-api.md,
        // Amendment 2026-12-08 (22), "Who closes").
        // `yardd`'s own roots (alerts) keep their close rules.
        let finishes = standup.is_none()
            && root.sender != "yardd"
            && self.routing.roles.iter().any(|role| role == by)
            && self.is_member(root.id, by)?;
        match standup {
            Some(_) => self.check_standup_close(by)?,
            None if finishes => self.check_role_may_finish(&root, by)?,
            None => self.check_may_close(&root, by)?,
        }
        self.check_alert_close(&root, by)?;
        // An activation closes only what it has read, as it replies.
        self.check_seen(by, Some(root.id), seen)?;
        let addressee = self
            .addressee_in(&root, by, &[])
            .unwrap_or_else(|_| root.sender.clone());
        let post = self.insert_post(Post {
            id: 0,
            at: self.now(),
            sender: by.to_string(),
            addressee,
            kind: PostKind::Closed,
            ticket: root.ticket,
            reply_to: Some(id),
            body: text.unwrap_or_default().to_string(),
            topic: Some(root.id),
            tags: Vec::new(),
            cc: Vec::new(),
            decision: None,
            headline: Some(closed_headline(by, text)),
            quiet: false,
            detail: None,
            card: None,
            card_text: None,
            card_answer: None,
        })?;
        if finishes {
            let body = format!("{} marked this thread done", role_name(by));
            self.topic_event(&root, Some(post.id), body)?;
        }
        self.detach_closed(root.id)?;
        // The close applies the unobjected changes and drops the rest, in
        // this transaction.
        if let Some(standup) = standup {
            self.close_standup(standup)?;
        }
        self.alert_closed(&root, by, text)?;
        self.fire_on_post(&post)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(post)
    }

    /// Reopen the closed topic `id` is in, by appending an `event` from
    /// `yardd` whose `reply_to` is the post that closed it. Every post and
    /// member stays; the event makes no one owe and starts nothing, and an
    /// unanswered question is owed again by the fold (console-api.md,
    /// Amendment 2026-12-05 (3)). The owner reopens any topic, with no why;
    /// a configured role reopens one it is a member of and says why. Fails,
    /// writing nothing, on an open topic and on a keyed thread whose key its
    /// stream holds open in another thread.
    pub fn reopen_topic(&self, id: i64, by: &str, why: Option<&str>) -> Result<Post, StoreError> {
        check_sender(by)?;
        let tx = self.join()?;
        let topic = self.topic(id)?;
        let root = &topic.root;
        if topic.open {
            return Err(StoreError::TopicOpen(root.id));
        }
        // A closed stand-up applied or dropped its changes: it stays closed.
        if self.standup_of_topic(root.id)?.is_some() {
            return Err(StoreError::Board(
                "a stand-up is not reopened: its close applied or dropped its changes".into(),
            ));
        }
        let body = match by {
            OWNER => OWNER_REOPENED.to_string(),
            role => {
                if !self.routing.roles.iter().any(|known| known == role) {
                    return Err(StoreError::Board(format!(
                        "{role} may not reopen a thread: only a configured role or the owner may"
                    )));
                }
                if !self.is_member(root.id, role)? {
                    return Err(StoreError::NotAParty {
                        name: role.to_string(),
                        topic: root.id,
                    });
                }
                let why = why.map(str::trim).unwrap_or_default();
                if why.is_empty() {
                    return Err(StoreError::BlankWhy);
                }
                let mut name = role.chars();
                let name: String = name
                    .next()
                    .map(|first| first.to_uppercase().chain(name).collect())
                    .unwrap_or_default();
                format!("{name} reopened this thread: {why}")
            }
        };
        let close = topic
            .replies
            .iter()
            .rev()
            .find(|post| closes(post, root, &topic.replies))
            .ok_or(StoreError::TopicOpen(root.id))?;
        let key: Option<String> =
            self.conn
                .query_row("SELECT key FROM posts WHERE id = ?1", [root.id], |row| {
                    row.get(0)
                })?;
        if let (Some(key), Some(work)) = (key, self.work_of(root.id)?) {
            self.check_key(Some(&work), &key, Some(root.id))?;
        }
        let event = self.topic_event(root, Some(close.id), body)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(event)
    }

    /// Rename the thread `id` is in: store `title` on its root, trimmed,
    /// and append an `event` naming who renamed it and the old title. The
    /// owner renames any thread; a role, one it is a member of. Posts stay
    /// as written. Fails, writing nothing, on a title [`check_title`]
    /// refuses and on a closed topic.
    pub fn rename_topic(&self, id: i64, by: &str, title: &str) -> Result<Post, StoreError> {
        let title = self.redacted(&check_title(title).map_err(StoreError::Board)?);
        if by != OWNER && !self.routing.roles.iter().any(|role| role == by) {
            return Err(StoreError::Board(format!(
                "{by} may not rename a thread: only a configured role or the owner may"
            )));
        }
        let tx = self.join()?;
        let topic = self.topic(id)?;
        let root = &topic.root;
        self.refuse_closed(root.id)?;
        if by != OWNER && !self.is_member(root.id, by)? {
            return Err(StoreError::NotAParty {
                name: by.to_string(),
                topic: root.id,
            });
        }
        self.conn.execute(
            "UPDATE posts SET title = ?2 WHERE id = ?1",
            params![root.id, title],
        )?;
        let who = match by {
            OWNER => "The owner".to_string(),
            role => {
                let mut chars = role.chars();
                chars.next().map_or(String::new(), |first| {
                    first.to_uppercase().chain(chars).collect()
                })
            }
        };
        let body = format!("{who} renamed this thread from {}", topic.title());
        let event = self.topic_event(root, Some(root.id), body)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(event)
    }

    /// The roots of the topics holding a post whose text names `ticket` as
    /// `t-<n>` (console-api.md, Amendment 22, "Channels are not tied to
    /// tickets"), oldest first. `t-45` in a post does not name `t-451`.
    pub fn topics_naming(&self, ticket: TicketId) -> Result<Vec<i64>, StoreError> {
        let name = ticket.to_string();
        let rows: Vec<(i64, String)> = self
            .conn
            .prepare("SELECT id, body FROM posts WHERE instr(body, ?1) > 0 ORDER BY id")?
            .query_map([&name], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut roots: Vec<i64> = Vec::new();
        for (id, body) in rows {
            if !names_ticket(&body, &name) {
                continue;
            }
            // An action and a standalone report are in no thread.
            let root = match self.topic_root(id) {
                Ok(root) => root.id,
                Err(StoreError::NotInTopic(_)) => continue,
                Err(error) => return Err(error),
            };
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
        roots.sort_unstable();
        Ok(roots)
    }

    /// The topic any of its posts is in.
    pub fn topic(&self, id: i64) -> Result<Topic, StoreError> {
        let root = self.topic_root(id)?;
        self.read_topic(root)
    }

    /// The topic of root `root`: its replies, members and stored title.
    fn read_topic(&self, root: Post) -> Result<Topic, StoreError> {
        let replies = self.topic_replies(root.id)?;
        let members = self.members(root.id)?;
        let title =
            self.conn
                .query_row("SELECT title FROM posts WHERE id = ?1", [root.id], |row| {
                    row.get(0)
                })?;
        let mut topic = Topic::new(root, replies, members);
        topic.stored_title = title;
        Ok(topic)
    }

    /// The open topics `name` is a member of, oldest first.
    pub fn open_topics(&self, name: &str) -> Result<Vec<Topic>, StoreError> {
        self.topics_of(name, true)
    }

    /// The closed topics `name` is a member of, oldest first.
    pub fn closed_topics(&self, name: &str) -> Result<Vec<Topic>, StoreError> {
        self.topics_of(name, false)
    }

    fn topics_of(&self, name: &str, open: bool) -> Result<Vec<Topic>, StoreError> {
        check_name(name)?;
        // One snapshot for the roots and their replies, so a close that lands
        // between the two reads cannot leave a closed topic in the list.
        let _snapshot = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Deferred,
        )?;
        let columns = COLUMNS
            .split(", ")
            .map(|column| format!("r.{column}"))
            .collect::<Vec<_>>()
            .join(", ");
        let roots: Vec<Post> = self
            .conn
            .prepare(&format!(
                "SELECT {columns}
                 FROM posts r JOIN topic_members m ON m.topic = r.id AND m.name = ?1
                 WHERE r.topic IS NULL
                   AND ?2 = NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND {CLOSES})
                 ORDER BY r.id"
            ))?
            .query_map(params![name, open], row_post)?
            .collect::<Result<_, _>>()?;
        roots
            .into_iter()
            .map(|root| self.read_topic(root))
            .collect()
    }

    /// The root of the topic `id` is in: the post itself when it is a root,
    /// else the one its `topic` names.
    pub(super) fn topic_root(&self, id: i64) -> Result<Post, StoreError> {
        let post = self.post(id)?;
        match post.topic {
            Some(root) => self.post(root),
            None if self.is_root(&post)? => Ok(post),
            None => Err(StoreError::NotInTopic(id)),
        }
    }

    pub(super) fn topic_replies(&self, root: i64) -> Result<Vec<Post>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM posts WHERE topic = ?1 ORDER BY id"
        ))?;
        let rows = statement.query_map([root], row_post)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The `--seen` given for a post into the topic of root `root`, or why it
    /// is refused: it names no post, or a post of another topic.
    fn given_seen(&self, root: i64, seen: Option<i64>) -> Result<Option<i64>, StoreError> {
        let Some(id) = seen else {
            return Ok(None);
        };
        let post = self.post(id).map_err(|error| match error {
            StoreError::NoPost(_) => StoreError::BadSeen(format!("--seen {id} names no post")),
            error => error,
        })?;
        if post.id != root && post.topic != Some(root) {
            return Err(StoreError::BadSeen(format!(
                "--seen {id} is not a post in topic {root}"
            )));
        }
        Ok(Some(id))
    }

    /// [`Store::refuse_closed`], after a bad `seen` is refused: a usage
    /// error is the same on a closed topic as on an open one.
    fn refuse_closed_seen(&self, root: i64, seen: Option<i64>) -> Result<(), StoreError> {
        self.given_seen(root, seen)?;
        self.refuse_closed(root)
    }

    /// Refuse a post by `sender` into the topic of root `topic` when the
    /// topic holds a post after `seen` that is not an `event` and not
    /// `sender`'s own. With no `seen`, an activation's post is checked
    /// against [`Store::activation_seen`], and any other is not checked. A
    /// `seen` on a root post, or naming no post of the topic, is refused.
    fn check_seen(
        &self,
        sender: &str,
        topic: Option<i64>,
        seen: Option<i64>,
    ) -> Result<(), StoreError> {
        let Some(root) = topic else {
            return match seen {
                Some(_) => Err(StoreError::BadSeen(
                    "--seen is for a post into a thread: a reply, an answer or a question \
                     in one; a new topic is never stale"
                        .into(),
                )),
                None => Ok(()),
            };
        };
        let seen = match self.given_seen(root, seen)? {
            Some(id) => id,
            None => match self.activation_seen(sender, root)? {
                Some(id) => id,
                None => return Ok(()),
            },
        };
        // The root counts when the session was not shown it.
        let mut newer = self.topic_replies(root)?;
        newer.insert(0, self.post(root)?);
        newer.retain(|post| post.id > seen);
        if newer
            .iter()
            .any(|post| post.kind != PostKind::Event && post.sender != sender)
        {
            let newest = newer.last().map_or(seen, |post| post.id);
            return Err(StoreError::Stale {
                seen,
                newest,
                newer,
            });
        }
        Ok(())
    }

    /// The newest post of topic `root` that the session of `role`'s
    /// activation, when this store writes for one, has read: the larger of
    /// the newest written at or before the session's `shown_seq`
    /// (roles.md section 10) and the newest with a `message.delivered` for
    /// the session (harness.md section 2), or 0 when it has neither: a topic
    /// the session was never shown counts its root and every reply as unread.
    /// `None` outside an activation: only then is nothing checked.
    pub(super) fn activation_seen(&self, role: &str, root: i64) -> Result<Option<i64>, StoreError> {
        let Some(activation) = self.activation_of(role) else {
            return Ok(None);
        };
        let shown: Option<i64> = self.conn.query_row(
            "SELECT MAX(p.id) FROM posts AS p
             JOIN writes AS w ON w.kind = 'post' AND w.ref = p.id
             WHERE (p.id = ?2 OR p.topic = ?2)
               AND w.seq <= (SELECT s.shown_seq FROM sessions AS s
                             JOIN activations AS a ON a.session_id = s.id
                             WHERE a.id = ?1)",
            params![activation, root],
            |row| row.get(0),
        )?;
        // A delivery names the job it went to: the key of any activation of
        // this session.
        let delivered: Option<i64> = self.conn.query_row(
            "SELECT MAX(p.id) FROM events AS e
             JOIN posts AS p ON p.id = json_extract(e.payload, '$.post')
             WHERE e.name = 'message.delivered'
               AND (p.id = ?2 OR p.topic = ?2)
               AND json_extract(e.payload, '$.job') IN (
                   SELECT 't-0-activation-' || b.queued_at || '-' || b.id
                   FROM activations AS a
                   JOIN activations AS b ON b.session_id = a.session_id
                   WHERE a.id = ?1)",
            params![activation, root],
            |row| row.get(0),
        )?;
        // An activation without a ticket has no event: its delivery is the
        // `sent` or `held` row of `sends` (answer_send), for any activation
        // of the session.
        let sent: Option<i64> = self.conn.query_row(
            "SELECT MAX(p.id) FROM sends AS s
             JOIN posts AS p ON s.item = 'P-' || p.id
             WHERE s.kind = 'post' AND s.state IN ('sent', 'held')
               AND (p.id = ?2 OR p.topic = ?2)
               AND s.activation IN (
                   SELECT b.id FROM activations AS a
                   JOIN activations AS b ON b.session_id = a.session_id
                   WHERE a.id = ?1)",
            params![activation, root],
            |row| row.get(0),
        )?;
        Ok(Some(
            shown
                .unwrap_or(0)
                .max(delivered.unwrap_or(0))
                .max(sent.unwrap_or(0)),
        ))
    }

    /// Record that `post` quotes `quoted` (console-cards.md, A quoted post):
    /// the writer chose it, with `yard post --quote` or the owner's Reply
    /// control. Refused, writing nothing, when `post` is in no thread, or
    /// `quoted` is `post` itself or no earlier post of its thread. Call it in
    /// the transaction that wrote `post`, so a refusal leaves no post either.
    pub fn quote_post(&self, post: &Post, quoted: i64) -> Result<(), StoreError> {
        let Some(root) = post.topic else {
            return Err(StoreError::Board(format!(
                "--quote names a post of the reply's thread; post {} opens a thread, so it \
                 quotes nothing",
                post.id
            )));
        };
        let same = match self.topic_root(quoted) {
            Ok(found) => found.id == root && quoted < post.id,
            Err(StoreError::NoPost(_) | StoreError::NotInTopic(_)) => false,
            Err(error) => return Err(error),
        };
        if !same {
            return Err(StoreError::Board(format!(
                "--quote {quoted} is not an earlier post of thread {root}: a post quotes only \
                 one of its own thread"
            )));
        }
        self.conn.execute(
            "UPDATE posts SET quote = ?2 WHERE id = ?1",
            params![post.id, quoted],
        )?;
        Ok(())
    }

    /// The posts of the thread of root `root` that quote one, each with the
    /// post it quotes.
    pub fn quotes_in(&self, root: i64) -> Result<HashMap<i64, i64>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT id, quote FROM posts WHERE (id = ?1 OR topic = ?1) AND quote IS NOT NULL",
        )?;
        let rows = statement.query_map([root], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub(super) fn refuse_closed(&self, root: i64) -> Result<(), StoreError> {
        let closed: bool = self.conn.query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM posts c WHERE c.topic = ?1 AND {CLOSES})"),
            [root],
            |row| row.get(0),
        )?;
        match closed {
            true => Err(StoreError::TopicClosed(root)),
            false => Ok(()),
        }
    }
}

/// Whether a question in the topic, its root or one inside it, has no
/// answer.
fn holds_unanswered(topic: &Topic) -> bool {
    unanswered(topic).next().is_some()
}

/// The questions in the topic, its root and those inside it, that have no
/// answer.
fn unanswered(topic: &Topic) -> impl Iterator<Item = &Post> {
    std::iter::once(&topic.root)
        .chain(&topic.replies)
        .filter(|post| post.kind == PostKind::Question)
        .filter(|question| {
            !topic.replies.iter().any(|answer| {
                answer.kind == PostKind::Answer
                    && answered_by(answer, &topic.root, &topic.replies) == question.id
            })
        })
}

/// What a post means for one role's activations (roles.md section 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PostActivation {
    /// The post starts an activation of the role.
    Starts(String),
    /// The post would start the role, but the role has `activations` on and
    /// no `max_tokens_per_day` and the writer is not the owner: the post is
    /// stored and starts nothing, so two roles cannot start each other
    /// without a bound (console-api.md ticket 21).
    Unbudgeted(String),
}

/// The one place that decides which activations `post` starts: one for its
/// addressee and one for each name it tags, other than its writer, among
/// the roles `yardd` activates. A copy, a quiet reply, a report, a close and
/// `yardd`'s own `due`, `park`, `event` and `action` posts start none here
/// (a park and a fired commitment start theirs from the record, not the
/// post). A role with no daily budget is started only by the owner's post.
///
/// roles.md ticket R5 wires this to the runner: until then no post starts
/// anything, and only [`PostActivation::Unbudgeted`] is read, by `yard post`'s
/// line on stderr and `trouble[]` on `GET /api/system`.
pub fn post_activations(post: &Post, routing: &super::ParkRouting) -> Vec<PostActivation> {
    let starts = matches!(
        post.kind,
        PostKind::Question
            | PostKind::Answer
            | PostKind::Note
            | PostKind::Reply
            | PostKind::Alert
            | PostKind::Decision
    );
    if !starts || post.quiet {
        return Vec::new();
    }
    let mut names: Vec<&String> = Vec::new();
    for name in std::iter::once(&post.addressee).chain(&post.tags) {
        if *name != post.sender && routing.starting.contains(name) && !names.contains(&name) {
            names.push(name);
        }
    }
    names
        .into_iter()
        .map(|name| {
            let unbudgeted = routing.unbudgeted.contains(name);
            match unbudgeted && post.sender != OWNER {
                true => PostActivation::Unbudgeted(name.clone()),
                false => PostActivation::Starts(name.clone()),
            }
        })
        .collect()
}

/// Posts to a role with no daily budget that started nothing and still
/// count: the role has written nothing in the post's topic since.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Unstarted {
    pub role: String,
    pub count: usize,
    /// When the first of them was written.
    pub since: Timestamp,
}

/// A role that owes a post longer than `[console] silent_minutes`:
/// `silent[]` on `GET /api/system`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Silent {
    pub role: String,
    /// When the oldest post it owes on was written.
    pub since: Timestamp,
}

/// The first line of `yardd`'s alert to the owner that `repo`'s main is
/// red: how the thread is found to close when main turns green.
pub fn red_main_title(repo: &str) -> String {
    format!("Main of {repo} is red: merges into it are held")
}

/// The headline of `yardd`'s alert that a repo's main is red.
pub const MAIN_RED_HEADLINE: &str = "Main is red, so merges are held";

/// The headline of `yardd`'s post that a repo's main is green again.
pub const MAIN_GREEN_HEADLINE: &str = "Main is green again";

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

impl Store {
    /// Close, from `yardd`, each open topic the owner started and each
    /// alert root from `yardd` to the owner that has had no post but events
    /// for `days` days and holds no unanswered question; none when `days`
    /// is 0. A reopen counts as
    /// a post, so a thread reopened today waits `days` again (D-274-1, 1).
    /// Returns the `closed` posts.
    pub fn idle_close(&self, days: u32) -> Result<Vec<Post>, StoreError> {
        // 0 is off, the default (console-api.md, Amendment 2026-12-06 (10)).
        if days == 0 {
            return Ok(Vec::new());
        }
        let mut closed = Vec::new();
        for id in self.idle_candidates(days, None)? {
            closed.extend(self.close_if_idle(id, days)?);
        }
        Ok(closed)
    }

    /// The ids of the topics `idle_close` may close: `only` when given, else
    /// every one.
    fn idle_candidates(&self, days: u32, only: Option<i64>) -> Result<Vec<i64>, StoreError> {
        let cutoff = self.now().0 - i64::from(days) * DAY_MS;
        Ok(self
            .conn
            .prepare(&format!(
                "SELECT r.id FROM posts r
                 WHERE r.topic IS NULL
                   AND (r.sender = ?3
                        OR (r.kind = 'alert' AND r.sender = 'yardd' AND r.addressee = ?3))
                   AND EXISTS (SELECT 1 FROM topic_members m WHERE m.topic = r.id)
                   AND NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND {CLOSES})
                   AND NOT EXISTS (SELECT 1 FROM role_alerts a
                                   WHERE (a.owner = r.id OR a.post = r.id) AND a.ended_at IS NULL)
                   AND (SELECT MAX(p.at) FROM posts p
                        WHERE (p.id = r.id OR p.topic = r.id)
                          AND (p.kind <> 'event' OR (EXISTS
                               (SELECT 1 FROM posts c WHERE c.id = p.reply_to AND c.topic = r.id
                                  AND c.kind IN ('closed', 'answer'))
                               AND (p.body IN ('The owner reopened this thread',
                                               'The owner unarchived this thread')
                                    OR p.body LIKE '% reopened this thread: %')))) <= ?1
                   AND (?2 IS NULL OR r.id = ?2)
                 ORDER BY r.id"
            ))?
            .query_map(params![cutoff, only, OWNER], |row| row.get(0))?
            .collect::<Result<_, _>>()?)
    }

    /// Close topic `id` as idle, if under the write lock it still is: a post
    /// that landed since it was chosen keeps it open.
    fn close_if_idle(&self, id: i64, days: u32) -> Result<Option<Post>, StoreError> {
        let tx = self.join()?;
        if self.idle_candidates(days, Some(id))?.is_empty() {
            return Ok(None);
        }
        let topic = self.topic(id)?;
        if !topic.open || holds_unanswered(&topic) {
            return Ok(None);
        }
        let text = format!("Closed after {days} days with no post");
        let post = self.close_topic(id, super::commitments::YARDD, Some(&text))?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(Some(post))
    }

    /// When `repo`'s main is green: write "Main is green again; <held>
    /// merges were held" into `yardd`'s open red-main thread for it, and
    /// close it. Does nothing when no such thread is open.
    pub fn close_red_main(&self, repo: &str, held: usize) -> Result<Option<Post>, StoreError> {
        let tx = self.join()?;
        let title = red_main_title(repo);
        let root: Option<i64> = self
            .conn
            .prepare(&format!(
                "SELECT r.id FROM posts r
                 WHERE r.topic IS NULL AND r.kind = 'alert' AND r.sender = 'yardd'
                   AND r.addressee = ?2
                   AND (r.body = ?1 OR substr(r.body, 1, length(?1) + 1) = ?1 || char(10))
                   AND EXISTS (SELECT 1 FROM topic_members m WHERE m.topic = r.id)
                   AND NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND {CLOSES})
                 ORDER BY r.id LIMIT 1"
            ))?
            .query_map([title.as_str(), OWNER], |row| row.get(0))?
            .next()
            .transpose()?;
        let Some(root) = root else {
            return Ok(None);
        };
        let yardd = super::commitments::YARDD.to_string();
        self.new_post_headed(
            &NewPost {
                sender: yardd.clone(),
                addressee: None,
                kind: PostKind::Reply,
                ticket: None,
                reply_to: Some(root),
                body: format!("Main is green again; {held} merges were held"),
            },
            &[],
            &[],
            Some(MAIN_GREEN_HEADLINE),
        )?;
        let closed = self.close_topic(root, &yardd, None)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(Some(closed))
    }
}

/// A given addressee must be the derived one.
fn check_given(given: Option<&str>, derived: &str, topic: i64) -> Result<(), StoreError> {
    match given {
        Some(given) if given != derived => Err(StoreError::WrongAddressee {
            given: given.to_string(),
            derived: derived.to_string(),
            topic,
        }),
        _ => Ok(()),
    }
}

impl Store {
    /// Record a press of a button: an `action` post from `by` (`owner` for
    /// the console) to `all`, about `ticket` when the press named one, whose
    /// body and headline are `line`, one plain line saying what the press
    /// did.
    pub fn action_post(
        &self,
        by: &str,
        ticket: Option<TicketId>,
        line: &str,
    ) -> Result<Post, StoreError> {
        if line.trim().is_empty() || line.contains(['\n', '\r']) {
            return Err(StoreError::BlankPost);
        }
        check_sender(by)?;
        let tx = self.join()?;
        if let Some(ticket) = ticket {
            self.ticket(ticket)?;
        }
        let post = self.insert_post(Post {
            id: 0,
            at: self.now(),
            sender: by.to_string(),
            addressee: "all".to_string(),
            kind: PostKind::Action,
            ticket,
            reply_to: None,
            body: line.to_string(),
            topic: None,
            tags: Vec::new(),
            cc: Vec::new(),
            decision: None,
            headline: Some(line.to_string()),
            quiet: false,
            detail: None,
            card: None,
            card_text: None,
            card_answer: None,
        })?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(post)
    }

    /// The headline stored with a post: `None` for a kind that carries none.
    pub fn post_headline(&self, id: i64) -> Result<Option<String>, StoreError> {
        let headline = self
            .conn
            .query_row("SELECT headline FROM posts WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()?;
        Ok(headline.flatten())
    }

    /// The store with `redactor` run over every post's body and headline
    /// before it is stored.
    pub fn with_redactor(mut self, redactor: Known) -> Store {
        self.redactor = Some(redactor);
        self
    }

    /// The store with the GitHub tokens in `tokens` removed from every post
    /// too: those yardd holds now, which no config file names.
    pub fn with_held_tokens(mut self, tokens: crate::ports::github::live::TokenCache) -> Store {
        self.held = Some(tokens);
        self
    }

    /// The store with the posts `role` writes stamped with activation `id`:
    /// set where yardd writes for a caller whose token is an activation's
    /// (D-170-1, 1). A post another writer makes in the same call, such as
    /// a `due` post from `yardd`, is not stamped.
    pub fn with_activation(mut self, id: i64, role: &str) -> Store {
        self.activation = Some((id, role.to_string()));
        self
    }

    /// The activation whose token this request carries, when one does.
    pub fn caller_activation(&self) -> Option<i64> {
        self.activation.as_ref().map(|(id, _)| *id)
    }

    /// The store with no activation's token behind its writes.
    #[cfg(test)]
    pub(crate) fn without_activation(mut self) -> Store {
        self.activation = None;
        self
    }

    /// The activation whose token is writing as `role`, if one is: what a
    /// write that is not a post records, so the self-improvement run sees
    /// which activations wrote nothing (section 4).
    pub(super) fn activation_of(&self, role: &str) -> Option<i64> {
        self.activation
            .as_ref()
            .filter(|(_, name)| name == role)
            .map(|(id, _)| *id)
    }

    /// The store with its caller named: set where yardd serves a call, to
    /// the name the actor resolves to, for the pick-ups the call makes.
    pub fn with_caller(mut self, name: &str) -> Store {
        self.caller = Some(name.to_string());
        self
    }

    /// Name or clear the caller, for tests that write as a lane.
    #[cfg(test)]
    pub(crate) fn set_caller(&mut self, name: Option<&str>) {
        self.caller = name.map(str::to_string);
    }

    /// `text` as the redactor leaves it, with the yard tokens this store
    /// issued and the GitHub tokens yardd holds now; unchanged when the
    /// store has no redactor.
    pub(super) fn redacted(&self, text: &str) -> String {
        match &self.redactor {
            Some(redactor) => {
                let held = self
                    .held
                    .as_ref()
                    .map(|tokens| tokens.held(self.now()))
                    .unwrap_or_default();
                redactor.redact_hosts(
                    text,
                    &held,
                    &|word| {
                        matches!(
                            self.token_by_hash(&crate::service::actor::hash(word)),
                            Ok(Some(_))
                        )
                    },
                    !self.keep_hosts.get(),
                )
            }
            None => text.to_string(),
        }
    }

    /// A post's body as the redactor leaves it. A question's body is JSON:
    /// each text field is redacted as decoded, since a JSON escape can hide
    /// a secret in the serialized text, and a redacted path can eat its
    /// closing quote.
    fn redacted_body(&self, kind: PostKind, body: &str) -> String {
        if self.redactor.is_none() {
            return body.to_string();
        }
        let parsed = match kind {
            PostKind::Question => QuestionBody::parse(body).ok(),
            _ => None,
        };
        let Some(question) = parsed else {
            return self.redacted(body);
        };
        let each = |lines: &[String]| -> Vec<String> {
            lines.iter().map(|line| self.redacted(line)).collect()
        };
        let redacted = QuestionBody {
            topic: self.redacted(&question.topic),
            keep_list: question.keep_list,
            title: self.redacted(&question.title),
            context: each(&question.context),
            options: question
                .options
                .iter()
                .map(|option| QuestionOption {
                    key: self.redacted(&option.key),
                    label: self.redacted(&option.label),
                    recommended: option.recommended,
                    body: each(&option.body),
                    for_: option.for_.as_deref().map(each),
                    against: option.against.as_deref().map(each),
                })
                .collect(),
            recommendation: self.redacted(&question.recommendation),
            diffs: question
                .diffs
                .iter()
                .map(|diff| QuestionDiff {
                    path: self.redacted(&diff.path),
                    text: self.redacted(&diff.text),
                    shown: diff.shown,
                })
                .collect(),
        };
        match redacted == question {
            true => body.to_string(),
            false => serde_json::to_string(&redacted).unwrap_or_else(|_| self.redacted(body)),
        }
    }

    /// Insert `post`, ignoring its id, and return it with the id given. Its
    /// body and headline go through the redactor first, whoever wrote it.
    pub(super) fn insert_post(&self, post: Post) -> Result<Post, StoreError> {
        let post = Post {
            body: self.redacted_body(post.kind, &post.body),
            headline: post
                .headline
                .as_deref()
                .map(|headline| self.redacted(headline)),
            detail: post.detail.as_deref().map(|detail| self.redacted(detail)),
            ..post
        };
        let decision = post.decision.as_ref();
        let id: i64 = self.conn.query_row(
            "INSERT INTO posts (at, sender, addressee, kind, ticket, reply_to, body, topic, tags, cc,
                                headline, reach, repo, doc, doc_ticket, replaces, quiet, activation,
                                detail, lane, major)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
                     ?19, ?20, ?21)
             RETURNING id",
            params![
                post.at.0,
                post.sender,
                post.addressee,
                post.kind.word(),
                post.ticket.map(|ticket| ticket.0),
                post.reply_to,
                post.body,
                post.topic,
                serde_json::to_string(&post.tags)?,
                serde_json::to_string(&post.cc)?,
                post.headline,
                decision.map(|reach| reach.reach.word()),
                decision.and_then(|reach| reach.repo.as_deref()),
                decision.and_then(|reach| reach.doc.as_deref()),
                decision.and_then(|reach| reach.doc_ticket.map(|ticket| ticket.0)),
                decision.and_then(|reach| reach.replaces),
                post.quiet,
                self.activation
                    .as_ref()
                    .filter(|(_, role)| *role == post.sender)
                    .map(|(id, _)| *id),
                post.detail,
                // Written with a lane's token: never sent to a running session
                // (`docs/design/harness.md` section 2).
                self.caller
                    .as_deref()
                    .is_some_and(|caller| caller.starts_with("lane:")),
                decision.map(|reach| reach.major),
            ],
            |row| row.get(0),
        )?;
        // The suppression is decided now, under today's routing, and kept:
        // a later change of budget does not rewrite what happened to it.
        let post = Post { id, ..post };
        for withheld in post_activations(&post, &self.routing) {
            if let PostActivation::Unbudgeted(role) = withheld {
                self.conn.execute(
                    "INSERT OR IGNORE INTO unstarted_posts (post, role) VALUES (?1, ?2)",
                    params![id, role],
                )?;
            }
        }
        // A root's first members are its author and addressee; an alert
        // to the owner is a root, and so is one from `yardd` to a role
        // (console-api.md Amendment 15).
        let root = post.topic.is_none()
            && (post.kind.opens_topic()
                || post.kind == PostKind::Decision
                || (post.kind == PostKind::Alert
                    && (post.addressee == OWNER
                        || (post.sender == super::commitments::YARDD && post.addressee != "all"))));
        if root {
            for name in [&post.sender, &post.addressee] {
                if name != "all" {
                    self.conn.execute(
                        "INSERT OR IGNORE INTO topic_members (topic, name, since, added_by)
                         VALUES (?1, ?2, ?3, ?4)",
                        params![id, name, post.at.0, post.sender],
                    )?;
                }
            }
        }
        Ok(post)
    }

    /// One post by id, unfiltered.
    pub fn post(&self, id: i64) -> Result<Post, StoreError> {
        let post = self.conn.query_row(
            &format!("SELECT {COLUMNS} FROM posts WHERE id = ?1"),
            [id],
            row_post,
        );
        match post {
            Ok(post) => Ok(post),
            Err(rusqlite::Error::QueryReturnedNoRows) => Err(StoreError::NoPost(id)),
            Err(error) => Err(error.into()),
        }
    }

    /// The posts a filter selects, oldest first. A question is open while
    /// its topic is. A post to `all` inside a topic is for the topic's
    /// members: a name other than `all` gets it only as a member or when the
    /// post tags or copies it. A root, and a post in no topic, to `all` is
    /// for every name.
    pub fn read_posts(&self, filter: &PostFilter<'_>) -> Result<Vec<Post>, StoreError> {
        if filter.addressee != "all" {
            check_name(filter.addressee)?;
        }
        if filter.open_questions && filter.kind.is_some_and(|kind| kind != PostKind::Question) {
            return Err(StoreError::OpenNotQuestion);
        }
        let kind = match filter.open_questions {
            true => Some(PostKind::Question.word()),
            false => filter.kind.map(PostKind::word),
        };
        let mut statement = self.conn.prepare(&format!(
            "SELECT p.id, p.at, p.sender, p.addressee, p.kind, p.ticket, p.reply_to, p.body, p.topic,
                    p.tags, p.cc, p.headline, p.reach, p.repo, p.doc, p.doc_ticket, p.replaces,
                    p.quiet, p.detail, p.card, p.card_text, p.card_answer, p.major
             FROM posts p
             WHERE (p.addressee = ?1
                    OR (p.addressee = 'all'
                        AND (?1 = 'all' OR p.topic IS NULL
                             OR EXISTS (SELECT 1 FROM topic_members m
                                        WHERE m.topic = p.topic AND m.name = ?1)
                             OR EXISTS (SELECT 1 FROM json_each(p.tags) WHERE value = ?1)
                             OR EXISTS (SELECT 1 FROM json_each(p.cc) WHERE value = ?1))))
               AND p.id > ?2
               AND (?3 IS NULL OR p.kind = ?3)
               AND (?4 = 0 OR (CASE WHEN p.topic IS NULL
                    THEN NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = p.id AND {CLOSES})
                    ELSE NOT EXISTS (SELECT 1 FROM posts a WHERE a.kind = 'answer' AND a.reply_to = p.id)
                         AND NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = p.topic AND {CLOSES})
                    END))
             ORDER BY p.id"
        ))?;
        let rows = statement.query_map(
            params![
                filter.addressee,
                filter.after,
                kind,
                i64::from(filter.open_questions)
            ],
            row_post,
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The activations `post` starts: [`post_activations`] under this store's
    /// routing.
    pub fn post_activations(&self, post: &Post) -> Vec<PostActivation> {
        post_activations(post, &self.routing)
    }

    /// For each role with `activations` on and no `max_tokens_per_day`, the
    /// posts to it that started nothing for want of a budget when they were
    /// written ([`PostActivation::Unbudgeted`], kept in `unstarted_posts`) and
    /// that it has not written after in the same topic: `trouble[]` on
    /// `GET /api/system`. A role with none is left out.
    pub fn unstarted(&self) -> Result<Vec<Unstarted>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT p.at FROM unstarted_posts u JOIN posts p ON p.id = u.post
             WHERE u.role = ?1
               AND NOT EXISTS (SELECT 1 FROM posts l
                               WHERE l.sender = ?1 AND l.id > p.id
                                 AND coalesce(l.topic, l.id) = coalesce(p.topic, p.id))
             ORDER BY p.id",
        )?;
        let mut unstarted = Vec::new();
        for role in &self.routing.unbudgeted {
            let times: Vec<i64> = statement
                .query_map([role], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            if let Some(first) = times.first() {
                unstarted.push(Unstarted {
                    role: role.clone(),
                    count: times.len(),
                    since: Timestamp(*first),
                });
            }
        }
        Ok(unstarted)
    }

    /// The roles of `roles` that are silent (console-api.md Amendment 23,
    /// "A silent role"): a post a role owes on, in an open topic, has waited
    /// longer than `minutes`. `since` is the oldest such post's time. Oldest
    /// first, then by name; a role owing nothing so old is left out.
    pub fn silent(&self, roles: &[&str], minutes: u32) -> Result<Vec<Silent>, StoreError> {
        let cut = self.now().0 - i64::from(minutes) * 60_000;
        let mut silent = Vec::new();
        for role in roles {
            let oldest = self
                .open_topics(role)?
                .iter()
                .filter_map(|topic| topic.owed_since(role).map(|post| post.at))
                .min();
            if let Some(since) = oldest.filter(|since| since.0 < cut) {
                silent.push(Silent {
                    role: role.to_string(),
                    since,
                });
            }
        }
        silent.sort_by(|a, b| (a.since, &a.role).cmp(&(b.since, &b.role)));
        Ok(silent)
    }

    /// The posts of a subject, newest first (`docs/design/roles.md`,
    /// section 10, After a compaction): each post on `ticket` or in a topic
    /// opened on it, and each post of the topic rooted at `topic`.
    pub fn subject_posts(
        &self,
        ticket: Option<TicketId>,
        topic: Option<i64>,
    ) -> Result<Vec<Post>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT p.id, p.at, p.sender, p.addressee, p.kind, p.ticket, p.reply_to, p.body, p.topic,
                    p.tags, p.cc, p.headline, p.reach, p.repo, p.doc, p.doc_ticket, p.replaces,
                    p.quiet, p.detail, p.card, p.card_text, p.card_answer, p.major
             FROM posts p
             WHERE (?1 IS NOT NULL AND (p.ticket = ?1
                    OR p.topic IN (SELECT id FROM posts WHERE ticket = ?1)))
                OR (?2 IS NOT NULL AND COALESCE(p.topic, p.id) = ?2)
             ORDER BY p.id DESC",
        )?;
        let rows = statement.query_map(params![ticket.map(|t| t.0), topic], row_post)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Every post with an id above `id`, oldest first.
    pub fn posts_after(&self, id: i64) -> Result<Vec<Post>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM posts WHERE id > ?1 ORDER BY id"
        ))?;
        let rows = statement.query_map([id], row_post)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The newest post's id; 0 on an empty board.
    pub fn last_post_id(&self) -> Result<i64, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT COALESCE(MAX(id), 0) FROM posts", [], |row| {
                row.get(0)
            })?)
    }

    /// Every post from `since` on, whoever it is for, oldest first.
    pub fn posts_since(&self, since: Timestamp) -> Result<Vec<Post>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM posts WHERE at >= ?1 ORDER BY id"
        ))?;
        let rows = statement.query_map([since.0], row_post)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Put the card in `file` on `post`, a question just written, in the
    /// caller's transaction, and return the post with it (console-cards.md,
    /// Who may post one). Refused unless `post` is a configured role's
    /// question to `owner` written with no lane's token, and unless the card
    /// passes every rule of the format. Its strings go through the redactor
    /// as a body does; the text form is derived from what is stored.
    pub fn put_card(&self, post: Post, file: &str) -> Result<Post, StoreError> {
        let refuse = |why: String| Err(StoreError::Board(format!("--card: {why}")));
        let by_lane = self
            .caller
            .as_deref()
            .is_some_and(|caller| caller.starts_with("lane:"));
        if by_lane {
            return refuse(
                "a lane's post takes no card: its questions reach the owner through a park".into(),
            );
        }
        if !self.routing.roles.contains(&post.sender) {
            return refuse(format!(
                "only a configured role posts a card, not {}",
                post.sender
            ));
        }
        if post.kind != PostKind::Question {
            return refuse(format!(
                "a card goes on a question, not a {}",
                post.kind.word()
            ));
        }
        if post.addressee != OWNER {
            return refuse(format!(
                "a card goes to owner, not {}: a role reads text",
                post.addressee
            ));
        }
        let card = super::QuestionCard::parse_file(file)
            .map_err(|why| StoreError::Board(format!("--card: {why}")))?;
        let file: serde_json::Value = serde_json::from_str(file)?;
        let stored = self.redacted_strings(card.stored(&file));
        let text = super::QuestionCard::parse_stored(&stored)
            .map_err(|why| StoreError::Board(format!("--card: once redacted, {why}")))?
            .text_form();
        self.conn.execute(
            "UPDATE posts SET card = ?2, card_text = ?3 WHERE id = ?1",
            params![post.id, stored.to_string(), text],
        )?;
        Ok(Post {
            card: Some(stored),
            card_text: Some(text),
            ..post
        })
    }

    /// Put `answer`, the `card_answer` of the owner's press, on answer
    /// `post` just written, in the caller's transaction.
    pub fn put_card_answer(&self, post: i64, answer: serde_json::Value) -> Result<(), StoreError> {
        let answer = self.redacted_strings(answer);
        self.conn.execute(
            "UPDATE posts SET card_answer = ?2 WHERE id = ?1",
            params![post, answer.to_string()],
        )?;
        Ok(())
    }

    /// `value` with every string in it, not its keys, through the redactor.
    fn redacted_strings(&self, value: serde_json::Value) -> serde_json::Value {
        use serde_json::Value;
        match value {
            Value::String(text) => Value::String(self.redacted(&text)),
            Value::Array(list) => {
                Value::Array(list.into_iter().map(|v| self.redacted_strings(v)).collect())
            }
            Value::Object(map) => Value::Object(
                map.into_iter()
                    .map(|(key, v)| (key, self.redacted_strings(v)))
                    .collect(),
            ),
            other => other,
        }
    }
}

/// Whether `body` names the ticket `name` (`t-<n>`) as a word: not as
/// the start of a longer number, nor inside another word.
fn names_ticket(body: &str, name: &str) -> bool {
    body.match_indices(name).any(|(at, _)| {
        let before = body[..at].chars().next_back();
        let after = body[at + name.len()..].chars().next();
        !before.is_some_and(|c| c.is_alphanumeric() || c == '-' || c == '_')
            && !after.is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::{store, ticket};

    fn post(sender: &str, addressee: &str, kind: PostKind, body: &str) -> NewPost {
        NewPost {
            sender: sender.to_string(),
            addressee: Some(addressee.to_string()),
            kind,
            ticket: None,
            reply_to: None,
            body: body.to_string(),
        }
    }

    fn reply(sender: &str, reply_to: i64, body: &str) -> NewPost {
        NewPost {
            addressee: None,
            reply_to: Some(reply_to),
            ..post(sender, "all", PostKind::Reply, body)
        }
    }

    fn answer(sender: &str, reply_to: i64, body: &str) -> NewPost {
        NewPost {
            kind: PostKind::Answer,
            ..reply(sender, reply_to, body)
        }
    }

    /// Who owes the next post in the topic of `id`, or none once closed.
    fn owes(store: &Store, id: i64) -> Option<String> {
        store.topic(id).unwrap().owes
    }

    fn filter(addressee: &str) -> PostFilter<'_> {
        PostFilter {
            addressee,
            after: 0,
            kind: None,
            open_questions: false,
        }
    }

    #[test]
    fn passes_racing_for_one_key_write_one_owner_alert() {
        use crate::ports::clock::SystemClock;
        use std::sync::Arc;
        let path = crate::testing::temp_path("alert-race.db");
        let _ = std::fs::remove_file(&path);
        let ticket = {
            let store = Store::open(&path, Arc::new(SystemClock)).unwrap();
            store
                .new_ticket(&crate::store::NewTicket {
                    github_issue: None,
                    repo: "example/yard".to_string(),
                    title: "t".to_string(),
                    body: "b".to_string(),
                    kind: crate::store::TicketKind::Task,
                    internal: false,
                    blocked_by: Vec::new(),
                    tier: crate::types::Tier::Normal,
                })
                .unwrap()
                .id
        };
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let (path, barrier) = (path.clone(), barrier.clone());
                std::thread::spawn(move || {
                    let store = Store::open(&path, Arc::new(SystemClock)).unwrap();
                    barrier.wait();
                    store
                        .alert_owner_once(Some(ticket), "head abc", "red head abc")
                        .unwrap()
                })
            })
            .collect();
        let wrote = threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .filter(|wrote| *wrote)
            .count();
        assert_eq!(wrote, 1);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn a_post_is_numbered_and_read_back_oldest_first_for_its_addressee_and_all() {
        let (store, _) = store();
        let first = store
            .new_post(&post("owner", "surveyor", PostKind::Note, "one"))
            .unwrap();
        let second = store
            .new_post(&post("owner", "all", PostKind::Alert, "two"))
            .unwrap();
        store
            .new_post(&post("owner", "flywheel", PostKind::Note, "three"))
            .unwrap();
        assert_eq!((first.id, second.id), (1, 2));
        let for_surveyor = store.read_posts(&filter("surveyor")).unwrap();
        assert_eq!(for_surveyor, vec![first.clone(), second.clone()]);
        let after_one = PostFilter {
            after: 1,
            ..filter("surveyor")
        };
        assert_eq!(store.read_posts(&after_one).unwrap(), vec![second]);
        let notes = PostFilter {
            kind: Some(PostKind::Note),
            ..filter("surveyor")
        };
        assert_eq!(store.read_posts(&notes).unwrap(), vec![first]);
    }

    #[test]
    fn a_stored_body_is_kept_exactly_as_given() {
        let (store, _) = store();
        let body = "  two lines\nand a tab\there \n";
        let made = store
            .new_post(&post("owner", "all", PostKind::Note, body))
            .unwrap();
        assert_eq!(store.post(made.id).unwrap().body, body);
    }

    #[test]
    fn a_post_can_name_a_ticket_and_an_unknown_one_is_refused() {
        let (store, _) = store();
        let t = ticket(&store, "one", &[]).id;
        let about = NewPost {
            ticket: Some(t),
            ..post("owner", "all", PostKind::Report, "done")
        };
        assert_eq!(store.new_post(&about).unwrap().ticket, Some(t));
        let missing = NewPost {
            ticket: Some(TicketId(99)),
            ..post("owner", "all", PostKind::Report, "done")
        };
        assert!(matches!(
            store.new_post(&missing),
            Err(StoreError::NoTicket(TicketId(99)))
        ));
        assert_eq!(store.read_posts(&filter("all")).unwrap().len(), 1);
    }

    #[test]
    fn names_must_be_lowercase_words_and_all_cannot_send() {
        let (store, _) = store();
        for bad in ["", "Owner", "1st", "-x", "_x", "a b", "lane t-12"] {
            assert!(
                matches!(
                    store.new_post(&post("owner", bad, PostKind::Note, "x")),
                    Err(StoreError::BadName(_))
                ),
                "addressee {bad:?}"
            );
            assert!(
                matches!(
                    store.new_post(&post(bad, "all", PostKind::Note, "x")),
                    Err(StoreError::BadName(_))
                ),
                "sender {bad:?}"
            );
        }
        // A configured role may have an underscore: it can be written to.
        store
            .new_post(&post("owner", "triage_ops", PostKind::Note, "x"))
            .unwrap();
        assert!(matches!(
            store.new_post(&post("all", "owner", PostKind::Note, "x")),
            Err(StoreError::ReservedSender)
        ));
        assert!(
            store
                .new_post(&post("lane-t-12", "all", PostKind::Note, "x"))
                .is_ok()
        );
        assert_eq!(store.read_posts(&filter("all")).unwrap().len(), 1);
    }

    #[test]
    fn a_blank_body_is_refused_and_a_body_with_text_is_not_trimmed() {
        let (store, _) = store();
        for blank in ["", "   ", "\n\t \r\n"] {
            assert!(matches!(
                store.new_post(&post("owner", "all", PostKind::Note, blank)),
                Err(StoreError::BlankPost)
            ));
        }
        assert!(store.read_posts(&filter("all")).unwrap().is_empty());
    }

    #[test]
    fn an_answer_replies_to_a_question_and_nothing_else_is_refused() {
        let (store, _) = store();
        let note = store
            .new_post(&post("owner", "all", PostKind::Note, "a note"))
            .unwrap();
        let question = store
            .new_post(&post("surveyor", "owner", PostKind::Question, "tier?"))
            .unwrap();
        let answer = |reply_to: Option<i64>| NewPost {
            reply_to,
            ..post("owner", "surveyor", PostKind::Answer, "normal")
        };
        assert!(matches!(
            store.new_post(&answer(None)),
            Err(StoreError::AnswerWithoutQuestion)
        ));
        assert!(matches!(
            store.new_post(&answer(Some(note.id))),
            Err(StoreError::NotAQuestion(id)) if id == note.id
        ));
        assert!(matches!(
            store.new_post(&answer(Some(99))),
            Err(StoreError::NoPost(99))
        ));
        let replied = store.new_post(&answer(Some(question.id))).unwrap();
        assert_eq!(replied.reply_to, Some(question.id));
        let reply_to_note = NewPost {
            reply_to: Some(note.id),
            ..post("surveyor", "all", PostKind::Report, "re the note")
        };
        assert_eq!(
            store.new_post(&reply_to_note).unwrap().reply_to,
            Some(note.id)
        );
        assert!(matches!(
            store.new_post(&NewPost {
                reply_to: Some(99),
                ..post("owner", "all", PostKind::Note, "x")
            }),
            Err(StoreError::NoPost(99))
        ));
        // Only the two posts addressed to all were written; the refused ones left no row.
        assert_eq!(store.read_posts(&filter("all")).unwrap().len(), 2);
    }

    #[test]
    fn a_post_body_headline_and_title_are_redacted_on_write() {
        let (store, _) = store();
        let store = store.with_redactor(Known::new(
            vec!["ghp_loadedsecret1234".to_string()],
            None,
            vec!["lane-host".to_string()],
        ));
        let leak = "yard on acme/app: ghp_loadedsecret1234 in /Users/someone/notes on LANE-HOST";
        let clean = "yard on acme/app: [redacted] in ~/notes on [host]";
        let note = store
            .new_post(&post("owner", "all", PostKind::Note, leak))
            .unwrap();
        assert_eq!(note.body, clean);
        assert_eq!(store.post(note.id).unwrap().body, clean);
        let headed = store
            .new_post_headed(
                &post("surveyor", "owner", PostKind::Note, "body"),
                &[],
                &[],
                Some(leak),
            )
            .unwrap();
        assert_eq!(
            store.post_headline(headed.id).unwrap().as_deref(),
            Some(clean)
        );
        let question = serde_json::json!({
            "topic": "yard", "keep_list": false, "title": leak, "context": [],
            "options": [], "recommendation": "r",
        });
        let asked = store
            .new_post(&post(
                "surveyor",
                "owner",
                PostKind::Question,
                &question.to_string(),
            ))
            .unwrap();
        let stored = QuestionBody::parse(&store.post(asked.id).unwrap().body).unwrap();
        assert_eq!(stored.title, clean);
        assert_eq!(
            store.post_headline(asked.id).unwrap().as_deref(),
            Some(clean)
        );
    }

    #[test]
    fn a_renamed_title_is_redacted_like_a_post() {
        let (store, _) = store();
        let store = store.with_redactor(Known::new(
            vec!["ghp_loadedsecret1234".to_string()],
            None,
            vec![],
        ));
        let root = store
            .new_post(&post("surveyor", "owner", PostKind::Note, "hi"))
            .unwrap();
        store
            .rename_topic(root.id, "owner", "token ghp_loadedsecret1234 here")
            .unwrap();
        assert_eq!(
            store.topic(root.id).unwrap().title(),
            "token [redacted] here"
        );
    }

    fn question_json(title: &str, context: &str) -> String {
        serde_json::json!({
            "topic": "yard", "keep_list": false, "title": title, "context": [context],
            "options": [{"key": "A", "label": context, "recommended": true,
                         "for": [context], "against": []}],
            "recommendation": "r",
        })
        .to_string()
    }

    #[test]
    fn a_question_is_redacted_by_field_so_json_escapes_and_paths_cannot_slip_through() {
        let (store, _) = store();
        let store = store.with_redactor(Known::new(
            vec!["ghp_loadedsecret1234".to_string()],
            Some(std::path::Path::new("/srv/worktrees")),
            vec![],
        ));
        // The token's first letter as a JSON escape: the serialized text never
        // holds the token, the decoded title does.
        let escaped = question_json("X", "c").replace('X', "\\u0067hp_loadedsecret1234 now");
        assert!(!escaped.contains("ghp_loadedsecret1234"));
        let asked = store
            .new_post(&post("surveyor", "owner", PostKind::Question, &escaped))
            .unwrap();
        let stored = store.post(asked.id).unwrap().body;
        assert!(!stored.contains("loadedsecret"), "{stored}");
        assert_eq!(
            QuestionBody::parse(&stored).unwrap().title,
            "[redacted] now"
        );
        assert_eq!(
            store.post_headline(asked.id).unwrap().as_deref(),
            Some("[redacted] now")
        );
        // Escaped slashes in a home path.
        let home =
            question_json("Look in", "see HOME").replace("HOME", "\\/Users\\/someone\\/notes");
        assert!(home.contains("\\/Users"));
        let asked = store
            .new_post(&post("surveyor", "owner", PostKind::Question, &home))
            .unwrap();
        let stored = QuestionBody::parse(&store.post(asked.id).unwrap().body).unwrap();
        assert_eq!(stored.context, ["see ~/notes"]);
        assert_eq!(stored.options[0].for_.as_deref().unwrap(), ["see ~/notes"]);
        // A title ending in the worktree path leaves the JSON whole.
        let ending = question_json("Edit /srv/worktrees/acme/app/t-1", "c");
        let asked = store
            .new_post(&post("surveyor", "owner", PostKind::Question, &ending))
            .unwrap();
        let stored = QuestionBody::parse(&store.post(asked.id).unwrap().body).unwrap();
        assert!(!stored.title.contains("/srv/worktrees"), "{}", stored.title);
        assert_eq!(stored.options.len(), 1);
        assert_eq!(stored.recommendation, "r");
        // A clean question is stored as written.
        let clean = question_json("Merge it?", "c");
        let asked = store
            .new_post(&post("surveyor", "owner", PostKind::Question, &clean))
            .unwrap();
        assert_eq!(store.post(asked.id).unwrap().body, clean);
    }

    #[test]
    fn a_github_token_yardd_holds_is_redacted_from_a_post() {
        let (store, _) = store();
        let tokens = crate::ports::github::live::TokenCache::default();
        let held = "ghs_runtimeissued0123456789";
        tokens.hold(held, Timestamp(i64::MAX / 2));
        let store = store
            .with_redactor(Known::new(vec![], None, vec![]))
            .with_held_tokens(tokens);
        let leak = format!("token {held} here");
        let note = store
            .new_post(&post("surveyor", "owner", PostKind::Note, &leak))
            .unwrap();
        assert_eq!(note.body, "token [redacted] here");
        let headed = store
            .new_post_headed(
                &post("surveyor", "owner", PostKind::Note, "body"),
                &[],
                &[],
                Some(&leak),
            )
            .unwrap();
        assert_eq!(
            store.post_headline(headed.id).unwrap().as_deref(),
            Some("token [redacted] here")
        );
        let asked = store
            .new_post(&post(
                "surveyor",
                "owner",
                PostKind::Question,
                &question_json(&leak, "c"),
            ))
            .unwrap();
        let stored = QuestionBody::parse(&store.post(asked.id).unwrap().body).unwrap();
        assert_eq!(stored.title, "token [redacted] here");
    }

    #[test]
    fn a_question_is_open_until_an_answer_replies_to_it() {
        let (store, _) = store();
        let first = store
            .new_post(&post("surveyor", "owner", PostKind::Question, "one?"))
            .unwrap();
        let second = store
            .new_post(&post("surveyor", "owner", PostKind::Question, "two?"))
            .unwrap();
        let open = PostFilter {
            open_questions: true,
            ..filter("owner")
        };
        assert_eq!(
            store.read_posts(&open).unwrap(),
            vec![first.clone(), second.clone()]
        );
        store
            .new_post(&NewPost {
                reply_to: Some(first.id),
                ..post("owner", "surveyor", PostKind::Answer, "yes")
            })
            .unwrap();
        assert_eq!(store.read_posts(&open).unwrap(), vec![second]);
        let not_questions = PostFilter {
            kind: Some(PostKind::Note),
            ..open
        };
        assert!(matches!(
            store.read_posts(&not_questions),
            Err(StoreError::OpenNotQuestion)
        ));
    }

    #[test]
    fn a_post_by_id_is_found_and_an_unknown_one_fails() {
        let (store, _) = store();
        let made = store
            .new_post(&post("owner", "all", PostKind::Note, "hi"))
            .unwrap();
        assert_eq!(store.post(made.id).unwrap(), made);
        assert!(matches!(store.post(42), Err(StoreError::NoPost(42))));
    }

    /// A role is silent while a post it owes on has waited longer than the
    /// minutes given; `since` is the oldest such post (console-api.md
    /// Amendment 23, "A silent role").
    #[test]
    fn a_role_is_silent_once_a_post_it_owes_on_waits_longer_than_the_minutes() {
        let (store, clock) = store();
        let minute = std::time::Duration::from_secs(60);
        let roles = ["surveyor", "flywheel"];
        let first = store
            .new_post(&post("owner", "surveyor", PostKind::Note, "look at t-3"))
            .unwrap();
        clock.advance(minute * 30);
        let later = store
            .new_post(&post("owner", "surveyor", PostKind::Note, "and t-4"))
            .unwrap();
        // flywheel was asked and answered: it owes nothing.
        let asked = store
            .new_post(&post("owner", "flywheel", PostKind::Note, "t-5?"))
            .unwrap();
        store
            .new_post(&reply("flywheel", asked.id, "on it"))
            .unwrap();
        clock.advance(minute * 89);
        // 119 minutes on the oldest: not yet silent at 120.
        assert_eq!(store.silent(&roles, 120).unwrap(), []);
        clock.advance(minute * 2);
        let silent = Silent {
            role: "surveyor".to_string(),
            since: first.at,
        };
        assert_eq!(
            store.silent(&roles, 120).unwrap(),
            std::slice::from_ref(&silent)
        );
        // The bound is the one given: at 10 minutes, already silent.
        assert_eq!(store.silent(&roles, 10).unwrap(), [silent]);
        // Answering the oldest leaves the later one, 91 minutes old.
        store
            .new_post(&reply("surveyor", first.id, "looked"))
            .unwrap();
        assert_eq!(store.silent(&roles, 120).unwrap(), []);
        assert_eq!(
            store.silent(&roles, 90).unwrap(),
            [Silent {
                role: "surveyor".to_string(),
                since: later.at,
            }]
        );
        // A closed thread owes nothing.
        store.close_topic(later.id, "owner", None).unwrap();
        assert_eq!(store.silent(&roles, 10).unwrap(), []);
    }

    #[test]
    fn a_reply_goes_to_the_other_party_and_the_one_that_did_not_write_last_owes() {
        let (store, _) = store();
        let root = store
            .new_post(&post("owner", "surveyor", PostKind::Note, "look at t-3"))
            .unwrap();
        assert_eq!(owes(&store, root.id).as_deref(), Some("surveyor"));
        let first = store
            .new_post(&reply("surveyor", root.id, "looked"))
            .unwrap();
        assert_eq!(
            (first.addressee.as_str(), first.topic),
            ("owner", Some(root.id))
        );
        // A plain reply to the owner asks it nothing: nobody owes.
        assert_eq!(owes(&store, root.id), None);
        let second = store.new_post(&reply("owner", first.id, "and?")).unwrap();
        assert_eq!(second.addressee, "surveyor");
        assert_eq!(owes(&store, root.id).as_deref(), Some("surveyor"));
        // Two posts in a row by one party: the other still owes.
        store.new_post(&reply("owner", root.id, "well?")).unwrap();
        assert_eq!(owes(&store, second.id).as_deref(), Some("surveyor"));
    }

    #[test]
    fn a_reply_to_a_reply_joins_the_roots_topic() {
        let (store, _) = store();
        let root = store
            .new_post(&post("surveyor", "owner", PostKind::Question, "tier?"))
            .unwrap();
        let first = store.new_post(&reply("owner", root.id, "why?")).unwrap();
        let second = store
            .new_post(&reply("surveyor", first.id, "deep paths"))
            .unwrap();
        assert_eq!(
            (second.reply_to, second.topic),
            (Some(first.id), Some(root.id))
        );
        let topic = store.topic(second.id).unwrap();
        assert_eq!(topic.root, root);
        assert_eq!(topic.replies, vec![first, second]);
        assert!(topic.open);
        assert_eq!(store.topic(root.id).unwrap(), topic);
    }

    #[test]
    fn only_the_two_parties_may_reply_and_a_given_addressee_must_be_the_other() {
        let (store, _) = store();
        let root = store
            .new_post(&post("owner", "surveyor", PostKind::Note, "x"))
            .unwrap();
        assert!(matches!(
            store.new_post(&reply("flywheel", root.id, "me too")),
            Err(StoreError::NotAParty { name, topic }) if name == "flywheel" && topic == root.id
        ));
        let to_self = NewPost {
            addressee: Some("owner".to_string()),
            ..reply("owner", root.id, "x")
        };
        assert!(matches!(
            store.new_post(&to_self),
            Err(StoreError::WrongAddressee { derived, .. }) if derived == "surveyor"
        ));
        let named = NewPost {
            addressee: Some("surveyor".to_string()),
            ..reply("owner", root.id, "x")
        };
        assert_eq!(store.new_post(&named).unwrap().addressee, "surveyor");
        assert_eq!(store.topic(root.id).unwrap().replies.len(), 1);
    }

    #[test]
    fn a_reply_must_name_a_post_in_a_topic_and_closed_is_not_a_post_kind() {
        let (store, _) = store();
        let report = store
            .new_post(&post("owner", "surveyor", PostKind::Report, "done"))
            .unwrap();
        assert!(matches!(
            store.new_post(&reply("surveyor", report.id, "x")),
            Err(StoreError::NotInTopic(id)) if id == report.id
        ));
        assert!(matches!(
            store.new_post(&NewPost {
                reply_to: None,
                ..reply("surveyor", 0, "x")
            }),
            Err(StoreError::ReplyWithoutPost)
        ));
        assert!(matches!(
            store.new_post(&reply("surveyor", 99, "x")),
            Err(StoreError::NoPost(99))
        ));
        assert!(matches!(
            store.new_post(&NewPost {
                kind: PostKind::Closed,
                ..reply("owner", report.id, "x")
            }),
            Err(StoreError::CloseByPost)
        ));
        assert!(matches!(
            store.new_post(&NewPost {
                addressee: None,
                ..post("owner", "all", PostKind::Note, "x")
            }),
            Err(StoreError::NoAddressee)
        ));
        assert!(matches!(
            store.topic(report.id),
            Err(StoreError::NotInTopic(_))
        ));
    }

    #[test]
    fn an_answer_closes_a_question_and_may_name_any_post_in_its_topic() {
        let (store, _) = store();
        let question = store
            .new_post(&post("surveyor", "owner", PostKind::Question, "tier?"))
            .unwrap();
        let why = store
            .new_post(&reply("owner", question.id, "why?"))
            .unwrap();
        assert!(matches!(
            store.new_post(&answer("flywheel", why.id, "normal")),
            Err(StoreError::NotAParty { .. })
        ));
        let made = store.new_post(&answer("owner", why.id, "normal")).unwrap();
        assert_eq!(
            (made.addressee.as_str(), made.topic),
            ("surveyor", Some(question.id))
        );
        let topic = store.topic(question.id).unwrap();
        assert!(!topic.open);
        assert_eq!(topic.owes, None);
        let note = store
            .new_post(&post("owner", "surveyor", PostKind::Note, "x"))
            .unwrap();
        let in_note = store.new_post(&reply("surveyor", note.id, "y")).unwrap();
        assert!(matches!(
            store.new_post(&answer("owner", in_note.id, "z")),
            Err(StoreError::NotAQuestion(id)) if id == in_note.id
        ));
    }

    #[test]
    fn only_the_author_may_answer_a_question_for_all_because_an_answer_closes() {
        let (store, _) = store();
        let root = store
            .new_post(&post("owner", "all", PostKind::Question, "who?"))
            .unwrap();
        assert!(matches!(
            store.new_post(&answer("lane-t-3", root.id, "me")),
            Err(StoreError::MayNotClose { name, topic }) if name == "lane-t-3" && topic == root.id
        ));
        assert!(store.topic(root.id).unwrap().open);
        let made = store.new_post(&answer("owner", root.id, "none")).unwrap();
        assert_eq!(made.addressee, "all");
        assert!(!store.topic(root.id).unwrap().open);
    }

    #[test]
    fn an_answer_on_a_closed_note_names_the_root_and_says_closed() {
        let (store, _) = store();
        let note = store
            .new_post(&post("owner", "surveyor", PostKind::Note, "x"))
            .unwrap();
        let in_note = store.new_post(&reply("surveyor", note.id, "y")).unwrap();
        store.close_topic(note.id, "owner", None).unwrap();
        for target in [note.id, in_note.id] {
            let error = store.new_post(&answer("owner", target, "z")).unwrap_err();
            assert!(matches!(error, StoreError::TopicClosed(id) if id == note.id));
            assert_eq!(error.to_string(), format!("topic {} is closed", note.id));
        }
    }

    #[test]
    fn a_post_outside_a_reply_serialises_without_a_topic_field() {
        let (store, _) = store();
        let root = store
            .new_post(&post("surveyor", "owner", PostKind::Question, "tier?"))
            .unwrap();
        let json = serde_json::to_value(&root).unwrap();
        assert_eq!(json.as_object().unwrap().len(), 8, "{json}");
        let reply = store.new_post(&reply("owner", root.id, "why?")).unwrap();
        assert_eq!(serde_json::to_value(&reply).unwrap()["topic"], root.id);
    }

    #[test]
    fn the_author_or_the_recipient_may_close_a_topic_and_no_one_else() {
        let (store, _) = store();
        let one = store
            .new_post(&post("owner", "surveyor", PostKind::Note, "one"))
            .unwrap();
        let two = store
            .new_post(&post("surveyor", "owner", PostKind::Question, "two?"))
            .unwrap();
        assert!(matches!(
            store.close_topic(one.id, "flywheel", None),
            Err(StoreError::MayNotClose { name, topic }) if name == "flywheel" && topic == one.id
        ));
        let by_author = store.close_topic(one.id, "owner", Some("done")).unwrap();
        assert_eq!(
            (
                by_author.kind,
                by_author.addressee.as_str(),
                by_author.body.as_str(),
                by_author.topic
            ),
            (PostKind::Closed, "surveyor", "done", Some(one.id))
        );
        let first = store.new_post(&reply("owner", two.id, "hm")).unwrap();
        let by_recipient = store.close_topic(first.id, "owner", None).unwrap();
        assert_eq!(
            (
                by_recipient.sender.as_str(),
                by_recipient.addressee.as_str(),
                by_recipient.body.as_str(),
                by_recipient.reply_to,
                by_recipient.topic
            ),
            ("owner", "surveyor", "", Some(first.id), Some(two.id))
        );
        for id in [one.id, two.id] {
            let topic = store.topic(id).unwrap();
            assert!(!topic.open && topic.owes.is_none(), "{topic:?}");
        }
    }

    #[test]
    fn every_write_on_a_closed_topic_is_refused_and_names_it() {
        let (store, _) = store();
        let question = store
            .new_post(&post("surveyor", "owner", PostKind::Question, "tier?"))
            .unwrap();
        let answered = store
            .new_post(&answer("owner", question.id, "deep"))
            .unwrap();
        let note = store
            .new_post(&post("owner", "surveyor", PostKind::Note, "x"))
            .unwrap();
        store.close_topic(note.id, "owner", None).unwrap();
        let before = store.read_posts(&filter("owner")).unwrap().len();
        for (root, error) in [
            (
                question.id,
                store.new_post(&reply("surveyor", answered.id, "ok")),
            ),
            (
                question.id,
                store.new_post(&answer("owner", question.id, "no")),
            ),
            (question.id, store.close_topic(question.id, "owner", None)),
            (note.id, store.new_post(&reply("owner", note.id, "x"))),
            (note.id, store.close_topic(note.id, "owner", None)),
        ] {
            let error = error.unwrap_err();
            assert!(matches!(error, StoreError::TopicClosed(id) if id == root));
            assert_eq!(error.to_string(), format!("topic {root} is closed"));
        }
        assert_eq!(store.read_posts(&filter("owner")).unwrap().len(), before);
        // A post of another kind may still point at it.
        let pointer = NewPost {
            reply_to: Some(note.id),
            ..post("owner", "surveyor", PostKind::Report, "see")
        };
        assert_eq!(store.new_post(&pointer).unwrap().topic, None);
    }

    #[test]
    fn a_topic_for_all_takes_a_reply_from_anyone_and_only_its_author_closes_it() {
        let (store, _) = store();
        let root = store
            .new_post(&post("owner", "all", PostKind::Question, "who?"))
            .unwrap();
        assert_eq!(owes(&store, root.id).as_deref(), Some("all"));
        let from_lane = store.new_post(&reply("lane-t-3", root.id, "me")).unwrap();
        assert_eq!(from_lane.addressee, "owner");
        assert_eq!(owes(&store, root.id), None);
        let from_author = store.new_post(&reply("owner", from_lane.id, "ok")).unwrap();
        assert_eq!(from_author.addressee, "all");
        assert_eq!(owes(&store, root.id).as_deref(), Some("all"));
        assert!(matches!(
            store.close_topic(root.id, "lane-t-3", None),
            Err(StoreError::MayNotClose { .. })
        ));
        let names = |name| -> Vec<i64> {
            let topics = store.open_topics(name).unwrap();
            topics.iter().map(|topic| topic.root.id).collect()
        };
        assert_eq!(names("lane-t-3"), vec![root.id]);
        assert_eq!(names("owner"), vec![root.id]);
        assert!(names("surveyor").is_empty());
        let topic = &store.open_topics("lane-t-3").unwrap()[0];
        assert_eq!(topic.others("lane-t-3"), "owner");
        // Once someone else has written, its writers are named.
        assert_eq!(topic.others("owner"), "lane-t-3");
        let closed = store.close_topic(root.id, "owner", None).unwrap();
        assert_eq!(closed.addressee, "all");
        assert!(names("owner").is_empty());
    }

    #[test]
    fn open_topics_reads_roots_and_replies_in_one_snapshot() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use crate::ports::clock::SystemClock;

        let path = crate::testing::temp_path("topics-snapshot.db");
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
        let mut store = Store::open(&path, Arc::new(SystemClock)).unwrap();
        let root = store
            .new_post(&post("owner", "surveyor", PostKind::Question, "one?"))
            .unwrap();
        // Another connection closes the topic at the k-th progress callback of
        // `open_topics`, for every k the call reaches. A listed topic must be
        // open whatever k is: roots and replies come from one snapshot.
        let other = rusqlite::Connection::open(&path).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let fire_at = Arc::new(AtomicUsize::new(usize::MAX));
        let (counter, target) = (calls.clone(), fire_at.clone());
        let root_id = root.id;
        let _ = store.conn.progress_handler(
            1,
            Some(move || {
                if counter.fetch_add(1, Ordering::SeqCst) + 1 == target.load(Ordering::SeqCst) {
                    other
                        .execute(
                            "INSERT INTO posts (at, sender, addressee, kind, reply_to, body, topic)
                             VALUES (0, 'owner', 'surveyor', 'closed', ?1, '', ?1)",
                            [root_id],
                        )
                        .unwrap();
                }
                false
            }),
        );
        assert_eq!(store.open_topics("owner").unwrap().len(), 1);
        let total = calls.load(Ordering::SeqCst);
        assert!(total > 1);
        for k in 1..=total {
            store
                .conn
                .execute("DELETE FROM posts WHERE kind = 'closed'", [])
                .unwrap();
            calls.store(0, Ordering::SeqCst);
            fire_at.store(k, Ordering::SeqCst);
            for topic in store.open_topics("owner").unwrap() {
                assert!(topic.open, "closed topic listed at call {k}: {topic:?}");
                assert!(topic.owes.is_some(), "no one owes at call {k}: {topic:?}");
            }
        }
        fire_at.store(usize::MAX, Ordering::SeqCst);
        drop(store);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn open_topics_are_the_ones_a_name_takes_part_in_oldest_first() {
        let (store, _) = store();
        let t = ticket(&store, "one", &[]).id;
        let first = store
            .new_post(&NewPost {
                ticket: Some(t),
                ..post(
                    "surveyor",
                    "owner",
                    PostKind::Question,
                    "tier?\nlong context",
                )
            })
            .unwrap();
        store
            .new_post(&post("flywheel", "surveyor", PostKind::Note, "not owner's"))
            .unwrap();
        let answered = store
            .new_post(&post("owner", "surveyor", PostKind::Question, "done?"))
            .unwrap();
        store
            .new_post(&reply("surveyor", answered.id, "yes"))
            .unwrap();
        store.close_topic(answered.id, "owner", None).unwrap();
        store
            .new_post(&post("owner", "surveyor", PostKind::Report, "not a topic"))
            .unwrap();
        let second = store
            .new_post(&post("owner", "flywheel", PostKind::Note, "merge?"))
            .unwrap();
        store
            .new_post(&reply("flywheel", second.id, "after CI"))
            .unwrap();
        let topics = store.open_topics("owner").unwrap();
        let rows: Vec<_> = topics
            .iter()
            .map(|topic| {
                (
                    topic.root.id,
                    topic.root.kind,
                    topic.root.ticket,
                    topic.others("owner"),
                    topic.owes.clone(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                (
                    first.id,
                    PostKind::Question,
                    Some(t),
                    "surveyor".to_string(),
                    Some("owner".to_string())
                ),
                (
                    second.id,
                    PostKind::Note,
                    None,
                    "flywheel".to_string(),
                    None
                ),
            ]
        );
    }

    #[test]
    fn a_question_closed_by_close_is_no_longer_an_open_question() {
        let (store, _) = store();
        let question = store
            .new_post(&post("surveyor", "owner", PostKind::Question, "one?"))
            .unwrap();
        let open = PostFilter {
            open_questions: true,
            ..filter("owner")
        };
        store.new_post(&reply("owner", question.id, "hm")).unwrap();
        assert_eq!(store.read_posts(&open).unwrap(), vec![question.clone()]);
        store.close_topic(question.id, "owner", None).unwrap();
        assert!(store.read_posts(&open).unwrap().is_empty());
    }

    #[test]
    fn the_action_posts_migration_keeps_a_decision_that_names_a_topic() {
        use crate::ports::clock::fake::FakeClock;
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        let store = Store {
            conn,
            instance: crate::store::next_instance(),
            clock: std::sync::Arc::new(FakeClock::new(Timestamp(1_000))),
            ending: Default::default(),
            runner_up: std::cell::Cell::new(true),
            keep_hosts: std::cell::Cell::new(false),
            routing: Default::default(),
            hints: Default::default(),
            redactor: None,
            held: None,
            only_marked: Default::default(),
            branch_heads: None,
            tools_repo: None,
            last_settings: Default::default(),
            activation: None,
            caller: None,
            caller_job: None,
            once_days: 7,
        };
        let all = super::super::MIGRATIONS;
        let upto = all
            .iter()
            .position(|(name, _)| name.ends_with("_action_posts"))
            .unwrap();
        store.migrate_with(&all[..upto]).unwrap();
        store
            .conn
            .execute_batch(
                "INSERT INTO posts (at, sender, addressee, kind, body) VALUES
                   (1, 'surveyor', 'owner', 'question', 'which?');
                 INSERT INTO decisions (ticket_id, topic, n, kind, text, at, recorded_by, said_at)
                   VALUES (NULL, 1, 1, 'owner_session', 'this one', 2, 'surveyor', 2);",
            )
            .unwrap();
        store.migrate().unwrap();
        let kept: (i64, i64, String) = store
            .conn
            .query_row("SELECT topic, n, text FROM decisions", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap();
        assert_eq!(kept, (1, 1, "this one".to_string()));
        let violations: i64 = store
            .conn
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(violations, 0);
    }

    #[test]
    fn posts_from_before_topics_read_as_topics_with_no_replies() {
        use crate::ports::clock::fake::FakeClock;
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        let store = Store {
            conn,
            instance: crate::store::next_instance(),
            clock: std::sync::Arc::new(FakeClock::new(Timestamp(1_000))),
            ending: Default::default(),
            runner_up: std::cell::Cell::new(true),
            keep_hosts: std::cell::Cell::new(false),
            routing: Default::default(),
            hints: Default::default(),
            redactor: None,
            held: None,
            only_marked: Default::default(),
            branch_heads: None,
            tools_repo: None,
            last_settings: Default::default(),
            activation: None,
            caller: None,
            caller_job: None,
            once_days: 7,
        };
        let upto = super::super::MIGRATIONS
            .iter()
            .position(|(name, _)| *name == "0013_posts")
            .unwrap();
        store
            .migrate_with(&super::super::MIGRATIONS[..=upto])
            .unwrap();
        store
            .conn
            .execute_batch(
                "INSERT INTO posts (at, sender, addressee, kind, reply_to, body) VALUES
                   (1, 'surveyor', 'owner', 'question', NULL, 'open?'),
                   (2, 'surveyor', 'owner', 'question', NULL, 'answered?'),
                   (3, 'flywheel', 'surveyor', 'answer', 2, 'yes'),
                   (4, 'owner', 'surveyor', 'note', NULL, 'a note'),
                   (5, 'owner', 'all', 'report', 4, 'about the note');",
            )
            .unwrap();
        store.migrate().unwrap();
        let open = store.topic(1).unwrap();
        assert!(open.open && open.replies.is_empty());
        assert_eq!(open.owes.as_deref(), Some("owner"));
        let answered = store.topic(3).unwrap();
        assert_eq!(answered.root.id, 2);
        assert!(!answered.open);
        assert_eq!(answered.replies[0].topic, Some(2));
        let note = store.topic(4).unwrap();
        assert!(note.open && note.replies.is_empty());
        assert_eq!(store.post(5).unwrap().topic, None);
        let open_questions = store
            .read_posts(&PostFilter {
                open_questions: true,
                ..filter("owner")
            })
            .unwrap();
        assert_eq!(open_questions, vec![open.root]);
        // The rebuilt table still refuses a reply to a post that is not there.
        assert!(
            store
                .conn
                .execute(
                    "INSERT INTO posts (at, sender, addressee, kind, reply_to, body, topic)
                     VALUES (6, 'owner', 'surveyor', 'reply', 99, 'x', 99)",
                    [],
                )
                .is_err()
        );
    }

    #[test]
    fn a_question_body_is_an_object_not_a_positional_array() {
        let object = r#"{"topic": "yard", "keep_list": false, "title": "T", "context": [], "options": [{"key": "A", "label": "L", "recommended": true, "for": [], "against": []}], "recommendation": "A"}"#;
        assert!(QuestionBody::parse(object).is_ok());
        let array = r#"["yard", false, "Title", [], [], "A"]"#;
        assert!(QuestionBody::parse(array).is_err());
        let option_array = r#"{"topic": "yard", "keep_list": false, "title": "T", "context": [], "options": [["A", "L", true, [], []]], "recommendation": "A"}"#;
        assert!(QuestionBody::parse(option_array).is_err());
    }
}

/// Threads with several members (contracts.md, Board).
#[cfg(test)]
mod thread_tests {
    use std::time::Duration;

    use super::*;
    use crate::ports::clock::fake::FakeClock;
    use crate::store::testing::store;

    fn note(sender: &str, to: &str) -> NewPost {
        NewPost {
            sender: sender.to_string(),
            addressee: Some(to.to_string()),
            kind: PostKind::Note,
            ticket: None,
            reply_to: None,
            body: "hello".to_string(),
        }
    }

    fn reply(sender: &str, reply_to: i64) -> NewPost {
        NewPost {
            addressee: None,
            kind: PostKind::Reply,
            reply_to: Some(reply_to),
            body: "more".to_string(),
            ..note(sender, "all")
        }
    }

    fn question(sender: &str, to: &str, reply_to: Option<i64>) -> NewPost {
        NewPost {
            kind: PostKind::Question,
            reply_to,
            body: r#"{"topic":"t","keep_list":false,"title":"?","context":[],"options":[],"recommendation":"r"}"#
                .to_string(),
            ..note(sender, to)
        }
    }

    fn answer(sender: &str, reply_to: i64) -> NewPost {
        NewPost {
            kind: PostKind::Answer,
            body: "A".to_string(),
            ..reply(sender, reply_to)
        }
    }

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    fn board(why: Result<Post, StoreError>, has: &str) {
        assert!(
            matches!(&why, Err(StoreError::Board(text)) if text.contains(has)),
            "{why:?} should say {has:?}"
        );
    }

    fn events(store: &Store, root: i64) -> Vec<String> {
        let topic = store.topic(root).unwrap();
        topic
            .replies
            .iter()
            .filter(|post| post.kind == PostKind::Event)
            .map(|post| format!("{}: {}", post.sender, post.body))
            .collect()
    }

    /// The owner's note to surveyor, which then tags flywheel in.
    fn three(store: &Store, clock: &FakeClock) -> (i64, Post) {
        let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
        clock.advance(Duration::from_millis(1));
        let tagged = store
            .new_post_tagged(&reply("surveyor", root), &names(&["flywheel"]), &[])
            .unwrap();
        (root, tagged)
    }

    #[test]
    fn a_root_starts_with_its_author_and_addressee_and_no_event() {
        let (store, _) = store();
        let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
        assert_eq!(store.members(root).unwrap(), names(&["owner", "surveyor"]));
        assert!(events(&store, root).is_empty());
        let all = store.new_post(&note("surveyor", "all")).unwrap().id;
        assert_eq!(store.members(all).unwrap(), names(&["surveyor"]));
        // A topic for `all` takes a reply from anyone, a lane included, who
        // joins by writing and with no event.
        store.new_post(&reply("lane-t-1", all)).unwrap();
        assert_eq!(
            store.members(all).unwrap(),
            names(&["lane-t-1", "surveyor"])
        );
        assert!(events(&store, all).is_empty());
    }

    #[test]
    fn a_tag_and_a_copy_add_members_are_stored_and_write_an_event() {
        let (store, clock) = store();
        let (root, tagged) = three(&store, &clock);
        assert_eq!(tagged.tags, names(&["flywheel"]));
        assert_eq!(store.post(tagged.id).unwrap().tags, names(&["flywheel"]));
        clock.advance(Duration::from_millis(1));
        let copied = store
            .new_post_tagged(&reply("owner", root), &[], &names(&["switchyard"]))
            .unwrap();
        assert_eq!(store.post(copied.id).unwrap().cc, names(&["switchyard"]));
        assert_eq!(
            store.members(root).unwrap(),
            names(&["owner", "surveyor", "flywheel", "switchyard"])
        );
        assert_eq!(
            events(&store, root),
            [
                "yardd: flywheel added by surveyor",
                "yardd: switchyard added by owner"
            ]
        );
        // Tagging a member again adds no event.
        store
            .new_post_tagged(&reply("owner", root), &names(&["flywheel"]), &[])
            .unwrap();
        assert_eq!(events(&store, root).len(), 2);
    }

    #[test]
    fn a_tag_or_copy_from_a_lane_a_non_member_or_of_an_unknown_name_is_refused_with_the_post() {
        let (store, _) = store();
        let all = store.new_post(&note("surveyor", "all")).unwrap().id;
        let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
        let before = store.topic(root).unwrap().replies.len();
        board(
            store.new_post_tagged(&reply("lane-t-1", all), &names(&["flywheel"]), &[]),
            "only a role or the owner",
        );
        board(
            store.new_post_tagged(&reply("lane-t-1", all), &[], &names(&["flywheel"])),
            "only a role or the owner",
        );
        assert!(matches!(
            store.new_post_tagged(&reply("flywheel", root), &[], &names(&["switchyard"])),
            Err(StoreError::NotAParty { .. })
        ));
        board(
            store.new_post_tagged(&reply("surveyor", root), &names(&["nobody"]), &[]),
            "not a configured role or owner",
        );
        // On a root its author is a member, but the root of no topic takes
        // neither.
        let report = NewPost {
            kind: PostKind::Report,
            ..note("surveyor", "all")
        };
        board(
            store.new_post_tagged(&report, &names(&["flywheel"]), &[]),
            "valid only on a topic root or a reply",
        );
        assert_eq!(store.topic(root).unwrap().replies.len(), before);
        assert_eq!(store.topic(all).unwrap().replies.len(), 0);
        assert_eq!(store.members(root).unwrap(), names(&["owner", "surveyor"]));
        // `@name` in a body does nothing.
        let at = NewPost {
            body: "@flywheel see this".to_string(),
            ..reply("surveyor", root)
        };
        assert!(store.new_post(&at).unwrap().tags.is_empty());
        assert_eq!(store.members(root).unwrap(), names(&["owner", "surveyor"]));
    }

    #[test]
    fn a_roles_tag_of_an_unbudgeted_role_is_refused_and_the_owners_is_not() {
        let (store, _) = store();
        let routing = crate::store::ParkRouting {
            unbudgeted: names(&["flywheel"]),
            ..Default::default()
        };
        let store = store.with_routing(routing);
        let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
        let refused = store.new_post_tagged(&reply("surveyor", root), &names(&["flywheel"]), &[]);
        board(refused, "role flywheel");
        let again = store.new_post_tagged(&reply("surveyor", root), &names(&["flywheel"]), &[]);
        board(again, "max_tokens_per_day");
        // A copy starts nothing, so it is not refused.
        store
            .new_post_tagged(&reply("surveyor", root), &[], &names(&["flywheel"]))
            .unwrap();
        let other = store.new_post(&note("owner", "switchyard")).unwrap().id;
        let owners = store
            .new_post_tagged(&reply("owner", other), &names(&["flywheel"]), &[])
            .unwrap();
        assert_eq!(store.post(owners.id).unwrap().tags, names(&["flywheel"]));
    }

    #[test]
    fn owes_is_a_set_and_an_unanswered_question_is_owed_through_later_replies() {
        let (store, _) = store();
        let asked = store
            .new_post(&question("surveyor", "owner", None))
            .unwrap()
            .id;
        let owes = |store: &Store| store.topic(asked).unwrap().owes;
        assert_eq!(owes(&store).as_deref(), Some("owner"));
        store.new_post(&reply("owner", asked)).unwrap();
        // Ties in join order break by name.
        assert_eq!(owes(&store).as_deref(), Some("owner,surveyor"));
        store.new_post(&reply("owner", asked)).unwrap();
        assert_eq!(owes(&store).as_deref(), Some("owner,surveyor"));
        store.new_post(&reply("surveyor", asked)).unwrap();
        assert_eq!(owes(&store).as_deref(), Some("owner"));
    }

    #[test]
    fn with_three_members_a_reply_goes_to_all_and_a_copy_changes_no_owing() {
        let (store, clock) = store();
        let (root, tagged) = three(&store, &clock);
        // The tag brings in a third member, so the line that carries it goes
        // to `all` and only the tagged role owes (console-api.md ticket 16).
        assert_eq!(tagged.addressee, "all");
        let topic = store.topic(root).unwrap();
        // The tagged reply goes to `all`; only the tagged role owes.
        assert_eq!(topic.owes.as_deref(), Some("flywheel"));
        let from_flywheel = store
            .new_post_tagged(&reply("flywheel", root), &names(&["owner"]), &[])
            .unwrap();
        assert_eq!(from_flywheel.addressee, "all");
        assert_eq!(store.topic(root).unwrap().owes.as_deref(), Some("owner"));
        store
            .new_post_tagged(&reply("surveyor", root), &[], &names(&["switchyard"]))
            .unwrap();
        assert_eq!(store.topic(root).unwrap().owes.as_deref(), Some("owner"));
        store.new_post(&reply("owner", root)).unwrap();
        // A reply to `all` in a topic of three or more makes no one owe.
        assert_eq!(store.topic(root).unwrap().owes, None);
        assert!(store.topic(root).unwrap().open);
    }

    #[test]
    fn a_copy_in_a_two_member_thread_does_not_make_the_reply_go_to_all_and_a_tag_does() {
        let (store, clock) = store();
        let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
        clock.advance(Duration::from_millis(1));
        // A copy joins flywheel but is not a name the reply is addressed to:
        // the reply stays addressed to the owner, and nobody owes.
        let copied = store
            .new_post_tagged(&reply("surveyor", root), &[], &names(&["flywheel"]))
            .unwrap();
        assert_eq!(copied.addressee, "owner");
        let topic = store.topic(root).unwrap();
        assert_eq!(topic.owes, None);
        assert!(
            store
                .members(root)
                .unwrap()
                .contains(&"flywheel".to_string())
        );

        // The same reply with a tag instead goes to all, and the tagged role owes.
        let other = store.new_post(&note("owner", "surveyor")).unwrap().id;
        clock.advance(Duration::from_millis(1));
        let tagged = store
            .new_post_tagged(&reply("surveyor", other), &names(&["flywheel"]), &[])
            .unwrap();
        assert_eq!(tagged.addressee, "all");
        let topic = store.topic(other).unwrap();
        assert_eq!(topic.owes.as_deref(), Some("flywheel"));
    }

    #[test]
    fn a_question_inside_a_topic_is_answered_without_closing_it() {
        let (store, clock) = store();
        let (root, _) = three(&store, &clock);
        let asked = store
            .new_post(&question("surveyor", "flywheel", Some(root)))
            .unwrap();
        assert_eq!(asked.topic, Some(root));
        assert!(store.topic(root).unwrap().owed_by("flywheel"));
        // Its addressee or the owner answers it.
        assert!(matches!(
            store.new_post(&answer("surveyor", asked.id)),
            Err(StoreError::Board(_))
        ));
        let answered = store.new_post(&answer("flywheel", asked.id)).unwrap();
        // Addressed to the question's author, who then owes.
        assert_eq!(answered.addressee, "surveyor");
        let topic = store.topic(root).unwrap();
        assert!(topic.open);
        assert!(topic.owed_by("surveyor") && !topic.owed_by("flywheel"));
        board(
            store.new_post(&answer("owner", asked.id)),
            "answered already",
        );
        // A question to a role that is no member brings it in, with an event.
        store
            .new_post(&question("owner", "switchyard", Some(root)))
            .unwrap();
        assert!(
            store
                .members(root)
                .unwrap()
                .contains(&"switchyard".to_string())
        );
        assert_eq!(
            events(&store, root).last().unwrap(),
            "yardd: switchyard added by owner"
        );
        board(
            store.new_post(&question("surveyor", "all", Some(root))),
            "names a role or owner",
        );
        // A root question's answer still closes its topic.
        let root_question = store
            .new_post(&question("surveyor", "owner", None))
            .unwrap();
        store.new_post(&answer("owner", root_question.id)).unwrap();
        assert!(!store.topic(root_question.id).unwrap().open);
    }

    #[test]
    fn the_owner_joins_any_topic_by_replying_and_a_role_may_not() {
        let (store, clock) = store();
        let between = store.new_post(&note("flywheel", "surveyor")).unwrap().id;
        assert!(matches!(
            store.new_post(&reply("switchyard", between)),
            Err(StoreError::NotAParty { .. })
        ));
        // The owner's first reply may tag, and writes no event of its own.
        clock.advance(Duration::from_millis(1));
        store
            .new_post_tagged(&reply("owner", between), &names(&["switchyard"]), &[])
            .unwrap();
        assert_eq!(
            store.members(between).unwrap(),
            names(&["flywheel", "surveyor", "owner", "switchyard"])
        );
        assert_eq!(
            events(&store, between),
            ["yardd: switchyard added by owner"]
        );
    }

    #[test]
    fn closing_follows_the_table() {
        let (store, _) = store();
        // The owner started it: a role not in it may not close it, and its
        // recipient not while it owes a reply.
        let owners = store.new_post(&note("owner", "surveyor")).unwrap().id;
        assert!(matches!(
            store.close_topic(owners, "flywheel", None),
            Err(StoreError::MayNotClose { .. })
        ));
        board(
            store.close_topic(owners, "surveyor", None),
            "you owe a reply in it",
        );
        store.close_topic(owners, "owner", None).unwrap();
        // Two names: the author or the recipient.
        let two = store.new_post(&note("flywheel", "surveyor")).unwrap().id;
        store.new_post(&reply("surveyor", two)).unwrap();
        store.close_topic(two, "surveyor", None).unwrap();
        // Three or more: the author, or the owner, or a member owing nothing.
        let many = store.new_post(&note("flywheel", "surveyor")).unwrap().id;
        store
            .new_post_tagged(&reply("flywheel", many), &names(&["switchyard"]), &[])
            .unwrap();
        board(
            store.close_topic(many, "surveyor", None),
            "you owe a reply in it",
        );
        assert!(matches!(
            store.close_topic(many, "reviewer", None),
            Err(StoreError::MayNotClose { .. })
        ));
        store.close_topic(many, "flywheel", None).unwrap();
        let other = store.new_post(&note("flywheel", "surveyor")).unwrap().id;
        store.close_topic(other, "owner", None).unwrap();
    }

    #[test]
    fn a_member_role_finishes_a_thread_the_owner_started_once_nothing_is_owed() {
        let (store, _) = store();
        // It owes a reply: refused.
        let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
        board(
            store.close_topic(root, "surveyor", None),
            "you owe a reply in it",
        );
        // It replied, but its question to the owner is open: refused.
        store.new_post(&reply("surveyor", root)).unwrap();
        let asked = store
            .new_post(&question("surveyor", "owner", Some(root)))
            .unwrap()
            .id;
        board(
            store.close_topic(root, "surveyor", None),
            "a question to the owner is open",
        );
        // Answered, it owes a word back; once it writes, it owes nothing
        // and the close is taken, with the event.
        store.new_post(&answer("owner", asked)).unwrap();
        board(
            store.close_topic(root, "surveyor", None),
            "you owe a reply in it",
        );
        store.new_post(&reply("surveyor", root)).unwrap();
        assert!(!store.topic(root).unwrap().owed_by("surveyor"));
        let closed = store.close_topic(root, "surveyor", None).unwrap();
        let topic = store.topic(root).unwrap();
        assert!(!topic.open);
        let last = topic.replies.last().unwrap();
        assert_eq!(last.kind, PostKind::Event);
        assert_eq!(last.reply_to, Some(closed.id));
        assert_eq!(last.body, "Surveyor marked this thread done");
        // The event is no reopen: the owner may still reopen it.
        store.reopen_topic(root, "owner", None).unwrap();
        assert!(store.topic(root).unwrap().open);
    }

    #[test]
    fn a_member_role_may_not_finish_a_thread_whose_ticket_is_open() {
        let (store, _) = store();
        let ticket = crate::store::testing::ticket(&store, "Widget", &[]).id;
        let root = store
            .new_post(&NewPost {
                ticket: Some(ticket),
                ..note("owner", "surveyor")
            })
            .unwrap()
            .id;
        store.new_post(&reply("surveyor", root)).unwrap();
        assert_eq!(store.topic(root).unwrap().owes, None);
        board(
            store.close_topic(root, "surveyor", None),
            &format!("{ticket} is not merged or closed"),
        );
        assert!(store.topic(root).unwrap().open);
        store.close_ticket(ticket).unwrap();
        store.close_topic(root, "surveyor", None).unwrap();
        assert_eq!(
            events(&store, root).last().map(String::as_str),
            Some("yardd: Surveyor marked this thread done")
        );
    }

    #[test]
    fn a_role_started_thread_closes_by_the_same_conditions() {
        let (store, _) = store();
        // Flywheel started it, to surveyor; surveyor owes a reply.
        let root = store.new_post(&note("flywheel", "surveyor")).unwrap().id;
        board(
            store.close_topic(root, "surveyor", None),
            "you owe a reply in it",
        );
        store.new_post(&reply("surveyor", root)).unwrap();
        // The author owes the reply now.
        board(
            store.close_topic(root, "flywheel", None),
            "you owe a reply in it",
        );
        store.new_post(&reply("flywheel", root)).unwrap();
        store.new_post(&reply("surveyor", root)).unwrap();
        store.new_post(&reply("flywheel", root)).unwrap();
        store.close_topic(root, "flywheel", None).unwrap();
        assert_eq!(
            events(&store, root).last().map(String::as_str),
            Some("yardd: Flywheel marked this thread done")
        );
    }

    #[test]
    fn a_role_that_is_not_a_member_may_not_finish_the_owners_thread() {
        let (store, _) = store();
        let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
        store.new_post(&reply("surveyor", root)).unwrap();
        assert!(matches!(
            store.close_topic(root, "flywheel", None),
            Err(StoreError::MayNotClose { name, topic }) if name == "flywheel" && topic == root
        ));
        assert!(store.topic(root).unwrap().open);
    }

    #[test]
    fn an_idle_owner_topic_is_closed_by_yardd_unless_a_question_is_open() {
        let (store, clock) = store();
        let idle = store.new_post(&note("owner", "surveyor")).unwrap().id;
        let roles = store.new_post(&note("surveyor", "flywheel")).unwrap().id;
        let asking = store.new_post(&note("owner", "surveyor")).unwrap().id;
        store
            .new_post(&question("owner", "surveyor", Some(asking)))
            .unwrap();
        clock.advance(Duration::from_secs(13 * 24 * 3600));
        assert!(store.idle_close(14).unwrap().is_empty());
        // An event does not reset the clock.
        store
            .new_post_tagged(&reply("owner", idle), &[], &names(&["flywheel"]))
            .unwrap();
        clock.advance(Duration::from_secs(15 * 24 * 3600));
        store
            .new_post_tagged(&reply("owner", roles), &[], &[])
            .unwrap();
        let fresh = store.new_post(&note("owner", "flywheel")).unwrap().id;
        let closed = store.idle_close(14).unwrap();
        assert_eq!(closed.len(), 1);
        assert_eq!(
            (closed[0].sender.as_str(), closed[0].topic),
            ("yardd", Some(idle))
        );
        for open in [roles, asking, fresh] {
            assert!(store.topic(open).unwrap().open, "{open}");
        }
    }

    #[test]
    fn the_idle_sweep_closes_nothing_at_zero_days() {
        let (store, clock) = store();
        let idle = store.new_post(&note("owner", "surveyor")).unwrap().id;
        clock.advance(Duration::from_secs(400 * 24 * 3600));
        assert!(store.idle_close(0).unwrap().is_empty());
        assert!(store.topic(idle).unwrap().open);
        assert_eq!(store.idle_close(14).unwrap().len(), 1, "on when set");
    }

    #[test]
    fn a_reopen_written_as_unarchived_still_reopens() {
        let (store, _) = store();
        let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
        let close = store.close_topic(root, "owner", None).unwrap();
        let topic = store.topic(root).unwrap();
        store
            .topic_event(&topic.root, Some(close.id), OWNER_UNARCHIVED.to_string())
            .unwrap();
        assert!(store.topic(root).unwrap().open);
    }

    #[test]
    fn the_migration_rewrites_a_stored_unarchived_event() {
        let (store, _) = store();
        let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
        let close = store.close_topic(root, "owner", None).unwrap();
        let topic = store.topic(root).unwrap();
        let old = store
            .topic_event(&topic.root, Some(close.id), OWNER_UNARCHIVED.to_string())
            .unwrap();
        let (_, sql) = super::super::MIGRATIONS
            .iter()
            .find(|(name, _)| name.ends_with("_owner_reopened"))
            .unwrap();
        store.conn.execute_batch(sql).unwrap();
        let (body, headline): (String, String) = store
            .conn
            .query_row(
                "SELECT body, headline FROM posts WHERE id = ?1",
                [old.id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(body, OWNER_REOPENED);
        assert_eq!(headline, OWNER_REOPENED);
        assert!(store.topic(root).unwrap().open, "still a reopen");
    }

    #[test]
    fn a_reopen_opens_the_topic_keeps_its_posts_and_adds_nothing_owed() {
        let (store, _) = store();
        let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
        store
            .new_post_tagged(&reply("owner", root), &names(&["flywheel"]), &[])
            .unwrap();
        store.set_muted(root, "owner", true).unwrap();
        let close = store.close_topic(root, "owner", None).unwrap();
        let event = store.reopen_topic(root, "owner", None).unwrap();
        assert_eq!(event.body, "The owner reopened this thread");
        assert_eq!(
            (event.kind, event.sender.as_str(), event.reply_to),
            (PostKind::Event, "yardd", Some(close.id))
        );
        // It starts no role.
        assert!(store.post_activations(&event).is_empty());
        let topic = store.topic(root).unwrap();
        assert!(topic.open);
        // The note to surveyor and the tag of flywheel were settled by the
        // close: nobody owes.
        assert_eq!(topic.owes, None);
        assert_eq!(
            topic
                .replies
                .iter()
                .map(|post| post.kind)
                .collect::<Vec<_>>(),
            [
                PostKind::Reply,
                PostKind::Event,
                PostKind::Closed,
                PostKind::Event
            ]
        );
        assert_eq!(
            store.members(root).unwrap(),
            names(&["flywheel", "owner", "surveyor"])
        );
        assert!(store.muted(root, "owner").unwrap());
        assert!(
            store
                .open_topics("surveyor")
                .unwrap()
                .iter()
                .any(|t| t.root.id == root)
        );
        assert!(store.closed_topics("surveyor").unwrap().is_empty());
        // A post after the reopen is folded as usual.
        store
            .new_post_tagged(&reply("owner", root), &names(&["switchyard"]), &[])
            .unwrap();
        assert_eq!(
            store.topic(root).unwrap().owes.as_deref(),
            Some("switchyard")
        );
        // It closes again, and the newest close is what a reopen answers.
        let again = store.close_topic(root, "owner", None).unwrap();
        assert!(!store.topic(root).unwrap().open);
        let event = store.reopen_topic(root, "owner", None).unwrap();
        assert_eq!(event.reply_to, Some(again.id));
        assert!(store.topic(root).unwrap().open);
    }

    #[test]
    fn a_question_open_at_the_close_is_owed_again_and_an_answered_one_is_not() {
        let (store, _) = store();
        let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
        let answered = store
            .new_post(&question("owner", "surveyor", Some(root)))
            .unwrap()
            .id;
        store.new_post(&answer("surveyor", answered)).unwrap();
        store
            .new_post(&question("surveyor", "owner", Some(root)))
            .unwrap();
        store.close_topic(root, "owner", None).unwrap();
        store.reopen_topic(root, "owner", None).unwrap();
        assert_eq!(store.topic(root).unwrap().owes.as_deref(), Some("owner"));
        // A root question closed unanswered is owed again too.
        let asked = store
            .new_post(&question("surveyor", "owner", None))
            .unwrap()
            .id;
        store.close_topic(asked, "owner", None).unwrap();
        store.reopen_topic(asked, "owner", None).unwrap();
        assert_eq!(store.topic(asked).unwrap().owes.as_deref(), Some("owner"));
        // A root question answered stays answered: the topic opens and
        // nobody owes.
        let done = store
            .new_post(&question("surveyor", "owner", None))
            .unwrap()
            .id;
        store.new_post(&answer("owner", done)).unwrap();
        store.reopen_topic(done, "owner", None).unwrap();
        let topic = store.topic(done).unwrap();
        assert!(topic.open);
        assert_eq!(topic.owes, None);
    }

    #[test]
    fn reopening_an_open_topic_or_as_a_non_member_or_without_why_is_refused() {
        let (store, _) = store();
        let root = store.new_post(&note("flywheel", "surveyor")).unwrap().id;
        assert!(matches!(
            store.reopen_topic(root, "owner", None),
            Err(StoreError::TopicOpen(id)) if id == root
        ));
        store.close_topic(root, "flywheel", None).unwrap();
        assert!(matches!(
            store.reopen_topic(root, "switchyard", Some("why")),
            Err(StoreError::NotAParty { .. })
        ));
        for why in [None, Some(""), Some("  ")] {
            assert!(matches!(
                store.reopen_topic(root, "surveyor", why),
                Err(StoreError::BlankWhy)
            ));
        }
        board(
            store.reopen_topic(root, "stranger", Some("why")),
            "only a configured role or the owner",
        );
        assert!(!store.topic(root).unwrap().open);
        let event = store
            .reopen_topic(root, "surveyor", Some("the fix did not hold"))
            .unwrap();
        assert_eq!(
            event.body,
            "Surveyor reopened this thread: the fix did not hold"
        );
        assert!(store.topic(root).unwrap().open);
    }

    #[test]
    fn a_member_added_to_an_answer_is_not_a_reopen() {
        let (store, _) = store();
        // A root question answered with a copy to a new member: the topic is
        // closed, and stays closed for lists, writes and the sweep.
        let root = store
            .new_post(&question("flywheel", "surveyor", None))
            .unwrap()
            .id;
        store
            .new_post_tagged(&answer("surveyor", root), &[], &names(&["switchyard"]))
            .unwrap();
        assert_eq!(
            store.members(root).unwrap(),
            names(&["flywheel", "surveyor", "switchyard"])
        );
        assert!(!store.topic(root).unwrap().open);
        assert!(matches!(
            store.refuse_closed(root),
            Err(StoreError::TopicClosed(_))
        ));
        assert!(store.open_topics("surveyor").unwrap().is_empty());
        // A tag added to the answer to an inner question does not clear an
        // earlier obligation in an open thread.
        let note = store.new_post(&note("owner", "surveyor")).unwrap().id;
        store
            .new_post_tagged(&reply("owner", note), &names(&["flywheel"]), &[])
            .unwrap();
        let inner = store
            .new_post(&question("surveyor", "owner", Some(note)))
            .unwrap()
            .id;
        store
            .new_post_tagged(&answer("owner", inner), &[], &names(&["switchyard"]))
            .unwrap();
        let topic = store.topic(note).unwrap();
        assert!(topic.open);
        assert!(topic.owed_by("flywheel"), "{:?}", topic.owes);
    }

    #[test]
    fn an_answered_root_question_takes_no_second_answer_after_a_reopen() {
        let (store, _) = store();
        let root = store
            .new_post(&question("flywheel", "surveyor", None))
            .unwrap()
            .id;
        let first = store.new_post(&answer("surveyor", root)).unwrap();
        store.reopen_topic(root, "owner", None).unwrap();
        let error = store.new_post(&answer("surveyor", root)).unwrap_err();
        assert!(error.to_string().contains("answered already"), "{error}");
        let topic = store.topic(root).unwrap();
        assert!(topic.open);
        assert_eq!(topic.owes, None);
        assert_eq!(
            topic
                .replies
                .iter()
                .filter(|post| post.kind == PostKind::Answer)
                .map(|post| post.id)
                .collect::<Vec<_>>(),
            [first.id]
        );
    }

    #[test]
    fn a_question_to_all_open_at_the_close_is_owed_again() {
        let (store, _) = store();
        let root = store.new_post(&question("owner", "all", None)).unwrap().id;
        assert_eq!(store.topic(root).unwrap().owes.as_deref(), Some("all"));
        store.close_topic(root, "owner", None).unwrap();
        store.reopen_topic(root, "owner", None).unwrap();
        assert_eq!(store.topic(root).unwrap().owes.as_deref(), Some("all"));
        // A note to all is a hand-off the close settled.
        let note = store.new_post(&note("owner", "all")).unwrap().id;
        store.close_topic(note, "owner", None).unwrap();
        store.reopen_topic(note, "owner", None).unwrap();
        assert_eq!(store.topic(note).unwrap().owes, None);
    }

    #[test]
    fn a_reopen_restarts_the_idle_clock() {
        let (store, clock) = store();
        let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
        clock.advance(Duration::from_secs(15 * 24 * 3600));
        assert_eq!(store.idle_close(14).unwrap().len(), 1);
        clock.advance(Duration::from_secs(30 * 24 * 3600));
        store.reopen_topic(root, "owner", None).unwrap();
        assert!(store.idle_close(14).unwrap().is_empty());
        assert!(store.topic(root).unwrap().open);
        clock.advance(Duration::from_secs(13 * 24 * 3600));
        assert!(store.idle_close(14).unwrap().is_empty());
        clock.advance(Duration::from_secs(2 * 24 * 3600));
        assert_eq!(store.idle_close(14).unwrap().len(), 1);
    }

    #[test]
    fn an_alert_to_the_owner_is_a_root_and_an_event_is_refused_from_everyone() {
        let (store, _) = store();
        let alert = |to: &str| NewPost {
            kind: PostKind::Alert,
            ..note("flywheel", to)
        };
        let root = store.new_post(&alert("owner")).unwrap().id;
        assert_eq!(
            store.new_post(&reply("owner", root)).unwrap().topic,
            Some(root)
        );
        let to_all = store.new_post(&alert("all")).unwrap().id;
        assert!(matches!(
            store.new_post(&reply("owner", to_all)),
            Err(StoreError::NotInTopic(_))
        ));
        for sender in ["owner", "yardd", "surveyor", "lane-t-1"] {
            let event = NewPost {
                kind: PostKind::Event,
                ..reply(sender, root)
            };
            board(store.new_post(&event), "only yardd");
        }
    }

    #[test]
    fn a_green_main_closes_its_red_main_thread() {
        let (store, _) = store();
        let seeded = NewPost {
            kind: PostKind::Alert,
            body: format!(
                "{}\nSince the last push.",
                red_main_title("example/widgets")
            ),
            ..note("yardd", "owner")
        };
        let root = store.new_post(&seeded).unwrap().id;
        let other = NewPost {
            body: red_main_title("example/other"),
            ..seeded.clone()
        };
        let other = store.new_post(&other).unwrap().id;
        let closed = store.close_red_main("example/widgets", 2).unwrap().unwrap();
        assert_eq!(closed.topic, Some(root));
        let topic = store.topic(root).unwrap();
        assert!(!topic.open);
        assert_eq!(
            topic.replies[0].body,
            "Main is green again; 2 merges were held"
        );
        assert!(
            store
                .close_red_main("example/widgets", 0)
                .unwrap()
                .is_none()
        );
        assert!(store.topic(other).unwrap().open);
    }

    #[test]
    fn the_migration_fills_members_for_every_existing_topic() {
        let store = Store {
            conn: rusqlite::Connection::open_in_memory().unwrap(),
            instance: crate::store::next_instance(),
            clock: std::sync::Arc::new(FakeClock::new(Timestamp(1_000))),
            ending: Default::default(),
            runner_up: std::cell::Cell::new(true),
            keep_hosts: std::cell::Cell::new(false),
            routing: Default::default(),
            hints: Default::default(),
            redactor: None,
            held: None,
            only_marked: Default::default(),
            branch_heads: None,
            tools_repo: None,
            last_settings: Default::default(),
            activation: None,
            caller: None,
            caller_job: None,
            once_days: 7,
        };
        let all = super::super::MIGRATIONS;
        let upto = all
            .iter()
            .position(|(name, _)| *name == "202612031900_topic_members")
            .unwrap();
        store.migrate_with(&all[..upto]).unwrap();
        store
            .conn
            .execute_batch(
                "INSERT INTO posts (at, sender, addressee, kind, reply_to, body, topic) VALUES
                   (1, 'surveyor', 'owner', 'question', NULL, 'q', NULL),
                   (2, 'owner', 'all', 'note', NULL, 'to all', NULL),
                   (3, 'lane-t-1', 'owner', 'reply', 2, 'me', 2),
                   (4, 'flywheel', 'owner', 'alert', NULL, 'old alert', NULL);",
            )
            .unwrap();
        store.migrate().unwrap();
        // Members who joined together are in name order.
        assert_eq!(store.members(1).unwrap(), names(&["owner", "surveyor"]));
        assert_eq!(store.members(2).unwrap(), names(&["owner", "lane-t-1"]));
        // An alert from before is no topic.
        assert!(store.members(4).unwrap().is_empty());
        assert!(matches!(store.topic(4), Err(StoreError::NotInTopic(4))));
        // The lane's reply only addresses the owner, which owes nothing for it.
        assert_eq!(store.topic(2).unwrap().owes, None);
    }

    #[test]
    fn the_topic_members_migration_keeps_a_decision_that_names_a_topic() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        let store = Store {
            conn,
            instance: crate::store::next_instance(),
            clock: std::sync::Arc::new(FakeClock::new(Timestamp(1_000))),
            ending: Default::default(),
            runner_up: std::cell::Cell::new(true),
            keep_hosts: std::cell::Cell::new(false),
            routing: Default::default(),
            hints: Default::default(),
            redactor: None,
            held: None,
            only_marked: Default::default(),
            branch_heads: None,
            tools_repo: None,
            last_settings: Default::default(),
            activation: None,
            caller: None,
            caller_job: None,
            once_days: 7,
        };
        let all = super::super::MIGRATIONS;
        let upto = all
            .iter()
            .position(|(name, _)| *name == "202612031900_topic_members")
            .unwrap();
        store.migrate_with(&all[..upto]).unwrap();
        store
            .conn
            .execute_batch(
                "INSERT INTO posts (at, sender, addressee, kind, body) VALUES
                   (1, 'surveyor', 'owner', 'question', 'which?');
                 INSERT INTO decisions (ticket_id, topic, n, kind, text, at, recorded_by, said_at)
                   VALUES (NULL, 1, 1, 'owner_session', 'this one', 2, 'surveyor', 2);",
            )
            .unwrap();
        store.migrate().unwrap();
        let kept: (i64, i64, String) = store
            .conn
            .query_row("SELECT topic, n, text FROM decisions", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap();
        assert_eq!(kept, (1, 1, "this one".to_string()));
        let violations: i64 = store
            .conn
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(violations, 0);
    }

    #[test]
    fn a_root_answer_closes_only_for_one_who_may_close() {
        let (store, _) = store();
        // A role may not answer, and so close, a question the owner started.
        let owners = store
            .new_post(&question("owner", "surveyor", None))
            .unwrap();
        assert!(matches!(
            store.new_post(&answer("surveyor", owners.id)),
            Err(StoreError::MayNotClose { .. })
        ));
        assert!(store.topic(owners.id).unwrap().open);
        store.new_post(&answer("owner", owners.id)).unwrap();
        assert!(!store.topic(owners.id).unwrap().open);
        // In a topic of three, only the root's author or the owner may.
        let asked = store
            .new_post(&question("flywheel", "surveyor", None))
            .unwrap();
        store
            .new_post_tagged(&reply("flywheel", asked.id), &[], &names(&["switchyard"]))
            .unwrap();
        for who in ["switchyard", "surveyor"] {
            assert!(
                matches!(
                    store.new_post(&answer(who, asked.id)),
                    Err(StoreError::MayNotClose { .. })
                ),
                "{who}"
            );
        }
        assert!(store.topic(asked.id).unwrap().open);
        store.new_post(&answer("owner", asked.id)).unwrap();
        assert!(!store.topic(asked.id).unwrap().open);
        // In a topic of two, the recipient still answers and closes.
        let two = store
            .new_post(&question("flywheel", "surveyor", None))
            .unwrap();
        store.new_post(&answer("surveyor", two.id)).unwrap();
        assert!(!store.topic(two.id).unwrap().open);
    }

    #[test]
    fn idle_close_rechecks_inactivity_under_the_write_lock() {
        let (store, clock) = store();
        let id = store.new_post(&note("owner", "surveyor")).unwrap().id;
        clock.advance(Duration::from_secs(15 * 24 * 3600));
        assert_eq!(store.idle_candidates(14, None).unwrap(), [id]);
        // A reply lands after the candidate was chosen.
        store.new_post(&reply("owner", id)).unwrap();
        assert!(store.close_if_idle(id, 14).unwrap().is_none());
        assert!(store.topic(id).unwrap().open);
        assert!(store.idle_close(14).unwrap().is_empty());
    }

    #[test]
    fn an_all_topic_lists_its_writers_not_the_names_copied_in() {
        let (store, clock) = store();
        let root = store
            .new_post_tagged(&note("surveyor", "all"), &[], &names(&["owner"]))
            .unwrap()
            .id;
        let topic = store.topic(root).unwrap();
        assert_eq!(topic.others("surveyor"), "all");
        assert_eq!(topic.others("owner"), "all");
        clock.advance(Duration::from_millis(1));
        store.new_post(&reply("lane-t-1", root)).unwrap();
        assert_eq!(store.topic(root).unwrap().others("surveyor"), "lane-t-1");
        clock.advance(Duration::from_millis(1));
        store.new_post(&reply("owner", root)).unwrap();
        assert_eq!(
            store.topic(root).unwrap().others("surveyor"),
            "owner,lane-t-1"
        );
    }

    #[test]
    fn a_question_is_not_run_through_tag_admission() {
        let (store, clock) = store();
        // A lane in a topic for `all` asks a role that is a member.
        let all = store.new_post(&note("surveyor", "all")).unwrap().id;
        store.new_post(&reply("lane-t-1", all)).unwrap();
        let asked = store
            .new_post(&question("lane-t-1", "surveyor", Some(all)))
            .unwrap();
        assert_eq!(asked.topic, Some(all));
        // A name that is no role or owner is still refused.
        board(
            store.new_post(&question("lane-t-1", "lane-t-1", Some(all))),
            "not a configured role",
        );
        // A role asks an activating role with no budget who is a member.
        let routing = crate::store::ParkRouting {
            unbudgeted: names(&["flywheel"]),
            ..Default::default()
        };
        let store = store.with_routing(routing);
        let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
        clock.advance(Duration::from_millis(1));
        store
            .new_post_tagged(&reply("owner", root), &[], &names(&["flywheel"]))
            .unwrap();
        store
            .new_post(&question("surveyor", "flywheel", Some(root)))
            .unwrap();
        // The same role who is no member is stored too: a question is no
        // tag, and the post starts no activation (ticket 21).
        let other = store.new_post(&note("owner", "surveyor")).unwrap().id;
        store
            .new_post(&question("surveyor", "flywheel", Some(other)))
            .unwrap();
        // A tag of it stays refused.
        board(
            store.new_post_tagged(&reply("surveyor", other), &names(&["flywheel"]), &[]),
            "max_tokens_per_day",
        );
    }

    /// The ids `read_posts` gives `name`, as `yard read --for` and
    /// `yard wait --for` read them, recording the pick-ups those commands do.
    fn read_for(store: &Store, name: &str) -> Vec<i64> {
        let ids: Vec<i64> = store
            .read_posts(&PostFilter {
                addressee: name,
                after: 0,
                kind: None,
                open_questions: false,
            })
            .unwrap()
            .iter()
            .map(|post| post.id)
            .collect();
        store.pick_up_for(name, &ids).unwrap();
        ids
    }

    fn picked_up(store: &Store, name: &str) -> Vec<i64> {
        store
            .pickups_by(name)
            .unwrap()
            .into_iter()
            .map(|(post, _)| post)
            .collect()
    }

    #[test]
    fn a_reply_to_all_in_a_topic_reaches_only_its_members() {
        let (store, clock) = store();
        // owner, surveyor and flywheel: the tagging reply goes to `all`.
        let (root, tagged) = three(&store, &clock);
        assert_eq!(tagged.addressee, "all");
        clock.advance(Duration::from_millis(1));
        let later = store.new_post(&reply("flywheel", root)).unwrap();
        assert_eq!(later.addressee, "all");
        // switchyard is no member: neither reply reaches it, nor any event,
        // and nothing is picked up for it.
        assert!(read_for(&store, "switchyard").is_empty());
        assert!(picked_up(&store, "switchyard").is_empty());
        // Each member gets both.
        for member in ["owner", "surveyor", "flywheel"] {
            let ids = read_for(&store, member);
            assert!(ids.contains(&tagged.id), "{member}: {ids:?}");
            assert!(ids.contains(&later.id), "{member}: {ids:?}");
        }
        // A pick-up is a role's, of a post it did not write.
        assert!(picked_up(&store, "surveyor").contains(&later.id));
        assert!(picked_up(&store, "flywheel").contains(&tagged.id));
        // `--for all` is unchanged: it lists every post to `all`.
        let all = read_for(&store, "all");
        assert!(all.contains(&tagged.id) && all.contains(&later.id));
        // A reply that tags switchyard reaches it from then on.
        clock.advance(Duration::from_millis(1));
        let tagging = store
            .new_post_tagged(&reply("owner", root), &names(&["switchyard"]), &[])
            .unwrap();
        assert_eq!(tagging.addressee, "all");
        let ids = read_for(&store, "switchyard");
        assert!(ids.contains(&tagging.id), "{ids:?}");
        // switchyard is a role that picks up: its earlier none was the filter.
        assert!(picked_up(&store, "switchyard").contains(&tagging.id));
    }

    #[test]
    fn a_tagged_or_copied_name_gets_the_post_to_all_that_names_it() {
        let (store, clock) = store();
        let (root, _) = three(&store, &clock);
        clock.advance(Duration::from_millis(1));
        let copied = store
            .new_post_tagged(&reply("owner", root), &[], &names(&["switchyard"]))
            .unwrap();
        assert_eq!(copied.addressee, "all");
        assert!(read_for(&store, "switchyard").contains(&copied.id));
        // Even were it no member, the post that tags it is for it.
        store
            .conn
            .execute(
                "DELETE FROM topic_members WHERE topic = ?1 AND name = 'switchyard'",
                [root],
            )
            .unwrap();
        assert_eq!(read_for(&store, "switchyard"), vec![copied.id]);
    }

    #[test]
    fn a_tagged_non_member_gets_the_post_independently_of_membership_and_cc() {
        let (store, clock) = store();
        let (root, _) = three(&store, &clock);
        clock.advance(Duration::from_millis(1));
        let tagged = store
            .new_post_tagged(&reply("owner", root), &names(&["switchyard"]), &[])
            .unwrap();
        assert_eq!(tagged.addressee, "all");
        store
            .conn
            .execute(
                "DELETE FROM topic_members WHERE topic = ?1 AND name = 'switchyard'",
                [root],
            )
            .unwrap();
        assert_eq!(read_for(&store, "switchyard"), vec![tagged.id]);
        assert_eq!(picked_up(&store, "switchyard"), vec![tagged.id]);
    }

    #[test]
    fn a_root_to_all_reaches_every_role() {
        let (store, _) = store();
        let root = store.new_post(&note("surveyor", "all")).unwrap();
        for role in ["owner", "flywheel", "switchyard", "lane-t-1"] {
            assert_eq!(read_for(&store, role), vec![root.id], "{role}");
        }
    }

    #[test]
    fn a_post_to_all_in_no_topic_reaches_every_role() {
        let (store, _) = store();
        let report = store
            .new_post(&NewPost {
                kind: PostKind::Report,
                ..note("surveyor", "all")
            })
            .unwrap();
        assert_eq!(report.topic, None);
        let due = store
            .insert_post(Post {
                id: 0,
                at: store.now(),
                sender: "yardd".to_string(),
                addressee: "all".to_string(),
                kind: PostKind::Due,
                ticket: None,
                reply_to: None,
                body: "C-1: look\ntrigger: t".to_string(),
                topic: None,
                tags: Vec::new(),
                cc: Vec::new(),
                decision: None,
                headline: None,
                quiet: false,
                detail: None,
                card: None,
                card_text: None,
                card_answer: None,
            })
            .unwrap();
        for role in ["flywheel", "switchyard"] {
            assert_eq!(read_for(&store, role), vec![report.id, due.id], "{role}");
        }
    }

    #[test]
    fn a_muted_member_still_gets_a_reply_to_all() {
        let (store, clock) = store();
        let (root, _) = three(&store, &clock);
        store.set_muted(root, "flywheel", true).unwrap();
        store.set_muted(root, "owner", true).unwrap();
        clock.advance(Duration::from_millis(1));
        let later = store.new_post(&reply("surveyor", root)).unwrap();
        assert_eq!(later.addressee, "all");
        for member in ["flywheel", "owner"] {
            assert!(read_for(&store, member).contains(&later.id), "{member}");
        }
    }
}

/// Headlines (console-api.md, Headlines).
#[cfg(test)]
mod headline_tests {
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
}

/// A reply that asks nothing, and which posts start whom (console-api.md,
/// ticket 21).
#[cfg(test)]
mod quiet_tests {
    use std::time::Duration;

    use super::*;
    use crate::store::ParkRouting;
    use crate::store::testing::store;

    fn note(sender: &str, to: &str) -> NewPost {
        NewPost {
            sender: sender.to_string(),
            addressee: Some(to.to_string()),
            kind: PostKind::Note,
            ticket: None,
            reply_to: None,
            body: "hello".to_string(),
        }
    }

    fn reply(sender: &str, reply_to: i64) -> NewPost {
        NewPost {
            addressee: None,
            kind: PostKind::Reply,
            reply_to: Some(reply_to),
            body: "noted".to_string(),
            ..note(sender, "all")
        }
    }

    fn question(sender: &str, to: &str, reply_to: Option<i64>) -> NewPost {
        NewPost {
            kind: PostKind::Question,
            reply_to,
            body: r#"{"topic":"t","keep_list":false,"title":"?","context":[],"options":[],"recommendation":"r"}"#
                .to_string(),
            ..note(sender, to)
        }
    }

    fn quiet(store: &Store, new: &NewPost) -> Result<Post, StoreError> {
        store.write_post(new, &[], &[], None, (None, None), None, true)
    }

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    fn refused(why: Result<Post, StoreError>, has: &str) {
        assert!(
            matches!(&why, Err(StoreError::Board(text)) if text.contains("--quiet") && text.contains(has)),
            "{why:?} should name --quiet and say {has:?}"
        );
    }

    /// surveyor and switchyard start activations; flywheel does too, with
    /// no daily budget.
    fn routing() -> ParkRouting {
        ParkRouting {
            starting: names(&["surveyor", "flywheel", "switchyard"]),
            unbudgeted: names(&["flywheel"]),
            budgeted: names(&["surveyor", "switchyard"]),
            ..Default::default()
        }
    }

    #[test]
    fn a_quiet_reply_goes_to_all_and_changes_no_ones_owing_in_a_topic_of_two_and_of_three() {
        let (store, clock) = store();
        let store = store.with_routing(routing());
        // Two members: surveyor's note leaves switchyard owing; surveyor's
        // quiet line after it leaves that as it was.
        let two = store.new_post(&note("surveyor", "switchyard")).unwrap().id;
        assert_eq!(
            store.topic(two).unwrap().owes.as_deref(),
            Some("switchyard")
        );
        let line = quiet(&store, &reply("surveyor", two)).unwrap();
        assert_eq!((line.addressee.as_str(), line.quiet), ("all", true));
        assert!(store.post(line.id).unwrap().quiet);
        assert_eq!(
            store.topic(two).unwrap().owes.as_deref(),
            Some("switchyard")
        );
        assert_eq!(
            store.members(two).unwrap(),
            names(&["surveyor", "switchyard"])
        );
        assert!(store.post_activations(&line).is_empty());
        // `--to all` is the derived addressee, so it is accepted; another is not.
        let to_all = NewPost {
            addressee: Some("all".into()),
            ..reply("surveyor", two)
        };
        quiet(&store, &to_all).unwrap();
        let to_other = NewPost {
            addressee: Some("switchyard".into()),
            ..reply("surveyor", two)
        };
        assert!(quiet(&store, &to_other).is_err());
        // The one owed writes a quiet line: it clears nothing, so it still
        // owes, and the line makes no one else owe.
        quiet(&store, &reply("switchyard", two)).unwrap();
        assert_eq!(
            store.topic(two).unwrap().owes.as_deref(),
            Some("switchyard")
        );
        // A line that is not quiet clears it.
        store.new_post(&reply("switchyard", two)).unwrap();
        assert_eq!(store.topic(two).unwrap().owes.as_deref(), Some("surveyor"));

        // Three members: the owner's note to surveyor, who tags switchyard.
        let three = store.new_post(&note("owner", "surveyor")).unwrap().id;
        clock.advance(Duration::from_millis(1));
        store
            .new_post_tagged(&reply("surveyor", three), &names(&["switchyard"]), &[])
            .unwrap();
        let before = store.topic(three).unwrap().owes;
        assert_eq!(before.as_deref(), Some("switchyard"));
        let line = quiet(&store, &reply("surveyor", three)).unwrap();
        assert_eq!(line.addressee, "all");
        assert_eq!(store.topic(three).unwrap().owes, before);
        assert!(store.post_activations(&line).is_empty());
    }

    #[test]
    fn quiet_is_refused_off_a_reply_with_a_tag_from_a_lane_or_the_owner_and_naming_the_flag() {
        let (store, _) = store();
        let store = store.with_routing(routing());
        let root = store.new_post(&note("surveyor", "switchyard")).unwrap().id;
        refused(
            store.write_post(
                &reply("surveyor", root),
                &names(&["switchyard"]),
                &[],
                None,
                (None, None),
                None,
                true,
            ),
            "--tag",
        );
        refused(
            quiet(&store, &question("surveyor", "switchyard", None)),
            "question",
        );
        refused(
            quiet(&store, &question("surveyor", "switchyard", Some(root))),
            "question",
        );
        // A root is a note or a question, never a reply.
        refused(quiet(&store, &note("surveyor", "switchyard")), "note");
        let lane_topic = store.new_post(&note("surveyor", "all")).unwrap().id;
        refused(quiet(&store, &reply("lane-7", lane_topic)), "lane");
        refused(quiet(&store, &reply("owner", root)), "owner");
        // Nothing was written by a refusal.
        assert!(store.topic(root).unwrap().replies.is_empty());
        assert!(store.topic(lane_topic).unwrap().replies.is_empty());
    }

    #[test]
    fn quiet_is_refused_on_a_question_and_while_a_question_to_the_writer_is_unanswered() {
        let (store, _) = store();
        let store = store.with_routing(routing());
        // A root question: its addressee may not reply to it quietly.
        let asked = store
            .new_post(&question("surveyor", "switchyard", None))
            .unwrap()
            .id;
        refused(quiet(&store, &reply("switchyard", asked)), "question");
        // A question inside a topic, to someone else: no quiet reply to it.
        let root = store.new_post(&note("surveyor", "switchyard")).unwrap().id;
        let inner = store
            .new_post(&question("switchyard", "owner", Some(root)))
            .unwrap()
            .id;
        refused(quiet(&store, &reply("surveyor", inner)), "question");
        // But a quiet line elsewhere in it is fine for surveyor, who owes no answer.
        quiet(&store, &reply("surveyor", root)).unwrap();
        // A question to surveyor in the topic blocks surveyor's quiet line
        // anywhere in it until it is answered.
        let to_surveyor = store
            .new_post(&question("switchyard", "surveyor", Some(root)))
            .unwrap()
            .id;
        refused(quiet(&store, &reply("surveyor", root)), "unanswered");
        store
            .new_post(&NewPost {
                kind: PostKind::Answer,
                body: "A".into(),
                ..reply("surveyor", to_surveyor)
            })
            .unwrap();
        quiet(&store, &reply("surveyor", root)).unwrap();
    }

    #[test]
    fn quiet_without_a_post_to_reply_to_is_refused_naming_the_flag() {
        let (store, _) = store();
        let store = store.with_routing(routing());
        let bare = NewPost {
            reply_to: None,
            ..reply("surveyor", 1)
        };
        refused(quiet(&store, &bare), "--reply-to");
    }

    #[test]
    fn a_question_in_a_topic_to_a_new_member_with_no_budget_is_stored_and_starts_nothing() {
        let (store, _) = store();
        let store = store.with_routing(routing());
        let root = store.new_post(&note("surveyor", "switchyard")).unwrap().id;
        assert!(
            !store
                .members(root)
                .unwrap()
                .contains(&"flywheel".to_string())
        );
        let asked = store
            .new_post(&question("surveyor", "flywheel", Some(root)))
            .unwrap();
        assert_eq!(
            store.post_activations(&asked),
            [PostActivation::Unbudgeted("flywheel".into())]
        );
        assert!(
            store
                .members(root)
                .unwrap()
                .contains(&"flywheel".to_string())
        );
        // The same question once flywheel is a member behaves the same.
        let again = store
            .new_post(&question("switchyard", "flywheel", Some(root)))
            .unwrap();
        assert_eq!(
            store.post_activations(&again),
            [PostActivation::Unbudgeted("flywheel".into())]
        );
        assert_eq!(store.unstarted().unwrap()[0].count, 2);
    }

    #[test]
    fn trouble_keeps_the_decision_made_when_the_post_was_written() {
        let (store, _) = store();
        // Written while flywheel had a budget: it started, so it never counts.
        let budgeted = ParkRouting {
            unbudgeted: Vec::new(),
            budgeted: names(&["surveyor", "flywheel", "switchyard"]),
            ..routing()
        };
        let store = store.with_routing(budgeted);
        store.new_post(&note("surveyor", "flywheel")).unwrap();
        let store = store.with_routing(routing());
        assert!(store.unstarted().unwrap().is_empty());
        // Written without one: it counts; a budget forgets it, and taking
        // the budget away again does not bring it back.
        store.new_post(&note("surveyor", "flywheel")).unwrap();
        assert_eq!(store.unstarted().unwrap().len(), 1);
        let budgeted = ParkRouting {
            unbudgeted: Vec::new(),
            budgeted: names(&["surveyor", "flywheel", "switchyard"]),
            ..routing()
        };
        let store = store.with_routing(budgeted);
        assert!(store.unstarted().unwrap().is_empty());
        assert!(
            store
                .with_routing(routing())
                .unstarted()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_roles_post_to_a_role_with_no_budget_starts_none_and_the_owners_starts_it() {
        let (store, _) = store();
        let store = store.with_routing(routing());
        let roles = store.new_post(&note("surveyor", "flywheel")).unwrap();
        assert_eq!(
            store.post_activations(&roles),
            [PostActivation::Unbudgeted("flywheel".into())]
        );
        let owners = NewPost {
            body: "the same".into(),
            ..note("owner", "flywheel")
        };
        let owners = store.new_post(&owners).unwrap();
        assert_eq!(
            store.post_activations(&owners),
            [PostActivation::Starts("flywheel".into())]
        );
        // A role with a budget starts; a long session (no table) is never
        // started by yardd; a post to oneself starts nothing.
        let budgeted = store.new_post(&note("surveyor", "switchyard")).unwrap();
        assert_eq!(
            store.post_activations(&budgeted),
            [PostActivation::Starts("switchyard".into())]
        );
        let long = store.new_post(&note("surveyor", "design")).unwrap();
        assert!(store.post_activations(&long).is_empty());
        // The owner's tag starts each tagged role once; a copy starts none.
        let tagged = store
            .new_post_tagged(
                &reply("owner", owners.id),
                &names(&["flywheel", "switchyard"]),
                &names(&["surveyor"]),
            )
            .unwrap();
        assert_eq!(
            store.post_activations(&tagged),
            [
                PostActivation::Starts("flywheel".into()),
                PostActivation::Starts("switchyard".into())
            ]
        );
    }

    #[test]
    fn unstarted_counts_posts_to_a_role_with_no_budget_until_it_writes_in_their_topic() {
        let (store, clock) = store();
        let store = store.with_routing(routing());
        assert!(store.unstarted().unwrap().is_empty());
        let first = store.new_post(&note("surveyor", "flywheel")).unwrap();
        clock.advance(Duration::from_millis(5));
        let second = store.new_post(&note("switchyard", "flywheel")).unwrap();
        // The owner's post started flywheel, so it does not count.
        store.new_post(&note("owner", "flywheel")).unwrap();
        let unstarted = store.unstarted().unwrap();
        assert_eq!(
            unstarted,
            [Unstarted {
                role: "flywheel".into(),
                count: 2,
                since: first.at,
            }]
        );
        // flywheel writes in the first topic: that post stops counting.
        store.new_post(&reply("flywheel", first.id)).unwrap();
        let unstarted = store.unstarted().unwrap();
        assert_eq!((unstarted[0].count, unstarted[0].since), (1, second.at));
        store.new_post(&reply("flywheel", second.id)).unwrap();
        assert!(store.unstarted().unwrap().is_empty());
        // A budget clears it whatever is stored.
        store.new_post(&note("surveyor", "flywheel")).unwrap();
        assert_eq!(store.unstarted().unwrap().len(), 1);
        let budgeted = ParkRouting {
            unbudgeted: Vec::new(),
            budgeted: names(&["surveyor", "flywheel", "switchyard"]),
            ..routing()
        };
        assert!(store.with_routing(budgeted).unstarted().unwrap().is_empty());
    }

    #[test]
    fn a_quiet_reply_with_a_copy_is_refused_so_the_owing_of_all_stays() {
        let (store, _) = store();
        let store = store.with_routing(routing());
        // The author alone in a topic for `all`: `all` owes. A copy would
        // make two more members and take that away.
        let root = store.new_post(&note("surveyor", "all")).unwrap().id;
        assert_eq!(store.topic(root).unwrap().owes.as_deref(), Some("all"));
        refused(
            store.write_post(
                &reply("surveyor", root),
                &[],
                &names(&["switchyard", "flywheel"]),
                None,
                (None, None),
                None,
                true,
            ),
            "--cc",
        );
        assert_eq!(store.topic(root).unwrap().owes.as_deref(), Some("all"));
        assert_eq!(store.members(root).unwrap(), names(&["surveyor"]));
    }

    #[test]
    fn a_role_with_activations_off_keeps_its_unstarted_posts_until_it_gets_a_budget() {
        let (store, _) = store();
        let store = store.with_routing(routing());
        store.new_post(&note("surveyor", "flywheel")).unwrap();
        assert_eq!(store.unstarted().unwrap().len(), 1);
        // flywheel's activations go off: no budget was given, so nothing is
        // forgotten, and it is left out while it does not activate.
        let off = ParkRouting {
            starting: names(&["surveyor", "switchyard"]),
            unbudgeted: Vec::new(),
            ..routing()
        };
        let store = store.with_routing(off);
        assert!(store.unstarted().unwrap().is_empty());
        // Back on with no budget: the post still counts.
        let store = store.with_routing(routing());
        assert_eq!(store.unstarted().unwrap()[0].count, 1);
    }

    #[test]
    fn a_budget_given_while_activations_are_off_forgets_the_history_for_good() {
        let (store, _) = store();
        let store = store.with_routing(routing());
        store.new_post(&note("surveyor", "flywheel")).unwrap();
        assert_eq!(store.unstarted().unwrap().len(), 1);
        // flywheel's activations go off and it gets a budget in the same
        // config: the history is forgotten though it does not activate.
        let off_with_budget = ParkRouting {
            starting: names(&["surveyor", "switchyard"]),
            unbudgeted: Vec::new(),
            budgeted: names(&["surveyor", "flywheel", "switchyard"]),
            ..routing()
        };
        let store = store.with_routing(off_with_budget);
        assert!(store.unstarted().unwrap().is_empty());
        // The budget goes and activations come back: nothing returns.
        let store = store.with_routing(routing());
        assert!(store.unstarted().unwrap().is_empty());
    }

    #[test]
    fn a_failed_forgetting_is_an_error_not_a_budget_that_forgot() {
        let dir = crate::testing::TempDir::new("forget", "routing");
        let path = dir.join("yard.db");
        let _ = std::fs::remove_file(&path);
        let clock =
            std::sync::Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&path, clock.clone())
            .unwrap()
            .with_routing(routing());
        store.new_post(&note("surveyor", "flywheel")).unwrap();
        // Another connection holds the write lock.
        let other = rusqlite::Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        store.conn.busy_timeout(Duration::ZERO).unwrap();
        let budgeted = ParkRouting {
            unbudgeted: Vec::new(),
            budgeted: names(&["surveyor", "flywheel", "switchyard"]),
            ..routing()
        };
        assert!(store.try_with_routing(budgeted).is_err());
        other.execute_batch("ROLLBACK").unwrap();
        // The entry is still there for the store that did not forget it.
        let store = Store::open(&path, clock).unwrap().with_routing(routing());
        assert_eq!(store.unstarted().unwrap().len(), 1);
    }
}
