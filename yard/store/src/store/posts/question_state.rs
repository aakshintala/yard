//! The state of one question to the owner (`docs/design/console-api/board.md`,
//! One question's own state).
//!
//! Holds: What each question in a thread stands at, the `yardd` event that
//! settles a question inside a thread without an answer, and the one that
//! reopens a settled thread for a question.
//!
//! Edit it for: What settles one question, or what reopens a thread. What
//! settles a whole thread is `posts.rs` (`CLOSES`) and `topics.rs`.

use super::*;
use crate::store::YARDD;

/// The resolution of a question the owner dismissed.
pub(in crate::store) const DISMISSED: &str = "Dismissed by the owner";

/// The resolution of a question the owner closed with a note.
pub(in crate::store) const CLOSED_WITH_NOTE: &str = "Closed by the owner with a note";

/// The detail of the `event` from `yardd` that reopens a settled thread: a
/// question to the owner inside it waits, whatever settled the thread.
const REOPENED_DETAIL: &str = "thread reopened";

/// Whether `post` is `yardd`'s `event` reopening its thread.
pub(super) fn reopens(post: &Post) -> bool {
    post.kind == PostKind::Event
        && post.sender == YARDD
        && post.detail.as_deref() == Some(REOPENED_DETAIL)
}

/// SQL: post `o` reopened its thread. The same test as [`reopens`], and the
/// one the index `posts_reopened` holds.
pub(super) const REOPENS: &str =
    "o.kind = 'event' AND o.sender = 'yardd' AND o.detail = 'thread reopened'";

/// SQL: post `c`, in a topic, settles it, and nothing reopened it since.
/// [`CLOSES`] alone says that the thread's root is settled, which a reopening
/// leaves so.
pub(in crate::store) fn settled() -> String {
    format!(
        "({CLOSES} AND NOT EXISTS (SELECT 1 FROM posts o WHERE o.topic = c.topic AND o.id > c.id
     AND {REOPENS}))"
    )
}

/// Where one question stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuestionState {
    Open,
    Answered,
    Dismissed,
    ClosedWithNote,
    Withdrawn,
    /// A root question whose thread `yardd` resolved for another reason.
    Resolved,
}

impl QuestionState {
    /// The word a read gives it.
    pub fn word(self) -> &'static str {
        match self {
            QuestionState::Open => "open",
            QuestionState::Answered => "answered",
            QuestionState::Dismissed => "dismissed",
            QuestionState::ClosedWithNote => "closed_with_note",
            QuestionState::Withdrawn => "withdrawn",
            QuestionState::Resolved => "resolved",
        }
    }

    /// The detail of the `yardd` event that puts a question inside a thread
    /// in this state. `None` for a state no such event gives.
    pub(in crate::store) fn detail(self) -> Option<&'static str> {
        match self {
            QuestionState::Dismissed => Some("question dismissed"),
            QuestionState::ClosedWithNote => Some("question closed with a note"),
            QuestionState::Withdrawn => Some("question withdrawn"),
            _ => None,
        }
    }
}

/// SQL: question `q`, inside the thread of root `r`, was settled on its own
/// without an answer. Spelled with [`QuestionState::detail`].
pub(super) const SETTLED_ALONE: &str = "EXISTS (SELECT 1 FROM posts s WHERE s.topic = r.id
     AND s.kind = 'event' AND s.sender = 'yardd' AND s.reply_to = q.id
     AND s.detail IN ('question dismissed', 'question closed with a note', 'question withdrawn'))";

/// SQL: question `p` still waits: a root in a thread nothing settled, or one
/// inside an unsettled thread with neither an answer nor an event of its own.
pub(in crate::store) fn waits() -> String {
    format!(
        "(CASE WHEN p.topic IS NULL
          THEN NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = p.id AND {CLOSES})
          ELSE EXISTS (SELECT 1 FROM posts q CROSS JOIN posts r ON r.id = q.topic
            WHERE q.id = p.id AND NOT {SETTLED_ALONE}
              AND NOT EXISTS (SELECT 1 FROM posts a WHERE a.reply_to = q.id
                AND a.topic = r.id AND a.kind = 'answer')
              AND NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND {}))
          END)",
        settled()
    )
}

/// The questions `replies` settle on their own without an answer.
pub(super) fn settled_alone(replies: &[Post]) -> HashMap<i64, QuestionState> {
    let states = [
        QuestionState::Dismissed,
        QuestionState::ClosedWithNote,
        QuestionState::Withdrawn,
    ];
    replies
        .iter()
        .filter(|post| post.kind == PostKind::Event && post.sender == YARDD)
        .filter_map(|event| {
            let detail = event.detail.as_deref()?;
            let state = states.into_iter().find(|s| s.detail() == Some(detail))?;
            Some((event.reply_to?, state))
        })
        .collect()
}

