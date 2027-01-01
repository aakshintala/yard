//! Decisions on a ticket: what its resolution note states.
//!
//! Holds: Decisions on a ticket (`D-<ticket>-<n>`), owner answer or team
//! decision.
//!
//! Edit it for: What the resolution note states.

use rusqlite::params;
use serde::Serialize;
use serde_json::Value;

use super::workflow_edits::WorkflowSnapshot;
use super::{EventRow, Store, StoreError, text};
use crate::values::event::Event;
use crate::values::ids::{FindingId, TicketId, Timestamp};
use crate::values::runner::JobKind;
use crate::values::step::ParkReason;

pub use crate::values::decision::{Decision, DecisionKind};

/// What an unpark by `by` appends before `unparked`: `rounds.acknowledged` by
/// the same actor when the park it releases is a `round_limit` one, since
/// unparking that park is the acknowledgement; nothing otherwise. The park it
/// releases is the last `parked` after the last release, so a `tier.set`, an
/// ack or a `park.moved` between the park and the unpark does not hide it.
pub fn round_limit_acknowledgement(
    rows: &[EventRow],
    by: &str,
) -> Result<Vec<(String, Value)>, serde_json::Error> {
    if open_park(rows) != Some(ParkReason::RoundLimit) {
        return Ok(Vec::new());
    }
    Ok(vec![
        Event::RoundsAcknowledged { by: by.to_string() }.to_row()?,
    ])
}

/// The reason of the park an unpark would release: the last `parked` after
/// the last release.
pub(super) fn open_park(rows: &[EventRow]) -> Option<ParkReason> {
    open_park_report(rows).map(|report| report.reason)
}

/// The park an unpark would release, as [`open_park`] finds it.
pub(super) fn open_park_report(rows: &[EventRow]) -> Option<crate::values::step::ParkReport> {
    let open = rows
        .iter()
        .rposition(|row| crate::values::constants::RELEASES.contains(&row.name.as_str()))
        .map_or(rows, |at| &rows[at + 1..]);
    // A park this build cannot read is none it knows the rules of.
    let row = open.iter().rev().find(|row| row.name == "parked")?;
    match Event::from_row(row) {
        Ok(Event::Parked(mut report)) => {
            report.seen = super::overrides::effective_seen(open, row).to_string();
            Some(report)
        }
        _ => None,
    }
}

/// A host-fit park may be rechecked only while a check failure stands on
/// the head; a job-failed check park retains its existing behavior.
fn recheck_refusal(ticket: TicketId, rows: &[EventRow]) -> Result<(), StoreError> {
    let report = open_park_report(rows);
    if let Some(report) = &report
        && report.step == crate::values::step::Step::Check
    {
        if report.reason == ParkReason::JobFailed {
            return Ok(());
        }
        if report.reason == ParkReason::HostFit {
            let events = rows
                .iter()
                .map(Event::from_row)
                .collect::<Result<Vec<_>, _>>()?;
            if super::event_read::replay(&events).failed_here(None) {
                return Ok(());
            }
        }
    }
    let reason = match report {
        Some(report) => format!(
            "--recheck runs a failed check again, and {ticket} is parked {} at step {}, \
             not job_failed at step check or host_fit at step check with a failed check on the head",
            text(&report.reason)?,
            text(&report.step)?
        ),
        None => format!("--recheck runs a failed check again, and {ticket} has no park open"),
    };
    Err(StoreError::Refused { ticket, reason })
}

/// The prefix that makes a finding `UNDECIDED`, for findings recorded
/// before finding causes: one a ruling on the park that holds it for
/// surveyor closes (contracts.md, Reviews; t-263).
const UNDECIDED: &str = "UNDECIDED:";

/// Refuse a bare unpark of a park that only a ruling releases.
fn ruling_needed(ticket: TicketId, rows: &[EventRow]) -> Result<(), StoreError> {
    match open_park(rows) {
        Some(reason) if reason.needs_ruling() => Err(StoreError::Refused {
            ticket,
            reason: format!(
                "{ticket} is parked {}: a role rules to release it, with `yard unpark --ruling`",
                text(&reason)?
            ),
        }),
        _ => Ok(()),
    }
}

/// Refuse an unpark of a `questions` park: `yard answer` releases it
/// (parks.md), and an unpark leaves the questions unanswered, so the ticket
/// parks again on them at once.
fn refuse_questions_park(ticket: TicketId, rows: &[EventRow]) -> Result<(), StoreError> {
    match open_park(rows) {
        Some(ParkReason::Questions) => Err(StoreError::Refused {
            ticket,
            reason: format!(
                "{ticket} is parked questions: an unpark leaves them unanswered and it parks \
                 again at once; answer them with `yard answer {ticket} --text-file <file>`"
            ),
        }),
        _ => Ok(()),
    }
}

/// The round and limit a park past `max_round` records in its `seen`
/// (`round <n> is past max_round <m>`).
fn recorded_past_max(seen: &str) -> Option<(u32, u32)> {
    let (round, max) = seen
        .lines()
        .next()?
        .strip_prefix("round ")?
        .split_once(&format!(" {} ", crate::values::rounds::PAST_MAX_ROUND))?;
    let max = max.split(':').next()?.trim();
    Some((round.trim().parse().ok()?, max.parse().ok()?))
}

/// Refuse an unpark, a ruling or `yard ack` of a park past its limit's
/// `max_round`: no acknowledgement admits another round there, so the
/// ticket is closed, split, or its pipeline's `max_round` raised (parks.md,
/// "Lift a brake", D-1199-1). `current` is the `max_round` the ticket's
/// pipeline gives now (`Some(None)`: none), so raising it releases a park
/// recorded under the old one; `None` when the caller cannot tell, and the
/// park's own record stands.
pub fn past_max_round_refusal(
    ticket: TicketId,
    rows: &[EventRow],
    current: Option<Option<u32>>,
) -> Result<(), String> {
    let Some(report) = open_park_report(rows) else {
        return Ok(());
    };
    if !report.seen.contains(crate::values::rounds::PAST_MAX_ROUND) {
        return Ok(());
    }
    if let (Some(current), Some((round, _))) = (current, recorded_past_max(&report.seen))
        && current.is_none_or(|max| round <= max)
    {
        return Ok(());
    }
    Err(format!(
        "{ticket} is parked at its last round ({}): no unpark or ack admits another; \
         close the ticket, split it, or raise max_round in its pipeline's fix limit",
        report.seen.lines().next().unwrap_or_default()
    ))
}

fn refuse_past_max_round(
    store: &Store,
    ticket: TicketId,
    rows: &[EventRow],
) -> Result<(), StoreError> {
    let current = store.current_max_round(ticket);
    past_max_round_refusal(ticket, rows, current)
        .map_err(|reason| StoreError::Refused { ticket, reason })
}

/// Refuse a role's unpark of a `denied` park whose one retry is spent: only
/// `--override --ran` releases it (parks.md, `denied`), or the owner. A park
/// of the owner's, moved there, is released by the owner.
fn refuse_spent_retry(ticket: TicketId, by: &str, rows: &[EventRow]) -> Result<(), StoreError> {
    match super::overrides::spent_retry(rows) {
        Some(command) if by != super::posts::OWNER => Err(StoreError::Refused {
            ticket,
            reason: format!(
                "{ticket} is parked `denied` and its one retry of `{command}` is spent: the \
                 role that made or ratified the decision releases it with `yard unpark \
                 --override --decision <D> --ran`, or the park moves to the owner"
            ),
        }),
        _ => Ok(()),
    }
}

/// How a ruling on a `no_ci_job` park settles the fix's proof
/// (`docs/design/review-rounds.md`, section 2c): the CI job that proves it
/// from now on (`yard unpark --ci-job`), or none (`--waive-proof`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Proof<'a> {
    CiJob(&'a str),
    Waived,
}

/// What a ruling's unpark records besides the ticket and who unparks it:
/// the arguments of [`Store::unpark_with_ruling`], as one value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ruled<'a> {
    pub kind: DecisionKind,
    pub ruling: &'a str,
    pub doc: Option<&'a str>,
    pub body: Option<&'a str>,
    pub not_a_gap: bool,
    pub proof: Option<Proof<'a>>,
}

/// The entry a model move takes for the park's step, and the step whose
/// list holds it: `choose` of [`Store::unpark_ruled`].
pub(super) type Choose<'a> =
    Box<dyn FnOnce(&crate::values::step::ParkReport) -> Result<(JobKind, String), String> + 'a>;

