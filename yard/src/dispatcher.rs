//! The dispatcher: the part of `yardd` that launches conductor passes.
//!
//! Each tick it makes a backup when one is due, fires the commitments whose
//! time has come, reads main's CI for every repo, then, unless launching is paused, launches a pass on its own thread
//! for each ticket that may run:
//!
//! - A ticket this host holds the claim on (in flight, last pass ended in a
//!   wait) runs again once its wait is over. It already holds a lane.
//! - A ticket on the ready list starts while the host has a free lane and
//!   no sweep shares its repo, whatever its repo's main: a red main holds
//!   merges only. The ticket marked as the fix for a red main may take a
//!   lane over the cap a role set, under its worker's `capacity`.
//! - A ticket whose close was requested starts as a ready ticket does, even
//!   with open blockers: the close runs whatever blocks the ticket.
//!
//! None runs while a pass over it is running, while a job of it whose stop
//! failed has not stopped, while a park or a spend stop has no unpark or
//! close request after it, nor, short of a close request, while it has an
//! open blocker, held or not. [`admit`] holds
//! these checks, and `yard run` through `yardd` goes through it too.
//!
//! A pass that ends in an error is not a park: the ticket runs again after
//! the wait, and after `limits.pass_errors` errors in a row it parks with
//! `pass_failed`.

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::json;

use crate::conductor::pipeline::NodeType;
use crate::conductor::{
    ConductorError, Event, Facts, Outcome, ParkReason, ParkReport, Position, Report, Shape, Step,
    Wait, place,
};
use crate::config::Config;
use crate::gauges::Limit;
use crate::ports::clock::Clock;
use crate::ports::github::{BaseCi, main_counted};
use crate::ports::job_runner::JobKind;
use crate::service::{Lanes, ServiceError, Shared, State, holder};
use crate::store::{
    BrakeSpend, Caps, EventRow, Reason, RepoSpends, Store, StoreError, Ticket, TicketKind,
    TicketState, Waiting,
};
use crate::types::{TicketId, Timestamp};

pub mod builds;
mod cpu;
pub mod quota_feed;
pub mod release;
mod waits;
pub use waits::{HeldFor, LaneKey, Refusal, Unplaced, placed_word, wait_waiting};

/// A day, in ms.
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// The role a red check outside `main_checks` alerts.
const FLYWHEEL: &str = "flywheel";

/// Event names that stop a ticket until one of [`RELEASES`] follows.
pub const STOPS: [&str; 2] = ["parked", SPEND_STOPPED];
/// Event names that release a stop: an unpark, or a close request, which
/// must run.
pub const RELEASES: [&str; 2] = [UNPARKED, "close.requested"];
/// Appended when a ticket's spend passes the brake.
pub const SPEND_STOPPED: &str = "spend.stopped";
/// Appended by `yard unpark`: the ticket may run again.
pub const UNPARKED: &str = "unparked";
/// Appended by the Claim step under the claim, before the worktree is made:
/// `{host}`, the host the ticket runs on from then on.
pub const PLACED: &str = "placed";
/// Appended by `yard ticket mark <id> host:<name>` on a placed ticket:
/// `{from, to, by, saved}`, the host it runs on from then on (parks.md
/// section 3, "Moving a placed ticket").
pub const PLACEMENT_MOVED: &str = "placement.moved";
/// The brake needs this many merged tickets before a median means anything.
pub const MIN_MERGED: usize = 3;

/// The tests' pass-error limit: the default, which their configs keep.
#[cfg(test)]
pub(crate) const MAX_ERRORS: u32 = crate::config::Limits::DEFAULT.pass_errors;

/// How long the ref a close saved unmerged work to is kept: 30 days.
pub const SAVED_WORK_KEPT: Duration = Duration::from_secs(30 * 24 * 60 * 60);

pub struct Dispatcher {
    /// The config file in force, which a reload replaces.
    live: crate::config::Live,
    /// The config file as this tick took it from `live`
    /// (`docs/design/settings.md`, "`yard config reload`").
    file: Arc<Config>,
    /// The config in force: `file` with the set values, read again at each
    /// tick (`docs/design/settings.md`).
    config: Config,
    store: Store,
    clock: Arc<dyn Clock>,
    lanes: Arc<dyn Lanes>,
    shared: Arc<Shared>,
    passes: Vec<JoinHandle<()>>,
    /// When the next backup is due, on the clock's monotonic reading: now
    /// when none was tried, `backup_secs` after one written,
    /// `backup_retry_secs` after one that failed.
    next_backup: Option<Duration>,
    /// When the closed wait spans were last deleted, on the same clock.
    last_span_delete: Option<Duration>,
    /// When each repo's issues were last polled, on the same clock.
    last_poll: HashMap<String, Duration>,
    /// The release hold's reads (order.md, Amendment 2026-12-09).
    releases: release::Reads,
    /// Where the once-per-ticket "placed nowhere" line goes; stderr unless a
    /// test takes it.
    unplaced_log: Box<dyn Fn(&str) + Send>,
    /// The `[quota] feed`'s background reader.
    quota_feed: quota_feed::Reader,
}

