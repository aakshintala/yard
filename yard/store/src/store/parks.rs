//! Park records and opening, closing and listing stops.
//! Edit this module for those operations; routing and moves live in their modules.
//! Opening a park names its taker and opens a topic in the same transaction;
//! `unparked`, `close.requested` and `park.moved` close the topic.

mod moves;
mod routing;
pub use moves::{LaneMove, MoveWhy, PARK_MOVED, ParkMoves};
pub use routing::{ParkRouting, RemoteRoles};

use crate::values::step::ParkReportHints;

/// Validated form and pipeline inputs, assembled without configuration parsing in storage.
#[derive(Debug, Clone)]
pub struct FormInputs {
    pub loaded: crate::values::pipeline_load::Loaded,
    pub pipelines:
        std::collections::BTreeMap<String, Option<crate::values::pipeline_load::PipelineSetting>>,
    pub split_lines: std::collections::BTreeMap<String, u32>,
}

use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde_json::Value;

use super::commitments::YARDD;
use super::posts::{CLOSES, COLUMNS, row_post};
use super::{EventRow, Job, Post, PostKind, Store, StoreError};
use crate::values::ids::{TicketId, Timestamp};
use crate::values::runner::JobKind;

/// The event `yard park bundle <ticket> --out <file>` appends
/// (`docs/design/parks.md`, section 3b): `commit` (the commit the bundle
/// holds), `ref` (where the taker pushes it) and `by` (the caller, the taker of
/// the ticket's open `workflow_edit` park). `ref` is the held head's branch
/// that `push.held` names, or, on a park the close opened (step `after_merge`),
/// `refs/yard/closed/<ticket>` for the commit the close saves. The runner on
/// the ticket's host writes the bundle in the lane's worktree with the lane's
/// token, holding the one ref `refs/yard/bundle/<ticket>` (made for the bundle
/// and deleted after), as for the worker's push; a remote host's comes back
/// over its worker's connection, and the answer carries it in base64 for the
/// CLI to write at `--out`, which yardd is never told. Refused, writing
/// nothing, for a ticket with no open park, a park of another reason, a caller
/// that is not the park's taker (admin counts as the owner), a held head the
/// worktree no longer has, and a commit already on the base branch. Like
/// `park.moved`, an annotation.
pub const PARK_BUNDLED: &str = "park.bundled";

pub use crate::values::ticket::{WIP_FAILED, WIP_SAVED};

/// Appended by the conductor when a `workflow_edit` park's head did not reach
/// yardd's clone (parks.md section 3b, D-816-1): `{commit, branch, error}`. At
/// a `workflow_edit` park of the push step, `yardd` could not keep the held
/// head in its own clone as `refs/yard/parked/<branch>` (on a remote worker,
/// the head comes as a git bundle over the worker's connection). The park
/// stands, and its `seen` names `yard park bundle` instead. Like `park.moved`,
/// an annotation.
pub const PARKED_SAVE_FAILED: &str = "parked_save.failed";

pub use crate::values::ticket::BUILD_CLEARED;

/// A role's approval of a head for merge (`yard approve`): it is no act of
/// the ticket, so it leaves a park the last record.
pub const SECOND_REVIEW_APPROVED: &str = "second_review.approved";

pub use crate::values::ticket::is_wip;

/// What a record says of where a ticket's work was last saved.
struct SaveRecord<'a> {
    /// A review or verify saves nothing: what it left is discarded, not
    /// work (pipeline.md, D-640-1).
    reviewers: Vec<i64>,
    /// The last other job that ran.
    last_job: Option<i64>,
    /// An earlier move gave the saved work up and no job has ended since.
    given_up: bool,
    /// The newest record of where the work stands: a wip save's event, or a
    /// move that gave the unsaved work up and named its own start point (a
    /// stale save, or `none`). A save after a reviewer, in a record from
    /// before, is passed over.
    last_wip: Option<&'a EventRow>,
}

fn after_one_of(event: &EventRow, reviewers: &[i64]) -> bool {
    event.payload["after_job"]
        .as_i64()
        .is_some_and(|after| reviewers.contains(&after))
}

fn save_record<'a>(jobs: &[Job], events: &'a [EventRow]) -> SaveRecord<'a> {
    let reviewers: Vec<i64> = jobs
        .iter()
        .filter(|job| crate::values::runner::is_reviewer(job.kind))
        .map(|job| job.id.0)
        .collect();
    let last_job = jobs
        .iter()
        .filter(|job| job.state.is_some() && !job.never_started())
        .filter(|job| !reviewers.contains(&job.id.0))
        .map(|job| job.id.0)
        .max();
    // The old `wip.saved` stays void only for the jobs that had ended by the
    // move: a job that ended since was never given up, so it needs its own
    // save.
    let given_up = crate::values::admission_history::saved_given_up(events)
        && events
            .iter()
            .rev()
            .find(|event| event.name == crate::values::constants::PLACEMENT_MOVED)
            .and_then(|event| event.payload["after_job"].as_i64())
            .is_none_or(|after| last_job.is_some_and(|job| job <= after));
    let last_wip = events.iter().rev().find(|event| {
        (is_wip(&event.name) && !after_one_of(event, &reviewers))
            || (event.name == crate::values::constants::PLACEMENT_MOVED
                && event.payload["after_job"].is_i64()
                && event.payload["saved"] != "branch")
    });
    SaveRecord {
        reviewers,
        last_job,
        given_up,
        last_wip,
    }
}

/// The save `last_wip` records of the work `job` left, when it has one.
fn saved_after(last_wip: Option<&EventRow>, job: i64) -> Option<&str> {
    last_wip
        .filter(|event| event.payload["after_job"].as_i64() == Some(job))
        .and_then(|event| match event.name.as_str() {
            WIP_SAVED => event.payload["commit"].as_str(),
            WIP_FAILED => None,
            _ => event.payload["saved"].as_str(),
        })
}

/// The last line of a topic the migration opened for a park that was there
/// before parks had takers.
const BACKFILLED: &str = "parked before parks had takers";
/// The same line once the taker has been set from the config.
const ROUTED: &str = "parked before parks had takers; taker set from the config";

/// The events that stop a ticket and those that release it: all that
/// [`open_stop`], [`run_start`] and a park's count look at.
pub(super) const STOP_RECORDS: [&str; 4] = [
    "parked",
    crate::values::constants::SPEND_STOPPED,
    crate::values::constants::UNPARKED,
    "close.requested",
];