impl Store {
    /// The last parked record after the last release, with the same legacy
    /// interpretation as `open_park_report`, without loading unrelated events.
    pub(super) fn open_park_event(&self, ticket: TicketId) -> Result<Option<EventRow>, StoreError> {
        let mut names = vec!["parked"];
        names.extend(crate::values::constants::RELEASES);
        let mut park = self
            .newest_named(ticket, &names, i64::MAX)?
            .pop()
            .filter(|row| row.name == "parked");
        if let Some(row) = park.as_mut()
            && let Some(correction) = self
                .events_named_between(ticket, &[super::DENIAL_CORRECTED], row.seq, i64::MAX)?
                .into_iter()
                .rev()
                .find(|event| event.payload["park"].as_i64() == Some(row.seq))
            && let Some(seen) = correction.payload["seen"].as_str()
        {
            row.payload["seen"] = Value::String(seen.to_string());
            if let Some(twice) = correction.payload["refused_twice"].as_bool() {
                row.payload["refused_twice"] = Value::Bool(twice);
            }
        }
        Ok(park)
    }

    /// Whether the ticket's open park is `plan_review`: a role's plain
    /// unpark of it accepts the plan, and needs no reason (pipeline.md,
    /// the plan step; t-1260).
    pub fn parked_plan_review(&self, ticket: TicketId) -> Result<bool, StoreError> {
        let park = self.open_park_event(ticket)?;
        Ok(park.as_ref().and_then(|row| match Event::from_row(row) {
            Ok(Event::Parked(report)) => Some(report.reason),
            _ => None,
        }) == Some(ParkReason::PlanReview))
    }

    /// Record a decision on `ticket`, made by `decided_by`, and return it
    /// with its number. A decision given `ratified_by` is ratified now.
    pub fn record_decision(
        &self,
        ticket: TicketId,
        kind: DecisionKind,
        sentence: &str,
        doc: Option<&str>,
        decided_by: Option<&str>,
        ratified_by: Option<&str>,
    ) -> Result<Decision, StoreError> {
        let tx = self.transaction()?;
        let decision =
            self.insert_decision(ticket, kind, sentence, doc, decided_by, ratified_by)?;
        tx.commit()?;
        Ok(decision)
    }

