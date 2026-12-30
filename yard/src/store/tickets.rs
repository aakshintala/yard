//! Tickets. Their dependency edges and the ready list are in `order.rs`,
//! holds in `holds.rs` and closing in `close.rs`.
//!
//! Holds: Tickets.
//!
//! Edit it for: Ticket fields, import, publishing state.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use serde_json::Value;

use super::{EventRow, OWNER, Store, StoreError, parsed, text};
use crate::values::ids::{IssueNumber, Priority, TicketId, Tier, Timestamp};
use crate::values::limits::Limits;
use crate::values::pipeline::Pipeline;
use crate::values::position::Shape;

mod close;
mod external;
pub use external::{ExternalHold, NewExternalHold};
mod holds;
mod order;

pub use order::Effective;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TicketState {
    Open,
    Closed,
}

pub use crate::values::ticket::TicketKind;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Ticket {
    pub id: TicketId,
    pub github_issue: Option<IssueNumber>,
    pub repo: String,
    pub title: String,
    pub body: String,
    pub state: TicketState,
    pub kind: TicketKind,
    /// An internal ticket is never published to GitHub.
    pub(crate) internal: bool,
    /// The tier a role set. The effective tier also takes any raise the
    /// conductor recorded; see [`crate::values::position::Facts`].
    pub tier: Tier,
    pub(crate) created_at: Timestamp,
    /// Labels carried for the repo (move.md section 2), sorted. Yard gives
    /// none a meaning.
    pub labels: Vec<String>,
    pub milestone: Option<String>,
    /// The remote branch the ticket's work is on, when it is not yard's own
    /// `yard/t-<n>`. Written by an import only.
    pub(crate) branch: Option<String>,
    /// Fix rounds the ticket used before it came to yard.
    pub(crate) rounds_before: u32,
    /// The ticket gets the diagnose step before its build, whatever its kind.
    pub(crate) diagnose_first: bool,
    /// The process label the issue carried at import, for an export. Written
    /// by an import only.
    pub(crate) imported_label: Option<String>,
    /// The issue's author, or the author of a comment the import carried, is
    /// not on the repo's `team_logins` (identities.md section 3): text from
    /// outside the team, which a host that takes only marked tickets is
    /// never offered. Written by an import only.
    pub(crate) outside: bool,
    /// The one host the ticket runs on, from `yard ticket mark <id>
    /// host:<name>` (identities.md section 3); `None` when unmarked.
    pub host_mark: Option<String>,
    /// The harnesses every job of the ticket skips, from `yard ticket mark
    /// <id> not-harness:<name>` (move.md section 9), sorted; empty when
    /// unmarked.
    pub not_harness: Vec<String>,
    /// Roles work the ticket by hand, from `yard ticket mark <id> run`
    /// (parks.md, "Tickets no lane works"): it is never placed and no job
    /// of it starts. It closes by hand.
    pub run_mark: bool,
    /// Who filed the ticket (`docs/design/descriptions.md`, section 3): the
    /// caller of `yard ticket new`, `yardd` for a ticket the conductor filed,
    /// `unknown` for one filed before the column or with no caller named.
    pub filed_by: String,
    /// The level a role or the owner set (`docs/design/order.md`, section
    /// 2). The level the ready list sorts by also takes what the ticket
    /// inherits; see [`Effective`].
    pub priority: Priority,
    /// Who set `priority`, and why; `None` for a level nobody set.
    pub(crate) priority_by: Option<String>,
    pub(crate) priority_why: Option<String>,
    /// When the ticket's current unbroken `urgent` stretch began; `None`
    /// when it is not `urgent`.
    pub(crate) priority_at: Option<Timestamp>,
    /// The ticket is marked as the fix for its repo's red main
    /// (`docs/design/order.md`, section 4). Cleared when it closes.
    pub fixes_main: bool,
    /// Who set the mark, why and when; `None` when it is not marked.
    pub(crate) fixes_main_by: Option<String>,
    pub(crate) fixes_main_why: Option<String>,
    pub(crate) fixes_main_at: Option<Timestamp>,
    /// 1 when filed, raised by each `yard ticket edit`. An edit names the
    /// revision it read, so two edits from one revision cannot both win.
    pub revision: i64,
    /// The activation whose token filed it (`docs/design/roles.md`, section
    /// 4); `None` for every other filer. One an `improve` activation filed
    /// also carries the label `improve`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activation: Option<i64>,
    /// One plain line of at most [`SUMMARY_MAX`] bytes saying what the
    /// change does for the owner or the team (descriptions.md, section 3).
    /// `yard ticket new` requires it; `None` for a ticket filed before the
    /// column, one yardd filed or one the move import brought over, until
    /// the one-off pass fills it. Never stands in for the title.
    pub(crate) summary: Option<String>,
    /// The owner will notice the change: app behaviour, cost, alerts they
    /// get, what they must do. `false` unless the filer said so.
    pub(crate) visible: bool,
}

/// What a ticket moved onto yard carries beside a [`NewTicket`]'s fields.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Moved {
    pub labels: Vec<String>,
    pub milestone: Option<String>,
    pub branch: Option<String>,
    pub rounds_before: u32,
    pub diagnose_first: bool,
    pub imported_label: Option<String>,
    pub outside: bool,
}

/// A condition that ends by itself, before which a ticket is not ready.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Hold {
    /// Until 00:00 of a date in the owner's time zone: `until` is that instant.
    Date { until: Timestamp },
    /// Until a sighting comment lands on the ticket's issue.
    Sighting,
    /// Until the repo's issue `issue` closes on GitHub.
    Issue { issue: IssueNumber },
}

/// Each repo's milestone names in rank order, as the `milestones` table
/// holds them (`Store::milestone_order`), or as `[repos."<owner>/<name>"]
/// milestones` lists them for the one read that seeds the table.
pub type Milestones = BTreeMap<String, Vec<String>>;

/// The longest summary a ticket takes, in bytes (descriptions.md, section 3).
pub const SUMMARY_MAX: usize = 140;

/// Why `summary` is not a ticket's summary: blank, more than one line, or
/// over [`SUMMARY_MAX`] bytes.
pub fn bad_summary(summary: &str) -> Option<String> {
    if summary.trim().is_empty() {
        return Some("--summary is blank".to_string());
    }
    if summary.contains(['\n', '\r']) {
        return Some("--summary is one line".to_string());
    }
    (summary.len() > SUMMARY_MAX).then(|| {
        format!(
            "--summary is at most {SUMMARY_MAX} bytes, not {}",
            summary.len()
        )
    })
}