/// The index of `events`' last stop when nothing released it since. Any
/// other record after it (a tier change, an ack) leaves it open.
pub fn open_stop(events: &[EventRow]) -> Option<usize> {
    let stop = events
        .iter()
        .rposition(|event| stop_reason(&event.name, &event.payload).is_some())?;
    let released = events[stop + 1..]
        .iter()
        .any(|event| crate::values::constants::RELEASES.contains(&event.name.as_str()));
    (!released).then_some(stop)
}

/// Whether a record only annotates what the ticket last did: a move changes
/// who takes a park, a bundle (`park.bundled`) hands its commit to the
/// taker, a retraction (`decision.retracted`) withdraws an owner
/// answer, an edit (`ticket.edited`) changes the ticket's text, a mark
/// (`ticket.fixes_main`) says it fixes a red main, a red run filed or
/// noted on it (`main_fix.filed`, `main_fix.noted`) names its tests, a host mark
/// (`ticket.marked`) names where it runs, a placement move
/// (`placement.moved`) moves it there, a harness mark
/// (`ticket.not_harness`) names where it does not, a run mark
/// (`ticket.run_marked`) says roles work it by hand, an approval
/// (`second_review.approved`) says a role accepts a head, a wip save records
/// where a job's work is kept, a clear (`build.cleared`) deleted its
/// build output, check-machine accounting records rental usage without moving
/// the ticket, and a block (`ticket.blocked`), unblock
/// (`ticket.unblocked`), notes change (`ticket.notes`) or priority change
/// (`ticket.priority`) is a role's triage; none is the ticket doing
/// anything, so a park before one stays answerable (t-989). A `notice.sent`
/// records delivery on Activity, not a change in the ticket's work, so it is
/// an annotation too. Unblock and
/// notes write no record today; their names are here so one that does is
/// still looked past.
pub fn is_annotation(name: &str) -> bool {
    [
        PARK_MOVED,
        PARK_BUNDLED,
        super::DENIAL_CORRECTED,
        super::DECISION_RETRACTED,
        super::DECISION_USED,
        super::DECISION_ENDED,
        super::DECISION_CONFIRMED,
        super::TICKET_EDITED,
        super::TICKET_BODY_CHANGED,
        super::TICKET_FIXES_MAIN,
        super::MAIN_FIX_FILED,
        super::MAIN_FIX_NOTED,
        super::TICKET_MERGE_HOLD,
        super::TICKET_MARKED,
        "ticket.blocked",
        "ticket.unblocked",
        "ticket.notes",
        "ticket.priority",
        SECOND_REVIEW_APPROVED,
        crate::values::constants::PLACEMENT_MOVED,
        super::TICKET_NOT_HARNESS,
        super::TICKET_RUN_MARKED,
        super::TICKET_SUMMARY,
        WIP_SAVED,
        WIP_FAILED,
        PARKED_SAVE_FAILED,
        super::CHECK_MACHINE_RESERVED,
        super::CHECK_MACHINE_STARTED,
        super::CHECK_MACHINE_USAGE,
        BUILD_CLEARED,
        super::REVIEW_RECEIPT,
        super::REVIEW_RECEIPT_REFUSED,
        super::REVIEW_PASS_FENCED,
        super::REVIEW_ASKED_AGAIN,
        "findings.cause_set",
        "notice.sent",
        "pr.observed_closed",
        "pr.observed_open",
    ]
    .contains(&name)
}

/// The last record of a ticket that is not an annotation
/// ([`is_annotation`]: a move, a retraction, an edit, a block, a mark and
/// the like), so a check
/// that the last record is a given park
/// looks past them.
pub fn last_record(rows: &[EventRow]) -> Option<&EventRow> {
    rows.iter().rev().find(|row| !is_annotation(&row.name))
}

/// A ticket's open stop, from [`Store::kept_stop`].
pub struct KeptStop {
    /// The stop event.
    pub row: EventRow,
    /// Its `parked` reason, or `spend.stopped`.
    pub reason: String,
    /// The stop that began the run of stops with that reason, and its time.
    pub since_seq: i64,
    pub since: Timestamp,
}

/// A parked ticket as `yard status` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Park {
    pub ticket: TicketId,
    pub reason: String,
    pub taker: String,
    /// When the ticket parked.
    pub since: Timestamp,
    /// The park's notice: its thread's root for a park thread of old.
    pub topic: i64,
    /// The park alert's Cause (console-api.md, "A stop's notice"), from
    /// `Store::stop_cause`: the one the notice names.
    #[serde(skip)]
    pub cause: String,
}

/// Whether `name` is an event that parks a ticket: `parked`, or
/// `spend.stopped` (parks.md section 2). A park subject's `seq` is one.
pub fn is_stop_event(name: &str) -> bool {
    name == "parked" || name == crate::values::constants::SPEND_STOPPED
}

/// The role whose own stop the newest stop in `events` is: its `stopped_by`.
/// Such a stop starts no run of that role (`docs/design/parks.md`, section 2,
/// "A role's own stop"). None once a `park.moved` follows it: the move's
/// notice and its new taker are not the stop's.
fn standing_stopper(events: &[EventRow]) -> Option<&str> {
    let stop = events
        .iter()
        .rev()
        .find(|event| event.name == PARK_MOVED || is_stop_event(&event.name))?;
    stop.payload["stopped_by"].as_str()
}

/// The `by` of the newest `job.stopped` since the last `unparked` or
/// `park.moved`: a stop from before a move is over, so a park the conductor
/// repeats after it is no one's own stop.
fn last_job_stopper(events: &[EventRow]) -> Option<String> {
    events
        .iter()
        .rev()
        .take_while(|event| {
            event.name != crate::values::constants::UNPARKED && event.name != PARK_MOVED
        })
        .find(|event| event.name == "job.stopped")?
        .payload["by"]
        .as_str()
        .map(str::to_string)
}

/// The reason of a stop event: a `parked` event's `reason`, or the name
/// `spend.stopped`. None for any other event.
pub fn stop_reason(name: &str, payload: &Value) -> Option<String> {
    match name {
        "parked" => Some(payload["reason"].as_str().unwrap_or_default().to_string()),
        crate::values::constants::SPEND_STOPPED => Some(name.to_string()),
        _ => None,
    }
}