#[derive(Debug, thiserror::Error)]
pub enum DispatchError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("backup {path}: {source}")]
    Backup {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl Dispatcher {
    pub fn new(
        config: impl Into<crate::config::Live>,
        clock: Arc<dyn Clock>,
        lanes: Arc<dyn Lanes>,
        shared: Arc<Shared>,
    ) -> Result<Dispatcher, StoreError> {
        let live = config.into();
        let file = live.get();
        let store = Store::open_configured(&file, clock.clone())?;
        // A new run of yardd: rows the last left open end where it was last
        // seen (worker.md section 6b).
        store.start_yardd_run()?;
        let dispatcher = Dispatcher {
            live,
            config: crate::settings::in_force(&file, &store)?,
            file,
            store,
            clock,
            lanes,
            shared,
            passes: Vec::new(),
            next_backup: None,
            last_span_delete: None,
            last_poll: HashMap::new(),
            releases: release::Reads::default(),
            unplaced_log: Box::new(|line| eprintln!("{line}")),
            quota_feed: quota_feed::Reader::live(),
        };
        dispatcher.start_releases();
        Ok(dispatcher)
    }

    /// Send the "placed nowhere" lines to `sink` instead of stderr.
    pub fn log_unplaced_to(&mut self, sink: impl Fn(&str) + Send + 'static) {
        self.unplaced_log = Box::new(sink);
    }

    /// Read the `[quota] feed` through `fetch` instead of over HTTP.
    pub fn read_quota_feed_with(&mut self, fetch: quota_feed::Fetch) {
        self.quota_feed = quota_feed::Reader::new(fetch);
    }

    /// Tick forever, `tick_secs` apart. A tick that panics is logged and
    /// the next tick runs as usual.
    pub fn run(mut self) {
        loop {
            match std::panic::catch_unwind(AssertUnwindSafe(|| self.tick())) {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => eprintln!("yardd: dispatcher: {error}"),
                Err(panic) => eprintln!("yardd: dispatcher: a tick panicked: {}", said(&*panic)),
            }
            self.pause(std::thread::sleep);
        }
    }

    /// Wait out `tick_secs`, a second at a time, giving the quota feed's
    /// reader a turn after each: reads start every `[quota] refresh_secs`
    /// and finished ones are stored at once, whatever the tick's length.
    fn pause(&mut self, mut sleep: impl FnMut(Duration)) {
        let tick = Duration::from_secs(self.live.get().service.tick_secs);
        let start = self.clock.monotonic();
        loop {
            let waited = self.clock.monotonic().saturating_sub(start);
            if waited >= tick {
                return;
            }
            sleep(Duration::from_secs(1).min(tick - waited));
            let now = self.clock.monotonic();
            self.quota_feed.turn(&self.store, &self.config.quota, now);
        }
    }

    /// Take the config in force for this tick. After a reload, the store
    /// is opened again under the new config, so what it was given from the
    /// file (park routing, `[owner] once_days`, the tools' repo) is the
    /// file's in force too.
    fn take_config(&mut self) -> Result<(), StoreError> {
        let file = self.live.get();
        if !Arc::ptr_eq(&file, &self.file) {
            self.store = Store::open_configured(&file, self.clock.clone())?;
            self.file = file;
        }
        // A value `yard set` stored since the last tick is in force from
        // this one; a pass started before keeps its own.
        // A store that cannot be read leaves the values of the last tick in
        // force, and the tick says so.
        match crate::settings::in_force(&self.file, &self.store) {
            Ok(config) => {
                if let Err(error) = self.store.set_routing(config.park_routing()) {
                    eprintln!("yardd: taking the set alert routing: {error}");
                }
                self.config = config;
            }
            Err(error) => {
                eprintln!("yardd: reading the set values: {error}; the last tick's are in force")
            }
        }
        Ok(())
    }

    /// Wait for every pass this dispatcher launched to end.
    pub fn settle(&mut self) {
        for pass in self.passes.drain(..) {
            let _ = pass.join();
        }
    }

    /// One look for work. Returns the tickets it launched a pass for.
    pub fn tick(&mut self) -> Result<Vec<TicketId>, DispatchError> {
        self.passes.retain(|pass| !pass.is_finished());
        self.take_config()?;
        // The job slots given in the last tick no longer explain a refusal.
        for host in self
            .config
            .hosts
            .keys()
            .map(String::as_str)
            .chain([crate::store::REVIEW_WORKER])
        {
            self.shared.slots(host).begin_tick();
        }
        let now = self.clock.now();
        let backup = self.backup(now);
        if let Err(error) = self.store.fire_due() {
            eprintln!("yardd: firing timed commitments: {error}");
        }
        if let Err(error) = self.store.idle_close(self.config.idle_close_days()) {
            eprintln!("yardd: closing idle topics: {error}");
        }
        if let Err(error) = self.store.expire_due_permissions() {
            eprintln!("yardd: expiring permission requests past their wait: {error}");
        }
        if let Err(error) = self.store.sweep_uploads() {
            eprintln!("yardd: dropping uploads left an hour: {error}");
        }
        if let Err(error) = self.store.close_token_caps() {
            eprintln!("yardd: closing token-cap cards of past days: {error}");
        }
        self.store.set_runner_up(connected(
            &self.config,
            &self.shared,
            &self.config.service.host,
        ));
        self.activate();
        self.summarise();
        if let Err(error) = self.release_idle_holders() {
            eprintln!("yardd: releasing idle condition holders: {error}");
        }
        if let Err(error) = self.end_harness_waits() {
            eprintln!("yardd: reading the harness waits: {error}");
        }
        if let Err(error) = self.end_fit_parks() {
            eprintln!("yardd: reading the host_fit parks: {error}");
        }
        self.read_main();
        self.read_releases();
        self.sync_issues();
        self.ask_triage();
        self.read_hosts();
        // A harness wait on a host whose worker is not connected cannot be
        // told from a gap: that host's own wait alerts (D-164-2).
        let unread = |name: &str| {
            crate::store::harness_host(name).is_some_and(|host| {
                !connected(&self.config, &self.shared, host)
                    || self.shared.lock().awaiting.contains(host)
            })
        };
        if let Err(error) = self
            .store
            .alert_due_conditions_except(self.config.waits.alert_after_minutes, &unread)
        {
            eprintln!("yardd: alerting wait conditions: {error}");
        }
        let down_now = crate::ports::job_runner::remote::now_ms();
        crate::service::hosts::alert_down(&self.store, &self.config, &self.shared, down_now);
        if let Err(error) = self
            .store
            .alert_owner_quiet(self.config.alerts.owner_after_minutes)
        {
            eprintln!("yardd: sending the owner alerts their role left: {error}");
        }
        let parks = self.config.parks;
        if let Err(error) = self
            .store
            .alert_stale_parks(parks.stale_hours, parks.absent_minutes)
        {
            eprintln!("yardd: sending the owner the parks nobody acts on: {error}");
        }
        self.delete_old_saves(now);
        self.keep_session_log();
        self.delete_old_spans(now);
        self.stop_again();
        self.read_local_gauges();
        if let Err(error) = self.store.yardd_ticked() {
            eprintln!("yardd: recording the tick: {error}");
        }
        self.clear_builds(now);
        let since = self.clock.monotonic();
        self.quota_feed.turn(&self.store, &self.config.quota, since);
        let launched = self.launch();
        self.read_guards();
        backup?;
        Ok(launched?)
    }

    /// Ask `[console] triage` about the bugs the conductor filed that have
    /// no milestone after a day (`docs/design/order.md`, O8; D-531-1).
    fn ask_triage(&self) {
        if let Err(error) = self.store.ask_triage(self.config.triage()) {
            eprintln!("yardd: asking triage about bugs with no milestone: {error}");
        }
    }

    /// End and start activations (`docs/design/roles.md`, section 3) on
    /// `[service] host`'s job runner, while that host is connected.
    fn activate(&self) {
        let host = &self.config.service.host;
        if self.config.activating_roles().is_empty() || !connected(&self.config, &self.shared, host)
        {
            return;
        }
        let result = self
            .lanes
            .activation_jobs()
            .map_err(|error| error.to_string())
            .and_then(|jobs| {
                crate::activations::tick(&self.store, &self.config, &*jobs)
                    .map_err(|error| error.to_string())
            });
        if let Err(error) = result {
            eprintln!("yardd: activations: {error}");
        }
    }

    /// Start, stop and end the console's summary jobs (`docs/design/
    /// console-api.md`, Summarise) on `[service] host`'s job runner, while
    /// that host is connected and a job is queued or running.
    fn summarise(&self) {
        let host = &self.config.service.host;
        match self.store.live_summary_jobs() {
            Ok(live) if live.is_empty() => return,
            Ok(_) => {}
            Err(error) => {
                eprintln!("yardd: summaries: {error}");
                return;
            }
        }
        if !connected(&self.config, &self.shared, host) {
            let now = self.clock.now().0;
            crate::summaries::host_down(&self.store, &self.config, &self.shared, now);
            return;
        }
        let result = self
            .lanes
            .activation_jobs()
            .map_err(|error| error.to_string())
            .and_then(|jobs| {
                crate::summaries::tick(&self.store, &self.config, &*jobs)
                    .map_err(|error| error.to_string())
            });
        if let Err(error) = result {
            eprintln!("yardd: summaries: {error}");
        }
    }

    /// The session log (`docs/design/harness.md`, section 3) of the jobs
    /// this host ran itself: the new events of each, as a worker sends a
    /// lane host's. Then the events past `[session_log] keep_days` go.
    /// A job directory of a closed ticket, merged or not, goes once its
    /// job has ended and its log is stored whole (D21): one not yet whole
    /// stays for a later tick, and a parked ticket is open, so its
    /// directories stay.
    fn keep_session_log(&self) {
        let state = &self.config.jobs.state;
        if let Ok(dirs) = std::fs::read_dir(state) {
            for dir in dirs.flatten() {
                let key = dir.file_name().to_string_lossy().into_owned();
                let whole = match self.read_local_log(&key, &dir.path()) {
                    Ok(whole) => whole,
                    Err(error) => {
                        eprintln!("yardd: storing the session log of {key}: {error}");
                        continue;
                    }
                };
                if whole
                    && self.ticket_closed(&key)
                    && let Err(error) = std::fs::remove_dir_all(dir.path())
                {
                    eprintln!("yardd: removing the job directory {key}: {error}");
                }
            }
        }
        if let Err(error) = self
            .store
            .prune_session_log(self.config.session_log.keep_days)
        {
            eprintln!("yardd: deleting old session log events: {error}");
        }
    }

    /// Whether `key` names a job of a closed ticket.
    fn ticket_closed(&self, key: &str) -> bool {
        crate::worker::key_ticket(key)
            .and_then(|ticket| ticket.strip_prefix("t-")?.parse().ok())
            .and_then(|id| self.store.ticket(TicketId(id)).ok())
            .is_some_and(|ticket| ticket.state == crate::store::TicketState::Closed)
    }

    /// Store the events of the job in `dir` past those stored, unless its
    /// run has ended and so is whole. Returns whether the log is whole: the
    /// job has ended and no event of it is left unstored.
    fn read_local_log(&self, key: &str, dir: &std::path::Path) -> Result<bool, String> {
        let ended = dir.join("exit").is_file();
        let path = dir.join(crate::ports::job_runner::builtin::EVENTS);
        if !path.is_file() || crate::worker::key_kind(key).is_none() {
            // No log to store; a job that wrote none is whole once it ended.
            return Ok(ended && !path.is_file());
        }
        let run = self.store.session_run(key).map_err(|e| e.to_string())?;
        if run.as_ref().is_some_and(|run| run.ended_at.is_some()) {
            return Ok(ended);
        }
        let mut next = self.store.log_next(key).map_err(|e| e.to_string())?;
        loop {
            let (lines, eof) =
                crate::ports::job_runner::builtin::read_events(dir, next, crate::worker::LOG_BATCH)
                    .map_err(|e| e.to_string())?;
            if lines.is_empty() {
                return Ok(ended);
            }
            next = self
                .store
                .log_append(key, next, &lines)
                .map_err(|e| e.to_string())?;
            if eof {
                return Ok(ended);
            }
        }
    }

    /// Once a day, delete the closed rows of `condition_spans`,
    /// `ticket_waits` and `ticket_blocks` older than `[store] wait_days` and
    /// move each report's cut forward (D-158-1, worker.md section 6b, parks.md
    /// section 5a), and the rows of `github_calls` older than
    /// `[store] github_call_days` (D21).
    fn delete_old_spans(&mut self, now: Timestamp) {
        let day = Duration::from_secs(24 * 60 * 60);
        let since = self.clock.monotonic();
        if self.last_span_delete.is_some_and(|last| since < last + day) {
            return;
        }
        let kept = day * self.config.store.wait_days;
        let before = Timestamp(now.0.saturating_sub(kept.as_millis() as i64));
        let pruned = self
            .store
            .prune_condition_spans(before)
            .and_then(|_| self.store.prune_waits(before))
            .and_then(|_| self.store.prune_blocks(before))
            .and_then(|_| {
                let kept = day * self.config.store.github_call_days;
                let before = Timestamp(now.0.saturating_sub(kept.as_millis() as i64));
                self.store.prune_github_calls(before)
            });
        match pruned {
            Ok(_) => self.last_span_delete = Some(since),
            Err(error) => eprintln!("yardd: deleting old wait spans: {error}"),
        }
    }

    /// Delete the refs closes saved unmerged work to, 30 days after each
    /// close, and record each deletion. One that fails is tried next tick.
    fn delete_old_saves(&self, now: Timestamp) {
        let before = Timestamp(now.0.saturating_sub(SAVED_WORK_KEPT.as_millis() as i64));
        let tickets = match self.store.closed_saves_before(before) {
            Ok(tickets) => tickets,
            Err(error) => {
                eprintln!("yardd: reading saved work to delete: {error}");
                return;
            }
        };
        for ticket in tickets {
            let deleted = self
                .lanes
                .delete_closed(ticket)
                .map_err(|e| e.to_string())
                .and_then(|()| {
                    let event = Event::CloseSavedDeleted {
                        reference: crate::ports::git::closed_ref(ticket),
                    };
                    let (name, payload) = event.to_row().map_err(|e| e.to_string())?;
                    self.store
                        .append_event(ticket, &name, &payload)
                        .map(|_| ())
                        .map_err(|e| e.to_string())
                });
            if let Err(error) = deleted {
                eprintln!("yardd: deleting {ticket}'s saved work: {error}");
            }
        }
    }

    /// Sync each repo's issues and tickets, polling the issues every
    /// `[github] issue_poll_secs` (`docs/design/move.md`, section 5). A
    /// poll that fails is tried again when the next one is due. While
    /// launching is paused nothing is polled, so no ticket is made from an
    /// issue before the switch's import maps it (INSTALL.md, "The switch");
    /// the first poll after a resume reads what changed since the last.
    fn sync_issues(&mut self) {
        let every = Duration::from_secs(self.config.github.issue_poll_secs);
        let now = self.clock.monotonic();
        let paused = self.shared.lock().paused;
        for repo in self.config.repos.keys() {
            let poll = !paused
                && self
                    .last_poll
                    .get(repo)
                    .is_none_or(|last| now >= *last + every);
            if poll {
                self.last_poll.insert(repo.clone(), now);
            }
            if let Err(error) = self.lanes.sync_issues(repo, poll) {
                eprintln!("yardd: syncing the issues of {repo}: {error}");
            }
        }
    }

    /// Mark each repo whose main is red, and record each change between red
    /// and green in the store. A repo whose CI is pending or cannot be read
    /// keeps what it had.
    fn read_main(&self) {
        for repo in self.config.repos.keys() {
            let red = match self.lanes.main_ci(repo) {
                Ok(BaseCi::Red) => match self.counted_red(repo, false) {
                    Some(red) => red,
                    None => continue,
                },
                Ok(BaseCi::Green) => false,
                // A check still running is not red (#164), but one that has
                // failed already is read: a counted failure makes main red,
                // and an outside one alerts. With no failed check read, main
                // keeps what it had.
                Ok(BaseCi::Pending) => match self.counted_red(repo, true) {
                    Some(red) => red,
                    None => continue,
                },
                Err(error) => {
                    eprintln!("yardd: reading main of {repo}: {error}");
                    continue;
                }
            };
            let held = match red {
                true => {
                    self.shared.lock().red.insert(repo.clone());
                    0
                }
                false => {
                    // Held merges and heads that waited on what fails on
                    // main both hold `main:<repo>`, closed below.
                    let waiting = match self.store.open_conditions() {
                        Ok(open) => open
                            .iter()
                            .find(|open| open.name == format!("main:{repo}"))
                            .map_or(0, |open| open.tickets.len()),
                        Err(error) => {
                            eprintln!("yardd: reading the main:{repo} condition: {error}");
                            0
                        }
                    };
                    let mut state = self.shared.lock();
                    state.red.remove(repo);
                    waiting.max(state.held.get(repo).map_or(0, |held| held.len()))
                }
            };
            if let Err(error) = self.store.record_main(repo, red) {
                eprintln!("yardd: recording main of {repo}: {error}");
            }
            if let Err(error) = self.keep_main(repo, red) {
                eprintln!("yardd: the main:{repo} condition: {error}");
            }
            // Each read of a green main closes an open red-main thread for
            // it: the turn to green, and at startup one left open. The
            // count of held merges is forgotten only once the thread is
            // closed, so a failed close is retried with it.
            if !red {
                match self.store.close_red_main(repo, held) {
                    Ok(_) => {
                        self.shared.lock().held.remove(repo);
                    }
                    Err(error) => {
                        eprintln!("yardd: closing the red-main thread of {repo}: {error}");
                    }
                }
            }
        }
    }

    /// Whether main of `repo`, which GitHub reads as red, is red by the
    /// checks that count (`docs/design/repos.md`, section 4): a failed check
    /// among `main_checks`, or `required_checks` when that is empty. With
    /// both empty every check counts. Each failed check outside the list
    /// alerts flywheel once per check name a day, naming its run. `None`
    /// when the failed checks cannot be read: main keeps what it had.
    ///
    /// With `pending`, GitHub reads main as still running checks: a repo
    /// that names none keeps what it had, as before, and one that does reads
    /// the checks that have failed, so an outside failure still alerts. With
    /// none failed `None` keeps what main had.
    fn counted_red(&self, repo: &str, pending: bool) -> Option<bool> {
        let Some(settings) = self.config.repos.get(repo) else {
            return (!pending).then_some(true);
        };
        let named = main_counted(&settings.main_checks, &settings.required_checks);
        if named.is_empty() {
            return (!pending).then_some(true);
        }
        let failed = match self.lanes.main_failed(repo) {
            Ok(failed) => failed,
            Err(error) => {
                eprintln!("yardd: reading main's failed checks of {repo}: {error}");
                return None;
            }
        };
        // An adapter that lists no failed check cannot say which failed: the
        // red read stands.
        if failed.is_empty() {
            return (!pending).then_some(true);
        }
        let (inside, outside): (Vec<_>, Vec<_>) =
            failed.iter().partition(|check| named.contains(&check.name));
        let now = self.clock.now().0;
        let day = crate::store::format_at(Timestamp(now - now.rem_euclid(DAY_MS)));
        let day = &day[..10];
        for check in outside {
            // The news first (console-api.md, "First line"); the first line
            // up to the comma is the key that sends it once a day.
            // The names are cut so the first line stays within 140 bytes; the
            // body holds them whole.
            let key = format!(
                "The check `{}` failed on main of {} on {day} (UTC)",
                cut_name(&check.name, 30),
                cut_name(repo, 25)
            );
            let body = format!(
                "{key}, but it does not make main red\n\nThe check `{}` failed on main of \
                 {repo}. The run: {}. It is not in the repo's main_checks, so merges are not \
                 held for it.",
                check.name,
                check.named()
            );
            if let Err(error) = self.store.alert_once(FLYWHEEL, None, &key, &body) {
                eprintln!("yardd: alerting {key}: {error}");
            }
        }
        Some(!inside.is_empty())
    }

    /// Keep `main:<repo>` (`docs/design/parks.md`, section 1). It opens when
    /// a pass waits on the red main: a held merge (`HoldMerges`), or a head
    /// that waits on what fails on main (`main_red`), each holding it for
    /// its ticket. This closes it
    /// when main is green. While main is red it keeps main's failed checks,
    /// read once when main turns red and on every tick while the condition
    /// is open: the condition's alert names them, and so does a brief when
    /// no condition is open. A failed read keeps what was last read, and the
    /// alert waits for a read ([`Store::condition_alert`]).
    fn keep_main(&self, repo: &str, red: bool) -> Result<(), StoreError> {
        let name = format!("main:{repo}");
        if !red {
            self.store.set_main_failed(repo, None)?;
            self.store.condition_close(&name)?;
            return Ok(());
        }
        let open = self.is_open(&name)?;
        let known = self.store.main_failed(repo)?;
        if known.is_none() || open {
            match self.lanes.main_failed(repo) {
                Ok(mut failed) => {
                    // Only the checks that make main red.
                    if let Some(settings) = self.config.repos.get(repo) {
                        let named = main_counted(&settings.main_checks, &settings.required_checks);
                        if !named.is_empty() {
                            failed.retain(|check| named.contains(&check.name));
                        }
                    }
                    let detail = match failed.is_empty() {
                        true => "No failed check is listed.".to_string(),
                        false => format!(
                            "Failed: {}.",
                            failed
                                .iter()
                                .map(crate::ports::github::Check::named)
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                    };
                    self.store.set_main_failed(repo, Some(&detail))?;
                    if open {
                        self.store.condition_detail(&name, Some(&detail))?;
                    }
                    return Ok(());
                }
                Err(error) => {
                    eprintln!("yardd: reading main's failed checks of {repo}: {error}");
                }
            }
        }
        // The condition may have opened since the last read.
        if open && let Some(known) = known {
            self.store.condition_detail(&name, Some(&known))?;
        }
        Ok(())
    }

    /// A ticket that is closed or stopped waits on nothing, and the one
    /// marked as main's fix is not held by its red (unless an earlier-marked
    /// fix still holds its merge, which is a wait on main), nor one that admission
    /// now refuses for another reason (an open blocker, a manual hold; a
    /// requested close runs past both), nor one no longer marked for the
    /// host of a `host:<name>:harness` wait: release each such holder of
    /// every open condition, so a stop or a close by hand, which no pass follows,
    /// still lets a condition close (parks.md section 1: the last waiter to
    /// go closes it).
    fn release_idle_holders(&self) -> Result<(), StoreError> {
        let closing = self.store.close_requested()?;
        for open in self.store.open_conditions()? {
            for id in open.tickets {
                let ticket = self.store.ticket(id)?;
                // A red release run holds as a red main does (order.md,
                // Amendment 2026-12-09).
                let main = open.name.starts_with("main:") || open.name.starts_with("release:");
                // A harness wait is the marked host's: a ticket no longer
                // marked for it waits on it no more (D-164-1).
                let unmarked = crate::store::harness_host(&open.name)
                    .is_some_and(|host| ticket.host_mark.as_deref() != Some(host));
                let idle = ticket.state == TicketState::Closed
                    || unmarked
                    || stopped(&self.store.events(id)?).is_some()
                    || (main && ticket.fixes_main && !self.store.marked_earlier(&ticket)?)
                    || (main
                        && !closing.contains(&id)
                        && (self.store.is_held(id)? || !self.store.open_blockers(id)?.is_empty()));
                if idle {
                    // A ticket let go of a harness wait needs a lane again,
                    // as one whose gap ended does (`end_harness_waits`).
                    if unmarked && ticket.state != TicketState::Closed {
                        resume_harness_wait(&self.store, &self.shared, &open.name, id)?;
                    } else {
                        self.store.condition_release(&open.name, id)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// End each `host:<name>:harness` holder whose gap has gone (D-164-1): the
    /// host reads the holder's step again, as a pick does, under the ticket's
    /// marks as they stand, and a holder with a harness entry to run lets go
    /// on this tick, whatever keeps its pass from starting (a pause, a
    /// backoff, a full host). A host that is not connected, or whose reading
    /// fails, leaves its holders as they are, but for one whose ticket lost a
    /// `not-harness` mark it waited under (D-164-2). A holder that let go needs a
    /// lane again: its admission checks the cap as a start does.
    fn end_harness_waits(&self) -> Result<(), StoreError> {
        for open in self.store.open_conditions()? {
            let Some(host) = crate::store::harness_host(&open.name) else {
                continue;
            };
            let known = connected(&self.config, &self.shared, host)
                && !self.shared.lock().awaiting.contains(host);
            if !known {
                // The host's worker cannot read an entry, but a mark taken
                // off is in yardd's own state: that wait ends now (D-164-2).
                for id in self.store.harness_unmarked(&open.name)? {
                    resume_harness_wait(&self.store, &self.shared, &open.name, id)?;
                }
                continue;
            }
            for (id, kind, tier) in self.store.harness_holders(&open.name)? {
                if self.lanes.harness_gap(id, host, kind, tier) == Some(false) {
                    resume_harness_wait(&self.store, &self.shared, &open.name, id)?;
                }
            }
        }
        Ok(())
    }

    /// End each `host_fit` park (models.md M6) once the connected host the
    /// ticket is placed on can run an entry of every step of it: a `host:`
    /// mark moved it to a host that fits, or a config change made its host
    /// fit.
    fn end_fit_parks(&self) -> Result<(), StoreError> {
        let mut fits = HashMap::new();
        for ticket in self.store.list_tickets()? {
            if ticket.state != TicketState::Open {
                continue;
            }
            let events = self.store.events(ticket.id)?;
            let park = events.iter().rev().find(|event| event.name == "parked");
            let host_fit = park.is_some_and(|park| park.payload["reason"] == "host_fit");
            if stopped(&events) != Some("parked") || !host_fit {
                continue;
            }
            let parked_at = park.map(|park| park.seq);
            let host =
                pinned(&events, &self.config).unwrap_or_else(|| self.config.service.host.clone());
            let known = self.config.hosts.contains_key(&host)
                && connected(&self.config, &self.shared, &host)
                && !self.shared.lock().awaiting.contains(&host);
            let tiers = self.tiers(&ticket)?;
            if !known || self.fit_of(&mut fits, &ticket, tiers, &host) != Fit::Fits {
                continue;
            }
            // The park read above may have been released and replaced since:
            // the same one must still stand inside the unpark's transaction.
            const GONE: &str = "the host_fit park it read is gone";
            let still = || {
                let events = self.store.events(ticket.id).map_err(|e| e.to_string())?;
                let last = events.iter().rev().find(|event| event.name == "parked");
                match stopped(&events) == Some("parked") && last.map(|park| park.seq) == parked_at {
                    true => Ok(()),
                    false => Err(GONE.to_string()),
                }
            };
            match self.store.unpark(ticket.id, crate::store::YARDD, still) {
                Ok(_) => {}
                Err(StoreError::Refused { reason, .. }) if reason == GONE => {}
                Err(error) => {
                    eprintln!("yardd: ending {}'s host_fit park: {error}", ticket.id);
                }
            }
        }
        Ok(())
    }

    /// Keep `host:<name>` for each host in `[hosts]` (`docs/design/parks.md`,
    /// section 1): open while its worker is not connected and a ticket
    /// pinned there waits, which is every open one it is placed on that is
    /// not parked, whether or not its claim is live; closed once it is
    /// connected.
    fn read_hosts(&self) {
        let mut pinned_to: BTreeMap<String, Vec<TicketId>> = BTreeMap::new();
        match self.store.list_tickets() {
            Ok(tickets) => {
                for ticket in tickets {
                    if ticket.state != TicketState::Open {
                        continue;
                    }
                    let Ok(events) = self.store.events(ticket.id) else {
                        continue;
                    };
                    if stopped(&events).is_some() {
                        continue;
                    }
                    if let Some(on) = pinned(&events, &self.config) {
                        pinned_to.entry(on).or_default().push(ticket.id);
                    }
                }
            }
            Err(error) => {
                eprintln!("yardd: reading tickets for the host conditions: {error}");
                return;
            }
        }
        for host in self.config.hosts.keys() {
            let name = format!("host:{host}");
            let kept = match connected(&self.config, &self.shared, host) {
                true => self.store.condition_close(&name).map(|_| ()),
                false => {
                    let waiting = pinned_to.remove(host).unwrap_or_default();
                    match waiting.is_empty() && !matches!(self.is_open(&name), Ok(true)) {
                        true => Ok(()),
                        false => self.store.condition_set(&name, &waiting, None),
                    }
                }
            };
            if let Err(error) = kept {
                eprintln!("yardd: the {name} condition: {error}");
            }
        }
    }

    /// Keep each `quota:<step>` condition (`docs/design/models.md`, section
    /// 4) from this tick's launch: its holders are the ready tickets it kept
    /// from launching, `skipped`, and those in flight, or at work now, that a
    /// pass left waiting on it. What it names is every holder's providers,
    /// not the last to write. Opened by the first ticket skipped; closed,
    /// with the clearing note when it alerted, on the tick where none is.
    fn keep_quota(
        &self,
        skipped: &BTreeMap<String, Vec<(TicketId, Vec<String>)>>,
        in_flight: &BTreeSet<TicketId>,
    ) -> Result<(), StoreError> {
        let open = self.store.open_conditions()?;
        let mut names: BTreeSet<String> = open
            .iter()
            .filter(|open| open.name.starts_with("quota:"))
            .map(|open| open.name.clone())
            .collect();
        names.extend(skipped.keys().map(|kind| format!("quota:{kind}")));
        for name in names {
            let kind = name.trim_start_matches("quota:");
            let ready = skipped.get(kind).map_or(&[][..], Vec::as_slice);
            // One transaction reads the holders it keeps: a pass that holds
            // the condition between the snapshot above and this write is
            // neither dropped nor closed over, and keeps its own reasons.
            self.store.quota_keep(&name, ready, |id| {
                in_flight.contains(&id) || self.at_work(id)
            })?;
        }
        Ok(())
    }

    /// Keep `fit:<step>` (models.md M6): open with the ready tickets no host
    /// fits whose first step no host can run is `step`, naming each host and
    /// why; closed once no ticket waits on it.
    fn keep_fit(
        &self,
        unfit: &BTreeMap<String, Vec<(TicketId, Vec<String>)>>,
    ) -> Result<(), StoreError> {
        for open in self.store.open_conditions()? {
            if let Some(step) = open.name.strip_prefix("fit:")
                && !unfit.contains_key(step)
            {
                self.store.condition_close(&open.name)?;
            }
        }
        for (step, tickets) in unfit {
            let ids: Vec<TicketId> = tickets.iter().map(|(id, _)| *id).collect();
            let mut lines: Vec<&str> = Vec::new();
            for line in tickets.iter().flat_map(|(_, why)| why) {
                if !lines.contains(&line.as_str()) {
                    lines.push(line);
                }
            }
            let detail = lines.join("; ");
            self.store
                .condition_set(&format!("fit:{step}"), &ids, Some(&detail))?;
        }
        Ok(())
    }

    /// `ticket`'s tiers now, as its passes read them.
    fn tiers(&self, ticket: &Ticket) -> Result<Tiers, StoreError> {
        let events: Vec<Event> = self
            .store
            .events(ticket.id)?
            .iter()
            .filter_map(|row| Event::from_row(row).ok())
            .collect();
        let facts = Facts::fold(&events);
        let tier = facts.tier(ticket.tier);
        // A diagnosis a role ran again walks the `deep` list (D-155-1).
        let diagnose = match facts.diagnose_deep {
            true => crate::types::Tier::Deep,
            false => tier,
        };
        Ok(Tiers { tier, diagnose })
    }

    /// Whether `host` can run an entry of every step of `ticket`'s pipeline,
    /// by each step's list, the host's harness refusals and the ticket's
    /// marks, and the first step it cannot when it cannot; quota is not read
    /// (models.md M6). A read that fails is [`Fit::Unread`], never a fit.
    /// Each answer is kept in `fits` for the tick.
    fn fit_of(
        &self,
        fits: &mut HashMap<String, Fit>,
        ticket: &Ticket,
        tiers: Tiers,
        host: &str,
    ) -> Fit {
        let diagnoses = Shape::from(ticket).diagnoses();
        // Dispatch stops are read for the step the ticket is at, under the
        // node its pipeline runs it as; the others do not hold it.
        let target = self.stop_target(ticket);
        for kind in PIPELINE
            .into_iter()
            .filter(|kind| *kind != JobKind::Diagnose || diagnoses)
        {
            let tier = tiers.of(kind);
            let node = match &target {
                Ok(Some((step, node))) if *step == kind => Some(node.as_str()),
                _ => None,
            };
            let key = format!(
                "{host}\n{}\n{kind}\n{tier:?}\n{:?}\n{node:?}",
                ticket.repo, ticket.not_harness
            );
            let fit = *fits.entry(key).or_insert_with(|| {
                match self.lanes.harness_gap(ticket.id, host, kind, tier) {
                    Some(true) => Fit::Gap(kind),
                    Some(false) if target.is_err() => Fit::Unread,
                    Some(false) => match node {
                        Some(node) => self.stop_fit(ticket, host, kind, tier, node),
                        None => Fit::Fits,
                    },
                    None => Fit::Unread,
                }
            });
            if fit != Fit::Fits {
                return fit;
            }
        }
        Fit::Fits
    }

    /// The kind and pipeline node of the model job `ticket` runs next, which
    /// a dispatch stop is read for; `None` where its step runs no model job.
    /// A review or verify is under the node its configured pipeline runs it
    /// as, as the conductor records a stop (`Pipeline::reviewer_node`).
    fn stop_target(&self, ticket: &Ticket) -> Result<Option<(JobKind, String)>, StoreError> {
        let events: Vec<Event> = self
            .store
            .events(ticket.id)?
            .iter()
            .filter_map(|row| Event::from_row(row).ok())
            .collect();
        let facts = Facts::fold(&events);
        let shape = self.config.shape(ticket);
        let step = match place(shape, &facts, None).position {
            Position::Run(step) | Position::Wait { step, .. } => step,
            _ => return Ok(None),
        };
        Ok(match step {
            Step::Review => {
                let node = shape.pipeline.reviewer_node(shape, &facts, false);
                let kind = match shape.pipeline.node(&node).map(|node| node.kind) {
                    Some(NodeType::Review(crate::store::ReviewKind::Behaviour)) => {
                        JobKind::Behaviour
                    }
                    _ => JobKind::Review,
                };
                Some((kind, node))
            }
            Step::Verify => Some((
                JobKind::Verify,
                shape.pipeline.verify_node(&facts).to_string(),
            )),
            Step::Claim | Step::Questions => Some((JobKind::Questions, "questions".to_string())),
            Step::Diagnose => Some((JobKind::Diagnose, "diagnose".to_string())),
            Step::Build => Some((JobKind::Build, "build".to_string())),
            Step::Fix => Some((JobKind::Fix, "fix".to_string())),
            _ => None,
        })
    }

    /// Whether dispatch stops on `host` (models.md, amendment 2026-12-11)
    /// leave `ticket` an entry of its `kind` list at `tier` there, under the
    /// pipeline node `node`: [`Fit::Stopped`] when they keep every entry out
    /// that the host and marks allow. Quota is not read, as for a harness gap.
    fn stop_fit(
        &self,
        ticket: &Ticket,
        host: &str,
        kind: JobKind,
        tier: crate::types::Tier,
        node: &str,
    ) -> Fit {
        // A review, behaviour or verify that review trust sends to the review
        // worker runs there whichever host holds the ticket, so a stop of it
        // is no reason to place the ticket elsewhere.
        if matches!(kind, JobKind::Review | JobKind::Behaviour | JobKind::Verify)
            && self.store.review_trusted().unwrap_or(true)
        {
            return Fit::Fits;
        }
        let stopped = match self.store.dispatch_stopped(host, node) {
            Ok(stopped) if stopped.is_empty() => return Fit::Fits,
            Ok(stopped) => stopped,
            Err(_) => return Fit::Unread,
        };
        let quota = crate::ports::job_runner::QuotaView {
            stopped,
            ..Default::default()
        };
        match self.lanes.fit_pick(ticket.id, host, kind, tier, &quota) {
            Some(pick) if pick.chosen.is_none() => Fit::Stopped(kind),
            Some(_) => Fit::Fits,
            None => Fit::Unread,
        }
    }

    /// Why each of `hosts` can run no entry of the step it cannot: the host,
    /// that step and each entry it passes over, with why.
    fn unfit_why(
        &self,
        ticket: &Ticket,
        tiers: Tiers,
        hosts: &[(String, JobKind)],
        quota: &crate::ports::job_runner::QuotaView,
    ) -> Vec<String> {
        hosts
            .iter()
            .map(|(host, step)| {
                let skipped = self
                    .lanes
                    .fit_pick(ticket.id, host, *step, tiers.of(*step), quota)
                    .map(|pick| pick.skipped)
                    .unwrap_or_default();
                let entries: Vec<String> = skipped
                    .iter()
                    .map(|(entry, why)| format!("{entry} ({why})"))
                    .collect();
                match entries.is_empty() {
                    true => format!("{host}: {step}: no entry it can run"),
                    false => format!("{host}: {step}: {}", entries.join(", ")),
                }
            })
            .collect()
    }

    /// Whether `id` has a pass running now or holds a claim on a host: it
    /// was not in this tick's snapshot of the held tickets, but it is no
    /// ticket that went away, so a condition it holds keeps it. A read that
    /// fails says yes.
    fn at_work(&self, id: TicketId) -> bool {
        self.shared.lock().running.contains(&id)
            || self.config.hosts.keys().any(|host| {
                self.store
                    .held_by(&holder(host))
                    .map_or(true, |held| held.contains(&id))
            })
    }

    /// Read the disks and memory of each host that runs in this process,
    /// as a worker reads its own for its heartbeat. Off in tests, which set
    /// a host's reading themselves.
    fn read_local_gauges(&self) {
        if !self.shared.reads_local_gauges() {
            return;
        }
        let _disk = self.shared.disk.lock().unwrap_or_else(|e| e.into_inner());
        for (name, host) in &self.config.hosts {
            if !self.config.remote(name) {
                let gauges = host.guards().read(&self.config.worktrees);
                self.shared.slots(name).set_gauges(Some(gauges));
            }
        }
    }

    /// Keep `host:<name>:disk`, `host:<name>:memory` and `host:<name>:cpu`
    /// (repos.md section 5 and Amendment 2026-12-12; D-180-1): open once
    /// work waited on a limit the host is past, with the tickets placed on
    /// the host that it held; closed once the host is back within the
    /// limit. A host past a limit that nothing waited on opens no record.
    /// Each host's CPU pressure is sampled for `GET /api/system`.
    fn read_guards(&self) {
        for name in self.config.hosts.keys() {
            let slots = self.shared.slots(name);
            self.sample_cpu_pressure(name);
            for limit in Limit::ALL {
                let condition = limit.condition(name);
                let kept = match slots.passed(limit) {
                    None => {
                        slots.clear_guarded(limit);
                        self.store.condition_close(&condition).map(drop)
                    }
                    Some(why) => match slots.guarded(limit) {
                        None => Ok(()),
                        Some(held) => self.waiting_on(name, &held).and_then(|tickets| {
                            self.store.condition_set(&condition, &tickets, Some(&why))
                        }),
                    },
                };
                if let Err(error) = kept {
                    eprintln!("yardd: the {condition} condition: {error}");
                }
            }
        }
    }

    /// Of `held`, the tickets still open, not stopped and placed on `host`.
    fn waiting_on(
        &self,
        host: &str,
        held: &BTreeSet<TicketId>,
    ) -> Result<Vec<TicketId>, StoreError> {
        let mut waiting = Vec::new();
        for id in held {
            if self.store.ticket(*id)?.state != TicketState::Open {
                continue;
            }
            let events = self.store.events(*id)?;
            if stopped(&events).is_none() && pinned(&events, &self.config).as_deref() == Some(host)
            {
                waiting.push(*id);
            }
        }
        Ok(waiting)
    }

    fn is_open(&self, name: &str) -> Result<bool, StoreError> {
        Ok(self
            .store
            .open_conditions()?
            .iter()
            .any(|open| open.name == name))
    }

    /// Try again to stop the jobs of each ticket whose stop failed, whatever
    /// the ticket's state, unless a pass over it runs. Each job keeps its
    /// build slot until its stop succeeds.
    /// Only the jobs whose stop failed are stopped again, and not while the
    /// host's worker has not registered: its reservation is still deciding
    /// which jobs hold slots.
    fn stop_again(&self) {
        let state = self.shared.lock().clone();
        let mut by_ticket: BTreeMap<TicketId, Vec<String>> = BTreeMap::new();
        for (key, id) in state.unstopped {
            by_ticket.entry(id).or_default().push(key);
        }
        // A ticket whose jobs could not be listed has no keys: all of them.
        for id in &state.unlisted {
            by_ticket.remove(id);
        }
        let unlisted = state.unlisted.iter().map(|id| (*id, None));
        let keyed = by_ticket
            .iter()
            .map(|(id, keys)| (*id, Some(keys.as_slice())));
        for (id, keys) in unlisted.chain(keyed) {
            let host = crate::service::ticket_host(&self.store, &self.config, id)
                .unwrap_or_else(|_| self.config.service.host.clone());
            if state.awaiting.contains(&host) {
                continue;
            }
            // The mark and its host go in together, so status and admission
            // count the stop on the host that holds the jobs.
            let marked = {
                let mut state = self.shared.lock();
                let marked = state.running.insert(id);
                if marked {
                    state.on_host.insert(id, host);
                }
                marked
            };
            if marked {
                stop_jobs(&*self.lanes, &self.shared, id, keys);
            }
        }
    }

    fn launch(&mut self) -> Result<Vec<TicketId>, StoreError> {
        for host in self.config.hosts.keys() {
            apply_caps(&self.store, &self.config, &self.shared, host)?;
        }
        apply_review_job_cap(&self.shared);
        let state = self.shared.lock().clone();
        // Held tickets run on the host that holds them; ready ones are
        // placed below; a requested close drops the claim and may have open
        // blockers, so it can be in neither list, and runs where it is
        // placed. A ticket in two lists is let in once: only its first
        // entry is kept, because a quick pass can end before the second
        // entry is judged, and `admit` would then let it in again.
        let mut candidates: Vec<(TicketId, Option<String>)> = Vec::new();
        // The held tickets that wait for a lane (unparked, or let go of a
        // harness wait) and the ready ones, in the order lanes go to them.
        let mut waiting: Vec<(TicketId, Option<String>)> = Vec::new();
        // The held tickets that take a lane: their waits hold one.
        let mut taking: BTreeSet<TicketId> = BTreeSet::new();
        for host in self.config.hosts.keys() {
            for id in self.store.held_by(&holder(host))? {
                match standing(&self.store, id)? == Standing::Taking
                    && !state.harness_resumed.contains(&id)
                {
                    true => {
                        taking.insert(id);
                        candidates.push((id, Some(host.clone())));
                    }
                    false => waiting.push((id, Some(host.clone()))),
                }
            }
        }
        // In start order (`docs/design/order.md`, section 3).
        let ready = self.store.ready_ordered()?;
        waiting.extend(ready.iter().map(|(ticket, _)| (ticket.id, None)));
        let ordered = self.lane_order(waiting, &ready)?;
        let keys: BTreeMap<TicketId, LaneKey> =
            ordered.iter().map(|(id, _, key)| (*id, *key)).collect();
        candidates.extend(ordered.into_iter().map(|(id, host, _)| (id, host)));
        let closing = self.store.close_requested()?;
        candidates.extend(closing.iter().map(|id| (*id, None)));
        let mut medians = Medians::new();
        let mut launched = Vec::new();
        let mut unplaced = std::collections::BTreeMap::new();
        // A ticket placed on a host that left `[hosts]` waits, whether it
        // holds a claim, is blocked or is a candidate below. One whose repo
        // the config does not name can never run (repos.md, S2).
        for ticket in self.store.list_tickets()? {
            if ticket.state != TicketState::Open {
                continue;
            }
            if !self.config.repos.contains_key(&ticket.repo) {
                let why = format!("repo {} is not in the config", ticket.repo);
                unplaced.insert(ticket.id, (ticket.repo.clone(), why));
                continue;
            }
            if let Some(on) = placed(&self.store.events(ticket.id)?)
                .filter(|on| !self.config.hosts.contains_key(*on))
            {
                unplaced.insert(
                    ticket.id,
                    (ticket.repo.clone(), not_in_hosts(ticket.id, on)),
                );
            }
        }
        let now = self.clock.monotonic();
        // Launching reads `critical` as out: a ticket not yet in flight does
        // not start on a provider kept for those that are (models.md, section 3).
        // A ticket with a job already started is in flight, and is read with
        // `critical` passing, as its conductor reads it.
        let in_flight_quota = self.store.quota_view(&self.config.quota)?;
        let quota = in_flight_quota.clone().launching();
        let mut out_of_quota_skipped: BTreeMap<String, Vec<(TicketId, Vec<String>)>> =
            BTreeMap::new();
        // The ready tickets no host fits, by the first step none can run,
        // each with why each host cannot (models.md M6); and the fit of each
        // host to a step, read once this tick.
        let mut unfit_tickets: BTreeMap<String, Vec<(TicketId, Vec<String>)>> = BTreeMap::new();
        let mut fits: HashMap<String, Fit> = HashMap::new();
        let in_flight: BTreeSet<TicketId> = candidates
            .iter()
            .filter(|(_, host)| host.is_some())
            .map(|(id, _)| *id)
            .collect();
        let mut seen = BTreeSet::new();
        let mut starting = Vec::new();
        // The tickets with a pass at work or a model job running: each
        // records its own waits, and has no row of the dispatcher's
        // (worker.md section 6b).
        let busy: BTreeSet<TicketId> = state
            .running
            .iter()
            .copied()
            .chain(running_jobs(&self.config, &self.shared))
            .collect();
        // Per host, the last ticket in lane order this tick let in to a lane:
        // one refused a lane on that host after it was outranked by it.
        let mut lane_given: BTreeMap<String, (TicketId, LaneKey)> = BTreeMap::new();
        // Why each ticket waits, written once the scan ends.
        let mut rows: Vec<(TicketId, Option<Waiting>)> = Vec::new();
        // A store error ends the scan, not the start of the tickets already
        // let in: each holds a running mark that only its pass clears.
        let scanned = (|| -> Result<(), StoreError> {
            // A parked, held or blocked ticket waits on no limit: it has no
            // row, and a pause gives it none. Launching paused is the first
            // refusal admission meets, so it comes before a host's.
            let paused_row = |id: TicketId| -> Result<Option<Waiting>, StoreError> {
                Ok(match stands_down(&self.store, id, closing.contains(&id))? {
                    true => None,
                    false => Some(Waiting::new(Reason::Paused).holding(taking.contains(&id))),
                })
            };
            for (id, mut host) in candidates {
                if !seen.insert(id) {
                    continue;
                }
                let ticket = self.store.ticket(id)?;
                if ticket.state == TicketState::Closed
                    || !self.config.repos.contains_key(&ticket.repo)
                {
                    continue;
                }
                let is_ready = ready.iter().any(|(ready, _)| ready.id == id);
                // A pass that ended in a wait keeps the row it opened until
                // the time set for its retry, whatever is refused meanwhile
                // (worker.md section 6b).
                let backing_off = state.not_before.get(&id).is_some_and(|at| *at > now);
                let pinned = match host {
                    Some(_) => None,
                    None => pinned(&self.store.events(id)?, &self.config),
                };
                match pinned {
                    // Its host left the config: it waits, as on a host that is
                    // down, and is never run here instead.
                    Some(on) if !self.config.hosts.contains_key(&on) => {
                        let why = not_in_hosts(id, &on);
                        if !backing_off {
                            let row = match state.paused {
                                true => paused_row(id)?,
                                false => Some(Waiting::new(Reason::Host).on(&on).detail(&why)),
                            };
                            rows.push((id, row));
                        }
                        unplaced.insert(id, (ticket.repo.clone(), why));
                        continue;
                    }
                    // A close of a placed ticket runs where it is placed, whether
                    // or not any host could place it anew.
                    Some(_) if closing.contains(&id) => {}
                    // A ready ticket that is already placed runs where it is
                    // placed; one no connected host lists is unplaced all the
                    // same.
                    _ if is_ready => {
                        let tiers = self.tiers(&ticket)?;
                        // Fit offers a ticket to a host (models.md M6). A ticket
                        // already placed runs where it is, to park `host_fit` at
                        // the step its host refuses; a close needs no model.
                        let judged = pinned.is_none() && !closing.contains(&id);
                        let mut unfit = |host: &str| match judged {
                            true => self.fit_of(&mut fits, &ticket, tiers, host),
                            false => Fit::Fits,
                        };
                        let placed = placement(
                            &self.store,
                            &self.config,
                            &self.shared,
                            &ticket,
                            &mut unfit,
                        )?;
                        if let Err(Unplaced::NoFit { hosts }) = &placed
                            && let Some(step) = hosts
                                .iter()
                                .map(|(_, step)| *step)
                                .min_by_key(|step| pipeline_rank(*step))
                        {
                            let why = self.unfit_why(&ticket, tiers, hosts, &quota);
                            unfit_tickets
                                .entry(step.to_string())
                                .or_default()
                                .push((id, why));
                        }
                        match placed {
                            Ok(chosen) if pinned.is_none() => host = Some(chosen),
                            Ok(_) => {}
                            Err(why) => {
                                let placed = keys.get(&id).is_some_and(|key| !key.unplaced);
                                if !backing_off {
                                    let row = match state.paused {
                                        true => paused_row(id)?,
                                        false => Some(why.waiting(placed)),
                                    };
                                    rows.push((id, row));
                                }
                                unplaced.insert(id, (ticket.repo.clone(), why.to_string()));
                                continue;
                            }
                        }
                    }
                    _ => {}
                }
                // A marked ticket that holds a claim is no ready ticket, so
                // placement says nothing of it: its host is down, or the mark
                // now bars the host it is held on.
                if !is_ready
                    && !closing.contains(&id)
                    && let Some(marked) = &ticket.host_mark
                {
                    let on = host.as_deref().unwrap_or(&self.config.service.host);
                    let down = on == marked
                        && (!connected(&self.config, &self.shared, on)
                            || state.awaiting.contains(on));
                    let why = match mark_bars(&self.config, &self.shared, &ticket, on, false) {
                        Some(bar) => Some(bar),
                        None if down => Some("down".to_string()),
                        None => None,
                    };
                    if let Some(why) = why {
                        let why = format!("held for host {marked}: {why}");
                        unplaced.insert(id, (ticket.repo.clone(), why));
                    }
                }
                // In backoff or paused, nothing starts; the unplaced list above
                // stays current. A ticket in backoff keeps the row its pass
                // wrote; one paused past its retry time waits on the pause.
                if backing_off {
                    continue;
                }
                if state.paused {
                    rows.push((id, paused_row(id)?));
                    continue;
                }
                // A ready ticket none of whose next steps' lists has quota to run
                // is not launched: no pass, no lane (`docs/design/models.md`,
                // section 4).
                if is_ready && !closing.contains(&id) {
                    let events = self.store.events(id)?;
                    let on = host.as_deref().unwrap_or(&self.config.service.host);
                    let started = self.store.jobs(id)?.iter().any(crate::store::Job::started);
                    let view = if started { &in_flight_quota } else { &quota };
                    if let Some((kind, out)) = self.out_of_quota(view, &ticket, &events, on) {
                        let waiting = Waiting::new(Reason::NoModel)
                            .on(on)
                            .cause(kind.to_string())
                            .detail(out.join("; "));
                        rows.push((id, Some(waiting)));
                        out_of_quota_skipped
                            .entry(kind.to_string())
                            .or_default()
                            .push((id, out));
                        continue;
                    }
                }
                let admitted = admission(
                    &self.store,
                    &self.config,
                    &*self.lanes,
                    &self.shared,
                    id,
                    host.as_deref(),
                    &mut medians,
                )?;
                if let Err(why) = &admitted
                    && !closing.contains(&id)
                    && !matches!(why, Refusal::PassRunning(_))
                {
                    // Its own pass, running, records its own waits.
                    let row = self.refusal_row(why, id, &keys, &lane_given, taking.contains(&id));
                    rows.push((id, row));
                }
                if let Ok(on) = &admitted
                    && !closing.contains(&id)
                {
                    if let Some(key) = keys.get(&id) {
                        lane_given.insert(on.clone(), (id, *key));
                    }
                    // Let in with nothing holding it. The wait its last pass
                    // ended in is over: a ticket holding a lane has no row
                    // while its pass runs (it opens its own if it waits
                    // again, and a job it starts is no wait), and one that
                    // took no lane waits on the tick until its job starts,
                    // now holding one.
                    rows.push((id, admitted_row(&self.store, id, on)?));
                }
                if let Err(why) = admitted {
                    let why = why.to_string();
                    // A ready ticket, or one held and waiting after an unpark,
                    // marked for a host that cannot take it now (its lanes are
                    // full) says so, as one placed nowhere does.
                    let waiting = is_ready || standing(&self.store, id)? == Standing::Waiting;
                    if let (true, Some(marked)) = (waiting, &ticket.host_mark) {
                        let why = format!("held for host {marked}: {why}");
                        unplaced.insert(id, (ticket.repo.clone(), why));
                    }
                    continue;
                }
                // Admitted: its pass starts below even when the release that
                // follows fails, or its running mark would never be cleared.
                starting.push(id);
                // A ready ticket skipped on an earlier tick held `quota:<step>`
                // for want of a launch: it launches now, so it holds nothing,
                // before its pass can hold the condition again for its own wait.
                if !in_flight.contains(&id) {
                    for name in self.store.conditions_held(id)? {
                        if name.starts_with("quota:") {
                            self.store.condition_release(&name, id)?;
                        }
                    }
                }
            }
            Ok(())
        })();
        // Written before the passes start, so a pass's own row comes after.
        for (id, row) in rows {
            if busy.contains(&id) {
                continue;
            }
            if let Err(error) = write_wait(&self.store, id, row.as_ref()) {
                eprintln!("yardd: recording why {id} waits: {error}");
            }
        }
        for id in starting {
            if self.start(id) {
                launched.push(id);
            }
        }
        scanned?;
        self.keep_quota(&out_of_quota_skipped, &in_flight)?;
        self.keep_fit(&unfit_tickets)?;
        let mut state = self.shared.lock();
        for (id, (repo, why)) in &unplaced {
            if state.unplaced_logged.insert(*id) {
                (self.unplaced_log)(&format!("yardd: {id} ({repo}) is placed nowhere: {why}"));
            }
        }
        state.unplaced = unplaced;
        Ok(launched)
    }

    /// The row for a ticket admission refused with `why`: `None` ends its
    /// row (it is stopped, held or blocked). A lane refused on a host this
    /// tick gave a lane to a ticket ahead of it is `outranked` by that
    /// ticket; `takes` whether its claim holds a lane meanwhile.
    fn refusal_row(
        &self,
        why: &Refusal,
        id: TicketId,
        keys: &BTreeMap<TicketId, LaneKey>,
        lane_given: &BTreeMap<String, (TicketId, LaneKey)>,
        takes: bool,
    ) -> Option<Waiting> {
        let reason = why.reason()?;
        let mut waiting = Waiting::new(reason).detail(why.to_string()).holding(takes);
        if let Some(host) = why.host() {
            waiting = waiting.on(host);
        }
        let key = keys.get(&id);
        let winner = why.host().and_then(|host| lane_given.get(host));
        Some(match (reason, key, winner) {
            (Reason::LaneCap, Some(key), Some((first, ahead))) => {
                let mut waiting = waiting.cause(format!("{first} {}", ahead.ahead_on(key)));
                waiting.reason = Reason::Outranked;
                waiting
            }
            (Reason::LaneCap, key, _) => {
                waiting.cause(placed_word(key.is_some_and(|key| !key.unplaced)))
            }
            _ => waiting,
        })
    }

    /// `waiting`, the tickets that need a lane to start, in the order lanes
    /// go to them (worker.md section 6a): urgent first, a red main's fix
    /// first within it; then by effective milestone rank for the rest, then
    /// `normal` before `low` (order.md section 3); then a ticket already placed, and not
    /// parked, ahead of one not yet placed, whether its claim is live or
    /// lapsed, the one that has waited longest first (since its last
    /// unpark, else its placement); then the unplaced in `waiting`'s own
    /// order, which is order.md section 3's. Each with its key, which names
    /// why one went before another (section 6b); `ready` gives the ready
    /// list's keys.
    fn lane_order(
        &self,
        waiting: Vec<(TicketId, Option<String>)>,
        ready: &[(Ticket, crate::store::Effective)],
    ) -> Result<Vec<(TicketId, Option<String>, LaneKey)>, StoreError> {
        let effective = self.store.effective_priorities()?;
        let milestones = self.store.effective_milestones()?;
        let started = self.store.started()?;
        let mut keyed = Vec::new();
        for (at, (id, host)) in waiting.into_iter().enumerate() {
            let events = self.store.events(id)?;
            let resumed = match pinned(&events, &self.config) {
                Some(_) if stopped(&events).is_none() => Some(waited_since(&events)),
                _ => None,
            };
            let level = effective.get(&id).copied();
            let urgent_at = ready
                .iter()
                .find(|(ticket, _)| ticket.id == id)
                .map(|(_, effective)| effective.urgent_at)
                .unwrap_or_else(|| level.and_then(|level| level.urgent_at));
            let normal = level.is_some_and(|level| level.level == crate::types::Priority::Normal);
            let key = LaneKey {
                level: level.map(|level| level.level),
                not_fix: level.is_none_or(|level| level.fixes_main_at.is_none()),
                fixes_main_at: level.and_then(|level| level.fixes_main_at),
                lead: normal && (resumed.is_some() || started.contains(&id)),
                unplaced: resumed.is_none(),
                resumed,
                at,
                urgent_at,
                milestone: milestones.get(&id).copied().unwrap_or(usize::MAX),
                id,
            };
            keyed.push((key, (id, host)));
        }
        keyed.sort_by_key(|(key, _)| key.order());
        Ok(keyed
            .into_iter()
            .map(|(key, (id, host))| (id, host, key))
            .collect())
    }

    /// Start a pass over a ticket `admit` let in, on its own thread. When
    /// the thread cannot be made, the admission is undone and the ticket
    /// waits as after an error.
    fn start(&mut self, id: TicketId) -> bool {
        let (lanes, shared, clock) = (self.lanes.clone(), self.shared.clone(), self.clock.clone());
        let config = self.config.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("pass {id}"))
            .spawn(move || {
                if let Err(error) = pass(&*lanes, &shared, &clock, &config, id) {
                    eprintln!("yardd: pass over {id}: {error}");
                }
            });
        match spawned {
            Ok(pass) => {
                self.passes.push(pass);
                self.shared.lock().harness_resumed.remove(&id);
                true
            }
            Err(error) => {
                eprintln!("yardd: starting a pass over {id}: {error}");
                let wait = Duration::from_secs(self.config.service.wait_secs);
                let again = self.clock.monotonic() + wait;
                let mut state = self.shared.lock();
                state.running.remove(&id);
                state.not_before.insert(id, again);
                false
            }
        }
    }

    /// Write a backup when none was tried in this run of the service or the
    /// next is due, then delete the oldest beyond `backup_keep`. The
    /// schedule runs on the monotonic clock, read after the attempt ends:
    /// `backup_secs` after a backup written, `backup_retry_secs` after one
    /// that failed, however long the failing one took. A failure alerts the
    /// owner, once a UTC day. The name carries the wall clock, so after the
    /// wall clock steps back the new backup sorts first, and the prune never
    /// deletes it.
    fn backup(&mut self, now: Timestamp) -> Result<(), DispatchError> {
        self.backup_by(now, Self::write_backup)
    }

    /// [`Dispatcher::backup`] with the attempt `write` makes.
    fn backup_by(
        &mut self,
        now: Timestamp,
        write: impl FnOnce(&Self, Timestamp) -> Result<(), DispatchError>,
    ) -> Result<(), DispatchError> {
        if self
            .next_backup
            .is_some_and(|next| self.clock.monotonic() < next)
        {
            return Ok(());
        }
        let written = write(self, now);
        let service = &self.config.service;
        let wait = match written {
            Ok(()) => service.backup_secs,
            Err(_) => service.backup_retry_secs,
        };
        self.next_backup = Some(self.clock.monotonic() + Duration::from_secs(wait));
        if let Err(error) = &written {
            let day = crate::store::format_at(Timestamp(now.0 - now.0.rem_euclid(DAY_MS)));
            let key = format!("the store's backup on {}", &day[..10]);
            let body = format!(
                "{key} (UTC) failed: {error}. yardd tries again every {} s and alerts once a day.",
                service.backup_retry_secs
            );
            if let Err(error) = self.store.alert_owner_once(None, &key, &body) {
                eprintln!("yardd: alerting {key}: {error}");
            }
        }
        written
    }

    /// Write one backup, check it opens and reads whole, and prune.
    fn write_backup(&self, now: Timestamp) -> Result<(), DispatchError> {
        let service = &self.config.service;
        let dir = &service.backup_dir;
        let error = |source| DispatchError::Backup {
            path: dir.clone(),
            source,
        };
        std::fs::create_dir_all(dir).map_err(error)?;
        // After the wall clock steps back, `now` can name a backup kept from
        // before the step, and `VACUUM INTO` refuses a file that exists.
        let mut at = now.0;
        while dir.join(format!("yard-{at}.db")).exists() {
            at += 1;
        }
        let written = dir.join(format!("yard-{at}.db"));
        self.store.backup_into(&written)?;
        // A copy that does not read whole is no backup: it goes, so the
        // prune never keeps it in place of a good one.
        if let Err(source) = crate::store::check_backup(&written) {
            let _ = std::fs::remove_file(&written);
            return Err(DispatchError::Backup {
                path: written,
                source: std::io::Error::other(source),
            });
        }
        // One `files/` beside the copies, synced after each (D-318-1 part 2).
        crate::store::sync_files(&self.store.files_dir()?, &dir.join("files"))?;
        let mut kept: Vec<(i64, PathBuf)> = std::fs::read_dir(dir)
            .map_err(error)?
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                let name = path.file_name()?.to_str()?;
                let at = name
                    .strip_prefix("yard-")?
                    .strip_suffix(".db")?
                    .parse()
                    .ok()?;
                Some((at, path))
            })
            .filter(|(_, path)| *path != written)
            .collect();
        kept.sort();
        // The one just written is kept whatever its name.
        let extra = kept
            .len()
            .saturating_sub(service.backup_keep.saturating_sub(1));
        for (_, path) in kept.into_iter().take(extra) {
            std::fs::remove_file(&path).map_err(error)?;
        }
        // The copies taken before migrating, `yard-before-<migration>-<UTC
        // time>.db`, are kept to the newest `backup_keep` of their own.
        let mut before: Vec<(Timestamp, PathBuf)> = std::fs::read_dir(dir)
            .map_err(error)?
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                let at = crate::store::pre_migration_copy_time(path.file_name()?.to_str()?)?;
                Some((at, path))
            })
            .collect();
        before.sort();
        let extra = before.len().saturating_sub(service.backup_keep);
        for (_, path) in before.into_iter().take(extra) {
            std::fs::remove_file(&path).map_err(error)?;
        }
        Ok(())
    }
}

/// The caps of `host`: the store's, else the config's, each lowered to
/// the host's own ceiling: its worker's `capacity`, or for a host that runs
/// inside yardd its configured `lanes` and `builds`. A connected worker
/// that has not sent its first `capacity` has no caps: zero lanes and builds.
pub fn caps(
    store: &Store,
    config: &Config,
    shared: &Shared,
    host: &str,
) -> Result<Caps, StoreError> {
    let configured = config.hosts.get(host).map(|host| Caps {
        lanes: host.lanes,
        builds: host.builds,
    });
    let mut caps = store.caps(host)?.or(configured).unwrap_or(Caps {
        lanes: 0,
        builds: 0,
    });
    // An in-process host's ceiling is its config: a raised cap never runs
    // more lanes or builds inside yardd than `[hosts.<name>]` allows.
    if let Some(configured) = configured.filter(|_| !config.remote(host)) {
        caps.lanes = caps.lanes.min(configured.lanes);
        caps.builds = caps.builds.min(configured.builds);
    }
    if let Some(connection) = shared.workers.get(host) {
        match connection.capacity() {
            Some(capacity) => {
                caps.lanes = capacity
                    .lanes
                    .map_or(caps.lanes, |lanes| caps.lanes.min(lanes));
                caps.builds = capacity
                    .builds
                    .map_or(caps.builds, |builds| caps.builds.min(builds));
            }
            // Connected, ceiling not heard yet: nothing starts or builds
            // on the configured limits, which the worker may be below.
            None => {
                caps.lanes = 0;
                caps.builds = 0;
            }
        }
    }
    Ok(caps)
}

/// A host's job caps (worker.md section 6a). `None` is no cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobCaps {
    /// The cap a role asked for: the one set with `yard caps`, else
    /// `[hosts.<name>] jobs`, else the host's lane cap in effect.
    pub asked: Option<u32>,
    /// The host's own ceiling: its worker's `capacity.jobs`, else its
    /// `capacity.lanes` (for a host in this process, `[hosts.<name>] jobs`,
    /// else its `lanes`). A connected worker that has sent no `capacity`
    /// has a ceiling of zero, as for lanes.
    pub ceiling: Option<u32>,
    /// The cap in effect: the lower of the two.
    pub cap: Option<u32>,
}

/// The job caps of `host`, whose lane cap in effect is `lanes`. The review
/// worker has no lanes and no config entry: its cap is its own
/// `capacity.jobs`, and with none it has no job cap.
pub fn job_caps(
    store: &Store,
    config: &Config,
    shared: &Shared,
    host: &str,
    lanes: u32,
) -> Result<JobCaps, StoreError> {
    let heard = shared
        .workers
        .get(host)
        .map(|connection| connection.capacity());
    let Some(configured) = config.hosts.get(host) else {
        // Connected and silent so far: its cap is not known, and holds at
        // zero until its `capacity` says (as apply_review_job_cap).
        let ceiling = match heard {
            Some(None) => Some(0),
            Some(Some(capacity)) => capacity.jobs,
            None => None,
        };
        return Ok(JobCaps {
            asked: None,
            ceiling,
            cap: ceiling,
        });
    };
    let in_process = configured.jobs.unwrap_or(configured.lanes);
    let ceiling = match (config.remote(host), heard) {
        (true, Some(Some(capacity))) => capacity.jobs.or(capacity.lanes),
        (true, Some(None)) => Some(0),
        _ => Some(in_process),
    };
    let asked = store.job_cap(host)?.or(configured.jobs).unwrap_or(lanes);
    let cap = ceiling.map_or(asked, |ceiling| asked.min(ceiling));
    Ok(JobCaps {
        asked: Some(asked),
        ceiling,
        cap: Some(cap),
    })
}

/// Set `host`'s build slots to its [`caps`] and its job slots to its
/// [`job_caps`] now. The read and the set run under one lock, so a tick, a
/// pass and a worker's new ceiling cannot leave the older read as the cap.
pub fn apply_caps(
    store: &Store,
    config: &Config,
    shared: &Shared,
    host: &str,
) -> Result<Caps, StoreError> {
    let _one_at_a_time = shared.caps_guard();
    let caps = caps(store, config, shared, host)?;
    let jobs = job_caps(store, config, shared, host, caps.lanes)?;
    let slots = shared.slots(host);
    slots.set_cap(caps.builds);
    slots.set_job_caps(jobs.cap, jobs.ceiling);
    Ok(caps)
}

/// Set the review worker's job slots to its `capacity.jobs`: no cap when it
/// gave none, or is not connected. A worker connected that has sent no
/// `capacity` yet has a cap of zero, as a lane host has no lanes then: its
/// job cap is not known, and the jobs it holds from before a restart count
/// against it, so none is admitted until the ceiling is (worker.md section
/// 6a).
pub fn apply_review_job_cap(shared: &Shared) {
    let host = crate::store::REVIEW_WORKER;
    // The read and the set run under one lock, as in `apply_caps`, so an
    // older reading cannot overwrite a newer applied cap.
    let _one_at_a_time = shared.caps_guard();
    let cap = match shared.workers.get(host) {
        None => None,
        Some(connection) => match connection.capacity() {
            Some(capacity) => capacity.jobs,
            None => Some(0),
        },
    };
    shared.slots(host).set_job_caps(cap, cap);
}

/// Whether `host` can take calls now: a host with no `worker_token` runs in
/// this process and always can; any other needs its worker connected. A
/// host not in `[hosts]` never can.
pub fn connected(config: &Config, shared: &Shared, host: &str) -> bool {
    config.hosts.contains_key(host) && (!config.remote(host) || shared.workers.get(host).is_some())
}

/// The tickets with a model job holding a job slot on any host, the review
/// worker's included.
pub fn running_jobs(config: &Config, shared: &Shared) -> BTreeSet<TicketId> {
    config
        .hosts
        .keys()
        .map(String::as_str)
        .chain([crate::store::REVIEW_WORKER])
        .flat_map(|host| shared.slots(host).job_tickets())
        .collect()
}

/// Whether `host` serves `repo`: a host in this process serves every repo
/// in the config; a worker's host the ones its `capacity` lists.
pub fn serves(config: &Config, shared: &Shared, host: &str, repo: &str) -> bool {
    match config.remote(host) {
        false => config.hosts.contains_key(host) && config.repos.contains_key(repo),
        true => shared
            .workers
            .get(host)
            .and_then(|c| c.capacity())
            .is_some_and(|capacity| capacity.repos.iter().any(|r| r == repo)),
    }
}

/// Whether `host` takes only tickets marked for it: its worker's
/// `only_marked`. A host that runs in this process never does; a worker not
/// connected, or connected with no `capacity` heard yet, is taken to.
pub fn only_marked(config: &Config, shared: &Shared, host: &str) -> bool {
    config.remote(host)
        && shared
            .workers
            .get(host)
            .and_then(|connection| connection.capacity())
            .is_none_or(|capacity| capacity.only_marked)
}

/// Why `ticket` may not be claimed on `host` under the host marks
/// (identities.md section 3), or `None` when it may: a ticket marked for a
/// host runs on no other, and a host that takes only marked tickets takes
/// only those marked for it whose text came from inside the team. A ticket
/// already admitted on the host (`draining`) is not turned off by the host
/// turning `only_marked` (D-162-2).
pub fn mark_bars(
    config: &Config,
    shared: &Shared,
    ticket: &Ticket,
    host: &str,
    draining: bool,
) -> Option<String> {
    crate::store::mark_bar(ticket, host, only_marked(config, shared, host), draining)
}

/// The hosts that take only marked tickets ([`only_marked`]), for a store
/// that claims for them ([`Store::with_only_marked`]).
pub fn only_marked_hosts(config: &Config, shared: &Shared) -> BTreeSet<String> {
    config
        .hosts
        .keys()
        .filter(|host| only_marked(config, shared, host))
        .cloned()
        .collect()
}

/// Why a ticket marked for `marked` is not placed there, as `yard status`
/// and `yard ticket show` print it: "held for host <name>: <reason>".
fn held_for(
    config: &Config,
    shared: &Shared,
    awaiting: &BTreeSet<String>,
    ticket: &Ticket,
    marked: &str,
) -> Unplaced {
    let why = if !config.hosts.contains_key(marked) {
        HeldFor::NotInHosts
    } else if !connected(config, shared, marked) || awaiting.contains(marked) {
        HeldFor::Down
    } else if !serves(config, shared, marked, &ticket.repo) {
        HeldFor::NotListed(ticket.repo.clone())
    } else {
        mark_bars(config, shared, ticket, marked, false).map_or(HeldFor::NoLane, HeldFor::Bar)
    };
    Unplaced::HeldFor {
        marked: marked.to_string(),
        why,
    }
}

/// The host a ticket is pinned to: the one its `placed` names, else
/// `[service] host` once it has a worktree (it started before placement
/// was recorded). `None` while it can still go anywhere.
pub fn pinned(events: &[EventRow], config: &Config) -> Option<String> {
    if let Some(host) = placed(events) {
        return Some(host.to_string());
    }
    events
        .iter()
        .any(|event| event.name == "claim.done")
        .then(|| config.service.host.clone())
}

/// Let `id` go of the harness wait `name` and mark it `harness_resumed`: it
/// takes no lane until `admit` lets it in. The mark goes on before the
/// release, so a lane count under the state lock ([`host_lanes`]) that sees
/// the condition gone always finds the ticket there, or running once
/// admitted (t-336). A release that fails takes the mark off.
fn resume_harness_wait(
    store: &Store,
    shared: &Shared,
    name: &str,
    id: TicketId,
) -> Result<(), StoreError> {
    resume_with(shared, id, || store.condition_release(name, id))
}

/// [`resume_harness_wait`] with `release` letting the wait go, so a test can
/// count lanes at each step of the transition.
fn resume_with(
    shared: &Shared,
    id: TicketId,
    release: impl FnOnce() -> Result<bool, StoreError>,
) -> Result<(), StoreError> {
    let marked = shared.lock().harness_resumed.insert(id);
    let released = release();
    if released.is_err() && marked {
        shared.lock().harness_resumed.remove(&id);
    }
    released.map(|_| ())
}

/// The tickets taking a lane now, each with its host: held ones that are
/// not stopped or waiting on an unpark, and every running pass.
pub fn in_flight(
    store: &Store,
    config: &Config,
    shared: &Shared,
    except: Option<TicketId>,
) -> Result<Vec<(String, Ticket)>, StoreError> {
    let (running, on_host) = {
        let state = shared.lock();
        (state.running.clone(), state.on_host.clone())
    };
    let mut held = Vec::new();
    for host in config.hosts.keys() {
        for id in store.held_by(&holder(host))? {
            held.push((host.clone(), id));
        }
    }
    // A running pass counts on the host it runs on, whichever host holds the
    // claim; one with no recorded host counts where it is held, else on
    // `[service] host`.
    let running = running.iter().map(|id| {
        let host = on_host.get(id).cloned().unwrap_or_else(|| {
            held.iter()
                .find(|(_, claimed)| claimed == id)
                .map_or_else(|| config.service.host.clone(), |(host, _)| host.clone())
        });
        (host, *id)
    });
    let running: Vec<(String, TicketId)> = running.collect();
    let mut in_flight: Vec<(String, Ticket)> = Vec::new();
    for (host, other) in running.into_iter().chain(held) {
        if Some(other) == except || in_flight.iter().any(|(_, known)| known.id == other) {
            continue;
        }
        // Only a ticket that takes a lane counts against the cap and shares
        // its repo with a sweep: a parked ticket gave its lane up, and an
        // unparked one has not taken one again.
        // A ticket let go of a harness wait has not started: it takes no
        // lane until `admit` lets it in, so two such tickets do not each
        // count the other against a one-lane host.
        let started = shared.lock().running.contains(&other);
        if !started
            && (shared.lock().harness_resumed.contains(&other)
                || standing(store, other)? != Standing::Taking)
        {
            continue;
        }
        in_flight.push((host, store.ticket(other)?));
    }
    Ok(in_flight)
}

/// The host a ready `ticket` goes to: of the connected hosts that serve its
/// repo, the one with the most free lanes, ties in config order. A host with
/// none free where the ticket, the fix for a red main, may start over the cap
/// ([`may_pass_cap`]) ranks above one where it may not. A host the host
/// marks bar ([`mark_bars`]) is never chosen. `Err` says why none does: for
/// a marked ticket, why its host does not take it.
pub fn place_ready(
    store: &Store,
    config: &Config,
    shared: &Shared,
    ticket: &Ticket,
) -> Result<Result<String, String>, StoreError> {
    Ok(
        placement(store, config, shared, ticket, &mut |_| Fit::Fits)?
            .map_err(|why| why.to_string()),
    )
}

/// [`place_ready`], with why no host takes the ticket typed.
///
/// `unfit` says whether a host can run an entry of every step of the
/// ticket's pipeline (models.md M6): a host that cannot, or whose fit cannot
/// be read, is offered nothing.
pub fn placement(
    store: &Store,
    config: &Config,
    shared: &Shared,
    ticket: &Ticket,
    unfit: &mut dyn FnMut(&str) -> Fit,
) -> Result<Result<String, Unplaced>, StoreError> {
    let repo = ticket.repo.as_str();
    let in_flight = in_flight(store, config, shared, Some(ticket.id))?;
    let awaiting = shared.lock().awaiting.clone();
    // Where the ticket is placed already: a guard that holds it there holds
    // this ticket, which the condition counts.
    let events = store.events(ticket.id)?;
    let placed_on = pinned(&events, config);
    let released = released_workflow_edit(store, ticket.id, &events)?;
    let mut best: Option<(i64, String)> = None;
    let mut barred = false;
    // The best of the hosts past a guard, which are offered no ticket.
    let mut guarded: Option<(i64, String, Limit, String)> = None;
    // A connected worker that has sent no reading of its host yet.
    let mut unread: Option<&String> = None;
    // The hosts that would take the ticket but cannot run a step of it, each
    // with the first step it cannot.
    let mut unfits: Vec<(String, JobKind)> = Vec::new();
    // A connected host whose fit could not be read.
    let mut fit_unread: Option<&String> = None;
    // The hosts that would take the ticket but where a dispatch stop keeps
    // every entry of a step out, each with that step.
    let mut stops: Vec<(String, JobKind)> = Vec::new();
    for host in config.host_order() {
        if !connected(config, shared, host)
            || awaiting.contains(host)
            || !serves(config, shared, host, repo)
        {
            continue;
        }
        if mark_bars(config, shared, ticket, host, false).is_some() {
            barred = true;
            continue;
        }
        match unfit(host) {
            Fit::Fits => {}
            Fit::Gap(step) => {
                unfits.push((host.clone(), step));
                continue;
            }
            Fit::Unread => {
                fit_unread.get_or_insert(host);
                continue;
            }
            Fit::Stopped(step) => {
                stops.push((host.clone(), step));
                continue;
            }
        }
        if shared.slots(host).unread() {
            unread.get_or_insert(host);
            continue;
        }
        let used = in_flight.iter().filter(|(on, _)| on == host).count();
        let lanes = caps(store, config, shared, host)?.lanes;
        let mut free = i64::from(lanes) - used as i64;
        // The repo's own ceiling on the host, under the host's cap: not one
        // the marked fix passes.
        let mut repo_full = false;
        if let Some(most) = config.repos.get(repo).and_then(|settings| settings.lanes) {
            let room = i64::from(most) - repo_lanes(&in_flight, host, repo) as i64;
            repo_full = room <= 0;
            free = free.min(room);
        }
        // A host the marked fix may start on over its cap beats one at its
        // cap that it may not, but not one with a lane free.
        let score = match free <= 0
            && !repo_full
            && may_pass_cap(
                config, shared, ticket, released, &in_flight, host, used, lanes,
            ) {
            true => 1,
            false => free * 2,
        };
        if let Some((limit, why)) = shared.slots(host).past_a_limit() {
            if guarded.as_ref().is_none_or(|(most, ..)| score > *most) {
                guarded = Some((score, host.clone(), limit, why));
            }
            continue;
        }
        if best.as_ref().is_none_or(|(most, _)| score > *most) {
            best = Some((score, host.clone()));
        }
    }
    let guarded_any = guarded.is_some();
    // A host past a guard that would have taken the ticket, where no other
    // host can, holds it: the guard's wait condition opens. A ticket not yet
    // placed there is not one of the condition's tickets.
    if let Some((score, host, limit, why)) = guarded
        && score > 0
        && best.as_ref().is_none_or(|(most, _)| *most <= 0)
    {
        shared.slots(&host).note_guarded(
            limit,
            (placed_on.as_deref() == Some(host.as_str())).then_some(ticket.id),
        );
        if best.is_none() {
            return Ok(Err(Unplaced::Guard { host, limit, why }));
        }
    }
    // No host fits: the ticket stays ready. Not while a host that fits is
    // only kept from it by an unread gauge or fit, or a guard: that is the
    // wait to name.
    // A host a dispatch stop keeps the ticket from would fit once resumed:
    // the ticket waits on the stop, and opens no `fit:` alert of its own.
    if best.is_none()
        && !stops.is_empty()
        && unread.is_none()
        && fit_unread.is_none()
        && !guarded_any
    {
        return Ok(Err(Unplaced::Stopped { hosts: stops }));
    }
    if best.is_none()
        && !unfits.is_empty()
        && unread.is_none()
        && fit_unread.is_none()
        && !guarded_any
    {
        return Ok(Err(Unplaced::NoFit { hosts: unfits }));
    }
    Ok(best
        .map(|(_, host)| host)
        .ok_or_else(|| match &ticket.host_mark {
            Some(marked) => held_for(config, shared, &awaiting, ticket, marked),
            None if barred => Unplaced::OnlyMarked {
                repo: repo.to_string(),
            },
            None => match (unread, fit_unread) {
                (Some(host), _) => Unplaced::Unread(host.clone()),
                (None, Some(host)) => Unplaced::FitUnread(host.clone()),
                (None, None) => Unplaced::NoHost {
                    repo: repo.to_string(),
                },
            },
        }))
}

/// The model steps a ticket's pipeline can reach, in pipeline order.
const PIPELINE: [JobKind; 7] = [
    JobKind::Questions,
    JobKind::Diagnose,
    JobKind::Build,
    JobKind::Review,
    JobKind::Behaviour,
    JobKind::Fix,
    JobKind::Verify,
];

fn pipeline_rank(kind: JobKind) -> usize {
    PIPELINE
        .iter()
        .position(|step| *step == kind)
        .unwrap_or(PIPELINE.len())
}

/// The tiers a ticket's steps read: the ticket's, and the diagnosis's,
/// which is `deep` when a role ran it again.
#[derive(Debug, Clone, Copy)]
struct Tiers {
    tier: crate::types::Tier,
    diagnose: crate::types::Tier,
}

impl Tiers {
    fn of(self, kind: JobKind) -> crate::types::Tier {
        match kind {
            JobKind::Diagnose => self.diagnose,
            _ => self.tier,
        }
    }
}

/// Whether a host can run an entry of every step of a ticket's pipeline
/// (models.md M6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    Fits,
    /// It can run no entry of this step, the first it cannot.
    Gap(JobKind),
    /// The job runner could not say.
    Unread,
    /// Dispatch stops on the host keep every entry of this step out
    /// (models.md, amendment 2026-12-11).
    Stopped(JobKind),
}

