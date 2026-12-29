//! Reviews and their findings.
//!
//! Holds: Reviews and findings. A finding's severity (`findings.severity`,
//! migration `202612131500_finding_severity`: `blocks`, `note`, or NULL on a
//! finding from before it, read as `blocks`) and a review's notes are in
//! `src/store/severity.rs`; the conductor posts the notes from
//! `src/conductor/drive/notes.rs`.
//!
//! Edit it for: Review records.

use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::severity::{Marks, Severity};
use super::{Decision, DecisionKind, EventRow, Held, NewTicket, Store, StoreError, parsed, text};
use crate::types::{CommitSha, FindingId, JobId, ReviewId, TicketId};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewKind {
    /// The Standards and Spec review.
    #[default]
    Code,
    Behaviour,
    /// The findings a scoped verify added: new defects the fix diff itself
    /// introduced.
    Verify,
    /// The review of how a merge of main that git does not reproduce was
    /// resolved (`merge.resolved`).
    Merge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingState {
    Open,
    /// Fixed, or refuted with evidence a verify accepted.
    Closed,
    /// Closed with no fix while its ticket fixes a red main: the finding
    /// was right, and a follow-up ticket carries it (order.md, Amendment
    /// 2026-12-12). It counts no review miss.
    Deferred,
    /// Raised by a review a later review of the same kind, node and head
    /// did not raise again: that newer review is the open set of its head
    /// and node (review-rounds.md, section 1i). It counts no review miss.
    Superseded,
    /// A finding the reviewer gave the severity `note`: posted on the PR
    /// and kept here for the retro pass, never sent to a fix nor holding
    /// the merge (review-rounds.md, section 1j).
    Noted,
}

/// Why a finding exists. Stored in `findings.cause`; NULL there, from a
/// finding recorded before the column, reads as [`Cause::Implementation`].
/// A review may give only [`Cause::REVIEW`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    /// The change is wrong.
    #[default]
    Implementation,
    /// A fix round broke it.
    Regression,
    /// A scoped verify saw it on a line the ticket's branch adds or changes
    /// against its merge-base, outside the fix round's diff: a review miss,
    /// kept on the ticket for its next fix round (t-1034).
    Branch,
    /// The ticket or a design document does not settle it.
    SpecGap,
    /// The code is right; a test is missing or would pass on broken code.
    TestGap,
    /// The host or a tool failed, not the change.
    Environment,
    /// The defect predates the change.
    Older,
    /// The reviewer is wrong; a role settled it.
    Disputed,
}

impl Cause {
    /// The causes a review may give a finding.
    pub(crate) const REVIEW: [Cause; 3] = [Cause::Implementation, Cause::SpecGap, Cause::TestGap];
    /// The causes a verify may change a finding's cause to in its `causes`.
    /// It gives `older` by listing the finding in `preexisting`, and
    /// `regression` to each finding it adds.
    pub(crate) const VERIFY: [Cause; 4] = [
        Cause::Implementation,
        Cause::SpecGap,
        Cause::TestGap,
        Cause::Environment,
    ];
}

/// The event a deferred finding appends to its ticket's record.
pub const FINDING_DEFERRED: &str = "finding.deferred";

/// The causes a verify set, by finding id: what `verify.done` carries.
pub type Causes = std::collections::BTreeMap<FindingId, Cause>;

impl std::fmt::Display for Cause {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.serialize(f)
    }
}

/// The findings a verify raised, on `commit` by `job`.
#[derive(Debug, Clone, Copy)]
pub struct NewFindings<'a> {
    pub commit: &'a CommitSha,
    pub job: JobId,
    /// As [`Verdict::new`].
    pub new: &'a [String],
    /// As [`Verdict::blocks_main`].
    pub blocks_main: &'a [usize],
    /// As [`Verdict::branch`].
    pub branch: &'a [String],
}

/// What a scoped verify answered, as [`Store::record_verify`] records it.
#[derive(Debug, Clone, Copy)]
pub struct Verdict<'a> {
    pub(crate) commit: &'a CommitSha,
    pub(crate) job: JobId,
    /// The findings the verify was sent: those it leaves out of `open` close.
    pub(crate) sent: &'a [FindingId],
    pub(crate) open: &'a [FindingId],
    /// Of `open`, those held for surveyor.
    pub(crate) surveyor: &'a [FindingId],
    /// New P1 findings on lines the fix diff added or changed: each takes
    /// the cause `regression`.
    pub(crate) new: &'a [String],
    /// The places in `new` of those marked `blocks_main` (t-683).
    pub(crate) blocks_main: &'a [usize],
    /// Findings about behaviour this change did not introduce: each closes,
    /// takes the cause `older` and gets a ticket of its own.
    pub(crate) preexisting: &'a [(FindingId, NewTicket)],
    /// Findings whose cause the verify changed, with the new cause.
    pub(crate) causes: &'a [(FindingId, Cause)],
    /// Defects the verify saw in code the fix did not touch: each is filed
    /// as a ticket, once per text across every record.
    pub(crate) elsewhere: &'a [(String, NewTicket)],
    /// Defects the verify saw outside the fix diff, on lines the ticket's
    /// branch adds or changes: each is a new open finding with the cause
    /// `branch` (t-1034).
    pub(crate) branch: &'a [String],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub id: FindingId,
    pub(crate) review: ReviewId,
    pub body: String,
    pub state: FindingState,
    /// NULL in the store reads as [`Cause::Implementation`].
    pub cause: Cause,
    /// The reviewer said the change does not fix its repo's red main.
    pub(crate) blocks_main: bool,
    /// Its review's brief did not ask about red main, so `blocks_main` was
    /// never assessed: it is not deferred for a red main.
    pub(crate) unasked: bool,
    /// The follow-up ticket a deferred finding was filed as.
    pub(crate) follow_up: Option<TicketId>,
}

