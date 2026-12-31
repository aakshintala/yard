//! The board: posts an agent or the owner writes on purpose. A post is not an
//! event and the conductor never reads one.
//!
//! A topic (a thread) is a root post and every post that replies into it.
//! Each of those carries the root's id in `topic`. Threads never close: a
//! question's is settled by its answer, and an alert or park at its root
//! by `yardd`'s resolving `event` (console-api.md, The
//! board). `closed` rows written before t-695 stay in the table and are
//! left out of every read.
//!
//! Edit it for: `yard post`, `yard read`, `yard wait`, `yard close`.

use std::collections::HashMap;

use rusqlite::{Row, params};
use serde::{Deserialize, Serialize};

use super::{Store, StoreError, parsed};
use crate::values::ids::{TicketId, Timestamp};
use crate::values::redact::Known;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PostKind {
    Question,
    Answer,
    Decision,
    Alert,
    /// Every other post: a thread's root, or with `reply_to` a post in its
    /// thread (console-api.md, Kinds). Rows of the older kinds `note`,
    /// `reply`, `report` and `action` were migrated to it.
    Post,
    /// A commitment fired: written by `yardd` only.
    Due,
    /// A ticket parked: a topic from `yardd` to the park's taker, written
    /// and closed by `yardd` only (`docs/design/parks.md`, section 2).
    Park,
    /// A fact about a topic, such as a placement: written by `yardd`
    /// only, inside a topic. It subscribes no one and starts nothing.
    Event,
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
            PostKind::Post => "post",
            PostKind::Due => "due",
            PostKind::Park => "park",
            PostKind::Event => "event",
        }
    }

    /// A question or a plain post: the kinds whose root opens a topic. A park opens none: its notice goes to its taker in no
    /// thread (console-api.md, "A stop's notice").
    pub(super) fn opens_topic(self) -> bool {
        matches!(self, PostKind::Question | PostKind::Post)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Post {
    /// One before the first edit, then raised by each successful edit.
    pub revision: i64,
    /// Whether this post has a text edit in its history.
    pub edited: bool,
    pub id: i64,
    pub at: Timestamp,
    pub sender: String,
    /// A name, `all` for everyone, or empty on a role's root that names
    /// roles with `--fyi` alone.
    pub addressee: String,
    pub kind: PostKind,
    pub ticket: Option<TicketId>,
    /// The post this one replies to. A reply's or answer's is in its topic.
    pub reply_to: Option<i64>,
    /// Kept exactly as written.
    pub body: String,
    /// The root's id, on a reply or answer; none on any other post.
    /// Left out of JSON when none, so a post outside a reply keeps the shape
    /// it had before topics.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topic: Option<i64>,
    /// The names the post tagged: each is subscribed to its thread.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// The roles `--fyi` named: each is subscribed and sent the post, and
    /// the post starts no run of them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fyi: Vec<String>,
    /// A decision's reach, document and what it replaces; none on posts of
    /// other kinds. In JSON its fields sit beside the post's.
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub decision: Option<super::reach::Reach>,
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
    /// A post from `yardd` to one role that only tells it to take a turn:
    /// a stand-up's ask of its chair, a due promise, a reaction's notice.
    /// Its writer sets it; the owner's reads count it nowhere and `yard
    /// read` still gives it (console-api.md, Turn messages).
    #[serde(skip)]
    pub turn: bool,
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
    /// Only questions to the owner with no answer.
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
    /// Whether the thread is unsettled: its root question has no answer
    /// and `yardd` has not resolved it. Threads never close (console-api.md,
    /// The board); this is the one state a reader sees beside unread marks.
    pub open: bool,
    /// The thread's subscribers in the order they subscribed, ties broken
    /// by name (console-api.md, The board, Subscriptions).
    pub subscribers: Vec<String>,
    /// When each of [`Topic::subscribers`] subscribed, in the same order.
    #[serde(skip)]
    pub subscribed_at: Vec<Timestamp>,
    /// The title a rename stored on the root, if any. Read [`Topic::title`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stored_title: Option<String>,
    /// The current title of the root's ticket, for the console's line naming
    /// it: `None` for a thread with no ticket, or one the store has no row for.
    #[serde(skip)]
    pub ticket_title: Option<String>,
    /// Whether `yardd` resolved the alert at its root: an `event` from it
    /// with detail [`RESOLVED_DETAIL`]. Kept here, so a reader that drops
    /// the thread's events still knows it.
    #[serde(skip)]
    pub resolved: bool,
    /// Whether the owner dismissed the alert at its root: an `event` from
    /// `owner` with detail [`DISMISSED_DETAIL`].
    #[serde(skip)]
    pub dismissed: bool,
    /// The post that settled the thread when it is settled: its last answer
    /// to the root or `yardd`'s resolving `event`. Kept here, so a reader
    /// that drops the thread's events still has it.
    #[serde(skip)]
    pub settled_by: Option<Post>,
    /// The questions inside the thread settled on their own without an
    /// answer. Read [`Topic::question_state`]. Kept here, so a reader that
    /// drops the thread's events still has them.
    #[serde(skip)]
    settled_alone: HashMap<i64, QuestionState>,
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    pub static ANSWER_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Topic {
    fn new(root: Post, replies: Vec<Post>, subscriptions: Vec<(String, Timestamp)>) -> Topic {
        let (subscribers, subscribed_at) = subscriptions.into_iter().unzip();
        let resolved = replies.iter().any(resolves);
        let settled_by = replies
            .iter()
            .rev()
            .find(|post| resolves(post) || settles(post, &root, &replies))
            .cloned();
        let open = settled_by.is_none();
        let dismissed = replies.iter().any(|post| {
            post.kind == PostKind::Event
                && post.sender == OWNER
                && post.detail.as_deref() == Some(DISMISSED_DETAIL)
        });
        let settled_alone = question_state::settled_alone(&replies);
        Topic {
            root,
            replies,
            open,
            subscribers,
            subscribed_at,
            stored_title: None,
            ticket_title: None,
            resolved,
            dismissed,
            settled_by,
            settled_alone,
        }
    }

    /// The thread's title: the one a rename stored, else the root's
    /// headline ([`Post::headline`]).
    pub fn title(&self) -> String {
        if let Some(title) = &self.stored_title {
            return title.clone();
        }
        self.root.headline()
    }

    /// The post the owner reads the thread as starting with: its root, or,
    /// when that is a turn message, the first reply that is neither one nor
    /// an `event` (console-api.md, Turn messages). With none, the root.
    pub fn shown_root(&self) -> &Post {
        std::iter::once(&self.root)
            .chain(&self.replies)
            .find(|post| !post.turn && post.kind != PostKind::Event)
            .unwrap_or(&self.root)
    }

    /// The title the owner reads: [`Topic::title`], from
    /// [`Topic::shown_root`] when no rename stored one.
    pub fn shown_title(&self) -> String {
        match &self.stored_title {
            Some(title) => title.clone(),
            None => self.shown_root().headline(),
        }
    }

    /// The topic as it stood when its post `id` was written: the root and the
    /// replies before `id`, without subscribers or a stored title.
    pub(super) fn before(&self, id: i64) -> Topic {
        let earlier = self.replies.iter().filter(|post| post.id < id);
        Topic::new(self.root.clone(), earlier.cloned().collect(), Vec::new())
    }

    /// Whether `question`, the root or one inside the topic, has an answer.
    pub fn is_answered(&self, question: &Post) -> bool {
        self.replies.iter().any(|answer| {
            #[cfg(any(test, feature = "test-support"))]
            ANSWER_VISITS.with(|visits| visits.set(visits.get() + 1));
            answer.kind == PostKind::Answer
                && answered_by(answer, &self.root, &self.replies) == question.id
        })
    }

    /// Whether `name` is subscribed to the thread.
    pub fn is_subscribed(&self, name: &str) -> bool {
        self.subscribers.iter().any(|subscriber| subscriber == name)
    }

    /// The subscribers other than `name`, comma-separated in the order
    /// they subscribed; `-` when there are none.
    pub fn others(&self, name: &str) -> String {
        let others: Vec<&str> = self
            .subscribers
            .iter()
            .map(String::as_str)
            .filter(|subscriber| *subscriber != name)
            .collect();
        match others.is_empty() {
            true => "-".to_string(),
            false => others.join(","),
        }
    }

    /// The posts in the thread that are not `event`s, root first.
    fn said(&self) -> impl Iterator<Item = &Post> {
        std::iter::once(&self.root)
            .chain(&self.replies)
            .filter(|post| post.kind != PostKind::Event)
    }

    /// The oldest post in the open thread sent to `name` that `name` has
    /// not written after: one addressed to it or tagging it, by another
    /// (console-api.md, System, "A silent role"). `None` when there is none,
    /// and on a closed thread.
    pub fn waiting_on(&self, name: &str) -> Option<&Post> {
        self.waiting_after(name, |_| false)
    }

    /// [`Topic::waiting_on`], leaving out each post `cleared` accepts: the
    /// oldest post sent to `name` that is not cleared. A silent role's
    /// check clears every post older than the role's last act anywhere
    /// (t-832).
    pub fn waiting_after(&self, name: &str, cleared: impl Fn(&Post) -> bool) -> Option<&Post> {
        if !self.open {
            return None;
        }
        let posts: Vec<&Post> = self.said().collect();
        let last_own = posts.iter().rposition(|post| post.sender == name);
        let after = last_own.map_or(0, |i| i + 1);
        posts[after..].iter().copied().find(|post| {
            post.sender != name
                && (post.addressee == name || post.tags.iter().any(|tag| tag == name))
                && !cleared(post)
        })
    }

    /// What in the open thread waits on `name` (console-api.md, The board,
    /// Needs you): the oldest of a question to it still open, and a
    /// root to it that is an alert `yardd` has not resolved. `None` on a
    /// closed thread. A park is in Needs you by
    /// [`Store::parks`], not by a thread: a park thread of old is not
    /// counted twice.
    pub fn needs(&self, name: &str) -> Option<&Post> {
        if !self.open {
            return None;
        }
        let resolved = self.resolved;
        let dismissed = name == OWNER && self.dismissed;
        self.said().find(|post| {
            post.addressee == name
                && match post.kind {
                    PostKind::Question => self.awaits_answer(post),
                    PostKind::Alert => post.id == self.root.id && !resolved && !dismissed,
                    _ => false,
                }
        })
    }

    /// The roles subscribed to the thread when post `id` was written: whose
    /// pick-up counts (console-api.md, "Whose pick-up counts"). Empty for an
    /// id not in the thread. The owner and the post's writer are left out.
    pub fn subscribed_at_post(&self, id: i64) -> Vec<String> {
        let Some(post) = std::iter::once(&self.root)
            .chain(&self.replies)
            .find(|post| post.id == id)
        else {
            return Vec::new();
        };
        self.subscribers
            .iter()
            .zip(&self.subscribed_at)
            .filter(|(name, since)| {
                **since <= post.at && name.as_str() != OWNER && **name != post.sender
            })
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// Whether the thread holds a post `name` has not read: one after its
    /// own last post, neither its own nor an `event` (`yard read
    /// --open-topics` lists these first).
    pub fn unread_by(&self, name: &str) -> bool {
        let last = self
            .said()
            .filter(|post| post.sender == name)
            .map(|post| post.id)
            .max()
            .unwrap_or(0);
        self.said()
            .any(|post| post.id > last && post.sender != name)
    }

    /// Whether `name` waits on another in this open thread: `name` has
    /// posted in it, nothing since its last post is sent to it
    /// ([`Topic::waiting_on`]), and another is subscribed to read it
    /// (roles.md section 3, `waiting`). A later post to everyone that tags
    /// no one asks `name` nothing, so it still waits.
    pub fn waits_on_other(&self, name: &str) -> bool {
        self.open
            && self.said().any(|post| post.sender == name)
            && self.waiting_on(name).is_none()
            && self.subscribers.iter().any(|subscriber| subscriber != name)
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
pub(super) fn answered_by(answer: &Post, root: &Post, replies: &[Post]) -> i64 {
    replies
        .iter()
        .find(|post| Some(post.id) == answer.reply_to && post.kind == PostKind::Question)
        .map_or(root.id, |question| question.id)
}

/// Whether `post` answers the root's question, settling the thread.
fn settles(post: &Post, root: &Post, replies: &[Post]) -> bool {
    post.kind == PostKind::Answer && answered_by(post, root, replies) == root.id
}

/// Whether `post` is `yardd`'s `event` resolving its thread.
pub fn resolves(post: &Post) -> bool {
    post.kind == PostKind::Event
        && post.sender == super::commitments::YARDD
        && post.detail.as_deref() == Some(RESOLVED_DETAIL)
}

/// SQL: post `c`, in a topic, settles it: an answer to its root, or
/// `yardd`'s resolving `event`. An answer to a question inside the topic
/// settles only that question. Spelled with [`RESOLVED_DETAIL`].
pub(super) const CLOSES: &str = "((c.kind = 'answer' AND NOT EXISTS
     (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
     OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved'))";

/// The detail of the `event` from `yardd` that resolves a thread's alert
/// or park when its cause ends (console-api.md, "When
/// it ends": the thread shows the clearing line and reads as resolved).
pub(super) const RESOLVED_DETAIL: &str = "card resolved";

/// SQL: post `e`, in a topic, is the resolution of the alert root `r`.
pub(super) const RESOLVES: &str = "(e.topic = r.id AND e.kind = 'event' AND e.sender = 'yardd'
     AND e.detail = 'card resolved')";

/// The detail of the owner's `event` that dismisses an alert root to the
/// owner (console-api.md, Needs you, Dismiss): the alert leaves Needs you
/// and stays unresolved.
pub(super) const DISMISSED_DETAIL: &str = "alert dismissed";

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
pub fn outside_comments_headline(issue: crate::values::ids::IssueNumber) -> String {
    format!("{OUTSIDE_COMMENTS}{}", issue.0)
}

/// The start of the headline of a topic holding the text of an issue that
/// yard wrote over (`docs/design/move.md`, section 5).
const REPLACED_TEXT: &str = "Outside text replaced on #";

/// The headline of the topic the issue poll opens when it writes yard's
/// text over an edit of `issue`'s title or body.
pub fn replaced_text_headline(issue: crate::values::ids::IssueNumber) -> String {
    format!("{REPLACED_TEXT}{}", issue.0)
}

impl Post {
    /// The addressee as a line of text shows it: `-` when it is to nobody.
    pub fn addressee_shown(&self) -> &str {
        match self.addressee.as_str() {
            "" => "-",
            name => name,
        }
    }

    /// The post's headline: the first line of its body, or of a question's
    /// title, fitted to 140 bytes as [`fit_headline`] does (console-api.md,
    /// Headlines). The line may be longer as written (D-996-1, t-1489): a
    /// body is stored whole, its leading blank lines dropped.
    pub fn headline(&self) -> String {
        // A template `yardd` wrote holds the one 70-character rule, not
        // the 140 bytes (D-1157-1): a long non-ASCII name is not cut twice.
        if self.sender == super::commitments::YARDD
            && matches!(self.kind, PostKind::Alert | PostKind::Park | PostKind::Due)
            && self.topic.is_none()
        {
            return fit_template(first_line(&self.body));
        }
        match self.kind {
            PostKind::Question => QuestionBody::parse(&self.body).map_or_else(
                |_| fit_headline(first_line(&self.body)),
                |question| fit_headline(first_line(&question.title)),
            ),
            _ => fit_headline(first_line(&self.body)),
        }
    }

    /// The body a brief shows. A topic of outside comments is text from
    /// outside the team, which never enters a brief: its headline and where
    /// to read it stand in for it.
    pub fn brief_body(&self) -> std::borrow::Cow<'_, str> {
        let headline = first_line(&self.body);
        let outside = self.sender == super::commitments::YARDD
            && self.kind == PostKind::Post
            && self.topic.is_none()
            && (headline.starts_with(OUTSIDE_COMMENTS) || headline.starts_with(REPLACED_TEXT));
        match outside {
            true => format!(
                "{headline}: text from outside the team, left out of briefs; read it with \
                 `yard read --topic {}`.",
                self.id
            )
            .into(),
            false => self.body.as_str().into(),
        }
    }
}

/// The first line of a text, trimmed: a post's headline (console-api.md,
/// Headlines).
pub fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or("").trim()
}

/// A headline `yardd` writes from a template: newlines become spaces, and
/// one over 140 bytes is cut at a character boundary to at most 137 bytes
/// with "…" appended. A template is never refused.
pub fn fit_headline(text: &str) -> String {
    let line = text.trim();
    if line.len() <= HEADLINE_MAX {
        return line.replace(['\r', '\n'], " ");
    }
    // Replacing CR/LF preserves byte length. Only normalize the prefix
    // that can be displayed, not a potentially very long post body.
    let mut end = HEADLINE_MAX - "…".len();
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    let prefix = line[..end].replace(['\r', '\n'], " ");
    format!("{}…", prefix.trim_end())
}

/// The most characters a headline `yardd` writes from a template holds
/// (console-api.md, "One template for every post `yardd` writes"). Any
/// other sender's headline is fitted to [`HEADLINE_MAX`] bytes instead.
pub const TEMPLATE_HEADLINE_CHARS: usize = 70;

/// The most lines below the headline a post `yardd` writes shows.
pub const TEMPLATE_LINES: usize = 3;

/// The most characters a line below the headline holds.
pub const TEMPLATE_LINE_CHARS: usize = 100;

/// The most bytes the shown text of a post `yardd` writes holds, headline
/// included.
pub const TEMPLATE_TEXT_BYTES: usize = 300;

/// `text` cut to at most `max` characters, ending "…" when cut.
fn cut_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let kept: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

/// A headline `yardd` writes from a template: newlines become spaces, and
/// one over 70 characters is cut to 69 with "…" appended. A template is
/// never refused.
pub fn fit_template(text: &str) -> String {
    cut_chars(
        &text.trim().replace(['\r', '\n'], " "),
        TEMPLATE_HEADLINE_CHARS,
    )
}

/// The text of a post `yardd` writes, fitted to the one template
/// (console-api.md, "One template for every post `yardd` writes"): the
/// headline at most 70 characters, then at most three lines, each at most
/// 100 characters, the whole at most 300 bytes. Returns the text shown and
/// what did not fit, which goes to the post's detail: a headline or line
/// shown cut is kept there whole, then every line after the last one shown.
/// A code fence ends what is shown, so a fence is never split.
pub fn fit_text(text: &str) -> (String, String) {
    let text = text.trim();
    let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
    let first = first.trim();
    let headline = fit_template(first);
    let mut over: Vec<String> = Vec::new();
    if headline != first {
        over.push(first.to_string());
    }
    let mut shown = headline;
    let mut kept = 0;
    let mut tail = rest;
    let mut blank = true;
    while kept < TEMPLATE_LINES && !tail.is_empty() {
        let (line, after) = tail.split_once('\n').unwrap_or((tail, ""));
        if line.trim().is_empty() {
            blank = true;
            tail = after;
            continue;
        }
        let line = line.trim_end();
        if line.trim_start().starts_with("```") {
            break;
        }
        // The text's own break before the line is kept: a paragraph's, or
        // a list's.
        let sep = if kept == 0 || blank { "\n\n" } else { "\n" };
        let room = TEMPLATE_TEXT_BYTES.saturating_sub(shown.len() + sep.len());
        if line.chars().count() <= TEMPLATE_LINE_CHARS && line.len() <= room {
            shown = format!("{shown}{sep}{line}");
        } else {
            // A line too long is shown cut, and kept whole in the detail.
            let mut max = TEMPLATE_LINE_CHARS;
            let mut cut = cut_chars(line, max);
            while cut.len() > room && max > 2 {
                max -= 1;
                cut = cut_chars(line, max);
            }
            if cut.len() > room || max <= 2 {
                break;
            }
            shown = format!("{shown}{sep}{cut}");
            over.push(line.trim().to_string());
        }
        kept += 1;
        blank = false;
        tail = after;
    }
    let tail = tail.trim();
    if !tail.is_empty() {
        over.push(tail.to_string());
    }
    (shown, over.join("\n\n"))
}

/// A body `yardd` writes from a template whose headline is `headline`: the
/// headline fitted as the first line, then a blank line and `body`. A body
/// whose first line already is the fitted headline is written as it is, and
/// an empty body leaves the headline alone.
pub fn headed(headline: &str, body: &str) -> String {
    headed_fitted(fit_template(headline), body)
}

/// [`headed`] for a post `sender` writes: `yardd`'s headline is held to the
/// 70-character template, a role's or the owner's to 140 bytes (D-1157-1).
pub fn headed_by(sender: &str, headline: &str, body: &str) -> String {
    match sender == super::commitments::YARDD {
        true => headed(headline, body),
        false => headed_fitted(fit_headline(headline), body),
    }
}

fn headed_fitted(headline: String, body: &str) -> String {
    let body = body.trim();
    if body.is_empty() {
        return headline;
    }
    if body.lines().next() == Some(headline.as_str()) {
        return body.to_string();
    }
    format!("{headline}\n\n{body}")
}

/// Why the question in `body` is refused for its title, which the card asks
/// and which is its headline: blank, or over 140 bytes (console-api.md,
/// Headlines). Nothing is written then. A body that is no question passes;
/// no other post is refused for the length of its first line.
pub fn check_question_title(body: &str) -> Result<(), String> {
    let Ok(question) = QuestionBody::parse(body) else {
        return Ok(());
    };
    let title = first_line(&question.title);
    if title.is_empty() {
        return Err("the question's title is blank".into());
    }
    if title.len() > HEADLINE_MAX {
        return Err(format!(
            "a question's title is at most {HEADLINE_MAX} bytes; this one is {}: \
             shorten it and put the rest in the context",
            title.len()
        ));
    }
    Ok(())
}

pub use crate::values::authority::OWNER;

pub(super) const COLUMNS: &str = "id, at, sender, addressee, kind, ticket, reply_to, body, topic, tags, cc, reach, repo, doc, doc_ticket, replaces, quiet, detail, card, card_text, card_answer, major, revision, turn, fyi";

/// How many columns [`COLUMNS`] names, so a query may select more after.
pub(super) const COLUMN_COUNT: usize = 25;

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

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    /// Decoded payload rows on this test thread, not rows SQLite scans.
    static POST_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(any(test, feature = "test-support"))]
pub fn measured_post_reads<T>(read: impl FnOnce() -> T) -> (T, usize) {
    POST_READS.with(|count| count.set(0));
    let result = read();
    (result, POST_READS.with(|count| count.get()))
}

pub(super) fn row_post(row: &Row<'_>) -> rusqlite::Result<Post> {
    #[cfg(any(test, feature = "test-support"))]
    POST_READS.with(|count| count.set(count.get() + 1));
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
        revision: row.get(22)?,
        edited: row.get::<_, i64>(22)? > 1,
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
        fyi: names(24)?,
        decision: super::reach::row_reach(row, 11, kind == PostKind::Decision)?,
        detail: row.get(17)?,
        card: json_column(row, 18)?,
        card_text: row.get(19)?,
        card_answer: json_column(row, 20)?,
        turn: row.get(23)?,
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

/// The one place that decides which activations `post` starts: one for
/// its addressee, each name it tags, and each of `subscribers`, the
/// thread's subscribers once it is written that it concerns (a role's post
/// does not concern them all: `Store::post_activations` passes those it
/// does), other than its writer and the
/// names its `--fyi` marks, among the roles `yardd` activates (console-api.md, The board, "Who gets a
/// post"). A report, a close and `yardd`'s own `due`, `park`, `event` and
/// `action` posts start none here (a park and a fired commitment start
/// theirs from the record, not the post). A role with no daily budget is
/// started only by the owner's post.
pub fn post_activations(
    post: &Post,
    routing: &super::ParkRouting,
    subscribers: &[String],
) -> Vec<PostActivation> {
    let starts = matches!(
        post.kind,
        PostKind::Question
            | PostKind::Answer
            | PostKind::Post
            | PostKind::Alert
            | PostKind::Decision
    );
    if !starts {
        return Vec::new();
    }
    let mut names: Vec<&String> = Vec::new();
    for name in std::iter::once(&post.addressee)
        .chain(&post.tags)
        .chain(subscribers)
    {
        if *name != post.sender
            && !post.fyi.contains(name)
            && routing.starting.contains(name)
            && !names.contains(&name)
        {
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

/// A role with a post sent to it unanswered longer than `[console]
/// silent_minutes`: `silent[]` on `GET /api/system`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Silent {
    pub role: String,
    /// When the oldest such post was written.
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

impl Store {
    /// When `repo`'s main is green: write "Main is green again; <held>
    /// merges were held" into `yardd`'s unresolved red-main thread for it,
    /// and resolve its alert. Does nothing when no such thread is open.
    pub fn close_red_main(&self, repo: &str, held: usize) -> Result<Option<Post>, StoreError> {
        let tx = self.join()?;
        // A title past the template's 70 characters is cut in the body and
        // opens the detail whole.
        let title = red_main_title(repo);
        let root: Option<i64> = self
            .conn
            .prepare(&format!(
                "SELECT r.id FROM posts r
                 WHERE r.topic IS NULL AND r.kind = 'alert' AND r.sender = 'yardd'
                   AND r.addressee = ?2
                   AND (r.body = ?1 OR substr(r.body, 1, length(?1) + 1) = ?1 || char(10)
                        OR (length(?1) > {TEMPLATE_HEADLINE_CHARS}
                            AND substr(COALESCE(r.detail, ''), 1, length(?1)) = ?1))
                   AND EXISTS (SELECT 1 FROM topic_roots t WHERE t.root = r.id)
                   AND NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND {CLOSES})
                 ORDER BY r.id LIMIT 1"
            ))?
            .query_map([title.as_str(), OWNER], |row| row.get(0))?
            .next()
            .transpose()?;
        let Some(root) = root else {
            return Ok(None);
        };
        let yardd = super::commitments::YARDD;
        let resolved = self.resolve_topic(
            root,
            yardd,
            Some(&format!("{MAIN_GREEN_HEADLINE}; {held} merges were held")),
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(Some(resolved))
    }
}

pub use between::BetweenFilter;
pub use between::{BETWEEN_PAGE, BetweenPage};

mod edits;
pub use edits::{POST_EDITED, PostEdit, PostVersion};
mod between;
mod direct_migration;
#[cfg(any(test, feature = "test-support"))]
pub use direct_migration::moved_conversation;
mod direct_recent;
mod names;
mod nav;
pub use nav::TopicNav;
mod pages;
pub use pages::TopicPage;
mod post_page;
pub use post_page::{FILLED_PAGE_BYTES, FilledPage};
mod question_state;
pub use question_state::QuestionState;
pub(super) use question_state::{CLOSED_WITH_NOTE, DISMISSED};
mod recent;
mod rows;
mod topics;
pub(super) use topics::role_name;
mod unstarted;
mod write;

#[cfg(test)]
mod tests;

/// Threads with several members (contracts.md, Board).
#[cfg(test)]
mod thread_tests;

/// Headlines (console-api.md, Headlines).
#[cfg(test)]
mod headline_tests;

/// The one template every post `yardd` writes keeps.
#[cfg(test)]
mod template_tests;

/// Subscriptions, and who gets and is started by a post (console-api.md,
/// The board, Subscriptions and "Who gets a post").
#[cfg(test)]
mod subscription_tests;