/// When the run of stops with `reason` that `last` ends began: the ticket
/// has been parked since then, and the same reason again is an update.
pub(super) fn run_since(events: &[EventRow], last: &EventRow, reason: &str) -> Timestamp {
    run_start(events, last, reason).at
}

/// The stop that began the run of stops with `reason` that `last` ends.
pub(super) fn run_start<'a>(
    events: &'a [EventRow],
    last: &'a EventRow,
    reason: &str,
) -> &'a EventRow {
    let mut since = last;
    for event in events.iter().rev().filter(|event| event.seq < last.seq) {
        match stop_reason(&event.name, &event.payload) {
            Some(earlier) if earlier == reason => since = event,
            None if matches!(
                event.name.as_str(),
                crate::values::constants::UNPARKED | "close.requested"
            ) =>
            {
                break;
            }
            Some(_) => break,
            None => {}
        }
    }
    since
}

/// The body of a `yard note` on `ticket`: the headline `A note for the
/// next job on <ticket>`, then the text. A `Read at` line among the text's
/// first two lines moves to the line under that headline, where
/// `check_major` looks for it (t-1117).
fn note_body(ticket: TicketId, text: &str) -> String {
    let headline = format!("A note for the next job on {ticket}");
    let text = text.trim();
    match super::major::read_at_line(text) {
        Some((at, read_at)) => {
            let rest: Vec<&str> = (text.lines().enumerate())
                .filter(|(index, _)| *index != at)
                .map(|(_, line)| line)
                .collect();
            let body = super::headed(&headline, rest.join("\n").trim());
            match body.split_once('\n') {
                Some((head, rest)) => format!("{head}\n{read_at}\n{rest}"),
                None => format!("{body}\n{read_at}"),
            }
        }
        None => super::headed(&headline, text),
    }
}

impl Store {
    /// The store with `routing` as who takes each park. A store opened
    /// without it knows no role. Panics when the store cannot be
    /// written: production opens through [`Store::try_with_routing`].
    ///
    /// A role that has a budget under `routing`, with activations on or off,
    /// has no posts that started nothing: those it had are forgotten, so
    /// removing the budget later does not bring them back (console-api.md,
    /// ticket 21).
    #[allow(clippy::expect_used)]
    pub fn with_routing(self, routing: ParkRouting) -> Store {
        self.try_with_routing(routing)
            .expect("the unstarted posts of a budgeted role are forgotten")
    }

    /// [`Store::with_routing`], failing when a budgeted role's entries
    /// cannot be forgotten (a lock held past the busy timeout while there are
    /// some): a swallowed failure would let them reappear when
    /// the budget is removed again. A role with no budget keeps its entries
    /// even while its `activations` are off: `unstarted` hides it at read
    /// time.
    pub fn try_with_routing(mut self, routing: ParkRouting) -> Result<Store, StoreError> {
        self.set_routing(routing)?;
        Ok(self)
    }