/// The longest `why` a priority takes, in bytes.
pub const PRIORITY_WHY_MAX: usize = 200;

/// The event `yard ticket edit` appends: `ticket`, `by`, `revision` (the one
/// the edit made) and the `title` and `body` it replaced (both, whichever
/// changed). It writes the new text and revision on the ticket in the same
/// transaction. Not a conductor event; like `park.moved`, it annotates the
/// record and is never its last record.
pub const TICKET_EDITED: &str = "ticket.edited";

/// The event that changes a ticket's summary or visible mark: `by`, and the
/// `summary` and `visible` it replaced. `yard ticket new --summary` and
/// `yard ticket edit --summary`/`--visible` write the new values on the
/// ticket in the same transaction (descriptions.md, section 3). Not a
/// conductor event; like `ticket.edited`, it annotates the record and is
/// never its last record. The summary is not brief text, so it raises no
/// revision.
pub const TICKET_SUMMARY: &str = "ticket.summary";

/// The close reason of a ticket sent back to the old tools (move.md
/// section 6, D-166-1).
pub const RETURNED: &str = "returned";

/// The event a ticket's close appends, marking where it falls in the record.
pub(crate) const TICKET_CLOSED: &str = "ticket.closed";

/// The event `yard ticket return` appends: `by`, `why` and `label`, the process
/// label it put back on the issue. It gave the ticket back to its issue and
/// closed it, after a `close.requested` with `reason` `returned`, in one
/// transaction.
pub const TICKET_RETURNED: &str = "ticket.returned";

/// The event `yard unpark --ruling <text> --body <file>` appends: `ticket`,
/// `old` (the body it replaced), `ruling` (the decision's name), `by` and
/// `revision` (the one the change made). It writes the new body and revision on
/// the ticket in the ruling's transaction, before `unparked`. Every later brief
/// is built from the new body, and the ruling stays in its Amendments as the
/// reason. Like `ticket.edited`, it annotates the record.
pub const TICKET_BODY_CHANGED: &str = "ticket.body_changed";

/// The event that sets or clears the `fixes_main` mark: `by`, `set` (true to
/// mark, false to clear), `why` (null when none). `yard ticket fixes-main`, or
/// `yard ticket new --fixes-main`, marked the ticket as the fix for its repo's
/// red main or cleared the mark, written on the ticket in the same transaction
/// (`docs/design/order.md`, section 4). Not a conductor event; like
/// `park.moved`, it annotates the record and is never its last record, so a
/// mark set on a parked ticket leaves the park in place. Mark times are
/// strictly increasing across tickets: a mark set in the same millisecond as
/// another is dated one later. The import sets it from a `fixes_main_labels`
/// label with `by` `import` and `why` `label <name>`.
pub const TICKET_FIXES_MAIN: &str = "ticket.fixes_main";
pub use crate::values::ticket::TICKET_MARKED;

/// Appended by `yard ticket mark` for a `not-harness:` mark: `{by, not_harness,
/// cleared}`, `not_harness` the harness name. It added or removed one of the
/// ticket's `not-harness:<name>` marks, written on the ticket in the same
/// transaction (`docs/design/move.md`, section 9). Its own name, so a host's
/// drain reads host marks only ([`Store::drains`]). Not a conductor event; it
/// annotates the record and is never its last record.
pub const TICKET_NOT_HARNESS: &str = "ticket.not_harness";
/// Appended by `yard ticket mark <id> run`: `{by, cleared}`. It set or cleared
/// the ticket's `run` mark, written on the ticket (`run_mark`, migration
/// `202612101000_run_mark`) in the same transaction; setting it also releases
/// every claim on the ticket (`docs/design/parks.md`, "Tickets no lane works").
/// Its own name, so readers of `ticket.marked` keep reading host marks only.
/// Not a conductor event; it annotates the record and is never its last record.
pub const TICKET_RUN_MARKED: &str = "ticket.run_marked";

/// Why no job of `ticket` may start, or `None` when it may: it is marked
/// `run`, worked by roles by hand (parks.md, "Tickets no lane works").
pub fn run_bar(ticket: &Ticket) -> Option<String> {
    let id = ticket.id;
    ticket.run_mark.then(|| {
        format!(
            "{id} is marked run: roles work it by hand; clear the mark to start a job \
             (`yard ticket mark {id} run --clear`)"
        )
    })
}

/// Why `ticket` may not be claimed as host `host`'s pass under the host marks
/// (identities.md section 3), or `None` when it may: a ticket marked for a
/// host runs on no other, and a host that takes only marked tickets
/// (`only_marked`) takes only those marked for it whose text came from inside
/// the team. A ticket already admitted (`draining`) and unmarked keeps
/// running on a host that has since turned `only_marked`: the host drains
/// its running work and takes no new unmarked ticket (D-162-2).
pub fn mark_bar(ticket: &Ticket, host: &str, only_marked: bool, draining: bool) -> Option<String> {
    let id = ticket.id;
    match ticket.host_mark.as_deref() {
        Some(marked) if marked != host => Some(format!(
            "{id} is marked for host {marked}, not {host}",
            marked = crate::values::host_names::shown_host(marked),
            host = crate::values::host_names::shown_host(host)
        )),
        _ if !only_marked => None,
        None if draining => None,
        None => Some(format!(
            "{} takes only tickets marked host:{host}",
            crate::values::host_names::shown_host(host)
        )),
        Some(_) => ticket.outside.then(|| {
            format!(
                "{host} takes only marked tickets, and {id}'s text came from outside the team",
                host = crate::values::host_names::shown_host(host)
            )
        }),
    }
}

/// What `yard ticket edit` changes, and the revision its caller read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TicketEdit<'a> {
    /// The revision the edit was written from; `None` is refused.
    pub at: Option<i64>,
    pub title: Option<&'a str>,
    pub body: Option<&'a str>,
    pub by: &'a str,
    /// Edit while a job of the ticket has not ended. That job keeps the
    /// brief it started with; the next reads the new text.
    pub running: bool,
}

/// The filer of a ticket filed before `filed_by`, or with no caller named.
pub const UNKNOWN_FILER: &str = "unknown";

/// The cause of a `main.hold_passed` for a merge through a red main.
pub const HOLD_MAIN: &str = "main";

/// The cause of a `main.hold_passed` for a merge through a red release run
/// (order.md, Amendment 2026-12-09).
pub const HOLD_RELEASE: &str = "release";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTicket {
    pub github_issue: Option<IssueNumber>,
    pub repo: String,
    pub title: String,
    pub body: String,
    pub kind: TicketKind,
    pub internal: bool,
    /// Tickets that must close before this one is ready.
    pub blocked_by: Vec<TicketId>,
    pub tier: Tier,
}