/// How many of `in_flight` on `host` are of `repo`.
fn repo_lanes(in_flight: &[(String, Ticket)], host: &str, repo: &str) -> usize {
    in_flight
        .iter()
        .filter(|(on, other)| on == host && other.repo == repo)
        .count()
}

/// Admission: whether a pass over `id` may start now, and on which host,
/// for the dispatcher's launches and `yard run` alike. On `Ok(Ok(host))`
/// the ticket is counted as running on `host`; [`pass`] runs it and stops
/// counting it. On `Ok(Err(reason))` nothing starts.
///
/// A ticket runs on the host it is [`pinned`] to; one that is not runs on
/// `asked`, else `[service] host`, which must serve its repo. No pass
/// starts while launching is paused, while one over the ticket runs, while
/// a job of it has not stopped, while its host's worker is not connected or
/// has not registered since yardd started (a close there waits; a ticket
/// `yard host forget` took from its host is local, and never waits on one),
/// while a park or a spend stop has no release after it, or while it has an open
/// blocker and no close request, held or not. A ticket its host does not
/// hold needs a free lane on that host and no sweep sharing its repo (a
/// red main holds no start; its marked fix may take a lane over the cap,
/// under the worker's `capacity`); a held ticket that was unparked and has not run since needs a
/// free lane and no sweep sharing its repo too. A held ticket stopped by a
/// park or a spend stop, or unparked and waiting, takes no lane and keeps no
/// repo to itself until its pass starts. The spend brake may stop it here.
pub fn admit(
    store: &Store,
    config: &Config,
    lanes: &dyn Lanes,
    shared: &Shared,
    id: TicketId,
    asked: Option<&str>,
    medians: &mut Medians,
) -> Result<Result<String, String>, StoreError> {
    // `admit` is where a pass is asked for (`yard run`, `yard run --host`):
    // a ticket roles work by hand is refused here even with a close pending.
    // Only the tick's own close pass goes past the mark, through `admission`
    // (parks.md, "Tickets no lane works").
    if let Some(bar) = crate::store::run_bar(&store.ticket(id)?) {
        return Ok(Err(Refusal::RunMarked(bar).to_string()));
    }
    Ok(admission(store, config, lanes, shared, id, asked, medians)?.map_err(|why| why.to_string()))
}

/// [`admit`], with the refusal typed: its reason names why the ticket
/// waits (`docs/design/worker.md`, section 6b).
pub fn admission(
    store: &Store,
    config: &Config,
    lanes: &dyn Lanes,
    shared: &Shared,
    id: TicketId,
    asked: Option<&str>,
    medians: &mut Medians,
) -> Result<Result<String, Refusal>, StoreError> {
    // The state lock is taken only for in-memory checks: the store calls
    // below can wait seconds on SQLite, and every user of `state` would
    // wait with them. The admission lock keeps two admissions from both
    // taking the last lane.
    let _admitting = shared.admission();
    if let Some(refused) = refused(&shared.lock(), config, shared, None, id) {
        return Ok(Err(refused));
    }
    let ticket = store.ticket(id)?;
    // A ticket roles work by hand starts no pass of work (parks.md, "Tickets
    // no lane works"); the tick's close of it goes on, as on any other. An
    // explicit run is refused in [`admit`], close or no close.
    if let Some(bar) = crate::store::run_bar(&ticket)
        && !store.close_requested()?.contains(&id)
    {
        return Ok(Err(Refusal::RunMarked(bar)));
    }
    let events = store.events(id)?;
    let host = match (pinned(&events, config), asked) {
        (Some(pinned), Some(asked)) if pinned != asked => {
            return Ok(Err(Refusal::PlacedElsewhere {
                id,
                pinned,
                asked: asked.to_string(),
            }));
        }
        (Some(pinned), _) => pinned,
        (None, asked) => {
            let host = asked.unwrap_or(&config.service.host).to_string();
            if !config.hosts.contains_key(&host) {
                return Ok(Err(Refusal::HostNotInHosts(host)));
            }
            host
        }
    };
    // A ticket `yard host forget` took from its host runs on the box's own
    // clone, whatever its pin names: no worker's presence or repo list
    // decides whether it runs, so a close completes with the worker gone.
    let local = forgotten(&events).is_some();
    // A host that was asked for, pinned or not, must list the repo.
    if !local
        && (asked.is_some() || pinned(&events, config).is_none())
        && connected(config, shared, &host)
        && !serves(config, shared, &host, &ticket.repo)
    {
        return Ok(Err(Refusal::NotListed {
            host,
            repo: ticket.repo,
        }));
    }
    let judged = (!local).then_some(host.as_str());
    if let Some(refused) = refused(&shared.lock(), config, shared, judged, id) {
        return Ok(Err(refused));
    }
    // The close in force: a request no park has followed. A close that
    // parked and was unparked is over, so the ticket is ordinary work again.
    let closing = store.close_requested()?.contains(&id);
    // The host marks bind every pass that does the ticket's work, the
    // dispatcher's, an explicit `yard run` and an asked host's alike
    // (identities.md section 3). A close starts no work. A ticket `yard host
    // forget` took from its host is judged where it would run now: marked
    // for the host it was taken from, it runs on no other.
    // A ticket this host already holds drains across the host turning
    // `only_marked`, unless a mark changed since its claim (D-162-2).
    let draining = store.held_by(&holder(&host))?.contains(&id) && store.drains(id)?;
    if !closing && let Some(bar) = mark_bars(config, shared, &ticket, &host, draining) {
        return Ok(Err(Refusal::Marked { host, bar }));
    }
    if let Some(stop) = stopped(&events) {
        return Ok(Err(Refusal::Stopped {
            id,
            by: stop.to_string(),
        }));
    }
    // A hold keeps ordinary work off the ticket; closing it on request goes on.
    if store.is_held(id)? && !closing {
        return Ok(Err(Refusal::Held(id)));
    }
    // A blocked ticket waits behind its blocker whether this host holds it
    // or not; only a close runs past its blockers (#268).
    if !closing {
        let blockers = store.open_blockers(id)?;
        if !blockers.is_empty() {
            return Ok(Err(Refusal::Blocked { id, by: blockers }));
        }
    }
    let held = store.held_by(&holder(&host))?;
    let in_flight = in_flight(store, config, shared, Some(id))?;
    // A ticket this host does not hold, or one unparked and waiting, takes a
    // lane and its repo's share with a sweep when its pass starts.
    let starting = !held.contains(&id)
        || standing(store, id)? == Standing::Waiting
        || shared.lock().harness_resumed.contains(&id);
    if starting {
        let lanes = caps(store, config, shared, &host)?.lanes;
        let used = in_flight.iter().filter(|(on, _)| *on == host).count();
        // A close ends the ticket's work and starts none, so a ceiling at
        // or below the lanes in use never keeps it from stopping its job.
        // The fix for a red main does not wait behind the cap a role set:
        // one per repo may start over it, while the host is under its
        // worker's `capacity` (`docs/design/order.md`, section 4).
        let released = released_workflow_edit(store, id, &events)?;
        let over_cap = may_pass_cap(
            config, shared, &ticket, released, &in_flight, &host, used, lanes,
        );
        if used >= lanes as usize && !closing && !over_cap {
            return Ok(Err(Refusal::LaneCap { host, lanes }));
        }
        // The repo's own ceiling on any one host (repos.md section 5), which
        // keeps a lane for the other repos sharing the host.
        let ceiling = config.repos.get(&ticket.repo).and_then(|repo| repo.lanes);
        if let Some(most) = ceiling
            && repo_lanes(&in_flight, &host, &ticket.repo) >= most as usize
            && !closing
        {
            return Ok(Err(Refusal::RepoLanes {
                host,
                repo: ticket.repo,
                most,
            }));
        }
        if !closing && shared.slots(&host).unread() {
            return Ok(Err(Refusal::Unread(host)));
        }
        // A host past a guard takes no new ticket; its running work goes on.
        // A ticket placed there is held by the guard's wait condition.
        if !closing && let Some((limit, why)) = shared.slots(&host).past_a_limit() {
            let placed_here = pinned(&events, config).as_deref() == Some(host.as_str());
            shared
                .slots(&host)
                .note_guarded(limit, placed_here.then_some(id));
            return Ok(Err(Refusal::Guard { host, limit, why }));
        }
        if sweep_conflict(&ticket, in_flight.iter().map(|(_, other)| other)) {
            return Ok(Err(Refusal::Sweep {
                host,
                repo: ticket.repo,
            }));
        }
    }
    if brake(store, id, medians, config.limits.spend_factor)? {
        // A pass that errored mid-job left the job running: stop it so its
        // build slot frees. The ticket counts as running meanwhile, so no
        // pass a release lets in starts beside the stop.
        {
            let mut state = shared.lock();
            state.running.insert(id);
            state.on_host.insert(id, host.clone());
        }
        stop_jobs(lanes, shared, id, None);
        return Ok(Err(Refusal::Spend { id, host }));
    }
    let mut state = shared.lock();
    // Paused or a worker gone while the store was read.
    if let Some(refused) = refused(&state, config, shared, judged, id) {
        return Ok(Err(refused));
    }
    state.running.insert(id);
    state.on_host.insert(id, host.clone());
    Ok(Ok(host))
}

/// Whether `ticket` may take a lane on `host` over the cap a role set, while
/// the host's `used` lanes are under its worker's `capacity`
/// (`docs/design/order.md`, section 4): it is the fix for its repo's red main
/// and no other marked ticket of the repo is in flight, or it is `released`
/// from a `workflow_edit` park ([`released_workflow_edit`]), whose next pass
/// publishes a head the role already pushed.
#[allow(clippy::too_many_arguments)]
fn may_pass_cap(
    config: &Config,
    shared: &Shared,
    ticket: &Ticket,
    released: bool,
    in_flight: &[(String, Ticket)],
    host: &str,
    used: usize,
    lanes: u32,
) -> bool {
    let fix = ticket.fixes_main
        && {
            let state = shared.lock();
            state.red.contains(&ticket.repo) || state.release_red(&ticket.repo).is_some()
        }
        && !in_flight.iter().any(|(_, other)| {
            other.id != ticket.id && other.repo == ticket.repo && other.fixes_main
        });
    (fix || released) && used < capacity(config, shared, host).unwrap_or(lanes) as usize
}

/// Whether the ticket's last stop is a `workflow_edit` park that an unpark
/// released with the role's push recorded (`push.done` between the two), and
/// no pass has run since: the head is on the remote, and the pass that
/// follows opens the PR. It waits for no lane the cap holds back
/// (`docs/design/order.md`, section 4).
fn released_workflow_edit(
    store: &Store,
    id: TicketId,
    events: &[EventRow],
) -> Result<bool, StoreError> {
    let Some(stop) = events
        .iter()
        .rposition(|event| STOPS.contains(&event.name.as_str()))
    else {
        return Ok(false);
    };
    let after = &events[stop + 1..];
    let Some(unpark) = after.iter().position(|event| event.name == UNPARKED) else {
        return Ok(false);
    };
    Ok(events[stop].payload["reason"] == "workflow_edit"
        && after[..unpark]
            .iter()
            .any(|event| event.name == "push.done")
        && !store.ran_after(id, after[unpark].seq)?)
}

/// The most lanes `host` can run, whatever cap a role set: its worker's
/// `capacity` when it is remote, its `[hosts.<name>]` lanes when it runs in
/// `yardd`; `None` when not known.
fn capacity(config: &Config, shared: &Shared, host: &str) -> Option<u32> {
    match config.remote(host) {
        true => shared
            .workers
            .get(host)
            .and_then(|connection| connection.capacity())
            .and_then(|capacity| capacity.lanes),
        false => config.hosts.get(host).map(|host| host.lanes),
    }
}

/// How the lane cap counts `host`'s tickets now, for the console and `yard
/// status`: its live claims, the passes running on it (each on the host
/// `admit` let it in on, else `[service] host`), the tickets let go of a
/// harness wait and not yet admitted, and each held ticket's standing, all
/// read under one hold of the state lock, so the count is of one instant.
/// A pass takes its running mark before its claim and gives up its claim
/// before its mark, so no ticket can finish and the next start inside the
/// count, which would report two lanes where the cap was never passed. A
/// harness waiter is marked resumed before its wait is let go
/// ([`resume_with`]), and admission marks it running before it takes the
/// mark off, so within the count it is either still waiting, resumed, or
/// running: never an idle ticket taking a lane (t-336). The reads are
/// indexed queries on a WAL database, which no writer holds up. `admit`
/// does not use it: it keeps the lock off the store (see there), and a torn
/// snapshot there at worst refuses a ticket until the next tick.
pub fn host_lanes(
    store: &Store,
    config: &Config,
    shared: &Shared,
    host: &str,
) -> Result<LaneUse, StoreError> {
    host_lanes_between(store, config, shared, host, || {})
}

/// [`host_lanes`] calling `between` after each read, so a test can try to
/// change what the count reads at the points a split read would let go of
/// the state lock.
fn host_lanes_between(
    store: &Store,
    config: &Config,
    shared: &Shared,
    host: &str,
    mut between: impl FnMut(),
) -> Result<LaneUse, StoreError> {
    let state = shared.lock();
    // A claim on this host whose pass runs on another counts there only.
    let held: Vec<TicketId> = store
        .held_by(&holder(host))?
        .into_iter()
        .filter(|id| {
            !state.running.contains(id) || state.on_host.get(id).is_none_or(|on| on == host)
        })
        .collect();
    between();
    let running = state
        .running
        .iter()
        .filter(|id| state.on_host.get(id).unwrap_or(&config.service.host) == host)
        .copied()
        .collect();
    between();
    let lanes = lanes_in_use(store, &held, &running, &state.harness_resumed, None);
    between();
    lanes
}

