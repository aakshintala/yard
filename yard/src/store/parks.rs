//! Who takes a park (`docs/design/parks.md`, section 2). The store call that
//! appends `parked` or `spend.stopped` names the taker in the event's `for`
//! and opens a `park` topic from `yardd` to it, in the same transaction;
//! `unparked`, `close.requested` and `park.moved` close the topic.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde_json::Value;

use super::commitments::YARDD;
use super::posts::{CLOSES, COLUMNS, row_post};
use super::{EventRow, Post, PostKind, Store, StoreError};
use crate::ports::job_runner::JobKind;
use crate::types::{TicketId, Timestamp};

/// The event a role appends to hand a park to another taker: `yard park move
/// <ticket> --to <role> --why <text>` handed the park to `to` (a role or
/// `owner`). `{from, to, by, why}`. Refused for a ticket that is not parked.
pub const PARK_MOVED: &str = "park.moved";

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

/// The events the conductor appends after each job's wip save (parks.md
/// section 3): `{commit, after_job}` or, for [`WIP_FAILED`], `{error,
/// after_job}`. After every job but a review, behaviour review or verify (whose
/// strays `worktree.reset` names instead; the stop and `blocked` parks
/// included) the conductor pushes the worktree to `refs/yard/wip/<branch>`: the
/// head when the worktree is clean, else one commit on the head holding its
/// tracked and untracked files (ignored ones left out), made through a temp
/// index so the worktree, its index and the branch do not move. Not `job`, so
/// no step takes it for a job's done record. Like `park.moved`, an annotation:
/// it neither breaks nor joins a no-progress run. With `kept` true, the
/// remote refused the push for a workflow edit and the commit is on yardd's
/// host only, under [`crate::ports::git::kept_ref`].
pub const WIP_SAVED: &str = "wip.saved";
/// The save after `after_job` failed with `error`: the job's result stands and
/// the ticket goes on. Only a lost claim on the append ends the pass.
/// `kept_error` says why yardd could not keep a refused save either.
pub const WIP_FAILED: &str = "wip.failed";

/// Appended by the conductor when a `workflow_edit` park's head did not reach
/// yardd's clone (parks.md section 3b, D-816-1): `{commit, branch, error}`. At
/// a `workflow_edit` park of the push step, `yardd` could not keep the held
/// head in its own clone as `refs/yard/parked/<branch>` (on a remote worker,
/// the head comes as a git bundle over the worker's connection). The park
/// stands, and its `seen` names `yard park bundle` instead. Like `park.moved`,
/// an annotation.
pub const PARKED_SAVE_FAILED: &str = "parked_save.failed";

/// Appended by `yardd` when it deleted a build directory of an idle worktree,
/// keeping the worktree and branch, one record per directory (repos.md sections
/// 3 and 5): `bytes`; `why` (`closed`, `park` or `low disk`; a record from
/// before t-659 may say `parked a day`); `path` (the `park_clean` directory
/// deleted, relative to the worktree; null when the clear deleted none; absent
/// before t-659); `left` (how many listed paths the clear left whole; absent
/// when none). Like `park.moved`, an annotation: it neither breaks nor joins a
/// no-progress run.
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
/// (`ticket.fixes_main`) says it fixes a red main, a red run filed or
/// noted on it (`main_fix.filed`, `main_fix.noted`) names its tests, a host mark
/// (`ticket.marked`) names where it runs, a placement move
/// (`placement.moved`) moves it there, a harness mark
/// (`ticket.not_harness`) names where it does not, a run mark
/// (`ticket.run_marked`) says roles work it by hand, an approval
/// (`second_review.approved`) says a role accepts a head, a wip save records
/// where a job's work is kept, a clear (`build.cleared`) deleted its
/// build output, and a block (`ticket.blocked`), unblock
/// (`ticket.unblocked`), notes change (`ticket.notes`) or priority change
/// (`ticket.priority`) is a role's triage; none is the ticket doing
/// anything, so a park before one stays answerable (t-989). Unblock and
/// notes write no record today; their names are here so one that does is
/// still looked past.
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
        super::MAIN_FIX_FILED,
        super::MAIN_FIX_NOTED,
        super::TICKET_MERGE_HOLD,
        super::TICKET_MARKED,
        "ticket.blocked",
        "ticket.unblocked",
        "ticket.notes",
        "ticket.priority",
        SECOND_REVIEW_APPROVED,
        crate::dispatcher::PLACEMENT_MOVED,
        super::TICKET_NOT_HARNESS,
        super::TICKET_RUN_MARKED,
        super::TICKET_SUMMARY,
        WIP_SAVED,
        WIP_FAILED,
        PARKED_SAVE_FAILED,
        BUILD_CLEARED,
        super::REVIEW_RECEIPT,
        super::REVIEW_RECEIPT_REFUSED,
        super::REVIEW_PASS_FENCED,
        super::REVIEW_ASKED_AGAIN,
        "findings.cause_set",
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