    /// Mint the `D-<ticket>-<n>` id of a decision post on a ticket
    /// (t-1231, pipeline.md): a row numbered with the ticket's other
    /// decisions, settled as recorded, linked to the post. It records only:
    /// no event, no unpark. The post carries the decision to briefs and
    /// running jobs, so the row is neither sent nor listed in the
    /// Amendments. For the caller's transaction, after the post is written.
    pub fn mint_post_decision(&self, post: &super::Post) -> Result<Decision, StoreError> {
        let Some(ticket) = post.ticket else {
            return Err(StoreError::Board(format!(
                "P-{} names no ticket, so it has no D- id",
                post.id
            )));
        };
        let kind = if post.sender == super::OWNER {
            DecisionKind::Owner
        } else {
            DecisionKind::Role
        };
        let decided_by = (kind == DecisionKind::Role).then_some(post.sender.as_str());
        let activation = self
            .activation
            .as_ref()
            .filter(|(_, role)| Some(role.as_str()) == decided_by)
            .map(|(id, _)| *id);
        let tx = self.join()?;
        let n: i64 = self.conn.query_row(
            "INSERT INTO decisions
                 (ticket_id, n, kind, text, decided_by, at, after_seq, activation, post)
             SELECT ?1, COALESCE(MAX(n), 0) + 1, ?2, ?3, ?4, ?5,
                    (SELECT MAX(seq) FROM events WHERE ticket_id = ?1), ?6, ?7
             FROM decisions WHERE ticket_id = ?1
             RETURNING n",
            params![
                ticket.0,
                text(&kind)?,
                post.body.trim(),
                decided_by,
                post.at.0,
                activation,
                post.id
            ],
            |row| row.get(0),
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        self.decision_named(&format!("D-{}-{n}", ticket.0))
    }

    /// The numbers of `ticket`'s decisions minted for a decision post,
    /// which the post itself carries.
    pub fn posted_decisions(
        &self,
        ticket: TicketId,
    ) -> Result<std::collections::BTreeSet<i64>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT n FROM decisions WHERE ticket_id = ?1 AND post IS NOT NULL")?;
        let rows = statement.query_map([ticket.0], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Record `by`'s decision on `ticket` and append events, in one
    /// transaction: `yard answer` records the answer with
    /// `questions.answered` and `unparked`. `before` reads the ticket's
    /// record inside the transaction and returns the events to append first;
    /// when it refuses, nothing is written. `events` makes the events that
    /// follow of the decision. A release of a `workflow_edit` park records the
    /// role's push before them, or refuses (`Store::release_workflow_edit`).
    pub fn record_answer(
        &self,
        ticket: TicketId,
        kind: DecisionKind,
        by: &str,
        sentence: &str,
        before: impl FnOnce(&[EventRow]) -> Result<Vec<(String, Value)>, String>,
        events: impl FnOnce(&Decision) -> Vec<(String, Value)>,
    ) -> Result<Decision, StoreError> {
        let (snapshot, head) = self.workflow_snapshot(ticket)?;
        let tx = self.join()?;
        let rows = self.events(ticket)?;
        self.check_workflow_snapshot(ticket, &snapshot, &rows)?;
        self.refuse_recorder_only(ticket, sentence)?;
        let refused = |reason| StoreError::Refused { ticket, reason };
        let mut before = before(&rows).map_err(refused)?;
        // A release of a `workflow_edit` park records the role's push
        // first, or refuses.
        let pushed = self
            .release_workflow_edit(ticket, &rows, false, &head)
            .map_err(refused)?;
        before.splice(0..0, pushed);
        let decision = self.insert_decision(ticket, kind, sentence, None, Some(by), None)?;
        for (name, payload) in before.into_iter().chain(events(&decision)) {
            self.append_event(ticket, &name, &payload)?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(decision)
    }

    /// Refuse to move `ticket` on `text` when it cites a keep-list record
    /// for its recorder only: a job's brief lacks it (D-1452-1). An id no
    /// decision has is left to whoever reads the text.
    fn refuse_recorder_only(&self, ticket: TicketId, text: &str) -> Result<(), StoreError> {
        for name in text
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            .map(|word| word.trim_matches('-'))
            .filter(|word| word.starts_with("D-"))
        {
            let decision = match self.decision_named(name) {
                Ok(decision) => decision,
                Err(StoreError::OwnerSaid(_)) => continue,
                Err(error) => return Err(error),
            };
            if let Some(reason) = self.not_for_a_ticket(&decision)? {
                return Err(StoreError::Refused { ticket, reason });
            }
        }
        Ok(())
    }

    /// `yard ticket place`: append `ticket.placed` with `node`, `by` and
    /// `decision`, after `check` reads the record, in one transaction. When
    /// the open park is a `pipeline_changed` one, or a `plan_review` one a
    /// replan answers (t-1260), the placement is its remedy, and it is released in the same transaction, as a bare
    /// unpark by `by` releases it. Refused, writing nothing, while the merge
    /// call is under way and once the ticket has merged: the walk would pass
    /// the placement by (t-1773). [`Store::begin_merge`] orders the two.
    pub fn place_ticket(
        &self,
        ticket: TicketId,
        node: &str,
        by: &str,
        decision: &str,
        check: impl FnOnce(&[EventRow]) -> Result<(), String>,
    ) -> Result<Vec<EventRow>, StoreError> {
        self.place_ticket_ending_checks(ticket, node, by, decision, false, check)
    }

    /// [`Store::place_ticket`], also appending `check.superseded` in the same
    /// transaction for each unfinished check when `ends_checks` (t-1964): a
    /// reservation made later is never taken for one of them.
    pub fn place_ticket_ending_checks(
        &self,
        ticket: TicketId,
        node: &str,
        by: &str,
        decision: &str,
        ends_checks: bool,
        check: impl FnOnce(&[EventRow]) -> Result<(), String>,
    ) -> Result<Vec<EventRow>, StoreError> {
        self.place_ticket_ending_checks_kept(ticket, node, by, decision, ends_checks, || {
            let rows = self.events(ticket).map_err(|error| error.to_string())?;
            check(&rows)
        })
    }

    /// As above, with a guard that reads its own kept state in the transaction.
    pub fn place_ticket_ending_checks_kept(
        &self,
        ticket: TicketId,
        node: &str,
        by: &str,
        decision: &str,
        ends_checks: bool,
        check: impl FnOnce() -> Result<(), String>,
    ) -> Result<Vec<EventRow>, StoreError> {
        let tx = self.join()?;
        self.ticket(ticket)?;
        let refused = |reason: &str| StoreError::Refused {
            ticket,
            reason: reason.to_string(),
        };
        if self.merge_under_way(ticket)? {
            return Err(refused(
                "the merge call is under way; place the ticket when it ends, if it did not merge",
            ));
        }
        let rows = self.newest_named(
            ticket,
            &[
                "merge.done",
                "ticket.reopened",
                "parked",
                "unparked",
                "close.requested",
            ],
            i64::MAX,
        )?;
        let last = rows
            .iter()
            .rev()
            .find(|row| matches!(row.name.as_str(), "merge.done" | "ticket.reopened"));
        if last.is_some_and(|row| row.name == "merge.done") {
            return Err(refused(
                "the ticket has merged, so no node of its pipeline runs",
            ));
        }
        check().map_err(|reason| StoreError::Refused { ticket, reason })?;
        self.refuse_recorder_only(ticket, decision)?;
        let placed = Event::TicketPlaced {
            node: node.to_string(),
            by: by.to_string(),
            decision: decision.to_string(),
            after_job: self.jobs(ticket)?.last().map(|job| job.id),
        };
        let (name, payload) = placed.to_record()?;
        let mut written = vec![self.append_event(ticket, &name, &payload)?];
        if ends_checks {
            for job in self.unfinished_jobs(ticket)? {
                if job.kind == JobKind::Check {
                    let (name, payload) = Event::CheckSuperseded { job: job.id }.to_record()?;
                    written.push(self.append_event(ticket, &name, &payload)?);
                }
            }
        }
        if matches!(
            open_park(&rows),
            Some(ParkReason::PipelineChanged | ParkReason::PlanReview)
        ) {
            written.push(self.unpark(ticket, by, || Ok(()))?);
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(written)
    }

    /// A bare `yard unpark`: append `unparked` by `by` (after
    /// `rounds.acknowledged` by `by` when the park it releases is a `round_limit`
    /// park, see [`round_limit_acknowledgement`]), with `ruling` the
    /// newest settled decision recorded on `ticket` after its last `parked`
    /// was written, when there is one, in one transaction. Order is by the
    /// record's `seq`, which a clock cannot give: a decision written in the
    /// same millisecond as the park still counts. A decision from before
    /// `after_seq` existed is ordered by its time. `check` runs inside it; when it
    /// refuses, nothing is written. A `workflow_edit` park's release records
    /// the role's push first, or refuses.
    pub fn unpark(
        &self,
        ticket: TicketId,
        by: &str,
        check: impl FnOnce() -> Result<(), String>,
    ) -> Result<EventRow, StoreError> {
        self.unpark_rechecking(ticket, by, false, check)
    }

    /// [`Store::unpark`], with `recheck` for `yard unpark --recheck`: the
    /// `unparked` carries `recheck`, so the failed check runs again before
    /// any repair. Refused on any park but `job_failed` at the check step.
    pub fn unpark_rechecking(
        &self,
        ticket: TicketId,
        by: &str,
        recheck: bool,
        check: impl FnOnce() -> Result<(), String>,
    ) -> Result<EventRow, StoreError> {
        self.unpark_why(ticket, by, recheck, None, check)
    }

    /// [`Store::unpark_rechecking`], with `why` for `yard unpark --why`:
    /// the `unparked` carries it, so the ticket's Activity entry says why
    /// (console-api.md, "A stop's notice"). A blank `why` is refused.
    pub fn unpark_why(
        &self,
        ticket: TicketId,
        by: &str,
        recheck: bool,
        why: Option<&str>,
        check: impl FnOnce() -> Result<(), String>,
    ) -> Result<EventRow, StoreError> {
        if why.is_some_and(|why| why.trim().is_empty()) {
            return Err(StoreError::BlankWhy);
        }
        self.unpark_moving(ticket, by, (recheck, why.map(str::trim)), None, None, check)
    }

    /// [`Store::unpark_rechecking`], with `moved` for `yard unpark
    /// --model`: the `unparked` carries the parked step's list as `step`
    /// and the entry chosen on it as `model` (models.md, section 3). A
    /// release that records a held workflow commit pushed by hand carries
    /// its sha as `pushed` (identities.md section 5).
    pub(super) fn unpark_moving(
        &self,
        ticket: TicketId,
        by: &str,
        (recheck, why): (bool, Option<&str>),
        moved: Option<(JobKind, &str)>,
        snapshot: Option<WorkflowSnapshot>,
        check: impl FnOnce() -> Result<(), String>,
    ) -> Result<EventRow, StoreError> {
        let (snapshot, head) = match snapshot {
            Some(snapshot) => snapshot,
            None => self.workflow_snapshot(ticket)?,
        };
        let tx = self.join()?;
        check().map_err(|reason| StoreError::Refused { ticket, reason })?;
        self.refuse_recorder_only(ticket, why.unwrap_or_default())?;
        let rows = self.events(ticket)?;
        self.check_workflow_snapshot(ticket, &snapshot, &rows)?;
        refuse_spent_retry(ticket, by, &rows)?;
        refuse_questions_park(ticket, &rows)?;
        refuse_past_max_round(self, ticket, &rows)?;
        if recheck {
            recheck_refusal(ticket, &rows)?;
        }
        ruling_needed(ticket, &rows)?;
        let pushed = self
            .release_workflow_edit(ticket, &rows, false, &head)
            .map_err(|reason| StoreError::Refused { ticket, reason })?;
        let closed = self.closed_push_at(&rows, &head);
        let acknowledged = round_limit_acknowledgement(&rows, by)?;
        let parked = rows.into_iter().rev().find(|row| row.name == "parked");
        let ruling = match parked {
            Some(park) => {
                let mut statement = self.conn.prepare(
                    "SELECT n FROM decisions
                     WHERE ticket_id = ?1
                       AND retracted_at IS NULL
                       AND (kind != 'team' OR ratified_by IS NOT NULL)
                       AND (after_seq >= ?2 OR (after_seq IS NULL AND at > ?3))
                     ORDER BY n DESC",
                )?;
                let candidates = statement
                    .query_map(params![ticket.0, park.seq, park.at.0], |row| {
                        row.get::<_, i64>(0)
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                // The newest that counts: an owner answer in session that a
                // later owner answer replaced is no ruling, and neither is
                // one for its recorder only.
                let mut found = None;
                for n in candidates {
                    let name = format!("D-{}-{n}", ticket.0);
                    let decision = self.decision_named(&name)?;
                    if decision.kind != DecisionKind::OwnerSession
                        || (self.owner_answer_holds(&decision)?
                            && !self.recorder_only(&decision)?)
                    {
                        found = Some(name);
                        break;
                    }
                }
                found
            }
            None => None,
        };
        let mut payload = serde_json::json!({ "by": by });
        if let Some(ruling) = ruling {
            payload["ruling"] = Value::String(ruling);
        }
        if recheck {
            payload["recheck"] = Value::Bool(true);
        }
        // A plain reason is the `ruling` too, unless a decision holds it.
        if let Some(why) = why {
            let key = if payload.get("ruling").is_some() {
                "why"
            } else {
                "ruling"
            };
            payload[key] = Value::String(why.to_string());
        }
        if let Some((_, pushed)) = pushed.iter().find(|(name, _)| name == "push.done") {
            payload["pushed"] = pushed["commit"].clone();
        } else if let Some(commit) = closed {
            payload["pushed"] = Value::String(commit);
        }
        if let Some((step, model)) = moved {
            payload["step"] = serde_json::to_value(step)?;
            payload["model"] = Value::String(model.to_string());
        }
        for (name, payload) in pushed.iter().chain(&acknowledged) {
            self.append_event(ticket, name, payload)?;
        }
        let row = self.append_event(ticket, "unparked", &payload)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(row)
    }

    /// An unpark with a ruling (`yard unpark --ruling`, the console's unpark
    /// with a note), in one transaction: `rounds.acknowledged` by `by` when
    /// the park is a `round_limit` one, `ruling` recorded as a decision of
    /// `kind` by `by` with `doc`, then `unparked` naming it and, as
    /// `findings`, the open `spec_gap` findings no ruling has answered yet
    /// (review-rounds.md, section 1d). With `body`, the ruling changes what
    /// the ticket asks: the ticket's body becomes `body`, its revision is
    /// raised, and `ticket.body_changed` keeps the old body, before
    /// `unparked` (section 1g). `check` runs first, inside the transaction;
    /// when it refuses, nothing is written.
    ///
    /// On a `spec_gap` park it writes the misses of section 1f, one per
    /// finding: against `questions` when the record holds a `questions.done`,
    /// and against the filer when the filer is a configured role. With
    /// `not_a_gap` (the ruling only points at `doc`, which already settled
    /// the question) it is refused on any other park or without `doc`; each
    /// finding takes cause `implementation`, `unparked` carries `not_a_gap`
    /// and `causes`, and the one miss per finding is against `review`.
    ///
    /// On a `surveyor` park the open findings held for
    /// surveyor whose stored text starts `UNDECIDED:` are closed with the
    /// ruling as `yard settle` closes them: `findings.settled` by `by` with
    /// cause `disputed`, before `unparked`, which does not name them. No fix
    /// round runs for them and no miss is written for them, so the next pass
    /// does not park on them again (t-263). A `spec_gap` park closes none,
    /// and `not_a_gap` is refused on a `surveyor` park. On a
    /// `finding_stuck` park the stuck findings whose cause is `spec_gap` are
    /// closed the same way, so the next verify does not keep them open and
    /// park the ticket again (t-1059). On a `surveyor` park `unparked` names, as `findings`, the held
    /// findings left open: they leave the hold and one fix round runs with
    /// the ruling in its brief (D-239-4).
    ///
    /// On a `no_ci_job` park `proof` is required, and `unparked` carries
    /// its `ci_job` or `waive_proof`; on any other park it is refused
    /// (review-rounds.md, section 2c).
    #[allow(clippy::too_many_arguments)]
    pub fn unpark_with_ruling(
        &self,
        ticket: TicketId,
        kind: DecisionKind,
        by: &str,
        ruling: &str,
        doc: Option<&str>,
        body: Option<&str>,
        not_a_gap: bool,
        proof: Option<Proof<'_>>,
        check: impl FnOnce() -> Result<(), String>,
    ) -> Result<Decision, StoreError> {
        let ruled = Ruled {
            kind,
            ruling,
            doc,
            body,
            not_a_gap,
            proof,
        };
        self.unpark_with_ruling_rechecking(ticket, by, ruled, false, check)
    }

    /// [`Store::unpark_with_ruling`], with `recheck` for `yard unpark
    /// --recheck --ruling`: the failed check runs again first; a pass goes
    /// on and leaves the ruling unused, and a failure starts the repair with
    /// the ruling in its brief. Refused on any park but `job_failed` at the
    /// check step.
    pub fn unpark_with_ruling_rechecking(
        &self,
        ticket: TicketId,
        by: &str,
        ruled: Ruled<'_>,
        recheck: bool,
        check: impl FnOnce() -> Result<(), String>,
    ) -> Result<Decision, StoreError> {
        self.unpark_ruled(ticket, by, ruled, recheck, check, None)
    }

    /// The body of [`Store::unpark_with_ruling_rechecking`], which also
    /// serves `yard unpark --model --ruling` (model_pins.rs). With `choose`,
    /// the entry it takes for the park's step is pinned by the same
    /// `unparked`, as `step` and `model`; `choose` runs inside the
    /// transaction before any write, so a refused entry writes nothing.
    pub(super) fn unpark_ruled(
        &self,
        ticket: TicketId,
        by: &str,
        ruled: Ruled<'_>,
        recheck: bool,
        check: impl FnOnce() -> Result<(), String>,
        choose: Option<Choose<'_>>,
    ) -> Result<Decision, StoreError> {
        let Ruled {
            kind,
            ruling,
            doc,
            body,
            not_a_gap,
            proof,
        } = ruled;
        let (snapshot, head) = self.workflow_snapshot(ticket)?;
        let tx = self.join()?;
        check().map_err(|reason| StoreError::Refused { ticket, reason })?;
        self.refuse_recorder_only(ticket, ruling)?;
        self.refuse_recorder_only(ticket, body.unwrap_or_default())?;
        let rows = self.events(ticket)?;
        self.check_workflow_snapshot(ticket, &snapshot, &rows)?;
        refuse_questions_park(ticket, &rows)?;
        refuse_past_max_round(self, ticket, &rows)?;
        if recheck {
            recheck_refusal(ticket, &rows)?;
        }
        let pushed = self
            .release_workflow_edit(ticket, &rows, true, &head)
            .map_err(|reason| StoreError::Refused { ticket, reason })?;
        refuse_spent_retry(ticket, by, &rows)?;
        let spec_gap = open_park(&rows) == Some(ParkReason::SpecGap);
        if not_a_gap && open_park(&rows) == Some(ParkReason::Surveyor) {
            return Err(StoreError::Refused {
                ticket,
                reason: format!(
                    "--not-a-gap answers a spec_gap park, and {ticket} is parked surveyor: \
                     rule with `yard unpark --ruling`, without --not-a-gap"
                ),
            });
        }
        if not_a_gap && !spec_gap {
            return Err(StoreError::Refused {
                ticket,
                reason: format!("--not-a-gap answers a spec_gap park, and {ticket} has none open"),
            });
        }
        if not_a_gap && doc.is_none() {
            return Err(StoreError::Refused {
                ticket,
                reason: "--not-a-gap needs --doc: the document that settled the question"
                    .to_string(),
            });
        }
        let no_ci_job = open_park(&rows) == Some(ParkReason::NoCiJob);
        match (no_ci_job, proof) {
            (true, None) => {
                return Err(StoreError::Refused {
                    ticket,
                    reason: format!(
                        "{ticket} is parked no_ci_job: a ruling alone changes nothing about the \
                         fix's proof; give exactly one of --ci-job <name> and --waive-proof"
                    ),
                });
            }
            (false, Some(_)) => {
                return Err(StoreError::Refused {
                    ticket,
                    reason: format!(
                        "--ci-job and --waive-proof answer a no_ci_job park, and {ticket} has \
                         none open"
                    ),
                });
            }
            _ => {}
        }
        refuse_past_max_round(self, ticket, &rows)?;
        let acknowledged = round_limit_acknowledgement(&rows, by)?;
        // Only the park's taker rules a `too_big` ticket whole, and only at
        // that park (pipeline.md, "Splitting a big ticket", D-955-4). Admin
        // passes every role check (identities.md, section 1).
        let too_big = open_park(&rows) == Some(ParkReason::TooBig);
        if too_big {
            // The recorded taker, so a park moved by `yard park move`, or
            // opened before a routing change, is ruled by the role holding it.
            let taker = match self.open_park(ticket)? {
                Some(park) => park.addressee,
                None => {
                    let repo = self.ticket(ticket)?.repo;
                    self.routing.taker_in("too_big", None, Some(&repo))
                }
            };
            if by != taker && by != super::ADMIN {
                return Err(StoreError::Refused {
                    ticket,
                    reason: format!(
                        "{ticket} is parked too_big: only {taker}, its park's taker, \
                         rules that it stays whole"
                    ),
                });
            }
        }
        let events = rows
            .iter()
            .map(Event::from_row)
            .collect::<Result<Vec<_>, _>>()?;
        let facts = super::event_read::replay(&events);
        // A ruling on an `environment` park, which a verify's findings raise
        // ahead of a spec gap, answers the repair of the host: the verify
        // that runs after it decides whether a gap still stands and asks its
        // taker then (review-rounds.md, section 1d).
        // On a `surveyor` park the ruling closes the open findings held for
        // surveyor whose stored text starts `UNDECIDED:`, as `yard settle`
        // closes them: the ruling is in hand, so the ticket goes on with no
        // second round trip and no fix round (t-263). A `spec_gap` park asks
        // only about its gaps, which their fix job closes (review-rounds.md,
        // section 1f), so it closes none; a plain held finding goes to the
        // fix round below.
        let gaps = facts.spec_gaps();
        let undecided: Vec<FindingId> = match open_park(&rows) {
            Some(ParkReason::Surveyor) => self
                .open_findings(ticket)?
                .into_iter()
                .filter(|finding| {
                    facts.surveyor.contains(&finding.id)
                        && !gaps.contains(&finding.id)
                        && finding.body.starts_with(UNDECIDED)
                })
                .map(|finding| finding.id)
                .collect(),
            // A ruling on a `finding_stuck` park closes the stuck findings
            // whose cause is `spec_gap`, as `yard settle` closes them: a
            // gap already ruled was fixed and verified open twice, and a
            // verify reads the finding's own text, so it would keep it open
            // and park the ticket again (t-1059).
            Some(ParkReason::FindingStuck) => facts
                .stuck()
                .into_iter()
                .filter(|id| {
                    facts
                        .causes
                        .iter()
                        .any(|(known, cause)| known == id && *cause == super::Cause::SpecGap)
                })
                .collect(),
            _ => Vec::new(),
        };
        // A ruling on a `surveyor` park names the findings held for surveyor
        // it left open: they leave the hold and one fix round runs (D-239-4).
        let findings: Vec<FindingId> = match open_park(&rows) {
            Some(ParkReason::Surveyor) => facts
                .surveyor
                .iter()
                .copied()
                .filter(|id| !undecided.contains(id))
                .collect(),
            _ if facts.environment_findings().is_empty() => gaps,
            _ => Vec::new(),
        };
        let moved = match choose {
            Some(choose) => {
                let report = open_park_report(&rows).ok_or_else(|| StoreError::Refused {
                    ticket,
                    reason: format!("{ticket} is not parked"),
                })?;
                Some(choose(&report).map_err(|reason| StoreError::Refused { ticket, reason })?)
            }
            None => None,
        };
        let decision = self.insert_decision(ticket, kind, ruling, doc, Some(by), None)?;
        if let Some(body) = body {
            self.change_body(ticket, body, &decision.name(), by)?;
        }
        for (name, payload) in pushed.iter().chain(&acknowledged) {
            self.append_event(ticket, name, payload)?;
        }
        if too_big {
            let whole = serde_json::json!({"by": by, "ruling": ruling});
            self.append_event(ticket, super::TICKET_WHOLE, &whole)?;
        }
        let causes: super::Causes = match not_a_gap {
            true => findings
                .iter()
                .map(|finding| (*finding, super::Cause::Implementation))
                .collect(),
            false => super::Causes::new(),
        };
        for (finding, cause) in &causes {
            self.conn.execute(
                "UPDATE findings SET cause = ?2 WHERE id = ?1",
                params![finding.0, text(cause)?],
            )?;
        }
        if spec_gap {
            let mut against: Vec<String> = Vec::new();
            if not_a_gap {
                against.push("review".to_string());
            } else {
                if facts.questions_asked {
                    against.push("questions".to_string());
                }
                // Surveyor, asked when the filer is no role, did not file
                // the ticket; the owner's misses are not counted.
                if let Some(filer) = self.filed_by(ticket)?
                    && self.routing.roles.contains(&filer)
                {
                    against.push(filer);
                }
            }
            let why = decision.name();
            for finding in &findings {
                for against in &against {
                    self.conn.execute(
                        "INSERT INTO misses (kind, by, why, at, ticket, finding, against)
                         VALUES ('spec_gap', ?1, ?2, ?3, ?4, ?5, ?6)",
                        params![by, why, self.now().0, ticket.0, finding.0, against],
                    )?;
                }
            }
        }
        if !undecided.is_empty() {
            let (name, payload) = Event::FindingsSettled {
                findings: undecided.clone(),
                by: by.to_string(),
                cause: Some(super::Cause::Disputed),
                ruling: Some(ruling.to_string()),
            }
            .to_row()?;
            self.settle(ticket, &undecided, &name, &payload)?;
        }
        let unparked = Event::Unparked {
            by: by.to_string(),
            ruling: Some(decision.name()),
            findings,
            not_a_gap,
            causes,
            ci_job: match proof {
                Some(Proof::CiJob(job)) => Some(job.to_string()),
                _ => None,
            },
            waive_proof: proof == Some(Proof::Waived),
            recheck,
            why: None,
            pushed: super::workflow_edits::pushed_commit(&pushed),
        };
        let (name, mut payload) = unparked.to_row()?;
        if let Some((step, model)) = moved {
            payload["step"] = serde_json::to_value(step)?;
            payload["model"] = Value::String(model);
        }
        self.append_event(ticket, &name, &payload)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(decision)
    }

    /// Replace `ticket`'s body with `body`, raise its revision and append
    /// [`super::TICKET_BODY_CHANGED`] naming `ruling`, inside the caller's
    /// transaction. A closed ticket is refused.
    fn change_body(
        &self,
        ticket: TicketId,
        body: &str,
        ruling: &str,
        by: &str,
    ) -> Result<(), StoreError> {
        let before = self.ticket(ticket)?;
        if before.state == super::TicketState::Closed {
            return Err(StoreError::Closed(ticket));
        }
        let revision = before.revision + 1;
        self.conn.execute(
            "UPDATE tickets SET body = ?1, revision = ?2 WHERE id = ?3",
            params![body, revision, ticket.0],
        )?;
        self.append_event(
            ticket,
            super::TICKET_BODY_CHANGED,
            &serde_json::json!({
                "ticket": ticket,
                "old": before.body,
                "ruling": ruling,
                "by": by,
                "revision": revision,
            }),
        )?;
        Ok(())
    }

    /// Insert a decision, inside the caller's transaction.
    pub(super) fn insert_decision(
        &self,
        ticket: TicketId,
        kind: DecisionKind,
        sentence: &str,
        doc: Option<&str>,
        decided_by: Option<&str>,
        ratified_by: Option<&str>,
    ) -> Result<Decision, StoreError> {
        self.ticket(ticket)?;
        // From an activation, refused while another session recorded a
        // decision on the ticket it has not read (roles.md section 5).
        if let Some(by) = decided_by {
            self.guard_decision(by, Some(ticket), None)?;
        }
        let activation = self
            .activation
            .as_ref()
            .filter(|(_, role)| Some(role.as_str()) == decided_by)
            .map(|(id, _)| *id);
        let now = self.decision_at()?;
        let ratified_at = ratified_by.map(|_| now);
        let n: i64 = self.conn.query_row(
            "INSERT INTO decisions
                 (ticket_id, n, kind, text, doc, decided_by, ratified_by, ratified_at, at,
                  after_seq, activation)
             SELECT ?1, COALESCE(MAX(n), 0) + 1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                    (SELECT MAX(seq) FROM events WHERE ticket_id = ?1), ?9
             FROM decisions WHERE ticket_id = ?1
             RETURNING n",
            params![
                ticket.0,
                text(&kind)?,
                sentence,
                doc,
                decided_by,
                ratified_by,
                ratified_at.map(|at| at.0),
                now.0,
                activation
            ],
            |row| row.get(0),
        )?;
        let decision = Decision {
            ticket: Some(ticket),
            topic: None,
            n,
            kind,
            text: sentence.to_string(),
            doc: doc.map(str::to_string),
            decided_by: decided_by.map(str::to_string),
            ratified_by: ratified_by.map(str::to_string),
            ratified_at,
            at: now,
            recorded_by: None,
            said_at: None,
            retracted_at: None,
            reference: None,
            url: None,
        };
        self.send_decision_row(&decision)?;
        Ok(decision)
    }

    /// A ticket's decisions, in the order they were made.
    pub fn decisions(&self, ticket: TicketId) -> Result<Vec<Decision>, StoreError> {
        self.select_decisions("WHERE ticket_id = ?1 ORDER BY n", params![ticket.0])
    }

    /// Every decision `role` recorded at or after `since`, newest first
    /// (`yard read --decisions --by`): its decision posts, and the rulings
    /// and team decisions it made on tickets. An owner answer it recorded
    /// in session is the owner's, not listed (that is `--for`).
    pub fn decisions_by(
        &self,
        role: &str,
        since: Timestamp,
    ) -> Result<Vec<RoleDecision>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {}, EXISTS (SELECT 1 FROM posts n WHERE n.replaces = p.id)
             FROM posts p
             WHERE p.kind = 'decision' AND p.sender = ?1 AND p.at >= ?2",
            super::posts::COLUMNS
                .split(", ")
                .map(|column| format!("p.{column}"))
                .collect::<Vec<_>>()
                .join(", ")
        ))?;
        let posts = statement.query_map(params![role, since.0], |row| {
            let post = super::posts::row_post(row)?;
            let replaced: bool = row.get(super::posts::COLUMN_COUNT)?;
            Ok(RoleDecision {
                name: format!("P-{}", post.id),
                ticket: post.ticket,
                at: post.at,
                standing: if replaced {
                    Standing::Replaced
                } else {
                    Standing::Holds
                },
                text: post.body,
                rank: (0, post.id),
            })
        })?;
        let mut listed = posts.collect::<Result<Vec<_>, _>>()?;
        let rows = self.select_decisions(
            "WHERE decided_by = ?1 AND kind IN ('role', 'team') AND at >= ?2 AND post IS NULL
             ORDER BY id",
            params![role, since.0],
        )?;
        // The rows come in the order written across every ticket, so the
        // position breaks a tie in time (`n` restarts on each ticket).
        listed.extend(
            rows.into_iter()
                .zip(0..)
                .map(|(decision, order)| RoleDecision {
                    name: decision.name(),
                    ticket: decision.ticket,
                    at: decision.at,
                    standing: match decision {
                        Decision {
                            retracted_at: Some(_),
                            ..
                        } => Standing::Replaced,
                        Decision {
                            kind: DecisionKind::Team,
                            ratified_by: None,
                            ..
                        } => Standing::Awaiting,
                        _ => Standing::Holds,
                    },
                    text: decision.text,
                    rank: (1, order),
                }),
        );
        listed.sort_by_key(|decision| std::cmp::Reverse((decision.at, decision.rank)));
        Ok(listed)
    }
}

/// Whether a role's decision stands now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Standing {
    /// It is in force.
    Holds,
    /// A later decision replaced it, or it was withdrawn.
    Replaced,
    /// A team decision no second role has ratified yet.
    Awaiting,
}

impl Standing {
    pub fn word(self) -> &'static str {
        match self {
            Standing::Holds => "holds",
            Standing::Replaced => "replaced",
            Standing::Awaiting => "awaiting its ratifier",
        }
    }
}

/// One decision a role recorded, as `yard read --decisions --by` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RoleDecision {
    /// `P-<id>` for a decision post, `D-<ticket>-<n>` for a ruling.
    pub name: String,
    pub ticket: Option<TicketId>,
    pub at: Timestamp,
    pub standing: Standing,
    pub text: String,
    /// Orders decisions recorded in one millisecond.
    #[serde(skip)]
    rank: (u8, i64),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::{store, ticket};