impl Topic {
    /// Where `question`, a question of this thread, stands. The root's state
    /// is its thread's: an answer to it, or `yardd`'s resolution. One inside
    /// the thread has its own, whatever settled the thread or another
    /// question in it.
    pub fn question_state(&self, question: &Post) -> QuestionState {
        if question.id != self.root.id {
            return match self.settled_alone.get(&question.id) {
                Some(state) => *state,
                None if self.is_answered(question) => QuestionState::Answered,
                None => QuestionState::Open,
            };
        }
        match &self.settled_by {
            None => QuestionState::Open,
            Some(post) if !resolves(post) => QuestionState::Answered,
            Some(event) if event.body == DISMISSED => QuestionState::Dismissed,
            Some(event) if event.body == CLOSED_WITH_NOTE => QuestionState::ClosedWithNote,
            Some(event) if event.body.starts_with("Withdrawn") => QuestionState::Withdrawn,
            Some(_) => QuestionState::Resolved,
        }
    }

    /// Whether `event` settles `question`, one inside this thread, without
    /// an answer.
    pub(in crate::store) fn settles_alone(&self, event: &Post, question: &Post) -> bool {
        settled_alone(std::slice::from_ref(event)).contains_key(&question.id)
    }

    /// Whether `question` still waits for its answer in this open thread.
    /// A settled thread makes no one owe, so a question inside it is out of
    /// Needs you even while its own state is open.
    pub fn awaits_answer(&self, question: &Post) -> bool {
        self.open && self.question_state(question) == QuestionState::Open
    }

    /// The posts of this thread `name` still owes: each open question to it,
    /// and the alert at the root while it is neither resolved nor dismissed.
    /// Oldest first; none in a settled thread.
    pub fn owed<'a>(&'a self, name: &str) -> impl Iterator<Item = &'a Post> {
        self.said().filter(move |post| {
            self.open
                && post.addressee == name
                && match post.kind {
                    PostKind::Question => self.awaits_answer(post),
                    PostKind::Alert => {
                        post.id == self.root.id
                            && !self.resolved
                            && !(name == OWNER && self.dismissed)
                    }
                    _ => false,
                }
        })
    }
}

impl Store {
    /// Reopen the settled thread of `root` for a question `asker` asks in it.
    /// Nothing when it is open.
    pub(super) fn reopen_for_question(&self, root: &Post, asker: &str) -> Result<(), StoreError> {
        if self.topic(root.id)?.open {
            return Ok(());
        }
        let body = format!(
            "{} reopened this thread with a question",
            topics::role_name(asker)
        );
        self.thread_event(root, YARDD, None, body, Some(REOPENED_DETAIL.to_string()))?;
        Ok(())
    }

    /// Keep the thread of `root` open past the post `closing` that has just
    /// settled its root, while a question to the owner inside it still waits:
    /// settling one question leaves the others where they are. A question left
    /// open in a thread settled before stays out of Needs you.
    pub(super) fn keep_open_for_questions(
        &self,
        root: &Post,
        closing: i64,
    ) -> Result<(), StoreError> {
        let before = self.topic(root.id)?.before(closing);
        let waits = before.owed(OWNER).any(|post| post.id != root.id);
        if !waits {
            return Ok(());
        }
        let body = "Another question in this thread still waits for the owner".to_string();
        self.thread_event(root, YARDD, None, body, Some(REOPENED_DETAIL.to_string()))?;
        Ok(())
    }

    /// Settle `question`, a question inside a thread, as `state` without an
    /// answer: `yardd`'s event replying to it, `body` its line. The thread
    /// and its other questions stay as they are, and the event starts no
    /// activation. [`StoreError::QuestionSettled`] when it is settled already.
    pub(in crate::store) fn settle_question(
        &self,
        question: &Post,
        state: QuestionState,
        body: &str,
    ) -> Result<Post, StoreError> {
        let topic = self.topic(question.id)?;
        if topic.question_state(question) != QuestionState::Open {
            return Err(StoreError::QuestionSettled(question.id));
        }
        let body = self.keeping_hosts_of(YARDD, || self.redacted(body))?;
        self.thread_event(
            &topic.root,
            YARDD,
            Some(question.id),
            body,
            state.detail().map(str::to_string),
        )
    }
}