/// What the default table needs from config: the roles in config order, the
/// reasons a role's `parks` list moves to it, and the holders of the
/// `workflows` grant in config order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParkRouting {
    pub roles: Vec<String>,
    /// The roles with a table in `[roles]` or `roles.d`, in name order: the
    /// only ones a card to the owner names (console-api.md, "Alerts a role
    /// acts on"). A built-in name with no table is not one.
    pub set_up: Vec<String>,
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
    /// The role the app's reports go to: `[console] app_reports`. With
    /// none, `yardd` refuses them.
    pub app_reports: Option<String>,
    /// `[alerts]`: the role each alert a role acts on goes to, and when the
    /// owner gets it instead (console-api.md Amendment 15).
    pub alerts: crate::config::Alerts,
    /// `[questions]`: the role a question of each kind parks for.
    pub questions: crate::config::Questions,
    /// Each role's ratifier, as `Config::ratifiers` resolves it (roles.md
    /// section 2b).
    pub ratifiers: BTreeMap<String, String>,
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
    /// Roles `yardd` starts activations for: those with `activations`
    /// on. A role with it off is a long session.
    pub starting: Vec<String>,
    /// `[console] triage`: the role that places threads and opens streams
    /// beside the owner (console-api.md, "Pieces of work and streams").
    pub triage: String,
    /// Each configured repo's triage role as `Config::repo_triage` resolves
    /// it: it triages the repo's imported issues and takes its milestone
    /// asks (order.md section 7). Read it through
    /// [`ParkRouting::repo_triage`].
    pub repo_triage: BTreeMap<String, String>,
    /// Each configured repo's `[repos.<name>] role`: the taker of a park on
    /// a ticket of that repo that no fixed route or `parks` list takes
    /// (parks.md section 2, D-1064-1).
    pub repo_roles: BTreeMap<String, String>,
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
    /// `[roles] sweep_minutes` and `sweep_max_members` (roles.md section 2a).
    pub sweep: crate::config::Sweep,
}

impl Default for ParkRouting {
    /// The routing of a store opened with no config: it knows no role, so
    /// nothing in it is sent to one.
    fn default() -> ParkRouting {
        ParkRouting {
            roles: Vec::new(),
            set_up: Vec::new(),
            parks: BTreeMap::new(),
            workflows: Vec::new(),
            unknown_filer: String::new(),
            yardd_replies_to: None,
            app_reports: None,
            alerts: crate::config::Alerts::default(),
            questions: crate::config::Questions::default(),
            ratifiers: BTreeMap::new(),
            workflow_diff_max_lines: crate::config::DEFAULT_WORKFLOW_DIFF_MAX_LINES,
            unbudgeted: Vec::new(),
            budgeted: Vec::new(),
            starting: Vec::new(),
            triage: String::new(),
            repo_triage: BTreeMap::new(),
            repo_roles: BTreeMap::new(),
            activating: BTreeMap::new(),
            attach_stale_secs: BTreeMap::new(),
            charters: BTreeMap::new(),
            standup: crate::config::Standup::default(),
            sweep: crate::config::Sweep::default(),
        }
    }
}

