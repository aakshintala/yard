//! A review pass's notes, posted on the PR (review-rounds.md, section 1j;
//! D-554-1). A note is a finding the reviewer judged not blocking: it is kept
//! in the store with the ticket for the retro pass, never goes to a fix round
//! and never holds the merge. Each pass posts one summary comment listing its
//! new notes; a pass with none posts nothing, and a note already on the PR in
//! an earlier pass's comment (the same text, which names the file and line)
//! is not posted again. What is on the PR is read from the PR, so a note
//! whose post failed is posted by the next pass that repeats it. The post
//! comes before the review is recorded, so a stop after the record never
//! loses it. A review that ran before the PR existed (the default pipeline
//! reviews before its first push) posts its notes when `publish` opens the
//! PR, under its own job's marker, so a retry edits the comment.

use super::{Conductor, ConductorError};
use crate::conductor::event::Event;
use crate::ports::github::GitHub;
use crate::store::{Cause, EventKey, FindingState, Ticket};
use crate::types::{IssueNumber, JobId, PrNumber};

/// What every notes comment's marker starts with.
const MARKER_PREFIX: &str = "<!-- yard:review-notes ";

/// The comment marker of review job `job`'s notes: one comment per pass,
/// however many times the post is retried.
pub(crate) fn notes_marker(job: JobId) -> String {
    format!("{MARKER_PREFIX}{} -->", job.0)
}

/// The summary comment of `notes`, one line each.
pub(crate) fn notes_body(notes: &[&str]) -> String {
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
    /// Post the new notes of review job `job` on `ticket`'s PR, when it has one.
    /// Best effort: a post that fails is logged and fails no step, since a
    /// note never holds the merge.
    pub(super) fn post_notes(
        &self,
        ticket: &Ticket,
        pr: Option<PrNumber>,
        job: JobId,
        notes: &[(String, Cause)],
    ) -> Result<(), ConductorError> {
        self.deliver_notes(ticket, pr, job, notes, false)
    }

    /// [`Self::post_notes`]; with `strict` a post that fails fails the call,
    /// so a caller that records its own progress after it can try again.
    fn deliver_notes(
        &self,
        ticket: &Ticket,
        pr: Option<PrNumber>,
        job: JobId,
        notes: &[(String, Cause)],
        strict: bool,
    ) -> Result<(), ConductorError> {
        let Some(pr) = pr else {
            return Ok(());
        };
        if notes.is_empty() {
            return Ok(());
        }
        let github = self.code_host.for_ticket(ticket.id);
        let issue = IssueNumber(pr.0);
        // Posted already: the notes in the PR's own notes comments.
        let earlier: Vec<String> = github
            .issue_comments(&ticket.repo, issue)
            .unwrap_or_default()
            .iter()
            .filter(|comment| comment.body.starts_with(MARKER_PREFIX))
            .flat_map(|comment| comment.body.lines())
            .filter_map(|line| line.strip_prefix("- "))
            .map(str::to_string)
            .collect();
        let mut new: Vec<&str> = Vec::new();
        for (note, _) in notes {
            if !earlier.contains(&note.replace('\n', " ")) && !new.contains(&note.as_str()) {
                new.push(note);
            }
        }
        if new.is_empty() {
            return Ok(());
        }
        if let Err(error) =
            github.upsert_comment(&ticket.repo, issue, &notes_marker(job), &notes_body(&new))
        {
            if strict {
                return Err(error.into());
            }
            eprintln!("{}: review notes not posted: {error}", ticket.id);
        }
        Ok(())
    }

    /// Post on `ticket`'s new PR `pr` the notes of every review recorded
    /// before it, one comment per review job: those reviews had no PR to
    /// post on. A note already on the PR is not posted again. A post that fails
    /// fails the step, so `pr.opened` is not recorded and the step runs again.
    pub(super) fn post_earlier_notes(
        &self,
        ticket: &Ticket,
        pr: PrNumber,
    ) -> Result<(), ConductorError> {
        let findings = self.store.findings(ticket.id)?;
        let mut reviews: Vec<_> = findings
            .iter()
            .filter(|finding| finding.state == FindingState::Noted)
            .map(|finding| finding.review)
            .collect();
        reviews.sort_unstable();
        reviews.dedup();
        let mut rows = Vec::new();
        for review in reviews {
            rows.extend(self.store.events_keyed(
                ticket.id,
                &["review.done"],
                EventKey::Review,
                review.0,
            )?);
        }
        rows.sort_by_key(|row| row.seq);
        let mut jobs: Vec<(JobId, Vec<(String, Cause)>)> = Vec::new();
        for row in rows {
            let Ok(Event::Reviewed { job, review, .. }) = Event::from_row(&row) else {
                continue;
            };
            let notes: Vec<(String, Cause)> = findings
                .iter()
                .filter(|finding| finding.review == review && finding.state == FindingState::Noted)
                .map(|finding| (finding.body.clone(), finding.cause))
                .collect();
            if !notes.is_empty() {
                jobs.push((job, notes));
            }
        }
        for (job, notes) in jobs {
            self.deliver_notes(ticket, Some(pr), job, &notes, true)?;
        }
        Ok(())
    }
}
