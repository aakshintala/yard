//! Who takes a park (`docs/design/parks.md`, section 2). The store call that
//! appends `parked` or `spend.stopped` names the taker in the event's `for`
//! and opens a `park` topic from `yardd` to it, in the same transaction;
//! `unparked`, `close.requested` and `park.moved` close the topic.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde_json::Value;

use super::commitments::YARDD;
use super::posts::{COLUMNS, row_post};
use super::{EventRow, Post, PostKind, Store, StoreError};
use crate::types::{TicketId, Timestamp};

/// The event a role appends to hand a park to another taker.
pub const PARK_MOVED: &str = "park.moved";

/// The event `yard park bundle` appends: `commit` (the commit the bundle
/// holds), `ref` (where the taker pushes it) and `by` (the caller).
pub const PARK_BUNDLED: &str = "park.bundled";

/// The events the conductor appends after each job's wip save
/// (parks.md section 3): `{commit, after_job}` or `{error, after_job}`.
pub const WIP_SAVED: &str = "wip.saved";
pub const WIP_FAILED: &str = "wip.failed";

/// Appended by `yardd` when it deleted a worktree's build output
/// (repos.md section 3): `{bytes, why}`.
pub const BUILD_CLEARED: &str = "build.cleared";

/// Whether the record shows the ticket's branch pushed: a push step's
/// success, or a head pushed by hand that a role adopted.
fn pushed(events: &[EventRow]) -> bool {
    events
        .iter()
        .any(|event| event.name == "push.done" || event.name == "head.adopted")
}

/// A role's approval of a head for merge (`yard approve`): it is no act of
/// the ticket, so it leaves a park the last record.
pub const SECOND_REVIEW_APPROVED: &str = "second_review.approved";

/// Whether `name` is a wip save's event.
pub fn is_wip(name: &str) -> bool {
    name == WIP_SAVED || name == WIP_FAILED
}

/// The last line of a topic the migration opened for a park that was there
/// before parks had takers.
const BACKFILLED: &str = "parked before parks had takers";
/// The same line once the taker has been set from the config.
const ROUTED: &str = "parked before parks had takers; taker set from the config";

/// How often parks with `reason` were moved from `from` to `to`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParkMoves {
    pub reason: String,
    pub from: String,
    pub to: String,
    pub moves: u32,
}

/// The index of `events`' last stop when nothing released it since. Any
/// other record after it (a tier change, an ack) leaves it open.
pub fn open_stop(events: &[EventRow]) -> Option<usize> {
    let stop = events
        .iter()
        .rposition(|event| stop_reason(&event.name, &event.payload).is_some())?;
    let released = events[stop + 1..]
        .iter()
        .any(|event| crate::dispatcher::RELEASES.contains(&event.name.as_str()));
    (!released).then_some(stop)
}

/// Whether a record only annotates what the ticket last did: a move changes
/// who takes a park, a bundle (`park.bundled`) hands its commit to the
/// taker, a retraction (`decision.retracted`) withdraws an owner
/// answer, an edit (`ticket.edited`) changes the ticket's text, a mark
/// (`ticket.fixes_main`) says it fixes a red main, a host mark
/// (`ticket.marked`) names where it runs, a placement move
/// (`placement.moved`) moves it there, a harness mark
/// (`ticket.not_harness`) names where it does not, a run mark
/// (`ticket.run_marked`) says roles work it by hand, an approval
/// (`second_review.approved`) says a role accepts a head, a wip save records
/// where a job's work is kept, and a clear (`build.cleared`) deleted its
/// build output; none is the ticket doing anything.
pub fn is_annotation(name: &str) -> bool {
    [
        PARK_MOVED,
        PARK_BUNDLED,
        super::DECISION_RETRACTED,
        super::DECISION_USED,
        super::DECISION_ENDED,
        super::DECISION_CONFIRMED,
        super::TICKET_EDITED,
        super::TICKET_BODY_CHANGED,
        super::TICKET_FIXES_MAIN,
        super::TICKET_MERGE_HOLD,
        super::TICKET_MARKED,
        SECOND_REVIEW_APPROVED,
        crate::dispatcher::PLACEMENT_MOVED,
        super::TICKET_NOT_HARNESS,
        super::TICKET_RUN_MARKED,
        WIP_SAVED,
        WIP_FAILED,
        BUILD_CLEARED,
        super::REVIEW_RECEIPT,
        super::REVIEW_RECEIPT_REFUSED,
        super::REVIEW_PASS_FENCED,
        super::REVIEW_ASKED_AGAIN,
    ]
    .contains(&name)
}

/// The last record of a ticket that is not `park.moved`,
/// `decision.retracted`, `ticket.edited`, `ticket.fixes_main` or
/// `ticket.marked`, so a check
/// that the last record is a given park
/// looks past them.
pub fn last_record(rows: &[EventRow]) -> Option<&EventRow> {
    rows.iter().rev().find(|row| !is_annotation(&row.name))
}

/// What the default table needs from config: the roles in config order, the
/// reasons a role's `parks` list moves to it, and the holders of the
/// `workflows` grant in config order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParkRouting {
    pub roles: Vec<String>,
    pub parks: BTreeMap<String, String>,
    pub workflows: Vec<String>,
    /// The role `[tickets] unknown_filer` names: it takes the missing-part
    /// note of a ticket whose filer is not a configured role
    /// (`docs/design/descriptions.md`, section 3).
    pub unknown_filer: String,
    /// The role that reads the owner's reply to a post from `yardd` when no
    /// role takes the ticket's open park: `[console] yardd_replies_to`, and
    /// when that is not set `unknown_filer` (console-api.md Amendment 14).
    pub yardd_replies_to: Option<String>,
    /// `[alerts]`: the role each alert a role acts on goes to, and when the
    /// owner gets it instead (console-api.md Amendment 15).
    pub alerts: crate::config::Alerts,
    /// `[console] workflow_diff_max_lines`: the lines of a workflow file's
    /// diff a permissions question draws first.
    pub workflow_diff_max_lines: usize,
    /// Roles with `activations` on and no `max_tokens_per_day`: a role's
    /// tag of one is refused (console-api.md, "Changes to the board"), and
    /// a role's post to one starts no activation (console-api.md, ticket 21).
    pub unbudgeted: Vec<String>,
    /// Roles with a `max_tokens_per_day`, whether or not `activations` is on.
    /// Their unstarted posts are forgotten when the store opens.
    pub budgeted: Vec<String>,
    /// Roles `yardd` starts activations for: a `[roles.<name>]` table with
    /// `activations` on. A role with no table is a long session.
    pub starting: Vec<String>,
    /// `[console] triage`: the role that places threads and opens streams
    /// beside the owner (console-api.md, "Pieces of work and streams").
    pub triage: String,
    /// Each repo's `[repos.<name>.import] triage`: it takes a `spec_gap`
    /// park on a ticket of that repo no role filed (parks.md section 2).
    pub repo_triage: BTreeMap<String, String>,
    /// The roles with `activations` on, a charter and a model, and what the
    /// store needs of each (`docs/design/roles.md`, sections 3 and 5).
    pub activating: BTreeMap<String, super::Activating>,
    /// Each configured role's `attach_stale_secs` (section 8).
    pub attach_stale_secs: BTreeMap<String, u64>,
    /// Each role's charter file, as `[roles.<name>] charter` resolves it: a
    /// decision whose body is a diff of one is a charter edit (section 2b).
    pub charters: BTreeMap<String, std::path::PathBuf>,
    /// `[roles] standup_chair` and `standup_wait_minutes` (roles.md
    /// section 4).
    pub standup: crate::config::Standup,
}

impl Default for ParkRouting {
    /// A config with no `[roles]` table.
    fn default() -> ParkRouting {
        ParkRouting {
            roles: crate::config::DEFAULT_ROLES.map(String::from).to_vec(),
            parks: BTreeMap::new(),
            workflows: vec!["switchyard".to_string()],
            unknown_filer: "surveyor".to_string(),
            yardd_replies_to: None,
            alerts: crate::config::Alerts::default(),
            workflow_diff_max_lines: crate::config::DEFAULT_WORKFLOW_DIFF_MAX_LINES,
            unbudgeted: Vec::new(),
            budgeted: Vec::new(),
            starting: Vec::new(),
            triage: crate::config::DEFAULT_TRIAGE.to_string(),
            repo_triage: BTreeMap::new(),
            activating: BTreeMap::new(),
            attach_stale_secs: BTreeMap::new(),
            charters: BTreeMap::new(),
            standup: crate::config::Standup::default(),
        }
    }
}

impl ParkRouting {
    /// The taker of a park with `reason` on a ticket `filed_by` filed: the
    /// role whose `parks` list holds the reason, else section 2's table. A
    /// `host_fit` park is `[alerts] host`'s whatever a `parks` list holds
    /// (models.md M6), as its alert is.
    pub fn taker(&self, reason: &str, filed_by: Option<&str>) -> String {
        self.taker_in(reason, filed_by, None)
    }

    /// As `taker`, for a ticket of `repo`: a `spec_gap` park no role's
    /// filing claims goes to the repo's `import.triage` role when that is a
    /// configured role, else surveyor (parks.md section 2, yard#1244).
    pub fn taker_in(&self, reason: &str, filed_by: Option<&str>, repo: Option<&str>) -> String {
        // A `spec_gap` park goes to the filer whatever a `parks` list holds
        // (review-rounds.md, section 1d): the filer is the role that can rule.
        // A stop by hand follows a `parks` list like any other reason, and
        // the stop's report goes to the same role (identities.md ticket 17).
        if !matches!(reason, "spec_gap" | "host_fit")
            && let Some(role) = self.parks.get(reason)
        {
            return role.clone();
        }
        let taker = match reason {
            "questions" => filed_by
                .filter(|filer| self.is_role(filer))
                .unwrap_or("surveyor"),
            "spec_gap" => filed_by
                .filter(|filer| self.is_role(filer))
                .or_else(|| {
                    repo.and_then(|repo| self.repo_triage.get(repo))
                        .map(String::as_str)
                        .filter(|triage| self.is_role(triage))
                })
                .unwrap_or("surveyor"),
            "surveyor" | "no_ci_job" | "cause_not_found" | "pr_closed" | "nothing_built" => {
                "surveyor"
            }
            "ci_missing" | "environment" | "denied" | "pass_failed" | "host_lost"
            | "ready_failed" => "switchyard",
            // models.md M6: the host's harness refusals are the host
            // role's to cure.
            "host_fit" => self.alerts.host.as_str(),
            "workflow_edit" => self.workflows.first().map_or(super::OWNER, String::as_str),
            // job_failed, finding_stuck, ci_failed, merge_conflict,
            // merge_refused, head_moved, round_limit, no_progress,
            // spend.stopped, stopped, pipeline_changed (pipeline.md), and a
            // reason this build does not know:
            // the lane cannot go on.
            _ => "flywheel",
        };
        taker.to_string()
    }