impl ParkRouting {
    /// The role that triages `repo`'s imported issues, as
    /// `Config::repo_triage` resolved it; `triage` for a repo the config
    /// does not name (D-741-1).
    pub fn repo_triage(&self, repo: &str) -> &str {
        self.repo_triage.get(repo).unwrap_or(&self.triage)
    }

    /// The role that owns `repo`: its `[repos.<name>] role`, else the role
    /// that triages it.
    pub fn repo_role(&self, repo: &str) -> &str {
        match self.repo_roles.get(repo) {
            Some(role) => role,
            None => self.repo_triage(repo),
        }
    }

    /// The taker of a park with `reason` on a ticket of `repo` that
    /// `filed_by` filed (parks.md section 2, D-1064-1), in this order:
    ///
    /// 1. a fixed route: `host_fit` to `[alerts] host`, `workflow_edit` to
    ///    the first holder of the `workflows` grant (`owner` with none);
    /// 2. for `spec_gap`, the filer when it is the repo's role;
    /// 3. the role whose `parks` list holds the reason;
    /// 4. the repo's role, `[repos.<name>] role`.
    ///
    /// A park of a repo the config does not name, which no step above
    /// takes, is the owner's. A `question`'s `[questions]` route is read
    /// before this, in [`Store::park_taker`].
    pub fn taker_in(&self, reason: &str, filed_by: Option<&str>, repo: Option<&str>) -> String {
        let owner = repo.and_then(|repo| self.repo_roles.get(repo));
        match reason {
            // models.md M6: the host's harness refusals are the host
            // role's to cure.
            "host_fit" => return self.alerts.host.first().to_string(),
            // A permission, not a choice of role (identities.md).
            "workflow_edit" => {
                return self
                    .workflows
                    .first()
                    .map_or(super::OWNER, String::as_str)
                    .to_string();
            }
            // review-rounds.md, section 1d: the filer can rule, while it
            // still owns the repo; else the `parks` list and the repo's role
            // decide as for any reason.
            "spec_gap" => {
                if let Some(filer) = filed_by
                    .filter(|filer| owner.is_some_and(|o| o == filer) && self.is_role(filer))
                {
                    return filer.to_string();
                }
            }
            _ => {}
        }
        if let Some(role) = self.parks.get(reason) {
            return role.clone();
        }
        owner.map_or(super::OWNER, String::as_str).to_string()
    }

