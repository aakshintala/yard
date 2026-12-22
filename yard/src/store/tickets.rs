//! Tickets, their dependency edges and the ready list.
//!
//! Holds: Tickets, dependency edges, `ready_list`.
//!
//! Edit it for: Ticket fields, edges, import, publishing state.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use serde_json::Value;

use super::{Claim, EventRow, Held, OWNER, Store, StoreError, parsed, text};
use crate::types::{IssueNumber, Priority, TicketId, Tier, Timestamp};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TicketState {
    Open,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TicketKind {
    Task,
    /// The conductor diagnoses a bug before it builds.
    Bug,
    /// A scripted change across many files.
    Sweep,
}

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
    pub internal: bool,
    /// The tier a role set. The effective tier also takes any raise the
    /// conductor recorded; see [`crate::conductor::Facts`].
    pub tier: Tier,
    pub created_at: Timestamp,
    /// Labels carried for the repo (move.md section 2), sorted. Yard gives
    /// none a meaning.
    pub labels: Vec<String>,
    pub milestone: Option<String>,
    /// The remote branch the ticket's work is on, when it is not yard's own
    /// `yard/t-<n>`. Written by an import only.
    pub branch: Option<String>,
    /// Fix rounds the ticket used before it came to yard.
    pub rounds_before: u32,
    /// The ticket gets the diagnose step before its build, whatever its kind.
    pub diagnose_first: bool,
    /// The process label the issue carried at import, for an export. Written
    /// by an import only.
    pub imported_label: Option<String>,
    /// The issue's author, or the author of a comment the import carried, is
    /// not on the repo's `team_logins` (identities.md section 3): text from
    /// outside the team, which a host that takes only marked tickets is
    /// never offered. Written by an import only.
    pub outside: bool,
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
    pub priority_by: Option<String>,
    pub priority_why: Option<String>,
    /// When the ticket's current unbroken `urgent` stretch began; `None`
    /// when it is not `urgent`.
    pub priority_at: Option<Timestamp>,
    /// The ticket is marked as the fix for its repo's red main
    /// (`docs/design/order.md`, section 4). Cleared when it closes.
    pub fixes_main: bool,
    /// Who set the mark, why and when; `None` when it is not marked.
    pub fixes_main_by: Option<String>,
    pub fixes_main_why: Option<String>,
    pub fixes_main_at: Option<Timestamp>,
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
    pub summary: Option<String>,
    /// The owner will notice the change: app behaviour, cost, alerts they
    /// get, what they must do. `false` unless the filer said so.
    pub visible: bool,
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
    /// Until 00:00 UTC of a date: `until` is that instant.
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

/// A ticket's priority as the ready list reads it (`docs/design/order.md`,
/// section 3): the highest of its own and that of every open ticket it
/// blocks, through any number of edges. Computed at read, stored nowhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Effective {
    pub level: Priority,
    /// When `urgent` was set: the earliest of the ticket's own time and
    /// every inherited one, so a blocker never sorts after the ticket it
    /// blocks. `None` unless `level` is `urgent`.
    pub urgent_at: Option<Timestamp>,
    /// The ticket whose level or time is the one in effect, when that is
    /// not the ticket's own.
    pub from: Option<TicketId>,
    /// When the ticket's own `fixes_main` mark was set, while the mark is in
    /// effect: the ticket is marked and its repo's main is red. Such a
    /// ticket sorts ahead of every other urgent one (`docs/design/order.md`,
    /// section 4). `None` otherwise.
    pub fixes_main_at: Option<Timestamp>,
}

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
pub const TICKET_CLOSED: &str = "ticket.closed";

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
/// Appended by `yard ticket mark`: `{by, host}`, `host` null when cleared. It
/// set or cleared the ticket's `host:` mark, written on the ticket in the same
/// transaction (`docs/design/identities.md`, section 3). Not a conductor event;
/// like `ticket.fixes_main`, it annotates the record and is never its last
/// record.
pub const TICKET_MARKED: &str = "ticket.marked";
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
        Some(marked) if marked != host => {
            Some(format!("{id} is marked for host {marked}, not {host}"))
        }
        _ if !only_marked => None,
        None if draining => None,
        None => Some(format!("{host} takes only tickets marked host:{host}")),
        Some(_) => ticket.outside.then(|| {
            format!("{host} takes only marked tickets, and {id}'s text came from outside the team")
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
/// row that is not a date already reached.
const HELD: &str = "EXISTS (SELECT 1 FROM holds
     WHERE holds.ticket_id = tickets.id AND (holds.until IS NULL OR holds.until > :now))";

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

/// A hold as its row's key and date: kind, issue (0 unless an issue hold)
/// and `until`.
fn hold_row(hold: &Hold) -> (&'static str, i64, Option<i64>) {
    match hold {
        Hold::Date { until } => ("date", 0, Some(until.0)),
        Hold::Sighting => ("sighting", 0, None),
        Hold::Issue { issue } => ("issue", issue.0, None),
    }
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
    pub fn new_ticket_moved_by(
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
        // Joins the caller's transaction: `yard ticket new --label` files
        // the ticket and its labels as one write.
        let tx = self.join()?;
        let mut ticket = self.open_ticket(id)?;
        ticket.labels.retain(|have| have != label);
        if !remove {
            ticket.labels.push(label.to_string());
        }
        self.conn.execute(
            "UPDATE tickets SET labels = ?2 WHERE id = ?1",
            params![id.0, labels_text(&ticket.labels)?],
        )?;
        let action = match remove {
            true => format!("label {label} removed"),
            false => format!("label {label} added"),
        };
        self.note_ticket_action(id, &action)?;
        self.note_round_alert(id)?;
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
        let tx = self.transaction()?;
        self.open_ticket(id)?;
        self.conn.execute(
            "UPDATE tickets SET milestone = ?2 WHERE id = ?1",
            params![id.0, milestone],
        )?;
        self.note_ticket_action(id, "milestone set")?;
        let ticket = self.ticket(id)?;
        tx.commit()?;
        Ok(ticket)
    }

    /// Whether the ticket has a hold that has not ended.
    pub fn is_held(&self, id: TicketId) -> Result<bool, StoreError> {
        self.is_held_at(id, self.now())
    }

    /// [`Store::is_held`] with the clock already read as `now`.
    pub(super) fn is_held_at(&self, id: TicketId, now: Timestamp) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM tickets WHERE id = :id AND {HELD})"),
            rusqlite::named_params! {":id": id.0, ":now": now.0},
            |row| row.get(0),
        )?)
    }

    /// Put `hold` on an open ticket that no live claim holds, checked in the
    /// same transaction as the insert, so a claim cannot land between the
    /// two ([`StoreError::AlreadyClaimed`] otherwise). A date hold replaces
    /// the ticket's date hold; a sighting or issue hold it has changes
    /// nothing.
    pub fn hold(&self, id: TicketId, hold: &Hold) -> Result<(), StoreError> {
        let tx = self.transaction()?;
        self.put_hold(id, hold)?;
        tx.commit()?;
        Ok(())
    }

    /// The writes of [`Store::hold`], for a caller's transaction. A hold set
    /// again starts over: its `set_at` is now and no runs were asked for.
    pub(super) fn put_hold(&self, id: TicketId, hold: &Hold) -> Result<(), StoreError> {
        self.open_ticket(id)?;
        let live = self
            .conn
            .query_row(
                "SELECT holder, expires_at FROM claims WHERE ticket_id = ?1 AND expires_at > ?2",
                params![id.0, self.now().0],
                |row| Ok((row.get(0)?, Timestamp(row.get(1)?))),
            )
            .optional()?;
        if let Some((holder, expires_at)) = live {
            return Err(StoreError::AlreadyClaimed {
                ticket: id,
                holder,
                expires_at,
            });
        }
        self.note_ticket_action(id, "hold set")?;
        self.insert_hold(id, hold)
    }

    /// The insert of [`Store::put_hold`], with no claim checked: for a caller
    /// that knows no job runs, as a parked ticket keeps its claim and runs
    /// none.
    pub(super) fn insert_hold(&self, id: TicketId, hold: &Hold) -> Result<(), StoreError> {
        let (kind, issue, until) = hold_row(hold);
        self.conn.execute(
            "INSERT INTO holds (ticket_id, kind, issue, until, set_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (ticket_id, kind, issue) DO UPDATE SET until = excluded.until,
                 set_at = excluded.set_at, runs_asked_at = NULL",
            params![id.0, kind, issue, until, self.now().0],
        )?;
        // A held ticket waits on no limit (worker.md section 6b).
        self.end_open_wait(id)?;
        Ok(())
    }

    /// Remove the ticket's hold of `hold`'s kind (for an issue hold, on that
    /// issue; a date hold's date is not compared), or every hold with `None`.
    /// Removing a hold the ticket lacks changes nothing.
    pub fn clear_hold(&self, id: TicketId, hold: Option<&Hold>) -> Result<(), StoreError> {
        self.ticket(id)?;
        self.note_ticket_action(id, "hold cleared")?;
        match hold {
            None => self
                .conn
                .execute("DELETE FROM holds WHERE ticket_id = ?1", [id.0])?,
            Some(hold) => {
                let (kind, issue, _) = hold_row(hold);
                self.conn.execute(
                    "DELETE FROM holds WHERE ticket_id = ?1 AND kind = ?2 AND issue = ?3",
                    params![id.0, kind, issue],
                )?
            }
        };
        Ok(())
    }

    /// The ticket's holds that have not ended: a date hold whose date the
    /// clock has reached has ended by itself. Date first, then sighting, then
    /// issues by number.
    pub fn holds(&self, id: TicketId) -> Result<Vec<Hold>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT kind, issue, until FROM holds
             WHERE ticket_id = ?1 AND (until IS NULL OR until > ?2)
             ORDER BY CASE kind WHEN 'date' THEN 0 WHEN 'sighting' THEN 1 ELSE 2 END, issue",
        )?;
        let holds = statement
            .query_map(params![id.0, self.now().0], |row| {
                let kind: String = row.get(0)?;
                Ok(match kind.as_str() {
                    "date" => Hold::Date {
                        until: Timestamp(row.get(2)?),
                    },
                    "sighting" => Hold::Sighting,
                    _ => Hold::Issue {
                        issue: IssueNumber(row.get(1)?),
                    },
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(holds)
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
            .query_row(
                &format!("SELECT {COLUMNS} FROM tickets WHERE id = ?1"),
                [id.0],
                ticket_from,
            )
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
    pub fn list_tickets_where(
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
        let tx = self.transaction()?;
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
        tx.commit()?;
        Ok((ticket, row))
    }

    /// Give a ticket just filed its summary and visible mark, with no event:
    /// they are part of the filing, as its title is, so the ticket's record
    /// still starts where any filing's does. A summary [`bad_summary`] names
    /// is refused. Later changes go through [`Store::set_summary`].
    pub fn file_summary(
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
    pub fn set_summary(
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
    pub fn ticket_text_at(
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
    pub fn clear_not_harness_all(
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
    pub fn set_run_mark(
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

    /// The repos whose main the store last recorded red.
    pub fn red_mains(&self) -> Result<BTreeSet<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT repo FROM main_states m
             WHERE state = 'red' AND seq = (SELECT max(seq) FROM main_states WHERE repo = m.repo)",
        )?;
        let repos = statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(repos)
    }

    /// Whether another open ticket of `ticket`'s repo was marked as the fix
    /// for its red main before it was: that one merges first (order.md,
    /// section 4).
    pub fn marked_earlier(&self, ticket: &Ticket) -> Result<bool, StoreError> {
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

    /// Record that `id`, marked as the fix for its repo's red main, merges
    /// in spite of the red main: append `main.hold_passed` {`ticket`,
    /// `step`, `cause`, `by`, `why`}, which Activity shows with who marked
    /// it and why (`docs/design/order.md`, section 4); no post. `step` is
    /// `merge`; a red main holds no start since t-147.
    ///
    /// The mark is read and the record written in one transaction, so a
    /// ticket whose mark was cleared a moment ago is not passed. Returns
    /// `None`, and writes nothing, when the ticket is not marked or is
    /// closed, or, for a merge, when another open ticket of its repo was
    /// marked earlier: nothing else merges before that one (section 4).
    /// A merge is recorded once per mark: asking again returns the record.
    /// The caller records before it acts, so a failed write holds the act.
    pub fn record_hold_passed(
        &self,
        id: TicketId,
        step: &str,
    ) -> Result<Option<EventRow>, StoreError> {
        self.record_hold_passed_for(id, step, HOLD_MAIN)
    }

    /// [`Store::record_hold_passed`] for the hold `cause` names: [`HOLD_MAIN`]
    /// for a red main, [`HOLD_RELEASE`] for a red release run (order.md,
    /// Amendment 2026-12-09). The record carries the cause, and Activity
    /// says which hold the merge went through.
    pub fn record_hold_passed_for(
        &self,
        id: TicketId,
        step: &str,
        cause: &str,
    ) -> Result<Option<EventRow>, StoreError> {
        let tx = self.join()?;
        let ticket = self.ticket(id)?;
        if !ticket.fixes_main || ticket.fixes_main_at.is_none() {
            return Ok(None);
        }
        if step == "merge" && self.marked_earlier(&ticket)? {
            return Ok(None);
        }
        let events = self.events(id)?;
        // The records since the mark was last set.
        let since: Vec<&EventRow> = events
            .iter()
            .rev()
            .take_while(|event| event.name != TICKET_FIXES_MAIN)
            .collect();
        let passes = |step: &str| {
            since
                .iter()
                .find(|event| event.name == "main.hold_passed" && event.payload["step"] == step)
        };
        if step == "merge"
            && let Some(done) = passes("merge")
        {
            return Ok(Some((*done).clone()));
        }
        // The event `main.hold_passed` {`ticket`, `step` (`merge`; a record from before t-147
        // may say `start`), `cause` (`main` or `release`; absent on a record from before
        // t-492), `by` and `why` (the mark's, from t-697)}: a ticket marked `fixes_main`
        // merged while its repo's main was red, or its release run was (order.md, "A red
        // release run holds merges"). Activity shows it with who marked the ticket and why
        // (console-api.md, What `yardd` posts); no post. Written before the merge it records:
        // a write that fails holds the merge, which a later pass tries again, and a mark
        // cleared a moment before passes nothing. A merge is recorded once per mark. A merge
        // passes only while no other open ticket of the repo was marked earlier. Not a
        // conductor event.
        let by = ticket.fixes_main_by.as_deref().unwrap_or(UNKNOWN_FILER);
        let why = ticket.fixes_main_why.as_deref().unwrap_or("");
        let row = self.append_event(
            id,
            "main.hold_passed",
            &serde_json::json!({
                "ticket": id, "step": step, "cause": cause, "by": by, "why": why,
            }),
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(Some(row))
    }

    /// The [`Effective`] priority of every open ticket.
    pub fn effective_priorities(&self) -> Result<BTreeMap<TicketId, Effective>, StoreError> {
        let open = text(&TicketState::Open)?;
        // A red release run holds as a red main does: a marked ticket is
        // urgent while either is on (order.md, Amendment 2026-12-09).
        let mut red = self.red_mains()?;
        red.extend(self.release_held()?);
        let mut own: BTreeMap<TicketId, (Priority, Option<Timestamp>)> = BTreeMap::new();
        // The tickets whose `fixes_main` mark is in effect, with its time.
        let mut fixing: BTreeMap<TicketId, Timestamp> = BTreeMap::new();
        {
            let mut statement = self.conn.prepare(
                "SELECT id, priority, priority_at, repo, fixes_main_at FROM tickets
                 WHERE state = ?1",
            )?;
            let rows = statement.query_map([&open], |row| {
                Ok((
                    TicketId(row.get(0)?),
                    parsed::<Priority>(row, 1)?,
                    row.get::<_, Option<i64>>(2)?.map(Timestamp),
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<i64>>(4)?.map(Timestamp),
                ))
            })?;
            for row in rows {
                let (id, level, at, repo, mark) = row?;
                let at = at.filter(|_| level == Priority::Urgent);
                // While its repo's main is red a marked ticket is urgent
                // from the time it was marked, or earlier when it was
                // already urgent (section 4).
                match mark.filter(|_| red.contains(&repo)) {
                    Some(mark) => {
                        fixing.insert(id, mark);
                        let at = at.map_or(mark, |at| at.min(mark));
                        own.insert(id, (Priority::Urgent, Some(at)));
                    }
                    None => {
                        own.insert(id, (level, at));
                    }
                }
            }
        }
        let blocks = self.open_dependents()?;
        let mut effective = BTreeMap::new();
        for (&id, &(level, at)) in &own {
            // The source in effect among the tickets `id` blocks: the
            // highest level, then the earliest urgent time, then the lowest id.
            let mut best: Option<(Priority, Option<Timestamp>, TicketId)> = None;
            let mut seen = BTreeSet::from([id]);
            let mut next: Vec<TicketId> = blocks.get(&id).cloned().unwrap_or_default();
            while let Some(other) = next.pop() {
                if !seen.insert(other) {
                    continue;
                }
                let (other_level, other_at) = own[&other];
                let key = |(level, at, id): (Priority, Option<Timestamp>, TicketId)| {
                    (level, at.map_or(i64::MAX, |at| at.0), id)
                };
                let candidate = (other_level, other_at, other);
                if best.is_none_or(|best| key(candidate) < key(best)) {
                    best = Some(candidate);
                }
                next.extend(blocks.get(&other).into_iter().flatten());
            }
            let found = match best {
                Some((other_level, _, other)) if other_level < level => Effective {
                    level: other_level,
                    urgent_at: best.and_then(|(_, at, _)| at),
                    from: Some(other),
                    fixes_main_at: None,
                },
                Some((Priority::Urgent, Some(other_at), other))
                    if level == Priority::Urgent && at.is_none_or(|at| other_at < at) =>
                {
                    Effective {
                        level,
                        urgent_at: Some(other_at),
                        from: Some(other),
                        fixes_main_at: fixing.get(&id).copied(),
                    }
                }
                _ => Effective {
                    level,
                    urgent_at: at,
                    from: None,
                    fixes_main_at: fixing.get(&id).copied(),
                },
            };
            effective.insert(id, found);
        }
        Ok(effective)
    }

    /// Each open ticket's open dependents: the tickets it blocks.
    fn open_dependents(&self) -> Result<BTreeMap<TicketId, Vec<TicketId>>, StoreError> {
        let open = text(&TicketState::Open)?;
        let mut blocks: BTreeMap<TicketId, Vec<TicketId>> = BTreeMap::new();
        let mut statement = self.conn.prepare(
            "SELECT deps.blocked_by, deps.ticket_id FROM deps
             JOIN tickets blocker ON blocker.id = deps.blocked_by
             JOIN tickets blocked ON blocked.id = deps.ticket_id
             WHERE blocker.state = ?1 AND blocked.state = ?1",
        )?;
        let rows = statement.query_map([&open], |row| {
            Ok((TicketId(row.get(0)?), TicketId(row.get(1)?)))
        })?;
        for row in rows {
            let (blocker, blocked) = row?;
            blocks.entry(blocker).or_default().push(blocked);
        }
        Ok(blocks)
    }

    /// Each open ticket's effective milestone (`docs/design/order.md`,
    /// section 3): the earliest rank, counted from 0, in its repo's
    /// `milestones`, of its own milestone and that of every open ticket it
    /// blocks, through any number of edges. A ticket with no milestone in
    /// that set is absent.
    pub fn effective_milestones(&self) -> Result<BTreeMap<TicketId, usize>, StoreError> {
        let milestones = self.milestone_order()?;
        let mut own: BTreeMap<TicketId, Option<usize>> = BTreeMap::new();
        {
            let mut statement = self
                .conn
                .prepare("SELECT id, repo, milestone FROM tickets WHERE state = ?1")?;
            let rows = statement.query_map([text(&TicketState::Open)?], |row| {
                Ok((
                    TicketId(row.get(0)?),
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })?;
            for row in rows {
                let (id, repo, milestone) = row?;
                let position = milestone.and_then(|milestone| {
                    milestones
                        .get(&repo)?
                        .iter()
                        .position(|listed| *listed == milestone)
                });
                own.insert(id, position);
            }
        }
        let blocks = self.open_dependents()?;
        let mut effective = BTreeMap::new();
        for &id in own.keys() {
            let mut seen = BTreeSet::from([id]);
            let mut next = vec![id];
            let mut earliest: Option<usize> = None;
            while let Some(other) = next.pop() {
                if let Some(position) = own.get(&other).copied().flatten() {
                    earliest = Some(earliest.map_or(position, |e| e.min(position)));
                }
                for &blocked in blocks.get(&other).into_iter().flatten() {
                    if seen.insert(blocked) {
                        next.push(blocked);
                    }
                }
            }
            if let Some(earliest) = earliest {
                effective.insert(id, earliest);
            }
        }
        Ok(effective)
    }

    /// A ticket's [`Effective`] priority. A closed ticket has its own level.
    pub fn effective_priority(&self, id: TicketId) -> Result<Effective, StoreError> {
        if let Some(effective) = self.effective_priorities()?.remove(&id) {
            return Ok(effective);
        }
        let ticket = self.ticket(id)?;
        Ok(Effective {
            level: ticket.priority,
            urgent_at: ticket.priority_at,
            from: None,
            fixes_main_at: None,
        })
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

    /// Every open ticket, by id: what a read bounded by the open work takes
    /// instead of [`Store::list_tickets`] (t-1189).
    pub fn open_tickets(&self) -> Result<Vec<Ticket>, StoreError> {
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
    pub fn closed_page(
        &self,
        before: Option<TicketId>,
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
                   AND (e.at, e.ticket_id) < (?1, ?2)
                   AND e.seq = (SELECT MAX(e2.seq) FROM events e2
                                WHERE e2.ticket_id = e.ticket_id
                                  AND e2.name IN ('after_merge.done', 'close.requested'))
                 ORDER BY e.at DESC, e.ticket_id DESC LIMIT ?3"
            ))?
            .query_map(params![cursor_at, cursor_id, count as i64], |row| {
                row.get::<_, i64>(0)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        // Closed tickets with neither event come last, by id downward.
        if ids.len() < count {
            let tail = self
                .conn
                .prepare(
                    "SELECT u.ticket_id FROM closed_unstamped u
                     WHERE ?1 > 0 OR (?1 = 0 AND u.ticket_id < ?2)
                     ORDER BY u.ticket_id DESC LIMIT ?3",
                )?
                .query_map(
                    params![cursor_at, cursor_id, (count - ids.len()) as i64],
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

    /// Every ticket `id` waits on, open or closed: the open ones first,
    /// then by id.
    pub fn blocked_by(&self, id: TicketId) -> Result<Vec<TicketId>, StoreError> {
        self.edges(
            "SELECT deps.blocked_by FROM deps
             JOIN tickets other ON other.id = deps.blocked_by
             WHERE deps.ticket_id = ?1
             ORDER BY other.state != ?2, deps.blocked_by",
            id,
        )
    }

    /// Every ticket that waits on `id`, open or closed: the open ones first,
    /// then by id.
    pub fn blocks(&self, id: TicketId) -> Result<Vec<TicketId>, StoreError> {
        self.edges(
            "SELECT deps.ticket_id FROM deps
             JOIN tickets other ON other.id = deps.ticket_id
             WHERE deps.blocked_by = ?1
             ORDER BY other.state != ?2, deps.ticket_id",
            id,
        )
    }

    fn edges(&self, sql: &str, id: TicketId) -> Result<Vec<TicketId>, StoreError> {
        let mut statement = self.conn.prepare(sql)?;
        let found = statement
            .query_map(params![id.0, text(&TicketState::Open)?], |row| {
                row.get(0).map(TicketId)
            })?
            .collect::<Result<_, _>>()?;
        Ok(found)
    }

    /// The open tickets that block `id`, lowest id first.
    pub fn open_blockers(&self, id: TicketId) -> Result<Vec<TicketId>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT deps.blocked_by FROM deps
             JOIN tickets blocker ON blocker.id = deps.blocked_by
             WHERE deps.ticket_id = ?1 AND blocker.state = ?2
             ORDER BY deps.blocked_by",
        )?;
        let blockers = statement
            .query_map(params![id.0, text(&TicketState::Open)?], |row| {
                row.get(0).map(TicketId)
            })?
            .collect::<Result<_, _>>()?;
        Ok(blockers)
    }

    /// The ready list: open tickets with no live claim and no hold. A blocker
    /// excludes a ticket unless it has a pushed head. Ordered by
    /// [`Store::ready_ordered`].
    pub fn ready_list(&self) -> Result<Vec<Ticket>, StoreError> {
        Ok(self
            .ready_ordered()?
            .into_iter()
            .map(|(ticket, _)| ticket)
            .collect())
    }

    /// The ready list with each ticket's [`Effective`] priority, in the
    /// order the dispatcher starts them (`docs/design/order.md`, section
    /// 3): those whose `fixes_main` mark is in effect first, urgent tickets
    /// included, by the time each was marked (section 4, DECISION-t-863-1);
    /// then effectively `urgent` tickets, by the time `urgent` was set,
    /// earliest first; then a
    /// [started](Store::started) `normal` ticket before an unstarted one (the
    /// amendment of 2026-12-10 (2); a started `low` one is not first, so
    /// `normal` still goes before `low` in a milestone); then the effective milestone's rank (a
    /// ticket with none comes after every ranked one); then `normal` before
    /// `low`; then id. The ranks are read from `milestones` at each call, so
    /// a new rank applies at the next tick.
    pub fn ready_ordered(&self) -> Result<Vec<(Ticket, Effective)>, StoreError> {
        let effective = self.effective_priorities()?;
        let positions = self.effective_milestones()?;
        let started = self.started()?;
        let mut ready: Vec<(Ticket, Effective)> = self
            .ready_by_id()?
            .into_iter()
            .map(|ticket| {
                let found = effective.get(&ticket.id).copied().unwrap_or(Effective {
                    level: ticket.priority,
                    urgent_at: ticket.priority_at,
                    from: None,
                    fixes_main_at: None,
                });
                (ticket, found)
            })
            .collect();
        ready.sort_by_key(|(ticket, effective)| {
            let urgent = effective.level == Priority::Urgent;
            // A started `low` ticket does not lead: within a milestone
            // `normal` goes before `low`, started or not (order.md,
            // Amendment 2026-12-10 (2), as read with D-451-1).
            let leads = started.contains(&ticket.id) && effective.level != Priority::Low;
            // A red main's fix goes first, before every urgent ticket
            // (order.md section 3, DECISION-t-863-1).
            (
                effective.fixes_main_at.is_none(),
                effective.fixes_main_at,
                !urgent,
                effective.urgent_at,
                !leads,
                match urgent {
                    true => 0,
                    false => positions.get(&ticket.id).copied().unwrap_or(usize::MAX),
                },
                effective.level,
                ticket.id,
            )
        });
        Ok(ready)
    }

    /// The open tickets that are started: their build has finished, so they
    /// have a `build.done` event (`docs/design/order.md`, amendment
    /// 2026-12-10 (2)).
    pub fn started(&self) -> Result<BTreeSet<TicketId>, StoreError> {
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

    /// How many tickets are open, in every repo: the count Home draws beside
    /// Tickets (`GET /api/nav`, `open_tickets`).
    pub fn open_ticket_count(&self) -> Result<usize, StoreError> {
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
    pub fn open_ticket_prs(&self, repo: &str) -> Result<usize, StoreError> {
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

    /// The ready list, oldest first.
    fn ready_by_id(&self) -> Result<Vec<Ticket>, StoreError> {
        let mut statement = self.conn.prepare(
            &format!(
                "SELECT {COLUMNS} FROM tickets
             WHERE state = ?1
               AND NOT {HELD}
               AND run_mark = 0
               AND (NOT EXISTS (
                   SELECT 1 FROM deps
                   JOIN tickets blocker ON blocker.id = deps.blocked_by
                   WHERE deps.ticket_id = tickets.id AND blocker.state = ?1)
                   OR EXISTS (SELECT 1 FROM events WHERE ticket_id = tickets.id
                              AND name IN ('push.done', 'head.adopted')))
               AND NOT EXISTS (
                   SELECT 1 FROM claims
                   WHERE claims.ticket_id = tickets.id AND claims.expires_at > :now)
             ORDER BY id"
            )
            .replace("?1", ":open"),
        )?;
        let tickets = statement
            .query_map(
                rusqlite::named_params! {
                    ":open": text(&TicketState::Open)?,
                    ":now": self.now().0,
                },
                ticket_from,
            )?
            .collect::<Result<_, _>>()?;
        Ok(tickets)
    }

    /// Open tickets with a `close.requested` and no `after_merge.done`
    /// after it (a ticket reopened after a `quiet` close has one before),
    /// blocked, parked or not. The close's own park (`after_merge`) or the
    /// owner's Stop after it ends the request; another park does not (t-895).
    pub fn close_requested(&self) -> Result<Vec<TicketId>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT id FROM tickets
             WHERE state = ?1
               AND EXISTS (SELECT 1 FROM events
                   WHERE ticket_id = tickets.id AND name = 'close.requested')
               AND NOT EXISTS (SELECT 1 FROM events d
                   WHERE d.ticket_id = tickets.id AND d.name = 'after_merge.done'
                     AND d.seq > (SELECT MAX(seq) FROM events
                         WHERE ticket_id = tickets.id AND name = 'close.requested'))
               AND NOT EXISTS (SELECT 1 FROM events p
                   WHERE p.ticket_id = tickets.id AND p.name = 'parked'
                     AND (json_extract(p.payload, '$.step') = 'after_merge' OR json_extract(p.payload, '$.reason') = 'stopped')
                     AND p.seq > (SELECT MAX(seq) FROM events
                         WHERE ticket_id = tickets.id AND name = 'close.requested'))
             ORDER BY id",
        )?;
        let ids = statement
            .query_map(params![text(&TicketState::Open)?], |row| {
                Ok(TicketId(row.get(0)?))
            })?
            .collect::<Result<_, _>>()?;
        Ok(ids)
    }

    /// Closed tickets whose work a close saved to a ref, and whose latest
    /// close (`after_merge.done`) was before `before`, with the ref not
    /// deleted since its last save: yardd deletes these. The 30 days run
    /// from the close, not from the save, which can come days earlier, and
    /// from the latest close: a ticket reopened and closed again has the
    /// whole time again for the work it saved the second time.
    pub fn closed_saves_before(&self, before: Timestamp) -> Result<Vec<TicketId>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT tickets.id FROM tickets
             WHERE tickets.state = ?1
               AND EXISTS (SELECT 1 FROM events c
                   WHERE c.ticket_id = tickets.id AND c.name = 'after_merge.done'
                     AND c.at < ?2
                     AND c.seq = (SELECT MAX(seq) FROM events
                         WHERE ticket_id = tickets.id AND name = 'after_merge.done'))
               AND (SELECT MAX(seq) FROM events s
                    WHERE s.ticket_id = tickets.id AND s.name = 'close.saved')
                   > COALESCE((SELECT MAX(seq) FROM events d
                       WHERE d.ticket_id = tickets.id
                         AND d.name = 'close.saved_deleted'), 0)
             ORDER BY tickets.id",
        )?;
        let ids = statement
            .query_map(params![text(&TicketState::Closed)?, before.0], |row| {
                Ok(TicketId(row.get(0)?))
            })?
            .collect::<Result<_, _>>()?;
        Ok(ids)
    }

    /// Close a ticket and return the open tickets this leaves with no open
    /// blocker. Closing a closed ticket changes nothing and returns the same.
    pub fn close_ticket(&self, id: TicketId) -> Result<Vec<TicketId>, StoreError> {
        let tx = self.transaction()?;
        let unblocked = self.close(id)?;
        // No `after_merge.done` follows, so `closed` commitments fire too.
        self.fire_on_close(id, false)?;
        self.reopen_if_sighted_in_close(id)?;
        tx.commit()?;
        Ok(unblocked)
    }

    /// Close an open ticket sent back to the old tools, in one transaction:
    /// a `close.requested` with reason [`RETURNED`], which ends its park, a
    /// [`TICKET_RETURNED`] naming `why` and `label`, `claim` dropped and the
    /// ticket closed. `claim` must still be the ticket's live claim, matched
    /// on holder and generation, or this fails with [`StoreError::ClaimLost`]
    /// and writes nothing; another holder's claim is never deleted. None of the conductor's close steps run: the issue,
    /// the PR and the branch stay. Each question to the owner still waiting
    /// on the ticket is withdrawn in the same transaction. Returns the
    /// tickets this unblocks.
    pub fn close_returned(
        &self,
        id: TicketId,
        claim: &Claim,
        by: &str,
        why: &str,
        label: &str,
    ) -> Result<Vec<TicketId>, StoreError> {
        let tx = self.transaction()?;
        if self.ticket(id)?.state == TicketState::Closed {
            return Err(StoreError::Closed(id));
        }
        let own = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM claims
             WHERE ticket_id = ?1 AND holder = ?2 AND gen = ?3 AND expires_at > ?4)",
            params![id.0, claim.holder, claim.generation, self.now().0],
            |row| row.get::<_, bool>(0),
        )?;
        if claim.ticket != id || !own {
            return Err(StoreError::ClaimLost {
                ticket: id,
                holder: claim.holder.clone(),
            });
        }
        let close = serde_json::json!({ "reason": RETURNED, "by": by });
        self.append_event(id, "close.requested", &close)?;
        let returned = serde_json::json!({ "by": by, "why": why, "label": label });
        self.append_event(id, TICKET_RETURNED, &returned)?;
        tx.execute(
            "DELETE FROM claims WHERE ticket_id = ?1 AND holder = ?2 AND gen = ?3",
            params![id.0, claim.holder, claim.generation],
        )?;
        let unblocked = self.close(id)?;
        // A return is a close with no merge: the questions to the owner still
        // waiting on the ticket are withdrawn with it (console-api.md, Kinds,
        // `question`). A ticket that merged but was left open by an unfinished
        // after-merge step keeps them, as a merged close does.
        let merged = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM events WHERE ticket_id = ?1 AND name = 'merge.done')",
            params![id.0],
            |row| row.get::<_, bool>(0),
        )?;
        if !merged {
            self.withdraw_questions(id, &super::withdrawn_line(id, Some(why)))?;
        }
        self.fire_on_close(id, false)?;
        tx.commit()?;
        Ok(unblocked)
    }

    /// Ask for an open ticket to close with no merge: append the
    /// `close.requested` event `name`/`payload` and drop any claim, in one
    /// transaction. The holder's next fenced write fails with
    /// [`StoreError::ClaimLost`], so its pass stops; the next pass runs the
    /// after-merge step, which stops the ticket's unfinished job before it
    /// removes anything, then publishes the note and closes the ticket. The
    /// old holder's pass and the closing pass never run at once on one host:
    /// each holds the ticket's pass lock (see `Conductor::run`).
    pub fn request_close(
        &self,
        id: TicketId,
        name: &str,
        payload: &Value,
    ) -> Result<EventRow, StoreError> {
        self.request_close_checked(id, name, payload, || Ok(()))
    }

    /// [`Store::request_close`] after `check`, which reads inside the same
    /// transaction; when it refuses, nothing is written.
    pub fn request_close_checked(
        &self,
        id: TicketId,
        name: &str,
        payload: &Value,
        check: impl FnOnce() -> Result<(), String>,
    ) -> Result<EventRow, StoreError> {
        let tx = self.transaction()?;
        check().map_err(|reason| StoreError::Refused { ticket: id, reason })?;
        if self.ticket(id)?.state == TicketState::Closed {
            return Err(StoreError::Closed(id));
        }
        let row = self.append_event(id, name, payload)?;
        tx.execute("DELETE FROM claims WHERE ticket_id = ?1", [id.0])?;
        tx.commit()?;
        Ok(row)
    }

    /// Add the edge "`ticket` is blocked by `by`". Refuses an edge that would
    /// close a cycle, including a ticket blocking itself, and an edge from or
    /// to a closed ticket: every reader counts only an open blocker on an open
    /// ticket, so that edge would be stored but show nowhere (t-521). A new
    /// edge appends `ticket.blocked`; adding an edge that exists changes
    /// nothing.
    pub fn block(&self, ticket: TicketId, by: TicketId) -> Result<(), StoreError> {
        let tx = self.transaction()?;
        let blocked = self.ticket(ticket)?;
        let blocker = self.ticket(by)?;
        for (closed, side) in [(&blocked, "the ticket"), (&blocker, "its blocker")] {
            if closed.state == TicketState::Closed {
                return Err(StoreError::Refused {
                    ticket,
                    reason: format!(
                        "cannot block {ticket} by {by}: {side} {} is closed, \
                         so the block would record nothing",
                        closed.id
                    ),
                });
            }
        }
        let cycle = ticket == by
            || tx.query_row(
                "WITH RECURSIVE waits_on(id) AS (
                     SELECT blocked_by FROM deps WHERE ticket_id = ?1
                     UNION
                     SELECT deps.blocked_by FROM deps JOIN waits_on ON deps.ticket_id = waits_on.id)
                 SELECT EXISTS (SELECT 1 FROM waits_on WHERE id = ?2)",
                [by.0, ticket.0],
                |row| row.get::<_, bool>(0),
            )?;
        if cycle {
            return Err(StoreError::Cycle { ticket, by });
        }
        let added = tx.execute(
            "INSERT OR IGNORE INTO deps (ticket_id, blocked_by) VALUES (?1, ?2)",
            [ticket.0, by.0],
        )?;
        self.open_block(ticket, by)?;
        // A block that takes is on the ticket's record (t-521); one that
        // exists already changes nothing, so it adds nothing.
        if added > 0 {
            // The event `ticket.blocked` {`blocker`}: `yard ticket block` added the edge "the
            // ticket is blocked by `blocker`", in the transaction that writes the edge. Written
            // only for a new edge, so a repeat adds none; a block on or by a closed ticket is
            // refused and writes nothing (t-521). Not a conductor event.
            self.append_event(
                ticket,
                "ticket.blocked",
                &serde_json::json!({ "blocker": by }),
            )?;
        }
        self.note_ticket_action(ticket, &format!("blocked by {by}"))?;
        // A ticket already at work continues to report its actual wait.
        if !self.blocker_allows_pass(ticket)? {
            self.end_open_wait(ticket)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Remove the edge "`ticket` is blocked by `by`". Removing an edge that
    /// does not exist changes nothing.
    pub fn unblock(&self, ticket: TicketId, by: TicketId) -> Result<(), StoreError> {
        self.joined(|| {
            self.ticket(ticket)?;
            self.ticket(by)?;
            self.conn.execute(
                "DELETE FROM deps WHERE ticket_id = ?1 AND blocked_by = ?2",
                [ticket.0, by.0],
            )?;
            self.end_block(ticket, by)?;
            self.note_ticket_action(ticket, &format!("unblocked from {by}"))?;
            Ok(())
        })
    }

    /// Finish a merged ticket: close it, append the event `event` builds from
    /// the tickets this unblocks, and release the claim. One transaction under
    /// the claim, so a closed ticket always has its event. A close with no
    /// merge gives `withdrawn`, the line each question to the owner on the
    /// ticket still waiting is withdrawn with in the same transaction
    /// ([`Store::withdraw_questions`]); a merged ticket gives none, so its
    /// post-merge checks stay (console-api.md, Kinds, `question`).
    pub fn finish_ticket(
        &self,
        held: Held<'_>,
        withdrawn: Option<&str>,
        event: impl FnOnce(&[TicketId]) -> Result<(String, Value), serde_json::Error>,
    ) -> Result<Vec<TicketId>, StoreError> {
        self.while_held(held, || {
            let unblocked = self.close(held.ticket)?;
            if let Some(text) = withdrawn {
                self.withdraw_questions(held.ticket, text)?;
            }
            // The close rule fires all but the `closed` commitments, which
            // `after_merge.done` fires; any it leaves open fire after it.
            self.fire_on_close(held.ticket, true)?;
            let (name, payload) = event(&unblocked)?;
            self.append_event(held.ticket, &name, &payload)?;
            self.fire_on_close(held.ticket, false)?;
            self.release_claim(held.ticket, held.holder)?;
            self.reopen_if_sighted_in_close(held.ticket)?;
            Ok(unblocked)
        })
    }

    /// The writes of [`Store::close_ticket`], for a caller's transaction.
    pub(super) fn close(&self, id: TicketId) -> Result<Vec<TicketId>, StoreError> {
        let open = text(&TicketState::Open)?;
        let tx = &self.conn;
        let changed = tx.execute(
            "UPDATE tickets SET state = ?2 WHERE id = ?1",
            params![id.0, text(&TicketState::Closed)?],
        )?;
        if changed == 0 {
            return Err(StoreError::NoTicket(id));
        }
        // Where a flake ticket's close falls among the events: its later
        // sightings count from here (`file_seen_before`).
        if self.ticket(id)?.title.starts_with(super::FLAKY_TITLE) {
            self.append_event(id, TICKET_CLOSED, &serde_json::json!({}))?;
        }
        // The `fixes_main` mark ends with the ticket (order.md, section 4).
        tx.execute(
            "UPDATE tickets SET fixes_main_by = NULL, fixes_main_why = NULL, fixes_main_at = NULL
             WHERE id = ?1",
            [id.0],
        )?;
        // So does a merge hold (move.md, section 3).
        tx.execute("DELETE FROM merge_holds WHERE ticket_id = ?1", [id.0])?;
        tx.execute("DELETE FROM merge_attempts WHERE ticket_id = ?1", [id.0])?;
        // A ticket that ends parked (a settled round-limit park merges with
        // no `unparked`) has no park left to take.
        self.close_park(id, "closed: the ticket closed")?;
        self.end_open_wait(id)?;
        self.end_blocks_of(id)?;
        let unblocked = {
            let mut statement = tx.prepare(
                "SELECT deps.ticket_id FROM deps
                 JOIN tickets blocked ON blocked.id = deps.ticket_id
                 WHERE deps.blocked_by = ?1 AND blocked.state = ?2
                   AND NOT EXISTS (
                       SELECT 1 FROM deps other
                       JOIN tickets blocker ON blocker.id = other.blocked_by
                       WHERE other.ticket_id = deps.ticket_id AND blocker.state = ?2)
                 ORDER BY deps.ticket_id",
            )?;
            statement
                .query_map(params![id.0, open], |row| row.get(0).map(TicketId))?
                .collect::<Result<_, _>>()?
        };
        Ok(unblocked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::{new_ticket, store, ticket};
    use std::time::Duration;

    #[test]
    fn a_new_ticket_gets_the_next_id_and_reads_back() {
        let (store, _) = store();
        let first = ticket(&store, "first", &[]);
        let second = store
            .new_ticket(&NewTicket {
                github_issue: Some(IssueNumber(41)),
                kind: TicketKind::Sweep,
                internal: true,
                ..new_ticket("second", &[])
            })
            .unwrap();
        assert_eq!(first.id, TicketId(1));
        assert_eq!(second.id, TicketId(2));
        assert_eq!(store.ticket(second.id).unwrap(), second);
        assert_eq!(second.github_issue, Some(IssueNumber(41)));
        assert_eq!(second.kind, TicketKind::Sweep);
        assert!(second.internal);
        assert_eq!(store.list_tickets().unwrap(), vec![first, second]);
    }

    #[test]
    fn a_missing_ticket_or_blocker_is_an_error() {
        let (store, _) = store();
        assert!(matches!(
            store.ticket(TicketId(9)),
            Err(StoreError::NoTicket(TicketId(9)))
        ));
        assert!(matches!(
            store.new_ticket(&new_ticket("blocked", &[TicketId(9)])),
            Err(StoreError::NoTicket(TicketId(9)))
        ));
        assert_eq!(store.list_tickets().unwrap(), Vec::new());
    }

    /// t-1188: a merged ticket's waiting questions to the owner stay, so its
    /// post-merge checks survive; a close with no merge withdraws them.
    #[test]
    fn finishing_withdraws_the_owners_waiting_questions_only_when_told() {
        use crate::store::{NewPost, PostKind};

        let (store, _) = store();
        let lease = Duration::from_secs(60);
        let ask = |ticket: TicketId| {
            let body = serde_json::json!({"topic": "yard", "title": "Check it", "context": [],
                "options": [{"key": "A", "label": "Fine", "recommended": false,
                "for": [], "against": []}], "recommendation": "R"});
            store
                .new_post(&NewPost {
                    sender: "yardd".to_string(),
                    addressee: Some("owner".to_string()),
                    kind: PostKind::Question,
                    ticket: Some(ticket),
                    reply_to: None,
                    body: body.to_string(),
                })
                .unwrap()
                .id
        };
        let event = |_: &[TicketId]| Ok(("after_merge.done".to_string(), serde_json::json!({})));
        let merged = ticket(&store, "merged", &[]).id;
        let closed = ticket(&store, "closed", &[]).id;
        let (kept, withdrawn) = (ask(merged), ask(closed));
        for (id, line) in [(merged, None), (closed, Some("Withdrawn: t-2 closed"))] {
            store.claim(id, "lane-a", lease).unwrap();
            let held = Held {
                ticket: id,
                holder: "lane-a",
                lease,
            };
            store.finish_ticket(held, line, event).unwrap();
        }

        assert!(store.topic(kept).unwrap().open);
        let topic = store.topic(withdrawn).unwrap();
        assert!(!topic.open);
        assert_eq!(topic.replies.last().unwrap().body, "Withdrawn: t-2 closed");
    }

    #[test]
    fn finishing_closes_the_ticket_records_it_and_frees_the_claim_or_does_none_of_them() {
        use std::time::Duration;

        let (store, clock) = store();
        let base = ticket(&store, "base", &[]).id;
        let blocked = ticket(&store, "blocked", &[base]).id;
        let lease = Duration::from_secs(60);
        let held = Held {
            ticket: base,
            holder: "lane-a",
            lease,
        };
        let event = |unblocked: &[TicketId]| {
            let payload = serde_json::json!({ "unblocked": unblocked });
            Ok(("after_merge.done".to_string(), payload))
        };

        // Without the claim nothing happens: the ticket stays open.
        store.claim(base, "lane-a", lease).unwrap();
        clock.advance(lease);
        assert!(matches!(
            store.finish_ticket(held, None, event),
            Err(StoreError::ClaimLost { .. })
        ));
        assert_eq!(store.ticket(base).unwrap().state, TicketState::Open);
        assert_eq!(store.events(base).unwrap(), Vec::new());

        // Nor when the event cannot be built.
        store.claim(base, "lane-a", lease).unwrap();
        let broken = |_: &[TicketId]| Err(serde::de::Error::custom("no event"));
        assert!(store.finish_ticket(held, None, broken).is_err());
        assert_eq!(store.ticket(base).unwrap().state, TicketState::Open);

        assert_eq!(
            store.finish_ticket(held, None, event).unwrap(),
            vec![blocked]
        );
        assert_eq!(store.ticket(base).unwrap().state, TicketState::Closed);
        let events = store.events(base).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].payload, serde_json::json!({"unblocked": ["t-2"]}));
        // The claim is gone, not merely left to expire.
        let claims: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM claims", [], |row| row.get(0))
            .unwrap();
        assert_eq!(claims, 0);
    }

    #[test]
    fn edges_can_be_added_and_removed_but_never_close_a_cycle() {
        let (store, _) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[a]).id;
        let c = ticket(&store, "c", &[b]).id;

        for (blocked, by) in [(a, a), (a, b), (a, c)] {
            assert!(
                matches!(store.block(blocked, by), Err(StoreError::Cycle { .. })),
                "{blocked} by {by}"
            );
        }
        assert_eq!(store.open_blockers(a).unwrap(), Vec::new());
        assert!(matches!(
            store.block(a, TicketId(9)),
            Err(StoreError::NoTicket(TicketId(9)))
        ));

        store.block(c, a).unwrap();
        store.block(c, a).unwrap();
        assert_eq!(store.open_blockers(c).unwrap(), vec![a, b]);
        store.unblock(c, b).unwrap();
        store.unblock(c, b).unwrap();
        assert_eq!(store.open_blockers(c).unwrap(), vec![a]);
        // With the edge b -> a gone, a may now wait on c.
        store.unblock(b, a).unwrap();
        store.unblock(c, a).unwrap();
        store.block(a, c).unwrap();
        assert_eq!(store.open_blockers(a).unwrap(), vec![c]);
    }

    #[test]
    fn a_role_sets_a_tier_and_the_event_names_the_role_and_a_closed_ticket_refuses() {
        let (store, _) = store();
        let id = ticket(&store, "base", &[]).id;
        assert_eq!(store.ticket(id).unwrap().tier, Tier::Normal);

        let row = store.set_tier(id, Tier::Deep, "surveyor").unwrap();
        assert_eq!(row.name, "tier.set");
        assert_eq!(
            row.payload,
            serde_json::json!({"tier": "deep", "by": "surveyor"})
        );
        assert_eq!(store.ticket(id).unwrap().tier, Tier::Deep);

        store.close_ticket(id).unwrap();
        assert!(matches!(
            store.set_tier(id, Tier::Small, "surveyor"),
            Err(StoreError::Closed(_))
        ));
        assert_eq!(store.ticket(id).unwrap().tier, Tier::Deep);
    }

    /// A ticket starts with no summary and not visible; `set_summary`
    /// changes either alone, keeps the other, records what it replaced and
    /// refuses a bad summary or a closed ticket.
    #[test]
    fn a_summary_and_visible_mark_are_set_one_at_a_time_and_keep_the_other() {
        let (store, _) = store();
        let id = ticket(&store, "t", &[]).id;
        let fresh = store.ticket(id).unwrap();
        assert_eq!((fresh.summary, fresh.visible), (None, false));
        store
            .set_summary(id, Some("Alerts come sooner"), None, "design")
            .unwrap();
        let marked = store.set_summary(id, None, Some(true), "design").unwrap();
        assert_eq!(marked.summary.as_deref(), Some("Alerts come sooner"));
        assert!(marked.visible);
        assert_eq!(marked.revision, 1);
        let rows = store.events(id).unwrap();
        let last = rows.last().unwrap();
        assert_eq!(last.name, TICKET_SUMMARY);
        assert_eq!(
            last.payload,
            serde_json::json!({"by": "design", "summary": "Alerts come sooner", "visible": false})
        );
        assert!(matches!(
            store.set_summary(id, Some(&"x".repeat(SUMMARY_MAX + 1)), None, "design"),
            Err(StoreError::Refused { .. })
        ));
        store.close_ticket(id).unwrap();
        assert!(matches!(
            store.set_summary(id, None, Some(false), "design"),
            Err(StoreError::Closed(_))
        ));
        assert!(store.ticket(id).unwrap().visible);
    }

    fn edit<'a>(at: i64, by: &'a str) -> TicketEdit<'a> {
        TicketEdit {
            at: Some(at),
            title: None,
            body: None,
            by,
            running: false,
        }
    }

    #[test]
    fn an_edit_by_a_role_that_did_not_file_the_ticket_keeps_the_old_text_in_its_event() {
        let (store, _) = store();
        let blocker = ticket(&store, "blocker", &[]).id;
        let filed = store
            .new_ticket_by(Some("owner"), &new_ticket("Old title", &[blocker]))
            .unwrap();
        assert_eq!(filed.revision, 1);

        let (edited, row) = store
            .edit_ticket(
                filed.id,
                &TicketEdit {
                    title: Some("New title"),
                    ..edit(1, "flywheel")
                },
            )
            .unwrap();
        assert_eq!(
            (edited.title.as_str(), edited.body.as_str(), edited.revision),
            ("New title", filed.body.as_str(), 2)
        );
        assert_eq!(row.name, TICKET_EDITED);
        assert_eq!(
            row.payload,
            serde_json::json!({
                "ticket": filed.id, "by": "flywheel", "revision": 2,
                "title": "Old title", "body": filed.body,
            })
        );
        // The filer and the blockers are not text: an edit keeps them.
        assert_eq!(edited.filed_by, "owner");
        assert_eq!(store.open_blockers(filed.id).unwrap(), vec![blocker]);

        let (edited, _) = store
            .edit_ticket(
                filed.id,
                &TicketEdit {
                    body: Some("A new body."),
                    ..edit(2, "surveyor")
                },
            )
            .unwrap();
        assert_eq!(
            (edited.title.as_str(), edited.body.as_str(), edited.revision),
            ("New title", "A new body.", 3)
        );
        // Each revision's text can be had again.
        let at = |revision| store.ticket_text_at(filed.id, revision).unwrap();
        assert_eq!(at(1), Some(("Old title".to_string(), filed.body.clone())));
        assert_eq!(at(2), Some(("New title".to_string(), filed.body.clone())));
        assert_eq!(
            at(3),
            Some(("New title".to_string(), "A new body.".to_string()))
        );
        assert_eq!(at(4), None);
    }

    #[test]
    fn an_edit_from_an_older_revision_is_refused_and_names_the_current_one() {
        let (store, _) = store();
        let id = ticket(&store, "base", &[]).id;
        let title = |title| TicketEdit {
            title: Some(title),
            ..edit(1, "surveyor")
        };
        store.edit_ticket(id, &title("first")).unwrap();
        // A second editor who read revision 1 does not also win.
        let refused = store.edit_ticket(id, &title("second")).unwrap_err();
        assert!(matches!(refused, StoreError::Refused { .. }), "{refused}");
        assert!(refused.to_string().contains("revision 2"), "{refused}");
        assert!(refused.to_string().contains("--at 2"), "{refused}");
        let missing = TicketEdit {
            at: None,
            ..title("second")
        };
        let refused = store.edit_ticket(id, &missing).unwrap_err().to_string();
        assert!(refused.contains("revision 2"), "{refused}");
        let ticket = store.ticket(id).unwrap();
        assert_eq!((ticket.title.as_str(), ticket.revision), ("first", 2));
        assert_eq!(store.events(id).unwrap().len(), 1);

        store.close_ticket(id).unwrap();
        assert!(matches!(
            store.edit_ticket(id, &edit(2, "surveyor")),
            Err(StoreError::Closed(_))
        ));
    }

    #[test]
    fn an_edit_while_a_job_runs_needs_running_and_one_with_none_in_flight_does_not() {
        use crate::ports::job_runner::{JobKind, JobState};
        let (store, _) = store();
        let id = ticket(&store, "base", &[]).id;
        let lease = Duration::from_secs(60);
        store.claim(id, "lane-a", lease).unwrap();
        // A live claim with no job in flight: the next job reads the new text.
        store.edit_ticket(id, &edit(1, "surveyor")).unwrap();

        let run = store.start_run(id, "mac").unwrap();
        let job = store.new_job(run, id, JobKind::Build).unwrap();
        let refused = store.edit_ticket(id, &edit(2, "surveyor")).unwrap_err();
        let refused = refused.to_string();
        assert!(
            refused.contains(&format!("build job {}", job.id)),
            "{refused}"
        );
        assert!(refused.contains("--running"), "{refused}");
        assert_eq!(store.ticket(id).unwrap().revision, 2);

        let running = TicketEdit {
            running: true,
            ..edit(2, "surveyor")
        };
        assert_eq!(store.edit_ticket(id, &running).unwrap().0.revision, 3);

        store
            .finish_job(job.id, JobState::Succeeded, "log", None)
            .unwrap();
        assert_eq!(
            store
                .edit_ticket(id, &edit(3, "surveyor"))
                .unwrap()
                .0
                .revision,
            4
        );
    }

    #[test]
    fn a_close_request_records_the_event_and_drops_the_claim() {
        let (store, _) = store();
        let id = ticket(&store, "base", &[]).id;
        store.claim(id, "lane-a", Duration::from_secs(60)).unwrap();
        let payload = serde_json::json!({"reason": "duplicate of t-9", "by": "surveyor"});

        let row = store
            .request_close(id, "close.requested", &payload)
            .unwrap();
        assert_eq!(
            (row.name.as_str(), &row.payload),
            ("close.requested", &payload)
        );
        assert!(
            !store
                .renew_claim(id, "lane-a", Duration::from_secs(60))
                .unwrap()
        );
        assert_eq!(store.ticket(id).unwrap().state, TicketState::Open);

        store.close_ticket(id).unwrap();
        assert!(matches!(
            store.request_close(id, "close.requested", &payload),
            Err(StoreError::Closed(_))
        ));
        assert_eq!(store.events(id).unwrap().len(), 1);
    }

    fn ready_ids(store: &Store) -> Vec<TicketId> {
        store.ready_list().unwrap().iter().map(|t| t.id).collect()
    }

    fn urgent(store: &Store, id: TicketId) {
        store
            .set_priority(id, Priority::Urgent, "surveyor", Some("checks fail"))
            .unwrap();
    }

    #[test]
    fn an_urgent_ticket_comes_before_older_normal_ones_and_low_after_them() {
        let (store, _) = store();
        let low = ticket(&store, "low", &[]).id;
        let old = ticket(&store, "old", &[]).id;
        let fix = ticket(&store, "fix", &[]).id;
        store
            .set_priority(low, Priority::Low, "flywheel", None)
            .unwrap();
        urgent(&store, fix);
        assert_eq!(ready_ids(&store), vec![fix, old, low]);
    }

    #[test]
    fn urgent_tickets_start_in_the_order_they_were_marked_whatever_their_ids() {
        let (store, clock) = store();
        let first = ticket(&store, "first", &[]).id;
        let second = ticket(&store, "second", &[]).id;
        urgent(&store, second);
        clock.advance(Duration::from_secs(1));
        urgent(&store, first);
        assert_eq!(ready_ids(&store), vec![second, first]);

        // Marking it again keeps its time and replaces the reason only.
        clock.advance(Duration::from_secs(1));
        store
            .set_priority(second, Priority::Urgent, "flywheel", Some("still failing"))
            .unwrap();
        assert_eq!(ready_ids(&store), vec![second, first]);
        let again = store.ticket(second).unwrap();
        assert_eq!(again.priority_why.as_deref(), Some("still failing"));
        // Cleared and marked again, a new stretch starts.
        store
            .set_priority(second, Priority::Normal, "flywheel", None)
            .unwrap();
        assert_eq!(store.ticket(second).unwrap().priority_at, None);
        urgent(&store, second);
        assert_eq!(ready_ids(&store), vec![first, second]);
    }

    #[test]
    fn a_blocker_of_an_urgent_ticket_reads_urgent_until_the_edge_or_the_ticket_goes() {
        let (store, clock) = store();
        let old = ticket(&store, "old", &[]).id;
        let deeper = ticket(&store, "deeper", &[]).id;
        let blocker = ticket(&store, "blocker", &[deeper]).id;
        let target = ticket(&store, "target", &[blocker]).id;
        urgent(&store, target);
        // Two edges away, `deeper` inherits too.
        assert_eq!(ready_ids(&store), vec![deeper, old]);
        let effective = store.effective_priority(deeper).unwrap();
        assert_eq!(effective.level, Priority::Urgent);
        assert_eq!(effective.from, Some(target));
        assert_eq!(
            effective.urgent_at,
            store.ticket(target).unwrap().priority_at
        );

        // A blocker marked urgent later than what it blocks takes the
        // earlier time, so it never sorts after the ticket it blocks.
        let other = ticket(&store, "other", &[]).id;
        clock.advance(Duration::from_secs(1));
        urgent(&store, other);
        clock.advance(Duration::from_secs(1));
        urgent(&store, deeper);
        assert_eq!(ready_ids(&store), vec![deeper, other, old]);
        assert_eq!(store.effective_priority(deeper).unwrap().from, Some(target));
        store
            .set_priority(deeper, Priority::Normal, "surveyor", None)
            .unwrap();
        store
            .set_priority(other, Priority::Normal, "surveyor", None)
            .unwrap();

        // With the edge gone it is normal again and sorts by id; the
        // blocker, now ready, still blocks the urgent ticket.
        store.unblock(blocker, deeper).unwrap();
        let effective = store.effective_priority(deeper).unwrap();
        assert_eq!((effective.level, effective.from), (Priority::Normal, None));
        assert_eq!(ready_ids(&store), vec![blocker, old, deeper, other]);
        store.block(blocker, deeper).unwrap();
        assert_eq!(ready_ids(&store), vec![deeper, old, other]);

        // Once the urgent ticket closes, its blockers are normal again.
        store.close_ticket(target).unwrap();
        assert_eq!(ready_ids(&store), vec![old, deeper, other]);
        assert_eq!(store.effective_priority(blocker).unwrap().from, None);
    }

    /// t-521, the incident: t-519 was closed with its date hold still on it,
    /// and `ticket block t-520 --by t-519` returned `Ok` and recorded nothing.
    /// It is refused, says why, and leaves no edge and no event.
    #[test]
    fn a_block_by_a_closed_ticket_is_refused_and_records_nothing() {
        let (store, _) = store();
        let blocker = ticket(&store, "blocker", &[]).id;
        let target = ticket(&store, "target", &[]).id;
        let until = Timestamp(store.now().0 + 86_400_000);
        store.hold(blocker, &Hold::Date { until }).unwrap();
        store.close_ticket(blocker).unwrap();

        let error = store.block(target, blocker).unwrap_err();

        let StoreError::Refused { reason, .. } = &error else {
            panic!("expected a refusal, got {error:?}");
        };
        assert!(reason.contains("is closed"), "{reason}");
        assert!(reason.contains(&blocker.to_string()), "{reason}");
        assert_eq!(edge_count(&store), 0);
        assert!(store.events(target).unwrap().is_empty());
    }

    /// The case the incident report described: both tickets open, the
    /// blocker under a date hold. The block takes, shows in `open_blockers`,
    /// takes the ticket off the ready list and writes one `ticket.blocked`
    /// event; a repeat changes nothing, so it adds none.
    #[test]
    fn a_block_between_open_tickets_takes_and_writes_an_event() {
        let (store, _) = store();
        let blocker = ticket(&store, "blocker", &[]).id;
        let target = ticket(&store, "target", &[]).id;
        let until = Timestamp(store.now().0 + 86_400_000);
        store.hold(blocker, &Hold::Date { until }).unwrap();
        assert_eq!(ready_ids(&store), vec![target]);

        store.block(target, blocker).unwrap();
        store.block(target, blocker).unwrap();

        assert_eq!(store.open_blockers(target).unwrap(), vec![blocker]);
        assert_eq!(ready_ids(&store), Vec::<TicketId>::new());
        let events = store.events(target).unwrap();
        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(events[0].name, "ticket.blocked");
        assert_eq!(events[0].payload["blocker"], serde_json::json!(blocker));
    }

    fn edge_count(store: &Store) -> i64 {
        store
            .conn
            .query_row("SELECT COUNT(*) FROM deps", [], |row| row.get(0))
            .unwrap()
    }

    fn ready_in(store: &Store) -> Vec<TicketId> {
        let ready = store.ready_ordered().unwrap();
        ready.iter().map(|(ticket, _)| ticket.id).collect()
    }

    fn in_milestone(store: &Store, id: TicketId, milestone: &str) {
        store.set_milestone(id, Some(milestone)).unwrap();
    }

    /// Move `name` of `example/widgets` to place `to`.
    fn rank(store: &Store, name: &str, to: i64) {
        store
            .rank_milestone(Some("example/widgets"), name, to, "surveyor", "order")
            .unwrap();
    }

    #[test]
    fn the_earlier_ranked_milestone_starts_first_none_last_and_a_new_rank_applies_at_the_next_read()
    {
        let (store, _) = store();
        let none = ticket(&store, "no milestone", &[]).id;
        let third = ticket(&store, "v9", &[]).id;
        let later = ticket(&store, "later", &[]).id;
        let earlier = ticket(&store, "earlier", &[]).id;
        // Named first, v9 is ranked first until moved.
        in_milestone(&store, third, "v9");
        in_milestone(&store, later, "v2");
        in_milestone(&store, earlier, "v1");
        assert_eq!(ready_in(&store), vec![third, later, earlier, none]);
        rank(&store, "v1", 1);
        rank(&store, "v2", 2);
        assert_eq!(ready_in(&store), vec![earlier, later, third, none]);
        assert_eq!(ready_ids(&store), vec![earlier, later, third, none]);
    }

    #[test]
    fn within_one_milestone_normal_starts_before_low() {
        let (store, _) = store();
        let low = ticket(&store, "low", &[]).id;
        let normal = ticket(&store, "normal", &[]).id;
        let elsewhere = ticket(&store, "normal in v2", &[]).id;
        in_milestone(&store, low, "v1");
        in_milestone(&store, normal, "v1");
        in_milestone(&store, elsewhere, "v2");
        store
            .set_priority(low, Priority::Low, "surveyor", Some("later"))
            .unwrap();
        // A low ticket in an earlier milestone still starts before a normal
        // one in a later.
        assert_eq!(ready_in(&store), vec![normal, low, elsewhere]);
    }

    #[test]
    fn a_blocker_with_no_milestone_sorts_with_the_milestone_it_blocks() {
        let (store, _) = store();
        let other = ticket(&store, "other in v2", &[]).id;
        let deeper = ticket(&store, "deeper", &[]).id;
        let blocker = ticket(&store, "blocker", &[deeper]).id;
        let target = ticket(&store, "target in v1", &[blocker]).id;
        in_milestone(&store, other, "v2");
        in_milestone(&store, target, "v1");
        rank(&store, "v1", 1);
        // Two edges away, `deeper` takes v1 from `target`.
        assert_eq!(ready_in(&store), vec![deeper, other]);
        // A blocker in a later milestone takes the earlier one it blocks.
        in_milestone(&store, deeper, "v2");
        assert_eq!(ready_in(&store), vec![deeper, other]);
        // Once the edge goes, it sorts by its own.
        store.unblock(blocker, deeper).unwrap();
        assert_eq!(ready_in(&store), vec![blocker, other, deeper]);
    }

    #[test]
    fn a_blocker_of_another_repo_sorts_with_the_milestone_it_blocks() {
        let (store, _) = store();
        let other = |title: &str| {
            let new = NewTicket {
                github_issue: None,
                repo: "example/gadgets".to_string(),
                title: title.to_string(),
                body: String::new(),
                kind: TicketKind::Task,
                internal: false,
                blocked_by: Vec::new(),
                tier: Tier::Normal,
            };
            store.new_ticket(&new).unwrap().id
        };
        let older = other("older, blocks nothing");
        let newer = other("newer, blocks a ticket in v1");
        let target = ticket(&store, "target in v1", &[]).id;
        in_milestone(&store, target, "v1");
        store.block(target, newer).unwrap();
        assert_eq!(ready_in(&store), vec![newer, older]);
    }

    #[test]
    fn urgent_set_time_comes_before_the_milestone() {
        let (store, clock) = store();
        let marked_first = ticket(&store, "in v2", &[]).id;
        let marked_second = ticket(&store, "in v1", &[]).id;
        in_milestone(&store, marked_second, "v1");
        in_milestone(&store, marked_first, "v2");
        urgent(&store, marked_first);
        clock.advance(Duration::from_secs(1));
        urgent(&store, marked_second);
        assert_eq!(ready_in(&store), vec![marked_first, marked_second]);
    }

    #[test]
    fn an_urgent_ticket_in_a_later_milestone_starts_before_a_normal_one_in_an_earlier() {
        let (store, _) = store();
        let first = ticket(&store, "first milestone", &[]).id;
        let fix = ticket(&store, "fix", &[]).id;
        let none = ticket(&store, "urgent, no milestone", &[]).id;
        in_milestone(&store, first, "v1");
        in_milestone(&store, fix, "v2");
        urgent(&store, fix);
        assert_eq!(ready_in(&store), vec![fix, first, none]);
        urgent(&store, none);
        assert_eq!(ready_in(&store), vec![fix, none, first]);
    }

    fn build_done(store: &Store, id: TicketId) {
        store
            .append_event(id, "build.done", &serde_json::json!({}))
            .unwrap();
    }

    #[test]
    fn a_started_ticket_of_a_later_milestone_goes_before_an_unstarted_one_of_an_earlier() {
        let (store, _) = store();
        let fresh = ticket(&store, "fresh in v1", &[]).id;
        let started = ticket(&store, "started in v2", &[]).id;
        in_milestone(&store, fresh, "v1");
        in_milestone(&store, started, "v2");
        assert_eq!(ready_in(&store), vec![fresh, started]);
        build_done(&store, started);
        assert_eq!(store.started().unwrap(), BTreeSet::from([started]));
        assert_eq!(ready_in(&store), vec![started, fresh]);
    }

    #[test]
    fn urgency_and_a_red_main_fix_still_go_before_a_started_ticket() {
        let (store, clock) = store();
        let started = ticket(&store, "started", &[]).id;
        let pressing = ticket(&store, "urgent", &[]).id;
        let fix = ticket(&store, "fix", &[]).id;
        build_done(&store, started);
        urgent(&store, pressing);
        assert_eq!(ready_in(&store), vec![pressing, started, fix]);

        // A fix for red main goes first, though it was marked later and
        // neither it nor the urgent one is started.
        store
            .record_main(&store.ticket(fix).unwrap().repo, true)
            .unwrap();
        clock.advance(Duration::from_secs(1));
        store
            .set_fixes_main(fix, true, "surveyor", Some("main fails"))
            .unwrap();
        assert_eq!(ready_in(&store), vec![fix, pressing, started]);
    }

    #[test]
    fn started_tickets_keep_milestone_order_then_id() {
        let (store, _) = store();
        let unstarted = ticket(&store, "unstarted in v1", &[]).id;
        let late = ticket(&store, "started in v2", &[]).id;
        let early = ticket(&store, "started in v1", &[]).id;
        let early_too = ticket(&store, "also started in v1", &[]).id;
        in_milestone(&store, unstarted, "v1");
        in_milestone(&store, late, "v2");
        in_milestone(&store, early, "v1");
        in_milestone(&store, early_too, "v1");
        for id in [early_too, late, early] {
            build_done(&store, id);
        }
        assert_eq!(ready_in(&store), vec![early, early_too, late, unstarted]);
    }

    #[test]
    fn a_started_low_ticket_does_not_go_before_an_unstarted_normal_one_of_its_milestone() {
        let (store, _) = store();
        let normal = ticket(&store, "normal, unstarted", &[]).id;
        let low = ticket(&store, "low, started", &[]).id;
        for id in [normal, low] {
            in_milestone(&store, id, "v1");
        }
        store
            .set_priority(low, Priority::Low, "flywheel", None)
            .unwrap();
        build_done(&store, low);
        assert_eq!(ready_in(&store), vec![normal, low]);
    }

    /// Started first is the rule that lifts a built ticket over the
    /// milestone (order.md, Amendment 2026-12-10 (2)); it cannot also be
    /// held back by a `low` ticket of an earlier milestone, or the order
    /// would loop: started normal, then unstarted normal of v1, then low of
    /// v1, then started normal of v2 again.
    #[test]
    fn a_started_normal_ticket_goes_before_a_low_one_of_an_earlier_milestone() {
        let (store, _) = store();
        let low = ticket(&store, "low in v1", &[]).id;
        let started = ticket(&store, "started normal in v2", &[]).id;
        in_milestone(&store, low, "v1");
        in_milestone(&store, started, "v2");
        store
            .set_priority(low, Priority::Low, "flywheel", None)
            .unwrap();
        assert_eq!(ready_in(&store), vec![low, started]);
        build_done(&store, started);
        assert_eq!(ready_in(&store), vec![started, low]);
    }

    #[test]
    fn a_why_is_checked_as_given_not_as_trimmed() {
        let (store, _) = store();
        let id = ticket(&store, "t", &[]).id;
        let long_then_space = format!("{} ", "x".repeat(PRIORITY_WHY_MAX));
        for why in [long_then_space.as_str(), "reason\n", "reason\n\n", "a\nb"] {
            assert!(
                matches!(
                    store.set_priority(id, Priority::Urgent, "surveyor", Some(why)),
                    Err(StoreError::Refused { .. })
                ),
                "{why:?}"
            );
        }
        let exact = "x".repeat(PRIORITY_WHY_MAX);
        store
            .set_priority(id, Priority::Urgent, "surveyor", Some(&exact))
            .unwrap();
    }

    #[test]
    fn a_closed_ticket_takes_a_priority_change() {
        let (store, _) = store();
        let id = ticket(&store, "done", &[]).id;
        store.close_ticket(id).unwrap();
        store
            .set_priority(id, Priority::Low, "surveyor", None)
            .unwrap();
        assert_eq!(store.ticket(id).unwrap().priority, Priority::Low);
    }

    #[test]
    fn the_ready_list_leaves_out_blocked_and_closed_tickets() {
        let (store, _) = store();
        let base = ticket(&store, "base", &[]);
        let other = ticket(&store, "other", &[]);
        let blocked = ticket(&store, "blocked", &[base.id, other.id]);
        let ids = |tickets: Vec<Ticket>| tickets.iter().map(|t| t.id).collect::<Vec<_>>();

        assert_eq!(ids(store.ready_list().unwrap()), vec![base.id, other.id]);
        assert_eq!(
            store.open_blockers(blocked.id).unwrap(),
            vec![base.id, other.id]
        );

        assert_eq!(store.close_ticket(base.id).unwrap(), Vec::new());
        assert_eq!(ids(store.ready_list().unwrap()), vec![other.id]);

        assert_eq!(store.close_ticket(other.id).unwrap(), vec![blocked.id]);
        assert_eq!(ids(store.ready_list().unwrap()), vec![blocked.id]);
        assert_eq!(store.close_ticket(other.id).unwrap(), vec![blocked.id]);
    }

    #[test]
    fn a_held_ticket_is_off_the_ready_list_and_a_date_hold_ends_by_itself() {
        let (store, clock) = store();
        let id = ticket(&store, "held", &[]).id;
        let ready = |store: &Store| store.ready_list().unwrap().len();
        let until = Timestamp(store.now().0 + 60_000);

        store.hold(id, &Hold::Date { until }).unwrap();
        // A second date replaces the first.
        let later = Timestamp(until.0 + 60_000);
        store.hold(id, &Hold::Date { until: later }).unwrap();
        store.hold(id, &Hold::Sighting).unwrap();
        for issue in [12, 7, 12] {
            let issue = IssueNumber(issue);
            store.hold(id, &Hold::Issue { issue }).unwrap();
        }
        let issue = |n| Hold::Issue {
            issue: IssueNumber(n),
        };
        assert_eq!(
            store.holds(id).unwrap(),
            vec![
                Hold::Date { until: later },
                Hold::Sighting,
                issue(7),
                issue(12)
            ]
        );
        assert_eq!(ready(&store), 0);

        store.clear_hold(id, Some(&Hold::Sighting)).unwrap();
        store.clear_hold(id, Some(&issue(7))).unwrap();
        assert_eq!(
            store.holds(id).unwrap(),
            vec![Hold::Date { until: later }, issue(12)]
        );
        store.clear_hold(id, Some(&issue(12))).unwrap();
        assert_eq!(ready(&store), 0);

        // The date hold ends when the clock reaches it: no one acts.
        clock.advance(Duration::from_secs(119));
        assert_eq!(ready(&store), 0);
        clock.advance(Duration::from_secs(1));
        assert_eq!(store.holds(id).unwrap(), Vec::new());
        assert_eq!(ready(&store), 1);

        // Clearing with no kind removes every hold.
        store.hold(id, &Hold::Sighting).unwrap();
        store.hold(id, &issue(3)).unwrap();
        store.clear_hold(id, None).unwrap();
        assert_eq!(store.holds(id).unwrap(), Vec::new());
        assert_eq!(ready(&store), 1);

        store.close_ticket(id).unwrap();
        assert!(matches!(
            store.hold(id, &Hold::Sighting),
            Err(StoreError::Closed(_))
        ));
    }

    #[test]
    fn a_held_ticket_cannot_be_claimed_except_to_close_it_and_a_claimed_one_cannot_be_held() {
        let (store, _) = store();
        let id = ticket(&store, "a", &[]).id;
        let lease = std::time::Duration::from_secs(60);
        store.hold(id, &Hold::Sighting).unwrap();
        assert!(matches!(
            store.claim(id, "lane-a", lease),
            Err(StoreError::Held(held)) if held == id
        ));
        assert!(!store.is_claimed(id).unwrap());
        // The close path goes past a hold.
        store.claim_for_close(id, "lane-a", lease).unwrap();
        store.release_claim(id, "lane-a").unwrap();
        store.clear_hold(id, None).unwrap();
        store.claim(id, "lane-a", lease).unwrap();
        // The hold is refused in its own transaction while the claim lives.
        assert!(matches!(
            store.hold(id, &Hold::Sighting),
            Err(StoreError::AlreadyClaimed { .. })
        ));
        assert_eq!(store.holds(id).unwrap(), Vec::new());
    }

    #[test]
    fn labels_and_milestone_are_set_and_filter_the_list_by_exact_match() {
        let (store, _) = store();
        let moved = Moved {
            labels: vec!["bug".to_string(), "area:tui".to_string(), "bug".to_string()],
            milestone: Some("v0.0.1".to_string()),
            branch: Some("fix/thing".to_string()),
            rounds_before: 3,
            diagnose_first: true,
            imported_label: Some("status:ready".to_string()),
            outside: true,
        };
        let a = store
            .new_ticket_moved(&new_ticket("a", &[]), &moved)
            .unwrap();
        assert_eq!(a.labels, ["area:tui", "bug"]);
        assert_eq!(a.milestone.as_deref(), Some("v0.0.1"));
        assert_eq!(a.branch.as_deref(), Some("fix/thing"));
        assert_eq!(a.rounds_before, 3);
        assert!(a.diagnose_first);
        assert_eq!(a.imported_label.as_deref(), Some("status:ready"));
        assert!(a.outside);
        assert_eq!(store.ticket(a.id).unwrap(), a);
        let b = ticket(&store, "b", &[]).id;
        assert_eq!(store.ticket(b).unwrap().labels, Vec::<String>::new());

        store.label(b, "area:tui", false).unwrap();
        store.label(b, "area:tui", false).unwrap();
        store.label(a.id, "bug", true).unwrap();
        assert_eq!(store.ticket(a.id).unwrap().labels, ["area:tui"]);

        let ids = |labels: &[&str], milestone: Option<&str>| {
            let labels: Vec<String> = labels.iter().map(|l| l.to_string()).collect();
            let found = store.list_tickets_where(&labels, milestone).unwrap();
            found.iter().map(|t| t.id).collect::<Vec<_>>()
        };
        assert_eq!(ids(&["area:tui"], None), vec![a.id, b]);
        assert_eq!(ids(&["area:*"], None), Vec::new());
        assert_eq!(ids(&["area:tui"], Some("v0.0.1")), vec![a.id]);
        store.label(b, "docs", false).unwrap();
        assert_eq!(ids(&["area:tui", "docs"], None), vec![b]);

        store.set_milestone(b, Some("v0.0.1")).unwrap();
        store.set_milestone(a.id, None).unwrap();
        assert_eq!(ids(&[], Some("v0.0.1")), vec![b]);
        assert_eq!(store.ticket(a.id).unwrap().milestone, None);
    }

    #[test]
    fn marks_set_in_one_millisecond_keep_the_order_they_were_set_in() {
        let (store, _) = crate::store::testing::store();
        let [a, b, c] = ["a", "b", "c"].map(|title| ticket(&store, title, &[]).id);
        store
            .record_main(&store.ticket(a).unwrap().repo, true)
            .unwrap();
        // The clock never moves: every mark has the same wall time.
        for id in [c, a, b] {
            store
                .set_fixes_main(id, true, "surveyor", Some("x"))
                .unwrap();
        }
        let order: Vec<TicketId> = store
            .ready_ordered()
            .unwrap()
            .into_iter()
            .map(|(ticket, _)| ticket.id)
            .collect();
        assert_eq!(order, [c, a, b]);
    }

    #[test]
    fn a_merge_under_the_mark_waits_for_an_earlier_marked_ticket_of_the_repo() {
        let (store, clock) = crate::store::testing::store();
        let [first, second] = ["first", "second"].map(|title| ticket(&store, title, &[]).id);
        store
            .set_fixes_main(first, true, "surveyor", Some("one"))
            .unwrap();
        clock.advance(Duration::from_secs(1));
        store
            .set_fixes_main(second, true, "flywheel", Some("two"))
            .unwrap();
        // The later mark merges nothing while the earlier one is open; a
        // start is not ordered this way.
        assert!(store.record_hold_passed(second, "merge").unwrap().is_none());
        assert!(store.record_hold_passed(second, "start").unwrap().is_some());
        assert!(store.record_hold_passed(first, "merge").unwrap().is_some());
        store.close_ticket(first).unwrap();
        assert!(store.record_hold_passed(second, "merge").unwrap().is_some());
    }

    #[test]
    fn a_merge_is_recorded_once_and_a_cleared_mark_passes_nothing() {
        let (store, _) = crate::store::testing::store();
        let id = ticket(&store, "fix", &[]).id;
        let steps = |store: &Store| {
            let events = store.events(id).unwrap();
            events
                .iter()
                .filter(|e| e.name == "main.hold_passed")
                .count()
        };
        store
            .set_fixes_main(id, true, "surveyor", Some("x"))
            .unwrap();
        let first = store.record_hold_passed(id, "merge").unwrap().unwrap();
        let again = store.record_hold_passed(id, "merge").unwrap().unwrap();
        assert_eq!(first.seq, again.seq);
        assert_eq!(steps(&store), 1);
        // Cleared a moment before the merge: nothing passes, nothing is
        // written, so the report never names a marker that is gone.
        store.set_fixes_main(id, false, "surveyor", None).unwrap();
        assert!(store.record_hold_passed(id, "merge").unwrap().is_none());
        assert_eq!(steps(&store), 1);
    }

    /// P-9450: a Done page costs what it returns: ten times the closed
    /// tickets behind it add no statements and (almost) no SQL steps.
    #[test]
    fn a_closed_page_costs_the_same_with_ten_times_the_closed_tickets() {
        let work = |closed: usize| {
            let (mut store, clock) = store();
            for n in 0..closed {
                let id = ticket(&store, &format!("t{n}"), &[]).id;
                store
                    .append_event(
                        id,
                        "after_merge.done",
                        &serde_json::json!({"unblocked": []}),
                    )
                    .unwrap();
                store.close_ticket(id).unwrap();
                clock.advance(Duration::from_secs(1));
            }
            let oldest = store.closed_page(None, closed).unwrap().unwrap();
            let oldest = oldest.last().unwrap().id;
            let counted = crate::store::testing::count_work(&mut store);
            let page = store.closed_page(None, 50).unwrap().unwrap();
            let next = store.closed_page(Some(page[49].id), 50).unwrap().unwrap();
            assert_eq!((page.len(), next.len()), (50, 50));
            // The end of the list: the oldest closed ticket has nothing after it,
            // and that empty page costs no more than a full one.
            let end = store.closed_page(Some(oldest), 50).unwrap().unwrap();
            assert!(end.is_empty());
            counted.taken()
        };
        let (small, big) = (work(100), work(1000));
        assert!(big.0 * 5 <= small.0 * 6, "{small:?} statements, {big:?}");
        // Thousands of steps: the 10x store adds no more than 20%.
        assert!(big.1 * 5 <= small.1.max(1) * 6, "{small:?} steps, {big:?}");
    }
    #[test]
    fn stamped_cursor_keeps_all_unstamped_tickets_after_it() {
        let (store, clock) = store();
        for n in 0..52 {
            let id = ticket(&store, &format!("stamped {n}"), &[]).id;
            store
                .append_event(
                    id,
                    "after_merge.done",
                    &serde_json::json!({"unblocked": []}),
                )
                .unwrap();
            store.close_ticket(id).unwrap();
            clock.advance(Duration::from_secs(1));
        }
        let unstamped = ticket(&store, "unstamped", &[]).id;
        store.close_ticket(unstamped).unwrap();
        let page = store.closed_page(None, 50).unwrap().unwrap();
        let next = store.closed_page(Some(page[49].id), 50).unwrap().unwrap();
        assert_eq!(next.len(), 3);
        assert_eq!(next.last().unwrap().id, unstamped);
    }
}