    fn is_role(&self, name: &str) -> bool {
        self.roles.iter().any(|role| role == name)
    }
}

/// A parked ticket as `yard status` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Park {
    pub ticket: TicketId,
    pub reason: String,
    pub taker: String,
    /// When the ticket parked.
    pub since: Timestamp,
    /// The park's open topic.
    pub topic: i64,
    /// The park alert's Cause (console-api.md, "A stop's notice"): see
    /// `park_cause`.
    #[serde(skip)]
    pub cause: String,
}

/// Whether `name` is an event that parks a ticket: `parked`, or
/// `spend.stopped` (parks.md section 2). A park subject's `seq` is one.
pub fn is_stop_event(name: &str) -> bool {
    name == "parked" || name == crate::dispatcher::SPEND_STOPPED
}

/// The reason of a stop event: a `parked` event's `reason`, or the name
/// `spend.stopped`. None for any other event.
pub(super) fn stop_reason(name: &str, payload: &Value) -> Option<String> {
    match name {
        "parked" => Some(payload["reason"].as_str().unwrap_or_default().to_string()),
        crate::dispatcher::SPEND_STOPPED => Some(name.to_string()),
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
                crate::dispatcher::UNPARKED | "close.requested"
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

impl Store {
    /// The store with `routing` as who takes each park. A store opened
    /// without it uses the default roles. Panics when the store cannot be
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

    /// The store with each repo's `environment_hints` from `config`.
    pub fn with_environment_hints(mut self, config: &crate::config::Config) -> Store {
        self.hints = config
            .repos
            .iter()
            .map(|(name, repo)| (name.clone(), repo.environment_hints.clone()))
            .collect();
        self
    }

    /// The store with the `[forms.<name>]` of `config`.
    pub fn with_forms(mut self, config: &crate::config::Config) -> Store {
        self.forms = config.pipelines.forms.clone();
        self
    }

    /// `report` with the `environment_hints` of `repo` added. The one place a
    /// park written outside the conductor gets them.
    pub fn hinted(
        &self,
        repo: &str,
        report: crate::conductor::ParkReport,
    ) -> crate::conductor::ParkReport {
        report.with_hints(self.hints.get(repo).map_or(&[], Vec::as_slice))
    }

    /// Who takes a park with `reason` on `ticket`, as a park would be
    /// routed now.
    pub fn park_taker(&self, reason: &str, ticket: TicketId) -> Result<String, StoreError> {
        // A job's question goes to the role its kind names
        // (`docs/design/pipeline.md`, section 2), unless a role's `parks`
        // list takes every question.
        if reason == "question"
            && !self.routing.parks.contains_key(reason)
            && let Some(role) = self
                .newest_question(ticket)?
                .and_then(|asked| super::handoffs::question_role(asked.text("kind")))
        {
            return Ok(role.to_string());
        }
        let repo = if reason == "spec_gap" {
            self.ticket_repo(ticket)?
        } else {
            None
        };
        Ok(self
            .routing
            .taker_in(reason, self.filed_by(ticket)?.as_deref(), repo.as_deref()))
    }

    /// The ticket's repo, when the ticket is in the store.
    fn ticket_repo(&self, ticket: TicketId) -> Result<Option<String>, StoreError> {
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
            let last = self
                .events(ticket)?
                .iter()
                .rev()
                .find_map(|event| stop_reason(&event.name, &event.payload));
            if last.as_deref() == Some("stopped") {
                return Ok(root.addressee.clone());
            }
        }
        self.park_taker("stopped", ticket)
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
    /// once per park: the topic's last line says so.
    pub(super) fn route_backfilled(&self) -> Result<(), StoreError> {
        let marked = format!(
            "SELECT {COLUMNS} FROM posts r
             WHERE r.kind = 'park' AND r.body LIKE ?1
               AND NOT EXISTS (SELECT 1 FROM posts c
                               WHERE c.topic = r.id AND c.kind IN ('answer', 'closed'))"
        );
        let find = |conn: &rusqlite::Connection| -> Result<Vec<Post>, StoreError> {
            Ok(conn
                .prepare(&marked)?
                .query_map([format!("%{BACKFILLED}")], row_post)?
                .collect::<Result<_, _>>()?)
        };
        if find(&self.conn)?.is_empty() {
            return Ok(());
        }
        let tx = self.transaction()?;
        let roots = find(&self.conn)?;
        for root in roots {
            let Some(ticket) = root.ticket else { continue };
            let reason = self
                .events(ticket)?
                .iter()
                .rev()
                .find_map(|event| stop_reason(&event.name, &event.payload));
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

    /// The ticket's open `park` topic: its root.
    pub(crate) fn open_park(&self, ticket: TicketId) -> Result<Option<Post>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {COLUMNS} FROM posts r
                     WHERE r.kind = 'park' AND r.ticket = ?1
                       AND NOT EXISTS (SELECT 1 FROM posts c
                                       WHERE c.topic = r.id AND c.kind IN ('answer', 'closed'))
                     ORDER BY r.id DESC LIMIT 1"
                ),
                [ticket.0],
                row_post,
            )
            .optional()?)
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
            body: text.to_string(),
        };
        let reach = super::NewReach {
            replaces,
            ..super::NewReach::default()
        };
        let headline = format!("A note for the next job on {ticket}");
        self.new_post_with(&new, &[], &[], Some(&headline), (None, None), Some(&reach))
    }

    /// Close the ticket's open park topic, if it has one, with `text`.
    pub(super) fn close_park(&self, ticket: TicketId, text: &str) -> Result<(), StoreError> {
        if let Some(root) = self.open_park(ticket)? {
            self.close_topic(root.id, YARDD, Some(text))?;
        }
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
        if matches!(name, crate::dispatcher::UNPARKED | "close.requested") {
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
        let events = self.events(ticket)?;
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
            (Some(root), Some((last_reason, event))) if last_reason == reason => {
                Some((root.clone(), event.payload["seen"].clone()))
            }
            _ => None,
        };
        // A park its writer addressed (a close that could not save the
        // work parks for the closer) keeps that taker.
        let named = payload["for"].as_str().map(str::to_string);
        let taker = match (&kept, named) {
            (Some((root, _)), _) => root.addressee.clone(),
            (None, Some(named)) => named,
            (None, None) => self.park_taker(&reason, ticket)?,
        };
        if let Value::Object(map) = payload {
            map.insert("for".to_string(), Value::String(taker.clone()));
        }
        let count = 1 + events
            .iter()
            .filter(|event| stop_reason(&event.name, &event.payload).as_deref() == Some(&reason))
            .count();
        Ok(match kept {
            Some((root, seen)) => AfterAppend::Keep { root, seen },
            None => AfterAppend::Open {
                close: open,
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
            AfterAppend::Keep { root, seen } => {
                let now = &row.payload["seen"];
                if *now != seen
                    && let Some(now) = now.as_str()
                {
                    // A `seen` that went blank is still news to the taker.
                    let body = match now.trim() {
                        "" => "seen: nothing now",
                        _ => now,
                    };
                    self.yardd_post(
                        root.ticket,
                        &root.addressee,
                        PostKind::Reply,
                        Some(root.id),
                        (PARK_SEEN_HEADLINE, Some(format!("seen: {body}"))),
                        PARK_SEEN_HEADLINE,
                    )?;
                }
            }
            AfterAppend::Open {
                close,
                reason,
                taker,
                count,
            } => {
                if let Some(old) = close {
                    let text = format!("closed: the ticket parked again with {reason}");
                    self.close_topic(old.id, YARDD, Some(&text))?;
                }
                if reason != "ci_failed" {
                    self.close_red_checks(
                        row.ticket,
                        None,
                        "The stop on the failing check ended: the ticket stopped for another reason",
                    )?;
                }
                let detail = self.park_body(row, &reason, count, None)?;
                let card = self.park_card(row.ticket, &reason, &taker, None, detail)?;
                self.yardd_post(
                    Some(row.ticket),
                    &taker,
                    PostKind::Park,
                    None,
                    (&card.body(), card.detail),
                    &card.first,
                )?;
            }
        }
        Ok(())
    }

    /// Write a post from `yardd` with its headline, its text and its
    /// detail: a `park` root, or a reply in one.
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
        let post = self.insert_post(Post {
            id: 0,
            at: self.now(),
            sender: YARDD.to_string(),
            addressee: to.to_string(),
            kind,
            ticket,
            reply_to: topic,
            body: body.to_string(),
            topic,
            tags: Vec::new(),
            cc: Vec::new(),
            decision: None,
            headline: Some(super::posts::fit_headline(headline)),
            quiet: false,
            detail,
        })?;
        self.fire_on_post(&post)?;
        Ok(post)
    }

    /// The card of a park topic to `taker` (console-api.md Amendment 14),
    /// with `detail` under "Show the detail".
    fn park_card(
        &self,
        ticket: TicketId,
        reason: &str,
        taker: &str,
        moved: Option<&super::cards::Moved>,
        detail: String,
    ) -> Result<super::cards::Card, StoreError> {
        let title = self.ticket(ticket)?.title;
        let mut card = super::cards::park_card(
            &title,
            ticket,
            park_headline(reason),
            taker,
            moved,
            self.now(),
            detail,
        );
        // A park a bare continue cannot end offers what can (t-618).
        if taker == super::OWNER
            && let Some(act) = self.park_offer(ticket)?.owner_controls()
        {
            card.act = act;
        }
        Ok(card)
    }

    /// The detail of a park topic: the ticket and its title, the reason, the
    /// step, `seen`, the logs, how often it parked with this reason, and
    /// the commands that end it.
    fn park_body(
        &self,
        row: &EventRow,
        reason: &str,
        count: usize,
        moved_from: Option<i64>,
    ) -> Result<String, StoreError> {
        let ticket = self.ticket(row.ticket)?;
        let id = row.ticket;
        let mut body = format!("{id} {}\nreason: {reason}", ticket.title);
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
        if let Some(old) = moved_from {
            body += &format!("\nmoved from topic {old}");
        }
        body += &format!(
            "\nends with: yard unpark {id}, yard answer {id}, yard settle {id}, yard ticket close {id}"
        );
        Ok(body)
    }

    /// `park_moves[]` of `GET /api/rounds` (parks.md section 5): the
    /// `park.moved` records since `since`, counted per reason of the park
    /// they moved and per pair of roles, most moves first.
    pub fn park_moves(&self, since: Timestamp) -> Result<Vec<ParkMoves>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT DISTINCT ticket_id FROM events WHERE name = ?1 AND at >= ?2")?;
        let tickets: Vec<i64> = statement
            .query_map(rusqlite::params![PARK_MOVED, since.0], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut counts: Vec<ParkMoves> = Vec::new();
        for ticket in tickets {
            let mut reason = String::new();
            for event in self.events(TicketId(ticket))? {
                if let Some(stopped) = stop_reason(&event.name, &event.payload) {
                    reason = stopped;
                }
                if event.name != PARK_MOVED || event.at < since {
                    continue;
                }
                let role = |key: &str| event.payload[key].as_str().unwrap_or_default().to_string();
                let (from, to) = (role("from"), role("to"));
                let same = |seen: &&mut ParkMoves| {
                    (&seen.reason, &seen.from, &seen.to) == (&reason, &from, &to)
                };
                match counts.iter_mut().find(same) {
                    Some(seen) => seen.moves += 1,
                    None => counts.push(ParkMoves {
                        reason: reason.clone(),
                        from,
                        to,
                        moves: 1,
                    }),
                }
            }
        }
        counts.sort_by(|a, b| {
            b.moves
                .cmp(&a.moves)
                .then_with(|| (&a.reason, &a.from, &a.to).cmp(&(&b.reason, &b.from, &b.to)))
        });
        Ok(counts)
    }

    /// `yard park move`: hand the park of a parked ticket to `to`, a role or
    /// `owner`. Appends `park.moved` (`from`, `to`, `by`, `why`), closes the
    /// park's topic naming the new taker and why, and opens a `park` topic
    /// to `to` whose body names the old one, in one transaction after
    /// `guard`. Refused for a ticket that is not parked.
    pub fn move_park(
        &self,
        ticket: TicketId,
        to: &str,
        by: &str,
        why: &str,
        guard: impl FnOnce() -> Result<(), String>,
    ) -> Result<EventRow, StoreError> {
        if why.trim().is_empty() {
            return Err(StoreError::BlankWhy);
        }
        if to != super::OWNER && !self.routing.roles.iter().any(|role| role == to) {
            return Err(StoreError::Refused {
                ticket,
                reason: format!(
                    "{to} is not a role: the taker is one of {} or owner",
                    self.routing.roles.join(", ")
                ),
            });
        }
        let tx = self.join()?;
        guard().map_err(|reason| StoreError::Refused { ticket, reason })?;
        let events = self.events(ticket)?;
        let parked = open_stop(&events);
        let (Some(stop), Some(root)) = (parked, self.open_park(ticket)?) else {
            return Err(StoreError::Refused {
                ticket,
                reason: format!("{ticket} is not parked"),
            });
        };
        let stop = events[stop].clone();
        let reason = stop_reason(&stop.name, &stop.payload).unwrap_or_default();
        let payload = serde_json::json!({
            "from": root.addressee,
            "to": to,
            "by": by,
            "why": why,
        });
        let row = self.append_event(ticket, PARK_MOVED, &payload)?;
        let text = format!("moved to {to} by {by}: {why}");
        self.close_topic(root.id, YARDD, Some(&text))?;
        let count = events
            .iter()
            .filter(|event| stop_reason(&event.name, &event.payload).as_deref() == Some(&reason))
            .count();
        let detail = self.park_body(&stop, &reason, count, Some(root.id))?;
        let detail = format!("{detail}\nmoved by {by}: {why}");
        let moved = super::cards::Moved {
            by: by.to_string(),
            why: why.to_string(),
            at: self.now(),
        };
        let card = self.park_card(ticket, &reason, to, Some(&moved), detail)?;
        self.yardd_post(
            Some(ticket),
            to,
            PostKind::Park,
            None,
            (&card.body(), card.detail),
            &card.first,
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(row)
    }

    /// `yard ticket mark <ticket> host:<to>` on a ticket placed on `from`
    /// (parks.md section 3, "Moving a placed ticket"; D-199-1). In one
    /// transaction: set the mark, release every claim on the ticket, append
    /// `placement.moved` {`from`, `to`, `by`, `saved`}, and when the ticket
    /// is parked post "Moved from <from> to <to> by <by>" in its park topic,
    /// which stays open with its taker.
    ///
    /// Refused while a job of the ticket has not ended, for a park that
    /// holds a commit on the old host (`workflow_edit`), and unless a
    /// `wip.saved` follows the last job's end or `from_branch` gives the
    /// unsaved work up. `saved` is the saved commit, `none` when no job has
    /// ended, or, with `from_branch`, what the record shows saved: `branch`
    /// when the branch was pushed, else the newest `wip.saved` commit, else
    /// `none` (D-396-1). A move that gave work up carries `after_job`.
    pub fn move_placement(
        &self,
        ticket: TicketId,
        from: &str,
        to: &str,
        by: &str,
        from_branch: bool,
    ) -> Result<EventRow, StoreError> {
        let refuse = |why: String| StoreError::Refused {
            ticket,
            reason: format!("{ticket} not moved from {from} to {to}: {why}"),
        };
        let tx = self.join()?;
        if let Some(job) = self.unfinished_jobs(ticket)?.first() {
            return Err(refuse(format!(
                "job {} has not ended; cancel it first with `yard job cancel`",
                job.id.0
            )));
        }
        let events = self.events(ticket)?;
        // The caller read `from` before this transaction began: a move that
        // committed since has changed it, and this one is decided on stale
        // state (and would delete the claim the new host took).
        if let Some(now) = crate::dispatcher::placed(&events).filter(|now| *now != from) {
            return Err(refuse(format!(
                "it is placed on {now} now, not {from}; read it again and mark it once more"
            )));
        }
        if let Some(stop) = open_stop(&events)
            && stop_reason(&events[stop].name, &events[stop].payload).as_deref()
                == Some("workflow_edit")
        {
            return Err(refuse(format!(
                "it is parked workflow_edit, and the commit the park holds is on {from}; \
                 get it with `yard park bundle {ticket} --out <file>`"
            )));
        }
        // A review or verify saves nothing: what it left is discarded, not
        // work (pipeline.md, D-640-1). The last job is the last other one,
        // and a save after a reviewer, in a record from before, is passed
        // over.
        let jobs = self.jobs(ticket)?;
        let reviewers: Vec<i64> = jobs
            .iter()
            .filter(|job| crate::conductor::is_reviewer(job.kind))
            .map(|job| job.id.0)
            .collect();
        let after_reviewer = |event: &EventRow| {
            event.payload["after_job"]
                .as_i64()
                .is_some_and(|after| reviewers.contains(&after))
        };
        let last_job = jobs
            .iter()
            .filter(|job| job.state.is_some() && !job.never_started())
            .filter(|job| !reviewers.contains(&job.id.0))
            .map(|job| job.id.0)
            .max();
        // An earlier move gave the saved work up and no save has followed:
        // the old `wip.saved` stays void across this move too.
        // It is void only for the jobs that had ended by then: a job that
        // ended since was never given up, so it needs its own save.
        let given_up = crate::dispatcher::saved_given_up(&events)
            && events
                .iter()
                .rev()
                .find(|event| event.name == crate::dispatcher::PLACEMENT_MOVED)
                .and_then(|event| event.payload["after_job"].as_i64())
                .is_none_or(|after| last_job.is_some_and(|job| job <= after));
        let saved = match last_job {
            None => "none".to_string(),
            Some(_) if given_up => "branch".to_string(),
            Some(job) => {
                // The newest record of where the work stands: a wip save's
                // event, or a move that gave the unsaved work up and named
                // its own start point (a stale save, or `none`).
                let last_wip = events.iter().rev().find(|event| {
                    (is_wip(&event.name) && !after_reviewer(event))
                        || (event.name == crate::dispatcher::PLACEMENT_MOVED
                            && event.payload["after_job"].is_i64()
                            && event.payload["saved"] != "branch")
                });
                let current = last_wip
                    .filter(|event| event.payload["after_job"].as_i64() == Some(job))
                    .and_then(|event| match event.name.as_str() {
                        WIP_SAVED => event.payload["commit"].as_str(),
                        WIP_FAILED => None,
                        _ => event.payload["saved"].as_str(),
                    });
                match (current, from_branch) {
                    (Some(saved), false) => saved.to_string(),
                    // `--from-branch` gives up the unsaved work, not work the
                    // record shows saved: the pushed branch, else the newest
                    // save, else nothing.
                    (_, true) if self.ticket(ticket)?.branch.is_some() || pushed(&events) => {
                        "branch".to_string()
                    }
                    (_, true) => events
                        .iter()
                        .rev()
                        .find(|event| event.name == WIP_SAVED)
                        .and_then(|event| event.payload["commit"].as_str())
                        .unwrap_or("none")
                        .to_string(),
                    (None, false) => {
                        let why = match last_wip {
                            Some(event) if event.name == WIP_FAILED => format!(
                                "the save after job {job} failed ({})",
                                event.payload["error"].as_str().unwrap_or("no reason given")
                            ),
                            Some(_) => format!("the last save is older than job {job}"),
                            None => format!("job {job} ended and nothing saved its work"),
                        };
                        return Err(refuse(format!(
                            "{why}, so the saved work may be stale; give --from-branch to \
                             give it up and start from the branch's head, or from the newest \
                             save when nothing is pushed"
                        )));
                    }
                }
            }
        };
        self.set_host_mark(ticket, Some(to), by)?;
        self.conn
            .execute("DELETE FROM claims WHERE ticket_id = ?1", [ticket.0])?;
        let mut payload = serde_json::json!({ "from": from, "to": to, "by": by, "saved": saved });
        let saved_after_last = events
            .iter()
            .rev()
            .find(|event| event.name == WIP_SAVED && !after_reviewer(event))
            .is_some_and(|event| {
                event.payload["commit"].as_str() == Some(saved.as_str())
                    && event.payload["after_job"].as_i64() == last_job
            });
        if last_job.is_some() && !saved_after_last {
            // The last job whose work this move gave up: a later move needs
            // a save after a job that ends after it, or `--from-branch`.
            payload["after_job"] = serde_json::json!(last_job);
        }
        let row = self.append_event(ticket, crate::dispatcher::PLACEMENT_MOVED, &payload)?;
        if open_stop(&events).is_some()
            && let Some(root) = self.open_park(ticket)?
        {
            self.yardd_post(
                Some(ticket),
                &root.addressee,
                PostKind::Reply,
                Some(root.id),
                (&format!("Moved from {from} to {to} by {by}"), None),
                PARK_SEEN_HEADLINE,
            )?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(row)
    }

    /// Whether `ticket` is parked: its last stop has no release after it, and
    /// its park topic is open. A `tier.set` or `park.moved` after the park
    /// leaves it parked. The check `yard park move` makes.
    pub fn parked(&self, ticket: TicketId) -> Result<bool, StoreError> {
        let events = self.events(ticket)?;
        Ok(open_stop(&events).is_some() && self.open_park(ticket)?.is_some())
    }

    /// Every parked ticket: one per open `park` topic, with the reason and
    /// time of the ticket's last park and the topic's addressee as taker.
    pub fn parks(&self) -> Result<Vec<Park>, StoreError> {
        let roots: Vec<Post> = self
            .conn
            .prepare(&format!(
                "SELECT {COLUMNS} FROM posts r
                 WHERE r.kind = 'park'
                   AND NOT EXISTS (SELECT 1 FROM posts c
                                   WHERE c.topic = r.id AND c.kind IN ('answer', 'closed'))
                 ORDER BY r.ticket, r.id"
            ))?
            .query_map(params![], row_post)?
            .collect::<Result<_, _>>()?;
        let mut parks = Vec::new();
        for root in roots {
            let Some(ticket) = root.ticket else { continue };
            let events = self.events(ticket)?;
            let Some((reason, last)) = events
                .iter()
                .rev()
                .find_map(|event| Some((stop_reason(&event.name, &event.payload)?, event)))
            else {
                continue;
            };
            let since = run_since(&events, last, &reason);
            let cause = park_cause(&reason, &last.payload);
            parks.push(Park {
                ticket,
                reason,
                taker: root.addressee,
                since,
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
    /// Close the open park topic, if any, with this text.
    Close(String),
    /// The same reason parked again while its topic is open: post `seen`
    /// as a reply when it changed from the last park's.
    Keep {
        root: Post,
        seen: Value,
    },
    /// Close `close` when given, and open a park topic to `taker`.
    Open {
        close: Option<Post>,
        reason: String,
        taker: String,
        count: usize,
    },
}

/// The headline of `yardd`'s reply in a park topic when what the conductor
/// saw has changed.
pub const PARK_SEEN_HEADLINE: &str = "There is news on why this stopped";

/// The park alert's Cause: the `summary` of the stopping job's form when the
/// stop recorded one, else the reason's headline. The per-reason causes that
/// name facts the stop does not record (console-api.md, "Parks no job wrote")
/// go between the two, here, when the stop carries those facts.
pub fn park_cause(reason: &str, payload: &Value) -> String {
    match payload["summary"].as_str().map(str::trim) {
        Some(summary) if !summary.is_empty() => summary.to_string(),
        _ => park_headline(reason).to_string(),
    }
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
        "workflow_edit" => "The change edits a workflow file",
        "imported" => "Imported: say what this ticket waits on, or unpark it",
        "pipeline_changed" => "Its pipeline changed under it: place it at a node",
        _ => "Work stopped and needs a decision",
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::store::cards::Card;
    use crate::store::testing::{store, ticket};
    use crate::store::{NewPost, OWNER};

    fn park(store: &Store, id: TicketId, reason: &str, seen: &str) -> EventRow {
        let payload = json!({"step": "build", "reason": reason, "seen": seen, "logs": []});
        store.append_event(id, "parked", &payload).unwrap()
    }

    #[test]
    fn a_park_moved_to_the_owner_says_who_moved_it_and_why_with_both_controls() {
        let (store, _) = store();
        let id = ticket(&store, "Fix the socket path", &[]).id;
        park(&store, id, "ci_failed", "ci red");
        store
            .move_park(id, OWNER, "flywheel", "only you can merge past it", || {
                Ok(())
            })
            .unwrap();
        let root = store.open_park(id).unwrap().unwrap();
        assert_eq!(root.addressee, OWNER);
        let first = root.body.lines().next().unwrap();
        assert!(
            first.starts_with(&format!("Fix the socket path ({id}) is stopped: ")),
            "{first}"
        );
        assert_eq!(root.headline.as_deref(), Some(first));
        assert!(
            root.body.contains("Flywheel handed it to you at ")
                && root.body.contains(": only you can merge past it"),
            "{}",
            root.body
        );
        for control in crate::store::cards::park_controls() {
            assert!(root.body.contains(&control), "{}", root.body);
        }
        let detail = root.detail.as_deref().unwrap();
        assert!(
            detail.contains("ci red") && detail.contains("moved by flywheel"),
            "{detail}"
        );
        assert!(!root.body.contains("ci red"), "seen stays in the detail");
    }

    #[test]
    fn a_workflow_edit_park_whose_push_is_not_done_offers_no_bare_continue() {
        let (store, _) = store();
        let id = ticket(&store, "Fix it", &[]).id;
        store
            .append_event(
                id,
                "push.held",
                &json!({"commit": "a".repeat(40), "branch": "b", "remote": null}),
            )
            .unwrap();
        park(
            &store,
            id,
            "workflow_edit",
            "edits .github/workflows/ci.yml",
        );
        store
            .move_park(id, OWNER, "flywheel", "no grant holder", || Ok(()))
            .unwrap();
        let root = store.open_park(id).unwrap().unwrap();
        assert_eq!(root.addressee, OWNER);
        assert!(
            !root.body.contains("Let it continue"),
            "a continue that cannot complete is offered: {}",
            root.body
        );
    }

    #[test]
    fn a_park_moved_with_a_huge_reason_keeps_the_post_size_limit() {
        use crate::store::cards::POST_MAX_BYTES;

        let (store, _) = store();
        let id = ticket(&store, "Fix it", &[]).id;
        park(&store, id, "ci_failed", &"s".repeat(POST_MAX_BYTES * 2));
        store
            .move_park(
                id,
                OWNER,
                "flywheel",
                &"r".repeat(POST_MAX_BYTES * 2),
                || Ok(()),
            )
            .unwrap();
        let root = store.open_park(id).unwrap().unwrap();
        let detail = root.detail.as_deref().unwrap_or("");
        assert!(
            root.body.len() + detail.len() <= POST_MAX_BYTES,
            "{} + {}",
            root.body.len(),
            detail.len()
        );
        for control in crate::store::cards::park_controls() {
            assert!(root.body.contains(&control), "the controls stay whole");
        }
    }

    #[test]
    fn the_failing_check_card_closes_when_the_park_ends_or_the_head_changes() {
        use crate::store::cards::red_check_key;

        // A card written before a `ci_failed` park stopped sending one.
        let (store, _) = store();
        let id = ticket(&store, "Fix it", &[]).id;
        let card = |head: &str| {
            let card = Card {
                first: "Fix it (t-1) can merge only past a failing check".into(),
                detail: Some(head.into()),
                ..Card::default()
            };
            store
                .card_once(
                    PostKind::Alert,
                    OWNER,
                    Some(id),
                    &red_check_key(id, head),
                    card,
                )
                .unwrap()
                .expect("a new card")
        };
        let closed_with = |root: i64| {
            let topic = store.topic(root).unwrap();
            assert!(!topic.open);
            topic.replies.last().unwrap().body.clone()
        };

        // The park ends: the card closes, saying so.
        park(&store, id, "ci_failed", "red");
        let first = card("aaa");
        assert_eq!(
            store.open_card(&red_check_key(id, "aaa")).unwrap(),
            Some(first.id)
        );
        store
            .append_event(id, "unparked", &json!({"by": "flywheel"}))
            .unwrap();
        assert_eq!(closed_with(first.id), "The stop on the failing check ended");

        // A new head: the old head's card closes; the new head's would stay.
        park(&store, id, "ci_failed", "red again");
        let second = card("bbb");
        store
            .append_event(id, "push.done", &json!({"commit": "bbb"}))
            .unwrap();
        assert!(
            store.topic(second.id).unwrap().open,
            "the card of the pushed head stays"
        );
        store
            .append_event(id, "push.done", &json!({"commit": "ccc"}))
            .unwrap();
        assert_eq!(
            closed_with(second.id),
            "A new commit was pushed: the failing check was on the one before"
        );
        // Written once per head.
        assert!(
            store
                .card_once(
                    PostKind::Alert,
                    OWNER,
                    Some(id),
                    &red_check_key(id, "bbb"),
                    Card::default()
                )
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn another_card_once_caller_stays_suppressed_after_its_card_closes() {
        let (store, _) = store();
        let id = ticket(&store, "Fix it", &[]).id;
        let write = || {
            store
                .card_once(
                    PostKind::Alert,
                    OWNER,
                    Some(id),
                    "other key",
                    Card {
                        first: "Something else needs you".into(),
                        ..Card::default()
                    },
                )
                .unwrap()
        };
        let first = write().expect("the first card");
        store.close_card("other key", None, "it ended").unwrap();
        assert!(!store.topic(first.id).unwrap().open);
        assert!(write().is_none(), "card_once still writes a key once ever");
    }

    /// The taker of the ticket's open park topic, and that the event's
    /// `for` names the same.
    fn taker(store: &Store, id: TicketId, row: &EventRow) -> String {
        let root = store.open_park(id).unwrap().expect("an open park topic");
        assert_eq!(root.sender, "yardd");
        assert_eq!(row.payload["for"], root.addressee.as_str());
        root.addressee
    }

    #[test]
    fn each_reason_parks_to_its_default_taker() {
        let (store, _) = store();
        let table = [
            ("questions", "surveyor"),
            // A `question` with no job's question recorded: the filer's
            // table has no row, so flywheel, as any reason it does not know.
            ("question", "flywheel"),
            ("spec_gap", "surveyor"),
            ("surveyor", "surveyor"),
            ("no_ci_job", "surveyor"),
            ("pr_closed", "surveyor"),
            ("nothing_built", "surveyor"),
            ("job_failed", "flywheel"),
            ("finding_stuck", "flywheel"),
            ("ci_failed", "flywheel"),
            ("merge_conflict", "flywheel"),
            ("merge_refused", "flywheel"),
            ("head_moved", "flywheel"),
            ("round_limit", "flywheel"),
            ("no_progress", "flywheel"),
            ("stopped", "flywheel"),
            ("pipeline_changed", "flywheel"),
            ("ci_missing", "switchyard"),
            ("environment", "switchyard"),
            ("denied", "switchyard"),
            ("pass_failed", "switchyard"),
            ("host_lost", "switchyard"),
            ("ready_failed", "switchyard"),
            ("workflow_edit", "switchyard"),
            // `[alerts] host`, whose default is switchyard (models.md M6).
            ("host_fit", "switchyard"),
        ];
        for (reason, expected) in table {
            let id = ticket(&store, reason, &[]).id;
            let row = park(&store, id, reason, "seen");
            assert_eq!(taker(&store, id, &row), expected, "{reason}");
        }
        let id = ticket(&store, "spend", &[]).id;
        let row = store
            .append_event(
                id,
                "spend.stopped",
                &json!({"tokens": 9, "median_tokens": 1}),
            )
            .unwrap();
        assert_eq!(taker(&store, id, &row), "flywheel");

        // A `stopped` park goes to the role whose `parks` list holds it, and
        // to flywheel when no list does.
        let roles = ["surveyor", "flywheel", "switchyard"];
        for (parks, expected) in [
            (&[("stopped", "switchyard")][..], "switchyard"),
            (&[("job_failed", "switchyard")][..], "flywheel"),
        ] {
            let (routed, _) = crate::store::testing::store();
            let routed = routed.with_routing(routing(&roles, &[], parks));
            let id = ticket(&routed, "stop", &[]).id;
            let row = park(&routed, id, "stopped", "by hand");
            assert_eq!(taker(&routed, id, &row), expected, "{parks:?}");
        }
    }

    fn routing(roles: &[&str], workflows: &[&str], parks: &[(&str, &str)]) -> ParkRouting {
        ParkRouting {
            roles: roles.iter().map(|role| role.to_string()).collect(),
            parks: parks
                .iter()
                .map(|(reason, role)| (reason.to_string(), role.to_string()))
                .collect(),
            workflows: workflows.iter().map(|role| role.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn workflow_edit_goes_to_the_first_grant_holder_and_to_owner_with_none() {
        let (two, _) = store();
        let two = two.with_routing(routing(&["zeta", "alpha"], &["zeta", "alpha"], &[]));
        let id = ticket(&two, "two", &[]).id;
        let row = park(
            &two,
            id,
            "workflow_edit",
            "touches .github/workflows/ci.yml",
        );
        assert_eq!(taker(&two, id, &row), "zeta");

        let (none, _) = store();
        let none = none.with_routing(routing(&["design"], &[], &[]));
        let id = ticket(&none, "none", &[]).id;
        let row = park(
            &none,
            id,
            "workflow_edit",
            "touches .github/workflows/ci.yml",
        );
        assert_eq!(taker(&none, id, &row), "owner");
    }

    /// models.md M6: a `host_fit` park goes to `[alerts] host` whatever a
    /// role's `parks` list holds.
    #[test]
    fn a_host_fit_park_goes_to_the_alerts_host_whatever_a_parks_list_holds() {
        let routing = ParkRouting {
            parks: [("host_fit".to_string(), "surveyor".to_string())].into(),
            ..Default::default()
        };
        assert_eq!(routing.alerts.host, "switchyard");
        assert_eq!(routing.taker("host_fit", None), "switchyard");
        assert_eq!(routing.taker("job_failed", None), "flywheel");
    }

    /// Review-rounds section 1d: the filer is asked whatever a `parks` list
    /// holds, and surveyor when the filer is no role.
    #[test]
    fn a_spec_gap_park_goes_to_the_filer_whatever_a_parks_list_holds() {
        let (store, _) = store();
        let roles = ["surveyor", "flywheel", "switchyard"];
        let store = store.with_routing(routing(&roles, &[], &[("spec_gap", "switchyard")]));
        let new = crate::store::testing::new_ticket("one", &[]);
        let filed = store.new_ticket_by(Some("flywheel"), &new).unwrap().id;
        assert_eq!(store.park_taker("spec_gap", filed).unwrap(), "flywheel");
        let row = park(&store, filed, "spec_gap", "spec gap");
        assert_eq!(taker(&store, filed, &row), "flywheel");
        let unknown = store.new_ticket_by(Some("owner"), &new).unwrap().id;
        assert_eq!(store.park_taker("spec_gap", unknown).unwrap(), "surveyor");
    }

    /// parks.md section 2 (yard#1244): a `spec_gap` park on a ticket no
    /// role filed goes to its repo's `import.triage` role, surveyor when the
    /// repo sets none; a role's filing still takes it first.
    #[test]
    fn a_spec_gap_park_on_an_unfiled_ticket_goes_to_the_repos_triage_role() {
        let roles = ["surveyor", "flywheel", "switchyard", "design"];
        let mut routed = routing(&roles, &[], &[]);
        routed
            .repo_triage
            .insert("example/yard".to_string(), "design".to_string());
        routed
            .repo_triage
            .insert("example/widgets".to_string(), "surveyor".to_string());
        routed
            .repo_triage
            .insert("example/ghost".to_string(), "nonexistent".to_string());
        let (store, _) = store();
        let store = store.with_routing(routed);
        let mut yard = crate::store::testing::new_ticket("yard gap", &[]);
        yard.repo = "example/yard".to_string();
        let admin = store.new_ticket_by(Some("admin"), &yard).unwrap().id;
        assert_eq!(store.park_taker("spec_gap", admin).unwrap(), "design");
        let row = park(&store, admin, "spec_gap", "spec gap");
        assert_eq!(taker(&store, admin, &row), "design");

        let widgets = crate::store::testing::new_ticket("widgets gap", &[]);
        let admin = store.new_ticket_by(Some("admin"), &widgets).unwrap().id;
        let row = park(&store, admin, "spec_gap", "spec gap");
        assert_eq!(taker(&store, admin, &row), "surveyor");

        let mut other = crate::store::testing::new_ticket("unlisted gap", &[]);
        other.repo = "example/other".to_string();
        let admin = store.new_ticket_by(Some("admin"), &other).unwrap().id;
        assert_eq!(store.park_taker("spec_gap", admin).unwrap(), "surveyor");

        // A repo whose triage role is not configured falls back to surveyor.
        let mut ghost = crate::store::testing::new_ticket("ghost gap", &[]);
        ghost.repo = "example/ghost".to_string();
        let admin = store.new_ticket_by(Some("admin"), &ghost).unwrap().id;
        let row = park(&store, admin, "spec_gap", "spec gap");
        assert_eq!(taker(&store, admin, &row), "surveyor");

        let filed = store.new_ticket_by(Some("flywheel"), &yard).unwrap().id;
        let row = park(&store, filed, "spec_gap", "spec gap");
        assert_eq!(taker(&store, filed, &row), "flywheel");

        // A `questions` park keeps its own row: the filer, else surveyor.
        let admin = store.new_ticket_by(Some("admin"), &yard).unwrap().id;
        assert_eq!(store.park_taker("questions", admin).unwrap(), "surveyor");
    }

    #[test]
    fn a_reason_on_a_roles_list_goes_to_that_role() {
        let (store, _) = store();
        let roles = ["surveyor", "flywheel", "switchyard"];
        let store = store.with_routing(routing(&roles, &[], &[("pass_failed", "flywheel")]));
        let id = ticket(&store, "one", &[]).id;
        let row = park(&store, id, "pass_failed", "three errors");
        assert_eq!(taker(&store, id, &row), "flywheel");
    }

    #[test]
    fn a_questions_park_goes_to_the_role_that_filed_the_ticket() {
        let (store, _) = store();
        let new = crate::store::testing::new_ticket("filed", &[]);
        let id = store.new_ticket_by(Some("flywheel"), &new).unwrap().id;
        let row = park(&store, id, "questions", "what is meant");
        assert_eq!(taker(&store, id, &row), "flywheel");
        // A filer that is not a role, such as the owner, gives surveyor.
        let id = store.new_ticket_by(Some("owner"), &new).unwrap().id;
        let row = park(&store, id, "questions", "what is meant");
        assert_eq!(taker(&store, id, &row), "surveyor");
    }

    #[test]
    fn unpark_and_close_request_close_the_topic_naming_who() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        park(&store, id, "ci_failed", "ci red");
        let root = store.open_park(id).unwrap().unwrap();
        store
            .append_event(id, "unparked", &json!({"by": "flywheel"}))
            .unwrap();
        let topic = store.topic(root.id).unwrap();
        assert!(!topic.open);
        let closed = topic.replies.last().unwrap();
        assert_eq!(
            (closed.sender.as_str(), closed.body.as_str()),
            ("yardd", "unparked by flywheel")
        );
        assert!(store.parks().unwrap().is_empty());

        park(&store, id, "ci_failed", "ci red again");
        let root = store.open_park(id).unwrap().unwrap();
        let close = json!({"reason": "won't do", "by": "surveyor"});
        store.append_event(id, "close.requested", &close).unwrap();
        let topic = store.topic(root.id).unwrap();
        assert!(!topic.open);
        assert!(topic.replies.last().unwrap().body.contains("surveyor"));
    }

    #[test]
    fn a_ticket_that_closes_while_parked_closes_its_topic() {
        use crate::store::Held;

        let (store, _) = store();
        let lease = std::time::Duration::from_secs(60);
        let held = |ticket| Held {
            ticket,
            holder: "lane-a",
            lease,
        };
        // Finished by the store, as a settled round-limit park is.
        let id = ticket(&store, "one", &[]).id;
        park(&store, id, "round_limit", "findings left");
        let root = store.open_park(id).unwrap().unwrap();
        store.claim(id, "lane-a", lease).unwrap();
        store
            .finish_ticket(held(id), |_| {
                Ok(("after_merge.done".to_string(), json!({})))
            })
            .unwrap();
        assert!(!store.topic(root.id).unwrap().open);
        assert!(store.parks().unwrap().is_empty());
        // Closed outright.
        let id = ticket(&store, "two", &[]).id;
        park(&store, id, "ci_failed", "red");
        store.close_ticket(id).unwrap();
        assert!(store.parks().unwrap().is_empty());
    }

    #[test]
    fn a_seen_that_goes_blank_is_posted_to_the_open_topic() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        park(&store, id, "job_failed", "first");
        let root = store.open_park(id).unwrap().unwrap();
        park(&store, id, "job_failed", "  ");
        let replies = store.topic(root.id).unwrap().replies;
        assert_eq!(replies.len(), 1);
        let detail = replies[0].detail.as_deref().unwrap_or_default();
        assert!(detail.starts_with("seen"), "{detail}");
        // Blank again: unchanged, nothing new.
        park(&store, id, "job_failed", "  ");
        assert_eq!(store.topic(root.id).unwrap().replies.len(), 1);
    }

    #[test]
    fn the_same_reason_again_keeps_the_topic_and_a_new_reason_opens_one() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        park(&store, id, "job_failed", "first");
        // Moved, then parked again with the same reason: the topic and its
        // taker stay, and the new `seen` is a reply in it.
        let moved = store
            .move_park(id, "switchyard", "flywheel", "a tool", || Ok(()))
            .unwrap();
        assert_eq!(moved.name, PARK_MOVED);
        let root = store.open_park(id).unwrap().unwrap();
        let row = park(&store, id, "job_failed", "second");
        assert_eq!(row.payload["for"], "switchyard");
        assert_eq!(store.open_park(id).unwrap().unwrap().id, root.id);
        let replies = store.topic(root.id).unwrap().replies;
        assert_eq!(replies.len(), 1);
        assert_eq!(
            (replies[0].sender.as_str(), replies[0].detail.as_deref()),
            ("yardd", Some("seen: second"))
        );
        assert_eq!(replies[0].headline.as_deref(), Some(PARK_SEEN_HEADLINE));
        assert_eq!(
            store.post(root.id).unwrap().headline.as_deref(),
            Some("one (t-1) is stopped: The build job failed")
        );
        // The same `seen` again posts nothing.
        park(&store, id, "job_failed", "second");
        assert_eq!(store.topic(root.id).unwrap().replies.len(), 1);
        // A different reason closes the topic and opens one to its taker.
        let row = park(&store, id, "pass_failed", "three errors");
        assert!(!store.topic(root.id).unwrap().open);
        let closed = store.topic(root.id).unwrap().replies.pop().unwrap();
        assert_eq!(
            closed.headline.as_deref(),
            Some("closed: the ticket parked again with pass_failed")
        );
        assert_eq!(
            store.open_park(id).unwrap().unwrap().headline.as_deref(),
            Some("one (t-1) is stopped: Yard itself failed three times on this")
        );
        assert_eq!(taker(&store, id, &row), "switchyard");
        let parks = store.parks().unwrap();
        assert_eq!(parks.len(), 1);
        assert_eq!(
            (parks[0].reason.as_str(), parks[0].taker.as_str()),
            ("pass_failed", "switchyard")
        );
        assert_eq!(parks[0].since, row.at);
    }

    #[test]
    fn a_park_move_closes_the_topic_and_opens_one_to_the_new_taker() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        park(&store, id, "ci_failed", "ci red");
        let old = store.open_park(id).unwrap().unwrap();
        let row = store
            .move_park(
                id,
                "surveyor",
                "flywheel",
                "is the ticket still wanted",
                || Ok(()),
            )
            .unwrap();
        assert_eq!(
            row.payload,
            json!({"from": "flywheel", "to": "surveyor", "by": "flywheel", "why": "is the ticket still wanted"})
        );
        let closed = store.topic(old.id).unwrap();
        assert!(!closed.open);
        assert!(closed.replies[0].body.contains("moved to surveyor"));
        let new = store.open_park(id).unwrap().unwrap();
        assert_eq!(new.addressee, "surveyor");
        let detail = new.detail.as_deref().unwrap_or_default();
        assert!(
            detail.contains(&format!("moved from topic {}", old.id)),
            "{detail}"
        );
        assert_eq!(store.parks().unwrap()[0].taker, "surveyor");

        // Not a role: refused. Not parked: refused, and nothing written.
        assert!(
            store
                .move_park(id, "nobody", "flywheel", "why", || Ok(()))
                .is_err()
        );
        store
            .append_event(id, "unparked", &json!({"by": "surveyor"}))
            .unwrap();
        let before = store.events(id).unwrap().len();
        let error = store
            .move_park(id, "switchyard", "surveyor", "why", || Ok(()))
            .unwrap_err();
        assert!(error.to_string().contains("is not parked"), "{error}");
        assert_eq!(store.events(id).unwrap().len(), before);
    }

    #[test]
    fn only_yardd_closes_a_park_topic_and_it_owes_the_taker_after_a_reply() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        park(&store, id, "ci_failed", "ci red");
        let root = store.open_park(id).unwrap().unwrap();
        for by in ["flywheel", "owner"] {
            let error = store.close_topic(root.id, by, None).unwrap_err();
            assert!(matches!(error, StoreError::ParkClosedByHand(_)), "{error}");
        }
        assert!(store.open_park(id).unwrap().is_some());
        // The taker's reply leaves the debt with the taker.
        let reply = NewPost {
            sender: "flywheel".to_string(),
            addressee: None,
            kind: PostKind::Reply,
            ticket: Some(id),
            reply_to: Some(root.id),
            body: "looking".to_string(),
        };
        store.new_post(&reply).unwrap();
        assert_eq!(
            store.topic(root.id).unwrap().owes.as_deref(),
            Some("flywheel")
        );
        // The park ends the topic.
        store
            .append_event(id, "unparked", &json!({"by": "flywheel"}))
            .unwrap();
        assert!(store.topic(root.id).unwrap().owes.is_none());
    }

    #[test]
    fn the_owner_reopens_a_closed_park_topic_and_it_owes_no_one() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        park(&store, id, "ci_failed", "ci red");
        let root = store.open_park(id).unwrap().unwrap();
        store
            .append_event(id, "unparked", &json!({"by": "flywheel"}))
            .unwrap();
        assert!(!store.topic(root.id).unwrap().open);
        store.reopen_topic(root.id, "owner", None).unwrap();
        let topic = store.topic(root.id).unwrap();
        assert!(topic.open);
        assert_eq!(topic.owes, None);
    }

    #[test]
    fn a_reopened_park_is_owed_to_the_owner_from_the_post_that_tags_it_not_the_root() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        park(&store, id, "ci_failed", "ci red");
        let root = store.open_park(id).unwrap().unwrap();
        store
            .append_event(id, "unparked", &json!({"by": "flywheel"}))
            .unwrap();
        store.reopen_topic(root.id, "owner", None).unwrap();
        let tag = store
            .new_post_tagged(
                &NewPost {
                    sender: "flywheel".to_string(),
                    addressee: None,
                    kind: PostKind::Reply,
                    ticket: Some(id),
                    reply_to: Some(root.id),
                    body: "Your call.".to_string(),
                },
                &["owner".to_string()],
                &[],
            )
            .unwrap();
        let topic = store.topic(root.id).unwrap();
        assert!(topic.owed_by("owner"));
        assert_eq!(topic.owed_since("owner").map(|post| post.id), Some(tag.id));
    }

    #[test]
    fn park_moves_are_counted_per_reason_and_pair_of_roles_in_the_window() {
        let (store, clock) = store();
        let id = ticket(&store, "one", &[]).id;
        park(&store, id, "questions", "q");
        let mv = |to: &str| {
            store
                .move_park(id, to, "surveyor", "yours", || Ok(()))
                .unwrap()
        };
        mv("flywheel");
        clock.advance(std::time::Duration::from_secs(600));
        let since = store.now();
        mv("switchyard");
        for name in ["two", "three"] {
            let other = ticket(&store, name, &[]).id;
            park(&store, other, "ci_missing", "c");
            store
                .move_park(other, "surveyor", "switchyard", "a filter", || Ok(()))
                .unwrap();
        }
        let moves = |reason: &str, from: &str, to: &str, moves| ParkMoves {
            reason: reason.to_string(),
            from: from.to_string(),
            to: to.to_string(),
            moves,
        };
        assert_eq!(
            store.park_moves(since).unwrap(),
            [
                moves("ci_missing", "switchyard", "surveyor", 2),
                moves("questions", "flywheel", "switchyard", 1),
            ]
        );
        assert_eq!(store.park_moves(Timestamp(0)).unwrap().len(), 3);
    }

    #[test]
    fn the_last_record_looks_past_a_park_move() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        park(&store, id, "questions", "q");
        store
            .move_park(id, "flywheel", "surveyor", "yours", || Ok(()))
            .unwrap();
        let events = store.events(id).unwrap();
        assert_eq!(events.last().unwrap().name, PARK_MOVED);
        assert_eq!(last_record(&events).unwrap().name, "parked");
    }

    #[test]
    fn the_last_record_looks_past_a_fixes_main_mark() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        park(&store, id, "questions", "q");
        store
            .set_fixes_main(id, true, "surveyor", Some("main is red"))
            .unwrap();
        store.set_fixes_main(id, false, "surveyor", None).unwrap();
        let events = store.events(id).unwrap();
        assert_eq!(events.last().unwrap().name, "ticket.fixes_main");
        assert_eq!(last_record(&events).unwrap().name, "parked");
    }

    /// A role's approval of a head leaves a park the last record, so
    /// `yard answer` still finds the question.
    #[test]
    fn the_last_record_looks_past_a_second_review_approval() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        park(&store, id, "questions", "q");
        store
            .append_event(
                id,
                SECOND_REVIEW_APPROVED,
                &json!({"role": "surveyor", "head": "c1"}),
            )
            .unwrap();
        let events = store.events(id).unwrap();
        assert_eq!(events.last().unwrap().name, SECOND_REVIEW_APPROVED);
        assert_eq!(last_record(&events).unwrap().name, "parked");
    }

    #[test]
    fn a_repeated_park_keeps_its_first_time_as_since() {
        let (store, clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let first = park(&store, id, "job_failed", "one");
        clock.advance(std::time::Duration::from_secs(600));
        park(&store, id, "job_failed", "two");
        assert_eq!(store.parks().unwrap()[0].since, first.at);
        // A different reason is a new park.
        clock.advance(std::time::Duration::from_secs(600));
        let third = park(&store, id, "pass_failed", "three");
        assert_eq!(store.parks().unwrap()[0].since, third.at);
    }

    #[test]
    fn only_yardd_writes_a_park_post() {
        let (store, _) = store();
        let post = NewPost {
            sender: "flywheel".to_string(),
            addressee: Some("surveyor".to_string()),
            kind: PostKind::Park,
            ticket: None,
            reply_to: None,
            body: "parked".to_string(),
        };
        assert!(matches!(store.new_post(&post), Err(StoreError::ParkByPost)));
    }

    #[test]
    fn the_migration_gives_each_parked_ticket_a_taker_and_an_open_topic() {
        use crate::ports::clock::fake::FakeClock;
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        let store = Store {
            conn,
            instance: crate::store::next_instance(),
            clock: std::sync::Arc::new(FakeClock::new(Timestamp(1_000))),
            ending: Default::default(),
            runner_up: std::cell::Cell::new(true),
            keep_hosts: std::cell::Cell::new(false),
            routing: Default::default(),
            hints: Default::default(),
            forms: Default::default(),
            redactor: None,
            held: None,
            only_marked: Default::default(),
            branch_heads: None,
            tools_repo: None,
            last_settings: Default::default(),
            activation: None,
            caller: None,
            caller_job: None,
            once_days: 7,
        };
        let all = super::super::MIGRATIONS;
        let upto = all
            .iter()
            .position(|(name, _)| name.ends_with("_parks"))
            .unwrap();
        store.migrate_with(&all[..upto]).unwrap();
        store
            .conn
            .execute_batch(
                "INSERT INTO tickets (repo, title, body, state, kind, internal, created_at, tier) VALUES
                   ('r', 'asks', '', 'open', 'task', 0, 1, 'normal'),
                   ('r', 'red', '', 'open', 'task', 0, 1, 'normal'),
                   ('r', 'lifted', '', 'open', 'task', 0, 1, 'normal'),
                   ('r', 'spent', '', 'open', 'task', 0, 1, 'normal'),
                   ('r', 'acked', '', 'open', 'task', 0, 1, 'normal');
                 INSERT INTO events (ticket_id, name, payload, at) VALUES
                   (1, 'parked', '{\"step\":\"questions\",\"reason\":\"questions\",\"seen\":\"q\",\"logs\":[]}', 5),
                   (2, 'parked', '{\"step\":\"check\",\"reason\":\"ci_missing\",\"seen\":\"no run\",\"logs\":[]}', 6),
                   (3, 'parked', '{\"step\":\"check\",\"reason\":\"ci_failed\",\"seen\":\"red\",\"logs\":[]}', 7),
                   (3, 'unparked', '{\"by\":\"flywheel\"}', 8),
                   (4, 'spend.stopped', '{\"tokens\":9}', 9),
                   (5, 'parked', '{\"step\":\"check\",\"reason\":\"ci_failed\",\"seen\":\"red 1\",\"logs\":[]}', 10),
                   (5, 'parked', '{\"step\":\"wait_ci\",\"reason\":\"ci_failed\",\"seen\":\"red 2\",\"logs\":[\"a.log\",\"b.log\"]}', 11),
                   (5, 'acked', '{\"by\":\"flywheel\"}', 12);
                 INSERT INTO posts (at, sender, addressee, kind, body) VALUES
                   (1, 'owner', 'surveyor', 'note', 'kept');
                 INSERT INTO commitments (role, trigger, text, state, created_at, created_by, fired_post)
                   VALUES ('flywheel', 'x', 'fired', 'fired', 1, 'flywheel', 1);
                 INSERT INTO misses (post_id, kind, by, why, at)
                   VALUES (1, 'context', 'flywheel', 'missing', 1);
                 INSERT INTO owner_writes (post, passkey, signed) VALUES (1, 'key', 1);",
            )
            .unwrap();
        store.migrate().unwrap();
        let parks: Vec<(i64, String, String, i64)> = store
            .parks()
            .unwrap()
            .into_iter()
            .map(|park| (park.ticket.0, park.reason, park.taker, park.since.0))
            .collect();
        assert_eq!(
            parks,
            [
                (1, "questions".into(), "surveyor".into(), 5),
                (2, "ci_missing".into(), "switchyard".into(), 6),
                (4, "spend.stopped".into(), "flywheel".into(), 9),
                // A later ack leaves the stop in force.
                (5, "ci_failed".into(), "flywheel".into(), 10),
            ]
        );
        // The topic carries what the taker needs to act: the step, `seen`,
        // the logs, the count and the commands that end the park.
        let body = store.open_park(TicketId(5)).unwrap().unwrap().body;
        for line in [
            "step: wait_ci",
            "seen: red 2",
            "logs: a.log, b.log",
            "parked with ci_failed: 2 time(s)",
            "ends with: yard unpark t-5, yard answer t-5, yard settle t-5, yard ticket close t-5",
        ] {
            assert!(body.contains(line), "{line}: {body}");
        }
        assert_eq!(store.post(1).unwrap().body, "kept");
        // Rows that reference a post survive the rebuild of `posts`.
        let kept: Vec<i64> = ["commitments", "misses", "owner_writes"]
            .iter()
            .map(|table| {
                let sql = format!("SELECT count(*) FROM {table}");
                store.conn.query_row(&sql, [], |row| row.get(0)).unwrap()
            })
            .collect();
        assert_eq!(kept, [1, 1, 1]);
        let fired: i64 = store
            .conn
            .query_row("SELECT fired_post FROM commitments", [], |row| row.get(0))
            .unwrap();
        assert_eq!(fired, 1);
        // Each has something for `unparked` to close.
        store
            .append_event(TicketId(1), "unparked", &json!({"by": "surveyor"}))
            .unwrap();
        assert_eq!(store.parks().unwrap().len(), 3);
    }

    #[test]
    fn a_backfilled_park_gets_its_taker_from_the_config_once() {
        use crate::ports::clock::fake::FakeClock;
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        let store = Store {
            conn,
            instance: crate::store::next_instance(),
            clock: std::sync::Arc::new(FakeClock::new(Timestamp(1_000))),
            ending: Default::default(),
            runner_up: std::cell::Cell::new(true),
            keep_hosts: std::cell::Cell::new(false),
            routing: Default::default(),
            hints: Default::default(),
            forms: Default::default(),
            redactor: None,
            held: None,
            only_marked: Default::default(),
            branch_heads: None,
            tools_repo: None,
            last_settings: Default::default(),
            activation: None,
            caller: None,
            caller_job: None,
            once_days: 7,
        };
        let all = super::super::MIGRATIONS;
        let upto = all
            .iter()
            .position(|(name, _)| name.ends_with("_parks"))
            .unwrap();
        store.migrate_with(&all[..upto]).unwrap();
        store
            .conn
            .execute_batch(
                "INSERT INTO tickets (repo, title, body, state, kind, internal, created_at, tier) VALUES
                   ('r', 'edit', '', 'open', 'task', 0, 1, 'normal'),
                   ('r', 'red', '', 'open', 'task', 0, 1, 'normal');
                 INSERT INTO events (ticket_id, name, payload, at) VALUES
                   (1, 'parked', '{\"step\":\"check\",\"reason\":\"workflow_edit\",\"seen\":\"w\",\"logs\":[]}', 5),
                   (2, 'parked', '{\"step\":\"check\",\"reason\":\"ci_failed\",\"seen\":\"r\",\"logs\":[]}', 6);",
            )
            .unwrap();
        store.migrate().unwrap();
        let takers = |store: &Store| -> Vec<String> {
            store
                .parks()
                .unwrap()
                .into_iter()
                .map(|p| p.taker)
                .collect()
        };
        assert_eq!(takers(&store), ["switchyard", "flywheel"]);
        // No grant holder: owner. A role's `parks` list moves the other.
        let store = store.with_routing(routing(
            &["surveyor", "flywheel", "switchyard"],
            &[],
            &[("ci_failed", "surveyor")],
        ));
        store.route_backfilled().unwrap();
        assert_eq!(takers(&store), ["owner", "surveyor"]);
        // Once: a later config does not move a park again.
        let store = store.with_routing(routing(&["switchyard"], &["switchyard"], &[]));
        store.route_backfilled().unwrap();
        assert_eq!(takers(&store), ["owner", "surveyor"]);
    }

    #[test]
    fn a_failing_check_card_with_a_long_detail_keeps_its_key_and_the_size_limit() {
        use crate::store::cards::{POST_MAX_BYTES, red_check_key};

        // A card written before a `ci_failed` park stopped sending one.
        let (store, _) = store();
        let id = ticket(&store, "Fix it", &[]).id;
        park(&store, id, "ci_failed", "red");
        let key = red_check_key(id, "aaa");
        let seen = "x".repeat(POST_MAX_BYTES * 2);
        let make = || Card {
            first: "Fix it (t-1) can merge only past a failing check".into(),
            detail: Some(seen.clone()),
            ..Card::default()
        };
        let post = store
            .card_once(PostKind::Alert, OWNER, Some(id), &key, make())
            .unwrap()
            .expect("a new card");
        let detail = post.detail.as_deref().unwrap();
        assert!(
            detail.ends_with(&format!("\ncard: {key}")),
            "the key ends it"
        );
        assert!(post.body.len() + detail.len() <= POST_MAX_BYTES);
        assert_eq!(store.open_card(&key).unwrap(), Some(post.id));
        // Found again: not written twice, and closed when the head changes.
        assert!(
            store
                .card_once(PostKind::Alert, OWNER, Some(id), &key, make())
                .unwrap()
                .is_none()
        );
        store
            .append_event(id, "push.done", &json!({"commit": "bbb"}))
            .unwrap();
        assert!(!store.topic(post.id).unwrap().open);
    }

    #[test]
    fn a_park_with_long_seen_text_keeps_the_post_size_limit() {
        use crate::store::cards::POST_MAX_BYTES;

        let (store, _) = store();
        let id = ticket(&store, "Fix it", &[]).id;
        park(&store, id, "ci_failed", &"y".repeat(POST_MAX_BYTES * 2));
        let root = store.open_park(id).unwrap().unwrap();
        let detail = root.detail.as_deref().unwrap();
        assert!(
            root.body.len() + detail.len() <= POST_MAX_BYTES,
            "{} + {}",
            root.body.len(),
            detail.len()
        );
    }

    #[test]
    fn a_card_the_owner_closed_and_reopened_closes_itself_when_its_cause_ends() {
        let (store, _) = store();
        let key = "host lane-host";
        let post = store
            .card_once(
                PostKind::Alert,
                OWNER,
                None,
                key,
                Card {
                    first: "Lane-host is unreachable".into(),
                    ..Card::default()
                },
            )
            .unwrap()
            .expect("a new card");
        store.close_topic(post.id, OWNER, Some("done")).unwrap();
        assert_eq!(store.open_card(key).unwrap(), None, "closed by the owner");
        store.reopen_topic(post.id, OWNER, None).unwrap();
        assert_eq!(store.open_card(key).unwrap(), Some(post.id), "reopened");
        let closed = store.close_card(key, None, "It is back").unwrap();
        assert!(closed.is_some());
        assert!(!store.topic(post.id).unwrap().open);
    }

    #[test]
    fn a_host_alert_from_before_cards_had_a_detail_is_found_and_closed() {
        use crate::store::cards::host_legacy_prefix;

        let (store, _) = store();
        let old = store
            .new_post(&NewPost {
                sender: "yardd".into(),
                addressee: Some(OWNER.into()),
                kind: PostKind::Alert,
                ticket: None,
                reply_to: None,
                body: "Host lane-host has had no worker for over 600 s (down since 5 ms since \
                       the epoch). If it will not return, `yard host forget lane-host` parks \
                       its tickets."
                    .into(),
            })
            .unwrap();
        let key = "host lane-host";
        assert_eq!(store.open_card(key).unwrap(), None, "only by its words");
        let legacy = host_legacy_prefix("lane-host", false);
        assert_eq!(
            store.open_card_or_legacy(key, Some(&legacy)).unwrap(),
            Some(old.id)
        );
        assert_eq!(
            store
                .open_card_or_legacy(key, Some(&host_legacy_prefix("other", false)))
                .unwrap(),
            None
        );
        store
            .close_card(key, Some(&legacy), "Lane-host is reachable again")
            .unwrap()
            .expect("the old alert closes");
        assert!(!store.topic(old.id).unwrap().open);
    }

    /// `yard park bundle` (section 3b): only a `workflow_edit` park's
    /// taker gets its commit, which is the held head or what a close saves.
    #[test]
    fn a_park_bundle_is_for_the_taker_of_an_open_workflow_edit_park_only() {
        use crate::ports::git::live::bundle::Outgoing;
        let (store, _) = store();
        let store = store.with_routing(routing(&["switchyard", "flywheel"], &["switchyard"], &[]));
        let refused =
            |result: Result<crate::store::ParkCommit, StoreError>| result.unwrap_err().to_string();

        let id = ticket(&store, "Edit the workflow", &[]).id;
        let error = refused(store.park_commit(id, "switchyard", false));
        assert!(error.contains("it is not parked"), "{error}");

        // Another reason, even for its own taker.
        park(&store, id, "ci_failed", "ci red");
        let error = refused(store.park_commit(id, "flywheel", false));
        assert!(error.contains("it is parked ci_failed"), "{error}");
        assert!(error.contains("only a workflow_edit park"), "{error}");
        store
            .append_event(id, crate::dispatcher::UNPARKED, &json!({}))
            .unwrap();

        // A held push: its head, to the branch it was going to.
        let held = json!({"commit": "c1", "branch": "yard/t-1", "paths": [], "permissions": [], "question": null});
        store
            .append_event(id, crate::store::PUSH_HELD, &held)
            .unwrap();
        let payload = json!({"step": "push", "reason": "workflow_edit", "seen": "s", "logs": []});
        store.append_event(id, "parked", &payload).unwrap();
        let got = store.park_commit(id, "switchyard", false).unwrap();
        assert_eq!(got.outgoing, Outgoing::Head);
        assert_eq!(got.held, Some(crate::types::CommitSha("c1".to_string())));
        assert_eq!(got.reference, "refs/heads/yard/t-1");
        for caller in ["flywheel", "owner"] {
            let error = refused(store.park_commit(id, caller, false));
            assert!(
                error.contains("the park's taker is switchyard, not"),
                "{error}"
            );
        }
        // Admin gets any workflow_edit park while roles share yardd's user
        // (D-419-1), and the bundle records admin with the taker beside it.
        let by_admin = store.park_commit(id, "admin", true).unwrap();
        assert_eq!(by_admin.taker, "switchyard");
        let c1 = crate::types::CommitSha("c1".to_string());
        let row = store
            .record_park_bundle(id, &by_admin, &c1, "admin", true)
            .unwrap();
        assert_eq!(row.payload["by"], "admin");
        assert_eq!(row.payload["taker"], "switchyard");

        // It ends for a role once the role has a live token bound to a uid
        // of its own: its sessions are then the role, not admin.
        let bound = |uid| crate::store::NewToken {
            identity: "role:switchyard".to_string(),
            hash: format!("h{uid}"),
            scope: json!({}),
            bind_uid: Some(uid),
            ticket: None,
            claim_gen: None,
            expires_at: None,
        };
        store
            .issue_token(&bound(crate::service::actor::own_uid()), "admin")
            .unwrap();
        assert!(store.park_commit(id, "admin", true).is_ok());
        let own = store
            .issue_token(&bound(crate::service::actor::own_uid() + 1), "admin")
            .unwrap();
        let error = refused(store.park_commit(id, "admin", true));
        assert!(
            error.contains("the park's taker is switchyard, not admin"),
            "{error}"
        );
        assert!(store.park_commit(id, "switchyard", false).is_ok());
        store
            .revoke_tokens(&crate::store::Revoke::Id(own.id), "admin")
            .unwrap();
        assert!(store.park_commit(id, "admin", true).is_ok());

        // A moved park is its new taker's.
        store
            .move_park(
                id,
                "flywheel",
                "switchyard",
                "flywheel holds it now",
                || Ok(()),
            )
            .unwrap();
        let moved = store.park_commit(id, "flywheel", false).unwrap();
        assert!(store.park_commit(id, "switchyard", false).is_err());
        let row = store
            .record_park_bundle(id, &moved, &c1, "flywheel", false)
            .unwrap();
        assert_eq!(row.name, PARK_BUNDLED);
        // An annotation: the park stays the last record.
        assert!(store.parked(id).unwrap());
        assert_eq!(
            last_record(&store.events(id).unwrap()).unwrap().name,
            "parked"
        );

        // Once released, there is nothing to bundle or record.
        store
            .append_event(id, crate::dispatcher::UNPARKED, &json!({}))
            .unwrap();
        let error = refused(store.park_commit(id, "flywheel", false));
        assert!(error.contains("it is not parked"), "{error}");
        let error = store
            .record_park_bundle(id, &moved, &c1, "flywheel", false)
            .unwrap_err()
            .to_string();
        assert!(error.contains("it is not parked"), "{error}");

        // A park moved to another taker, or released and parked again,
        // while the bundle was made: the caller gets nothing recorded.
        let held = json!({"commit": "c1", "branch": "yard/t-1", "paths": [], "permissions": [], "question": null});
        store
            .append_event(id, crate::store::PUSH_HELD, &held)
            .unwrap();
        let payload = json!({"step": "push", "reason": "workflow_edit", "seen": "s", "logs": []});
        store.append_event(id, "parked", &payload).unwrap();
        let read = store.park_commit(id, "switchyard", false).unwrap();
        store
            .move_park(id, "flywheel", "switchyard", "to flywheel", || Ok(()))
            .unwrap();
        let error = store
            .record_park_bundle(id, &read, &c1, "switchyard", false)
            .unwrap_err()
            .to_string();
        assert!(error.contains("the park's taker is flywheel"), "{error}");
        store
            .append_event(id, crate::dispatcher::UNPARKED, &json!({}))
            .unwrap();
        store
            .append_event(id, crate::store::PUSH_HELD, &held)
            .unwrap();
        store.append_event(id, "parked", &payload).unwrap();
        let again = store.park_commit(id, "switchyard", false).unwrap();
        assert_ne!(again.park_seq, read.park_seq);
        let error = store
            .record_park_bundle(id, &read, &c1, "switchyard", false)
            .unwrap_err()
            .to_string();
        assert!(error.contains("its park changed"), "{error}");
        store
            .record_park_bundle(id, &again, &c1, "switchyard", false)
            .unwrap();
        store
            .append_event(id, crate::dispatcher::UNPARKED, &json!({}))
            .unwrap();

        // A close's park: what the close saves, for its ref. With no grant
        // holder the owner takes it, and admin is the owner over SSH.
        let store = store.with_routing(routing(&["flywheel"], &[], &[]));
        let closing = ticket(&store, "Close it", &[]).id;
        let payload =
            json!({"step": "after_merge", "reason": "workflow_edit", "seen": "s", "logs": []});
        store
            .append_event(
                closing,
                crate::store::CLOSE_HELD,
                &json!({"commit": "abc123", "reference": "r", "paths": []}),
            )
            .unwrap();
        store.append_event(closing, "parked", &payload).unwrap();
        let got = store.park_commit(closing, "admin", true).unwrap();
        assert_eq!(got.taker, "owner");
        // The commit the close recorded, not a new snapshot.
        let held = crate::types::CommitSha("abc123".to_string());
        assert_eq!(got.outgoing, Outgoing::Commit(held.clone()));
        assert_eq!(got.held, Some(held));
        assert_eq!(got.reference, format!("refs/yard/closed/{closing}"));
        assert!(store.park_commit(closing, "flywheel", false).is_err());
    }
}