const COLUMNS: &str = "id, github_issue, repo, title, body, state, kind, internal, created_at, \
     tier, filed_by, priority, priority_by, priority_why, priority_at, labels, milestone, branch, \
     rounds_before, diagnose_first, revision, imported_label, fixes_main_by, fixes_main_why, \
     fixes_main_at, outside, host_mark, not_harness, activation, run_mark, summary, visible";

/// A held ticket, as SQL over `tickets.id` with the clock at `?now`: a hold
/// row that is not a date already reached, or an external hold.
pub(super) const HELD: &str = "(EXISTS (SELECT 1 FROM holds
     WHERE holds.ticket_id = tickets.id AND (holds.until IS NULL OR holds.until > :now))
     OR EXISTS (SELECT 1 FROM external_holds WHERE external_holds.ticket_id = tickets.id))";

fn ticket_from(row: &Row<'_>) -> rusqlite::Result<Ticket> {
    Ok(Ticket {
        id: TicketId(row.get(0)?),
        github_issue: row.get::<_, Option<i64>>(1)?.map(IssueNumber),
        repo: row.get(2)?,
        title: row.get(3)?,
        body: row.get(4)?,
        state: parsed(row, 5)?,
        kind: parsed(row, 6)?,
        internal: row.get(7)?,
        created_at: Timestamp(row.get(8)?),
        tier: parsed(row, 9)?,
        filed_by: row
            .get::<_, Option<String>>(10)?
            .unwrap_or_else(|| UNKNOWN_FILER.to_string()),
        priority: parsed(row, 11)?,
        priority_by: row.get(12)?,
        priority_why: row.get(13)?,
        priority_at: row.get::<_, Option<i64>>(14)?.map(Timestamp),
        labels: serde_json::from_str(&row.get::<_, String>(15)?).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(15, rusqlite::types::Type::Text, error.into())
        })?,
        milestone: row.get(16)?,
        branch: row.get(17)?,
        rounds_before: row.get(18)?,
        diagnose_first: row.get(19)?,
        revision: row.get(20)?,
        imported_label: row.get(21)?,
        fixes_main: row.get::<_, Option<i64>>(24)?.is_some(),
        fixes_main_by: row.get(22)?,
        fixes_main_why: row.get(23)?,
        fixes_main_at: row.get::<_, Option<i64>>(24)?.map(Timestamp),
        outside: row.get(25)?,
        host_mark: row.get(26)?,
        not_harness: serde_json::from_str(&row.get::<_, String>(27)?).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(27, rusqlite::types::Type::Text, error.into())
        })?,
        activation: row.get(28)?,
        run_mark: row.get(29)?,
        summary: row.get(30)?,
        visible: row.get(31)?,
    })
}

/// Why `why` is not a priority's reason: more than one line, or over
/// [`PRIORITY_WHY_MAX`] bytes.
pub(super) fn bad_why(why: &str) -> Option<String> {
    if why.contains(['\n', '\r']) {
        return Some("--why is one line".to_string());
    }
    (why.len() > PRIORITY_WHY_MAX).then(|| {
        format!(
            "--why is at most {PRIORITY_WHY_MAX} bytes, not {}",
            why.len()
        )
    })
}

/// A label set as stored: sorted, each once.
pub(super) fn labels_text(labels: &[String]) -> Result<String, StoreError> {
    let mut labels = labels.to_vec();
    labels.sort();
    labels.dedup();
    Ok(serde_json::to_string(&labels)?)
}

impl Store {
    /// Create an open ticket. The store picks the id.
    pub fn new_ticket(&self, new: &NewTicket) -> Result<Ticket, StoreError> {
        self.new_ticket_by(None, new)
    }

    /// [`Store::new_ticket`], recording `filed_by` as the ticket's filer:
    /// the default taker of its `questions` and `spec_gap` parks and the
    /// addressee of a missing-part note. `None` records `unknown`.
    pub fn new_ticket_by(
        &self,
        filed_by: Option<&str>,
        new: &NewTicket,
    ) -> Result<Ticket, StoreError> {
        self.new_ticket_moved_by(filed_by, new, &Moved::default())
    }

    /// [`Store::new_ticket`] with what a moved ticket carries, in one
    /// transaction.
    pub fn new_ticket_moved(&self, new: &NewTicket, moved: &Moved) -> Result<Ticket, StoreError> {
        self.new_ticket_moved_by(None, new, moved)
    }

    /// [`Store::new_ticket_by`] with what a moved ticket carries.
    pub(crate) fn new_ticket_moved_by(
        &self,
        filed_by: Option<&str>,
        new: &NewTicket,
        moved: &Moved,
    ) -> Result<Ticket, StoreError> {
        let tx = self.join()?;
        let inserted = self.insert_ticket(new, filed_by.unwrap_or(UNKNOWN_FILER))?;
        let id = inserted.id;
        // The labels it was filed with (`improve`) stay beside those it moved
        // with.
        let mut labels = moved.labels.clone();
        labels.extend(inserted.labels);
        self.conn.execute(
            "UPDATE tickets SET labels = ?2, milestone = ?3, branch = ?4, rounds_before = ?5,
                 diagnose_first = ?6, imported_label = ?7, outside = ?8
             WHERE id = ?1",
            params![
                id.0,
                labels_text(&labels)?,
                moved.milestone,
                moved.branch,
                moved.rounds_before,
                moved.diagnose_first,
                moved.imported_label,
                moved.outside,
            ],
        )?;
        let ticket = self.ticket(id)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(ticket)
    }

    /// Add `label` to an open ticket, or take it off with `remove`. Adding a
    /// label it has, or removing one it lacks, changes nothing.
    pub fn label(&self, id: TicketId, label: &str, remove: bool) -> Result<Ticket, StoreError> {
        self.label_inner(id, label, remove, true)
    }

