//! The state of one question to the owner (`docs/design/console-api/board.md`,
//! One question's own state).
//!
//! Holds: What each question in a thread stands at, and the `yardd` event
//! that settles a question inside a thread without an answer.
//!
//! Edit it for: What settles one question. What settles a whole thread is
//! `posts.rs` (`CLOSES`) and `topics.rs`.

use super::*;
use crate::store::YARDD;

/// The resolution of a question the owner dismissed.
pub(in crate::store) const DISMISSED: &str = "Dismissed by the owner";

/// The resolution of a question the owner closed with a note.
pub(in crate::store) const CLOSED_WITH_NOTE: &str = "Closed by the owner with a note";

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

    /// Whether `question` still waits for its answer in this open thread.
    /// A settled thread makes no one owe, so a question inside it is out of
    /// Needs you even while its own state is open.
    pub fn awaits_answer(&self, question: &Post) -> bool {
        self.open && self.question_state(question) == QuestionState::Open
    }
}

impl Store {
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
