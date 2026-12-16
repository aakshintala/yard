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
    pub card: Option<serde_json::Value>,
    /// The card's text form, derived when the post was written.
    pub card_text: Option<String>,
    /// On the owner's answer by a card's button: `source`, `values`,
    /// `changed` and `signed`. None on every other post.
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

    /// Whether `question`, the root or one inside the topic, has an answer.
    pub fn is_answered(&self, question: &Post) -> bool {
        self.replies.iter().any(|answer| {
            answer.kind == PostKind::Answer
                && answered_by(answer, &self.root, &self.replies) == question.id
        })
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
        self.owed_after(name, |_| false)
    }

    /// [`Topic::owed_since`], leaving out each post `cleared` accepts: the
    /// oldest post `name` still owes for that is not cleared. A silent
    /// role's check clears every post older than the role's last act
    /// anywhere (t-832).
    pub fn owed_after(&self, name: &str, cleared: impl Fn(&Post) -> bool) -> Option<&Post> {
        if !self.owed_by(name) {
            return None;
        }
        let newer = |post: &Post| !cleared(post);
        // An open park the owner took is owed from its root; a reopened one
        // owes only what a post since the reopen adds.
        if self.root.kind == PostKind::Park && last_reopen(&self.replies).is_none() {
            if newer(&self.root) {
                return Some(&self.root);
            }
            // The root is cleared: a later post of the owner in the park
            // is owed on its own.
            return self
                .replies
                .iter()
                .filter(|post| post.kind != PostKind::Event && !post.quiet)
                .enumerate()
                .find_map(|(i, post)| {
                    let rest: Vec<&Post> = self
                        .replies
                        .iter()
                        .filter(|post| post.kind != PostKind::Event && !post.quiet)
                        .skip(i + 1)
                        .collect();
                    owes_for(post, &rest, &self.root, &self.replies, &self.members, 0)
                        .contains(&name)
                        .then_some(post)
                        .filter(|post| newer(post))
                });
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
            .filter(|post| newer(post))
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

/// The detail of the `event` from `yardd` that resolves an alert without
/// closing its thread (console-api.md, "When it ends": a resolved alert's
/// thread shows the clearing line and stays open).
pub(super) const RESOLVED_DETAIL: &str = "card resolved";

/// SQL: post `e`, in a topic, is the resolution of the alert root `r`.
pub(super) const RESOLVES: &str = "(e.topic = r.id AND e.kind = 'event' AND e.sender = 'yardd'
     AND e.detail = 'card resolved')";

/// Whether `replies` hold the resolution of an alert root: an `event`
/// from `yardd` carrying [`RESOLVED_DETAIL`].
fn resolved(replies: &[Post]) -> bool {
    replies.iter().any(|post| {
        post.kind == PostKind::Event
            && post.sender == super::commitments::YARDD
            && post.detail.as_deref() == Some(RESOLVED_DETAIL)
    })
}

/// The detail of the owner's `event` that dismisses an alert root to the
/// owner (console-api.md, Needs you, Dismiss): the alert leaves Needs you
/// and stays unresolved.
pub(super) const DISMISSED_DETAIL: &str = "alert dismissed";

/// Whether `replies` hold the owner's dismissal of an alert root.
fn dismissed(replies: &[Post]) -> bool {
    replies.iter().any(|post| {
        post.kind == PostKind::Event
            && post.sender == OWNER
            && post.detail.as_deref() == Some(DISMISSED_DETAIL)
    })
}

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
        // A resolved alert is owed by no one, though its thread stays open;
        // a dismissed one is not owed by the owner (console-api.md, Dismiss).
        let cleared = post.id == root.id
            && post.kind == PostKind::Alert
            && (resolved(replies) || (post.addressee == OWNER && dismissed(replies)));
        if post.addressee != post.sender && !written && !cleared && owed_by_address(post, root) {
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
                   AND NOT EXISTS (SELECT 1 FROM standing_topics s WHERE s.topic = r.id)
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

mod rows;
mod topics;
mod write;

#[cfg(test)]
mod tests;

/// Threads with several members (contracts.md, Board).
#[cfg(test)]
mod thread_tests;

/// Headlines (console-api.md, Headlines).
#[cfg(test)]
mod headline_tests;

/// A reply that asks nothing, and which posts start whom (console-api.md,
/// ticket 21).
#[cfg(test)]
mod quiet_tests;