    /// Apply a console owner's complete label change, recording one event and
    /// recomputing the round alert after all label changes have landed.
    pub(crate) fn owner_labels(
        &self,
        id: TicketId,
        old: &[String],
        labels: &[String],
    ) -> Result<(), StoreError> {
        let tx = self.join()?;
        for label in old.iter().filter(|label| !labels.contains(label)) {
            self.label_inner(id, label, true, false)?;
        }
        for label in labels.iter().filter(|label| !old.contains(label)) {
            self.label_inner(id, label, false, false)?;
        }
        self.append_event(
            id,
            "ticket.owner_change",
            &serde_json::json!({"by": OWNER, "action": "labels changed"}),
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(())
    }

    fn label_inner(
        &self,
        id: TicketId,
        label: &str,
        remove: bool,
        alert: bool,
    ) -> Result<Ticket, StoreError> {
        // Joins the caller's transaction: `yard ticket new --label` files
        // the ticket and its labels as one write.
        let tx = self.join()?;
        let mut ticket = self.open_ticket(id)?;
        let had = ticket.labels.iter().any(|have| have == label);
        ticket.labels.retain(|have| have != label);
        if !remove {
            ticket.labels.push(label.to_string());
        }
        self.conn.execute(
            "UPDATE tickets SET labels = ?2 WHERE id = ?1",
            params![id.0, labels_text(&ticket.labels)?],
        )?;
        self.record_host_label(id, label, remove, had)?;
        let action = match remove {
            true => format!("label {label} removed"),
            false => format!("label {label} added"),
        };
        self.note_ticket_action(id, &action)?;
        if alert {
            self.note_round_alert(id)?;
        }
        let ticket = self.ticket(id)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(ticket)
    }

    /// Set an open ticket's milestone, or clear it with `None`.
    pub fn set_milestone(
        &self,
        id: TicketId,
        milestone: Option<&str>,
    ) -> Result<Ticket, StoreError> {
        let tx = self.join()?;
        self.open_ticket(id)?;
        self.conn.execute(
            "UPDATE tickets SET milestone = ?2 WHERE id = ?1",
            params![id.0, milestone],
        )?;
        self.note_ticket_action(id, "milestone set")?;
        let ticket = self.ticket(id)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(ticket)
    }

    /// The ticket, refused when closed.
    fn open_ticket(&self, id: TicketId) -> Result<Ticket, StoreError> {
        let ticket = self.ticket(id)?;
        if ticket.state == TicketState::Closed {
            return Err(StoreError::Closed(id));
        }
        Ok(ticket)
    }

    /// The writes of [`Store::new_ticket`], for a caller's transaction.
    pub(super) fn insert_ticket(
        &self,
        new: &NewTicket,
        filed_by: &str,
    ) -> Result<Ticket, StoreError> {
        let tx = &self.conn;
        let ticket = tx.query_row(
            &format!(
                "INSERT INTO tickets (github_issue, repo, title, body, state, kind, internal, created_at, tier, filed_by)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 RETURNING {COLUMNS}"
            ),
            params![
                new.github_issue.map(|issue| issue.0),
                new.repo,
                new.title,
                new.body,
                text(&TicketState::Open)?,
                text(&new.kind)?,
                new.internal,
                self.now().0,
                text(&new.tier)?,
                filed_by,
            ],
            ticket_from,
        )?;
        for blocker in &new.blocked_by {
            let known = tx
                .query_row("SELECT 1 FROM tickets WHERE id = ?1", [blocker.0], |_| {
                    Ok(())
                })
                .optional()?;
            if known.is_none() {
                return Err(StoreError::NoTicket(*blocker));
            }
            tx.execute(
                "INSERT OR IGNORE INTO deps (ticket_id, blocked_by) VALUES (?1, ?2)",
                [ticket.id.0, blocker.0],
            )?;
            self.open_block(ticket.id, *blocker)?;
        }
        // Made in yard and not internal: it gets an issue on the next sync
        // (`docs/design/move.md`, section 5).
        if !ticket.internal && ticket.github_issue.is_none() {
            self.want_issue(ticket.id)?;
        }
        let ticket = self.stamp_filing_activation(ticket)?;
        self.fire_on_new_ticket(&ticket)?;
        self.activate_on_new_ticket(&ticket)?;
        Ok(ticket)
    }

    /// A ticket an activation's token filed records the activation, and one
    /// an `improve` activation filed carries the label `improve`, so `yard
    /// ticket list` and the console show it came from the self-improvement
    /// run (`docs/design/roles.md`, section 4). For the caller's
    /// transaction.
    fn stamp_filing_activation(&self, ticket: Ticket) -> Result<Ticket, StoreError> {
        let Some((activation, _)) = &self.activation else {
            return Ok(ticket);
        };
        let kind: Option<String> = self
            .conn
            .query_row(
                "SELECT subject_kind FROM activations WHERE id = ?1",
                [activation],
                |row| row.get(0),
            )
            .optional()?;
        let mut labels = ticket.labels.clone();
        if kind.as_deref() == Some("improve") {
            labels.push(crate::store::IMPROVE_LABEL.to_string());
        }
        self.conn.execute(
            "UPDATE tickets SET activation = ?2, labels = ?3 WHERE id = ?1",
            params![ticket.id.0, activation, labels_text(&labels)?],
        )?;
        // A ticket filed from a channel's thread goes on its shelf.
        self.shelve_filed_ticket(&ticket, *activation)?;
        self.ticket(ticket.id)
    }

    pub fn ticket(&self, id: TicketId) -> Result<Ticket, StoreError> {
        self.conn
            .prepare_cached(&format!("SELECT {COLUMNS} FROM tickets WHERE id = ?1"))?
            .query_row([id.0], ticket_from)
            .optional()?
            .ok_or(StoreError::NoTicket(id))
    }

    /// Set a ticket's review tier and record who set it, in one transaction.
    /// A closed ticket keeps its tier, so it is refused.
    pub fn set_tier(&self, id: TicketId, tier: Tier, by: &str) -> Result<EventRow, StoreError> {
        let tx = self.transaction()?;
        if self.ticket(id)?.state == TicketState::Closed {
            return Err(StoreError::Closed(id));
        }
        self.conn.execute(
            "UPDATE tickets SET tier = ?1 WHERE id = ?2",
            params![text(&tier)?, id.0],
        )?;
        // The event `tier.set` {`tier`, `by`}: a role set the ticket's tier with `yard ticket
        // tier`, which also writes the tier on the ticket in the same transaction. Not a
        // conductor event.
        let row = self.append_event(
            id,
            "tier.set",
            &serde_json::json!({ "tier": tier, "by": by }),
        )?;
        tx.commit()?;
        Ok(row)
    }

    /// The tickets that carry every one of `labels` and, when given, the
    /// milestone `milestone`, oldest first. Exact matches.
    pub(crate) fn list_tickets_where(
        &self,
        labels: &[String],
        milestone: Option<&str>,
    ) -> Result<Vec<Ticket>, StoreError> {
        Ok(self
            .list_tickets()?
            .into_iter()
            .filter(|ticket| labels.iter().all(|label| ticket.labels.contains(label)))
            .filter(|ticket| milestone.is_none_or(|want| ticket.milestone.as_deref() == Some(want)))
            .collect())
    }

    /// Change an open ticket's title or body, raise its revision and append
    /// [`TICKET_EDITED`] holding the text it replaced, in one transaction.
    /// Refused when `edit.at` is not the ticket's revision, and while a job
    /// of the ticket has not ended unless `edit.running`: that job's brief
    /// was built from the old text. Blockers, holds and marks are not text
    /// and keep their own commands.
    pub fn edit_ticket(
        &self,
        id: TicketId,
        edit: &TicketEdit<'_>,
    ) -> Result<(Ticket, EventRow), StoreError> {
        let tx = self.join()?;
        let before = self.ticket(id)?;
        if before.state == TicketState::Closed {
            return Err(StoreError::Closed(id));
        }
        let refuse = |reason: String| StoreError::Refused { ticket: id, reason };
        if edit.at != Some(before.revision) {
            let given = match edit.at {
                Some(at) => format!("not {at}"),
                None => "and the edit names none".to_string(),
            };
            return Err(refuse(format!(
                "{id} is at revision {}, {given}: read it again with `yard ticket show {id}` and \
                 give --at {}",
                before.revision, before.revision
            )));
        }
        if let Some(job) = self.unfinished_jobs(id)?.first()
            && !edit.running
        {
            return Err(refuse(format!(
                "{id} has {} job {} running, whose brief was built from the old text: give \
                 --running to edit it anyway; that job keeps its brief and the next job reads \
                 the new text",
                job.kind, job.id
            )));
        }
        let revision = before.revision + 1;
        let title = edit.title.unwrap_or(&before.title);
        let body = edit.body.unwrap_or(&before.body);
        self.conn.execute(
            "UPDATE tickets SET title = ?1, body = ?2, revision = ?3 WHERE id = ?4",
            params![title, body, revision, id.0],
        )?;
        let row = self.append_event(
            id,
            TICKET_EDITED,
            &serde_json::json!({
                "ticket": id,
                "by": edit.by,
                "revision": revision,
                "title": before.title,
                "body": before.body,
            }),
        )?;
        let ticket = self.ticket(id)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok((ticket, row))
    }

    /// Give a ticket just filed its summary and visible mark, with no event:
    /// they are part of the filing, as its title is, so the ticket's record
    /// still starts where any filing's does. A summary [`bad_summary`] names
    /// is refused. Later changes go through [`Store::set_summary`].
    pub(crate) fn file_summary(
        &self,
        id: TicketId,
        summary: &str,
        visible: bool,
    ) -> Result<(), StoreError> {
        if let Some(reason) = bad_summary(summary) {
            return Err(StoreError::Refused { ticket: id, reason });
        }
        self.conn.execute(
            "UPDATE tickets SET summary = ?2, visible = ?3 WHERE id = ?1",
            params![id.0, summary, visible],
        )?;
        Ok(())
    }

    /// Set a ticket's summary, its visible mark, or both, and append
    /// [`TICKET_SUMMARY`] with the values replaced, in one transaction (or
    /// the caller's). `None` keeps that value. A summary
    /// [`bad_summary`] names is refused; so is a closed ticket.
    pub(crate) fn set_summary(
        &self,
        id: TicketId,
        summary: Option<&str>,
        visible: Option<bool>,
        by: &str,
    ) -> Result<Ticket, StoreError> {
        let tx = self.join()?;
        let before = self.open_ticket(id)?;
        if let Some(reason) = summary.and_then(bad_summary) {
            return Err(StoreError::Refused { ticket: id, reason });
        }
        let after_summary = summary.map(str::to_string).or(before.summary.clone());
        let after_visible = visible.unwrap_or(before.visible);
        self.conn.execute(
            "UPDATE tickets SET summary = ?2, visible = ?3 WHERE id = ?1",
            params![id.0, after_summary, after_visible],
        )?;
        self.append_event(
            id,
            TICKET_SUMMARY,
            &serde_json::json!({
                "by": by,
                "summary": before.summary,
                "visible": before.visible,
            }),
        )?;
        let ticket = self.ticket(id)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(ticket)
    }

    /// The title and body `id` had at `revision`: the ticket's own at its
    /// present revision, else the text the edit that ended `revision` kept.
    /// `None` for a revision the ticket never had.
    pub(crate) fn ticket_text_at(
        &self,
        id: TicketId,
        revision: i64,
    ) -> Result<Option<(String, String)>, StoreError> {
        let ticket = self.ticket(id)?;
        if revision == ticket.revision {
            return Ok(Some((ticket.title, ticket.body)));
        }
        let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
        let Some(row) = self.events(id)?.into_iter().find(|row| {
            [TICKET_EDITED, TICKET_BODY_CHANGED].contains(&row.name.as_str())
                && row.payload["revision"] == revision + 1
        }) else {
            return Ok(None);
        };
        if row.name == TICKET_EDITED {
            return Ok(Some((
                text(&row.payload["title"]),
                text(&row.payload["body"]),
            )));
        }
        // A ruling changes the body only: the title is the next revision's.
        Ok(self
            .ticket_text_at(id, revision + 1)?
            .map(|(title, _)| (title, text(&row.payload["old"]))))
    }

    /// Set a ticket's priority and append `ticket.priority` {`level`, `by`,
    /// `why`}, in one transaction (`docs/design/order.md`, section 2).
    /// Refused: a `by` naming a lane, a `why` of more than one line or over
    /// [`PRIORITY_WHY_MAX`] bytes as given (before any trimming), `urgent`
    /// with no `why`, and a level `owner` set when `by` is not `owner`. Marking an urgent
    /// ticket `urgent` again keeps the time its stretch began and replaces
    /// only the reason.
    pub fn set_priority(
        &self,
        id: TicketId,
        level: Priority,
        by: &str,
        why: Option<&str>,
    ) -> Result<EventRow, StoreError> {
        let refuse = |reason: String| StoreError::Refused { ticket: id, reason };
        if by.starts_with("lane:") {
            return Err(refuse(format!("{by} may not set a ticket's priority")));
        }
        // The limits hold for the text as given: trimming first would pass a
        // `why` of 200 bytes and a space, or one with a trailing newline.
        if let Some(reason) = why.and_then(bad_why) {
            return Err(refuse(reason));
        }
        let why = why.map(str::trim).filter(|why| !why.is_empty());
        if level == Priority::Urgent && why.is_none() {
            return Err(refuse(
                "urgent needs --why: one line on what is failing for want of it".to_string(),
            ));
        }
        let tx = self.join()?;
        let ticket = self.ticket(id)?;
        if ticket.priority_by.as_deref() == Some(OWNER) && by != OWNER {
            return Err(refuse(format!(
                "{id}'s priority {} was set by {OWNER}; only {OWNER} changes it",
                ticket.priority
            )));
        }
        let at = match (level, ticket.priority, ticket.priority_at) {
            (Priority::Urgent, Priority::Urgent, Some(at)) => Some(at),
            (Priority::Urgent, _, _) => Some(self.now()),
            _ => None,
        };
        self.conn.execute(
            "UPDATE tickets SET priority = ?1, priority_by = ?2, priority_why = ?3, priority_at = ?4
             WHERE id = ?5",
            params![text(&level)?, by, why, at.map(|at| at.0), id.0],
        )?;
        // The event `ticket.priority` {`level` (`urgent`, `normal`, `low`), `by`, `why` (null
        // when none)}: `yard ticket priority`, or `yard ticket new --priority`, set the
        // ticket's priority, written on the ticket in the same transaction
        // (`docs/design/order.md`, section 2). The import sets `low` from a `low_labels` label
        // with `by` `import` and `why` `label <name>` (section 5). Not a conductor event.
        let row = self.append_event(
            id,
            "ticket.priority",
            &serde_json::json!({ "level": level, "by": by, "why": why }),
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(row)
    }

    /// Set or clear the mark that a ticket is the fix for its repo's red
    /// main, and append `ticket.fixes_main` {`by`, `set`, `why`}, in one
    /// transaction (`docs/design/order.md`, section 4). Refused: a `by`
    /// naming a lane, a `why` of more than one line or over
    /// [`PRIORITY_WHY_MAX`] bytes, setting with no `why`, and a closed
    /// ticket. Setting it again replaces who, why and when.
    pub fn set_fixes_main(
        &self,
        id: TicketId,
        set: bool,
        by: &str,
        why: Option<&str>,
    ) -> Result<EventRow, StoreError> {
        let refuse = |reason: String| StoreError::Refused { ticket: id, reason };
        if by.starts_with("lane:") {
            return Err(refuse(format!("{by} may not mark a ticket as fixing main")));
        }
        if let Some(reason) = why.and_then(bad_why) {
            return Err(refuse(reason));
        }
        let why = why.map(str::trim).filter(|why| !why.is_empty());
        if set && why.is_none() {
            return Err(refuse(
                "marking a ticket as fixing main needs --why: one line on what it fixes"
                    .to_string(),
            ));
        }
        let tx = self.join()?;
        if self.ticket(id)?.state == TicketState::Closed {
            return Err(StoreError::Closed(id));
        }
        // Marks are ordered by this time (section 4), so no two share one:
        // a mark set in the same millisecond as another goes after it.
        let latest: Option<i64> =
            self.conn
                .query_row("SELECT max(fixes_main_at) FROM tickets", [], |row| {
                    row.get(0)
                })?;
        let (mark_by, mark_why, at) = match set {
            true => (
                Some(by),
                why,
                Some(latest.map_or(self.now().0, |latest| self.now().0.max(latest + 1))),
            ),
            false => (None, None, None),
        };
        self.conn.execute(
            "UPDATE tickets SET fixes_main_by = ?1, fixes_main_why = ?2, fixes_main_at = ?3
             WHERE id = ?4",
            params![mark_by, mark_why, at, id.0],
        )?;
        let row = self.append_event(
            id,
            TICKET_FIXES_MAIN,
            &serde_json::json!({ "by": by, "set": set, "why": why }),
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(row)
    }

    /// Set a ticket's `host:` mark, replacing any it had, or clear it with
    /// `None`. The caller has checked the host (identities.md section 3).
    pub fn set_host_mark(
        &self,
        id: TicketId,
        host: Option<&str>,
        by: &str,
    ) -> Result<EventRow, StoreError> {
        let tx = self.join()?;
        if self.ticket(id)?.state == TicketState::Closed {
            return Err(StoreError::Closed(id));
        }
        self.conn.execute(
            "UPDATE tickets SET host_mark = ?1 WHERE id = ?2",
            params![host, id.0],
        )?;
        self.settle_host_labels(id)?;
        let row = self.append_event(
            id,
            TICKET_MARKED,
            &serde_json::json!({ "by": by, "host": host }),
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(row)
    }

    /// Add the mark `not-harness:<harness>` to a ticket, or with `clear`
    /// remove it (move.md section 9). The caller has checked the name.
    pub fn set_not_harness(
        &self,
        id: TicketId,
        harness: &str,
        clear: bool,
        by: &str,
    ) -> Result<EventRow, StoreError> {
        let tx = self.join()?;
        let ticket = self.ticket(id)?;
        if ticket.state == TicketState::Closed {
            return Err(StoreError::Closed(id));
        }
        let row = self.write_not_harness(&ticket, harness, clear, by)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(row)
    }

    /// Remove the mark `not-harness:<harness>` from every ticket of `repo`
    /// that carries it, open or closed, for the day its cause is fixed
    /// (move.md section 9). Returns the tickets it was removed from.
    pub(crate) fn clear_not_harness_all(
        &self,
        repo: &str,
        harness: &str,
        by: &str,
    ) -> Result<Vec<TicketId>, StoreError> {
        let tx = self.join()?;
        let mut cleared = Vec::new();
        for ticket in self.list_tickets()? {
            if ticket.repo == repo && ticket.not_harness.iter().any(|name| name == harness) {
                self.write_not_harness(&ticket, harness, true, by)?;
                cleared.push(ticket.id);
            }
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(cleared)
    }

    /// Set or clear a ticket's `run` mark (parks.md, "Tickets no lane
    /// works"). Refused while a job of it has not ended. Setting it releases
    /// every claim on the ticket in the same transaction, so its lane is
    /// free and its open wait row ends; a park stays open, and the worktree
    /// and branch stay as they are.
    pub(crate) fn set_run_mark(
        &self,
        id: TicketId,
        clear: bool,
        by: &str,
    ) -> Result<EventRow, StoreError> {
        let tx = self.join()?;
        if self.ticket(id)?.state == TicketState::Closed {
            return Err(StoreError::Closed(id));
        }
        if !clear && let Some(job) = self.unfinished_jobs(id)?.first() {
            return Err(StoreError::Refused {
                ticket: id,
                reason: format!(
                    "{id} not marked run: job {} has not ended; cancel it first with \
                     `yard job cancel`",
                    job.id.0
                ),
            });
        }
        self.conn.execute(
            "UPDATE tickets SET run_mark = ?1 WHERE id = ?2",
            params![!clear, id.0],
        )?;
        if !clear {
            self.conn
                .execute("DELETE FROM claims WHERE ticket_id = ?1", [id.0])?;
            // No pass visits it again to end the row its last tick wrote.
            self.end_open_wait(id)?;
        }
        let row = self.append_event(
            id,
            TICKET_RUN_MARKED,
            &serde_json::json!({ "by": by, "cleared": clear }),
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(row)
    }

    fn write_not_harness(
        &self,
        ticket: &Ticket,
        harness: &str,
        clear: bool,
        by: &str,
    ) -> Result<EventRow, StoreError> {
        let mut names: BTreeSet<&str> = ticket.not_harness.iter().map(String::as_str).collect();
        match clear {
            true => names.remove(harness),
            false => names.insert(harness),
        };
        self.conn.execute(
            "UPDATE tickets SET not_harness = ?1 WHERE id = ?2",
            params![serde_json::to_string(&names)?, ticket.id.0],
        )?;
        self.append_event(
            ticket.id,
            TICKET_NOT_HARNESS,
            &serde_json::json!({ "by": by, "not_harness": harness, "cleared": clear }),
        )
    }

    /// Whether this repo's latest recorded main is red, without scanning other repos.
    pub(crate) fn red_main(&self, repo: &str) -> Result<bool, StoreError> {
        if self.repo_access_only(repo) {
            return Ok(false);
        }
        Ok(self
            .conn
            .query_row(
                "SELECT state = 'red' FROM main_states WHERE repo = ?1 ORDER BY seq DESC LIMIT 1",
                [repo],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    /// The repos whose main the store last recorded red.
    pub(crate) fn red_mains(&self) -> Result<BTreeSet<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT repo FROM main_states m
             WHERE state = 'red' AND seq = (SELECT max(seq) FROM main_states WHERE repo = m.repo)",
        )?;
        let mut repos: BTreeSet<String> = statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        repos.retain(|repo| !self.repo_access_only(repo));
        Ok(repos)
    }

    /// Whether another open ticket of `ticket`'s repo was marked as the fix
    /// for its red main before it was: that one merges first (order.md,
    /// section 4).
    pub(crate) fn marked_earlier(&self, ticket: &Ticket) -> Result<bool, StoreError> {
        let Some(marked_at) = ticket.fixes_main_at.filter(|_| ticket.fixes_main) else {
            return Ok(false);
        };
        let earlier: i64 = self.conn.query_row(
            "SELECT count(*) FROM tickets
             WHERE repo = ?1 AND state = ?2 AND id <> ?3 AND fixes_main_at < ?4",
            params![
                ticket.repo,
                text(&TicketState::Open)?,
                ticket.id.0,
                marked_at.0
            ],
            |row| row.get(0),
        )?;
        Ok(earlier > 0)
    }

    /// Distinct labels used by tickets of one repo, in name order.
    pub(crate) fn repo_ticket_labels(&self, repo: &str) -> Result<Vec<String>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT label FROM repo_ticket_labels WHERE repo = ?1 ORDER BY label")?;
        let labels = statement
            .query_map([repo], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(labels)
    }

    /// Every ticket, oldest first.
    pub fn list_tickets(&self) -> Result<Vec<Ticket>, StoreError> {
        let mut statement = self
            .conn
            .prepare(&format!("SELECT {COLUMNS} FROM tickets ORDER BY id"))?;
        let tickets = statement
            .query_map([], ticket_from)?
            .collect::<Result<_, _>>()?;
        Ok(tickets)
    }

    /// The tickets of `repo` made at `since` or later that have a GitHub
    /// issue and are not internal, oldest first.
    pub fn public_issue_tickets_since(
        &self,
        repo: &str,
        since: Timestamp,
    ) -> Result<Vec<Ticket>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM tickets WHERE repo = ?1 AND github_issue IS NOT NULL \
             AND internal = 0 AND created_at >= ?2 ORDER BY id"
        ))?;
        let tickets = statement
            .query_map(params![repo, since.0], ticket_from)?
            .collect::<Result<_, _>>()?;
        Ok(tickets)
    }

    /// Every open ticket, by id: what a read bounded by the open work takes
    /// instead of [`Store::list_tickets`] (t-1189).
    pub(crate) fn open_tickets(&self) -> Result<Vec<Ticket>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM tickets WHERE state <> 'closed' ORDER BY id"
        ))?;
        let tickets = statement
            .query_map([], ticket_from)?
            .collect::<Result<_, _>>()?;
        Ok(tickets)
    }

    /// Up to `count` closed tickets, newest closed first: by the time of the
    /// last `after_merge.done` or `close.requested` event, a ticket with
    /// neither last, then by id downward. `before` starts the page after that
    /// ticket in the same order; `None` when it names no closed ticket.
    /// `repo` (`owner/name`) leaves only that repository's tickets; the
    /// cursor may name a closed ticket of any.
    pub(crate) fn closed_page(
        &self,
        before: Option<TicketId>,
        repo: Option<&str>,
        count: usize,
    ) -> Result<Option<Vec<Ticket>>, StoreError> {
        if let Some(before) = before {
            match self.ticket(before) {
                Ok(ticket) if ticket.state == TicketState::Closed => {}
                Ok(_) | Err(StoreError::NoTicket(_)) => return Ok(None),
                Err(error) => return Err(error),
            }
        }
        // The close time of a ticket is that of its last closing event. The page walks
        // the closing events newest first on `events_close` and stops at `count`
        // tickets, so its work follows the page, not the closed tickets there are.
        const CLOSING: &str = "e.name IN ('after_merge.done', 'close.requested')";
        let (cursor_at, cursor_id) = match before {
            Some(id) => {
                let at: i64 = self.conn.query_row(
                    &format!(
                        "SELECT COALESCE((SELECT e.at FROM events e
                           WHERE e.ticket_id = ?1 AND {CLOSING} ORDER BY e.seq DESC LIMIT 1), 0)"
                    ),
                    [id.0],
                    |row| row.get(0),
                )?;
                (at, id.0)
            }
            None => (i64::MAX, i64::MAX),
        };
        let mut ids = self
            .conn
            .prepare(&format!(
                "SELECT e.ticket_id FROM events e INDEXED BY events_close
                 CROSS JOIN tickets t ON t.id = e.ticket_id
                 WHERE {CLOSING} AND t.state = 'closed'
                   AND (?4 IS NULL OR t.repo = ?4)
                   AND (e.at, e.ticket_id) < (?1, ?2)
                   AND e.seq = (SELECT MAX(e2.seq) FROM events e2
                                WHERE e2.ticket_id = e.ticket_id
                                  AND e2.name IN ('after_merge.done', 'close.requested'))
                 ORDER BY e.at DESC, e.ticket_id DESC LIMIT ?3"
            ))?
            .query_map(params![cursor_at, cursor_id, count as i64, repo], |row| {
                row.get::<_, i64>(0)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        // Closed tickets with neither event come last, by id downward.
        if ids.len() < count {
            let tail = self
                .conn
                .prepare(
                    "SELECT u.ticket_id FROM closed_unstamped u
                     WHERE (?1 > 0 OR (?1 = 0 AND u.ticket_id < ?2))
                       AND (?4 IS NULL OR EXISTS (SELECT 1 FROM tickets t
                            WHERE t.id = u.ticket_id AND t.repo = ?4))
                     ORDER BY u.ticket_id DESC LIMIT ?3",
                )?
                .query_map(
                    params![cursor_at, cursor_id, (count - ids.len()) as i64, repo],
                    |row| row.get::<_, i64>(0),
                )?
                .collect::<Result<Vec<_>, _>>()?;
            ids.extend(tail);
        }
        let tickets = ids
            .into_iter()
            .map(|id| self.ticket(TicketId(id)))
            .collect::<Result<_, _>>()?;
        Ok(Some(tickets))
    }

    /// The open tickets that are started: their build has finished, so they
    /// have a `build.done` event (`docs/design/order.md`, amendment
    /// 2026-12-10 (2)).
    pub(crate) fn started(&self) -> Result<BTreeSet<TicketId>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT id FROM tickets
             WHERE state = ?1
               AND EXISTS (SELECT 1 FROM events
                   WHERE ticket_id = tickets.id AND name = 'build.done')",
        )?;
        let ids = statement
            .query_map(params![text(&TicketState::Open)?], |row| {
                Ok(TicketId(row.get(0)?))
            })?
            .collect::<Result<_, _>>()?;
        Ok(ids)
    }

    /// Every open ticket with a job that actually started since it was last
    /// reopened: its id, repo and whether it has merged since.
    pub(crate) fn job_started(&self) -> Result<Vec<(TicketId, String, bool)>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT t.id, t.repo,
                    EXISTS (SELECT 1 FROM events e WHERE e.ticket_id = t.id AND e.name = 'merge.done'
                        AND e.seq > COALESCE((SELECT MAX(seq) FROM events WHERE ticket_id = t.id AND name = 'ticket.reopened'), 0))
             FROM tickets t
             WHERE t.state = 'open'
               AND EXISTS (SELECT 1 FROM runs r JOIN jobs j ON j.run_id = r.id
                   WHERE r.ticket_id = t.id
                     AND COALESCE(r.after_seq, 0) >= COALESCE((SELECT MAX(seq) FROM events WHERE ticket_id = t.id AND name = 'ticket.reopened'), 0)
                     AND (j.handle IS NOT NULL OR (j.state IS NOT NULL AND j.reason IS NOT 'not started'
                          AND (j.log IS NULL OR substr(j.log, 1, length(?1)) != ?1))))",
        )?;
        let rows = statement.query_map(params![super::NOT_STARTED], |row| {
            Ok((TicketId(row.get(0)?), row.get(1)?, row.get(2)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Open, unmerged tickets with a job that actually started, grouped by
    /// repo. The caller excludes the currently parked tickets.
    pub(crate) fn work_in_progress(
        &self,
        parked: &[super::Park],
    ) -> Result<BTreeMap<String, usize>, StoreError> {
        let mut counts = BTreeMap::new();
        for (id, repo, merged) in self.job_started()? {
            if !merged && !parked.iter().any(|park| park.ticket == id) {
                *counts.entry(repo).or_insert(0) += 1;
            }
        }
        Ok(counts)
    }

    /// How many tickets are open, in every repo: the count Home draws beside
    /// Tickets (`GET /api/nav`, `open_tickets`).
    pub(crate) fn open_ticket_count(&self) -> Result<usize, StoreError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM tickets WHERE state = ?1",
            params![text(&TicketState::Open)?],
            |row| row.get(0),
        )?;
        Ok(count as usize)
    }

    /// How many open tickets of `repo` have an open pull request, from the
    /// open/merge/close events and the latest GitHub observation. A closed
    /// observation or a `pr_closed` park excludes it until it is reopened.
    /// A pull request no ticket owns is not counted (order.md section 3).
    pub(crate) fn open_ticket_prs(&self, repo: &str) -> Result<usize, StoreError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM tickets
             WHERE state = ?1 AND repo = ?2
               AND EXISTS (
                   SELECT 1 FROM events opened
                   WHERE opened.ticket_id = tickets.id AND opened.name = 'open_pr.done'
                     AND NOT EXISTS (
                         SELECT 1 FROM events ended
                         WHERE ended.ticket_id = tickets.id AND ended.seq > opened.seq
                           AND ended.name IN ('merge.done', 'after_merge.pr_closed'))
                     AND NOT COALESCE((
                         SELECT observed.name = 'pr.observed_closed'
                         FROM events observed
                         WHERE observed.ticket_id = tickets.id AND observed.seq > opened.seq
                           AND observed.name IN ('pr.observed_closed', 'pr.observed_open')
                         ORDER BY observed.seq DESC LIMIT 1), 0)
                     AND NOT COALESCE((
                         SELECT latest.name = 'parked'
                                AND json_extract(latest.payload, '$.reason') = 'pr_closed'
                                AND NOT EXISTS (
                                    SELECT 1 FROM events reopened
                                    WHERE reopened.ticket_id = tickets.id
                                      AND reopened.name = 'pr.observed_open'
                                      AND reopened.seq > latest.seq)
                         FROM events latest
                         WHERE latest.ticket_id = tickets.id AND latest.seq > opened.seq
                           AND latest.name IN ('parked', 'unparked')
                         ORDER BY latest.seq DESC LIMIT 1), 0))",
            params![text(&TicketState::Open)?, repo],
            |row| row.get(0),
        )?;
        Ok(count as usize)
    }
}

#[cfg(test)]
mod tests;

impl From<&Ticket> for Shape {
    fn from(ticket: &Ticket) -> Shape {
        Shape {
            kind: ticket.kind,
            diagnose_first: ticket.diagnose_first,
            rounds_before: ticket.rounds_before,
            labels: crate::values::pipeline::Labels::of(&ticket.labels),
            pipeline: Pipeline::default_pipeline(),
            limits: Limits::DEFAULT,
        }
    }
}