/// A host's tickets as the lane cap counts them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaneUse {
    /// The tickets that take a lane: running ones, and held ones neither
    /// parked nor unparked and waiting for a run.
    pub taking: Vec<TicketId>,
    /// The held tickets that take no lane: parked, or unparked with no run
    /// started since.
    pub held_parked: Vec<TicketId>,
}

/// How the lane cap counts `held` (the host's live claims) and `running`
/// (the passes running on it), less
/// `exclude`, the ticket `admit` is judging. Only a ticket that takes a lane
/// counts against the cap and shares its repo with a sweep: a parked ticket
/// gave its lane up, and an unparked one has not taken one again. A ticket in
/// `resumed` (let go of a harness wait, not yet admitted) takes no lane
/// until its pass runs, as in [`in_flight`]. The console and `yard status`
/// count lanes here through [`host_lanes`], which reads all of these at one
/// instant; `admit` and placement count them with [`in_flight`], which
/// judges each ticket the same way.
fn lanes_in_use(
    store: &Store,
    held: &[TicketId],
    running: &BTreeSet<TicketId>,
    resumed: &BTreeSet<TicketId>,
    exclude: Option<TicketId>,
) -> Result<LaneUse, StoreError> {
    let mut lanes = LaneUse::default();
    for other in held.iter().chain(running) {
        if Some(*other) == exclude
            || lanes.taking.contains(other)
            || lanes.held_parked.contains(other)
        {
            continue;
        }
        if running.contains(other)
            || (!resumed.contains(other) && standing(store, *other)? == Standing::Taking)
        {
            lanes.taking.push(*other);
        } else {
            lanes.held_parked.push(*other);
        }
    }
    Ok(lanes)
}

/// How a held ticket stands with the lane cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Standing {
    /// It holds a lane.
    Taking,
    /// A park or a spend stop has no release after it: it keeps its claim
    /// and takes no lane.
    Parked,
    /// An unpark followed its last park or spend stop and no run has
    /// started since, whatever else was recorded after the unpark, or it
    /// holds a `quota:<step>` condition its last pass left it waiting on, or
    /// its open wait holds no lane (a `no_model` wait, models.md section 4,
    /// and the refusal that replaces it), or it waits on a
    /// `host:<name>:harness` condition: it needs a lane, and takes none until
    /// its pass starts.
    Waiting,
}

fn standing(store: &Store, id: TicketId) -> Result<Standing, StoreError> {
    let events = store.events(id)?;
    if stopped(&events).is_some() {
        return Ok(Standing::Parked);
    }
    let unpark = events
        .iter()
        .rposition(|event| STOPS.contains(&event.name.as_str()))
        .and_then(|stop| {
            events[stop + 1..]
                .iter()
                .find(|event| event.name == UNPARKED)
        });
    // A ticket that waits on a host's harness holds no lane (D-164-1): its
    // claim stays, and its pass takes a lane again when it starts.
    let harness = store
        .conditions_held(id)?
        .iter()
        .any(|name| crate::store::harness_host(name).is_some());
    // A pass that ended in a `no_model` wait gave its lane up (models.md
    // section 4), and keeps it given until admission lets the ticket in: a
    // refusal that replaces the row (`lane_cap`, `paused`) writes it
    // without a lane too. The stored row says so, so a restart of yardd, a
    // status and the console count it as admission does. Every row of a
    // ticket that takes a lane holds one.
    let no_model = store.open_wait(id)?.is_some_and(|open| !open.holds_lane);
    match unpark {
        _ if harness || no_model => Ok(Standing::Waiting),
        Some(unpark) if !store.ran_after(id, unpark.seq)? => Ok(Standing::Waiting),
        // A pass that waited on `quota:<step>` gave its lane up with it: the
        // ticket takes one again through admission when its pass starts
        // (`docs/design/models.md`, section 4). Holding the condition ends
        // when a pass goes past the wait.
        _ if store
            .conditions_held(id)?
            .iter()
            .any(|name| name.starts_with("quota:")) =>
        {
            Ok(Standing::Waiting)
        }
        _ => Ok(Standing::Taking),
    }
}

/// Whether `id`, a held ticket, takes a lane now: it is not stopped, and
/// not waiting on a run after its unpark.
pub fn takes_lane(store: &Store, id: TicketId) -> Result<bool, StoreError> {
    Ok(standing(store, id)? == Standing::Taking)
}

/// The tickets in `held` that are stopped by a park or a spend stop: they
/// keep their claims but take no lane.
pub fn parked(store: &Store, held: &[TicketId]) -> Result<Vec<TicketId>, StoreError> {
    let mut parked = Vec::new();
    for id in held {
        if standing(store, *id)? == Standing::Parked {
            parked.push(*id);
        }
    }
    Ok(parked)
}

/// Why `state` refuses a pass over `id`: launching is paused, one runs, a
/// job of it has not stopped, `host` is not in `[hosts]`, or `host`'s worker
/// is not connected or has not registered.
fn refused(
    state: &State,
    config: &Config,
    shared: &Shared,
    host: Option<&str>,
    id: TicketId,
) -> Option<Refusal> {
    if state.paused {
        Some(Refusal::Paused)
    } else if state.running.contains(&id) {
        Some(Refusal::PassRunning(id))
    } else if state.unlisted.contains(&id) || state.unstopped.values().any(|ticket| *ticket == id) {
        Some(Refusal::JobNotStopped(id))
    } else if let Some(host) = host.filter(|host| !config.hosts.contains_key(*host)) {
        Some(Refusal::NotInHosts {
            id,
            host: host.to_string(),
        })
    } else if let Some(host) = host.filter(|host| state.awaiting.contains(*host)) {
        Some(Refusal::Unregistered(host.to_string()))
    } else {
        host.filter(|host| !connected(config, shared, host))
            .map(|host| Refusal::Disconnected(host.to_string()))
    }
}

/// Why a ticket placed on a host that left `[hosts]` waits.
fn not_in_hosts(id: TicketId, host: &str) -> String {
    format!("{id} is placed on {host}, which is not in [hosts]: it waits until it is")
}

/// The text a panic was raised with, when it is text.
fn said(panic: &(dyn Any + Send)) -> &str {
    match (panic.downcast_ref::<&str>(), panic.downcast_ref::<String>()) {
        (Some(text), _) => text,
        (_, Some(text)) => text,
        _ => "no message",
    }
}

/// The host the ticket's latest `placed` or `placement.moved` names, if
/// any and if `yard host forget` has not taken the ticket from it since.
pub fn placed(events: &[EventRow]) -> Option<&str> {
    match forgotten(events) {
        Some(_) => None,
        None => last_placed(events).map(|(_, host)| host),
    }
}

/// The host `yard host forget` took the ticket from: the last `placed`
/// one, when a `host_lost` park follows it. Such a ticket is placed nowhere,
/// so its passes and its git run on the service host.
pub fn forgotten(events: &[EventRow]) -> Option<&str> {
    let (at, host) = last_placed(events)?;
    events[at + 1..]
        .iter()
        .any(|event| event.name == "parked" && event.payload["reason"] == HOST_LOST)
        .then_some(host)
}

/// The reason `yard host forget` parks a ticket with.
pub const HOST_LOST: &str = "host_lost";

/// Whether the ticket's newest `placement.moved` gave its saved work up
/// (`--from-branch`, `saved: "branch"`) and no `wip.saved` has come since:
/// the new host then starts from the branch's head, not the wip ref
/// (parks.md section 3). A later move with no save between records `branch`
/// again, so the boundary holds across moves.
pub fn saved_given_up(events: &[EventRow]) -> bool {
    let Some(at) = events
        .iter()
        .rposition(|event| event.name == PLACEMENT_MOVED)
    else {
        return false;
    };
    events[at].payload["saved"] == "branch"
        && !events[at..]
            .iter()
            .any(|event| event.name == crate::store::WIP_SAVED)
}

/// The ticket's newest `placement.moved`, when no `worktree.rerooted` has
/// followed it: the new host has not yet made its worktree for the ticket,
/// so one it holds is left from an earlier stay and is not current
/// (parks.md section 3, "The old host").
pub fn unrooted_move(events: &[EventRow]) -> Option<&EventRow> {
    let at = events
        .iter()
        .rposition(|event| event.name == PLACEMENT_MOVED)?;
    (!events[at..]
        .iter()
        .any(|event| event.name == "worktree.rerooted"))
    .then(|| &events[at])
}

fn last_placed(events: &[EventRow]) -> Option<(usize, &str)> {
    let at = events
        .iter()
        .rposition(|event| event.name == PLACED || event.name == PLACEMENT_MOVED)?;
    let field = match events[at].name.as_str() {
        PLACED => "host",
        _ => "to",
    };
    events[at].payload[field].as_str().map(|host| (at, host))
}

/// Since when a placed ticket has waited to resume: its last unpark, else
/// its last placement (worker.md section 6a). A ticket with neither, placed
/// before placement was recorded, has waited since its first claim's
/// worktree.
fn waited_since(events: &[EventRow]) -> Timestamp {
    let named = |name: &str| events.iter().rev().find(|event| event.name == name);
    named(UNPARKED)
        .or_else(|| named(PLACED))
        .or_else(|| events.iter().find(|event| event.name == "claim.done"))
        .map_or(Timestamp(0), |event| event.at)
}

/// The name of the last stop in `events` when no release follows it: any
/// other record after a park (a tier change, an ack, a settle) leaves the
/// ticket stopped.
pub fn stopped(events: &[EventRow]) -> Option<&str> {
    let at = events
        .iter()
        .rposition(|event| STOPS.contains(&event.name.as_str()))?;
    let released = events[at + 1..]
        .iter()
        .any(|event| RELEASES.contains(&event.name.as_str()));
    (!released).then(|| events[at].name.as_str())
}

/// Run one pass over a ticket [`admit`] let in, then stop counting it as
/// running and note when it may run again: after the time GitHub asked for
/// on a rate limit, after the configured wait on any other wait or an
/// error, at once otherwise. The `limits.pass_errors`th error in a row, as
/// the config the pass began with sets it (D-265-1), parks the
/// ticket with `pass_failed` and the error's text; the ticket counts as
/// running until the park is written, and the error count clears only once
/// it is. The count is the larger of this process's own and the ticket's
/// stored runs that ended in an error, so a restart does not reset it.
///
/// A panic in the conductor's pass counts as an error, kept in memory only:
/// it leaves no run with an outcome. A panic anywhere else in this function
/// also stops counting the ticket as running, and it runs again after the
/// configured wait.
pub fn pass(
    lanes: &dyn Lanes,
    shared: &Shared,
    clock: &Arc<dyn Clock>,
    config: &Config,
    id: TicketId,
) -> Result<Report, ConductorError> {
    let wait = Duration::from_secs(config.service.wait_secs);
    // Declared first, so it drops last: after any lock this pass holds.
    let _unwind = Unwind {
        shared,
        clock,
        id,
        wait,
    };
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| lanes.pass(id, shared)))
        .unwrap_or_else(|panic| Err(ConductorError::Panicked(said(&*panic).to_string())));
    // The pass is gone, so no merge call of it is under way, whatever it
    // ended with (a panic inside the call leaves its record). A pass that
    // never held the pass lock (a pass-lock refusal, as an error or a wait)
    // began no call: clearing here would delete another pass's in-flight
    // fence and let a merge hold land while its GitHub call can still merge.
    let never_ran = matches!(
        &result,
        Err(ConductorError::PassRunning(_))
            | Ok(Report {
                outcome: Outcome::Wait {
                    on: Wait::PassRunning,
                    ..
                },
                ..
            })
    );
    if !never_ran
        && let Err(error) =
            Store::open_configured(config, clock.clone()).and_then(|s| s.end_merge(id))
    {
        eprintln!("yardd: ending {id}'s merge record: {error}");
    }
    let stored = match &result {
        Err(error) if uncounted(error) => None,
        Ok(_) => None,
        Err(_) => stored_errors(config, clock, id)
            .inspect_err(|error| eprintln!("yardd: reading {id}'s errors in a row: {error}"))
            .ok(),
    };
    let again = match &result {
        Ok(Report {
            outcome:
                Outcome::Wait {
                    on: Wait::RateLimited(asked) | Wait::Held(asked, _),
                    ..
                },
            ..
        }) => Some(*asked),
        Ok(Report {
            outcome: Outcome::Wait { .. },
            ..
        })
        | Err(_) => Some(wait),
        Ok(_) => None,
    };
    // The pass is over: a ticket whose job asked for a job slot in it and
    // found none keeps its place for the retry; any other (it parked, was
    // held, lost its lane or closed) waits for none (worker.md section 6a).
    // Another pass at work is the one that ends it, not this.
    let other_pass = matches!(
        &result,
        Ok(Report {
            outcome: Outcome::Wait {
                on: Wait::PassRunning,
                ..
            },
            ..
        })
    );
    let on = shared.lock().on_host.get(&id).cloned();
    if let Err(error) = record_wait(config, clock, id, &result, on.as_deref()) {
        eprintln!("yardd: recording why {id} waits: {error}");
    }
    for host in on
        .iter()
        .map(String::as_str)
        .chain([crate::store::REVIEW_WORKER])
        .filter(|_| !other_pass)
    {
        shared.slots(host).end_pass(id);
    }
    let now = clock.monotonic();
    let mut state = shared.lock();
    if let Some(notice) = no_model_notice(&mut state.no_model, id, &result) {
        eprintln!("yardd: {notice}");
    }
    match again {
        Some(after) => state.not_before.insert(id, now + after),
        None => state.not_before.remove(&id),
    };
    let failed = match &result {
        // Another pass over the ticket is at work, or the claim went (a
        // close request drops it): neither is this pass failing.
        Err(error) if uncounted(error) => None,
        Err(error) => {
            let (since, count) = state.errors.entry(id).or_insert((0, 0));
            // An unpark since the last error starts the count again.
            if let Some((unparked, _)) = stored
                && unparked != *since
            {
                (*since, *count) = (unparked, 0);
            }
            *count = (*count + 1).max(stored.map_or(0, |(_, count)| count));
            (*count >= config.limits.pass_errors).then(|| error.to_string())
        }
        Ok(_) => {
            state.errors.remove(&id);
            None
        }
    };
    // A ticket being parked still counts as running, so no pass starts
    // before the park is in the record.
    let Some(error) = failed else {
        state.running.remove(&id);
        return result;
    };
    drop(state);
    let parked = park_failed(config, clock, id, &error);
    let mut state = shared.lock();
    match parked {
        // The count clears only once the park is in: a park that failed is
        // tried again on the next error.
        Ok(()) => {
            state.errors.remove(&id);
            drop(state);
            // No pass waits on the ticket's jobs now: stop them so their
            // build slots free.
            stop_jobs(lanes, shared, id, None);
        }
        Err(park) => {
            state.running.remove(&id);
            drop(state);
            eprintln!(
                "yardd: parking {id} after {} errors: {park}",
                config.limits.pass_errors
            );
        }
    }
    result
}

impl Dispatcher {
    /// Whether a ready ticket's first job has no entry that may run on
    /// quota's account, with why each provider is out: the first job its
    /// record puts next (its questions, its diagnosis or its build), at the
    /// ticket's tier. An entry the ticket's `not-harness` marks pass over, or
    /// that `host` refuses the harness of, may not run whatever its provider
    /// reads, as the pick the job makes rules it out. A job after the first
    /// is not judged here: a ticket that can ask its questions asks them, and
    /// its build waits on its own pass. `None` when the first job has an
    /// entry that may run, or has none for a reason that is not quota's.
    fn out_of_quota(
        &self,
        quota: &crate::ports::job_runner::QuotaView,
        ticket: &Ticket,
        events: &[EventRow],
        host: &str,
    ) -> Option<(JobKind, Vec<String>)> {
        if quota.is_clear() {
            return None;
        }
        let events: Vec<Event> = events
            .iter()
            .filter_map(|row| Event::from_row(row).ok())
            .collect();
        let facts = Facts::fold(&events);
        let step = match place(self.config.shape(ticket), &facts, None).position {
            Position::Run(step) | Position::Wait { step, .. } => step,
            _ => return None,
        };
        let kind = match step {
            Step::Claim | Step::Questions => JobKind::Questions,
            Step::Diagnose => JobKind::Diagnose,
            Step::Build => JobKind::Build,
            _ => return None,
        };
        let tier = facts.tier(ticket.tier);
        let list = self.config.models.of(kind)?.get(tier);
        // By the list and the marks alone: the entries left and the reasons
        // quota gives for the rest.
        let mut out: Vec<String> = Vec::new();
        let mut free = false;
        for entry in list {
            let marked = entry
                .harness
                .as_ref()
                .is_some_and(|harness| ticket.not_harness.contains(harness));
            match (
                marked,
                quota.bar(&entry.provider(), entry.quota_key.as_deref()),
            ) {
                (true, _) => {}
                (false, Some(why)) if !out.contains(why) => out.push(why.clone()),
                (false, Some(_)) => {}
                (false, None) => free = true,
            }
        }
        if !free {
            return (!out.is_empty()).then_some((kind, out));
        }
        // An entry is left by the marks: the host's refusals and the job's
        // own pick decide whether one may run.
        let pick = self.lanes.pick(ticket.id, host, kind, tier, quota)?;
        if pick.chosen.is_some() {
            return None;
        }
        let mut out: Vec<String> = Vec::new();
        for (_, why) in &pick.skipped {
            if quota.gives(why) && !out.contains(why) {
                out.push(why.clone());
            }
        }
        (!out.is_empty()).then_some((kind, out))
    }
}

/// Whether `id` is parked, held, or blocked by an open ticket: it waits on
/// no limit, and has no row of `ticket_waits` (worker.md section 6b). A
/// close runs past a hold and its blockers, as admission lets it.
fn stands_down(store: &Store, id: TicketId, closing: bool) -> Result<bool, StoreError> {
    Ok(stopped(&store.events(id)?).is_some()
        || (!closing && (store.is_held(id)? || !store.open_blockers(id)?.is_empty())))
}

/// The row of a ticket `admit` let in to run on `on`, with nothing holding
/// it. The wait its last pass ended in is over: a ticket holding a lane has
/// no row while its pass runs (it opens its own if it waits again, and a job
/// it starts is no wait), and one that took no lane waits on the tick until
/// its job starts, now holding one. The tick and `yard run` both write it,
/// so an explicit pass ends the previous wait as a tick's does.
pub(crate) fn admitted_row(
    store: &Store,
    id: TicketId,
    on: &str,
) -> Result<Option<Waiting>, StoreError> {
    Ok(match store.open_wait(id)? {
        Some(open) if open.holds_lane => None,
        _ => Some(Waiting::new(Reason::Tick).on(on).holding(true)),
    })
}

/// Make `row` the open row of `id`, or end its row when `row` is `None` or
/// the ticket may not wait now: it is closed, parked, held or blocked. The
/// check and the write are one transaction, so a ticket stopped between a
/// scan or a callback deciding its row and this write keeps no open row
/// (worker.md section 6b).
pub(crate) fn write_wait(
    store: &Store,
    id: TicketId,
    row: Option<&Waiting>,
) -> Result<(), StoreError> {
    store.joined(|| {
        let open = store.ticket(id)?.state == TicketState::Open;
        let closing = store.close_requested()?.contains(&id);
        match row {
            Some(waiting) if open && !stands_down(store, id, closing)? => {
                store.wait_set(id, waiting)?;
            }
            _ => {
                store.wait_end(id)?;
            }
        }
        Ok(())
    })
}

/// Record why the ticket waits after its pass (worker.md section 6b): a
/// pass that ended in a wait opens the row with its reason, or keeps it
/// when the reason is the same; one that went on ends it; one that failed
/// waits as `backoff`. A park ended the row with its record; another pass
/// at work, or a lost claim, is not this pass's to record.
fn record_wait(
    config: &Config,
    clock: &Arc<dyn Clock>,
    id: TicketId,
    result: &Result<Report, ConductorError>,
    host: Option<&str>,
) -> Result<(), StoreError> {
    let store = Store::open_configured(config, clock.clone())?;
    let waiting = match result {
        Ok(Report {
            outcome:
                Outcome::Wait {
                    on: Wait::PassRunning,
                    ..
                }
                | Outcome::Park(_),
            ..
        }) => return Ok(()),
        Ok(Report {
            outcome: Outcome::Wait { on, .. },
            ..
        }) => {
            let queued = matches!(on, Wait::ChecksPending)
                && crate::conductor::checks_queued(&store.events(id)?);
            wait_waiting(on, queued, host)
        }
        Ok(Report {
            outcome: Outcome::Done,
            ..
        }) => {
            store.wait_end(id)?;
            return Ok(());
        }
        Err(error) if uncounted(error) => return Ok(()),
        Err(_) => {
            let waiting = Waiting::new(Reason::Backoff);
            match host {
                Some(host) => waiting.on(host),
                None => waiting,
            }
        }
    };
    // The pass took time: its ticket may have been held, blocked or parked
    // since, and its record ended the row. Checked and written together.
    store.joined(|| {
        if stands_down(&store, id, false)? {
            store.wait_end(id)?;
            return Ok(());
        }
        // A `no_model` wait gives its lane up (models.md section 4), and so
        // does a `dispatch_stopped` one (amendment 2026-12-11).
        let holds = !matches!(waiting.reason, Reason::NoModel | Reason::DispatchStopped)
            && store.is_claimed(id)?
            && takes_lane(&store, id)?;
        store.wait_set(id, &waiting.holding(holds))?;
        Ok(())
    })
}

/// What to tell the operator when a pass ended in [`Wait::NoModel`]: the
/// step and that no entry is usable, once per distinct reason. `told` holds
/// the last reason told per ticket and clears when the ticket's pass ends any
/// other way.
fn no_model_notice(
    told: &mut HashMap<TicketId, String>,
    id: TicketId,
    result: &Result<Report, ConductorError>,
) -> Option<String> {
    let Ok(Report {
        outcome: Outcome::Wait {
            step,
            on: Wait::NoModel(why),
        },
        ..
    }) = result
    else {
        told.remove(&id);
        return None;
    };
    (told.insert(id, why.clone()).as_ref() != Some(why))
        .then(|| format!("ticket {id} waits at {step}: no model entry is usable: {why}"))
}

/// Stop the jobs of a ticket yardd has just stopped, or only those under
/// `keys`, which counts as running until this returns, so no pass a release
/// lets in starts beside the stop. A job whose stop fails stays in
/// `unstopped`, for the next tick to try again; a stop of all the ticket's
/// jobs that fails before they are listed leaves the ticket in `unlisted`.
fn stop_jobs(lanes: &dyn Lanes, shared: &Shared, id: TicketId, keys: Option<&[String]>) {
    let stopped = lanes.stop_jobs(id, keys, shared);
    let mut state = shared.lock();
    if keys.is_none() {
        note_stop(&mut state, id, &stopped);
    } else if let Err(error) = &stopped {
        eprintln!("yardd: stopping {id}'s jobs: {error}");
    }
    state.running.remove(&id);
}

/// Record the result of a stop of all of `id`'s jobs: a stop that failed
/// before the jobs were listed leaves the ticket in `unlisted`, for the next
/// tick to try again, and one that got through takes it out.
pub fn note_stop(state: &mut State, id: TicketId, stopped: &Result<(), ServiceError>) {
    match stopped {
        Ok(()) => state.unlisted.remove(&id),
        Err(error) => {
            eprintln!("yardd: stopping {id}'s jobs: {error}");
            state.unlisted.insert(id)
        }
    };
}

/// Errors that neither count toward `limits.pass_errors` nor reset the count:
/// another pass over the ticket is running, or the pass lost its claim, as a
/// close request makes it.
fn uncounted(error: &ConductorError) -> bool {
    matches!(error, ConductorError::PassRunning(_)) || error.claim_lost()
}

/// Undoes a pass's admission when the pass unwinds from a panic: on a
/// normal return [`pass`] does it.
struct Unwind<'a> {
    shared: &'a Shared,
    clock: &'a Arc<dyn Clock>,
    id: TicketId,
    wait: Duration,
}

impl Drop for Unwind<'_> {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            return;
        }
        let again = self.clock.monotonic() + self.wait;
        let mut state = self.shared.lock();
        state.running.remove(&self.id);
        state.not_before.insert(self.id, again);
    }
}

/// The seq of the ticket's latest `unparked` (0 if none), and how many of its
/// stored runs in a row ended in an error since.
fn stored_errors(
    config: &Config,
    clock: &Arc<dyn Clock>,
    id: TicketId,
) -> Result<(i64, u32), StoreError> {
    let store = Store::open_configured(config, clock.clone())?;
    let since = store
        .events(id)?
        .into_iter()
        .rev()
        .find(|event| event.name == UNPARKED)
        .map_or(0, |event| event.seq);
    Ok((since, store.errors_in_a_row(id, since)?))
}

/// Park the ticket with `pass_failed`, at the step its record puts it at.
/// Appended by `yardd`, which holds no claim: the pass that failed may have
/// lost it, and the park is a record either way.
fn park_failed(
    config: &Config,
    clock: &Arc<dyn Clock>,
    id: TicketId,
    error: &str,
) -> Result<(), StoreError> {
    let store = Store::open_configured(config, clock.clone())?;
    let seen = format!(
        "{} passes in a row ended in an error; the last: {error}",
        config.limits.pass_errors
    );
    park_here(&store, id, ParkReason::PassFailed, seen)
}

/// Park the ticket with `reason`, at the step its record puts it at, from
/// outside a pass: appended by `yardd`, which holds no claim.
pub fn park_here(
    store: &Store,
    id: TicketId,
    reason: ParkReason,
    seen: String,
) -> Result<(), StoreError> {
    let ticket = store.ticket(id)?;
    // An unreadable event is no reason not to park: it may be the error.
    let events: Vec<Event> = store
        .events(id)?
        .iter()
        .filter_map(|row| Event::from_row(row).ok())
        .collect();
    let step = match place(Shape::from(&ticket), &Facts::fold(&events), None).position {
        Position::Run(step) | Position::Wait { step, .. } => step,
        Position::Park(report) => report.step,
        Position::Finished => Step::AfterMerge,
    };
    let report = ParkReport {
        step,
        reason,
        seen,
        logs: Vec::new(),
    };
    let (name, payload) = Event::Parked(store.hinted(&ticket.repo, report)).to_row()?;
    store.append_event(id, &name, &payload)?;
    Ok(())
}

/// Stop a lane: park `id` with reason `stopped` and revoke its lane tokens
/// as `by`, in one transaction (or the caller's). The claim stays, so the
/// park holds the ticket; a token the stopped lane holds is refused at once,
/// whatever the lease says, and the lane started after the unpark gets a new
/// one (D-159-1).
pub fn park_stopped(store: &Store, id: TicketId, by: &str, seen: String) -> Result<(), StoreError> {
    store.joined(|| {
        park_here(store, id, ParkReason::Stopped, seen)?;
        store.revoke_lane_tokens(id, by)?;
        Ok(())
    })
}

/// What each repo's tickets spent, as one pass reads it.
pub type Medians = HashMap<String, RepoSpends>;

/// The spend brake: stop the ticket when its cost passes `factor`
/// (`limits.spend_factor`) times the upper median cost of its repo's merged tickets of the same
/// effective tier, by appending [`SPEND_STOPPED`], so it catches a ticket
/// costing far more than its peers, not a large one. With fewer than
/// [`MIN_MERGED`] such tickets, the median of all the repo's merged tickets
/// is used (D-547-1, superseding the same-model grouping of
/// DECISION-t243-1). A ticket that escalated to a dearer model may now trip
/// the brake; that is an outlier worth a look. Cost is each model job's
/// recorded cost, and a started job with none at the median of its step and
/// tier, else of its step, else $0 ([`BrakeSpend`]), on both sides. Checked
/// at launch and before each job starts. Wall time is not spend and is not
/// braked on. Once a role unparks a ticket the brake stopped, it does not
/// stop that ticket again.
pub fn brake(
    store: &Store,
    ticket: TicketId,
    medians: &mut Medians,
    factor: u32,
) -> Result<bool, StoreError> {
    if store
        .events(ticket)?
        .iter()
        .any(|event| event.name == SPEND_STOPPED)
    {
        return Ok(false);
    }
    let repo = store.ticket(ticket)?.repo;
    if !medians.contains_key(&repo) {
        medians.insert(repo.clone(), store.repo_spends(&repo)?);
    }
    let spends = &medians[&repo];
    let tier = store.effective_tier(ticket)?;
    let same_tier: Vec<BrakeSpend> = spends
        .merged
        .iter()
        .filter(|merged| merged.tier == tier)
        .map(|merged| merged.spend)
        .collect();
    let all: Vec<BrakeSpend> = spends.merged.iter().map(|merged| merged.spend).collect();
    let (median_of, sample, median) = match median(&same_tier) {
        Some(median) => ("tier", same_tier.len(), median),
        None => match median(&all) {
            Some(median) => ("all", all.len(), median),
            None => return Ok(false),
        },
    };
    let spend = store.brake_spend(ticket, &spends.medians)?;
    // A cost of zero is a cost, so a median of $0 stops a ticket that spent
    // anything.
    if spend.cost_usd <= f64::from(factor) * median.cost_usd {
        return Ok(false);
    }
    let payload = json!({
        "measure": "cost",
        "tokens": spend.tokens,
        "median_tokens": median.tokens,
        "cost_usd": spend.cost_usd,
        "median_cost_usd": median.cost_usd,
        "median_of": median_of,
        "median_tier": if median_of == "tier" { Some(tier) } else { None },
        "median_sample": sample,
        "estimated_share": spend.runner_estimated_usd / spend.cost_usd,
        "estimated_jobs": spend.estimated_jobs,
        "jobs_at_zero": spend.zero_jobs,
        "factor": factor,
    });
    store.append_event(ticket, SPEND_STOPPED, &payload)?;
    Ok(true)
}

/// A sweep keeps its repo to itself: it does not start beside another lane
/// in its repo, and nothing starts in a repo where a sweep is in flight.
/// Tickets carry no paths yet, so the repo stands for the sweep's paths.
fn sweep_conflict<'a>(ticket: &Ticket, in_flight: impl Iterator<Item = &'a Ticket>) -> bool {
    in_flight
        .filter(|other| other.repo == ticket.repo)
        .any(|other| ticket.kind == TicketKind::Sweep || other.kind == TicketKind::Sweep)
}

/// The upper median tokens and cost of merged tickets, measure by measure;
/// `None` with fewer than [`MIN_MERGED`].
fn median(spends: &[BrakeSpend]) -> Option<BrakeSpend> {
    if spends.len() < MIN_MERGED {
        return None;
    }
    let mut tokens: Vec<i64> = spends.iter().map(|spend| spend.tokens).collect();
    tokens.sort_unstable();
    let mut costs: Vec<f64> = spends.iter().map(|spend| spend.cost_usd).collect();
    costs.sort_unstable_by(f64::total_cmp);
    Some(BrakeSpend {
        tokens: tokens[tokens.len() / 2],
        cost_usd: costs[costs.len() / 2],
        ..BrakeSpend::default()
    })
}