    /// Take `routing` as who takes each park, as [`Store::try_with_routing`]
    /// does, on a store already open: the dispatcher's, whose routing
    /// follows what `yard set` stored since it was opened.
    pub fn set_routing(&mut self, routing: ParkRouting) -> Result<(), StoreError> {
        self.sync_role_defaults(&routing)?;
        if self.routing == routing {
            return Ok(());
        }
        self.routing = routing;
        let budgeted = serde_json::to_string(&self.routing.budgeted).unwrap_or_default();
        // A read first: a store opened while another connection holds the
        // write lock still opens when there is nothing to forget.
        let any: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM unstarted_posts
                            WHERE role IN (SELECT value FROM json_each(?1)))",
            [&budgeted],
            |row| row.get(0),
        )?;
        if any {
            self.conn.execute(
                "DELETE FROM unstarted_posts
                 WHERE role IN (SELECT value FROM json_each(?1))",
                [&budgeted],
            )?;
        }
        Ok(())
    }

    /// Install already converted per-repo environment hints.
    pub fn with_hint_inputs(
        mut self,
        hints: std::collections::BTreeMap<
            String,
            Vec<crate::values::environment_hint::EnvironmentHint>,
        >,
    ) -> Store {
        self.hints = hints;
        self
    }

    /// The shape of `ticket` on its repo's pipeline for its kind; on the
    /// built-in one in a store opened with no config.
    pub fn shape(&self, ticket: &super::Ticket) -> crate::values::position::Shape {
        let shape = crate::values::position::Shape::from(ticket);
        let Some((loaded, settings)) = &self.pipelines else {
            return shape;
        };
        let setting = settings.get(&ticket.repo).and_then(Option::as_ref);
        shape.on(loaded.for_kind(setting, ticket.kind))
    }

    /// The kind and producing node of each job of `ticket` that is started
    /// and has not ended.
    pub fn started_jobs(
        &self,
        ticket: TicketId,
    ) -> Result<Vec<(JobKind, Option<String>)>, StoreError> {
        self.unfinished_jobs(ticket)?
            .into_iter()
            .filter(|job| job.handle.is_some())
            .map(|job| Ok((job.kind, self.job_producer(job.id)?)))
            .collect()
    }

    /// The running members of the `group` node `ticket` is at, as
    /// [`crate::values::position::members_at`] words them; `None` when it is at no
    /// group.
    pub fn members_at(&self, ticket: &super::Ticket) -> Result<Option<String>, StoreError> {
        let shape = self.shape(ticket);
        if !shape.pipeline.has_group() || !self.is_claimed(ticket.id)? {
            return Ok(None);
        }
        let facts = self.lenient(ticket.id)?.facts;
        Ok(
            match crate::values::position::place(shape, &facts, None).position {
                crate::values::position::Position::Run(step) => {
                    let running = self.started_jobs(ticket.id)?;
                    crate::values::position::members_at(shape, &facts, step, &running)
                }
                _ => None,
            },
        )
    }

    /// Install validated forms, pipeline choices and per-repo split limits.
    pub fn with_form_inputs(mut self, inputs: FormInputs) -> Store {
        self.forms = inputs.loaded.forms.clone();
        self.pipelines = Some((inputs.loaded, inputs.pipelines));
        self.split_lines = inputs.split_lines;
        self
    }

    /// The `max_round` the pipeline `ticket` runs gives now: `Some(None)`
    /// when it has none, `None` when this store holds no config to say.
    pub fn current_max_round(&self, ticket: TicketId) -> Option<Option<u32>> {
        let (loaded, settings) = self.pipelines.as_ref()?;
        let row = self.ticket(ticket).ok()?;
        let setting = settings.get(&row.repo).cloned().flatten();
        let pipeline = loaded.for_kind(setting.as_ref(), row.kind);
        Some(pipeline.rounds_limit().max_round)
    }

    /// `report` with the `environment_hints` of `repo` added. The one place a
    /// park written outside the conductor gets them.
    pub fn hinted(
        &self,
        repo: &str,
        report: crate::values::step::ParkReport,
    ) -> crate::values::step::ParkReport {
        report.with_hints(self.hints.get(repo).map_or(&[], Vec::as_slice))
    }

    /// Who takes a park with `reason` on `ticket`, as a park would be
    /// routed now.
    pub fn park_taker(&self, reason: &str, ticket: TicketId) -> Result<String, StoreError> {
        // A job's question goes to the role `[questions]` names for its
        // kind, then as any park (`docs/design/pipeline.md`, section 2).
        let asked = match reason {
            "question" => self.newest_question(ticket)?,
            _ => None,
        };
        let repo = self.ticket_repo(ticket)?;
        Ok(self.routing.taker(
            reason,
            self.filed_by(ticket)?.as_deref(),
            asked.as_ref().map(|asked| asked.text("kind")),
            repo.as_deref(),
        ))
    }

    /// The ticket's repo, when the ticket is in the store.
    pub(super) fn ticket_repo(&self, ticket: TicketId) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT repo FROM tickets WHERE id = ?1",
                [ticket.0],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Who a `stopped` park of `ticket` would go to if parked now: the
    /// addressee of its open `stopped` park, which a repeat keeps (see
    /// `before_append`), else the routed taker.
    pub fn stopped_taker(&self, ticket: TicketId) -> Result<String, StoreError> {
        if let Some(root) = self.open_park(ticket)? {
            let last = self.last_stop_reason(ticket)?;
            if last.as_deref() == Some("stopped") {
                return Ok(root.addressee.clone());
            }
        }
        self.park_taker("stopped", ticket)
    }

    /// The role whose own stop `ticket` is stopped by ([`standing_stopper`]).
    pub(super) fn own_stopper(&self, ticket: TicketId) -> Result<Option<String>, StoreError> {
        let names = [
            PARK_MOVED,
            "parked",
            crate::values::constants::SPEND_STOPPED,
        ];
        let events = self.newest_named(ticket, &names, i64::MAX)?;
        Ok(standing_stopper(&events).map(str::to_string))
    }

    /// The reason of the ticket's newest stop.
    fn last_stop_reason(&self, ticket: TicketId) -> Result<Option<String>, StoreError> {
        let names = ["parked", crate::values::constants::SPEND_STOPPED];
        let last = self.newest_named(ticket, &names, i64::MAX)?.pop();
        Ok(last.and_then(|stop| stop_reason(&stop.name, &stop.payload)))
    }

    /// The ticket's open stop, as kept beside its events: what
    /// [`open_stop`] and [`run_start`] give over its whole history, in one
    /// keyed read.
    pub fn kept_stop(&self, ticket: TicketId) -> Result<Option<KeptStop>, StoreError> {
        if self.stops_unkept {
            return self.stop_from_history(ticket);
        }
        let mut statement = self.conn.prepare_cached(
            "SELECT e.seq, e.name, e.payload, e.at, s.reason, s.since_seq, s.since_at
             FROM ticket_stops s JOIN events e ON e.seq = s.seq WHERE s.ticket = ?1",
        )?;
        let mut rows = statement.query([ticket.0])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let mut stop = KeptStop {
            row: EventRow {
                seq: row.get(0)?,
                ticket,
                name: row.get(1)?,
                payload: serde_json::from_str(
                    row.get_ref(2)?.as_str().map_err(rusqlite::Error::from)?,
                )?,
                at: Timestamp(row.get(3)?),
            },
            reason: row.get(4)?,
            since_seq: row.get(5)?,
            since: Timestamp(row.get(6)?),
        };
        if stop.reason == "denied"
            && let Some(correction) = self
                .events_named_between(ticket, &[super::DENIAL_CORRECTED], stop.row.seq, i64::MAX)?
                .into_iter()
                .rev()
                .find(|event| event.payload["park"].as_i64() == Some(stop.row.seq))
            && let Some(seen) = correction.payload["seen"].as_str()
        {
            stop.row.payload["seen"] = Value::String(seen.to_string());
            if let Some(twice) = correction.payload["refused_twice"].as_bool() {
                stop.row.payload["refused_twice"] = Value::Bool(twice);
            }
        }
        Ok(Some(stop))
    }

    /// [`Store::kept_stop`] of a store without `ticket_stops`: a copy made
    /// before the migration that added it, which is read as it stands.
    fn stop_from_history(&self, ticket: TicketId) -> Result<Option<KeptStop>, StoreError> {
        let mut events = self.events_named(ticket, &STOP_RECORDS)?;
        let Some(at) = open_stop(&events) else {
            return Ok(None);
        };
        let stop = &events[at];
        let reason = stop_reason(&stop.name, &stop.payload).unwrap_or_default();
        let start = run_start(&events, stop, &reason);
        let (since_seq, since) = (start.seq, start.at);
        let mut row = events.swap_remove(at);
        if reason == "denied"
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
        Ok(Some(KeptStop {
            row,
            reason,
            since_seq,
            since,
        }))
    }

    /// Whether the ticket's last stop has no release after it.
    fn stop_open(&self, ticket: TicketId) -> Result<bool, StoreError> {
        Ok(self.kept_stop(ticket)?.is_some())
    }

    /// The ticket's filer, when one was recorded.
    pub(super) fn filed_by(&self, ticket: TicketId) -> Result<Option<String>, StoreError> {
        Ok(self.conn.query_row(
            "SELECT filed_by FROM tickets WHERE id = ?1",
            [ticket.0],
            |row| row.get(0),
        )?)
    }

    /// Set the taker of each park the migration backfilled, from the roles'
    /// `parks` lists and grants, which the migration could not read. Done
    /// once per park: the topic's last line says so. First resolve the park
    /// topics no ticket is parked in ([`Store::resolve_stale_parks`]).
    pub(super) fn route_backfilled(&self) -> Result<(), StoreError> {
        self.resolve_stale_parks()?;
        // The maintained open-root list excludes settled backfills, including
        // ones resolved by the stale-park pass just above.
        let marked = format!(
            "SELECT {COLUMNS} FROM open_park_roots o
             CROSS JOIN posts r ON r.id = o.root
             WHERE r.kind = 'park' AND r.body LIKE '%{BACKFILLED}'
               AND NOT EXISTS (SELECT 1 FROM posts c
                               WHERE c.topic = r.id AND {CLOSES})"
        );
        let find = |conn: &rusqlite::Connection| -> Result<Vec<Post>, StoreError> {
            Ok(conn
                .prepare(&marked)?
                .query_map([], row_post)?
                .collect::<Result<_, _>>()?)
        };
        if find(&self.conn)?.is_empty() {
            return Ok(());
        }
        let tx = self.transaction()?;
        let roots = find(&self.conn)?;
        for root in roots {
            let Some(ticket) = root.ticket else { continue };
            let reason = self.last_stop_reason(ticket)?;
            let taker = match reason {
                Some(reason) => self.park_taker(&reason, ticket)?,
                None => root.addressee.clone(),
            };
            let body = format!(
                "{}{ROUTED}",
                &root.body[..root.body.len() - BACKFILLED.len()]
            );
            self.conn.execute(
                "UPDATE posts SET addressee = ?1, body = ?2 WHERE id = ?3",
                params![taker, body, root.id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The ticket's open park: its newest `park` post. A notice in no
    /// thread is open while the ticket is open and its last stop has no
    /// release after it;
    /// a park thread written before notices went in no thread is open while
    /// nothing has resolved it.
    pub fn open_park(&self, ticket: TicketId) -> Result<Option<Post>, StoreError> {
        let newest = self
            .conn
            .query_row(
                &format!(
                    "SELECT {COLUMNS} FROM posts r
                     WHERE r.kind = 'park' AND r.ticket = ?1
                     ORDER BY r.id DESC LIMIT 1"
                ),
                [ticket.0],
                row_post,
            )
            .optional()?;
        let Some(park) = newest else {
            return Ok(None);
        };
        let open = match self.is_root(&park)? {
            true => self.topic(park.id)?.open,
            false => {
                self.ticket(ticket)?.state == super::tickets::TicketState::Open
                    && self.stop_open(ticket)?
            }
        };
        Ok(open.then_some(park))
    }

    /// `yard note`: guidance for the ticket's next job, as a `ticket`
    /// decision post by `by`, so every later brief on the ticket carries it.
    /// It goes to the park's taker while the ticket is parked, and
    /// otherwise to `by` itself, so nobody is woken. `replaces` withdraws an
    /// earlier note, which later briefs then leave out.
    pub fn note(
        &self,
        ticket: TicketId,
        by: &str,
        text: &str,
        replaces: Option<i64>,
    ) -> Result<Post, StoreError> {
        self.ticket(ticket)?;
        let to = match self.open_park(ticket)? {
            Some(park) => park.addressee,
            None => by.to_string(),
        };
        let new = super::NewPost {
            sender: by.to_string(),
            addressee: Some(to),
            kind: super::PostKind::Decision,
            ticket: Some(ticket),
            reply_to: None,
            body: note_body(ticket, text),
        };
        let reach = super::NewReach {
            replaces,
            ..super::NewReach::default()
        };
        self.joined(|| {
            let post = self.new_post_with(&new, &[], (None, None), Some(&reach))?;
            self.conn.execute(
                "INSERT INTO ticket_note_sequences (post, after_seq)
                 SELECT ?1, COALESCE(MAX(seq), 0) FROM events WHERE ticket_id = ?2",
                params![post.id, ticket.0],
            )?;
            Ok(post)
        })
    }

    /// A park thread as `yardd` opened one before t-697: a `park` root from
    /// `yardd` to `taker` about `ticket`, recorded in `topic_roots`, with
    /// `taker` and `others` subscribed. For the tests of old park threads.
    #[cfg(any(test, feature = "test-support"))]
    pub fn old_park_thread(
        &self,
        ticket: TicketId,
        taker: &str,
        others: &[&str],
        body: &str,
    ) -> Result<i64, StoreError> {
        let at = self.now().0;
        let id: i64 = self.conn.query_row(
            "INSERT INTO posts (at, sender, addressee, kind, ticket, body)
             VALUES (?1, 'yardd', ?2, 'park', ?3, ?4) RETURNING id",
            params![at, taker, ticket.0, body],
            |row| row.get(0),
        )?;
        self.conn
            .execute("INSERT INTO topic_roots (root) VALUES (?1)", [id])?;
        for name in std::iter::once(&taker).chain(others) {
            self.conn.execute(
                "INSERT INTO subscriptions (topic, name, since) VALUES (?1, ?2, ?3)",
                params![id, name, at],
            )?;
        }
        Ok(id)
    }

    /// Make the ticket's newest park notice a thread of old, as `yardd`
    /// wrote a park's root before t-697: in `topic_roots`, its taker
    /// subscribed. For the tests of old park threads whose job's subject is
    /// the park. The root's id.
    #[cfg(any(test, feature = "test-support"))]
    pub fn old_park_root(&self, ticket: TicketId) -> Result<i64, StoreError> {
        let (id, taker, at): (i64, String, i64) = self.conn.query_row(
            "SELECT id, addressee, at FROM posts WHERE kind = 'park' AND ticket = ?1
             ORDER BY id DESC LIMIT 1",
            [ticket.0],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        self.conn
            .execute("INSERT INTO topic_roots (root) VALUES (?1)", [id])?;
        self.conn.execute(
            "INSERT INTO subscriptions (topic, name, since) VALUES (?1, ?2, ?3)",
            params![id, taker, at],
        )?;
        Ok(id)
    }

    /// Resolve every open park thread of the ticket with `text`, when its
    /// parks are ones written before a park's notice went in no thread (an
    /// old store can hold more than one). A notice in no thread ends with
    /// the stop: the event releasing it is the record.
    pub(super) fn close_park(&self, ticket: TicketId, text: &str) -> Result<(), StoreError> {
        loop {
            let root = self
                .conn
                .query_row(
                    &format!(
                        "SELECT {COLUMNS} FROM posts r
                         WHERE r.kind = 'park' AND r.ticket = ?1
                           AND r.id IN (SELECT root FROM topic_roots)
                           AND NOT EXISTS (SELECT 1 FROM posts c
                                           WHERE c.topic = r.id AND {CLOSES})
                         ORDER BY r.id DESC LIMIT 1"
                    ),
                    [ticket.0],
                    row_post,
                )
                .optional()?;
            let Some(root) = root else { return Ok(()) };
            self.resolve_topic(root.id, YARDD, Some(text))?;
        }
    }

    /// Resolve `park` with `text` when it is a thread.
    fn resolve_park_thread(&self, park: Option<Post>, text: &str) -> Result<(), StoreError> {
        if let Some(root) = park
            && self.is_root(&root)?
        {
            self.resolve_topic(root.id, YARDD, Some(text))?;
        }
        Ok(())
    }

    /// Resolve the park topics no ticket is parked in: every open one of a
    /// closed ticket; of an open ticket every open one but the newest topic
    /// (a newer topic supersedes an older one, resolved or not); and the
    /// newest too when the ticket's last stop was released after it, as an
    /// unpark before this repair left it. Run when the store opens, by
    /// `route_backfilled`; it finds nothing once a store is clean.
    /// `open_park_roots` holds the few threads that may be open, so a clean
    /// store's open reads no park of the board's.
    pub(super) fn resolve_stale_parks(&self) -> Result<(), StoreError> {
        // `EXISTS`, not `IN`: SQLite walks an `IN` list first, which is
        // every thread there is.
        let open = format!(
            "SELECT r.id, r.ticket, t.state,
                    r.id = (SELECT MAX(n.id) FROM posts n
                            WHERE n.kind = 'park' AND n.ticket = r.ticket)
             FROM open_park_roots o
             CROSS JOIN posts r ON r.id = o.root
             JOIN tickets t ON t.id = r.ticket
             WHERE r.kind = 'park'
               AND EXISTS (SELECT 1 FROM topic_roots k WHERE k.root = r.id)
               AND NOT EXISTS (SELECT 1 FROM posts c
                               WHERE c.topic = r.id AND {CLOSES})
             ORDER BY r.id"
        );
        let find = |conn: &rusqlite::Connection| -> Result<Vec<_>, StoreError> {
            Ok(conn
                .prepare(&open)?
                .query_map([], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })?
                .collect::<Result<Vec<(i64, i64, String, bool)>, _>>()?)
        };
        let mut stale = Vec::new();
        let mut released: std::collections::HashMap<i64, bool> = Default::default();
        for (root, ticket, state, newest) in find(&self.conn)? {
            let text = match (state.as_str(), newest) {
                ("closed", _) => "closed: the ticket closed",
                (_, false) => "closed: the ticket parked again",
                (_, true) => {
                    let gone = match released.get(&ticket) {
                        Some(gone) => *gone,
                        None => {
                            let id = TicketId(ticket);
                            let gone = !self.stop_open(id)? && self.last_stop_reason(id)?.is_some();
                            released.insert(ticket, gone);
                            gone
                        }
                    };
                    if !gone {
                        continue;
                    }
                    "closed: unparked"
                }
            };
            stale.push((root, text));
        }
        if stale.is_empty() {
            return Ok(());
        }
        let tx = self.transaction()?;
        for (root, text) in stale {
            self.resolve_topic(root, YARDD, Some(text))?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Called by the append before it writes `name`: for a stop event, set
    /// `for` in `payload`. Returns what to do once the event is written.
    pub(super) fn before_append(
        &self,
        ticket: TicketId,
        name: &str,
        payload: &mut Value,
    ) -> Result<AfterAppend, StoreError> {
        if matches!(name, crate::values::constants::UNPARKED | "close.requested") {
            let by = payload["by"].as_str().unwrap_or_default();
            let text = match (name, by) {
                ("close.requested", "") => "closed: close requested".to_string(),
                ("close.requested", by) => format!("closed: close requested by {by}"),
                (_, "") => "unparked".to_string(),
                (_, by) => format!("unparked by {by}"),
            };
            return Ok(AfterAppend::Close(text));
        }
        let Some(reason) = stop_reason(name, payload) else {
            return Ok(AfterAppend::Nothing);
        };
        let open = self.open_park(ticket)?;
        let mut names = STOP_RECORDS.to_vec();
        match reason.as_str() {
            "denied" => names.extend(super::overrides::JOB_STARTS),
            "stopped" => names.extend(["job.stopped", PARK_MOVED]),
            _ => {}
        }
        let events = self.events_named(ticket, &names)?;
        // The same command refused again right after an override's retry
        // (identities.md ticket 18): the one retry is spent.
        if name == "parked" && reason == "denied" {
            let seen = payload["seen"].as_str().unwrap_or_default();
            if super::overrides::refused_twice(&events, seen)
                && let Value::Object(map) = payload
            {
                map.insert("refused_twice".to_string(), Value::Bool(true));
            }
        }
        let last = events
            .iter()
            .rev()
            .find_map(|event| Some((stop_reason(&event.name, &event.payload)?, event)));
        let kept = match (&open, last) {
            (Some(park), Some((last_reason, _))) if last_reason == reason => Some(park.clone()),
            _ => None,
        };
        // Who stopped it: `park_stopped` names them; the conductor's park
        // for a stopped job takes its `job.stopped`.
        if name == "parked"
            && reason == "stopped"
            && payload["stopped_by"].is_null()
            && let Some(by) = last_job_stopper(&events)
            && let Value::Object(map) = payload
        {
            map.insert("stopped_by".to_string(), Value::String(by));
        }
        // A park its writer addressed (a close that could not save the
        // work parks for the closer) keeps that taker.
        let named = payload["for"].as_str().map(str::to_string);
        let taker = match (&kept, named) {
            (Some(park), _) => park.addressee.clone(),
            (None, Some(named)) => named,
            (None, None) => self.park_taker(&reason, ticket)?,
        };
        if let Some(reason) = self.removed_role(&taker)? {
            return Err(StoreError::Refused { ticket, reason });
        }
        if let Value::Object(map) = payload {
            map.insert("for".to_string(), Value::String(taker.clone()));
        }
        let count = 1 + events
            .iter()
            .filter(|event| stop_reason(&event.name, &event.payload).as_deref() == Some(&reason))
            .count();
        Ok(match kept {
            Some(_) => AfterAppend::Keep,
            None => AfterAppend::Open {
                close: open.map(Box::new),
                reason,
                taker,
                count,
            },
        })
    }

    /// The second half of [`Store::before_append`], with the event written.
    pub(super) fn after_append(
        &self,
        row: &EventRow,
        after: AfterAppend,
    ) -> Result<(), StoreError> {
        // A parked ticket waits on no limit: its stretch ends with the park
        // (worker.md section 6b).
        if stop_reason(&row.name, &row.payload).is_some() {
            self.end_open_wait(row.ticket)?;
        }
        match after {
            AfterAppend::Nothing => {
                // A new head ends the failing-check card of the old one.
                let head = match row.name.as_str() {
                    "push.done" | "head.adopted" => row.payload["commit"].as_str(),
                    _ => None,
                };
                if let Some(head) = head {
                    self.close_red_checks(
                        row.ticket,
                        Some(head),
                        "A new commit was pushed: the failing check was on the one before",
                    )?;
                }
            }
            AfterAppend::Close(text) => {
                self.close_park(row.ticket, &text)?;
                self.close_red_checks(row.ticket, None, "The stop on the failing check ended")?;
            }
            // Keep the original notice and its taker, but make a repeated
            // reason visible there as well as on the ticket's Activity.
            AfterAppend::Keep => {
                if row.name == "parked"
                    && let Some(reason) = row.payload["reason"].as_str()
                    && self.previous_park_matches(row, reason)?
                    && let Some(post) = self.open_park(row.ticket)?
                {
                    let line = format!("The previous park had the same reason: {reason}.");
                    let old = post.detail.as_deref().unwrap_or_default();
                    if !old.contains(&line) {
                        let detail = format!("{line}\n\n{old}");
                        let detail = super::cards::fit_detail(&post.body, &detail, None);
                        let detail = self.keeping_hosts_of(YARDD, || self.redacted(&detail))?;
                        self.conn.execute(
                            "UPDATE posts SET detail = ?2 WHERE id = ?1",
                            params![post.id, detail],
                        )?;
                    }
                }
            }
            AfterAppend::Open {
                close,
                reason,
                taker,
                count,
            } => {
                let text = format!("closed: the ticket parked again with {reason}");
                self.resolve_park_thread(close.map(|post| *post), &text)?;
                if reason != "ci_failed" {
                    self.close_red_checks(
                        row.ticket,
                        None,
                        "The stop on the failing check ended: the ticket stopped for another reason",
                    )?;
                }
                let detail = self.park_body(row, &reason, count)?;
                let card = self.park_card(row, &reason, &taker, None, detail)?;
                let post = self.yardd_post(
                    Some(row.ticket),
                    &taker,
                    PostKind::Park,
                    None,
                    (&card.body(), card.parked_detail()),
                    &card.first,
                )?;
                self.record_park_alert(post.id, row)?;
            }
        }
        Ok(())
    }

    /// Write a post from `yardd` with its headline, its text and its
    /// detail: a notice to `to` in no thread when `topic` is none, or a
    /// reply in a park thread of old.
    fn yardd_post(
        &self,
        ticket: Option<TicketId>,
        to: &str,
        kind: PostKind,
        topic: Option<i64>,
        (body, detail): (&str, Option<String>),
        headline: &str,
    ) -> Result<Post, StoreError> {
        // `body` and `detail` together keep the post size limit.
        let detail = detail.map(|detail| super::cards::fit_detail(body, &detail, None));
        let post = self.insert_unrooted(Post {
            id: 0,
            at: self.now(),
            sender: YARDD.to_string(),
            addressee: to.to_string(),
            kind,
            ticket,
            reply_to: topic,
            body: super::headed(
                &self.keeping_hosts_of(YARDD, || self.redacted(headline))?,
                body,
            ),
            topic,
            tags: Vec::new(),
            fyi: Vec::new(),
            decision: None,
            detail,
            card: None,
            card_text: None,
            card_answer: None,
            turn: false,
            revision: 1,
            edited: false,
        })?;
        self.fire_on_post(&post)?;
        Ok(post)
    }

    /// The notice of the stop `row` to `taker` ("A stop's notice"), with
    /// `detail` under "Show the detail".
    fn park_card(
        &self,
        row: &EventRow,
        reason: &str,
        taker: &str,
        moved: Option<&super::cards::Moved>,
        detail: String,
    ) -> Result<super::cards::Card, StoreError> {
        // A notice to the owner calls a role by its name; a role reads ids.
        let labels = match taker == super::OWNER {
            true => self.labels()?,
            false => Default::default(),
        };
        let stop = self.stop_notice(row, reason, &labels)?;
        // A park a bare continue cannot end offers what can (t-618).
        let controls = match taker == super::OWNER {
            true => self.park_offer(row.ticket)?.owner_controls(),
            false => None,
        };
        let now = self.now();
        Ok(super::cards::park_card(
            &stop, taker, moved, controls, now, detail, &labels,
        ))
    }

    /// Whether the immediately preceding parked event had this reason, even
    /// if the ticket was released between the two parks.
    fn previous_park_matches(&self, row: &EventRow, reason: &str) -> Result<bool, StoreError> {
        Ok(row.name == "parked"
            && self
                .newest_named(row.ticket, &["parked"], row.seq)?
                .last()
                .is_some_and(|previous| previous.payload["reason"].as_str() == Some(reason)))
    }

    /// The detail of a park topic: the ticket and its title, the reason, the
    /// step, `seen`, the logs, how often it parked with this reason, and
    /// the commands that end it.
    fn park_body(&self, row: &EventRow, reason: &str, count: usize) -> Result<String, StoreError> {
        let ticket = self.ticket(row.ticket)?;
        let id = row.ticket;
        let mut body = format!("{id} {}\nreason: {reason}", ticket.title);
        if self.previous_park_matches(row, reason)? {
            body = format!("The previous park had the same reason: {reason}.\n\n{body}");
        }
        if let Some(step) = row.payload["step"].as_str() {
            body += &format!("\nstep: {step}");
        }
        match row.payload["seen"].as_str() {
            Some(seen) => body += &format!("\nseen: {seen}"),
            None if row.name != "parked" => body += &format!("\nseen: {}", row.payload),
            None => {}
        }
        let logs: Vec<&str> = row.payload["logs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        if !logs.is_empty() {
            body += &format!("\nlogs: {}", logs.join(", "));
        }
        body += &format!("\nparked with {reason}: {count} time(s)");
        body += &format!(
            "\nends with: yard unpark {id}, yard answer {id}, yard settle {id}, yard ticket close {id}"
        );
        Ok(body)
    }

    /// Whether the last job that left work in `ticket`'s worktree has no
    /// save of it on record: its save failed or never ran. A ticket with no
    /// such job, or whose move gave the work up, has none unsaved.
    pub fn unsaved_work(&self, ticket: TicketId) -> Result<bool, StoreError> {
        let names = [
            crate::values::constants::PLACEMENT_MOVED,
            WIP_SAVED,
            WIP_FAILED,
        ];
        let events = self.events_named(ticket, &names)?;
        let record = save_record(&self.jobs(ticket)?, &events);
        Ok(match record.last_job {
            Some(job) if !record.given_up => saved_after(record.last_wip, job).is_none(),
            _ => false,
        })
    }

    /// Whether `ticket` is parked: its last stop has no release after it, and
    /// its park topic is open. A `tier.set` or `park.moved` after the park
    /// leaves it parked. The check `yard park move` makes.
    pub fn parked(&self, ticket: TicketId) -> Result<bool, StoreError> {
        self.ticket(ticket)?;
        Ok(self.stop_open(ticket)? && self.open_park(ticket)?.is_some())
    }

    /// Every parked ticket: one per open ticket whose newest `park` post
    /// is open and whose last stop has no release after it, with the reason
    /// and time of the ticket's last park and the park's addressee as
    /// taker. A closed ticket is parked no more, nor is one whose newest
    /// park is resolved, whatever an older thread an old store left open.
    pub fn parks(&self) -> Result<Vec<Park>, StoreError> {
        let tickets: Vec<i64> = self
            .conn
            .prepare(
                "SELECT t.id FROM ticket_stops s JOIN tickets t ON t.id = s.ticket
                 WHERE t.state <> 'closed' AND EXISTS
                   (SELECT 1 FROM posts p WHERE p.kind = 'park' AND p.ticket = t.id)
                 ORDER BY t.id",
            )?
            .query_map(params![], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut roots = Vec::new();
        for ticket in tickets {
            roots.extend(self.open_park(TicketId(ticket))?);
        }
        self.parks_of(roots)
    }

    /// The park whose topic is `topic`, if that park is still open: one
    /// keyed read, not a scan of every park.
    pub fn park_at(&self, topic: i64) -> Result<Option<Park>, StoreError> {
        let post = match self.post(topic) {
            Ok(post) => post,
            Err(StoreError::NoPost(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        if post.kind != PostKind::Park {
            return Ok(None);
        }
        let Some(ticket) = post.ticket else {
            return Ok(None);
        };
        let open = self.open_park(ticket)?.filter(|root| root.id == topic);
        Ok(self.parks_of(open.into_iter().collect())?.pop())
    }

    /// The parks of the open park posts `roots`.
    fn parks_of(&self, roots: Vec<Post>) -> Result<Vec<Park>, StoreError> {
        let mut parks = Vec::new();
        for root in roots {
            let Some(ticket) = root.ticket else { continue };
            let Some(stop) = self.kept_stop(ticket)? else {
                continue;
            };
            let cause = self.stop_cause(&stop.row, &stop.reason)?;
            parks.push(Park {
                ticket,
                reason: stop.reason,
                taker: root.addressee,
                since: stop.since,
                topic: root.id,
                cause,
            });
        }
        Ok(parks)
    }
}

/// What the append does once its event is written.
pub(super) enum AfterAppend {
    Nothing,
    /// End the open park, resolving its thread if it has one, with this text.
    Close(String),
    /// The same reason parked again while its park is open: nothing more.
    Keep,
    /// Resolve `close` when it is a park thread of old, and send a notice
    /// of the stop to `taker` in no thread.
    Open {
        close: Option<Box<Post>>,
        reason: String,
        taker: String,
        count: usize,
    },
}

/// The headline of a park topic, by the park's reason (console-api.md,
/// Headlines).
pub fn park_headline(reason: &str) -> &'static str {
    match reason {
        "questions" | "spec_gap" | "surveyor" => "The builder has questions before it can go on",
        "question" => "A job asks a question before it can go on",
        "no_ci_job" => "No check proves this change, so it needs a ruling",
        "pr_closed" => "The pull request was closed without merging",
        "nothing_built" => "The builder made no change",
        "job_failed" => "The build job failed",
        "finding_stuck" => "A review finding is still open after two fixes",
        "ci_failed" => "The checks failed and the fix did not hold",
        "merge_conflict" => "The change conflicts with main",
        "merge_refused" => "GitHub refused the merge",
        "head_moved" => "Someone else pushed to this branch",
        "round_limit" | "no_progress" => "Stopped after too many rounds without progress",
        "spend.stopped" => "Stopped at the spending limit",
        "stopped" => "Stopped by hand",
        "ci_missing" => "The checks did not start",
        "environment" => "The machine or a tool failed, not the change",
        "denied" => "A permission guard refused a command the job needed",
        "pass_failed" => "Yard itself failed three times on this",
        "host_lost" => "A host failed, not the change",
        "ready_failed" => "GitHub would not mark the draft pull request ready",
        "host_fit" => "Its host can run no model entry of the next step",
        "no_issue" => "The repo's PR title or commit format needs an issue this ticket lacks",
        "workflow_edit" => "The change edits a workflow file",
        "merge_workflow" => "Merge this PR by hand: it changes a workflow file",
        "imported" => "Imported: say what this ticket waits on, or unpark it",
        "pipeline_changed" => "Its pipeline changed under it: place it at a node",
        "evicted" => "Its lane went to the fix of a red main; yardd gives it back",
        "too_big" => "The change is too big: split it, or rule that it stays whole",
        "plan_review" => "Its plan waits on your review: accept, rule, split or replan",
        _ => "Work stopped and needs a decision",
    }
}

#[cfg(test)]
mod old_thread_tests;
#[cfg(test)]
mod tests;