    #[test]
    fn plan_review_guard_ignores_unrelated_history_and_honours_release() {
        let (mut store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let report = crate::values::step::ParkReport {
            step: crate::values::step::Step::Plan,
            reason: ParkReason::PlanReview,
            seen: "review".into(),
            logs: vec![],
        };
        let (name, payload) = Event::Parked(report).to_row().unwrap();
        store.append_event(id, &name, &payload).unwrap();
        for _ in 0..100 {
            store
                .append_event(id, "padding", &serde_json::json!({}))
                .unwrap();
        }
        let operation = crate::store::testing::count_operation(&mut store);
        assert!(store.parked_plan_review(id).unwrap());
        assert!(operation.taken().event_rows < 10);
        store
            .append_event(id, "unparked", &serde_json::json!({}))
            .unwrap();
        assert!(!store.parked_plan_review(id).unwrap());
    }

    /// `--recheck` says the host failed the check: it answers a `job_failed`
    /// park at the check step and is refused, naming the park, on any
    /// other, with or without a ruling (parks.md section 3a).
    #[test]
    fn a_recheck_answers_only_a_job_failed_park_at_the_check_step() {
        use crate::values::step::{ParkReport, Step};
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let park = |reason, step| {
            let report = ParkReport {
                step,
                reason,
                seen: "the check job failed".to_string(),
                logs: Vec::new(),
            };
            let (name, payload) = Event::Parked(report).to_row().unwrap();
            store.append_event(id, &name, &payload).unwrap();
        };
        fn refusal<T: std::fmt::Debug>(result: Result<T, StoreError>) -> String {
            match result {
                Err(StoreError::Refused { reason, .. }) => reason,
                other => panic!("expected a refusal, got {other:?}"),
            }
        }
        let bare = |store: &Store| store.unpark_rechecking(id, "flywheel", true, || Ok(()));
        let ruled = |store: &Store| {
            let ruled = Ruled {
                kind: DecisionKind::Role,
                ruling: "the host is fixed",
                doc: None,
                body: None,
                not_a_gap: false,
                proof: None,
            };
            store.unpark_with_ruling_rechecking(id, "flywheel", ruled, true, || Ok(()))
        };

        let none = refusal(bare(&store));
        assert!(none.contains("has no park open"), "{none}");
        park(ParkReason::JobFailed, Step::Build);
        let build = refusal(bare(&store));
        assert!(build.contains("parked job_failed at step build"), "{build}");
        park(ParkReason::MergeConflict, Step::Check);
        let conflict = refusal(ruled(&store));
        assert!(
            conflict.contains("parked merge_conflict at step check"),
            "{conflict}"
        );
        assert!(
            store.decisions(id).unwrap().is_empty(),
            "a refusal records no ruling"
        );

        park(ParkReason::JobFailed, Step::Check);
        let row = bare(&store).unwrap();
        assert_eq!(row.payload["recheck"], true);
        park(ParkReason::JobFailed, Step::Check);
        let decision = ruled(&store).unwrap();
        let events = store.events(id).unwrap();
        let unparked = events.last().unwrap();
        assert_eq!(unparked.payload["recheck"], true);
        assert_eq!(unparked.payload["ruling"], decision.name());
        // A plain unpark carries no `recheck`.
        park(ParkReason::JobFailed, Step::Check);
        let row = store.unpark(id, "flywheel", || Ok(())).unwrap();
        assert!(row.payload.get("recheck").is_none());
    }

    #[test]
    fn host_fit_after_failed_check_can_be_rechecked() {
        use crate::values::ids::{CommitSha, JobId};
        use crate::values::step::{ParkReport, Step};
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let commit = CommitSha("c1".to_string());
        for event in [
            Event::Built {
                job: JobId(1),
                commit: commit.clone(),
                node: None,
            },
            Event::CheckFailed {
                job: JobId(2),
                commit,
                tests: Vec::new(),
                running: None,
                log: "missing target".to_string(),
                named: false,
            },
            Event::Parked(ParkReport {
                step: Step::Check,
                reason: ParkReason::HostFit,
                seen: "no model fits".to_string(),
                logs: Vec::new(),
            }),
        ] {
            let (name, payload) = event.to_row().unwrap();
            store.append_event(id, &name, &payload).unwrap();
        }
        store
            .unpark_rechecking(id, "flywheel", true, || Ok(()))
            .unwrap();
    }

    /// A host-fit park can be rechecked only for a current failed check.
    #[test]
    fn host_fit_recheck_requires_a_failed_check_on_the_head() {
        use crate::values::ids::{CommitSha, JobId};
        use crate::values::step::{ParkReport, Step};
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let append = |event: Event| {
            let (name, payload) = event.to_row().unwrap();
            store.append_event(id, &name, &payload).unwrap();
        };
        let park = |step| {
            Event::Parked(ParkReport {
                step,
                reason: ParkReason::HostFit,
                seen: "no model".into(),
                logs: vec![],
            })
        };
        append(Event::Built {
            job: JobId(1),
            commit: CommitSha("c1".into()),
            node: None,
        });
        append(park(Step::Check));
        assert!(
            store
                .unpark_rechecking(id, "role", true, || Ok(()))
                .is_err()
        );
        append(Event::CheckFailed {
            job: JobId(2),
            commit: CommitSha("old".into()),
            tests: vec![],
            running: None,
            log: "failed".into(),
            named: false,
        });
        append(park(Step::Check));
        assert!(
            store
                .unpark_rechecking(id, "role", true, || Ok(()))
                .is_err()
        );
        append(Event::CheckFailed {
            job: JobId(3),
            commit: CommitSha("c1".into()),
            tests: vec![],
            running: None,
            log: "failed".into(),
            named: false,
        });
        append(park(Step::Build));
        assert!(
            store
                .unpark_rechecking(id, "role", true, || Ok(()))
                .is_err()
        );
        append(park(Step::Check));
        assert!(store.unpark_rechecking(id, "role", true, || Ok(())).is_ok());
    }

    #[test]
    fn decisions_are_numbered_per_ticket_and_read_back_in_order() {
        let (store, clock) = store();
        let one = ticket(&store, "one", &[]).id;
        let two = ticket(&store, "two", &[]).id;
        let first = store
            .record_decision(
                one,
                DecisionKind::Owner,
                "Use a fade.",
                Some("docs/tui.md"),
                Some("owner"),
                None,
            )
            .unwrap();
        store
            .record_decision(two, DecisionKind::Team, "Other.", None, None, None)
            .unwrap();
        clock.advance(std::time::Duration::from_millis(5));
        let second = store
            .record_decision(
                one,
                DecisionKind::Team,
                "Keep it.",
                None,
                Some("surveyor"),
                Some("flywheel"),
            )
            .unwrap();
        assert_eq!(first.name(), "D-1-1");
        assert_eq!(second.name(), "D-1-2");
        assert_eq!(first.ratified_at, None);
        assert_eq!(second.decided_by.as_deref(), Some("surveyor"));
        assert_eq!(second.ratified_at, Some(store.now()));
        assert_eq!(store.decisions(one).unwrap(), vec![first, second]);
        assert!(store.decisions(two).unwrap()[0].n == 1);
        assert!(!store.decisions(two).unwrap()[0].settled());
    }

    /// A bare unpark names no unratified team decision as its ruling, though
    /// it was recorded after the park; a ratified one it names.
    #[test]
    fn an_unratified_team_decision_is_no_ruling() {
        let (store, clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let park = serde_json::json!({"step": "fix", "reason": "round_limit", "seen": ""});
        let team = |ratified| {
            clock.advance(std::time::Duration::from_millis(5));
            store
                .record_decision(
                    id,
                    DecisionKind::Team,
                    "Maybe.",
                    None,
                    Some("surveyor"),
                    ratified,
                )
                .unwrap()
        };
        store.append_event(id, "parked", &park).unwrap();
        team(None);
        let row = store.unpark(id, "flywheel", || Ok(())).unwrap();
        assert_eq!(row.payload.get("ruling"), None);
        store.append_event(id, "parked", &park).unwrap();
        team(Some("flywheel"));
        let row = store.unpark(id, "flywheel", || Ok(())).unwrap();
        assert_eq!(row.payload["ruling"], "D-1-2");
    }

    #[test]
    fn placing_a_missing_ticket_reports_the_ticket_before_the_guard() {
        let (store, _) = store();
        let result = store.place_ticket_ending_checks_kept(
            TicketId(9),
            "fix",
            "flywheel",
            "D-9-1",
            false,
            || Err("guard ran".into()),
        );
        assert!(matches!(result, Err(StoreError::NoTicket(TicketId(9)))));
    }

    /// A park past the fix limit's `max_round` is released by no bare
    /// unpark and no ack (D-1199-1): nothing is written, and the refusal
    /// names close, split and max_round.
    #[test]
    fn a_park_past_max_round_refuses_an_unpark_and_an_ack() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let seen = format!(
            "round 5 {} 4: no unpark admits another round",
            crate::values::rounds::PAST_MAX_ROUND
        );
        let park =
            serde_json::json!({"step": "fix", "reason": "round_limit", "seen": seen, "logs": []});
        store.append_event(id, "parked", &park).unwrap();
        let before = store.events(id).unwrap().len();
        let refused = store.unpark(id, "flywheel", || Ok(())).unwrap_err();
        let said = refused.to_string();
        assert!(
            said.contains("close the ticket, split it, or raise max_round"),
            "{said}"
        );
        let ack = past_max_round_refusal(id, &store.events(id).unwrap(), None).unwrap_err();
        assert!(ack.contains("no unpark or ack admits another"), "{ack}");
        assert_eq!(store.events(id).unwrap().len(), before);

        // A round_limit park inside max_round unparks as before.
        let park = serde_json::json!({"step": "fix", "reason": "round_limit", "seen": "round 4 would start", "logs": []});
        store.append_event(id, "parked", &park).unwrap();
        store.unpark(id, "flywheel", || Ok(())).unwrap();
    }

    /// Raising `max_round` releases a park recorded under the old one
    /// (parks.md, "Lift a brake"): the refusal reads the limit now in force.
    #[test]
    fn raising_max_round_releases_a_park_past_the_old_one() {
        use crate::values::pipeline_load::{PipelineSetting, fixtures::DEFAULT, load};
        let (mut store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let repo = store.ticket(id).unwrap().repo;
        let today = "limit = { alert = 4, park = 6, reason = \"round_limit\" }";
        let with = |max: u32| {
            let limit = format!(
                "limit = {{ park = 3, per_unpark = 1, max_round = {max}, reason = \"round_limit\" }}"
            );
            let loaded = load(&DEFAULT.replace(today, &limit)).unwrap();
            let setting = PipelineSetting::One("p".to_string());
            Some((loaded, [(repo.clone(), Some(setting))].into()))
        };
        let seen = format!(
            "round 5 {} 4: no unpark admits another round",
            crate::values::rounds::PAST_MAX_ROUND
        );
        let park =
            serde_json::json!({"step": "fix", "reason": "round_limit", "seen": seen, "logs": []});
        store.append_event(id, "parked", &park).unwrap();

        store.pipelines = with(4);
        let refused = store.unpark(id, "flywheel", || Ok(())).unwrap_err();
        assert!(refused.to_string().contains("raise max_round"), "{refused}");

        store.pipelines = with(5);
        store.unpark(id, "flywheel", || Ok(())).unwrap();
    }

    /// A ticket filed by `filer` whose review found two `spec_gap`
    /// findings, parked `spec_gap`, with a `questions.done` in its record
    /// when `asked`. The store knows surveyor and flywheel as roles.
    fn spec_gap_park(
        filer: Option<&str>,
        asked: bool,
    ) -> (Store, TicketId, Vec<crate::values::ids::FindingId>) {
        use crate::store::testing::new_ticket;
        use crate::store::{Cause, Held, ParkRouting, ReviewKind};
        use crate::values::ids::{CommitSha, JobId};
        use crate::values::runner::JobKind;

        let (store, _) = store();
        let routing = ParkRouting {
            roles: vec!["surveyor".to_string(), "flywheel".to_string()],
            ..Default::default()
        };
        let store = store.with_routing(routing);
        let id = store
            .new_ticket_by(filer, &new_ticket("work", &[]))
            .unwrap()
            .id;
        if asked {
            let asked = Event::QuestionsAsked {
                job: JobId(1),
                questions: Vec::new(),
                description: Default::default(),
                warning: None,
                node: None,
            };
            let (name, payload) = asked.to_row().unwrap();
            store.append_event(id, &name, &payload).unwrap();
        }
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Review).unwrap().id;
        let lease = std::time::Duration::from_secs(60);
        store.claim(id, "lane-a", lease).unwrap();
        let held = Held {
            ticket: id,
            holder: "lane-a",
            lease,
        };
        let commit = CommitSha("c1".to_string());
        let bodies = [
            ("which unit?".to_string(), Cause::SpecGap),
            ("which flag?".to_string(), Cause::SpecGap),
        ];
        let (_, findings) = store
            .record_review(
                held,
                ReviewKind::Code,
                &commit,
                job,
                &bodies,
                |review, ids| {
                    Event::Reviewed {
                        node: None,
                        job,
                        review,
                        commit: commit.clone(),
                        findings: ids.to_vec(),
                        kind: ReviewKind::Code,
                        causes: vec![Cause::SpecGap; ids.len()],
                    }
                    .to_row()
                },
            )
            .unwrap();
        let park = serde_json::json!({"step": "fix", "reason": "spec_gap", "seen": "", "logs": []});
        store.append_event(id, "parked", &park).unwrap();
        (store, id, findings)
    }

    /// Each `spec_gap` miss on ticket 1 as `(finding, against, by, why)`.
    fn misses(store: &Store) -> Vec<(i64, String, String, String)> {
        let misses = store.spec_gap_misses(TicketId(1)).unwrap();
        misses
            .into_iter()
            .map(|miss| (miss.finding.0, miss.against, miss.by, miss.why))
            .collect()
    }

    fn rule(store: &Store, id: TicketId, by: &str) -> Decision {
        store
            .unpark_with_ruling(
                id,
                DecisionKind::Role,
                by,
                "Seconds.",
                None,
                None,
                false,
                None,
                || Ok(()),
            )
            .unwrap()
    }

    /// One ruling on two findings of a ticket a role filed, after the
    /// question pass ran: a miss per finding against the pass and the filer.
    #[test]
    fn a_ruling_on_a_spec_gap_charges_the_question_pass_and_the_filing_role() {
        let (store, id, findings) = spec_gap_park(Some("flywheel"), true);
        let decision = rule(&store, id, "flywheel");
        let why = decision.name();
        let row = |finding: usize, against: &str| {
            (
                findings[finding].0,
                against.to_string(),
                "flywheel".to_string(),
                why.clone(),
            )
        };
        assert_eq!(
            misses(&store),
            [
                row(0, "questions"),
                row(0, "flywheel"),
                row(1, "questions"),
                row(1, "flywheel"),
            ]
        );
    }

    /// A ticket the owner filed charges only the question pass: not the
    /// owner, and not surveyor, which ruled as the fallback taker.
    #[test]
    fn a_ruling_charges_no_filer_that_is_not_a_role_nor_the_role_that_ruled() {
        let (store, id, _) = spec_gap_park(Some("owner"), true);
        rule(&store, id, "surveyor");
        let against: Vec<String> = misses(&store).into_iter().map(|row| row.1).collect();
        assert_eq!(against, ["questions", "questions"]);
    }

    /// With no `questions.done` in the record, the pass did not run, so it
    /// missed nothing.
    #[test]
    fn a_ruling_charges_no_question_pass_that_did_not_run() {
        let (store, id, _) = spec_gap_park(Some("flywheel"), false);
        rule(&store, id, "flywheel");
        let against: Vec<String> = misses(&store).into_iter().map(|row| row.1).collect();
        assert_eq!(against, ["flywheel", "flywheel"]);
    }

    /// A refused unpark writes no miss, nor anything else; `--not-a-gap`
    /// off a `spec_gap` park or without a document is refused too.
    #[test]
    fn a_refused_ruling_writes_no_miss() {
        let (store, id, _) = spec_gap_park(Some("flywheel"), true);
        let before = store.events(id).unwrap().len();
        let refused = store.unpark_with_ruling(
            id,
            DecisionKind::Role,
            "flywheel",
            "Seconds.",
            None,
            None,
            false,
            None,
            || Err("not yours".to_string()),
        );
        assert!(
            matches!(refused, Err(StoreError::Refused { .. })),
            "{refused:?}"
        );
        let no_doc = store.unpark_with_ruling(
            id,
            DecisionKind::Role,
            "flywheel",
            "Seconds.",
            None,
            None,
            true,
            None,
            || Ok(()),
        );
        assert!(
            matches!(no_doc, Err(StoreError::Refused { .. })),
            "{no_doc:?}"
        );
        assert!(misses(&store).is_empty());
        assert_eq!(store.events(id).unwrap().len(), before);
        assert!(store.decisions(id).unwrap().is_empty());

        // Another park: a ruling writes no miss, and `--not-a-gap` is refused.
        let (store, _) = crate::store::testing::store();
        let other = ticket(&store, "other", &[]).id;
        let park =
            serde_json::json!({"step": "fix", "reason": "round_limit", "seen": "", "logs": []});
        store.append_event(other, "parked", &park).unwrap();
        let not_a_gap = store.unpark_with_ruling(
            other,
            DecisionKind::Role,
            "flywheel",
            "See the doc.",
            Some("docs/units.md"),
            None,
            true,
            None,
            || Ok(()),
        );
        assert!(
            matches!(not_a_gap, Err(StoreError::Refused { .. })),
            "{not_a_gap:?}"
        );
        assert!(store.decisions(other).unwrap().is_empty());
        rule(&store, other, "flywheel");
        assert!(misses(&store).is_empty());
    }

    /// [`spec_gap_park`], then a verify that makes the second finding
    /// `implementation` and holds both for surveyor, with each finding's
    /// stored text `bodies`, and a park with `reason` after it.
    fn held_park(
        bodies: [&str; 2],
        reason: &str,
    ) -> (Store, TicketId, Vec<crate::values::ids::FindingId>) {
        use crate::store::Cause;
        use crate::values::ids::{CommitSha, JobId};

        let (store, id, findings) = spec_gap_park(Some("flywheel"), true);
        for (finding, body) in findings.iter().zip(bodies) {
            store
                .conn
                .execute(
                    "UPDATE findings SET body = ?2 WHERE id = ?1",
                    params![finding.0, body],
                )
                .unwrap();
        }
        let verified = Event::Verified {
            unquoted: Vec::new(),
            warning: None,
            node: None,
            reading: None,
            job: JobId(9),
            commit: CommitSha("c1".to_string()),
            open: findings.clone(),
            surveyor: findings.clone(),
            causes: [(findings[1], Cause::Implementation)].into_iter().collect(),
            failed: Vec::new(),
            refused: Vec::new(),
            unsent: Vec::new(),
        };
        let (name, payload) = verified.to_row().unwrap();
        store.append_event(id, &name, &payload).unwrap();
        let park = serde_json::json!({"step": "fix", "reason": reason, "seen": "", "logs": []});
        store.append_event(id, "parked", &park).unwrap();
        (store, id, findings)
    }

    fn open_ids(store: &Store, id: TicketId) -> Vec<crate::values::ids::FindingId> {
        store
            .open_findings(id)
            .unwrap()
            .into_iter()
            .map(|finding| finding.id)
            .collect()
    }

    /// On a `spec_gap` park a ruling closes no finding by the unpark: the
    /// park asks about its gap, and the other held `UNDECIDED:` finding,
    /// which it does not ask about, stays open too (t-263, review 2206).
    #[test]
    fn a_ruling_on_a_spec_gap_park_closes_no_undecided_finding() {
        let (store, id, findings) =
            held_park(["UNDECIDED: which unit?", "UNDECIDED: warn?"], "spec_gap");
        let decision = rule(&store, id, "flywheel");

        assert_eq!(open_ids(&store, id), findings);
        let rows = store.events(id).unwrap();
        assert!(rows.iter().all(|row| row.name != "findings.settled"));
        let last = rows.last().unwrap();
        assert_eq!(last.name, "unparked");
        assert_eq!(last.payload["ruling"], decision.name());
        assert_eq!(last.payload["findings"], serde_json::json!([findings[0].0]));
        let against: Vec<(i64, String)> = misses(&store)
            .into_iter()
            .map(|row| (row.0, row.1))
            .collect();
        assert_eq!(
            against,
            [
                (findings[0].0, "questions".to_string()),
                (findings[0].0, "flywheel".to_string()),
            ]
        );
    }

    /// A legacy `UNDECIDED:` finding the surveyor park does not hold is not
    /// closed by the ruling; the held one is (t-263, review 2205).
    #[test]
    fn a_ruling_closes_only_the_held_undecided_finding() {
        use crate::store::Cause;
        let (store, id, findings) = held_park(["UNDECIDED: a?", "UNDECIDED: b?"], "surveyor");
        let verified = Event::Verified {
            unquoted: Vec::new(),
            warning: None,
            node: None,
            reading: None,
            job: crate::values::ids::JobId(10),
            commit: crate::values::ids::CommitSha("c1".to_string()),
            open: findings.clone(),
            surveyor: vec![findings[0]],
            causes: findings
                .iter()
                .map(|id| (*id, Cause::Implementation))
                .collect(),
            failed: Vec::new(),
            refused: Vec::new(),
            unsent: Vec::new(),
        };
        let (name, payload) = verified.to_row().unwrap();
        store.append_event(id, &name, &payload).unwrap();
        let park = serde_json::json!({"step": "fix", "reason": "surveyor", "seen": "", "logs": []});
        store.append_event(id, "parked", &park).unwrap();
        rule(&store, id, "flywheel");

        assert_eq!(open_ids(&store, id), [findings[1]]);
        let rows = store.events(id).unwrap();
        let settled: Vec<_> = rows
            .iter()
            .filter(|r| r.name == "findings.settled")
            .collect();
        assert_eq!(settled.len(), 1);
        assert_eq!(
            settled[0].payload["findings"],
            serde_json::json!([findings[0].0])
        );
        let last = rows.last().unwrap();
        assert_eq!(last.name, "unparked");
        assert!(last.payload["findings"].is_null());
    }

    /// On a `surveyor` park a ruling closes the held finding whose stored
    /// text starts `UNDECIDED:` and leaves the plain one open, named in
    /// `unparked` for its fix round (D-239-4); no miss is written. A text
    /// that starts `UNDECIDED:` only after a space is a plain one (t-263).
    #[test]
    fn a_ruling_on_a_surveyor_park_closes_only_the_undecided_findings() {
        let (store, id, findings) = held_park(["UNDECIDED: warn?", " UNDECIDED: log?"], "surveyor");
        // Findings from before causes: the verify makes both
        // `implementation`.
        let causes = Event::Verified {
            unquoted: Vec::new(),
            warning: None,
            node: None,
            reading: None,
            job: crate::values::ids::JobId(10),
            commit: crate::values::ids::CommitSha("c1".to_string()),
            open: findings.clone(),
            surveyor: findings.clone(),
            causes: findings
                .iter()
                .map(|id| (*id, crate::store::Cause::Implementation))
                .collect(),
            failed: Vec::new(),
            refused: Vec::new(),
            unsent: Vec::new(),
        };
        let (name, payload) = causes.to_row().unwrap();
        store.append_event(id, &name, &payload).unwrap();
        let park = serde_json::json!({"step": "fix", "reason": "surveyor", "seen": "", "logs": []});
        store.append_event(id, "parked", &park).unwrap();
        rule(&store, id, "flywheel");

        assert_eq!(open_ids(&store, id), [findings[1]]);
        let rows = store.events(id).unwrap();
        let tail = &rows[rows.len() - 2..];
        assert_eq!(tail[0].name, "findings.settled");
        assert_eq!(
            tail[0].payload["findings"],
            serde_json::json!([findings[0].0])
        );
        assert_eq!(tail[1].name, "unparked");
        assert_eq!(
            tail[1].payload["findings"],
            serde_json::json!([findings[1].0])
        );
        assert!(misses(&store).is_empty());
    }

    /// `--not-a-gap` is refused, writing nothing, on a `surveyor` park; the
    /// refusal names `yard unpark --ruling` (t-263).
    #[test]
    fn not_a_gap_is_refused_where_a_ruling_closes_undecided_findings() {
        {
            let reason = "surveyor";
            let (store, id, _) = held_park(["which unit?", "UNDECIDED: warn?"], reason);
            let before = store.events(id).unwrap().len();
            let refused = store.unpark_with_ruling(
                id,
                DecisionKind::Role,
                "flywheel",
                "See the doc.",
                Some("docs/units.md"),
                None,
                true,
                None,
                || Ok(()),
            );
            let Err(StoreError::Refused { reason: why, .. }) = refused else {
                panic!("{reason}: {refused:?}");
            };
            assert!(why.contains("`yard unpark --ruling`"), "{reason}: {why}");
            assert_eq!(store.events(id).unwrap().len(), before, "{reason}");
            assert!(store.decisions(id).unwrap().is_empty(), "{reason}");
            assert_eq!(open_ids(&store, id).len(), 2, "{reason}");
            assert!(misses(&store).is_empty(), "{reason}");
        }
    }

    /// `--not-a-gap`: one miss per finding against the review and none
    /// against the pass or the filer; each finding takes `implementation`,
    /// in the column and on `unparked`.
    #[test]
    fn a_not_a_gap_ruling_charges_the_review_and_gives_implementation() {
        let (store, id, findings) = spec_gap_park(Some("flywheel"), true);
        let decision = store
            .unpark_with_ruling(
                id,
                DecisionKind::Role,
                "flywheel",
                "docs/units.md says seconds.",
                Some("docs/units.md"),
                None,
                true,
                None,
                || Ok(()),
            )
            .unwrap();
        let against: Vec<String> = misses(&store).into_iter().map(|row| row.1).collect();
        assert_eq!(against, ["review", "review"]);
        let open: Vec<_> = store
            .open_findings(id)
            .unwrap()
            .into_iter()
            .map(|finding| finding.cause)
            .collect();
        assert_eq!(open, [crate::store::Cause::Implementation; 2]);
        let record = store.events(id).unwrap();
        let unparked = &record.last().unwrap().payload;
        assert_eq!(unparked["ruling"], decision.name());
        assert_eq!(unparked["not_a_gap"], true);
        let causes = serde_json::json!({
            findings[0].0.to_string(): "implementation",
            findings[1].0.to_string(): "implementation",
        });
        assert_eq!(unparked["causes"], causes);
    }
}
