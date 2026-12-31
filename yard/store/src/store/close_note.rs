//! The owner closes a question with only a note (`docs/design/console-api.md`,
//! Writes; t-1575).
//!
//! Holds: The one transaction that resolves the question and writes the
//! owner's note, whom that note starts, and the line a role is told of it.
//!
//! Edit it for: What closing with a note does, or what a role is told of it.
//! The route and its body are the console's (`service/console/writes.rs`).

use rusqlite::OptionalExtension;

use super::lessons::{Subject, SubjectKind};
use super::posts::{CLOSED_WITH_NOTE, OWNER, RESOLVED_DETAIL};
use super::{NewPost, Post, PostKind, QuestionState, Store, StoreError, YARDD};

/// What a role is told before the note. It is derived when read
/// ([`Store::close_line`]), never stored in the owner's post.
pub const CLOSE_LINE: &str = "The owner closed your question without choosing an option. This is \
                              not an answer or an approval.";

impl Store {
    /// Resolve the open question `id` to the owner and write `text` as the
    /// owner's reply to it, addressed to its asker: both rows or neither.
    /// A question inside a thread is settled alone
    /// ([`Store::settle_question`]), and the note quotes it. Writes no
    /// answer and no decision. `NotAQuestion` for another post,
    /// `Settled` for a question already answered, dismissed, withdrawn or
    /// closed, `BlankPost` for a blank note, whatever `files` holds.
    pub fn close_with_note(&self, id: i64, text: &str, files: &[i64]) -> Result<Post, StoreError> {
        if text.trim().is_empty() {
            return Err(StoreError::BlankPost);
        }
        self.joined(|| {
            let question = self.post(id)?;
            if question.kind != PostKind::Question || question.addressee != OWNER {
                return Err(StoreError::NotAQuestion(id));
            }
            let inside = question.topic.is_some();
            if inside {
                let state = QuestionState::ClosedWithNote;
                self.settle_question(&question, state, CLOSED_WITH_NOTE)?;
            } else {
                self.resolve_topic_waking(id, YARDD, Some(CLOSED_WITH_NOTE), None, false)?;
            }
            let note = NewPost {
                sender: OWNER.to_string(),
                addressee: None,
                kind: PostKind::Post,
                ticket: None,
                reply_to: Some(id),
                body: text.to_string(),
            };
            let was = self.closing_note.replace(Some(question.sender.clone()));
            let written = self.with_quote(inside.then_some(id), || {
                self.new_post_files(&note, &[], files, OWNER, None)
            });
            self.closing_note.replace(was);
            let post = written?;
            // The rest of an unsettled thread may hold posts the owner has not read.
            if !inside && self.topic(id)?.needs(OWNER).is_none() {
                self.mark_read(id, post.id)?;
            }
            Ok(post)
        })
    }

    /// Start whom the note `post` closes a question for, and no other
    /// subscriber of its thread: the `asker`, or for a question `yardd`
    /// asked the role that reads the owner's reply to it.
    pub(in crate::store) fn start_for_close_note(
        &self,
        post: &Post,
        asker: &str,
    ) -> Result<(), StoreError> {
        let Some(root) = post.topic else {
            return Ok(());
        };
        let root = self.post(root)?;
        let role = match asker == YARDD {
            true => self.yardd_reader(&root)?,
            false => asker.to_string(),
        };
        self.wake_on_post(post, Some(&role))?;
        if self.activating(&role).is_some() && self.attached_live(root.id)?.is_none() {
            let subject = Subject::of(SubjectKind::Topic, Some(root.id));
            self.caused_by(post, || {
                self.queue_activation(
                    &role,
                    subject,
                    root.ticket,
                    self.owner_post_uncapped(Some(post), None)?,
                    YARDD,
                )
            })?;
        }
        Ok(())
    }

    /// [`CLOSE_LINE`] when `post` is the note the owner closed a question
    /// with: the owner's first post in the thread after that resolution, or
    /// the first replying to a question inside the thread after its own.
    pub fn close_line(&self, post: &Post) -> Result<Option<&'static str>, StoreError> {
        let (true, Some(root)) = (
            post.sender == OWNER && post.kind == PostKind::Post,
            post.topic,
        ) else {
            return Ok(None);
        };
        let note: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM posts
                 WHERE topic = ?1 AND sender = ?4 AND kind = 'post' AND id > (
                     SELECT id FROM posts
                     WHERE topic = ?1 AND kind = 'event' AND sender = ?5
                       AND reply_to = ?1 AND detail = ?2 AND body = ?3)
                 ORDER BY id LIMIT 1",
                rusqlite::params![root, RESOLVED_DETAIL, CLOSED_WITH_NOTE, OWNER, YARDD],
                |row| row.get(0),
            )
            .optional()?;
        if note == Some(post.id) {
            return Ok(Some(CLOSE_LINE));
        }
        let note: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM posts
                 WHERE topic = ?1 AND sender = ?4 AND kind = 'post' AND reply_to = ?3 AND id > (
                     SELECT id FROM posts
                     WHERE topic = ?1 AND kind = 'event' AND sender = ?5
                       AND reply_to = ?3 AND detail = ?2)
                 ORDER BY id LIMIT 1",
                rusqlite::params![
                    root,
                    QuestionState::ClosedWithNote.detail(),
                    post.reply_to,
                    OWNER,
                    YARDD
                ],
                |row| row.get(0),
            )
            .optional()?;
        Ok((note == Some(post.id)).then_some(CLOSE_LINE))
    }

    /// Put [`CLOSE_LINE`] before the words of each of `posts` that closed a
    /// question, for `yard read` to print. Nothing stored changes.
    pub fn mark_close_notes<'a>(
        &self,
        posts: impl IntoIterator<Item = &'a mut Post>,
    ) -> Result<(), StoreError> {
        for post in posts {
            if let Some(line) = self.close_line(post)? {
                post.body = format!("{line}\n{}", post.body);
            }
        }
        Ok(())
    }
}