    /// [`ParkRouting::taker_in`], with a `question` park's `[questions]`
    /// route read first: the role `[questions]` names for the question's
    /// `kind`, then the same rule as any park (`docs/design/pipeline.md`,
    /// section 2). The one routing [`Store::park_taker`] and
    /// `yard config check` share.
    pub fn taker(
        &self,
        reason: &str,
        filed_by: Option<&str>,
        question_kind: Option<&str>,
        repo: Option<&str>,
    ) -> String {
        if reason == "question"
            && let Some(role) = question_kind.and_then(|kind| self.questions.role(kind))
        {
            return role.to_string();
        }
        self.taker_in(reason, filed_by, repo)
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
    name == "parked" || name == crate::dispatcher::SPEND_STOPPED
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
        .take_while(|event| event.name != crate::dispatcher::UNPARKED && event.name != PARK_MOVED)
        .find(|event| event.name == "job.stopped")?
        .payload["by"]
        .as_str()
        .map(str::to_string)
}

/// The reason of a stop event: a `parked` event's `reason`, or the name
/// `spend.stopped`. None for any other event.
pub(crate) fn stop_reason(name: &str, payload: &Value) -> Option<String> {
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

    /// The shape of `ticket` on its repo's pipeline for its kind; on the
    /// built-in one in a store opened with no config.
    pub fn shape(&self, ticket: &super::Ticket) -> crate::conductor::Shape {
        let shape = crate::conductor::Shape::from(ticket);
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
    /// [`crate::conductor::members_at`] words them; `None` when it is at no
    /// group.
    pub fn members_at(&self, ticket: &super::Ticket) -> Result<Option<String>, StoreError> {
        let shape = self.shape(ticket);
        if !shape.pipeline.has_group() || !self.is_claimed(ticket.id)? {
            return Ok(None);
        }
        let events = crate::conductor::event_read::lenient(&self.events(ticket.id)?);
        let facts = crate::conductor::Facts::fold(&events);
        Ok(
            match crate::conductor::place(shape, &facts, None).position {
                crate::conductor::Position::Run(step) => {
                    let running = self.started_jobs(ticket.id)?;
                    crate::conductor::members_at(shape, &facts, step, &running)
                }
                _ => None,
            },
        )
    }

    /// The store with the `[forms.<name>]` and each repo's `split_lines` of `config`.
    pub fn with_forms(mut self, config: &crate::config::Config) -> Store {
        self.forms = config.pipelines.forms.clone();
        self.pipelines = Some((
            config.pipelines.clone(),
            config
                .repos
                .iter()
                .map(|(name, repo)| (name.clone(), repo.pipeline.clone()))
                .collect(),
        ));
        self.split_lines = config
            .repos
            .iter()
            .map(|(name, repo)| (name.clone(), repo.split_lines))
            .collect();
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
        report: crate::conductor::ParkReport,
    ) -> crate::conductor::ParkReport {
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

    /// The role whose own stop `ticket` is stopped by ([`standing_stopper`]).
    pub(super) fn own_stopper(&self, ticket: TicketId) -> Result<Option<String>, StoreError> {
        Ok(standing_stopper(&self.events(ticket)?).map(str::to_string))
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
        // The pattern is in the text, not bound, so that the index of the
        // same condition serves it: it holds only the parks to route.
        let marked = format!(
            "SELECT {COLUMNS} FROM posts r INDEXED BY posts_backfilled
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

    /// The ticket's open park: its newest `park` post. A notice in no
    /// thread is open while the ticket is open and its last stop has no
    /// release after it;
    /// a park thread written before notices went in no thread is open while
    /// nothing has resolved it.
    pub(crate) fn open_park(&self, ticket: TicketId) -> Result<Option<Post>, StoreError> {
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
                    && open_stop(&self.events(ticket)?).is_some()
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
    #[cfg(test)]
    pub(crate) fn old_park_thread(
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
    #[cfg(test)]
    pub(crate) fn old_park_root(&self, ticket: TicketId) -> Result<i64, StoreError> {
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
                            let events = self.events(TicketId(ticket))?;
                            let gone = open_stop(&events).is_none()
                                && events
                                    .iter()
                                    .any(|e| stop_reason(&e.name, &e.payload).is_some());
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
            // The same stop again keeps its park and taker: the event, on
            // the ticket's Activity, is the record of what was seen, and it
            // wakes the taker as the first did. No post is written.
            AfterAppend::Keep => {}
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
                &self.keeping_hosts_of(YARDD, || self.redacted(headline)),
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

    /// The detail of a park topic: the ticket and its title, the reason, the
    /// step, `seen`, the logs, how often it parked with this reason, and
    /// the commands that end it.
    fn park_body(&self, row: &EventRow, reason: &str, count: usize) -> Result<String, StoreError> {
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
    /// `owner`. Appends `park.moved` (`from`, `to`, `by`, `ruling`), resolves
    /// a park thread of old naming the new taker and why, and sends `to` a
    /// notice of the stop in no thread, in one transaction after `guard`.
    /// Refused for a ticket that is not parked. `ruling` is the reason
    /// (console-api.md, "A ruling"): a role must give one, which the CLI
    /// checks; an owner's or admin's move may give none. A record from
    /// before t-1036 holds it as `why`.
    pub fn move_park(
        &self,
        ticket: TicketId,
        to: &str,
        by: &str,
        ruling: Option<&str>,
        guard: impl FnOnce() -> Result<(), String>,
    ) -> Result<EventRow, StoreError> {
        if ruling.is_some_and(|ruling| ruling.trim().is_empty()) {
            return Err(StoreError::BlankWhy);
        }
        let ruling = ruling.map(str::trim);
        let said = ruling.map_or(String::new(), |ruling| format!(": {ruling}"));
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
        if let Some(reason) = self.removed_role(to)? {
            return Err(StoreError::Refused { ticket, reason });
        }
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
        let mut payload = serde_json::json!({
            "from": root.addressee,
            "to": to,
            "by": by,
        });
        if let Some(ruling) = ruling {
            payload["ruling"] = serde_json::Value::String(ruling.to_string());
        }
        // The new taker decides: a stop's `--until` goes with the old one.
        if let Some(trigger) = self.drop_until(ticket)? {
            payload["dropped_until"] = serde_json::Value::String(trigger);
        }
        let row = self.append_event(ticket, PARK_MOVED, &payload)?;
        let text = format!("moved to {to} by {by}{said}");
        self.resolve_park_thread(Some(root.clone()), &text)?;
        let count = events
            .iter()
            .filter(|event| stop_reason(&event.name, &event.payload).as_deref() == Some(&reason))
            .count();
        let detail = self.park_body(&stop, &reason, count)?;
        let mover = match to == super::OWNER {
            true => self.labels()?.label(by).to_string(),
            false => by.to_string(),
        };
        let detail = format!("{detail}\nmoved by {mover}{said}");
        let moved = super::cards::Moved {
            by: by.to_string(),
            why: ruling.unwrap_or_default().to_string(),
            at: self.now(),
        };
        let card = self.park_card(&stop, &reason, to, Some(&moved), detail)?;
        let post = self.yardd_post(
            Some(ticket),
            to,
            PostKind::Park,
            None,
            (&card.body(), card.parked_detail()),
            &card.first,
        )?;
        self.record_park_alert(post.id, &stop)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(row)
    }

    /// `yard ticket mark <ticket> host:<to>` on a ticket placed on `from`
    /// (parks.md section 3, "Moving a placed ticket"; D-199-1). In one
    /// transaction: set the mark, release every claim on the ticket, append
    /// `placement.moved` {`from`, `to`, `by`, `saved`}, and when the ticket
    /// is parked its park stays open with its taker.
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
        match self.move_ticket(ticket, from, to, by, Mover::Mark { from_branch })? {
            LaneMove::Moved(row) => Ok(row),
            LaneMove::NoSave | LaneMove::Ready => {
                unreachable!("only a lane wait move stops for a save or is dry")
            }
        }
    }

    /// `yardd`'s move of `ticket` from `from` to `to` after it waited for a
    /// lane on `from` (parks.md section 3, Moved after a
    /// lane wait): `placement.moved` with `by: "yardd"` and `why:
    /// "lane_wait"`, no host mark, every claim released, all in one
    /// transaction, with no post (console-api.md, What `yardd` posts).
    /// Work the record does not show saved is never given up:
    /// [`LaneMove::NoSave`], and nothing is written.
    pub fn move_after_lane_wait(
        &self,
        ticket: TicketId,
        from: &str,
        to: &str,
    ) -> Result<LaneMove, StoreError> {
        self.move_ticket(ticket, from, to, YARDD, Mover::LaneWait { dry: false })
    }

    /// Whether [`Store::move_after_lane_wait`] would give no work up for
    /// `ticket`: [`LaneMove::Ready`], or [`LaneMove::NoSave`]. Writes nothing,
    /// so the dispatcher can say why a ticket stays before any host is chosen.
    pub fn lane_move_saved(&self, ticket: TicketId, from: &str) -> Result<LaneMove, StoreError> {
        let mover = Mover::LaneWait { dry: true };
        self.move_ticket(ticket, from, "", YARDD, mover)
    }

    fn move_ticket(
        &self,
        ticket: TicketId,
        from: &str,
        to: &str,
        by: &str,
        mover: Mover,
    ) -> Result<LaneMove, StoreError> {
        let from_branch = matches!(mover, Mover::Mark { from_branch: true });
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
        // The dispatcher chose the ticket before this transaction began: a
        // role may have marked, held, blocked, parked or closed it since, and
        // a move then would override that choice.
        if matches!(mover, Mover::LaneWait { .. }) {
            let now = self.ticket(ticket)?;
            let why = if now.state != super::tickets::TicketState::Open {
                Some("it is not open")
            } else if now.host_mark.is_some() {
                Some("a role marked it for a host")
            } else if crate::dispatcher::stopped(&events).is_some() {
                Some("it is parked")
            } else if self.is_held(ticket)? {
                Some("it is held")
            } else if !self.open_blockers(ticket)?.is_empty() {
                Some("it is blocked")
            } else {
                None
            };
            if let Some(why) = why {
                return Err(refuse(format!("{why} now, and a lane wait move leaves it")));
            }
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
                    (None, false) if matches!(mover, Mover::LaneWait { .. }) => {
                        return Ok(LaneMove::NoSave);
                    }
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
        if let Mover::LaneWait { dry: true, .. } = mover {
            return Ok(LaneMove::Ready);
        }
        if let Mover::Mark { .. } = mover {
            self.set_host_mark(ticket, Some(to), by)?;
        }
        self.conn
            .execute("DELETE FROM claims WHERE ticket_id = ?1", [ticket.0])?;
        let mut payload = serde_json::json!({ "from": from, "to": to, "by": by, "saved": saved });
        if let Mover::LaneWait { .. } = mover {
            payload["why"] = serde_json::json!("lane_wait");
        }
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
        // The `placement.moved` event, on the ticket's Activity, is the
        // record of the move: `yardd` posts no note of it (console-api.md,
        // "What `yardd` posts").
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(LaneMove::Moved(row))
    }

    /// Whether `ticket` is parked: its last stop has no release after it, and
    /// its park topic is open. A `tier.set` or `park.moved` after the park
    /// leaves it parked. The check `yard park move` makes.
    pub fn parked(&self, ticket: TicketId) -> Result<bool, StoreError> {
        let events = self.events(ticket)?;
        Ok(open_stop(&events).is_some() && self.open_park(ticket)?.is_some())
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
                "SELECT t.id FROM tickets t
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
    pub(crate) fn park_at(&self, topic: i64) -> Result<Option<Park>, StoreError> {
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
            let events = self.events(ticket)?;
            let Some(stop) = open_stop(&events) else {
                continue;
            };
            let last = &events[stop];
            let Some(reason) = stop_reason(&last.name, &last.payload) else {
                continue;
            };
            let since = run_since(&events, last, &reason);
            let cause = self.stop_cause(last, &reason)?;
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

/// Who moves a placed ticket: a role's mark, or `yardd` after a lane wait.
#[derive(Debug, Clone, Copy)]
enum Mover {
    Mark { from_branch: bool },
    LaneWait { dry: bool },
}

/// What [`Store::move_after_lane_wait`] did.
#[derive(Debug)]
pub enum LaneMove {
    /// Moved: the `placement.moved` row.
    Moved(EventRow),
    /// Not moved: no `wip.saved` follows the last job's end.
    NoSave,
    /// A dry run found nothing to stop the move.
    Ready,
}

#[cfg(test)]
mod old_thread_tests;
#[cfg(test)]
mod tests;