/// The cause in column `index`: NULL reads as [`Cause::Implementation`].
fn cause(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<Cause> {
    match row.get_ref(index)? {
        rusqlite::types::ValueRef::Null => Ok(Cause::Implementation),
        _ => parsed(row, index),
    }
}

impl Store {
    /// Record a review of `commit`, one open finding per entry of `findings`
    /// with its cause,
    /// and the event `event` builds from their ids: one transaction under the
    /// claim, so the record never shows a review without its findings or
    /// findings without their review. A review with no findings approves.
    #[cfg(test)]
    pub(crate) fn record_review(
        &self,
        held: Held<'_>,
        kind: ReviewKind,
        commit: &CommitSha,
        job: JobId,
        findings: &[(String, Cause)],
        event: impl FnOnce(ReviewId, &[FindingId]) -> Result<(String, Value), serde_json::Error>,
    ) -> Result<(ReviewId, Vec<FindingId>), StoreError> {
        let marks = Marks::default();
        self.record_review_marked(held, kind, commit, job, findings, marks, event)
    }

    /// [`Store::record_review`], with `marks`: the findings at the places in
    /// `blocks_main` say the change does not fix red main, and each of
    /// `notes` is recorded with the severity `note` and the state
    /// [`FindingState::Noted`], never open. `findings` are the blocking ones,
    /// and only their ids reach `event`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record_review_marked(
        &self,
        held: Held<'_>,
        kind: ReviewKind,
        commit: &CommitSha,
        job: JobId,
        findings: &[(String, Cause)],
        marks: Marks<'_>,
        event: impl FnOnce(ReviewId, &[FindingId]) -> Result<(String, Value), serde_json::Error>,
    ) -> Result<(ReviewId, Vec<FindingId>), StoreError> {
        let (blocks_main, notes) = (marks.blocks_main, marks.notes);
        let unasked = i64::from(marks.unasked);
        let open = text(&FindingState::Open)?;
        let noted = text(&FindingState::Noted)?;
        let (blocks, note) = (text(&Severity::Blocks)?, text(&Severity::Note)?);
        let kind = text(&kind)?;
        self.while_held(held, || {
            let review: i64 = self.conn.query_row(
                "INSERT INTO reviews (ticket_id, kind, commit_id, job_id, at)
                 VALUES (?1, ?2, ?3, ?4, ?5) RETURNING id",
                params![held.ticket.0, kind, commit.0, job.0, self.now().0],
                |row| row.get(0),
            )?;
            let mut ids = Vec::with_capacity(findings.len());
            for (n, (body, cause)) in findings.iter().enumerate() {
                let (main, cause) = (i64::from(blocks_main.contains(&n)), text(cause)?);
                let id = self.conn.query_row(
                    "INSERT INTO findings
                         (review_id, body, state, cause, blocks_main, unasked, severity)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) RETURNING id",
                    params![review, body, open, cause, main, unasked, blocks],
                    |row| row.get(0),
                )?;
                ids.push(FindingId(id));
            }
            for (body, cause) in notes {
                self.conn.execute(
                    "INSERT INTO findings (review_id, body, state, cause, severity)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![review, body, noted, text(cause)?, note],
                )?;
            }
            let (name, payload) = event(ReviewId(review), &ids)?;
            self.supersede(held.ticket, &name, &payload)?;
            self.append_event(held.ticket, &name, &payload)?;
            Ok((ReviewId(review), ids))
        })
    }

    /// Before the review event `name` with `payload` is appended: close as
    /// [`FindingState::Superseded`] each open finding the ticket's newest
    /// earlier `review.done` of the same kind, node and head raised that
    /// this review did not (review-rounds.md, section 1i). The fold reads
    /// the same rule from the events (`Facts::supersede`). A review from
    /// before the ticket's newest `ticket.placed` is not earlier for this:
    /// its open findings stay open (t-1773).
    fn supersede(&self, ticket: TicketId, name: &str, payload: &Value) -> Result<(), StoreError> {
        let Some(now) = super::supersede::review_of(name, payload) else {
            return Ok(());
        };
        let rows = self.events(ticket)?;
        let placed = rows.iter().rposition(|row| row.name == "ticket.placed");
        let earlier: Vec<super::supersede::Raised> = rows[placed.map_or(0, |at| at + 1)..]
            .iter()
            .filter_map(|row| super::supersede::review_of(&row.name, &row.payload))
            .collect();
        super::supersede::close_superseded(&self.conn, &earlier, &now)
    }
    /// A ticket's open findings, oldest first.
    pub fn open_findings(&self, ticket: TicketId) -> Result<Vec<Finding>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT findings.id, review_id, body, state, cause, blocks_main, follow_up, unasked
             FROM findings JOIN reviews ON reviews.id = findings.review_id
             WHERE reviews.ticket_id = ?1 AND state = ?2 ORDER BY findings.id",
        )?;
        let findings = statement
            .query_map(params![ticket.0, text(&FindingState::Open)?], |row| {
                Ok(Finding {
                    id: FindingId(row.get(0)?),
                    review: ReviewId(row.get(1)?),
                    body: row.get(2)?,
                    state: parsed(row, 3)?,
                    cause: cause(row, 4)?,
                    blocks_main: row.get::<_, i64>(5)? != 0,
                    follow_up: row.get::<_, Option<i64>>(6)?.map(TicketId),
                    unasked: row.get::<_, i64>(7)? != 0,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(findings)
    }

    /// How many of the ticket's findings are open and how many are not,
    /// across every round. Notes are neither: they are never resolved.
    pub(crate) fn finding_counts(&self, ticket: TicketId) -> Result<(i64, i64), StoreError> {
        let (open, noted) = (text(&FindingState::Open)?, text(&FindingState::Noted)?);
        Ok(self.conn.query_row(
            "SELECT COALESCE(SUM(state = ?2), 0), COALESCE(SUM(state != ?2), 0)
             FROM findings JOIN reviews ON reviews.id = findings.review_id
             WHERE reviews.ticket_id = ?1 AND state != ?3",
            params![ticket.0, open, noted],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }

    /// The findings named by `ids` that belong to the ticket, open or closed,
    /// oldest first.
    pub(crate) fn findings_named(
        &self,
        ticket: TicketId,
        ids: &[FindingId],
    ) -> Result<Vec<Finding>, StoreError> {
        Ok(self
            .findings(ticket)?
            .into_iter()
            .filter(|finding| ids.contains(&finding.id))
            .collect())
    }

    /// Every finding of the ticket, open or closed, oldest first.
    pub fn findings(&self, ticket: TicketId) -> Result<Vec<Finding>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT findings.id, review_id, body, state, cause, blocks_main, follow_up, unasked
             FROM findings JOIN reviews ON reviews.id = findings.review_id
             WHERE reviews.ticket_id = ?1 ORDER BY findings.id",
        )?;
        let findings: Vec<Finding> = statement
            .query_map(params![ticket.0], |row| {
                Ok(Finding {
                    id: FindingId(row.get(0)?),
                    review: ReviewId(row.get(1)?),
                    body: row.get(2)?,
                    state: parsed(row, 3)?,
                    cause: cause(row, 4)?,
                    blocks_main: row.get::<_, i64>(5)? != 0,
                    follow_up: row.get::<_, Option<i64>>(6)?.map(TicketId),
                    unasked: row.get::<_, i64>(7)? != 0,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(findings)
    }

    /// Record a verify of `commit` in one transaction under the claim.
    ///
    /// Settlement is final: a finding the store already shows closed (surveyor
    /// settled it while the verify ran) is dropped from `verdict`'s open,
    /// surveyor, pre-existing and causes lists. Then: close every finding the
    /// verify was sent that it left out of `open`; set each cause the verify
    /// changed; file one ticket per pre-existing finding, once across every
    /// record, appending `finding.filed`, and give it the cause `older`; add
    /// one open finding per entry of `new` (defects on lines the fix diff
    /// changed, under a `verify` review of the job) with the cause
    /// `regression`, and one per entry of `branch` with the cause `branch`;
    /// file one ticket per `elsewhere` text no record has
    /// filed yet, appending `sighting.filed`; and append the event `event`
    /// builds from the open ids (new ones last), the surveyor ids, every
    /// cause this verify set, and the still-open ids not sent to it.
    pub(crate) fn record_verify(
        &self,
        held: Held<'_>,
        verdict: Verdict<'_>,
        event: impl FnOnce(
            &[FindingId],
            &[FindingId],
            &Causes,
            &[FindingId],
        ) -> Result<(String, Value), serde_json::Error>,
    ) -> Result<Vec<FindingId>, StoreError> {
        let state = text(&FindingState::Closed)?;
        let Verdict {
            commit,
            job,
            sent,
            new,
            blocks_main,
            preexisting,
            elsewhere,
            branch,
            ..
        } = verdict;
        let set_cause = |finding: FindingId, cause: Cause| -> Result<(), StoreError> {
            self.conn.execute(
                "UPDATE findings SET cause = ?2 WHERE id = ?1",
                params![finding.0, text(&cause)?],
            )?;
            Ok(())
        };
        self.while_held(held, || {
            let still: Vec<Finding> = self.open_findings(held.ticket)?;
            let is_open = |id: &FindingId| still.iter().any(|finding| finding.id == *id);
            let live = |ids: &[FindingId]| -> Vec<FindingId> {
                ids.iter().copied().filter(is_open).collect()
            };
            let mut kept = live(verdict.open);
            let surveyor = live(verdict.surveyor);
            // A verify that leaves an `environment` finding open ran on a
            // broken host, and the verify the unpark runs again takes its
            // place (review-rounds.md, section 1d). It then closes nothing
            // and files nothing: the replacement is sent every finding this
            // one was, so none is accepted on the broken host's word.
            let cause_of = |id: &FindingId| {
                let set = verdict.causes.iter().find(|(known, _)| known == id);
                let stored = still.iter().find(|finding| finding.id == *id);
                set.map(|(_, cause)| *cause)
                    .or(stored.map(|finding| finding.cause))
            };
            if kept
                .iter()
                .any(|id| cause_of(id) == Some(Cause::Environment))
            {
                let deferred: Vec<FindingId> = sent
                    .iter()
                    .copied()
                    .filter(|id| is_open(id) && !kept.contains(id))
                    .collect();
                kept.extend(deferred);
            }
            for finding in sent.iter().filter(|id| !kept.contains(id) && is_open(id)) {
                self.conn.execute(
                    "UPDATE findings SET state = ?2 WHERE id = ?1",
                    params![finding.0, state],
                )?;
            }
            let mut causes = Causes::new();
            for (id, cause) in verdict.causes {
                let changed = still
                    .iter()
                    .any(|finding| finding.id == *id && finding.cause != *cause);
                if changed {
                    set_cause(*id, *cause)?;
                    causes.insert(*id, *cause);
                }
            }
            let file: Vec<(i64, NewTicket)> = preexisting
                .iter()
                .filter(|(id, _)| is_open(id) && !kept.contains(id))
                .map(|(id, ticket)| (id.0, ticket.clone()))
                .collect();
            for (id, _) in &file {
                set_cause(FindingId(*id), Cause::Older)?;
                causes.insert(FindingId(*id), Cause::Older);
            }
            self.file_each(held.ticket, "finding.filed", "finding", &file)?;
            let ids = self.insert_verify_findings(
                held.ticket,
                NewFindings {
                    commit,
                    job,
                    new,
                    blocks_main,
                    branch,
                },
            )?;
            let (regressions, on_branch) = ids.split_at(new.len());
            causes.extend(regressions.iter().map(|id| (*id, Cause::Regression)));
            causes.extend(on_branch.iter().map(|id| (*id, Cause::Branch)));
            self.file_each(held.ticket, "sighting.filed", "text", elsewhere)?;
            // The verdict can close only findings it was sent. A review may
            // have raised other findings while this verify was in flight; the
            // event is the complete open set, not just the verdict's scope.
            let unsent: Vec<_> = still
                .iter()
                .map(|finding| finding.id)
                .filter(|id| !sent.contains(id))
                .collect();
            kept.extend_from_slice(&unsent);
            kept.extend_from_slice(&ids);
            let (name, payload) = event(&kept, &surveyor, &causes, &unsent)?;
            self.append_event(held.ticket, &name, &payload)?;
            Ok(ids)
        })
    }

    /// Keep what a verify that waits for a build slot, whose verdict is not
    /// recorded, saw beyond its answers, in one transaction: file a ticket
    /// per `elsewhere` text no record has, and keep its new findings,
    /// appending `event` naming them. A job's findings are kept once.
    pub fn keep_verify_findings(
        &self,
        held: Held<'_>,
        findings: NewFindings<'_>,
        elsewhere: &[(String, NewTicket)],
        event: impl FnOnce(&[FindingId]) -> Result<(String, Value), serde_json::Error>,
    ) -> Result<(), StoreError> {
        let kind = text(&ReviewKind::Verify)?;
        self.while_held(held, || {
            let kept: bool = self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM reviews WHERE job_id = ?1 AND kind = ?2)",
                params![findings.job.0, kind],
                |row| row.get(0),
            )?;
            if kept {
                return Ok(());
            }
            self.file_each(held.ticket, "sighting.filed", "text", elsewhere)?;
            let ids = self.insert_verify_findings(held.ticket, findings)?;
            if !ids.is_empty() {
                let (name, payload) = event(&ids)?;
                self.append_event(held.ticket, &name, &payload)?;
            }
            Ok(())
        })
    }

    /// Insert a verify's new findings, then its branch findings, under one
    /// review, inside the caller's transaction. Returns their ids in order.
    fn insert_verify_findings(
        &self,
        ticket: TicketId,
        findings: NewFindings<'_>,
    ) -> Result<Vec<FindingId>, StoreError> {
        let NewFindings {
            commit,
            job,
            new,
            blocks_main,
            branch,
        } = findings;
        let mut ids = Vec::with_capacity(new.len() + branch.len());
        if new.is_empty() && branch.is_empty() {
            return Ok(ids);
        }
        let open = text(&FindingState::Open)?;
        let review: i64 = self.conn.query_row(
            "INSERT INTO reviews (ticket_id, kind, commit_id, job_id, at)
             VALUES (?1, ?2, ?3, ?4, ?5) RETURNING id",
            params![
                ticket.0,
                text(&ReviewKind::Verify)?,
                commit.0,
                job.0,
                self.now().0
            ],
            |row| row.get(0),
        )?;
        // A verify's new finding is a P1 on the fix diff: it blocks. A
        // defect on the branch's own lines outside the fix diff goes to the
        // next fix round like any open finding (t-1034).
        let severity = text(&Severity::Blocks)?;
        let regression = text(&Cause::Regression)?;
        let on_branch = text(&Cause::Branch)?;
        let new = new
            .iter()
            .enumerate()
            .map(|(n, body)| (body, &regression, blocks_main.contains(&n)));
        let branch = branch.iter().map(|body| (body, &on_branch, false));
        for (body, cause, blocks) in new.chain(branch) {
            let id = self.conn.query_row(
                "INSERT INTO findings
                     (review_id, body, state, cause, blocks_main, severity)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6) RETURNING id",
                params![review, body, open, cause, i64::from(blocks), severity],
                |row| row.get(0),
            )?;
            ids.push(FindingId(id));
        }
        Ok(ids)
    }

    /// Defer open findings of a ticket that fixes a red main, under its
    /// claim, in one transaction: for each `(finding, follow-up)`, create
    /// the follow-up ticket with `milestone`, close the finding as
    /// [`FindingState::Deferred`] naming it, and append `finding.deferred`
    /// {`finding`, `ticket`} (order.md, Amendment 2026-12-12). A finding no
    /// longer open is skipped. Returns the tickets created.
    pub(crate) fn defer_findings(
        &self,
        held: Held<'_>,
        deferred: &[(FindingId, NewTicket)],
        milestone: Option<&str>,
    ) -> Result<Vec<TicketId>, StoreError> {
        let state = text(&FindingState::Deferred)?;
        self.while_held(held, || {
            let open = self.open_findings(held.ticket)?;
            let mut created = Vec::new();
            for (finding, new) in deferred {
                if !open.iter().any(|known| known.id == *finding) {
                    continue;
                }
                let ticket = self.insert_ticket(new, super::YARDD)?.id;
                if milestone.is_some() {
                    self.conn.execute(
                        "UPDATE tickets SET milestone = ?2 WHERE id = ?1",
                        params![ticket.0, milestone],
                    )?;
                }
                self.conn.execute(
                    "UPDATE findings SET state = ?2, follow_up = ?3 WHERE id = ?1",
                    params![finding.0, state, ticket.0],
                )?;
                let payload = serde_json::json!({ "finding": finding, "ticket": ticket });
                self.append_event(held.ticket, FINDING_DEFERRED, &payload)?;
                created.push(ticket);
            }
            Ok(created)
        })
    }

    /// A role settles open findings, held for surveyor or not: close them
    /// with cause [`Cause::Disputed`] and append the event with `cause:
    /// "disputed"` added, in one transaction. The role does not hold the
    /// ticket's claim, so this is not fenced by it. This releases no park:
    /// `yard settle` goes through [`Store::settle_findings_with_ruling`],
    /// whose `stop` appends `unparked` when the settle leaves no open finding
    /// on a `round_limit` or `surveyor` park, or no stuck finding on a
    /// `finding_stuck` park. Fails, writing nothing, when a finding is not an
    /// open finding of the ticket.
    pub fn settle_findings(
        &self,
        ticket: TicketId,
        findings: &[FindingId],
        name: &str,
        payload: &Value,
    ) -> Result<(), StoreError> {
        let tx = self.transaction()?;
        self.settle(ticket, findings, name, payload)?;
        tx.commit()?;
        Ok(())
    }

    /// [`Store::settle_findings`], recording `ruling`, if any, as `by`'s
    /// decision in the same transaction, so the briefs' amendments carry it.
    /// Any open finding of the ticket may be settled. `stop` reads the record
    /// in the transaction, before the settle, and whether an open finding is
    /// left after it; the row it returns, if any, is appended after `name`:
    /// the stop again, so a stop the settle does not lift stays the last
    /// record, or `unparked`, which releases one it does. A finding not open
    /// on the ticket fails with [`StoreError::NotOpen`], writing nothing.
    pub(crate) fn settle_findings_with_ruling(
        &self,
        ticket: TicketId,
        findings: &[FindingId],
        stop: impl FnOnce(&[EventRow], bool) -> Result<Option<(String, Value)>, String>,
        ruling: Option<&str>,
        by: &str,
        (name, payload): &(String, Value),
    ) -> Result<Option<Decision>, StoreError> {
        let tx = self.transaction()?;
        let left = self
            .open_findings(ticket)?
            .iter()
            .any(|finding| !findings.contains(&finding.id));
        let kept = stop(&self.events(ticket)?, left)
            .map_err(|reason| StoreError::Refused { ticket, reason })?;
        self.settle(ticket, findings, name, payload)?;
        if let Some((name, payload)) = kept {
            self.append_event(ticket, &name, &payload)?;
        }
        let record =
            |text| self.insert_decision(ticket, DecisionKind::Role, text, None, Some(by), None);
        let decision = ruling.map(record).transpose()?;
        tx.commit()?;
        Ok(decision)
    }

    /// Close `findings` with cause `disputed` and append the settle event
    /// `name` with `payload`, inside the caller's transaction: the settle
    /// of [`Store::settle_findings`] and of an unpark with a ruling.
    pub(super) fn settle(
        &self,
        ticket: TicketId,
        findings: &[FindingId],
        name: &str,
        payload: &Value,
    ) -> Result<(), StoreError> {
        let open = self.open_findings(ticket)?;
        if let Some(stray) = findings
            .iter()
            .find(|id| !open.iter().any(|finding| finding.id == **id))
        {
            return Err(StoreError::NotOpen {
                ticket,
                finding: *stray,
            });
        }
        // A settle closes a finding with no fix: a ruling that the
        // reviewer was wrong. Its cause is `disputed` from then on, and the
        // event says so, in the same transaction.
        let closed = text(&FindingState::Closed)?;
        let disputed = text(&Cause::Disputed)?;
        for finding in findings {
            self.conn.execute(
                "UPDATE findings SET state = ?2, cause = ?3 WHERE id = ?1",
                params![finding.0, closed, disputed],
            )?;
        }
        let mut payload = payload.clone();
        if let Value::Object(fields) = &mut payload {
            fields.insert("cause".to_string(), Value::String(disputed));
        }
        self.append_event(ticket, name, &payload)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::ports::job_runner::JobKind;
    use crate::store::testing::{new_ticket, store, ticket};

    const LEASE: Duration = Duration::from_secs(60);

    fn held(ticket: TicketId) -> Held<'static> {
        Held {
            ticket,
            holder: "lane-a",
            lease: LEASE,
        }
    }

    /// Findings that each give the cause `implementation`.
    fn causeless(texts: &[&str]) -> Vec<(String, Cause)> {
        texts
            .iter()
            .map(|text| (text.to_string(), Cause::Implementation))
            .collect()
    }

    fn reviewed(review: ReviewId, findings: &[FindingId]) -> serde_json::Result<(String, Value)> {
        let payload = json!({"review": review, "findings": findings});
        Ok(("review.done".to_string(), payload))
    }

    #[test]
    fn findings_stay_open_until_a_verify_closes_them() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let other = ticket(&store, "other", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Review).unwrap().id;
        let commit = CommitSha("c1".to_string());
        let bodies = [
            ("off by one".to_string(), Cause::Implementation),
            ("missing test".to_string(), Cause::TestGap),
        ];
        store.claim(id, "lane-a", LEASE).unwrap();
        store.claim(other, "lane-a", LEASE).unwrap();

        let (review, findings) = store
            .record_review(held(id), ReviewKind::Code, &commit, job, &bodies, reviewed)
            .unwrap();
        let (_, none) = store
            .record_review(
                held(other),
                ReviewKind::Behaviour,
                &commit,
                job,
                &[],
                reviewed,
            )
            .unwrap();

        assert_eq!(none, Vec::new());
        assert_eq!(findings.len(), 2);
        assert_eq!(store.open_findings(other).unwrap(), Vec::new());

        // The review's event went in with it and carries the ids it made.
        let events = store.events(id).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].payload,
            json!({"review": review, "findings": findings})
        );

        let new = ["fix leaks a handle".to_string()];
        let verdict = Verdict {
            commit: &commit,
            job,
            sent: &findings,
            open: &findings[1..],
            surveyor: &[],
            blocks_main: &[],
            new: &new,
            preexisting: &[],
            causes: &[],
            elsewhere: &[],
            branch: &[],
        };
        let added = store.record_verify(held(id), verdict, verified).unwrap();
        let open = store.open_findings(id).unwrap();
        assert_eq!(
            open[0],
            Finding {
                id: findings[1],
                review,
                body: "missing test".to_string(),
                state: FindingState::Open,
                cause: Cause::TestGap,
                blocks_main: false,
                unasked: false,
                follow_up: None,
            }
        );
        // The verify's new finding is open and its event carries the id.
        assert_eq!(open.len(), 2);
        assert_eq!(
            (open[1].id, open[1].body.as_str()),
            (added[0], "fix leaks a handle")
        );
        let events = store.events(id).unwrap();
        assert_eq!(
            events[1].payload,
            json!({
                "open": [findings[1], added[0]],
                "surveyor": [],
                "causes": {added[0].to_string(): "regression"},
            })
        );

        // Surveyor settles the new one; a finding that is not open is refused
        // and nothing is written.
        let refused = store.settle_findings(id, &[findings[0]], "findings.settled", &json!({}));
        assert!(matches!(refused, Err(StoreError::NotOpen { .. })));
        store
            .settle_findings(id, &added, "findings.settled", &json!({}))
            .unwrap();
        assert_eq!(store.open_findings(id).unwrap().len(), 1);
        assert_eq!(store.events(id).unwrap().len(), 3);
    }

    /// A second review of one head and node supersedes the first's findings;
    /// a review of another head closes none (review-rounds.md, section 1i).
    #[test]
    fn a_rereview_of_one_head_and_node_supersedes_the_earlier_findings() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Review).unwrap().id;
        store.claim(id, "lane-a", LEASE).unwrap();
        let review = |commit: &str, bodies: &[&str]| {
            let commit = CommitSha(commit.to_string());
            store
                .record_review(
                    held(id),
                    ReviewKind::Code,
                    &commit,
                    job,
                    &causeless(bodies),
                    |review, ids| {
                        crate::conductor::Event::Reviewed {
                            job,
                            review,
                            commit: commit.clone(),
                            findings: ids.to_vec(),
                            kind: ReviewKind::Code,
                            causes: vec![Cause::Implementation; ids.len()],
                            node: None,
                        }
                        .to_row()
                    },
                )
                .unwrap()
                .1
        };
        let first = review("c1", &["off by one", "missing test"]);
        review("c1", &[]);
        assert_eq!(store.open_findings(id).unwrap(), Vec::new());
        let states: Vec<FindingState> = store
            .findings_named(id, &first)
            .unwrap()
            .into_iter()
            .map(|finding| finding.state)
            .collect();
        assert_eq!(states, [FindingState::Superseded, FindingState::Superseded]);

        // At another head the earlier findings stay open.
        let kept = review("c2", &["leaks a handle"]);
        review("c3", &[]);
        let open: Vec<FindingId> = store
            .open_findings(id)
            .unwrap()
            .iter()
            .map(|finding| finding.id)
            .collect();
        assert_eq!(open, kept);
    }

    fn record_at(
        store: &Store,
        id: TicketId,
        job: JobId,
        commit: &str,
        bodies: &[&str],
    ) -> Vec<FindingId> {
        let commit = CommitSha(commit.to_string());
        store
            .record_review(
                held(id),
                ReviewKind::Code,
                &commit,
                job,
                &causeless(bodies),
                |review, ids| {
                    crate::conductor::Event::Reviewed {
                        job,
                        review,
                        commit: commit.clone(),
                        findings: ids.to_vec(),
                        kind: ReviewKind::Code,
                        causes: vec![Cause::Implementation; ids.len()],
                        node: None,
                    }
                    .to_row()
                },
            )
            .unwrap()
            .1
    }

    fn open_ids(store: &Store, id: TicketId) -> Vec<FindingId> {
        let open = store.open_findings(id).unwrap();
        open.iter().map(|finding| finding.id).collect()
    }

    /// Reviews A (c1, finding), B (c2), C (c1, none): C supersedes A's
    /// finding although B came between; B's findings stay open.
    #[test]
    fn returning_to_an_earlier_head_supersedes_that_heads_review() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Review).unwrap().id;
        store.claim(id, "lane-a", LEASE).unwrap();
        record_at(&store, id, job, "c1", &["a"]);
        let b = record_at(&store, id, job, "c2", &["b"]);
        record_at(&store, id, job, "c1", &[]);
        assert_eq!(open_ids(&store, id), b);
    }

    /// A verify sent a finding a clean re-review then superseded leaves it
    /// `superseded`, not `closed`.
    #[test]
    fn a_verify_completing_after_supersession_keeps_the_superseded_state() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Review).unwrap().id;
        store.claim(id, "lane-a", LEASE).unwrap();
        let sent = record_at(&store, id, job, "c1", &["a"]);
        record_at(&store, id, job, "c1", &[]);
        let commit = CommitSha("c1".to_string());
        let verdict = Verdict {
            commit: &commit,
            job,
            sent: &sent,
            open: &[],
            surveyor: &[],
            blocks_main: &[],
            new: &[],
            preexisting: &[],
            causes: &[],
            elsewhere: &[],
            branch: &[],
        };
        store.record_verify(held(id), verdict, verified).unwrap();
        let state = store.findings_named(id, &sent).unwrap()[0].state;
        assert_eq!(state, FindingState::Superseded);
    }

    /// Each finding keeps the cause its review gave it; a verify's new
    /// finding takes `regression`.
    #[test]
    fn a_review_records_each_findings_cause() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Review).unwrap().id;
        let commit = CommitSha("c1".to_string());
        let bodies = [
            ("a.rs:1: wrong".to_string(), Cause::Implementation),
            ("which flag?".to_string(), Cause::SpecGap),
        ];
        store.claim(id, "lane-a", LEASE).unwrap();
        let (_, findings) = store
            .record_review(held(id), ReviewKind::Code, &commit, job, &bodies, reviewed)
            .unwrap();
        let causes: Vec<Option<String>> = findings
            .iter()
            .map(|finding| {
                store
                    .conn
                    .query_row(
                        "SELECT cause FROM findings WHERE id = ?1",
                        params![finding.0],
                        |row| row.get(0),
                    )
                    .unwrap()
            })
            .collect();
        assert_eq!(
            causes,
            [
                Some("implementation".to_string()),
                Some("spec_gap".to_string())
            ]
        );
        let read: Vec<Cause> = store
            .findings_named(id, &findings)
            .unwrap()
            .iter()
            .map(|finding| finding.cause)
            .collect();
        assert_eq!(read, [Cause::Implementation, Cause::SpecGap]);

        let new = ["fix leaks a handle".to_string()];
        let verdict = Verdict {
            commit: &commit,
            job,
            sent: &findings,
            open: &findings,
            surveyor: &[],
            blocks_main: &[],
            new: &new,
            preexisting: &[],
            causes: &[],
            elsewhere: &[],
            branch: &[],
        };
        let added = store.record_verify(held(id), verdict, verified).unwrap();
        let stored: Option<String> = store
            .conn
            .query_row(
                "SELECT cause FROM findings WHERE id = ?1",
                params![added[0].0],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored.as_deref(), Some("regression"));
        let open = store.open_findings(id).unwrap();
        assert_eq!(open[2].cause, Cause::Regression);
    }

    /// A finding recorded before the column has no cause and reads as
    /// `implementation`.
    #[test]
    fn a_finding_with_no_cause_reads_as_implementation() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Review).unwrap().id;
        store.claim(id, "lane-a", LEASE).unwrap();
        let (_, findings) = store
            .record_review(
                held(id),
                ReviewKind::Code,
                &CommitSha("c1".to_string()),
                job,
                &[("a.rs:1: wrong".to_string(), Cause::TestGap)],
                reviewed,
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE findings SET cause = NULL WHERE id = ?1",
                params![findings[0].0],
            )
            .unwrap();
        assert_eq!(
            store.open_findings(id).unwrap()[0].cause,
            Cause::Implementation
        );
    }

    /// The stored cause of each of `ids`, as the column holds it.
    fn stored_causes(store: &Store, ids: &[FindingId]) -> Vec<Option<String>> {
        ids.iter()
            .map(|id| {
                store
                    .conn
                    .query_row(
                        "SELECT cause FROM findings WHERE id = ?1",
                        params![id.0],
                        |row| row.get(0),
                    )
                    .unwrap()
            })
            .collect()
    }

    /// A verify that changes one finding's cause and leaves another's records
    /// only the change; a pre-existing finding takes `older` and a new one
    /// `regression`, in the column and in `verify.done`. A cause for a finding
    /// settled while the verify ran is dropped, and so is one that names the
    /// cause the finding already has.
    #[test]
    fn a_verify_records_each_cause_it_sets_and_only_those() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Review).unwrap().id;
        let commit = CommitSha("c1".to_string());
        let bodies = causeless(&["changed", "stands", "older", "settled", "same"]);
        store.claim(id, "lane-a", LEASE).unwrap();
        let (_, findings) = store
            .record_review(held(id), ReviewKind::Code, &commit, job, &bodies, reviewed)
            .unwrap();
        let [changed, stands, older, settled, same] = findings[..] else {
            panic!("five findings")
        };
        store
            .settle_findings(id, &[settled], "findings.settled", &json!({}))
            .unwrap();

        let new = ["a.rs:9: the fix leaks a handle".to_string()];
        let filed = [(older, new_ticket("Pre-existing: older", &[]))];
        let causes = [
            (changed, Cause::TestGap),
            (settled, Cause::Environment),
            (same, Cause::Implementation),
        ];
        let open = [changed, stands, same];
        let verdict = Verdict {
            commit: &commit,
            job,
            sent: &findings,
            open: &open,
            surveyor: &[],
            blocks_main: &[],
            new: &new,
            preexisting: &filed,
            causes: &causes,
            elsewhere: &[],
            branch: &[],
        };
        let added = store.record_verify(held(id), verdict, verified).unwrap();

        let column = stored_causes(&store, &[changed, stands, older, settled, same, added[0]]);
        let word = |w: &str| Some(w.to_string());
        assert_eq!(
            column,
            [
                word("test_gap"),
                word("implementation"),
                word("older"),
                word("disputed"),
                word("implementation"),
                word("regression"),
            ]
        );
        let done = store.events(id).unwrap().pop().unwrap();
        assert_eq!(done.name, "verify.done");
        assert_eq!(
            done.payload["causes"],
            json!({
                changed.to_string(): "test_gap",
                older.to_string(): "older",
                added[0].to_string(): "regression",
            })
        );

        // A verify that sets no cause writes no `causes`.
        let verdict = Verdict {
            commit: &commit,
            job,
            sent: &open,
            open: &open,
            surveyor: &[],
            blocks_main: &[],
            new: &[],
            preexisting: &[],
            causes: &[],
            elsewhere: &[],
            branch: &[],
        };
        store.record_verify(held(id), verdict, verified).unwrap();
        let done = store.events(id).unwrap().pop().unwrap();
        assert_eq!(done.payload.get("causes"), None);
    }

    /// A verify that leaves a finding open as `environment` ran on a broken
    /// host: it closes none of the findings it was sent and files none, so
    /// the verify the unpark runs again is sent them all.
    #[test]
    fn a_verify_that_leaves_an_environment_finding_open_closes_nothing() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Review).unwrap().id;
        let commit = CommitSha("c1".to_string());
        let bodies = causeless(&["host", "fixed", "older"]);
        store.claim(id, "lane-a", LEASE).unwrap();
        let (_, findings) = store
            .record_review(held(id), ReviewKind::Code, &commit, job, &bodies, reviewed)
            .unwrap();
        let [host, fixed, older] = findings[..] else {
            panic!("three findings")
        };
        let filed = [(older, new_ticket("Pre-existing: older", &[]))];
        let verdict = Verdict {
            commit: &commit,
            job,
            sent: &findings,
            open: &[host],
            surveyor: &[],
            blocks_main: &[],
            new: &[],
            preexisting: &filed,
            causes: &[(host, Cause::Environment)],
            elsewhere: &[],
            branch: &[],
        };
        store.record_verify(held(id), verdict, verified).unwrap();

        let open: Vec<FindingId> = store
            .open_findings(id)
            .unwrap()
            .iter()
            .map(|finding| finding.id)
            .collect();
        assert_eq!(open, [host, fixed, older]);
        let events = store.events(id).unwrap();
        assert!(!events.iter().any(|e| e.name == "finding.filed"));
        let done = events.last().unwrap();
        assert_eq!(done.payload["open"], json!([host, fixed, older]));

        // Once the host's cause is gone the verify closes what it did not keep.
        let verdict = Verdict {
            commit: &commit,
            job,
            sent: &findings,
            open: &[],
            surveyor: &[],
            blocks_main: &[],
            new: &[],
            preexisting: &[],
            causes: &[(host, Cause::Implementation)],
            elsewhere: &[],
            branch: &[],
        };
        store.record_verify(held(id), verdict, verified).unwrap();
        assert_eq!(store.open_findings(id).unwrap(), Vec::new());
    }

    /// A defect a verify saw elsewhere is filed as a ticket with
    /// `sighting.filed`, once per text across every record.
    #[test]
    fn the_same_defect_seen_elsewhere_in_two_verifies_files_one_ticket() {
        let (store, _) = store();
        let one = ticket(&store, "one", &[]).id;
        let two = ticket(&store, "two", &[]).id;
        let run = store.start_run(one, "test-host").unwrap();
        let job = store.new_job(run, one, JobKind::Verify).unwrap().id;
        let commit = CommitSha("c1".to_string());
        store.claim(one, "lane-a", LEASE).unwrap();
        store.claim(two, "lane-a", LEASE).unwrap();
        let text = "src/b.rs:4: drops the last line";
        let elsewhere = [(text.to_string(), new_ticket("Seen elsewhere: b", &[]))];
        let verdict = Verdict {
            commit: &commit,
            job,
            sent: &[],
            open: &[],
            surveyor: &[],
            blocks_main: &[],
            new: &[],
            preexisting: &[],
            causes: &[],
            elsewhere: &elsewhere,
            branch: &[],
        };
        store.record_verify(held(one), verdict, verified).unwrap();
        store.record_verify(held(two), verdict, verified).unwrap();
        store.record_verify(held(one), verdict, verified).unwrap();

        assert_eq!(store.list_tickets().unwrap().len(), 3);
        let names = |ticket| -> Vec<String> {
            store
                .events(ticket)
                .unwrap()
                .into_iter()
                .map(|e| e.name)
                .collect()
        };
        assert_eq!(names(one), ["sighting.filed", "verify.done", "verify.done"]);
        assert_eq!(names(two), ["verify.done"]);
        let filed = &store.events(one).unwrap()[0].payload;
        assert_eq!(filed["text"], text);
        let sighting = store
            .list_tickets()
            .unwrap()
            .into_iter()
            .find(|t| t.title == "Seen elsewhere: b")
            .unwrap();
        assert_eq!(filed["ticket"], json!(sighting.id));
    }

    /// The column refuses a word that is not a cause.
    #[test]
    fn the_cause_column_holds_only_causes() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Review).unwrap().id;
        store.claim(id, "lane-a", LEASE).unwrap();
        let (_, findings) = store
            .record_review(
                held(id),
                ReviewKind::Code,
                &CommitSha("c1".to_string()),
                job,
                &causeless(&["a.rs:1: wrong"]),
                reviewed,
            )
            .unwrap();
        let set = |cause: &str| {
            store.conn.execute(
                "UPDATE findings SET cause = ?2 WHERE id = ?1",
                params![findings[0].0, cause],
            )
        };
        for cause in [
            "implementation",
            "regression",
            "branch",
            "spec_gap",
            "test_gap",
            "environment",
            "older",
            "disputed",
        ] {
            set(cause).unwrap();
        }
        assert!(set("mixed").is_err());
    }

    fn verified(
        open: &[FindingId],
        surveyor: &[FindingId],
        causes: &Causes,
        unsent: &[FindingId],
    ) -> serde_json::Result<(String, Value)> {
        let mut payload = json!({"open": open, "surveyor": surveyor});
        if !unsent.is_empty() {
            payload["unsent"] = json!(unsent);
        }
        if !causes.is_empty() {
            payload["causes"] = json!(causes);
        }
        Ok(("verify.done".to_string(), payload))
    }

    /// Surveyor settles a held finding while a verify that was sent it runs.
    /// The verify's answer cannot open it again.
    #[test]
    fn a_verify_cannot_reopen_a_finding_settled_while_it_ran() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Review).unwrap().id;
        let commit = CommitSha("c1".to_string());
        let bodies = causeless(&["UNDECIDED: flag name", "off by one"]);
        store.claim(id, "lane-a", LEASE).unwrap();
        let (_, findings) = store
            .record_review(held(id), ReviewKind::Code, &commit, job, &bodies, reviewed)
            .unwrap();
        let a = findings[0];
        store
            .settle_findings(id, &[a], "findings.settled", &json!({}))
            .unwrap();

        // Nor file a pre-existing ticket for it: its settlement is final.
        let filed = [(a, new_ticket("Pre-existing: flag name", &[]))];
        let verdict = Verdict {
            commit: &commit,
            job,
            sent: &findings,
            open: &[a],
            surveyor: &[a],
            blocks_main: &[],
            new: &[],
            preexisting: &filed,
            causes: &[],
            elsewhere: &[],
            branch: &[],
        };
        store.record_verify(held(id), verdict, verified).unwrap();

        assert_eq!(store.open_findings(id).unwrap(), Vec::new());
        let events = store.events(id).unwrap();
        let last = &events.last().unwrap().payload;
        assert_eq!(last, &json!({"open": [], "surveyor": []}));
        assert!(!events.iter().any(|e| e.name == "finding.filed"));
        assert_eq!(store.list_tickets().unwrap().len(), 1);
    }

    /// A settle, with or without a ruling, closes each finding as
    /// `disputed` and says so on `findings.settled`; a later verify naming
    /// the finding changes neither its state nor its cause.
    #[test]
    fn a_settled_finding_reads_disputed_and_a_later_verify_changes_nothing() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Review).unwrap().id;
        let commit = CommitSha("c1".to_string());
        let bodies = [
            ("a.rs:1: wrong".to_string(), Cause::Implementation),
            ("which flag?".to_string(), Cause::SpecGap),
            ("missing test".to_string(), Cause::TestGap),
        ];
        store.claim(id, "lane-a", LEASE).unwrap();
        let (_, findings) = store
            .record_review(held(id), ReviewKind::Code, &commit, job, &bodies, reviewed)
            .unwrap();
        let settled = json!({"findings": [findings[0]], "by": "surveyor"});
        store
            .settle_findings(id, &[findings[0]], "findings.settled", &settled)
            .unwrap();
        let ruled = (
            "findings.settled".to_string(),
            json!({"findings": [findings[1]], "by": "surveyor"}),
        );
        store
            .settle_findings_with_ruling(
                id,
                &[findings[1]],
                |_, _| Ok(None),
                Some("not a gap"),
                "surveyor",
                &ruled,
            )
            .unwrap();

        let events = store.events(id).unwrap();
        let settles: Vec<&Value> = events
            .iter()
            .filter(|e| e.name == "findings.settled")
            .map(|e| &e.payload["cause"])
            .collect();
        assert_eq!(settles, [&json!("disputed"), &json!("disputed")]);

        // A verify sent all three names the settled two open and
        // pre-existing; the third closes as usual.
        let filed = [
            (findings[0], new_ticket("Pre-existing: a.rs", &[])),
            (findings[1], new_ticket("Pre-existing: flag", &[])),
        ];
        let verdict = Verdict {
            commit: &commit,
            job,
            sent: &findings,
            open: &findings[..2],
            surveyor: &findings[1..2],
            blocks_main: &[],
            new: &[],
            preexisting: &filed,
            causes: &[],
            elsewhere: &[],
            branch: &[],
        };
        store.record_verify(held(id), verdict, verified).unwrap();

        let read: Vec<(FindingState, Cause)> = store
            .findings_named(id, &findings)
            .unwrap()
            .iter()
            .map(|finding| (finding.state, finding.cause))
            .collect();
        assert_eq!(
            read,
            [
                (FindingState::Closed, Cause::Disputed),
                (FindingState::Closed, Cause::Disputed),
                (FindingState::Closed, Cause::TestGap),
            ]
        );
        assert!(
            !store
                .events(id)
                .unwrap()
                .iter()
                .any(|e| e.name == "finding.filed")
        );
    }

    #[test]
    fn verify_records_unsent_review_findings_but_not_new_regressions() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Review).unwrap().id;
        let commit = CommitSha("c1".to_string());
        store.claim(id, "lane-a", LEASE).unwrap();
        let (_, findings) = store
            .record_review(
                held(id),
                ReviewKind::Code,
                &commit,
                job,
                &causeless(&["first", "later"]),
                reviewed,
            )
            .unwrap();
        let new = ["regression".to_string()];
        let verdict = Verdict {
            commit: &commit,
            job,
            sent: &findings[..1],
            open: &[],
            surveyor: &[],
            blocks_main: &[],
            new: &new,
            preexisting: &[],
            causes: &[],
            elsewhere: &[],
            branch: &[],
        };
        let added = store.record_verify(held(id), verdict, verified).unwrap();
        let events = store.events(id).unwrap();
        let payload = &events
            .iter()
            .find(|event| event.name == "verify.done")
            .unwrap()
            .payload;
        assert_eq!(payload["unsent"], json!([findings[1]]));
        assert_eq!(payload["open"], json!([findings[1], added[0]]));
    }

    /// A verify that names a finding both open and pre-existing keeps it
    /// open and files nothing: an open finding still blocks this change.
    #[test]
    fn a_finding_left_open_is_not_filed_as_preexisting() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Review).unwrap().id;
        let commit = CommitSha("c1".to_string());
        let bodies = [("old crash".to_string(), Cause::Implementation)];
        store.claim(id, "lane-a", LEASE).unwrap();
        let (_, findings) = store
            .record_review(held(id), ReviewKind::Code, &commit, job, &bodies, reviewed)
            .unwrap();
        let filed = [(findings[0], new_ticket("Pre-existing: old crash", &[]))];
        let verdict = Verdict {
            commit: &commit,
            job,
            sent: &findings,
            open: &findings,
            surveyor: &[],
            blocks_main: &[],
            new: &[],
            preexisting: &filed,
            causes: &[],
            elsewhere: &[],
            branch: &[],
        };
        store.record_verify(held(id), verdict, verified).unwrap();

        let open: Vec<FindingId> = store
            .open_findings(id)
            .unwrap()
            .iter()
            .map(|f| f.id)
            .collect();
        assert_eq!(open, findings);
        let events = store.events(id).unwrap();
        assert!(!events.iter().any(|e| e.name == "finding.filed"));
        assert_eq!(store.list_tickets().unwrap().len(), 1);
    }

    /// A finding the verify says was there before this change closes, and
    /// gets one ticket however often a verify says so.
    #[test]
    fn a_preexisting_finding_closes_and_is_filed_once_with_the_verify() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Review).unwrap().id;
        let commit = CommitSha("c1".to_string());
        let bodies = causeless(&["old crash", "new bug"]);
        store.claim(id, "lane-a", LEASE).unwrap();
        let (_, findings) = store
            .record_review(
                held(id),
                ReviewKind::Behaviour,
                &commit,
                job,
                &bodies,
                reviewed,
            )
            .unwrap();
        let filed = [(findings[0], new_ticket("Pre-existing: old crash", &[]))];
        let verdict = Verdict {
            commit: &commit,
            job,
            sent: &findings,
            open: &findings[1..],
            surveyor: &[],
            blocks_main: &[],
            new: &[],
            preexisting: &filed,
            causes: &[],
            elsewhere: &[],
            branch: &[],
        };
        store.record_verify(held(id), verdict, verified).unwrap();

        let open: Vec<FindingId> = store
            .open_findings(id)
            .unwrap()
            .iter()
            .map(|f| f.id)
            .collect();
        assert_eq!(open, [findings[1]]);
        assert_eq!(store.list_tickets().unwrap().len(), 2);
        let names: Vec<String> = store
            .events(id)
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, ["review.done", "finding.filed", "verify.done"]);
        let events = store.events(id).unwrap();
        assert_eq!(events[1].payload["finding"], json!(findings[0]));

        // A second verify naming it again files nothing: it is closed.
        store.record_verify(held(id), verdict, verified).unwrap();
        assert_eq!(store.list_tickets().unwrap().len(), 2);
    }

    #[test]
    fn a_review_or_verify_writes_all_of_itself_or_nothing() {
        let (store, clock) = store();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Review).unwrap().id;
        let commit = CommitSha("c1".to_string());
        let bodies = causeless(&["off by one"]);
        store.claim(id, "lane-a", LEASE).unwrap();

        // The event cannot be built: no review and no finding is left behind.
        let broken = |_: ReviewId, _: &[FindingId]| Err(serde::de::Error::custom("no event"));
        let result = store.record_review(held(id), ReviewKind::Code, &commit, job, &bodies, broken);
        assert!(matches!(result, Err(StoreError::Json(_))));
        assert_eq!(store.open_findings(id).unwrap(), Vec::new());

        let (_, findings) = store
            .record_review(held(id), ReviewKind::Code, &commit, job, &bodies, reviewed)
            .unwrap();

        // The claim is lost: neither call writes anything.
        clock.advance(LEASE);
        let review =
            store.record_review(held(id), ReviewKind::Code, &commit, job, &bodies, reviewed);
        assert!(matches!(review, Err(StoreError::ClaimLost { .. })));
        let new = ["new".to_string()];
        let verdict = Verdict {
            commit: &commit,
            job,
            sent: &findings,
            open: &[],
            surveyor: &[],
            blocks_main: &[],
            new: &new,
            preexisting: &[],
            causes: &[],
            elsewhere: &[],
            branch: &[],
        };
        let verify = store.record_verify(held(id), verdict, verified);
        assert!(matches!(verify, Err(StoreError::ClaimLost { .. })));
        assert_eq!(store.open_findings(id).unwrap().len(), 1);
        assert_eq!(store.events(id).unwrap().len(), 1);
    }
}