/// `name` cut at a character boundary to at most `max` bytes, with "…"
/// appended when it was cut.
fn cut_name(name: &str, max: usize) -> String {
    if name.len() <= max {
        return name.to_string();
    }
    let mut end = max - "…".len();
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &name[..end])
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    mod builds;
    mod cpu;
    mod limits;
    mod main_read;
    mod quota_feed;
    mod stops;
    mod wait_rows;

    use super::*;
    use crate::ports::PortError;
    use crate::store::testing::{new_ticket, ticket};
    use crate::testing::TempDir;

    /// Every pass ends in an error before reaching the conductor.
    struct Failing;

    impl Lanes for Failing {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            Err(ConductorError::Port(PortError::Failed {
                port: "git",
                message: "cannot lock ref".to_string(),
            }))
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    /// A clock that notes, each time it is read, whether the ticket counts
    /// as running: the store reads it as it appends the park.
    struct Watching {
        shared: Arc<Shared>,
        ticket: TicketId,
        running: Mutex<Vec<bool>>,
    }

    impl Clock for Watching {
        fn now(&self) -> Timestamp {
            let running = self.shared.lock().running.contains(&self.ticket);
            self.running.lock().unwrap().push(running);
            Timestamp(1_000_000)
        }
    }

    /// A config whose files live in a dir of the test's own, and the guard
    /// that removes that dir when the test ends, pass or fail: hold it for
    /// as long as the config is in use.
    fn config(name: &str) -> (Config, TempDir) {
        let dir = TempDir::new("disp", name);
        let mut config =
            Config::parse(&crate::config::testing::text("yard.db"), dir.path()).unwrap();
        // No repo names its checks: any failed check on main makes it red.
        for repo in config.repos.values_mut() {
            repo.required_checks.clear();
            repo.main_checks.clear();
        }
        (config, dir)
    }

    /// A failed backup that took longer than `backup_retry_secs` still waits
    /// that long after it ends (D22): the deadline is read after the
    /// attempt, not before it. A failure alerts the owner, once a day.
    #[test]
    fn a_slow_failed_backup_waits_the_retry_delay_after_it_ends() {
        let (config, _dir) = config("backup-slow");
        let retry = config.service.backup_retry_secs;
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let mut dispatcher =
            Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
        let tries = std::cell::Cell::new(0);
        let fail = |took: u64| {
            let fake = fake.clone();
            let tries = &tries;
            move |_: &Dispatcher, _: Timestamp| {
                tries.set(tries.get() + 1);
                fake.advance(Duration::from_secs(took));
                Err(DispatchError::Backup {
                    path: PathBuf::from("backups"),
                    source: std::io::Error::other("no space left"),
                })
            }
        };
        let now = Timestamp(1_000);
        // An attempt that ran twice the retry delay before it failed.
        assert!(dispatcher.backup_by(now, fail(2 * retry)).is_err());
        assert_eq!(tries.get(), 1);
        // Half the delay after it ended, the next tick does not try again.
        fake.advance(Duration::from_secs(retry / 2));
        assert!(dispatcher.backup_by(now, fail(0)).is_ok());
        assert_eq!(tries.get(), 1);
        // The whole delay after it ended, it does.
        fake.advance(Duration::from_secs(retry / 2));
        assert!(dispatcher.backup_by(now, fail(0)).is_err());
        assert_eq!(tries.get(), 2);

        let alerts = dispatcher
            .store
            .posts_since(Timestamp(0))
            .unwrap()
            .into_iter()
            .filter(|post| post.kind == crate::store::PostKind::Alert)
            .collect::<Vec<_>>();
        assert_eq!(alerts.len(), 1, "one alert a day, however many attempts");
        assert_eq!(alerts[0].addressee, "owner");
        assert!(
            alerts[0].body.contains("no space left"),
            "{}",
            alerts[0].body
        );
    }

    /// The tick stores the session log of a job this host ran itself, and
    /// past `keep_days` a run of a closed ticket loses its events and keeps
    /// its row while one of an open ticket keeps both.
    #[test]
    fn the_tick_stores_local_session_logs_and_deletes_old_ones() {
        let (config, _dir) = config("session-log");
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let open = ticket(&store, "open", &[]).id;
        let closed = ticket(&store, "closed", &[]).id;
        let key = |ticket: TicketId| format!("t-{}-build-1000-1", ticket.0);
        for ticket in [open, closed] {
            let dir = config.jobs.state.join(key(ticket));
            std::fs::create_dir_all(&dir).unwrap();
            let lines = [
                serde_json::json!({"kind": "said", "at": 1_000, "text": "kept"}),
                serde_json::json!({"kind": "end", "at": 1_001, "status": "DONE", "text": ""}),
            ];
            let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
            std::fs::write(dir.join("events.jsonl"), text).unwrap();
        }
        store.close_ticket(closed).unwrap();
        let dispatcher = Dispatcher::new(
            config.clone(),
            clock,
            Arc::new(Failing),
            Arc::new(Shared::new(1)),
        )
        .unwrap();
        dispatcher.keep_session_log();
        for ticket in [open, closed] {
            let run = store.session_run(&key(ticket)).unwrap().unwrap();
            assert_eq!(store.session_events(run.id).unwrap().len(), 2);
        }
        let days = config.session_log.keep_days + 1;
        fake.advance(Duration::from_secs(days * 24 * 60 * 60));
        dispatcher.keep_session_log();
        let gone = store.session_run(&key(closed)).unwrap().unwrap();
        assert!(store.session_events(gone.id).unwrap().is_empty());
        assert_eq!(gone.events, 2);
        let kept = store.session_run(&key(open)).unwrap().unwrap();
        assert_eq!(store.session_events(kept.id).unwrap().len(), 2);
    }

    /// A job directory of a closed ticket goes once its job has ended and
    /// its log is stored; one still running, one of an open ticket and one
    /// whose job has not ended stay (D21).
    #[test]
    fn the_tick_removes_the_job_directories_of_a_closed_ticket_once_stored() {
        let (config, _dir) = config("job-dirs");
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let open = ticket(&store, "open", &[]).id;
        let closed = ticket(&store, "closed", &[]).id;
        store.close_ticket(closed).unwrap();
        let make = |key: String, events: bool, exit: bool| {
            let dir = config.jobs.state.join(&key);
            std::fs::create_dir_all(&dir).unwrap();
            if events {
                let lines = [
                    serde_json::json!({"kind": "said", "at": 1_000, "text": "kept"}),
                    serde_json::json!({"kind": "end", "at": 1_001, "status": "DONE", "text": ""}),
                ];
                let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
                std::fs::write(dir.join("events.jsonl"), text).unwrap();
            }
            if exit {
                std::fs::write(dir.join("exit"), "ended").unwrap();
            }
            dir
        };
        let model = |ticket: TicketId| format!("t-{}-build-1000-1", ticket.0);
        let ended_model = make(model(closed), true, true);
        let ended_check = make(format!("t-{}-check-1000-2", closed.0), false, true);
        let ended_base = make(format!("t-{}-check-1000-2-base", closed.0), false, true);
        let running = make(format!("t-{}-build-1000-3", closed.0), true, false);
        let of_open = make(model(open), true, true);
        let dispatcher = Dispatcher::new(
            config.clone(),
            clock,
            Arc::new(Failing),
            Arc::new(Shared::new(1)),
        )
        .unwrap();
        dispatcher.keep_session_log();
        for gone in [&ended_model, &ended_check, &ended_base] {
            assert!(!gone.exists(), "{gone:?} stays");
        }
        for kept in [&running, &of_open] {
            assert!(kept.exists(), "{kept:?} goes");
        }
        // Its log was stored before the directory went.
        let run = store.session_run(&model(closed)).unwrap().unwrap();
        assert_eq!(store.session_events(run.id).unwrap().len(), 2);
    }

    /// A job that ended with an unterminated last event keeps it: the tick
    /// stores it as an `unreadable` event before it removes the directory,
    /// so the removal never discards an event not yet stored (D21).
    #[test]
    fn the_tick_stores_a_torn_last_event_before_it_removes_the_directory() {
        let (config, _dir) = config("job-dirs-torn");
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let closed = ticket(&store, "closed", &[]).id;
        store.close_ticket(closed).unwrap();
        let key = format!("t-{}-build-1000-1", closed.0);
        let dir = config.jobs.state.join(&key);
        std::fs::create_dir_all(&dir).unwrap();
        let said = serde_json::json!({"kind": "said", "at": 1_000, "text": "kept"});
        std::fs::write(dir.join("events.jsonl"), format!("{said}\n{{\"kind\":\"sa")).unwrap();
        std::fs::write(dir.join("exit"), "lost").unwrap();
        let dispatcher = Dispatcher::new(
            config.clone(),
            clock,
            Arc::new(Failing),
            Arc::new(Shared::new(1)),
        )
        .unwrap();
        dispatcher.keep_session_log();
        assert!(!dir.exists());
        let run = store.session_run(&key).unwrap().unwrap();
        let kinds: Vec<String> = store
            .session_events(run.id)
            .unwrap()
            .into_iter()
            .map(|event| event.kind)
            .collect();
        assert_eq!(kinds, ["said", "unreadable"]);
    }

    /// Once a day the dispatcher deletes the GitHub calls older than
    /// `[store] github_call_days` (D21).
    #[test]
    fn the_daily_delete_removes_github_calls_past_their_days() {
        let (config, _dir) = config("github-calls");
        let days = u64::from(config.store.github_call_days);
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let mut dispatcher = Dispatcher::new(
            config,
            clock.clone(),
            Arc::new(Failing),
            Arc::new(Shared::new(1)),
        )
        .unwrap();
        let call = |route: &str| crate::store::GithubCall {
            app: "agents".to_string(),
            method: "GET".to_string(),
            route: route.to_string(),
            status: Some(200),
            remaining: None,
            ticket: None,
            actor: None,
            outcome: None,
        };
        let routes = |store: &Store| -> Vec<String> {
            let all = store.github_calls(Timestamp(0)).unwrap();
            all.into_iter().map(|(_, call)| call.route).collect()
        };
        dispatcher.store.record_github_call(&call("/old")).unwrap();
        fake.advance(Duration::from_secs((days - 1) * 86_400));
        dispatcher.store.record_github_call(&call("/new")).unwrap();
        dispatcher.delete_old_spans(clock.now());
        assert_eq!(routes(&dispatcher.store), ["/old", "/new"]);
        fake.advance(Duration::from_secs(2 * 86_400));
        dispatcher.delete_old_spans(clock.now());
        assert_eq!(routes(&dispatcher.store), ["/new"]);
    }

    /// Order O8 (D-531-1): the post goes to `[console] triage`, not to the
    /// repo's `import.triage`, which defaults to `surveyor`.
    #[test]
    fn an_untriaged_bug_is_posted_to_the_console_triage_role() {
        let dir = TempDir::new("disp", "triage-role");
        let text = format!(
            "{}\n[console]\nlisten = \"127.0.0.1:0\"\ntriage = \"flywheel\"\n",
            crate::config::testing::text("yard.db")
        );
        let config = Config::parse(&text, dir.path()).unwrap();
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let planned = ticket(&store, "planned", &[]).id;
        store.set_milestone(planned, Some("v1")).unwrap();
        let from = ticket(&store, "from", &[]).id;
        let mut new = crate::store::testing::new_ticket("Drops an item", &[]);
        new.kind = crate::store::TicketKind::Bug;
        let bug = store.new_ticket(&new).unwrap().id;
        store
            .append_event(from, "flake.filed", &serde_json::json!({"ticket": bug}))
            .unwrap();
        fake.advance(Duration::from_secs(24 * 60 * 60));
        let dispatcher =
            Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
        dispatcher.ask_triage();
        let asked = store
            .events(bug)
            .unwrap()
            .into_iter()
            .find(|event| event.name == crate::store::TRIAGE_ASKED)
            .unwrap();
        assert_eq!(asked.payload["to"], "flywheel");
    }

    /// With a cap of one, ticket A finishing and ticket B starting never
    /// shows two lanes in use: the claims and the running set are read
    /// together.
    #[test]
    fn lanes_in_use_never_counts_a_finished_ticket_and_the_one_that_replaced_it() {
        let (config, _dir) = config("lanes-handover");
        let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let tickets = [ticket(&store, "a", &[]).id, ticket(&store, "b", &[]).id];
        let host = holder(&config.service.host);
        let shared = Arc::new(Shared::new(1));
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let handover = {
            let (shared, done, host) = (shared.clone(), done.clone(), host.clone());
            let (database, clock) = (config.database.clone(), clock.clone());
            std::thread::spawn(move || {
                let store = Store::open(&database, clock).unwrap();
                let lease = Duration::from_secs(60);
                for round in 0..2000 {
                    let this = tickets[round % 2];
                    // A pass is marked running, then claims; it releases its
                    // claim, then loses the mark.
                    shared.lock().running.insert(this);
                    store.claim(this, &host, lease).unwrap();
                    store.release_claim(this, &host).unwrap();
                    shared.lock().running.remove(&this);
                }
                done.store(true, std::sync::atomic::Ordering::SeqCst);
            })
        };
        let mut most = 0;
        while !done.load(std::sync::atomic::Ordering::SeqCst) {
            let lanes = host_lanes(&store, &config, &shared, &config.service.host).unwrap();
            most = most.max(lanes.taking.len());
        }
        handover.join().unwrap();
        assert!(most <= 1, "{most} lanes in use at once, with a cap of one");
    }

    /// Run passes that error until the error count reaches [`MAX_ERRORS`].
    fn fail_out(config: &Config, shared: &Shared, clock: &Arc<dyn Clock>, id: TicketId) {
        for _ in 0..MAX_ERRORS {
            shared.lock().running.insert(id);
            assert!(pass(&Failing, shared, clock, config, id).is_err());
        }
    }

    #[test]
    fn a_ticket_counts_as_running_until_its_pass_failed_park_is_written() {
        let (config, _dir) = config("running");
        let shared = Arc::new(Shared::new(1));
        let watching = Arc::new(Watching {
            shared: shared.clone(),
            ticket: TicketId(1),
            running: Mutex::new(Vec::new()),
        });
        let clock: Arc<dyn Clock> = watching.clone();
        let id = ticket(
            &Store::open(&config.database, clock.clone()).unwrap(),
            "a",
            &[],
        )
        .id;
        watching.running.lock().unwrap().clear();

        fail_out(&config, &shared, &clock, id);

        let store = Store::open(&config.database, clock.clone()).unwrap();
        assert_eq!(store.events(id).unwrap().last().unwrap().name, "parked");
        // The last read is the park's append.
        assert_eq!(watching.running.lock().unwrap().last(), Some(&true));
        assert!(!shared.lock().running.contains(&id));
        assert!(!shared.lock().errors.contains_key(&id));
    }

    #[test]
    fn a_pass_failed_park_gets_the_hints_its_text_matches() {
        let (mut config, _dir) = config("pass-failed-hint");
        config
            .repos
            .get_mut("example/widgets")
            .unwrap()
            .environment_hints = vec![
            crate::config::EnvironmentHint {
                pattern: "cannot lock ref".to_string(),
                hint: "clear the stale lock file".to_string(),
            },
            crate::config::EnvironmentHint {
                pattern: "no such text".to_string(),
                hint: "not added".to_string(),
            },
        ];
        let shared = Shared::new(1);
        let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;

        fail_out(&config, &shared, &clock, id);

        let park = store.events(id).unwrap().pop().unwrap();
        assert_eq!(park.name, "parked");
        let seen = park.payload["seen"].as_str().unwrap();
        assert!(
            seen.ends_with("cannot lock ref\nclear the stale lock file"),
            "{seen}"
        );
        assert!(!seen.contains("not added"), "{seen}");
    }

    #[test]
    fn a_park_that_fails_keeps_the_count_so_the_next_error_parks_again() {
        let (config, _dir) = config("park-fails");
        let shared = Shared::new(1);
        let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        // No such ticket in the store: the park cannot be written.
        let missing = TicketId(1);
        Store::open(&config.database, clock.clone()).unwrap();

        fail_out(&config, &shared, &clock, missing);
        assert_eq!(
            shared.lock().errors.get(&missing).map(|(_, count)| *count),
            Some(MAX_ERRORS)
        );
        assert!(!shared.lock().running.contains(&missing));

        // The ticket appears; the next error parks it.
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = store.new_ticket(&new_ticket("a", &[])).unwrap().id;
        assert_eq!(id, missing);
        shared.lock().running.insert(id);
        assert!(pass(&Failing, &shared, &clock, &config, id).is_err());
        assert_eq!(store.events(id).unwrap().last().unwrap().name, "parked");
        assert!(!shared.lock().errors.contains_key(&id));
    }

    /// Every pass ends in the error `0` makes: a lost claim, as a pass
    /// waiting on a job sees once a close request drops it, or another pass
    /// over the ticket at work.
    struct Losing(fn(TicketId) -> ConductorError);

    impl Lanes for Losing {
        fn pass(&self, id: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            Err(self.0(id))
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    #[test]
    fn a_lost_claim_after_a_close_request_neither_counts_nor_parks() {
        let lost: [fn(TicketId) -> ConductorError; 2] = [
            // The conductor's renewal in a job wait.
            |ticket| {
                ConductorError::Store(StoreError::ClaimLost {
                    ticket,
                    holder: "run@h".to_string(),
                })
            },
            // The gate's check before a queued start.
            |_| {
                ConductorError::Port(PortError::ClaimLost {
                    port: "yardd",
                    message: "lost".to_string(),
                })
            },
        ];
        for (n, lost) in lost.into_iter().enumerate() {
            let (config, _dir) = config(&format!("claim-lost-{n}"));
            let shared = Shared::new(1);
            let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(
                Timestamp(1_000_000),
            ));
            let store = Store::open(&config.database, clock.clone()).unwrap();
            let id = ticket(&store, "a", &[]).id;
            let close = json!({"reason": "duplicate", "by": "flywheel"});
            store.append_event(id, "close.requested", &close).unwrap();

            for _ in 0..MAX_ERRORS {
                shared.lock().running.insert(id);
                assert!(pass(&Losing(lost), &shared, &clock, &config, id).is_err());
            }
            let last = store.events(id).unwrap().pop().unwrap();
            assert_eq!(last.name, "close.requested", "case {n}");
            assert!(!shared.lock().errors.contains_key(&id), "case {n}");
            assert!(!shared.lock().running.contains(&id), "case {n}");
        }
    }

    #[test]
    fn pass_running_errors_neither_count_nor_park() {
        let (config, _dir) = config("pass-running");
        let shared = Shared::new(1);
        let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;

        for _ in 0..MAX_ERRORS {
            shared.lock().running.insert(id);
            assert!(matches!(
                pass(
                    &Losing(ConductorError::PassRunning),
                    &shared,
                    &clock,
                    &config,
                    id
                ),
                Err(ConductorError::PassRunning(_))
            ));
        }
        assert!(reasons(&store, id).is_empty());
        assert!(!shared.lock().errors.contains_key(&id));
    }

    /// A pass that never held the pass lock began no merge call, so its
    /// cleanup must keep another pass's in-flight merge fence: a merge
    /// hold stays refused while the first pass's GitHub call can land.
    struct WaitingOnPass;

    impl Lanes for WaitingOnPass {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            Ok(Report {
                outcome: Outcome::Wait {
                    step: Step::Merge,
                    on: Wait::PassRunning,
                },
                alerts: Vec::new(),
            })
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    #[test]
    fn a_pass_lock_refusal_keeps_another_pass_in_flight_merge_fence() {
        let (config, _dir) = config("pass-running-fence");
        let shared = Shared::new(1);
        let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        let lease = Duration::from_secs(60);
        let holder = "lane-a";
        store.claim(id, holder, lease).unwrap();
        let held = crate::store::Held {
            ticket: id,
            holder,
            lease,
        };
        // Another pass's merge call is under way: a hold is refused.
        assert_eq!(store.begin_merge(held).unwrap(), None);
        let refused = || {
            matches!(
                store.set_merge_hold(id, true, "flywheel", Some("wait")),
                Err(StoreError::Refused { .. })
            )
        };
        assert!(refused());

        // A second pass refused by the pass lock owns no call: the fence
        // stays, as an error and as a wait.
        shared.lock().running.insert(id);
        assert!(matches!(
            pass(
                &Losing(ConductorError::PassRunning),
                &shared,
                &clock,
                &config,
                id
            ),
            Err(ConductorError::PassRunning(_))
        ));
        assert!(refused(), "an error refusal cleared the fence");
        assert!(pass(&WaitingOnPass, &shared, &clock, &config, id).is_ok());
        assert!(refused(), "a wait refusal cleared the fence");

        // A pass that ran still ends the fence when it ends.
        shared.lock().running.insert(id);
        assert!(pass(&Failing, &shared, &clock, &config, id).is_err());
        store
            .set_merge_hold(id, true, "flywheel", Some("wait"))
            .unwrap();
    }

    #[test]
    fn admission_refuses_a_ticket_whose_pass_is_running() {
        let (config, _dir) = config("admit-running");
        let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        let shared = Shared::new(1);
        shared.lock().running.insert(id);

        let admitted = admit(
            &store,
            &config,
            &Failing,
            &shared,
            id,
            None,
            &mut Default::default(),
        );
        assert_eq!(
            admitted.unwrap(),
            Err(format!("a pass over {id} is running"))
        );
        assert!(shared.lock().running.contains(&id));
    }

    /// Every pass waits on a GitHub rate limit that asked for this long.
    struct Limited(Duration);

    impl Lanes for Limited {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            let outcome = Outcome::Wait {
                step: Step::WaitCi,
                on: Wait::RateLimited(self.0),
            };
            Ok(Report {
                outcome,
                alerts: Vec::new(),
            })
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    #[test]
    fn a_tick_drops_an_upload_left_an_hour() {
        let (config, _dir) = config("upload-sweep");
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let limits = crate::store::FileLimits {
            floor_bytes: 0,
            ..Default::default()
        };
        let file = store.add_file("a.txt", b"a", "surveyor", &limits).unwrap();
        let upload = store.begin_upload("b.txt", 1, "surveyor", &limits).unwrap();
        let shared = Arc::new(Shared::new(1));
        let mut dispatcher = Dispatcher::new(
            config.clone(),
            clock,
            Arc::new(Limited(Duration::ZERO)),
            shared,
        )
        .unwrap();
        fake.advance(Duration::from_secs(61 * 60));
        dispatcher.tick().unwrap();
        assert!(store.file(file.id).unwrap().is_none());
        let kept = store.files_dir().unwrap().join(".uploads");
        assert!(!kept.join(upload.to_string()).exists());
    }

    #[test]
    fn a_rate_limited_ticket_waits_as_long_as_github_asked() {
        let (config, _dir) = config("rate-limited");
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let id = ticket(
            &Store::open(&config.database, clock.clone()).unwrap(),
            "a",
            &[],
        )
        .id;
        let wait = Duration::from_secs(config.service.wait_secs);
        let asked = wait * 10;
        let shared = Arc::new(Shared::new(1));
        let mut dispatcher =
            Dispatcher::new(config.clone(), clock, Arc::new(Limited(asked)), shared).unwrap();

        assert_eq!(dispatcher.tick().unwrap(), [id]);
        dispatcher.settle();
        fake.advance(wait);
        assert_eq!(dispatcher.tick().unwrap(), []);
        fake.advance(asked - wait);
        assert_eq!(dispatcher.tick().unwrap(), [id]);
        dispatcher.settle();
    }

    /// `config` with one build entry, on provider `p-build`, at every tier,
    /// and `lanes` lanes on its host.
    fn one_build_entry(mut config: Config, lanes: u32) -> Config {
        let entry = crate::config::Model {
            model: "builder".to_string(),
            effort: None,
            family: "family-a".to_string(),
            provider: Some("p-build".to_string()),
            quota_key: None,
            display: None,
            harness: None,
        };
        config.models.build = crate::config::Step(crate::config::Tiers {
            small: vec![entry.clone()],
            normal: vec![entry.clone()],
            deep: vec![entry],
        });
        let host = config.service.host.clone();
        config.hosts.get_mut(&host).unwrap().lanes = lanes;
        config
    }

    /// `id`'s record as it stands once its questions are done: its next job
    /// is its build.
    fn at_build(store: &Store, id: TicketId) {
        let claimed = json!({
            "holder": "earlier",
            "worktree": {"path": "worktrees/earlier", "branch": "yard/earlier"},
        });
        store.append_event(id, "claim.done", &claimed).unwrap();
        let asked = json!({"job": 9, "questions": []});
        store.append_event(id, "questions.done", &asked).unwrap();
    }

    /// The `quota:` alerts and clearing notes `yardd` has posted.
    fn quota_posts(store: &Store) -> Vec<crate::store::Post> {
        let posts = store.posts_since(Timestamp(0)).unwrap();
        posts
            .into_iter()
            .filter(|post| post.body.starts_with("Wait quota:"))
            .collect()
    }

    /// models.md M2: twenty ready tickets and no build entry with quota give
    /// one alert to flywheel, and no pass runs.
    #[test]
    fn twenty_ready_tickets_and_no_passing_build_entry_give_one_alert_and_no_pass() {
        let (config, _dir) = config("quota-twenty");
        let config = one_build_entry(config, 20);
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let ids: Vec<TicketId> = (0..20)
            .map(|n| ticket(&store, &format!("t{n}"), &[]).id)
            .collect();
        for id in &ids {
            at_build(&store, *id);
        }
        store
            .quota_depleted("p-build", Timestamp(1_000 + 3 * 60 * 60_000))
            .unwrap();
        let shared = Arc::new(Shared::new(20));
        let mut dispatcher =
            Dispatcher::new(config.clone(), clock, Arc::new(Failing), shared).unwrap();

        assert_eq!(dispatcher.tick().unwrap(), []);
        let open = store.open_conditions().unwrap();
        assert_eq!(open.len(), 1, "{open:?}");
        assert_eq!(open[0].name, "quota:build");
        assert_eq!(open[0].role, "flywheel");
        assert_eq!(open[0].tickets, ids);
        for minutes in [10, 20, 30, 40] {
            fake.step(Timestamp(1_000 + minutes * 60_000));
            assert_eq!(dispatcher.tick().unwrap(), []);
        }

        let posts = quota_posts(&store);
        assert_eq!(posts.len(), 1, "{posts:?}");
        assert_eq!(posts[0].addressee, "flywheel");
        assert_eq!(posts[0].kind, crate::store::PostKind::Alert);
        let body = &posts[0].body;
        assert!(body.contains("20 tickets wait"), "{body}");
        assert!(body.contains("p-build depleted until"), "{body}");
        for id in &ids {
            assert!(
                store
                    .events(*id)
                    .unwrap()
                    .iter()
                    .all(|e| e.name != "parked")
            );
            assert!(store.jobs(*id).unwrap().is_empty());
        }
    }

    /// F-1241, F-1242: an entry the ticket's `not-harness` mark passes over
    /// does not count as one that may run: with it and a depleted entry
    /// the list has none, and twenty ready tickets so marked wait under one
    /// condition with no pass run.
    #[test]
    fn a_marked_off_entry_with_a_depleted_one_leaves_no_entry_and_no_pass_runs() {
        let (mut config, _dir) = config("quota-marked");
        let entry = |model: &str, provider: &str, harness: Option<&str>| crate::config::Model {
            model: model.to_string(),
            effort: None,
            family: "family-a".to_string(),
            provider: Some(provider.to_string()),
            quota_key: None,
            display: None,
            harness: harness.map(str::to_string),
        };
        let list = vec![
            entry("marked", "p-free", Some("claude")),
            entry("depleted", "p-out", None),
        ];
        config.models.build = crate::config::Step(crate::config::Tiers {
            small: list.clone(),
            normal: list.clone(),
            deep: list,
        });
        let host = config.service.host.clone();
        config.hosts.get_mut(&host).unwrap().lanes = 20;
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let ids: Vec<TicketId> = (0..20)
            .map(|n| ticket(&store, &format!("t{n}"), &[]).id)
            .collect();
        for id in &ids {
            at_build(&store, *id);
            store
                .set_not_harness(*id, "claude", false, "surveyor")
                .unwrap();
        }
        store
            .quota_depleted("p-out", Timestamp(1_000 + 3 * 60 * 60_000))
            .unwrap();
        let shared = Arc::new(Shared::new(20));
        let mut dispatcher =
            Dispatcher::new(config.clone(), clock, Arc::new(Failing), shared).unwrap();

        assert_eq!(dispatcher.tick().unwrap(), []);

        let open = store.open_conditions().unwrap();
        assert_eq!(open.len(), 1, "{open:?}");
        assert_eq!(open[0].name, "quota:build");
        assert_eq!(open[0].tickets, ids);
        assert!(
            open[0]
                .detail
                .as_deref()
                .unwrap()
                .contains("p-out depleted")
        );
        for id in &ids {
            assert!(store.jobs(*id).unwrap().is_empty());
        }
        // With the mark gone from one ticket its free entry runs, so the
        // ticket is no longer kept from launching.
        store
            .set_not_harness(ids[0], "claude", true, "surveyor")
            .unwrap();
        let launched = dispatcher.tick().unwrap();
        dispatcher.settle();
        assert_eq!(launched, [ids[0]]);
    }

    /// Lanes whose host refuses the harness of the entry on `p-free` and so
    /// picks none: what the pick says of each entry is `skipped`.
    struct HostRefuses;

    impl Lanes for HostRefuses {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            panic!("no pass may run")
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }

        fn pick(
            &self,
            _: TicketId,
            _: &str,
            _: crate::ports::job_runner::JobKind,
            _: crate::types::Tier,
            quota: &crate::ports::job_runner::QuotaView,
        ) -> Option<crate::ports::job_runner::Pick> {
            let out = quota.held["p-out"].clone();
            Some(crate::ports::job_runner::Pick {
                chosen: None,
                skipped: vec![
                    (
                        "free".to_string(),
                        "this host refuses harness claude".to_string(),
                    ),
                    ("out".to_string(), out),
                ],
                list: Vec::new(),
                marked: Vec::new(),
                harness_gap: false,
            })
        }
    }

    /// F-1241: the host's own refusals count too: an entry on a provider
    /// with room that the ticket's host refuses the harness of leaves the
    /// ticket with no entry, and it waits on quota with no pass run.
    #[test]
    fn an_entry_the_host_refuses_does_not_count_as_one_that_may_run() {
        let (mut config, _dir) = config("quota-host-refuses");
        let entry = |model: &str, provider: &str| crate::config::Model {
            model: model.to_string(),
            effort: None,
            family: "family-a".to_string(),
            provider: Some(provider.to_string()),
            quota_key: None,
            display: None,
            harness: None,
        };
        let list = vec![entry("free", "p-free"), entry("out", "p-out")];
        config.models.build = crate::config::Step(crate::config::Tiers {
            small: list.clone(),
            normal: list.clone(),
            deep: list,
        });
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "refused", &[]).id;
        at_build(&store, id);
        store
            .quota_depleted("p-out", Timestamp(1_000 + 3 * 60 * 60_000))
            .unwrap();
        let shared = Arc::new(Shared::new(4));
        let mut dispatcher = Dispatcher::new(config, clock, Arc::new(HostRefuses), shared).unwrap();

        assert_eq!(dispatcher.tick().unwrap(), []);

        let open = store.open_conditions().unwrap();
        assert_eq!(open[0].name, "quota:build");
        assert_eq!(open[0].tickets, [id]);
    }

    /// F-1211: the condition names the providers of every holder: ready
    /// tickets kept from launching, written by the dispatcher, do not
    /// replace the reasons a pass left for a ticket in flight.
    #[test]
    fn keeping_quota_names_the_reasons_of_in_flight_and_ready_holders_together() {
        let (config, _dir) = config("quota-reasons");
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let flying = ticket(&store, "flies", &[]).id;
        let ready = ticket(&store, "ready", &[]).id;
        let later = Timestamp(10_000_000);
        store.quota_depleted("p-x", later).unwrap();
        store.quota_depleted("p-y", later).unwrap();
        let out = store.quota_view(&config.quota).unwrap().held;
        store
            .quota_keep("quota:build", &[(flying, vec![out["p-x"].clone()])], |_| {
                true
            })
            .unwrap();
        let dispatcher =
            Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(4))).unwrap();
        let skipped =
            BTreeMap::from([("build".to_string(), vec![(ready, vec![out["p-y"].clone()])])]);

        dispatcher
            .keep_quota(&skipped, &BTreeSet::from([flying]))
            .unwrap();

        let open = store.open_conditions().unwrap();
        assert_eq!(open[0].tickets, [flying, ready]);
        let detail = open[0].detail.as_deref().unwrap();
        assert!(detail.contains("p-x depleted"), "{detail}");
        assert!(detail.contains("p-y depleted"), "{detail}");
    }

    /// models.md M2: with one entry, twenty tickets out of quota give one
    /// alert and no park, and run again once the backoff has passed; the
    /// condition closes with a note.
    #[test]
    fn with_one_entry_twenty_tickets_wait_without_parking_and_run_after_the_backoff() {
        let (config, _dir) = config("quota-backoff");
        let config = one_build_entry(config, 20);
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let ids: Vec<TicketId> = (0..20)
            .map(|n| ticket(&store, &format!("t{n}"), &[]).id)
            .collect();
        for id in &ids {
            at_build(&store, *id);
        }
        let backoff = u64::from(config.quota.backoff_minutes) * 60;
        let reset = Timestamp(1_000).plus(Duration::from_secs(backoff + 15 * 60));
        store.quota_depleted("p-build", reset).unwrap();
        let shared = Arc::new(Shared::new(20));
        let mut dispatcher =
            Dispatcher::new(config.clone(), clock, Arc::new(Failing), shared).unwrap();

        assert_eq!(dispatcher.tick().unwrap(), []);
        fake.advance(Duration::from_secs(backoff));
        assert_eq!(dispatcher.tick().unwrap(), []);
        assert_eq!(quota_posts(&store).len(), 1);
        for id in &ids {
            assert!(
                store
                    .events(*id)
                    .unwrap()
                    .iter()
                    .all(|e| e.name != "parked")
            );
        }

        fake.step(reset);
        let launched = dispatcher.tick().unwrap();
        dispatcher.settle();
        assert_eq!(launched, ids);
        assert!(store.open_conditions().unwrap().is_empty());
        let posts = quota_posts(&store);
        assert_eq!(posts.len(), 2, "{posts:?}");
        assert_eq!(posts[1].kind, crate::store::PostKind::Closed);
        assert_eq!(posts[1].reply_to, Some(posts[0].id));
    }

    /// models.md section 4 (F-1207): a ticket whose pass left it waiting on
    /// `quota:<step>` takes no lane while it waits, so on a one-lane host
    /// another ticket whose models have quota runs; when the quota is back
    /// it takes a lane through admission again.
    #[test]
    fn a_ticket_waiting_on_quota_holds_no_lane_against_the_cap() {
        let (config, _dir) = config("quota-lane");
        let config = one_build_entry(config, 1);
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let waiting = ticket(&store, "waits", &[]).id;
        let other = ticket(&store, "runs", &[]).id;
        at_build(&store, waiting);
        let me = holder(&config.service.host);
        store
            .claim(waiting, &me, Duration::from_secs(3600))
            .unwrap();
        store.condition_hold("quota:review", waiting).unwrap();
        let shared = Arc::new(Shared::new(1));
        // The pass that left it waiting has backed off, as a wait does.
        let later = clock.monotonic() + Duration::from_secs(600);
        shared.lock().not_before.insert(waiting, later);
        let mut dispatcher =
            Dispatcher::new(config.clone(), clock, Arc::new(Failing), shared).unwrap();

        let held = store.held_by(&me).unwrap();
        assert_eq!(held, [waiting]);
        assert!(!takes_lane(&store, waiting).unwrap());
        let launched = dispatcher.tick().unwrap();
        dispatcher.settle();

        assert_eq!(launched, [other]);
    }

    /// models.md M6: a ticket whose pass waited `no_model` holds no lane,
    /// so on a one-lane host another ticket runs beside it.
    #[test]
    fn a_ticket_waiting_on_no_model_holds_no_lane_against_the_cap() {
        let (config, _dir) = config("no-model-lane");
        let config = one_build_entry(config, 1);
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let waiting = ticket(&store, "waits", &[]).id;
        let other = ticket(&store, "runs", &[]).id;
        at_build(&store, waiting);
        let me = holder(&config.service.host);
        store
            .claim(waiting, &me, Duration::from_secs(3600))
            .unwrap();
        // A fresh `Shared`, as after a restart of yardd: the wait is the
        // stored row alone.
        let shared = Arc::new(Shared::new(1));
        let later = clock.monotonic() + Duration::from_secs(600);
        shared.lock().not_before.insert(waiting, later);
        let mut dispatcher =
            Dispatcher::new(config.clone(), clock, Arc::new(Failing), shared).unwrap();
        store.yardd_ticked().unwrap();
        let row = Waiting::new(Reason::NoModel)
            .on(&config.service.host)
            .detail("p-build (refused)")
            .holding(false);
        assert!(store.wait_set(waiting, &row).unwrap());
        // The status and the console count lanes the same way admission does.
        let used =
            lanes_in_use(&store, &[waiting], &BTreeSet::new(), &BTreeSet::new(), None).unwrap();
        assert!(used.taking.is_empty(), "{used:?}");
        assert_eq!(used.held_parked, [waiting]);

        let launched = dispatcher.tick().unwrap();
        dispatcher.settle();

        assert_eq!(launched, [other]);
    }

    /// models.md M6 (F-2284): a `no_model` wait whose retry time has come
    /// while another ticket fills the lane cap is refused by admission, and
    /// the refusal's row keeps the lane given up: the next tick still
    /// refuses it, and it never runs over the cap.
    #[test]
    fn a_no_model_wait_refused_for_the_cap_stays_without_a_lane() {
        let (config, _dir) = config("no-model-refused");
        let config = one_build_entry(config, 1);
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let waiting = ticket(&store, "waits", &[]).id;
        let full = ticket(&store, "full", &[]).id;
        let me = holder(&config.service.host);
        for id in [waiting, full] {
            at_build(&store, id);
            store.claim(id, &me, Duration::from_secs(3600)).unwrap();
        }
        let shared = Arc::new(Shared::new(1));
        let mut dispatcher =
            Dispatcher::new(config.clone(), clock, Arc::new(Failing), shared).unwrap();
        store.yardd_ticked().unwrap();
        // Its pass ended in `no_model`, and its retry time is past.
        let row = Waiting::new(Reason::NoModel)
            .on(&config.service.host)
            .detail("p-build (refused)")
            .holding(false);
        assert!(store.wait_set(waiting, &row).unwrap());
        assert!(!takes_lane(&store, waiting).unwrap());
        assert!(takes_lane(&store, full).unwrap());

        for _ in 0..2 {
            let launched = dispatcher.tick().unwrap();
            dispatcher.settle();
            assert!(!launched.contains(&waiting), "{launched:?}");
            let open = store.open_wait(waiting).unwrap().unwrap();
            assert_ne!(open.reason, Reason::NoModel.name());
            assert!(!open.holds_lane, "{open:?}");
            assert!(!takes_lane(&store, waiting).unwrap());
        }
    }

    /// models.md section 4 (F-1214): the check on a ready ticket is for its
    /// first job. With the build's provider out and the questions' not, the
    /// ticket runs its questions, and no `quota:build` opens.
    #[test]
    fn a_ready_ticket_whose_questions_have_quota_runs_though_its_build_has_none() {
        let (config, _dir) = config("quota-first");
        let config = one_build_entry(config, 4);
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        store
            .quota_depleted("p-build", Timestamp(1_000 + 3 * 60 * 60_000))
            .unwrap();
        let shared = Arc::new(Shared::new(4));
        let mut dispatcher =
            Dispatcher::new(config.clone(), clock, Arc::new(Failing), shared).unwrap();

        assert_eq!(dispatcher.tick().unwrap(), [id]);
        dispatcher.settle();
        assert!(store.open_conditions().unwrap().is_empty());
    }

    /// models.md section 4 (F-1216): the dispatcher keeps a holder whose
    /// pass is at work though this tick's snapshot of the held tickets did
    /// not have it, and drops one with no pass and no claim.
    #[test]
    fn keeping_quota_does_not_drop_a_holder_a_pass_added_after_the_snapshot() {
        let (config, _dir) = config("quota-keep");
        let config = one_build_entry(config, 4);
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let running = ticket(&store, "running", &[]).id;
        let gone = ticket(&store, "gone", &[]).id;
        store.condition_hold("quota:build", running).unwrap();
        store.condition_hold("quota:build", gone).unwrap();
        let shared = Arc::new(Shared::new(4));
        shared.lock().running.insert(running);
        let dispatcher = Dispatcher::new(config, clock, Arc::new(Failing), shared).unwrap();

        dispatcher
            .keep_quota(&BTreeMap::new(), &BTreeSet::new())
            .unwrap();

        let open = store.open_conditions().unwrap();
        assert_eq!(open.len(), 1, "{open:?}");
        assert_eq!(open[0].tickets, [running]);
    }

    /// Every pass is noted, then ends in an error before the conductor.
    struct Noting(Mutex<Vec<TicketId>>);

    impl Lanes for Noting {
        fn pass(&self, id: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            self.0.lock().unwrap().push(id);
            Err(ConductorError::Port(PortError::Failed {
                port: "git",
                message: "cannot lock ref".to_string(),
            }))
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    /// A store error on a later candidate ends the scan, not the start of the
    /// tickets already admitted: each holds a running mark only its pass
    /// clears, so one left unstarted would hold its lane until a restart.
    #[test]
    fn a_store_error_midway_through_admission_still_starts_the_tickets_let_in() {
        let (config, _dir) = config("admit-then-error");
        let config = one_build_entry(config, 4);
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let first = ticket(&store, "first", &[]).id;
        let second = ticket(&store, "second", &[]).id;
        // The second held `quota:<step>` while it was skipped: its release
        // fails, as a busy database does.
        store.condition_hold("quota:review", second).unwrap();
        rusqlite::Connection::open(&config.database)
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER no_release BEFORE DELETE ON condition_holders
                 BEGIN SELECT RAISE(ABORT, 'database is busy'); END;",
            )
            .unwrap();
        let lanes = Arc::new(Noting(Mutex::new(Vec::new())));
        let shared = Arc::new(Shared::new(4));
        let mut dispatcher =
            Dispatcher::new(config.clone(), clock, lanes.clone(), shared.clone()).unwrap();

        assert!(dispatcher.tick().is_err());
        dispatcher.settle();

        let mut passes = lanes.0.lock().unwrap().clone();
        passes.sort();
        assert_eq!(passes, [first, second]);
        assert!(shared.lock().running.is_empty());
    }

    /// Every pass ends in a `NoModel` wait for the same reason.
    struct NoEntry(&'static str);

    impl Lanes for NoEntry {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            Ok(Report {
                outcome: Outcome::Wait {
                    step: Step::Review,
                    on: Wait::NoModel(self.0.to_string()),
                },
                alerts: Vec::new(),
            })
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    /// The dispatcher's own pass keeps a successful `NoModel` report: it
    /// notes the reason it told the operator, and retries after the wait.
    #[test]
    fn a_pass_that_waits_on_no_model_is_told_to_the_operator_and_retried_later() {
        let (config, _dir) = config("no-model-pass");
        let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        let shared = Shared::new(1);
        shared.lock().running.insert(id);

        let lanes = NoEntry("a-2 (family a wrote the change)");
        let result = pass(&lanes, &shared, &clock, &config, id).unwrap();
        assert!(matches!(
            result.outcome,
            Outcome::Wait {
                step: Step::Review,
                on: Wait::NoModel(_)
            }
        ));
        let state = shared.lock();
        assert_eq!(
            state.no_model.get(&id).map(String::as_str),
            Some("a-2 (family a wrote the change)")
        );
        assert!(state.not_before.contains_key(&id));
        assert!(!state.running.contains(&id));
    }

    #[test]
    fn a_no_model_wait_is_told_once_naming_the_step_and_that_no_entry_is_usable() {
        let wait = |why: &str| {
            Ok(Report {
                outcome: Outcome::Wait {
                    step: Step::Review,
                    on: Wait::NoModel(why.to_string()),
                },
                alerts: Vec::new(),
            })
        };
        let id = TicketId(7);
        let mut told = HashMap::new();
        let first = no_model_notice(&mut told, id, &wait("a-1 (family a wrote the change)"));
        let first = first.unwrap();
        assert!(first.contains(&id.to_string()), "{first}");
        assert!(first.contains(&Step::Review.to_string()), "{first}");
        assert!(first.contains("no model entry is usable"), "{first}");
        assert!(first.contains("a-1 (family a wrote the change)"), "{first}");
        // The same reason on the next pass is not told again; a new one is.
        assert_eq!(
            no_model_notice(&mut told, id, &wait("a-1 (family a wrote the change)")),
            None
        );
        assert!(no_model_notice(&mut told, id, &wait("b-1 (depleted)")).is_some());
        // A pass that ends otherwise clears it, so the next wait is told.
        let done = Ok(Report {
            outcome: Outcome::Done,
            alerts: Vec::new(),
        });
        assert_eq!(no_model_notice(&mut told, id, &done), None);
        assert!(no_model_notice(&mut told, id, &wait("b-1 (depleted)")).is_some());
    }

    /// A held ticket unparked after a block waits behind its blocker and goes
    /// on once the blocker closes; a close request runs past its blocker.
    #[test]
    fn a_held_unparked_ticket_waits_on_its_open_blocker() {
        let (config, _dir) = config("held-blocked");
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let held = ticket(&store, "held", &[]).id;
        let blocker = ticket(&store, "blocker", &[]).id;
        let closing = ticket(&store, "closing", &[blocker]).id;
        store
            .claim(
                held,
                &holder(&config.service.host),
                Duration::from_secs(3600),
            )
            .unwrap();
        let park = json!({"reason": "nothing_built", "step": "build"});
        store.append_event(held, "parked", &park).unwrap();
        store.block(held, blocker).unwrap();
        store
            .append_event(held, UNPARKED, &json!({ "by": "yard unpark" }))
            .unwrap();
        let close = json!({"reason": "duplicate", "by": "flywheel"});
        store
            .append_event(closing, "close.requested", &close)
            .unwrap();
        let wait = Duration::from_secs(config.service.wait_secs);
        let shared = Arc::new(Shared::new(1));
        let mut dispatcher = Dispatcher::new(
            config.clone(),
            clock,
            Arc::new(Limited(wait)),
            shared.clone(),
        )
        .unwrap();

        assert_eq!(dispatcher.tick().unwrap(), [blocker, closing]);
        dispatcher.settle();
        let refused = admit(
            &store,
            &config,
            &Failing,
            &shared,
            held,
            None,
            &mut Default::default(),
        );
        assert_eq!(
            refused.unwrap(),
            Err(format!(
                "{held} is blocked by {blocker}: it runs once they close"
            ))
        );

        store.close_ticket(blocker).unwrap();
        assert_eq!(dispatcher.tick().unwrap(), [held]);
        dispatcher.settle();
    }

    /// A close whose save parked and was unparked is over: admission treats
    /// the ticket as ordinary work again, so it waits behind its open
    /// blocker and for a free lane. While the close was in force it did
    /// neither.
    #[test]
    fn an_unparked_failed_close_is_ordinary_work_to_admission() {
        let (config, _dir) = config("failed-close-unparked");
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock).unwrap();
        let blocker = ticket(&store, "blocker", &[]).id;
        let blocked = ticket(&store, "blocked", &[blocker]).id;
        let full = ticket(&store, "full", &[]).id;
        let shared = Arc::new(Shared::new(1));
        // Every lane of the host is held by tickets other than these.
        let lanes = caps(&store, &config, &shared, &config.service.host)
            .unwrap()
            .lanes;
        for n in 0..lanes {
            let filler = ticket(&store, &format!("filler {n}"), &[]).id;
            store
                .claim(
                    filler,
                    &holder(&config.service.host),
                    Duration::from_secs(3600),
                )
                .unwrap();
        }
        let admit = |id| {
            admit(
                &store,
                &config,
                &Failing,
                &shared,
                id,
                None,
                &mut Default::default(),
            )
            .unwrap()
        };
        let close = json!({"reason": "duplicate", "by": "flywheel"});
        for id in [blocked, full] {
            store.append_event(id, "close.requested", &close).unwrap();
            // The close is in force: it runs past a blocker and a full host.
            assert!(admit(id).is_ok(), "{id}");
            // An admitted ticket counts as running; its pass is not run here.
            shared.lock().running.remove(&id);
            shared.lock().on_host.remove(&id);
        }
        for id in [blocked, full] {
            let park = json!({"reason": "job_failed", "step": "after_merge"});
            store.append_event(id, "parked", &park).unwrap();
            store
                .append_event(id, UNPARKED, &json!({ "by": "yard unpark" }))
                .unwrap();
        }
        assert_eq!(
            admit(blocked),
            Err(format!(
                "{blocked} is blocked by {blocker}: it runs once they close"
            ))
        );
        assert_eq!(
            admit(full),
            Err(format!(
                "all {lanes} lanes on {} are taken",
                config.service.host
            ))
        );
        // A later request is a close in force again.
        for id in [blocked, full] {
            store.append_event(id, "close.requested", &close).unwrap();
            assert!(admit(id).is_ok(), "{id}");
            // An admitted ticket counts as running; its pass is not run here.
            shared.lock().running.remove(&id);
            shared.lock().on_host.remove(&id);
        }
    }

    /// Each pass ends with the next scripted error and records its run with
    /// the outcome the conductor stores for it.
    struct Scripted {
        database: PathBuf,
        clock: Arc<crate::ports::clock::fake::FakeClock>,
        errors: Mutex<Vec<ConductorError>>,
    }

    impl Lanes for Scripted {
        fn pass(&self, id: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            let store = Store::open(&self.database, self.clock.clone()).unwrap();
            let run = store.start_run(id, "test-host").unwrap();
            let result = Err(self.errors.lock().unwrap().remove(0));
            store
                .end_run(run, crate::conductor::run_outcome(&result))
                .unwrap();
            self.clock.advance(Duration::from_millis(1));
            result
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    /// An error, a claim lost to a close request, a restart, then an error
    /// while closing: two errors, so no park, and the close can run again.
    #[test]
    fn a_lost_claim_between_errors_does_not_count_toward_a_park_across_a_restart() {
        let (config, _dir) = config("claim-lost-restart");
        let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        let failed = || {
            ConductorError::Port(PortError::Failed {
                port: "git",
                message: "cannot lock ref".to_string(),
            })
        };
        let lost = ConductorError::Store(StoreError::ClaimLost {
            ticket: id,
            holder: "run@h".to_string(),
        });
        let lanes = Scripted {
            database: config.database.clone(),
            clock: clock.clone(),
            errors: Mutex::new(vec![failed(), lost, failed()]),
        };
        let dyn_clock: Arc<dyn Clock> = clock.clone();
        let run = |shared: &Shared| {
            shared.lock().running.insert(id);
            assert!(pass(&lanes, shared, &dyn_clock, &config, id).is_err());
        };

        let before = Shared::new(1);
        run(&before);
        let close = json!({"reason": "duplicate", "by": "flywheel"});
        store.append_event(id, "close.requested", &close).unwrap();
        run(&before);
        // yardd restarts: its count is gone, the stored runs are not.
        let after = Shared::new(1);
        run(&after);

        assert!(reasons(&store, id).is_empty());
        assert_eq!(
            store.events(id).unwrap().pop().unwrap().name,
            "close.requested"
        );
        let outcomes: Vec<_> = store
            .runs(id)
            .unwrap()
            .into_iter()
            .map(|run| run.outcome.unwrap())
            .collect();
        assert_eq!(outcomes, ["error", "claim_lost", "error"]);
    }

    /// Every pass records a run that ends in an error, as the conductor does.
    struct Erring {
        database: PathBuf,
        clock: Arc<crate::ports::clock::fake::FakeClock>,
        /// How far the clock moves after each run.
        step: Duration,
    }

    impl Lanes for Erring {
        fn pass(&self, id: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            let store = Store::open(&self.database, self.clock.clone()).unwrap();
            let run = store.start_run(id, "test-host").unwrap();
            store.end_run(run, "error").unwrap();
            self.clock.advance(self.step);
            Failing.pass(id, &Shared::new(1))
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    /// One erring pass over the ticket on `shared`.
    fn err(lanes: &Erring, shared: &Shared, config: &Config, id: TicketId) {
        let clock: Arc<dyn Clock> = lanes.clock.clone();
        shared.lock().running.insert(id);
        assert!(pass(lanes, shared, &clock, config, id).is_err());
    }

    fn reasons(store: &Store, id: TicketId) -> Vec<String> {
        store
            .events(id)
            .unwrap()
            .iter()
            .filter(|event| event.name == "parked")
            .map(|event| event.payload["reason"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn errors_before_a_restart_count_toward_the_pass_failed_park() {
        let (config, _dir) = config("restart");
        let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        let lanes = Erring {
            database: config.database.clone(),
            clock,
            step: Duration::from_millis(1),
        };

        let before = Shared::new(1);
        err(&lanes, &before, &config, id);
        err(&lanes, &before, &config, id);
        assert!(reasons(&store, id).is_empty());

        // yardd restarts: its memory is gone, the runs are not.
        let after = Shared::new(1);
        err(&lanes, &after, &config, id);
        assert_eq!(reasons(&store, id), ["pass_failed"]);
    }

    #[test]
    fn an_unpark_starts_the_count_again_after_a_restart() {
        let (config, _dir) = config("unpark");
        let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        let lanes = Erring {
            database: config.database.clone(),
            clock: clock.clone(),
            step: Duration::from_millis(1),
        };
        let before = Shared::new(1);
        for _ in 0..MAX_ERRORS {
            err(&lanes, &before, &config, id);
        }
        assert_eq!(reasons(&store, id), ["pass_failed"]);

        clock.advance(Duration::from_millis(1));
        store
            .append_event(id, UNPARKED, &json!({ "by": "yard unpark" }))
            .unwrap();
        let after = Shared::new(1);
        err(&lanes, &after, &config, id);
        err(&lanes, &after, &config, id);
        assert_eq!(reasons(&store, id), ["pass_failed"]);
        err(&lanes, &after, &config, id);
        assert_eq!(reasons(&store, id), ["pass_failed", "pass_failed"]);
    }

    #[test]
    fn an_unpark_starts_the_count_again_without_a_restart() {
        let (config, _dir) = config("unpark-memory");
        let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        let lanes = Erring {
            database: config.database.clone(),
            clock: clock.clone(),
            step: Duration::from_millis(1),
        };
        let shared = Shared::new(1);
        let dyn_clock: Arc<dyn Clock> = clock.clone();
        // Two errors that wrote no run, then the ticket is stopped and
        // unparked by other means.
        for _ in 0..2 {
            shared.lock().running.insert(id);
            assert!(pass(&Failing, &shared, &dyn_clock, &config, id).is_err());
        }
        clock.advance(Duration::from_millis(1));
        store
            .append_event(id, UNPARKED, &json!({ "by": "yard unpark" }))
            .unwrap();

        err(&lanes, &shared, &config, id);
        assert!(reasons(&store, id).is_empty());
    }

    #[test]
    fn runs_and_an_unpark_in_one_millisecond_are_ordered_by_the_record() {
        let (config, _dir) = config("unpark-same-ms");
        let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        // The clock never moves.
        let lanes = Erring {
            database: config.database.clone(),
            clock,
            step: Duration::ZERO,
        };
        err(&lanes, &Shared::new(1), &config, id);
        err(&lanes, &Shared::new(1), &config, id);
        store
            .append_event(id, UNPARKED, &json!({ "by": "yard unpark" }))
            .unwrap();

        // Each pass on a fresh `Shared`, as after a restart.
        err(&lanes, &Shared::new(1), &config, id);
        err(&lanes, &Shared::new(1), &config, id);
        assert!(reasons(&store, id).is_empty());
        err(&lanes, &Shared::new(1), &config, id);
        assert_eq!(reasons(&store, id), ["pass_failed"]);
    }

    /// Main reads as `ci` says; no pass is ever launched.
    struct Main {
        ci: Mutex<BaseCi>,
        /// Reading main's failed checks fails while this is set.
        down: Mutex<bool>,
    }

    impl Lanes for Main {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            unreachable!("no ticket to launch")
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(*self.ci.lock().unwrap())
        }

        fn main_failed(&self, _: &str) -> Result<Vec<crate::ports::github::Check>, ConductorError> {
            if *self.down.lock().unwrap() {
                return Err(ConductorError::Port(crate::ports::PortError::Failed {
                    port: "github",
                    message: "502".to_string(),
                }));
            }
            Ok(vec![crate::ports::github::Check {
                name: "test".to_string(),
                state: crate::ports::github::CheckState::Failed,
                run: Some(crate::ports::github::RunAttempt { run: 7, attempt: 1 }),
                queued: false,
                platform: Some("macos-14".to_string()),
                conclusion: crate::ports::github::CheckState::Failed.conclusion(),
            }])
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    /// Records each repo's `sync_issues` call and whether it polled.
    struct Syncing {
        calls: Mutex<Vec<bool>>,
    }

    impl Lanes for Syncing {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            unreachable!("no ticket to launch")
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }

        fn sync_issues(&self, _: &str, poll: bool) -> Result<(), ConductorError> {
            self.calls.lock().unwrap().push(poll);
            Ok(())
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    /// The switch pauses launching and restarts `yardd` with the fence off
    /// before its import (INSTALL.md, "The switch"): a tick while paused
    /// must not poll, or the poll makes the tickets the import then skips.
    #[test]
    fn no_issue_is_polled_while_launching_is_paused() {
        let (config, _dir) = config("paused-poll");
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let lanes = Arc::new(Syncing {
            calls: Mutex::new(Vec::new()),
        });
        let shared = Arc::new(Shared::new(1));
        shared.lock().paused = true;
        let mut dispatcher =
            Dispatcher::new(config.clone(), clock, lanes.clone(), shared.clone()).unwrap();
        dispatcher.tick().unwrap();
        fake.advance(Duration::from_secs(config.github.issue_poll_secs + 1));
        dispatcher.tick().unwrap();
        assert_eq!(*lanes.calls.lock().unwrap(), [false, false]);
        // A resume lets the first tick poll, as the first tick of a start does.
        shared.lock().paused = false;
        dispatcher.tick().unwrap();
        assert_eq!(lanes.calls.lock().unwrap().last(), Some(&true));
    }

    /// A dispatcher over `config` whose main reads as `main` says, and the
    /// state it marks red.
    fn on_main(
        config: &Config,
        clock: &Arc<dyn Clock>,
        main: &Arc<Main>,
    ) -> (Dispatcher, Arc<Shared>) {
        let shared = Arc::new(Shared::new(1));
        let dispatcher =
            Dispatcher::new(config.clone(), clock.clone(), main.clone(), shared.clone());
        (dispatcher.unwrap(), shared)
    }

    /// Every change of a main in `store`: whether red, and when.
    fn changes(store: &Store) -> Vec<(bool, i64)> {
        let all = store.main_changes_since(Timestamp(0)).unwrap();
        all.iter().map(|change| (change.red, change.at.0)).collect()
    }

    #[test]
    fn a_red_main_is_recorded_once_and_its_record_survives_a_restart() {
        let (config, _dir) = config("red-main");
        let repo = config.repos.keys().next().unwrap().clone();
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let main = Arc::new(Main {
            ci: Mutex::new(BaseCi::Red),
            down: Mutex::new(false),
        });
        let (mut dispatcher, shared) = on_main(&config, &clock, &main);
        dispatcher.tick().unwrap();
        fake.advance(Duration::from_secs(1));
        dispatcher.tick().unwrap();
        assert!(shared.lock().red.contains(&repo));
        drop(dispatcher);

        // A restart forgets the red state in memory, not the record.
        let (mut dispatcher, shared) = on_main(&config, &clock, &main);
        assert!(shared.lock().red.is_empty());
        let store = Store::open(&config.database, clock.clone()).unwrap();
        assert_eq!(changes(&store), [(true, 1_000)]);
        fake.advance(Duration::from_secs(1));
        dispatcher.tick().unwrap();
        assert_eq!(changes(&store), [(true, 1_000)], "red read again");
        *main.ci.lock().unwrap() = BaseCi::Green;
        fake.advance(Duration::from_secs(1));
        dispatcher.tick().unwrap();
        assert!(shared.lock().red.is_empty());
        assert_eq!(changes(&store), [(true, 1_000), (false, 4_000)]);
    }

    /// parks.md P2: a red main with a ticket waiting opens `main:<repo>`,
    /// naming main's failed checks; flywheel gets one alert after
    /// `alert_after_minutes` and one note when main is green.
    #[test]
    fn a_red_main_alerts_flywheel_once_naming_its_failed_checks_and_a_note_clears_it() {
        use crate::store::{PostFilter, PostKind};

        let (config, _dir) = config("red-main-wait");
        let repo = config.repos.keys().next().unwrap().clone();
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let mut new = crate::store::testing::new_ticket("t", &[]);
        new.repo = repo.clone();
        let id = store.new_ticket(&new).unwrap().id;
        let main = Arc::new(Main {
            ci: Mutex::new(BaseCi::Red),
            down: Mutex::new(false),
        });
        let (mut dispatcher, shared) = on_main(&config, &clock, &main);
        // Main is red and the ticket waits on it, as a held merge does,
        // which opens the condition; the next tick names the failed checks.
        shared.lock().paused = true;
        dispatcher.tick().unwrap();
        store.condition_hold(&format!("main:{repo}"), id).unwrap();
        dispatcher.tick().unwrap();
        let open = store.open_conditions().unwrap();
        assert_eq!(open.len(), 1, "{open:?}");
        assert_eq!(open[0].name, format!("main:{repo}"));
        assert_eq!(open[0].role, "flywheel");
        assert_eq!(open[0].tickets, [id]);
        let lines = store.factory_lines(None).unwrap();
        let failed = "Failed: test (run 7 on macos-14).";
        assert!(
            lines.contains(&format!("main {repo}: red; {failed}")),
            "{lines:?}"
        );
        assert!(
            lines.contains(&format!(
                "wait main:{repo} for flywheel: 1 tickets, 0 min; {failed}"
            )),
            "{lines:?}"
        );

        let posts = |kind| {
            store
                .read_posts(&PostFilter {
                    addressee: "flywheel",
                    after: 0,
                    kind: Some(kind),
                    open_questions: false,
                })
                .unwrap()
                .into_iter()
                .map(|post| post.body)
                .collect::<Vec<_>>()
        };
        fake.advance(Duration::from_secs(29 * 60));
        dispatcher.tick().unwrap();
        assert_eq!(posts(PostKind::Alert), Vec::<String>::new());
        fake.advance(Duration::from_secs(2 * 60));
        dispatcher.tick().unwrap();
        dispatcher.tick().unwrap();
        let alerts = posts(PostKind::Alert);
        assert_eq!(alerts.len(), 1, "{alerts:?}");
        assert!(alerts[0].contains(failed), "{alerts:?}");
        assert!(alerts[0].contains("1 tickets"), "{alerts:?}");

        // The alert is a topic root flywheel can reply on, closed when main
        // goes green (console-api.md Amendment 15).
        *main.ci.lock().unwrap() = BaseCi::Green;
        dispatcher.tick().unwrap();
        let notes = posts(PostKind::Closed);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(store.open_conditions().unwrap().is_empty());
    }

    /// A main that reads as `ci` says, whose failed checks are `failed`,
    /// each in run 9.
    struct MainFailing {
        ci: Mutex<BaseCi>,
        failed: Mutex<Vec<&'static str>>,
    }

    impl MainFailing {
        fn red(failed: Vec<&'static str>) -> MainFailing {
            MainFailing {
                ci: Mutex::new(BaseCi::Red),
                failed: Mutex::new(failed),
            }
        }
    }

    impl Lanes for MainFailing {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            unreachable!("no ticket to launch")
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(*self.ci.lock().unwrap())
        }

        fn main_failed(&self, _: &str) -> Result<Vec<crate::ports::github::Check>, ConductorError> {
            Ok(self
                .failed
                .lock()
                .unwrap()
                .iter()
                .map(|name| crate::ports::github::Check {
                    name: name.to_string(),
                    state: crate::ports::github::CheckState::Failed,
                    run: Some(crate::ports::github::RunAttempt { run: 9, attempt: 1 }),
                    queued: false,
                    platform: None,
                    conclusion: Some("failure".to_string()),
                })
                .collect())
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    /// Tick a dispatcher over `config` with main's `failed` checks twice, a
    /// minute apart, then a day later: whether main is red after each tick,
    /// and the alerts flywheel got.
    fn main_failing(config: &Config, failed: Vec<&'static str>) -> (Vec<bool>, Vec<String>) {
        let repo = config.repos.keys().next().unwrap().clone();
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let shared = Arc::new(Shared::new(1));
        let lanes = Arc::new(MainFailing::red(failed));
        main_reading(config, &fake, lanes, shared, &repo, |_, _| {})
    }

    /// Tick a dispatcher over `config` and `lanes` three times, a minute and
    /// then a day apart, calling `between` with the lanes and the tick's
    /// number before each: whether main is red after each tick, and the
    /// alerts flywheel got.
    fn main_reading(
        config: &Config,
        fake: &Arc<crate::ports::clock::fake::FakeClock>,
        lanes: Arc<MainFailing>,
        shared: Arc<Shared>,
        repo: &str,
        between: impl Fn(&MainFailing, usize),
    ) -> (Vec<bool>, Vec<String>) {
        let clock: Arc<dyn Clock> = fake.clone();
        let mut dispatcher =
            Dispatcher::new(config.clone(), clock.clone(), lanes.clone(), shared.clone()).unwrap();
        let mut red = Vec::new();
        for (index, wait) in [0, 60, 24 * 60 * 60].into_iter().enumerate() {
            fake.advance(Duration::from_secs(wait));
            between(&lanes, index);
            dispatcher.tick().unwrap();
            red.push(shared.lock().red.contains(repo));
        }
        let store = Store::open(&config.database, clock).unwrap();
        let alerts = store
            .read_posts(&crate::store::PostFilter {
                addressee: "flywheel",
                after: 0,
                kind: Some(crate::store::PostKind::Alert),
                open_questions: false,
            })
            .unwrap();
        (red, alerts.into_iter().map(|post| post.body).collect())
    }

    /// `config` with its repo's `main_checks` set to `names`.
    fn with_main_checks(mut config: Config, names: &[&str]) -> Config {
        for repo in config.repos.values_mut() {
            repo.main_checks = names.iter().map(|name| name.to_string()).collect();
        }
        config
    }

    /// repos.md section 4: a failed check outside `main_checks` does not
    /// make main red; it alerts flywheel once per check name a day, naming
    /// its run.
    #[test]
    fn a_failed_check_outside_main_checks_is_not_red_and_alerts_once_a_day() {
        let (config, _dir) = config("main-outside");
        let config = with_main_checks(config, &["test"]);
        let (red, alerts) = main_failing(&config, vec!["nightly", "nightly"]);
        assert_eq!(red, [false, false, false]);
        assert_eq!(alerts.len(), 2, "one a day: {alerts:?}");
        assert_eq!(
            alerts[0].lines().next(),
            Some(
                "The check `nightly` failed on main of example/widgets on 1970-01-01 (UTC), \
                 but it does not make main red"
            ),
            "the news first: {alerts:?}"
        );
        assert!(alerts[0].contains("run 9"), "{alerts:?}");
        assert!(alerts[1].contains("1970-01-02"), "{alerts:?}");
    }

    /// console-api.md, "First line": the alert's first line is at most 140
    /// bytes whatever the check's name, and the body holds the name whole.
    #[test]
    fn the_main_check_alert_first_line_is_bounded_for_a_long_name() {
        let (config, _dir) = config("main-outside");
        let config = with_main_checks(config, &["test"]);
        let long: &'static str = Box::leak("n".repeat(300).into_boxed_str());
        let (_, alerts) = main_failing(&config, vec![long]);
        let first = alerts[0].lines().next().unwrap();
        assert!(first.len() <= 140, "{} bytes: {first}", first.len());
        assert!(alerts[0].contains(long), "{alerts:?}");
    }

    /// repos.md section 4: a failed check named in `main_checks` makes main
    /// red, and one outside the list beside it still alerts.
    #[test]
    fn a_failed_check_inside_main_checks_is_red() {
        let (config, _dir) = config("main-inside");
        let config = with_main_checks(config, &["test"]);
        let (red, alerts) = main_failing(&config, vec!["test", "nightly"]);
        assert_eq!(red, [true, true, true]);
        assert_eq!(alerts.len(), 2, "{alerts:?}");
        assert!(
            alerts.iter().all(|alert| alert.contains("`nightly`")),
            "{alerts:?}"
        );
        // Main is held here, so the alert does not say it is not.
        assert!(
            alerts
                .iter()
                .all(|alert| !alert.contains("no merge is held")),
            "{alerts:?}"
        );
    }

    /// Tick over `config` while main reads as each of `reads` says, in
    /// order (the last again past the end), for three ticks: whether main is
    /// red after each, and the alerts.
    fn main_over(
        config: &Config,
        reads: Vec<(BaseCi, Vec<&'static str>)>,
    ) -> (Vec<bool>, Vec<String>) {
        let repo = config.repos.keys().next().unwrap().clone();
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let lanes = Arc::new(MainFailing::red(Vec::new()));
        let shared = Arc::new(Shared::new(1));
        let reads = &reads;
        main_reading(config, &fake, lanes, shared, &repo, |lanes, index| {
            let (ci, failed) = reads[index.min(reads.len() - 1)].clone();
            *lanes.ci.lock().unwrap() = ci;
            *lanes.failed.lock().unwrap() = failed;
        })
    }

    /// repos.md section 4: while other checks still run, a failed check
    /// outside `main_checks` alerts and main is not red, and one inside it
    /// is red already (a check that is running is not, #164).
    #[test]
    fn an_outside_failure_on_a_main_whose_checks_still_run_alerts() {
        let (config, _dir) = config("main-pending-outside");
        let config = with_main_checks(config, &["test"]);
        let (red, alerts) = main_over(&config, vec![(BaseCi::Pending, vec!["nightly"])]);
        assert_eq!(red, [false, false, false]);
        assert_eq!(alerts.len(), 2, "one a day: {alerts:?}");
        assert!(alerts[0].contains("`nightly`"), "{alerts:?}");
    }

    #[test]
    fn a_counted_failure_on_a_main_whose_checks_still_run_is_red() {
        let (config, _dir) = config("main-pending-inside");
        let config = with_main_checks(config, &["test"]);
        let (red, alerts) = main_over(&config, vec![(BaseCi::Pending, vec!["test", "nightly"])]);
        assert_eq!(red, [true, true, true]);
        assert_eq!(alerts.len(), 2, "{alerts:?}");
    }

    /// A main that is red by a counted check and turns to a head whose
    /// counted failure is gone, with an outside check failed and others
    /// still running, is no longer red. With no failed check read it keeps
    /// what it had.
    #[test]
    fn a_red_main_whose_only_failure_is_now_outside_is_released_while_checks_run() {
        let (config, _dir) = config("main-pending-release");
        let config = with_main_checks(config, &["test"]);
        let (red, _) = main_over(
            &config,
            vec![
                (BaseCi::Red, vec!["test"]),
                (BaseCi::Pending, Vec::new()),
                (BaseCi::Pending, vec!["nightly"]),
            ],
        );
        assert_eq!(red, [true, true, false]);
    }

    /// With neither list set a pending main keeps what it had, as before.
    #[test]
    fn with_no_repo_settings_a_pending_main_keeps_what_it_had() {
        let (config, _dir) = config("main-pending-unset");
        let (red, alerts) = main_over(
            &config,
            vec![
                (BaseCi::Red, vec!["nightly"]),
                (BaseCi::Pending, vec!["nightly"]),
                (BaseCi::Pending, Vec::new()),
            ],
        );
        assert_eq!(red, [true, true, true]);
        assert_eq!(alerts, Vec::<String>::new());
    }

    /// `main_checks` falls back to `required_checks`.
    #[test]
    fn main_checks_default_to_the_required_checks() {
        let (mut config, _dir) = config("main-required");
        for repo in config.repos.values_mut() {
            repo.required_checks = vec!["test".to_string()];
        }
        let (red, _) = main_failing(&config, vec!["nightly"]);
        assert_eq!(red, [false, false, false]);
        let (red, _) = main_failing(&config, vec!["test"]);
        assert_eq!(red, [true, true, true]);
    }

    /// With neither list set, any failed check on main is red, as before,
    /// and none alerts as outside the list.
    #[test]
    fn with_no_repo_settings_a_failed_check_on_main_is_red() {
        let (config, _dir) = config("main-unset");
        let (red, alerts) = main_failing(&config, vec!["nightly"]);
        assert_eq!(red, [true, true, true]);
        assert_eq!(alerts, Vec::<String>::new());
    }

    /// parks.md P2: only a ticket the red main holds counts as waiting on it.
    /// The one marked as main's fix is let through, so it never holds the
    /// condition; one stopped by hand, with no pass to follow, lets go.
    #[test]
    fn a_red_main_counts_only_the_tickets_it_holds() {
        let (config, _dir) = config("red-main-holders");
        let repo = config.repos.keys().next().unwrap().clone();
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let ticket = |title| {
            let mut new = crate::store::testing::new_ticket(title, &[]);
            new.repo = repo.clone();
            store.new_ticket(&new).unwrap().id
        };
        let (fix, held, building) = (ticket("fix"), ticket("held"), ticket("building"));
        store
            .set_fixes_main(fix, true, "surveyor", Some("main is red"))
            .unwrap();
        let main = Arc::new(Main {
            ci: Mutex::new(BaseCi::Red),
            down: Mutex::new(false),
        });
        let (mut dispatcher, shared) = on_main(&config, &clock, &main);
        let name = format!("main:{repo}");
        // With only the fix open and nothing held, main names no waiter.
        shared.lock().paused = true;
        dispatcher.tick().unwrap();
        assert!(store.open_conditions().unwrap().is_empty());
        // A pass held by the red main, and one that is merely open.
        store.condition_hold(&name, held).unwrap();
        store.condition_hold(&name, fix).unwrap();
        dispatcher.tick().unwrap();
        let open = store.open_conditions().unwrap();
        assert_eq!(open.len(), 1, "{open:?}");
        assert_eq!(
            open[0].tickets,
            [held],
            "the fix and {building} do not wait"
        );
        // The one held is stopped by hand: nothing waits, so it closes.
        store
            .append_event(held, "parked", &serde_json::json!({"reason": "stopped"}))
            .unwrap();
        dispatcher.tick().unwrap();
        assert!(store.open_conditions().unwrap().is_empty());
    }

    /// D-164-1: a `host:<name>:harness` wait ends on the tick where its
    /// holder is no longer marked for that host, with no pass to follow.
    #[test]
    fn a_harness_wait_ends_on_the_tick_its_ticket_loses_the_host_mark() {
        let (config, _dir) = config("harness-unmarked");
        let repo = config.repos.keys().next().unwrap().clone();
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let mut new = crate::store::testing::new_ticket("marked", &[]);
        new.repo = repo.clone();
        let id = store.new_ticket(&new).unwrap().id;
        let host = config.hosts.keys().next().unwrap().clone();
        store.set_host_mark(id, Some(&host), "surveyor").unwrap();
        // Lanes that cannot read a gap leave the wait as it is.
        let lanes = Arc::new(Gap(Mutex::new(None)));
        let shared = Arc::new(Shared::new(1));
        let mut dispatcher =
            Dispatcher::new(config.clone(), clock.clone(), lanes, shared.clone()).unwrap();
        shared.lock().paused = true;
        let name = crate::store::harness_condition(&host);
        store
            .harness_hold(&name, id, "build", crate::types::Tier::Normal, &[])
            .unwrap();
        dispatcher.tick().unwrap();
        let open = store.open_conditions().unwrap();
        assert_eq!(open.len(), 1, "{open:?}");
        assert_eq!(open[0].tickets, [id]);
        store.set_host_mark(id, None, "surveyor").unwrap();
        dispatcher.tick().unwrap();
        assert!(store.open_conditions().unwrap().is_empty());
    }

    /// Lanes that read each harness gap as the test says, and launch nothing.
    struct Gap(Mutex<Option<bool>>);

    impl Lanes for Gap {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            unreachable!("no ticket to launch")
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }

        fn harness_gap(
            &self,
            _: TicketId,
            _: &str,
            _: crate::ports::job_runner::JobKind,
            _: crate::types::Tier,
        ) -> Option<bool> {
            *self.0.lock().unwrap()
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    /// Lanes on which host `refusing` refuses the harness of every review
    /// entry until the test lets it fit; a pass notes its host and fails.
    struct RefusesReview {
        refusing: String,
        fits: Mutex<bool>,
        ran_on: Mutex<Vec<String>>,
    }

    impl Lanes for RefusesReview {
        fn pass(&self, id: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
            let on = shared.lock().on_host.get(&id).cloned();
            self.ran_on.lock().unwrap().extend(on);
            Failing.pass(id, shared)
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }

        fn harness_gap(
            &self,
            _: TicketId,
            host: &str,
            kind: JobKind,
            _: crate::types::Tier,
        ) -> Option<bool> {
            Some(!*self.fits.lock().unwrap() && host == self.refusing && kind == JobKind::Review)
        }

        fn pick(
            &self,
            _: TicketId,
            _: &str,
            _: JobKind,
            _: crate::types::Tier,
            _: &crate::ports::job_runner::QuotaView,
        ) -> Option<crate::ports::job_runner::Pick> {
            Some(crate::ports::job_runner::Pick {
                chosen: None,
                skipped: vec![(
                    "reviewer".to_string(),
                    "this host refuses harness codex".to_string(),
                )],
                list: Vec::new(),
                marked: Vec::new(),
                harness_gap: true,
            })
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    /// The `fit:` alerts and clearing notes `yardd` has posted.
    fn fit_posts(store: &Store) -> Vec<crate::store::Post> {
        let posts = store.posts_since(Timestamp(0)).unwrap();
        posts
            .into_iter()
            .filter(|post| post.body.starts_with("Wait fit:"))
            .collect()
    }

    /// models.md M6: a host that refuses the only review harness is offered
    /// nothing. The ticket stays ready, `fit:review` opens naming the host
    /// and the harness, one alert goes out on the next tick, and the
    /// condition closes once the host fits.
    #[test]
    fn a_host_refusing_the_only_review_harness_is_offered_nothing_and_fit_opens() {
        let (config, _dir) = config("fit-none");
        let host = config.hosts.keys().next().unwrap().clone();
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        let lanes = Arc::new(RefusesReview {
            refusing: host.clone(),
            fits: Mutex::new(false),
            ran_on: Mutex::new(Vec::new()),
        });
        let shared = Arc::new(Shared::new(4));
        let mut dispatcher = Dispatcher::new(config.clone(), clock, lanes.clone(), shared).unwrap();

        assert_eq!(dispatcher.tick().unwrap(), []);
        let open = store.open_conditions().unwrap();
        assert_eq!(open.len(), 1, "{open:?}");
        assert_eq!(open[0].name, "fit:review");
        assert_eq!(open[0].role, config.alerts.host);
        assert_eq!(open[0].tickets, [id]);
        let detail = open[0].detail.as_deref().unwrap();
        assert!(detail.contains(&host), "{detail}");
        assert!(detail.contains("refuses harness codex"), "{detail}");
        assert!(!store.is_claimed(id).unwrap());
        assert!(placed(&store.events(id).unwrap()).is_none());
        assert!(fit_posts(&store).is_empty());

        assert_eq!(dispatcher.tick().unwrap(), []);
        assert_eq!(dispatcher.tick().unwrap(), []);
        let posts = fit_posts(&store);
        assert_eq!(posts.len(), 1, "{posts:?}");
        assert_eq!(posts[0].addressee, config.alerts.host);
        assert!(posts[0].body.contains("review"), "{}", posts[0].body);
        assert!(posts[0].body.contains("codex"), "{}", posts[0].body);

        *lanes.fits.lock().unwrap() = true;
        assert_eq!(dispatcher.tick().unwrap(), [id]);
        dispatcher.settle();
        assert!(store.open_conditions().unwrap().is_empty());
        assert_eq!(fit_posts(&store).len(), 2);
    }

    /// models.md M6 (the D-164-1 wait's old checks, kept for `fit:<step>`):
    /// two tickets no host fits open one condition naming both, one alert
    /// goes out for it, and a ticket leaving it (a close runs where it is
    /// placed) leaves the other holding it.
    #[test]
    fn two_unfit_tickets_share_one_condition_and_one_alert_and_leave_it_one_at_a_time() {
        let (config, _dir) = config("fit-two");
        let host = config.hosts.keys().next().unwrap().clone();
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let (a, b) = (ticket(&store, "a", &[]).id, ticket(&store, "b", &[]).id);
        let lanes = Arc::new(RefusesReview {
            refusing: host,
            fits: Mutex::new(false),
            ran_on: Mutex::new(Vec::new()),
        });
        let mut dispatcher =
            Dispatcher::new(config, clock, lanes.clone(), Arc::new(Shared::new(4))).unwrap();

        for _ in 0..3 {
            assert_eq!(dispatcher.tick().unwrap(), []);
        }
        let open = store.open_conditions().unwrap();
        assert_eq!(open.len(), 1, "{open:?}");
        assert_eq!(open[0].name, "fit:review");
        assert_eq!(open[0].tickets, [a, b]);
        assert_eq!(fit_posts(&store).len(), 1, "{:?}", fit_posts(&store));

        store
            .request_close(b, "close.requested", &json!({"reason": "abandon"}))
            .unwrap();
        assert_eq!(dispatcher.tick().unwrap(), [b]);
        dispatcher.settle();
        let open = store.open_conditions().unwrap();
        assert_eq!(open.len(), 1, "{open:?}");
        assert_eq!(open[0].tickets, [a]);
        assert_eq!(fit_posts(&store).len(), 1, "{:?}", fit_posts(&store));
    }

    /// The test config with a second host that runs in this process,
    /// `fit-host`.
    fn two_hosts(name: &str) -> (Config, TempDir, String) {
        let (mut config, dir) = config(name);
        let host = config.hosts.keys().next().unwrap().clone();
        let second = config.hosts[&host].clone();
        config.hosts.insert("fit-host".to_string(), second);
        (config, dir, host)
    }

    /// models.md M6: with a second host that runs the review harness, the
    /// ticket the first host refuses is offered to the second, and no
    /// condition opens.
    #[test]
    fn a_second_host_that_fits_is_offered_the_ticket() {
        let (config, _dir, refusing) = two_hosts("fit-second");
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        let lanes = Arc::new(RefusesReview {
            refusing,
            fits: Mutex::new(false),
            ran_on: Mutex::new(Vec::new()),
        });
        let shared = Arc::new(Shared::new(4));
        let mut dispatcher = Dispatcher::new(config, clock, lanes.clone(), shared).unwrap();

        assert_eq!(dispatcher.tick().unwrap(), [id]);
        dispatcher.settle();
        assert_eq!(*lanes.ran_on.lock().unwrap(), ["fit-host"]);
        assert!(store.open_conditions().unwrap().is_empty());
    }

    /// Lanes on which each `(host, step)` in `refusing` has no entry it can
    /// run, whatever the ticket; a pass notes its host and fails. A pick of a
    /// refused step names the host in the entry's refusal.
    struct RefusesSteps {
        refusing: Vec<(String, JobKind)>,
        ran_on: Mutex<Vec<String>>,
    }

    impl Lanes for RefusesSteps {
        fn pass(&self, id: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
            let on = shared.lock().on_host.get(&id).cloned();
            self.ran_on.lock().unwrap().extend(on);
            Failing.pass(id, shared)
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }

        fn harness_gap(
            &self,
            _: TicketId,
            host: &str,
            kind: JobKind,
            _: crate::types::Tier,
        ) -> Option<bool> {
            Some(self.refusing.contains(&(host.to_string(), kind)))
        }

        fn pick(
            &self,
            _: TicketId,
            host: &str,
            kind: JobKind,
            _: crate::types::Tier,
            _: &crate::ports::job_runner::QuotaView,
        ) -> Option<crate::ports::job_runner::Pick> {
            let refused = self.refusing.contains(&(host.to_string(), kind));
            Some(crate::ports::job_runner::Pick {
                chosen: None,
                skipped: match refused {
                    true => vec![(
                        format!("{kind}-entry"),
                        format!("this host refuses harness h-{host}-{kind}"),
                    )],
                    false => Vec::new(),
                },
                list: Vec::new(),
                marked: Vec::new(),
                harness_gap: refused,
            })
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    /// models.md M6, D-502-1: a close request needs no model, so a ready
    /// ticket no host fits is still closed: it is placed and its pass runs.
    #[test]
    fn a_close_request_runs_on_a_ready_ticket_no_host_fits() {
        let (config, _dir) = config("fit-close");
        let host = config.hosts.keys().next().unwrap().clone();
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "abandoned", &[]).id;
        let lanes = Arc::new(RefusesSteps {
            refusing: vec![(host.clone(), JobKind::Review)],
            ran_on: Mutex::new(Vec::new()),
        });
        let mut dispatcher =
            Dispatcher::new(config, clock, lanes.clone(), Arc::new(Shared::new(4))).unwrap();

        assert_eq!(dispatcher.tick().unwrap(), []);
        assert_eq!(store.open_conditions().unwrap().len(), 1);
        store
            .request_close(id, "close.requested", &json!({"reason": "abandon"}))
            .unwrap();

        assert_eq!(dispatcher.tick().unwrap(), [id]);
        dispatcher.settle();
        assert_eq!(*lanes.ran_on.lock().unwrap(), [host]);
        assert!(store.open_conditions().unwrap().is_empty());
    }

    /// models.md M6, D-502-1: a ready ticket already placed on a host runs
    /// there, to park `host_fit` at the step the host refuses: placement
    /// does not hold it back behind `fit:<step>`.
    #[test]
    fn a_ready_ticket_already_placed_on_an_unfit_host_runs_there() {
        let (config, _dir) = config("fit-placed");
        let host = config.hosts.keys().next().unwrap().clone();
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "placed", &[]).id;
        store
            .append_event(id, PLACED, &json!({"host": host}))
            .unwrap();
        let lanes = Arc::new(RefusesSteps {
            refusing: vec![(host.clone(), JobKind::Review)],
            ran_on: Mutex::new(Vec::new()),
        });
        let mut dispatcher =
            Dispatcher::new(config, clock, lanes.clone(), Arc::new(Shared::new(4))).unwrap();

        assert_eq!(dispatcher.tick().unwrap(), [id]);
        dispatcher.settle();
        assert_eq!(*lanes.ran_on.lock().unwrap(), [host]);
        assert!(store.open_conditions().unwrap().is_empty());
    }

    /// models.md M6: with host A unable to run the build and host B unable
    /// to run the review, the condition names each host's own step and the
    /// entry it refuses there, not the earliest step on both.
    #[test]
    fn fit_names_each_hosts_own_failing_step_and_refusal() {
        let (config, _dir, first) = two_hosts("fit-own-steps");
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        let lanes = Arc::new(RefusesSteps {
            refusing: vec![
                (first.clone(), JobKind::Build),
                ("fit-host".to_string(), JobKind::Review),
            ],
            ran_on: Mutex::new(Vec::new()),
        });
        let mut dispatcher =
            Dispatcher::new(config, clock, lanes, Arc::new(Shared::new(4))).unwrap();

        assert_eq!(dispatcher.tick().unwrap(), []);
        let open = store.open_conditions().unwrap();
        assert_eq!(open.len(), 1, "{open:?}");
        assert_eq!(open[0].name, "fit:build");
        assert_eq!(open[0].tickets, [id]);
        let detail = open[0].detail.as_deref().unwrap();
        assert!(
            detail.contains(&format!(
                "{first}: build: build-entry (this host refuses harness h-{first}-build)"
            )),
            "{detail}"
        );
        assert!(
            detail.contains(
                "fit-host: review: review-entry (this host refuses harness h-fit-host-review)"
            ),
            "{detail}"
        );
    }

    /// models.md M6: when a host that fits is kept from the ticket only by
    /// its gauge reading, an unfit host does not make the ticket's wait
    /// `fit:<step>`.
    #[test]
    fn an_unfit_host_does_not_open_fit_while_a_fitting_host_has_no_reading() {
        let (config, _dir, refusing) = two_hosts("fit-unread-gauge");
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        ticket(&store, "a", &[]);
        let lanes = Arc::new(RefusesSteps {
            refusing: vec![(refusing, JobKind::Review)],
            ran_on: Mutex::new(Vec::new()),
        });
        let shared = Arc::new(Shared::new(4));
        shared.slots("fit-host").await_gauges();
        let mut dispatcher = Dispatcher::new(config, clock, lanes, shared).unwrap();

        assert_eq!(dispatcher.tick().unwrap(), []);
        assert!(store.open_conditions().unwrap().is_empty());
    }

    /// models.md M6: a fit that cannot be read is no fit: the ticket is
    /// offered to no host, and no `fit:<step>` opens for a read that failed.
    #[test]
    fn a_fit_that_cannot_be_read_offers_the_ticket_to_no_host() {
        let (config, _dir) = config("fit-unreadable");
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        let lanes = Arc::new(Gap(Mutex::new(None)));
        let mut dispatcher =
            Dispatcher::new(config, clock, lanes, Arc::new(Shared::new(4))).unwrap();

        assert_eq!(dispatcher.tick().unwrap(), []);
        assert!(placed(&store.events(id).unwrap()).is_none());
        assert!(!store.is_claimed(id).unwrap());
        assert!(store.open_conditions().unwrap().is_empty());
    }

    /// models.md M6: a `host_fit` park stays while the fit cannot be read.
    #[test]
    fn a_host_fit_park_stays_while_the_fit_cannot_be_read() {
        let (config, _dir) = config("fit-park-unreadable");
        let host = config.hosts.keys().next().unwrap().clone();
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = parked_unfit(&store, &host);
        let lanes = Arc::new(Gap(Mutex::new(None)));
        let shared = Arc::new(Shared::new(4));
        shared.lock().paused = true;
        let mut dispatcher = Dispatcher::new(config, clock, lanes.clone(), shared).unwrap();

        dispatcher.tick().unwrap();
        assert_eq!(stopped(&store.events(id).unwrap()), Some("parked"));

        *lanes.0.lock().unwrap() = Some(false);
        dispatcher.tick().unwrap();
        assert_eq!(stopped(&store.events(id).unwrap()), None);
    }

    /// Lanes that fit, and replace the ticket's `host_fit` park with a
    /// `job_failed` one the first time the dispatcher reads a fit: a role
    /// released the first park, and a pass parked the ticket again.
    struct ReplacesPark {
        store: Mutex<Store>,
        id: TicketId,
        done: Mutex<bool>,
    }

    impl Lanes for ReplacesPark {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            unreachable!("no ticket to launch")
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }

        fn harness_gap(
            &self,
            _: TicketId,
            _: &str,
            _: JobKind,
            _: crate::types::Tier,
        ) -> Option<bool> {
            if !std::mem::replace(&mut *self.done.lock().unwrap(), true) {
                let store = self.store.lock().unwrap();
                store
                    .append_event(self.id, UNPARKED, &json!({"by": "switchyard"}))
                    .unwrap();
                let park = ParkReport {
                    step: Step::Review,
                    reason: ParkReason::JobFailed,
                    seen: "the job failed".to_string(),
                    logs: Vec::new(),
                };
                store
                    .append_event(self.id, "parked", &serde_json::to_value(&park).unwrap())
                    .unwrap();
            }
            Some(false)
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    /// models.md M6: the dispatcher ends only the `host_fit` park it read:
    /// one a role released and a pass replaced with another cause since is
    /// left for its taker.
    #[test]
    fn ending_a_host_fit_park_leaves_a_park_that_replaced_it() {
        let (config, _dir) = config("fit-park-replaced");
        let host = config.hosts.keys().next().unwrap().clone();
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = parked_unfit(&store, &host);
        let lanes = Arc::new(ReplacesPark {
            store: Mutex::new(Store::open(&config.database, clock.clone()).unwrap()),
            id,
            done: Mutex::new(false),
        });
        let shared = Arc::new(Shared::new(4));
        shared.lock().paused = true;
        let mut dispatcher = Dispatcher::new(config, clock, lanes, shared).unwrap();

        dispatcher.tick().unwrap();

        let events = store.events(id).unwrap();
        assert_eq!(stopped(&events), Some("parked"));
        assert_eq!(events.last().unwrap().payload["reason"], "job_failed");
    }

    /// A ticket placed on `host` and parked `host_fit` at its review.
    fn parked_unfit(store: &Store, host: &str) -> TicketId {
        let id = ticket(store, "parked", &[]).id;
        store
            .append_event(id, PLACED, &json!({"host": host}))
            .unwrap();
        let park = ParkReport {
            step: Step::Review,
            reason: ParkReason::HostFit,
            seen: format!("host {host} can run no entry of the step"),
            logs: Vec::new(),
        };
        store
            .append_event(id, "parked", &serde_json::to_value(&park).unwrap())
            .unwrap();
        id
    }

    /// models.md M6: a `host_fit` park ends on the tick a config change
    /// makes its host fit, and not before.
    #[test]
    fn a_host_fit_park_ends_once_its_host_fits() {
        let (config, _dir) = config("fit-unpark");
        let host = config.hosts.keys().next().unwrap().clone();
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = parked_unfit(&store, &host);
        let lanes = Arc::new(RefusesReview {
            refusing: host,
            fits: Mutex::new(false),
            ran_on: Mutex::new(Vec::new()),
        });
        let shared = Arc::new(Shared::new(4));
        shared.lock().paused = true;
        let mut dispatcher = Dispatcher::new(config, clock, lanes.clone(), shared).unwrap();

        dispatcher.tick().unwrap();
        assert_eq!(stopped(&store.events(id).unwrap()), Some("parked"));

        *lanes.fits.lock().unwrap() = true;
        dispatcher.tick().unwrap();
        let events = store.events(id).unwrap();
        assert_eq!(stopped(&events), None);
        assert_eq!(events.last().unwrap().name, UNPARKED);
    }

    /// Lanes on which every host's `deep` diagnosis has no entry it can run,
    /// and every other step fits.
    struct RefusesDeepDiagnosis;

    impl Lanes for RefusesDeepDiagnosis {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            unreachable!("no ticket to launch")
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }

        fn harness_gap(
            &self,
            _: TicketId,
            _: &str,
            kind: JobKind,
            tier: crate::types::Tier,
        ) -> Option<bool> {
            Some(kind == JobKind::Diagnose && tier == crate::types::Tier::Deep)
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    /// A bug, which diagnoses first, whose diagnosis a role ran again when
    /// `again`.
    fn diagnosed_bug(store: &Store, again: bool) -> TicketId {
        let mut new = new_ticket("bug", &[]);
        new.kind = crate::store::TicketKind::Bug;
        let id = store.new_ticket(&new).unwrap().id;
        if again {
            store
                .append_event(id, "diagnose.again", &json!({"by": "surveyor"}))
                .unwrap();
        }
        id
    }

    /// models.md M6 (F-2286): a diagnosis a role ran again walks the `deep`
    /// list, so fit reads that list for it: a host whose `deep` list is
    /// refused entirely is unfit, though the ordinary one fits, and the
    /// ticket waits on `fit:diagnose`. The ordinary diagnosis fits.
    #[test]
    fn a_diagnosis_run_again_is_fitted_on_the_deep_list() {
        let (config, _dir) = config("fit-deep-diagnose");
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let ordinary = diagnosed_bug(&store, false);
        let mut dispatcher = Dispatcher::new(
            config.clone(),
            clock.clone(),
            Arc::new(RefusesDeepDiagnosis),
            Arc::new(Shared::new(4)),
        )
        .unwrap();
        assert_eq!(dispatcher.tick().unwrap(), [ordinary]);
        dispatcher.settle();
        assert!(store.open_conditions().unwrap().is_empty());

        let again = diagnosed_bug(&store, true);
        dispatcher.tick().unwrap();
        let open = store.open_conditions().unwrap();
        assert_eq!(open.len(), 1, "{open:?}");
        assert_eq!(open[0].name, "fit:diagnose");
        assert_eq!(open[0].tickets, [again]);
        assert!(placed(&store.events(again).unwrap()).is_none());
    }

    /// models.md M6 (F-2286): a `host_fit` park of a diagnosis run again
    /// stays while its `deep` list is refused, though the ordinary list
    /// fits: the park is not ended and made again by the next pass.
    #[test]
    fn a_host_fit_park_at_a_diagnosis_run_again_stays_while_the_deep_list_is_refused() {
        let (config, _dir) = config("fit-deep-park");
        let host = config.hosts.keys().next().unwrap().clone();
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = diagnosed_bug(&store, true);
        store
            .append_event(id, PLACED, &json!({"host": host}))
            .unwrap();
        let park = ParkReport {
            step: Step::Diagnose,
            reason: ParkReason::HostFit,
            seen: format!("host {host} can run no entry of the step"),
            logs: Vec::new(),
        };
        store
            .append_event(id, "parked", &serde_json::to_value(&park).unwrap())
            .unwrap();
        let shared = Arc::new(Shared::new(4));
        shared.lock().paused = true;
        let mut dispatcher =
            Dispatcher::new(config, clock, Arc::new(RefusesDeepDiagnosis), shared).unwrap();

        dispatcher.tick().unwrap();
        dispatcher.tick().unwrap();

        assert_eq!(stopped(&store.events(id).unwrap()), Some("parked"));
    }

    /// models.md M6: a `host:` mark that moves a `host_fit` park to a host
    /// that fits ends the park on the next tick.
    #[test]
    fn a_host_mark_to_a_host_that_fits_ends_a_host_fit_park() {
        let (config, _dir, refusing) = two_hosts("fit-mark");
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = parked_unfit(&store, &refusing);
        let lanes = Arc::new(RefusesReview {
            refusing: refusing.clone(),
            fits: Mutex::new(false),
            ran_on: Mutex::new(Vec::new()),
        });
        let shared = Arc::new(Shared::new(4));
        shared.lock().paused = true;
        let mut dispatcher = Dispatcher::new(config, clock, lanes, shared).unwrap();

        dispatcher.tick().unwrap();
        assert_eq!(stopped(&store.events(id).unwrap()), Some("parked"));

        store
            .set_host_mark(id, Some("fit-host"), "surveyor")
            .unwrap();
        store
            .move_placement(id, &refusing, "fit-host", "surveyor", false)
            .unwrap();
        dispatcher.tick().unwrap();
        assert_eq!(stopped(&store.events(id).unwrap()), None);
    }

    /// A ticket marked for the first host, holding its harness wait at a
    /// build, and a dispatcher over `lanes` that is paused: no pass follows.
    fn harness_waiter(
        name: &str,
        lanes: Arc<Gap>,
    ) -> (
        Dispatcher,
        Arc<Shared>,
        Store,
        Arc<crate::ports::clock::fake::FakeClock>,
        TicketId,
        String,
        TempDir,
    ) {
        let (config, dir) = config(name);
        let repo = config.repos.keys().next().unwrap().clone();
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let mut new = crate::store::testing::new_ticket("marked", &[]);
        new.repo = repo;
        let id = store.new_ticket(&new).unwrap().id;
        let host = config.hosts.keys().next().unwrap().clone();
        store.set_host_mark(id, Some(&host), "surveyor").unwrap();
        let shared = Arc::new(Shared::new(1));
        let dispatcher = Dispatcher::new(config, clock, lanes, shared.clone()).unwrap();
        shared.lock().paused = true;
        let name = crate::store::harness_condition(&host);
        store
            .harness_hold(&name, id, "build", crate::types::Tier::Normal, &[])
            .unwrap();
        (dispatcher, shared, store, fake, id, name, dir)
    }

    /// D-164-1: a harness wait ends on the tick where the host reads a
    /// harness entry to run, though a pause keeps every pass from starting,
    /// and no alert follows for a wait already over. A reading that fails
    /// leaves the wait as it is.
    #[test]
    fn a_harness_wait_ends_on_the_tick_its_gap_goes_though_no_pass_starts() {
        let lanes = Arc::new(Gap(Mutex::new(None)));
        let (mut dispatcher, shared, store, fake, id, _, _dir) =
            harness_waiter("harness-gap", lanes.clone());
        dispatcher.tick().unwrap();
        assert_eq!(store.open_conditions().unwrap().len(), 1);
        *lanes.0.lock().unwrap() = Some(true);
        dispatcher.tick().unwrap();
        // The gap also keeps the ready ticket off every host: `fit:` opens
        // beside the harness wait (models.md M6).
        let open = store.open_conditions().unwrap();
        let names: Vec<&str> = open.iter().map(|open| open.name.as_str()).collect();
        assert_eq!(names, ["fit:questions", "host:lane-host:harness"]);
        // The wait is past its alert time and the entry appears: the tick
        // closes the wait before it alerts.
        fake.advance(Duration::from_secs(3600 * 24));
        *lanes.0.lock().unwrap() = Some(false);
        dispatcher.tick().unwrap();
        assert!(store.open_conditions().unwrap().is_empty());
        let alerts = store
            .read_posts(&crate::store::PostFilter {
                addressee: "switchyard",
                after: 0,
                kind: None,
                open_questions: false,
            })
            .unwrap();
        assert!(
            alerts
                .iter()
                .all(|post| !post.body.contains("can run no harness")),
            "{alerts:?}"
        );
        // It is to be admitted against the lane cap again as it starts.
        assert!(shared.lock().harness_resumed.contains(&id));
    }

    /// A ticket marked for the first host, which is a remote host with no
    /// worker connected, holding its harness wait at a build under the mark
    /// `not-harness:claude`, on a paused dispatcher.
    fn disconnected_waiter(
        name: &str,
    ) -> (
        Dispatcher,
        Arc<Shared>,
        Store,
        Arc<crate::ports::clock::fake::FakeClock>,
        TicketId,
        String,
        TempDir,
    ) {
        let (mut config, dir) = config(name);
        let repo = config.repos.keys().next().unwrap().clone();
        let host = config.hosts.keys().next().unwrap().clone();
        config.hosts.get_mut(&host).unwrap().worker_token = Some(PathBuf::from("token"));
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let mut new = crate::store::testing::new_ticket("marked", &[]);
        new.repo = repo;
        let id = store.new_ticket(&new).unwrap().id;
        store.set_host_mark(id, Some(&host), "surveyor").unwrap();
        store
            .set_not_harness(id, "claude", false, "surveyor")
            .unwrap();
        let lanes = Arc::new(Gap(Mutex::new(None)));
        let shared = Arc::new(Shared::new(1));
        let dispatcher = Dispatcher::new(config, clock, lanes, shared.clone()).unwrap();
        shared.lock().paused = true;
        let name = crate::store::harness_condition(&host);
        store
            .harness_hold(
                &name,
                id,
                "build",
                crate::types::Tier::Normal,
                &["claude".to_string()],
            )
            .unwrap();
        (dispatcher, shared, store, fake, id, name, dir)
    }

    fn harness_alerts(store: &Store) -> usize {
        store
            .read_posts(&crate::store::PostFilter {
                addressee: "switchyard",
                after: 0,
                kind: None,
                open_questions: false,
            })
            .unwrap()
            .iter()
            .filter(|post| post.body.contains("can run no harness"))
            .count()
    }

    /// D-164-2: with the host's worker not connected, clearing the
    /// `not-harness` mark ends the wait on the next tick, and no harness
    /// alert goes out while the entries cannot be read.
    #[test]
    fn a_harness_wait_ends_when_the_not_harness_mark_clears_with_the_worker_gone() {
        let (mut dispatcher, shared, store, fake, id, name, _dir) =
            disconnected_waiter("harness-gone");
        fake.advance(Duration::from_secs(3600 * 24));
        dispatcher.tick().unwrap();
        assert!(
            store
                .open_conditions()
                .unwrap()
                .iter()
                .any(|open| open.name == name),
            "the mark is still on: the wait stays"
        );
        assert_eq!(harness_alerts(&store), 0);
        store
            .set_not_harness(id, "claude", true, "surveyor")
            .unwrap();
        dispatcher.tick().unwrap();
        assert!(
            store
                .open_conditions()
                .unwrap()
                .iter()
                .all(|open| open.name != name)
        );
        assert!(shared.lock().harness_resumed.contains(&id));
        assert_eq!(harness_alerts(&store), 0);
    }

    /// D-164-2: with the worker not connected, removing the host mark ends
    /// the wait on the next tick too.
    #[test]
    fn a_harness_wait_ends_when_the_host_mark_goes_with_the_worker_gone() {
        let (mut dispatcher, _, store, _, id, name, _dir) =
            disconnected_waiter("harness-gone-host");
        dispatcher.tick().unwrap();
        store.set_host_mark(id, None, "surveyor").unwrap();
        dispatcher.tick().unwrap();
        assert!(
            store
                .open_conditions()
                .unwrap()
                .iter()
                .all(|open| open.name != name)
        );
    }

    /// [`harness_waiter`] with the waiter's claim taken on its host, so
    /// [`host_lanes`] counts it as the console and `yard status` do.
    fn claimed_harness_waiter(
        name: &str,
    ) -> (
        Config,
        Arc<Shared>,
        Store,
        TicketId,
        String,
        String,
        TempDir,
    ) {
        let lanes = Arc::new(Gap(Mutex::new(None)));
        let (dispatcher, shared, store, _, id, wait, dir) = harness_waiter(name, lanes);
        let config = dispatcher.config.clone();
        let host = config.hosts.keys().next().unwrap().clone();
        store
            .claim(id, &holder(&host), Duration::from_secs(3600))
            .unwrap();
        (config.clone(), shared, store, id, wait, host, dir)
    }

    /// D-164-1: a ticket that waits on a harness holds no lane, so with a
    /// cap of one another ticket may start; it takes one again once the wait
    /// ends. t-336: let go of the wait and marked resumed, it still takes
    /// none until `admit` lets it in.
    #[test]
    fn a_ticket_that_waits_for_a_harness_takes_no_lane() {
        let (config, shared, store, id, name, host, _dir) = claimed_harness_waiter("harness-lane");
        let count = || host_lanes(&store, &config, &shared, &host).unwrap();
        let used = count();
        assert!(used.taking.is_empty(), "{used:?}");
        assert!(!takes_lane(&store, id).unwrap());
        store.condition_release(&name, id).unwrap();
        assert_eq!(count().taking, [id]);
        shared.lock().harness_resumed.insert(id);
        let used = count();
        assert!(used.taking.is_empty(), "{used:?}");
        assert_eq!(used.held_parked, [id]);
    }

    /// t-336: a ticket let go of a harness wait but not yet admitted takes
    /// no lane in the console and status count, as in [`in_flight`]; once
    /// its pass runs it takes one.
    #[test]
    fn a_resumed_harness_waiter_takes_no_lane_until_its_pass_runs() {
        let (config, shared, store, id, name, host, _dir) =
            claimed_harness_waiter("harness-resumed-lane");
        resume_harness_wait(&store, &shared, &name, id).unwrap();
        let used = host_lanes(&store, &config, &shared, &host).unwrap();
        assert!(used.taking.is_empty(), "{used:?}");
        assert_eq!(used.held_parked, [id]);
        {
            let mut state = shared.lock();
            state.running.insert(id);
            state.on_host.insert(id, host.clone());
        }
        let used = host_lanes(&store, &config, &shared, &host).unwrap();
        assert_eq!(used.taking, [id]);
    }

    /// t-336: a lane count taken at any step of a harness wait's release
    /// never shows the idle waiter taking a lane: before the store lets the
    /// wait go the ticket is marked resumed, and after it the mark is still
    /// there. The counts run inside the release, between its steps, so the
    /// interleaving is fixed.
    #[test]
    fn a_lane_count_at_each_step_of_a_harness_release_never_counts_the_waiter() {
        let (config, shared, store, id, name, host, _dir) =
            claimed_harness_waiter("harness-resume-steps");
        let count = || host_lanes(&store, &config, &shared, &host).unwrap();
        assert!(count().taking.is_empty());
        let mut seen = Vec::new();
        resume_with(&shared, id, || {
            assert!(shared.lock().harness_resumed.contains(&id), "marked first");
            seen.push(count());
            let released = store.condition_release(&name, id);
            seen.push(count());
            released
        })
        .unwrap();
        assert!(store.conditions_held(id).unwrap().is_empty());
        seen.push(count());
        for used in &seen {
            assert!(used.taking.is_empty(), "{seen:?}");
            assert_eq!(used.held_parked, [id]);
        }
        // A release that fails takes the mark off: the wait still holds.
        let failed = resume_with(&shared, TicketId(id.0 + 1000), || {
            Err(StoreError::NotWal("test".into()))
        });
        assert!(failed.is_err());
        assert!(
            !shared
                .lock()
                .harness_resumed
                .contains(&TicketId(id.0 + 1000))
        );
    }

    /// t-336: on a one-lane host, ticket A finishing and resumed ticket B
    /// being admitted never shows two lanes in use. [`host_lanes`] reads the
    /// claims, the running set, the resumed marks and each standing under
    /// one hold of the state lock, so a count falls between two steps of the
    /// handover, never inside one; every such point is counted here.
    #[test]
    fn a_lane_count_at_each_step_of_a_handover_to_a_resumed_waiter_counts_one_lane() {
        let (config, shared, store, b, name, host, _dir) =
            claimed_harness_waiter("harness-handover-steps");
        let a = ticket(&store, "a", &[]).id;
        let lease = Duration::from_secs(3600);
        {
            let mut state = shared.lock();
            state.running.insert(a);
            state.on_host.insert(a, host.clone());
        }
        store.claim(a, &holder(&host), lease).unwrap();
        resume_harness_wait(&store, &shared, &name, b).unwrap();
        let count = || host_lanes(&store, &config, &shared, &host).unwrap();
        let mut seen = vec![count()];
        // A finishes: it gives up its claim, then its running mark.
        store.release_claim(a, &holder(&host)).unwrap();
        seen.push(count());
        shared.lock().running.remove(&a);
        seen.push(count());
        // `admit` lets B in: it is marked running, then `start` takes its
        // resumed mark off.
        {
            let mut state = shared.lock();
            state.running.insert(b);
            state.on_host.insert(b, host.clone());
        }
        seen.push(count());
        shared.lock().harness_resumed.remove(&b);
        seen.push(count());
        let taking: Vec<Vec<TicketId>> = seen.into_iter().map(|used| used.taking).collect();
        assert_eq!(
            taking,
            [vec![a], vec![a], vec![], vec![b], vec![b]],
            "a one-lane host counted as using more than one lane"
        );
    }

    /// t-336 (P-1190): no one can change the claims, the running set or the
    /// resumed marks between the reads of one [`host_lanes`] count: at each
    /// point between them the state lock is still held. A count that read
    /// the claims and the marks under separate holds would let a handover
    /// in, and this fails.
    #[test]
    fn a_lane_count_holds_the_state_lock_across_all_its_reads() {
        let (config, shared, store, _id, _name, host, _dir) =
            claimed_harness_waiter("harness-lock-across");
        let mut points = 0;
        let used = host_lanes_between(&store, &config, &shared, &host, || {
            points += 1;
            assert!(
                shared.try_lock().is_none(),
                "the state lock was free at read {points}"
            );
        })
        .unwrap();
        assert_eq!(points, 3);
        assert!(used.taking.is_empty());
    }

    /// Every lane of `host` but `free` held by a filler ticket.
    fn fill_lanes(store: &Store, config: &Config, shared: &Shared, host: &str, free: u32) {
        let lanes = caps(store, config, shared, host).unwrap().lanes;
        for n in 0..lanes.saturating_sub(free) {
            let filler = ticket(store, &format!("filler {n}"), &[]).id;
            store
                .claim(filler, &holder(host), Duration::from_secs(3600))
                .unwrap();
        }
    }

    /// D-164-1: two tickets let go of the same host's harness wait together
    /// do not count each other against the lane: with one lane free, the
    /// first is admitted, the second waits for the lane the first took.
    #[test]
    fn two_tickets_let_go_of_a_harness_wait_together_do_not_block_each_other() {
        let lanes = Arc::new(Gap(Mutex::new(Some(false))));
        let (mut dispatcher, shared, store, _, first, name, _dir) =
            harness_waiter("harness-resumed-pair", lanes);
        let host = crate::store::harness_host(&name).unwrap().to_string();
        let config = dispatcher.config.clone();
        let mut new = crate::store::testing::new_ticket("second", &[]);
        new.repo = store.ticket(first).unwrap().repo;
        let second = store.new_ticket(&new).unwrap().id;
        store
            .set_host_mark(second, Some(&host), "surveyor")
            .unwrap();
        store
            .harness_hold(&name, second, "build", crate::types::Tier::Normal, &[])
            .unwrap();
        for id in [first, second] {
            store
                .claim(id, &holder(&host), Duration::from_secs(3600))
                .unwrap();
        }
        fill_lanes(&store, &config, &shared, &host, 1);
        // The gap is gone for both on this tick.
        dispatcher.tick().unwrap();
        assert!(store.open_conditions().unwrap().is_empty());
        shared.lock().paused = false;
        let admit = |id| {
            admit(
                &store,
                &config,
                &Failing,
                &shared,
                id,
                Some(&host),
                &mut Default::default(),
            )
            .unwrap()
        };
        let admitted = admit(first);
        assert!(admitted.is_ok(), "{admitted:?}");
        let refused = admit(second);
        assert!(
            refused.as_ref().is_err_and(|why| why.contains("lanes")),
            "{refused:?}"
        );
    }

    /// D-164-1: a ticket whose host mark is removed while it waits on the
    /// host's harness needs a free lane to start, as one whose gap ended
    /// does, though another ticket took the lane it left.
    #[test]
    fn a_ticket_that_loses_its_host_mark_needs_a_lane_to_start() {
        let lanes = Arc::new(Gap(Mutex::new(None)));
        let (mut dispatcher, shared, store, _, id, name, _dir) =
            harness_waiter("harness-unmarked-lane", lanes);
        let host = crate::store::harness_host(&name).unwrap().to_string();
        let config = dispatcher.config.clone();
        store
            .claim(id, &holder(&host), Duration::from_secs(3600))
            .unwrap();
        fill_lanes(&store, &config, &shared, &host, 0);
        store.set_host_mark(id, None, "surveyor").unwrap();
        dispatcher.tick().unwrap();
        assert!(store.open_conditions().unwrap().is_empty());
        shared.lock().paused = false;
        let refused = admit(
            &store,
            &config,
            &Failing,
            &shared,
            id,
            Some(&host),
            &mut Default::default(),
        )
        .unwrap();
        assert!(
            refused.as_ref().is_err_and(|why| why.contains("lanes")),
            "{refused:?}"
        );
    }

    /// parks.md section 1: a brief names a red main's failed checks as its
    /// alert does, whether or not a ticket waits on it and a condition is open.
    #[test]
    fn a_red_main_with_no_waiting_ticket_still_names_its_failed_checks_in_a_brief() {
        let (config, _dir) = config("red-main-no-waiter");
        let repo = config.repos.keys().next().unwrap().clone();
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let main = Arc::new(Main {
            ci: Mutex::new(BaseCi::Red),
            down: Mutex::new(false),
        });
        let (mut dispatcher, _shared) = on_main(&config, &clock, &main);
        dispatcher.tick().unwrap();
        assert!(store.open_conditions().unwrap().is_empty());
        let lines = store.factory_lines(None).unwrap();
        assert!(
            lines.contains(&format!(
                "main {repo}: red; Failed: test (run 7 on macos-14)."
            )),
            "{lines:?}"
        );
        // Green again: the line says only that.
        *main.ci.lock().unwrap() = BaseCi::Green;
        dispatcher.tick().unwrap();
        let lines = store.factory_lines(None).unwrap();
        assert!(lines.contains(&format!("main {repo}: green")), "{lines:?}");
    }

    /// parks.md section 1: a `main:<repo>` alert names the failed checks, so
    /// a read that failed when the condition opened holds the one alert back
    /// until a read succeeds; the alert is then posted once, with them.
    #[test]
    fn the_red_main_alert_waits_for_a_read_of_its_failed_checks() {
        use crate::store::{PostFilter, PostKind};

        let (config, _dir) = config("red-main-read-fails");
        let repo = config.repos.keys().next().unwrap().clone();
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let mut new = crate::store::testing::new_ticket("t", &[]);
        new.repo = repo.clone();
        let id = store.new_ticket(&new).unwrap().id;
        let main = Arc::new(Main {
            ci: Mutex::new(BaseCi::Red),
            down: Mutex::new(true),
        });
        let (mut dispatcher, shared) = on_main(&config, &clock, &main);
        shared.lock().paused = true;
        store.condition_hold(&format!("main:{repo}"), id).unwrap();
        let alerts = || {
            store
                .read_posts(&PostFilter {
                    addressee: "flywheel",
                    after: 0,
                    kind: Some(PostKind::Alert),
                    open_questions: false,
                })
                .unwrap()
                .into_iter()
                .map(|post| post.body)
                .collect::<Vec<_>>()
        };
        dispatcher.tick().unwrap();
        fake.advance(Duration::from_secs(31 * 60));
        dispatcher.tick().unwrap();
        dispatcher.tick().unwrap();
        assert_eq!(store.open_conditions().unwrap().len(), 1);
        assert_eq!(alerts(), Vec::<String>::new());
        // GitHub answers: the alert is posted once, naming the check.
        *main.down.lock().unwrap() = false;
        dispatcher.tick().unwrap();
        dispatcher.tick().unwrap();
        let alerts = alerts();
        assert_eq!(alerts.len(), 1, "{alerts:?}");
        assert!(alerts[0].contains("test (run 7 on macos-14)"), "{alerts:?}");
    }

    /// parks.md section 1: a `main:<repo>` holder is a ticket the red main
    /// holds. One that gains an open blocker or a manual hold after main
    /// refused it is refused for that reason first, so it lets go, and the
    /// last to go closes the condition with no alert written.
    #[test]
    fn a_ticket_that_gains_a_blocker_or_a_hold_lets_go_of_the_red_main() {
        use crate::store::Hold;

        let (config, _dir) = config("red-main-blocked-holder");
        let repo = config.repos.keys().next().unwrap().clone();
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let ticket = |title| {
            let mut new = crate::store::testing::new_ticket(title, &[]);
            new.repo = repo.clone();
            store.new_ticket(&new).unwrap().id
        };
        let (waiting, blocked, held, blocker) = (
            ticket("waiting"),
            ticket("blocked"),
            ticket("held"),
            ticket("blocker"),
        );
        let main = Arc::new(Main {
            ci: Mutex::new(BaseCi::Red),
            down: Mutex::new(false),
        });
        let (mut dispatcher, shared) = on_main(&config, &clock, &main);
        shared.lock().paused = true;
        let name = format!("main:{repo}");
        for id in [waiting, blocked, held] {
            store.condition_hold(&name, id).unwrap();
        }
        dispatcher.tick().unwrap();
        assert_eq!(store.open_conditions().unwrap()[0].tickets.len(), 3);
        // Admission now refuses two of them for another reason.
        store.block(blocked, blocker).unwrap();
        store.hold(held, &Hold::Sighting).unwrap();
        dispatcher.tick().unwrap();
        let open = store.open_conditions().unwrap();
        assert_eq!(open.len(), 1, "{open:?}");
        assert_eq!(open[0].tickets, [waiting]);
        // The last one blocked too: nothing waits, so nothing stays open.
        store.block(waiting, blocker).unwrap();
        dispatcher.tick().unwrap();
        assert!(store.open_conditions().unwrap().is_empty());
    }

    /// parks.md P2: the console stopping the only ticket that waits on a CI
    /// wait leaves no pass to release it, so the dispatcher's sweep does: the
    /// condition closes, with its note when it had alerted.
    #[test]
    fn a_ticket_stopped_by_hand_lets_go_of_the_ci_condition_it_held() {
        use crate::store::{PostFilter, PostKind};

        let (config, _dir) = config("stopped-ci-holder");
        let repo = config.repos.keys().next().unwrap().clone();
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let mut new = crate::store::testing::new_ticket("t", &[]);
        new.repo = repo.clone();
        let id = store.new_ticket(&new).unwrap().id;
        let name = format!("ci:{repo}");
        store.condition_hold(&name, id).unwrap();
        assert!(store.condition_alert(&name, 0, Some("stuck")).unwrap());
        let main = Arc::new(Main {
            ci: Mutex::new(BaseCi::Green),
            down: Mutex::new(false),
        });
        let (mut dispatcher, shared) = on_main(&config, &clock, &main);
        shared.lock().paused = true;
        // A ticket that is only waiting keeps it.
        dispatcher.tick().unwrap();
        assert_eq!(store.open_conditions().unwrap().len(), 1);
        // Stopped by hand: no pass follows, and the next tick lets go.
        store
            .append_event(id, "parked", &serde_json::json!({"reason": "stopped"}))
            .unwrap();
        dispatcher.tick().unwrap();
        assert!(store.open_conditions().unwrap().is_empty());
        let notes = store
            .read_posts(&PostFilter {
                addressee: "switchyard",
                after: 0,
                kind: Some(PostKind::Closed),
                open_questions: false,
            })
            .unwrap();
        assert_eq!(notes.len(), 1, "{notes:?}");
    }

    #[test]
    fn a_pending_main_keeps_the_state_it_had_and_records_nothing() {
        let (config, _dir) = config("pending-main");
        let repo = config.repos.keys().next().unwrap().clone();
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let main = Arc::new(Main {
            ci: Mutex::new(BaseCi::Pending),
            down: Mutex::new(false),
        });
        let set = |ci| *main.ci.lock().unwrap() = ci;
        let (mut dispatcher, shared) = on_main(&config, &clock, &main);
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let red = || shared.lock().red.contains(&repo);

        // Green on first sight.
        dispatcher.tick().unwrap();
        assert!(!red());
        assert_eq!(changes(&store), []);

        // A finished failure turns it red; pending after it stays red.
        set(BaseCi::Red);
        fake.advance(Duration::from_secs(1));
        dispatcher.tick().unwrap();
        set(BaseCi::Pending);
        fake.advance(Duration::from_secs(1));
        dispatcher.tick().unwrap();
        assert!(red());
        assert_eq!(changes(&store), [(true, 2_000)]);

        // An all-passed commit turns it green; pending after it stays green.
        set(BaseCi::Green);
        fake.advance(Duration::from_secs(1));
        dispatcher.tick().unwrap();
        set(BaseCi::Pending);
        fake.advance(Duration::from_secs(1));
        dispatcher.tick().unwrap();
        assert!(!red());
        assert_eq!(changes(&store), [(true, 2_000), (false, 4_000)]);
    }

    #[test]
    fn a_failed_red_main_close_is_retried_with_the_count_of_held_merges() {
        let (config, _dir) = config("red-main-retry");
        let repo = config.repos.keys().next().unwrap().clone();
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let root = store
            .new_post(&crate::store::NewPost {
                sender: "yardd".to_string(),
                addressee: Some("owner".to_string()),
                kind: crate::store::PostKind::Alert,
                ticket: None,
                reply_to: None,
                body: crate::store::red_main_title(&repo),
            })
            .unwrap()
            .id;
        let main = Arc::new(Main {
            ci: Mutex::new(BaseCi::Red),
            down: Mutex::new(false),
        });
        let (mut dispatcher, shared) = on_main(&config, &clock, &main);
        dispatcher.tick().unwrap();
        for pr in [1, 2] {
            shared
                .lock()
                .held
                .entry(repo.clone())
                .or_default()
                .insert(crate::types::PrNumber(pr));
        }

        // The close fails once: a trigger refuses the thread's green post.
        let other = rusqlite::Connection::open(&config.database).unwrap();
        other
            .execute_batch(
                "CREATE TRIGGER no_green BEFORE INSERT ON posts
                 WHEN NEW.body LIKE 'Main is green%'
                 BEGIN SELECT RAISE(ABORT, 'refused'); END;",
            )
            .unwrap();
        *main.ci.lock().unwrap() = BaseCi::Green;
        fake.advance(Duration::from_secs(1));
        dispatcher.tick().unwrap();
        assert!(store.topic(root).unwrap().open);

        other.execute_batch("DROP TRIGGER no_green;").unwrap();
        fake.advance(Duration::from_secs(1));
        dispatcher.tick().unwrap();
        let topic = store.topic(root).unwrap();
        assert!(!topic.open);
        assert_eq!(
            topic.replies[0].body,
            "Main is green again; 2 merges were held"
        );
        assert!(shared.lock().held.is_empty());
    }

    #[test]
    fn the_green_report_counts_each_ticket_that_waited_on_main_not_only_held_merges() {
        let (config, _dir) = config("red-main-waiters");
        let repo = config.repos.keys().next().unwrap().clone();
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let root = store
            .new_post(&crate::store::NewPost {
                sender: "yardd".to_string(),
                addressee: Some("owner".to_string()),
                kind: crate::store::PostKind::Alert,
                ticket: None,
                reply_to: None,
                body: crate::store::red_main_title(&repo),
            })
            .unwrap()
            .id;
        let main = Arc::new(Main {
            ci: Mutex::new(BaseCi::Red),
            down: Mutex::new(false),
        });
        let (mut dispatcher, shared) = on_main(&config, &clock, &main);
        shared.lock().paused = true;
        // One head waits on what fails on main (no merge was held), and the
        // conductor holds `main:<repo>` for it.
        let mut new = crate::store::testing::new_ticket("waits", &[]);
        new.repo = repo.clone();
        let waiting = store.new_ticket(&new).unwrap().id;
        store
            .condition_hold(&format!("main:{repo}"), waiting)
            .unwrap();
        dispatcher.tick().unwrap();
        assert!(shared.lock().held.is_empty());

        *main.ci.lock().unwrap() = BaseCi::Green;
        fake.advance(Duration::from_secs(1));
        dispatcher.tick().unwrap();
        let topic = store.topic(root).unwrap();
        assert!(!topic.open);
        assert_eq!(
            topic.replies[0].body,
            "Main is green again; 1 merges were held"
        );
    }

    /// Every pass panics; main is green.
    struct Panicking;

    impl Lanes for Panicking {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            panic!("a pass that panics");
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    #[test]
    fn a_pass_that_panics_stops_counting_its_ticket_as_running() {
        let (config, _dir) = config("pass-panics");
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let id = ticket(
            &Store::open(&config.database, clock.clone()).unwrap(),
            "a",
            &[],
        )
        .id;
        let shared = Arc::new(Shared::new(1));
        let mut dispatcher =
            Dispatcher::new(config.clone(), clock, Arc::new(Panicking), shared.clone()).unwrap();

        assert_eq!(dispatcher.tick().unwrap(), [id]);
        dispatcher.settle();

        let state = shared.lock();
        assert!(!state.running.contains(&id));
        let wait = Duration::from_secs(config.service.wait_secs);
        assert_eq!(state.not_before.get(&id), Some(&wait));
    }

    #[test]
    fn a_pass_that_panics_every_time_parks_after_three() {
        let (config, _dir) = config("panics-park");
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        let shared = Shared::new(1);
        for _ in 0..MAX_ERRORS {
            shared.lock().running.insert(id);
            assert!(matches!(
                pass(&Panicking, &shared, &clock, &config, id),
                Err(ConductorError::Panicked(_))
            ));
        }
        let parks = store.events(id).unwrap();
        let park = parks.last().unwrap();
        assert_eq!(park.name, "parked");
        assert_eq!(park.payload["reason"], "pass_failed");
        let seen = park.payload["seen"].as_str().unwrap();
        assert!(seen.contains("a pass that panics"), "seen: {seen}");
        assert!(!shared.lock().running.contains(&id));
    }

    /// Every pass ends in a park; main is green.
    struct Parking;

    impl Lanes for Parking {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            Ok(Report {
                outcome: Outcome::Park(ParkReport {
                    step: Step::Build,
                    reason: ParkReason::JobFailed,
                    seen: String::new(),
                    logs: Vec::new(),
                }),
                alerts: Vec::new(),
            })
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    /// A ticket whose job was refused a job slot waits for one until its next
    /// pass ends without asking again: a pass that parks it ends the wait, so
    /// it keeps no slot from a ticket that will ask (D-340-2).
    #[test]
    fn a_pass_that_parks_ends_its_tickets_wait_for_a_job_slot() {
        use crate::service::gate::{JobAsk, Rank};
        let (config, _dir) = config("park-ends-job-wait");
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        let shared = Shared::new(1);
        shared.lock().on_host.insert(id, "lane-host".to_string());
        let slots = shared.slots("lane-host");
        slots.set_job_caps(Some(1), Some(1));
        slots.reserve_job(
            "x",
            None,
            JobAsk {
                ticket: None,
                repo: "example/other".to_string(),
                fix: false,
            },
        );
        let ask = JobAsk {
            ticket: Some(id),
            repo: "example/widgets".to_string(),
            fix: false,
        };
        let rank = Rank {
            level: crate::types::Priority::Normal,
            not_fix: true,
            fixes_main_at: None,
            urgent_at: None,
            unclaimed: false,
            claimed_at: None,
            ticket: id,
        };
        // The job was refused in a pass that ends as a wait: the place is kept.
        assert!(
            slots
                .take_job("k", &ask, rank, &Default::default())
                .is_err()
        );
        slots.end_pass(id);
        assert_eq!(slots.job_waiting(), vec![id]);
        // The next pass parks the ticket without asking.
        shared.lock().running.insert(id);
        pass(&Parking, &shared, &clock, &config, id).unwrap();
        assert!(slots.job_waiting().is_empty());
    }

    /// A clock that, once armed, blocks each read until the test lets it
    /// go: a store call that waits on SQLite.
    struct Stalling {
        armed: std::sync::atomic::AtomicBool,
        entered: Mutex<std::sync::mpsc::Sender<()>>,
        go: Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl Clock for Stalling {
        fn now(&self) -> Timestamp {
            if self.armed.swap(false, std::sync::atomic::Ordering::SeqCst) {
                let _ = self.entered.lock().unwrap().send(());
                let _ = self.go.lock().unwrap().recv();
            }
            Timestamp(1_000)
        }
    }

    /// A ticket `yard host forget` took from the worker-backed service host
    /// is local: its close is admitted while that worker is gone and has not
    /// registered since yardd started.
    #[test]
    fn a_forgotten_ticket_is_admitted_with_its_service_host_worker_gone() {
        let (mut config, _dir) = config("forgotten-admit");
        let host = config.service.host.clone();
        config.hosts.get_mut(&host).unwrap().worker_token = Some(PathBuf::from("token"));
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock).unwrap();
        let id = ticket(&store, "a", &[]).id;
        store
            .append_event(id, PLACED, &json!({ "host": host }))
            .unwrap();
        let shared = Shared::new(1);
        shared.lock().awaiting.insert(host.clone());
        let admit = || {
            admit(
                &store,
                &config,
                &Failing,
                &shared,
                id,
                None,
                &mut Default::default(),
            )
            .unwrap()
        };
        // Placed, it waits for its worker.
        let waits = admit().unwrap_err();
        assert!(waits.contains("has not registered"), "{waits}");

        store
            .append_event(id, "parked", &json!({"reason": HOST_LOST}))
            .unwrap();
        let close = json!({"reason": "its host is gone", "by": "switchyard"});
        store.append_event(id, "close.requested", &close).unwrap();
        assert_eq!(admit(), Ok(host));
    }

    #[test]
    fn admit_leaves_the_state_lock_free_while_it_waits_on_the_store() {
        let (config, _dir) = config("admit-lock");
        let (entered, stalled) = std::sync::mpsc::channel();
        let (go, wait) = std::sync::mpsc::channel();
        let stalling = Arc::new(Stalling {
            armed: false.into(),
            entered: Mutex::new(entered),
            go: Mutex::new(wait),
        });
        let clock: Arc<dyn Clock> = stalling.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        let shared = Arc::new(Shared::new(1));

        stalling
            .armed
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let admitting = {
            let (config, shared, clock) = (config.clone(), shared.clone(), clock.clone());
            std::thread::spawn(move || {
                let store = Store::open(&config.database, clock).unwrap();
                admit(
                    &store,
                    &config,
                    &Failing,
                    &shared,
                    id,
                    None,
                    &mut Default::default(),
                )
                .unwrap()
            })
        };
        stalled.recv_timeout(Duration::from_secs(10)).unwrap();

        let (locked, got) = std::sync::mpsc::channel();
        let locker = shared.clone();
        std::thread::spawn(move || {
            drop(locker.lock());
            let _ = locked.send(());
        });
        let free = got.recv_timeout(Duration::from_millis(100));
        go.send(()).unwrap();
        assert!(free.is_ok(), "the state lock was held while admit waited");
        assert_eq!(admitting.join().unwrap(), Ok("lane-host".to_string()));
        assert!(shared.lock().running.contains(&id));
    }

    #[test]
    fn a_held_ticket_is_not_admitted_unless_it_is_being_closed() {
        let (config, _dir) = config("admit-held");
        let clock: Arc<dyn Clock> = Arc::new(Watching {
            shared: Arc::new(Shared::new(1)),
            ticket: TicketId(1),
            running: Mutex::new(Vec::new()),
        });
        let store = Store::open(&config.database, clock).unwrap();
        let id = ticket(&store, "a", &[]).id;
        store.hold(id, &crate::store::Hold::Sighting).unwrap();
        let shared = Shared::new(1);
        let admit = || {
            admit(
                &store,
                &config,
                &Failing,
                &shared,
                id,
                None,
                &mut Default::default(),
            )
        };

        let refused = admit().unwrap().unwrap_err();
        assert!(refused.contains("is held"), "{refused}");
        assert!(!shared.lock().running.contains(&id));

        let close = json!({"reason": "duplicate", "by": "flywheel"});
        store.append_event(id, "close.requested", &close).unwrap();
        assert!(admit().unwrap().is_ok());
        assert!(shared.lock().running.contains(&id));
    }

    /// Order O6: a red main holds merges only; admission starts the ticket.
    #[test]
    fn a_red_main_refuses_no_start() {
        let (config, _dir) = config("admit-red");
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock).unwrap();
        let ticket = ticket(&store, "a", &[]);
        let shared = Arc::new(Shared::new(1));
        shared.lock().red.insert(ticket.repo.clone());

        let admitted = admit(
            &store,
            &config,
            &Failing,
            &shared,
            ticket.id,
            None,
            &mut Default::default(),
        )
        .unwrap();
        assert!(admitted.is_ok(), "{admitted:?}");
        assert!(shared.lock().running.contains(&ticket.id));
        assert!(store.open_conditions().unwrap().is_empty());
    }

    /// Main's first read panics, the second is green; later reads block, so
    /// the dispatcher stops ticking once the test has what it needs.
    struct PanicsOnce {
        reads: std::sync::atomic::AtomicUsize,
        second: Mutex<std::sync::mpsc::Sender<()>>,
    }

    impl Lanes for PanicsOnce {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            unreachable!("no ticket to launch")
        }

        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            match self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
                0 => panic!("main's first read panics"),
                1 => {
                    self.second.lock().unwrap().send(()).unwrap();
                    Ok(BaseCi::Green)
                }
                _ => loop {
                    std::thread::park();
                },
            }
        }

        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption in this test")
        }
    }

    #[test]
    fn a_tick_that_panics_does_not_end_the_dispatcher() {
        let (mut config, _dir) = config("tick-panics");
        config.service.tick_secs = 0;
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let (second, read_again) = std::sync::mpsc::channel();
        let lanes = Arc::new(PanicsOnce {
            reads: 0.into(),
            second: Mutex::new(second),
        });
        let shared = Arc::new(Shared::new(1));
        let dispatcher = Dispatcher::new(config, clock, lanes, shared).unwrap();

        let running = std::thread::spawn(move || dispatcher.run());

        read_again
            .recv_timeout(Duration::from_secs(10))
            .expect("main read again after the panic");
        assert!(!running.is_finished());
    }

    fn spend(tokens: i64, cost_usd: f64) -> BrakeSpend {
        BrakeSpend {
            tokens,
            cost_usd,
            ..BrakeSpend::default()
        }
    }

    #[test]
    fn the_median_needs_three_merged_tickets() {
        assert_eq!(median(&[spend(1, 1.0), spend(2, 2.0)]), None);
        let spends = [
            spend(30, 1.0),
            spend(10, 9.0),
            spend(20, 5.0),
            spend(99, 2.0),
        ];
        assert_eq!(median(&spends), Some(spend(30, 5.0)));
    }
}
