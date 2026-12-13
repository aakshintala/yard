//! A review pass's notes, posted on the PR (review-rounds.md, section 1j;
//! D-554-1). A note is a finding the reviewer judged not blocking: it is kept
//! in the store with the ticket for the retro pass, never goes to a fix round
//! and never holds the merge. Each pass posts one summary comment listing its
//! new notes; a pass with none posts nothing, and a note an earlier pass on
//! the ticket already posted (the same text, which names the file and line)
//! is not posted again.

use super::{Conductor, ConductorError};
use crate::ports::github::GitHub;
use crate::store::{Cause, Ticket};
use crate::types::{IssueNumber, PrNumber, ReviewId};

/// The comment marker of review `review`'s notes: one comment per pass,
/// however many times the post is retried.
pub fn notes_marker(review: ReviewId) -> String {
    format!("<!-- yard:review-notes {} -->", review.0)
}

/// The summary comment of `notes`, one line each.
pub fn notes_body(notes: &[&str]) -> String {
    let mut body = String::from(
        "Review notes: not blocking, so not sent back as fixes and not holding the merge. \
         Kept for the retro pass.\n",
    );
    for note in notes {
        body.push_str(&format!("\n- {}", note.replace('\n', " ")));
    }
    body
}

impl Conductor<'_> {
    /// Post review `review`'s new notes on `ticket`'s PR, when it has one.
    /// Best effort: a post that fails is logged and fails no step, since a
    /// note never holds the merge.
    pub(super) fn post_notes(
        &self,
        ticket: &Ticket,
        pr: Option<PrNumber>,
        review: ReviewId,
        notes: &[(String, Cause)],
    ) -> Result<(), ConductorError> {
        let Some(pr) = pr else {
            return Ok(());
        };
        if notes.is_empty() {
            return Ok(());
        }
        let earlier = self.store.earlier_notes(ticket.id, review)?;
        let mut new: Vec<&str> = Vec::new();
        for (note, _) in notes {
            if !earlier.contains(note) && !new.contains(&note.as_str()) {
                new.push(note);
            }
        }
        if new.is_empty() {
            return Ok(());
        }
        let github = self.github.for_ticket(ticket.id);
        if let Err(error) = github.upsert_comment(
            &ticket.repo,
            IssueNumber(pr.0),
            &notes_marker(review),
            &notes_body(&new),
        ) {
            eprintln!("{}: review notes not posted: {error}", ticket.id);
        }
        Ok(())
    }
}
