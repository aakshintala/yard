//! The dispatcher: the part of `yardd` that launches conductor passes.
//!
//! Each tick it starts a backup on its own thread when one is due, fires the commitments whose
//! time has come, starts and collects main's CI reads (waiting only for each repo's first read),
//! then, unless launching is paused, launches a pass on its own thread
//! for each ticket that may run (below). Between ticks it pauses `tick_secs`, or less
//! when the [`Wake`] signal is raised (`docs/design/pipeline.md`, "Tick cadence").
//! The tickets that may run:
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
//! While a deploy of yard is not confirmed (`docs/design/worker.md`, section
//! 9a) a tick only reads the updater's result file: nothing below starts and
//! nothing is written to GitHub.
//!
//! A pass that ends in an error is not a park: the ticket runs again after
//! the wait, and after `limits.pass_errors` errors in a row it parks with
//! `pass_failed`.
//!
//! Holds: The dispatcher, the build cap and merge hold around a pass.
//!
//! Edit it for: Scheduling, caps, brakes.

use crate::StoreConfig;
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
    Wait, overlap_stands, place,
};
use crate::config::Config;
use crate::gauges::Limit;
use crate::ports::clock::Clock;
use crate::ports::github::{BaseCi, main_counted};
use crate::ports::job_runner::JobKind;
use crate::service::{Lanes, ServiceError, Shared, State, holder};
use crate::store::{
    BrakeSpend, Caps, EventRow, OpenWait, Reason, RepoSpends, Store, StoreError, Ticket,
    TicketKind, TicketState, Waiting,
};
use crate::types::{TicketId, Timestamp};

pub(crate) mod builds;
mod cpu;
pub(crate) mod quota_feed;
pub mod release;
pub(crate) mod waits;
pub(crate) mod wake;
mod workflow_alerts;
pub(crate) use waits::{HeldFor, LaneKey, OVERLAP, Refusal, Unplaced, placed_word, wait_waiting};
pub(crate) use wake::Wake;

mod admits;
mod backup;
mod ci_ends;
mod count_checks;
mod main_waits;
mod merge_stall;
mod run_waits;
mod shipped;
pub(crate) mod sleeping;
pub(crate) use backup::BackupRuns;
pub(crate) use backup::{Made as BackupMade, now as backup_now};
mod fit;
mod fix_first;
mod github_usage;
mod gone_close;
mod hand_ci;
mod host_label;
mod hosts;
mod kinds;
mod launch;
mod main_fix;
mod main_read;
mod moves;
mod own_samples;
mod own_work;
mod passes;
mod placement_pressure;
mod progress;
#[cfg(test)]
pub(crate) use progress::LONG_TICK_MINUTES;
pub(crate) use progress::TickProgress;
use progress::TickRunning;
pub(crate) use progress::counts;
mod quarantine_read;
pub(crate) mod rented_need;
mod reserve;
mod serving;
mod share;
mod wip;
pub(crate) use share::{Queue, Share, Shares};
mod role_logs;
mod upkeep;
mod urgent;
mod watch;
use admits::waits_at_merge;
pub use admits::{
    HOST_LOST, LaneUse, admission, admit, forgotten, host_lanes, parked, placed, saved_given_up,
    stopped, takes_lane, unrooted_move,
};
use admits::{
    Standing, may_pass_cap, not_in_hosts, released_workflow_edit, said, standing, waited_since,
};
#[cfg(test)]
use admits::{host_lanes_between, lanes_in_use};
#[cfg(test)]
use hosts::resume_with;
pub use hosts::{
    Fit, JobCaps, OpenPrs, apply_caps, apply_review_job_cap, caps, connected, host_kinds,
    in_flight, job_caps, mark_bars, mark_refusal, mark_refusals, only_marked, only_marked_hosts,
    open_prs, pinned, place_ready, placement, running_jobs, serves,
};
use hosts::{PIPELINE, Tiers, pipeline_rank, repo_lanes, resume_harness_wait};
pub(crate) use kinds::{KindRule, host_kind, kind_rule};
pub(crate) use main_fix::{Filed, GREEN_LOOKBACK, MainRun, read_main_run, read_main_run_at};
pub use passes::{Medians, brake, brake_noting, note_stop, park_here, park_stopped, pass};
pub(crate) use passes::{admitted_row, take_lane_back, write_wait};
use passes::{cut_name, end_merge_waits, stands_down, stop_jobs, sweep_conflict};
#[cfg(test)]
use passes::{median, no_model_notice};
use reserve::held_from;
pub(crate) use reserve::{reserve_use, reserves};

pub(crate) use crate::ticket_state::values::LANE_OVER_CAP;
pub(crate) use crate::values::constants::PLACED;
pub(crate) use crate::values::constants::PLACEMENT_MOVED;
pub(crate) use crate::values::constants::RELEASES;
pub(crate) use crate::values::constants::SPEND_STOPPED;
pub(crate) use crate::values::constants::STOPS;
pub(crate) use crate::values::constants::UNPARKED;
/// The brake needs this many merged tickets before a median means anything.
pub(crate) const MIN_MERGED: usize = 3;

/// The tests' pass-error limit: the default, which their configs keep.
#[cfg(test)]
pub(crate) const MAX_ERRORS: u32 = crate::config::Limits::DEFAULT.pass_errors;

/// How long the ref a close saved unmerged work to is kept: 30 days.
pub(crate) const SAVED_WORK_KEPT: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// A full host's slot numbers, holder keys and recorded start times.
type BuildSlotSnapshot = BTreeMap<u32, (String, Option<i64>)>;

/// Successful ticket stop targets, independent of the candidate host.
type StopTargets = HashMap<TicketId, Option<(JobKind, String)>>;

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
    /// Each repo's issue sync, while one runs.
    syncs: HashMap<String, JoinHandle<()>>,
    /// The nightly push off the host, while one runs (contracts.md, the
    /// store, "Off-host push").
    push: Option<JoinHandle<()>>,
    /// Set while the push thread runs, read by the backup's copy when it is
    /// about to sync `files/`.
    push_busy: Arc<std::sync::atomic::AtomicBool>,
    /// A test's stand-in for the hourly copy, run by `tick`.
    #[cfg(test)]
    backup_write: Option<backup::TestWrite>,
    /// The hourly backup, while one runs on its own thread (t-1092).
    backup: Option<backup::Running>,
    /// The `count:` commitments' checks, one at a time off the tick.
    counts: count_checks::Checks,
    /// When the next backup is due, on the clock's monotonic reading: now
    /// when none was tried, `backup_secs` after one written,
    /// `backup_retry_secs` after one that failed.
    next_backup: Option<Duration>,
    /// When the closed wait spans were last deleted, on the same clock.
    last_span_delete: Option<Duration>,
    /// When the output retention sweep last succeeded.
    last_output_delete: Option<Duration>,
    /// The last successful saved-ref cutoff and deletions to retry.
    saves_before: Option<Timestamp>,
    saves_failed: BTreeSet<TicketId>,
    /// When the watch last read, on the same clock (`watch`).
    last_watch: Option<Duration>,
    /// For each job log stored from this host, the next line to store and the
    /// byte it starts at.
    log_read: std::cell::RefCell<HashMap<String, (u64, u64)>>,
    /// Local directories whose completion receipt was successfully recorded.
    whole_local_logs: std::cell::RefCell<BTreeSet<PathBuf>>,
    /// Runner directories already known to have a completion receipt.
    whole_role_logs: std::cell::RefCell<BTreeSet<PathBuf>>,
    /// Runner marks that could not be read, with the runner file's size and
    /// write time when it was read; a pass skips one until the file changes
    /// (t-3542).
    bad_role_marks: Arc<std::sync::Mutex<HashMap<PathBuf, (u64, std::time::SystemTime)>>>,
    /// The last successful session-event retention sweep.
    last_session_prune: std::cell::Cell<Option<Duration>>,
    /// Runner I/O never occupies the dispatcher's tick.
    role_logs: std::cell::RefCell<Option<JoinHandle<()>>>,
    /// Last periodic refresh of externally closed and reopened PRs.
    last_pr_refresh: Option<Duration>,
    main_reads: std::cell::RefCell<HashMap<String, main_read::ReadState>>,
    /// When each connected host's free-lane count last rose from 0, as the
    /// end of a tick or the watch saw it; no entry while the host is full or
    /// out of `[hosts]` (t-1235).
    lanes_free_since: HashMap<String, Timestamp>,
    /// Full build-slot snapshots and when that unchanged set was first seen.
    build_blockages: HashMap<String, (BuildSlotSnapshot, Timestamp)>,
    /// Idle conditions present after the last claim attempt and after two
    /// consecutive claim attempts, respectively. Watch reads alone never
    /// advance this guard.
    idle_pending: BTreeSet<String>,
    idle_ready: BTreeSet<String>,
    /// When each repo's issues were last polled, on the same clock.
    last_poll: HashMap<String, Duration>,
    /// The release hold's reads (order.md, Amendment 2026-12-09).
    releases: release::Reads,
    /// When each repo's open PRs were last read for `yard/ci`.
    hand_reads: hand_ci::HandReads,
    /// When each repo's quarantine on main was last read (t-1228).
    quarantine_reads: HashMap<String, Duration>,
    /// Where the once-per-ticket "placed nowhere" line goes; stderr unless a
    /// test takes it.
    unplaced_log: Box<dyn Fn(&str) + Send>,
    /// The `[quota] feed`'s background reader.
    quota_feed: quota_feed::Reader,
    /// The check-worktree removals that failed, each `(host, ticket)`, left
    /// out of the sweeps until one finds no other to remove.
    check_sweep_failed: BTreeSet<(String, TicketId)>,
    /// The updater's answer on a deploy that is not confirmed.
    update: crate::service::deploy::Watch,
    /// When this run of yardd made its dispatcher (ms): an edit job's
    /// finish claimed before it is no thread's now (`finish_edits`).
    started_at: i64,
    /// Successful stop targets shared by every host read in this tick.
    stop_targets: std::cell::RefCell<Option<StopTargets>>,
    #[cfg(test)]
    stop_target_reads: std::cell::Cell<usize>,
    /// What the last sample of this process read (`own_samples`).
    own: own_samples::Sampler,
}

/// How many check worktrees a tick's sweep removes at most: each may take
/// a git call and a Fiber hub call, and the tick waits on them (t-1121).
pub const CHECK_SWEEP_BATCH: usize = 20;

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
        crate::service::live_reminders::start(&store, &file, crate::values::constants::VERSION)?;
        store.refresh_round_alerts()?;
        let started_at = clock.now().0;
        shared.tick.mark_ended(clock.as_ref());
        let work = shared.work.clone();
        let mut dispatcher = Dispatcher {
            live,
            config: crate::settings::in_force(&file, &store)?,
            file,
            store,
            clock,
            lanes,
            shared,
            passes: Vec::new(),
            syncs: HashMap::new(),
            push: None,
            push_busy: Arc::default(),
            #[cfg(test)]
            backup_write: None,
            backup: None,
            counts: count_checks::Checks::default().noting(work.clone()),
            next_backup: None,
            last_span_delete: None,
            last_output_delete: None,
            saves_before: None,
            saves_failed: BTreeSet::new(),
            last_watch: None,
            log_read: Default::default(),
            whole_local_logs: Default::default(),
            whole_role_logs: Default::default(),
            bad_role_marks: Default::default(),
            last_session_prune: Default::default(),
            role_logs: Default::default(),
            last_pr_refresh: None,
            main_reads: std::cell::RefCell::new(HashMap::new()),
            lanes_free_since: HashMap::new(),
            build_blockages: HashMap::new(),
            idle_pending: BTreeSet::new(),
            idle_ready: BTreeSet::new(),
            last_poll: HashMap::new(),
            releases: release::Reads::default(),
            hand_reads: hand_ci::HandReads::default(),
            quarantine_reads: HashMap::new(),
            unplaced_log: Box::new(|line| eprintln!("{line}")),
            quota_feed: quota_feed::Reader::live().noting(work),
            check_sweep_failed: BTreeSet::new(),
            update: crate::service::deploy::Watch::new(crate::service::deploy::result_file()),
            started_at,
            stop_targets: Default::default(),
            #[cfg(test)]
            stop_target_reads: Default::default(),
            own: own_samples::Sampler::default(),
        };
        for open in dispatcher.store.open_conditions()? {
            for host in dispatcher.config.hosts.keys() {
                if open.name != format!("host:{host}:disk") {
                    continue;
                }
                for id in &open.tickets {
                    let ticket = dispatcher.store.ticket(*id)?;
                    if let Some(repo) = dispatcher.config.repos.get(&ticket.repo) {
                        dispatcher.shared.slots(host).restore_disk_wait(
                            crate::service::gate::Need {
                                ticket: Some(*id),
                                repo: ticket.repo,
                                disk_gb: repo.build_free_gb,
                                ..Default::default()
                            },
                        );
                    }
                }
            }
        }
        dispatcher.delete_old_outputs(Timestamp(started_at));
        dispatcher.start_releases();
        Ok(dispatcher)
    }

    /// Remove the worktrees host checks left for tickets already closed, the
    /// `<ticket>-check` scratch checkout with them, on each host yardd runs
    /// in-process or has connected (repos.md section 2, t-1065): at most
    /// [`CHECK_SWEEP_BATCH`] a tick, so a start that finds hundreds left
    /// holds no tick long and the socket answers from the start (t-1121).
    /// This also takes a returned ticket's (`yard return` closes with none
    /// of the conductor's steps). A host with a worker has its own removed
    /// at its registration too. A failed removal is logged and skipped
    /// until a sweep finds no other left, then tried again. The removals
    /// of one sweep read Fiber's hub once (`one_listing`).
    fn sweep_check_worktrees(&mut self) {
        let mut failed = std::mem::take(&mut self.check_sweep_failed);
        harness::fiber::forget::one_listing(|| self.sweep_check_batch(&mut failed));
        self.check_sweep_failed = failed;
    }

    /// One tick's sweep: [`Dispatcher::sweep_check_worktrees`]. `failed`
    /// holds the removals that failed since the last sweep that found no
    /// other left.
    fn sweep_check_batch(&self, failed: &mut BTreeSet<(String, TicketId)>) {
        let mut hosts = match self.store.all_check_hosts() {
            Ok(hosts) => hosts,
            Err(error) => {
                eprintln!("yardd: listing hosts with check worktrees: {error}");
                return;
            }
        };
        hosts.extend(
            self.file
                .repos
                .values()
                .flat_map(|repo| repo.host_checks.iter().map(|check| check.host.clone())),
        );
        hosts.sort_unstable();
        hosts.dedup();
        let reachable =
            |host: &str| !self.file.remote(host) || self.shared.workers.get(host).is_some();
        let mut budget = CHECK_SWEEP_BATCH;
        let mut skipped = false;
        for host in hosts.iter().filter(|host| reachable(host)) {
            let left =
                crate::service::hosts::check_worktrees_left_on(&self.store, &self.file, host);
            let left = match left {
                Ok(left) => left,
                Err(error) => {
                    eprintln!("yardd: listing check worktrees left on {host}: {error}");
                    continue;
                }
            };
            for ticket in left {
                let key = (host.clone(), ticket);
                if failed.contains(&key) {
                    skipped = true;
                    continue;
                }
                if budget == 0 {
                    return;
                }
                budget -= 1;
                let removed = self
                    .store
                    .ticket(ticket)
                    .map_err(|error| error.to_string())
                    .and_then(|row| {
                        if self
                            .config
                            .repos
                            .get(&row.repo)
                            .is_some_and(|repo| repo.access_only)
                        {
                            return Ok(());
                        }
                        let scratch_only =
                            crate::service::hosts::keeps_worktree_on(&self.store, ticket, host)
                                .map_err(|error| error.to_string())?;
                        match scratch_only {
                            true => self.lanes.remove_scratch_checkout(host, &row.repo, ticket),
                            false => self.lanes.remove_worktree(host, &row.repo, ticket),
                        }
                        .map_err(|error| error.to_string())
                    })
                    .and_then(|()| {
                        crate::service::hosts::check_worktree_removed(&self.store, ticket, host)
                            .map_err(|error| error.to_string())
                    });
                if let Err(error) = removed {
                    eprintln!("yardd: removing {ticket}'s check worktree on {host}: {error}");
                    failed.insert(key);
                }
            }
        }
        // Nothing left but failures: the next sweep tries them again.
        if budget == CHECK_SWEEP_BATCH && skipped {
            failed.clear();
        }
    }

    /// Send the "placed nowhere" and history limit lines to `sink` instead of
    /// stderr.
    pub fn log_unplaced_to(&mut self, sink: impl Fn(&str) + Send + 'static) {
        self.unplaced_log = Box::new(sink);
    }

    /// Read the `[quota] feed` through `fetch` instead of over HTTP.
    #[cfg(test)]
    pub(crate) fn read_quota_feed_with(&mut self, fetch: quota_feed::Fetch) {
        self.quota_feed = quota_feed::Reader::new(fetch).noting(self.shared.work.clone());
    }

    /// Tick forever: `tick_secs` apart, or sooner when the wake signal is
    /// raised (pipeline.md, "Tick cadence"). A tick that panics is logged
    /// and the next tick runs as usual.
    pub(crate) fn run(mut self) {
        hold_first_tick();
        let shared = self.shared.clone();
        loop {
            match std::panic::catch_unwind(AssertUnwindSafe(|| self.tick())) {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => eprintln!("yardd: dispatcher: {error}"),
                Err(panic) => eprintln!("yardd: dispatcher: a tick panicked: {}", said(&*panic)),
            }
            self.pause(wait_step(&shared));
        }
    }

    /// Wait for the next tick, a second at a time, giving the quota feed's
    /// reader a turn after each: reads start every `[quota] refresh_secs`
    /// and finished ones are stored at once, whatever the tick's length.
    ///
    /// The wait is `tick_secs`, unless the wake signal is raised, before or
    /// during it: then it ends once two seconds have passed since it
    /// began. The wake is taken as the wait ends, so any number of raises
    /// make one tick, and a raise during that tick makes the next. `sleep`
    /// waits a step; `early` says it may end the step when a wake is raised.
    /// Returns whether a wake ended the wait.
    fn pause(&mut self, mut sleep: impl FnMut(Duration, bool)) -> bool {
        let service = self.live.get().service.clone();
        let tick = Duration::from_secs(service.tick_secs);
        let floor = Duration::from_secs(2).min(tick);
        let shared = self.shared.clone();
        let start = self.clock.monotonic();
        loop {
            let waited = self.clock.monotonic().saturating_sub(start);
            let woken = shared.wake.raised();
            if waited >= tick || (woken && waited >= floor) {
                shared.wake.take();
                return woken && waited < tick;
            }
            let left = match woken {
                true => floor - waited,
                false => tick - waited,
            };
            sleep(Duration::from_secs(1).min(left), !woken);
            let now = self.clock.monotonic();
            let _cpu = shared.work.cpu_span("quota feed turn");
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
                self.start_releases();
                self.forget_removed_hosts();
            }
            Err(error) => {
                eprintln!("yardd: reading the set values: {error}; the last tick's are in force")
            }
        }
        Ok(())
    }

    /// Wait for every pass this dispatcher launched, the issue syncs, the
    /// hourly backup, backup push and session-log reader, to end; a backup that ends here starts its push.
    pub fn settle(&mut self) {
        for pass in self.passes.drain(..) {
            let _ = pass.join();
        }
        for (_, sync) in self.syncs.drain() {
            let _ = sync.join();
        }
        let _ = self.finish_backup();
        if let Some(push) = self.push.take() {
            let _ = push.join();
        }
        if let Some(reader) = self.role_logs.get_mut().take() {
            let _ = reader.join();
        }
    }

    /// One look for work. Returns the tickets it launched a pass for. Its
    /// steps share one load of each ticket's history.
    pub fn tick(&mut self) -> Result<Vec<TicketId>, DispatchError> {
        let shared = self.shared.clone();
        let clock = self.clock.clone();
        let _cpu = shared.work.cpu_span("dispatcher tick");
        *self.stop_targets.get_mut() = Some(HashMap::new());
        self.store.keep_histories();
        let launched = {
            let _span = shared.work.span(&*clock, "dispatcher tick");
            self.run_tick()
        };
        *self.stop_targets.get_mut() = None;
        let too_large = self.store.drop_histories();
        if too_large > 0 {
            (self.unplaced_log)(&format!(
                "yardd: dispatcher: histories that did not fit the pass limit of {} MiB and were read again: {too_large}",
                crate::memory::PASS_HISTORY_LIMIT_BYTES / (1024 * 1024)
            ));
        }
        // Histories and the tick's other temporary allocations are gone.
        // Worker-only traffic must give them back too, without waiting for
        // a large console request to happen to trim the allocator.
        crate::memory::trim_after_work();
        if let Err(error) = shared.work.save(&self.store, &*clock, self.started_at) {
            eprintln!("yardd: keeping what it was doing: {error}");
        }
        launched
    }

    fn run_tick(&mut self) -> Result<Vec<TicketId>, DispatchError> {
        // What `yard status` says of a tick that runs long: each step names
        // itself before it starts, and the drop, on any end, clears it.
        let shared = self.shared.clone();
        let clock = self.clock.clone();
        let mut progress = shared.tick.begin(clock.clone());
        progress.note_in(&shared.work, &*clock);
        self.passes.retain(|pass| !pass.is_finished());
        progress.step("taking the config in force");
        self.take_config()?;
        self.clear_access_only()?;
        progress.step("checking on a deploy of yard");
        // Until a deploy's build is kept, yardd only answers: work done now
        // would be forgotten by a store restored from before it.
        let monotonic = self.clock.monotonic();
        let chief = self.config.chief();
        if self
            .update
            .check(&self.store, &self.shared.workers, chief, monotonic)?
            .is_some()
        {
            if let Err(error) = self.store.yardd_ticked() {
                eprintln!("yardd: recording the tick: {error}");
            }
            return Ok(Vec::new());
        }
        // What a direct command appended in another build's state, or marked,
        // is folded again before this tick reads any ticket's state.
        progress.step("rebuilding ticket state");
        if let Err(error) = self.store.fill_states() {
            eprintln!("yardd: rebuilding ticket state: {error}");
        }
        progress.step("reading which rented hosts rest");
        sleeping::note_resting(&self.store, &self.config, &self.shared)?;
        progress.step("checking GitHub allowance");
        if let Err(error) = github_usage::alert(&self.store, &self.config.alerts.github) {
            eprintln!("yardd: checking GitHub allowance: {error}");
        }
        progress.step("freeing job and build slots");
        // The jobs a worker listed in that time are handled now.
        self.shared.workers.close_deferred();
        // The job slots given in the last tick no longer explain a refusal.
        for host in self
            .config
            .hosts
            .keys()
            .map(String::as_str)
            .chain([crate::store::REVIEW_WORKER])
        {
            self.shared.slots(host).begin_tick();
            // A hold past its deadline or whose command is gone is freed
            // here, so a restart's holds go at the first tick (t-848).
            self.shared.slots(host).sweep_holds();
        }
        // A check that ended gives its build slot back though no pass of its
        // ticket reads it yet (t-2753).
        if let Err(error) = self.lanes.free_ended_checks(&self.shared) {
            eprintln!("yardd: freeing the slots of ended checks: {error}");
        }
        // A build directory set aside at a deadline goes once its survivors
        // have (D-848-1).
        for dir in crate::ports::job_runner::slots::sweep_set_aside(&self.config.worktrees) {
            eprintln!(
                "yardd: removed the set-aside build directory {}",
                dir.display()
            );
        }
        // A directory over its repo's cap goes though no build takes its
        // slot again (t-3246).
        crate::service::slot::sweep_caches(&self.config, &self.shared);
        progress.step("sampling yardd's own memory and CPU");
        self.sample_own();
        progress.step("starting the hourly backup");
        let now = self.clock.now();
        let backup = self.backup(now);
        progress.step("firing what is due by time");
        if let Err(error) = self.store.fire_due() {
            eprintln!("yardd: firing timed commitments: {error}");
        }
        if let Err(error) = self.counts.tick(&self.store, now) {
            eprintln!("yardd: checking count commitments: {error}");
        }
        let hosts: Vec<String> = self.config.hosts.keys().cloned().collect();
        if let Err(error) = self.store.settle_untils(&hosts) {
            eprintln!("yardd: settling the stops' --until triggers: {error}");
        }
        if let Err(error) = self.store.settle_merge_holds(&hosts) {
            eprintln!("yardd: settling the merge holds' --until triggers: {error}");
        }
        if let Err(error) = self.store.sweep_uploads() {
            eprintln!("yardd: dropping uploads left an hour: {error}");
        }
        if let Err(error) = self.store.close_token_caps() {
            eprintln!("yardd: closing token-cap cards of past days: {error}");
        }
        self.store.set_runner_up(true); // Activations use yardd's local runner, not a lane worker.
        progress.step("removing old check worktrees");
        self.sweep_check_worktrees();
        progress.step("closing tickets whose repo left the config");
        self.close_without_repos();
        progress.step("marking tickets for their hosts");
        self.mark_asked();
        progress.step("reading the wait conditions");
        if let Err(error) = self.release_idle_holders() {
            eprintln!("yardd: releasing idle condition holders: {error}");
        }
        if let Err(error) = self.end_harness_waits() {
            eprintln!("yardd: reading the harness waits: {error}");
        }
        if let Err(error) = self.end_fit_parks() {
            eprintln!("yardd: reading the host_fit parks: {error}");
        }
        progress.step("reading main's CI");
        self.read_main();
        progress.step("reading the release runs");
        self.read_releases();
        progress.step("reading the pull requests made by hand");
        self.read_hand_prs();
        progress.step("reading the quarantined tests");
        self.read_quarantine();
        progress.step("starting the issue polls");
        self.sync_issues();
        progress.step("asking for triage");
        self.ask_triage();
        progress.step("grouping failures");
        self.group_failures();
        progress.step("reading the hosts");
        self.read_hosts();
        placement_pressure::fault_holds(&self.store, &self.config)?;
        progress.step("reading which repos each host serves");
        self.read_serving();
        progress.step("reading the tickets' pull requests");
        self.refresh_ticket_prs();
        progress.step("watching for stalled tickets");
        self.watch();
        progress.step("sending the alerts that are due");
        // Idle alerts wait for the claim attempt below.
        // A harness wait on a host whose worker is not connected cannot be
        // told from a gap: that host's own wait alerts (D-164-2). A
        // `serves_none` sent its one alert when it opened (D-820-1).
        let unread = |name: &str| {
            crate::store::serves_none_host(name).is_some()
                || crate::store::harness_host(name).is_some_and(|host| {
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
        progress.step("pruning stale live roots");
        if let Err(error) = self.store.prune_live_roots() {
            eprintln!("yardd: pruning stale live roots: {error}");
        }
        progress.step("deleting old records");
        self.delete_old_saves(now);
        self.delete_old_outputs(now);
        progress.step("keeping the session logs");
        self.keep_session_log();
        progress.step("deleting old spans");
        self.delete_old_spans(now);
        progress.step("stopping jobs again whose stop failed");
        self.stop_again();
        progress.step("reading this host's disk and memory");
        self.read_local_gauges();
        if let Err(error) = self.store.yardd_ticked() {
            eprintln!("yardd: recording the tick: {error}");
        }
        progress.step("clearing build directories");
        self.clear_builds(now);
        progress.step("reading the quota feed");
        let since = self.clock.monotonic();
        self.quota_feed.turn(&self.store, &self.config.quota, since);
        progress.step("making room for a red main's fix");
        // A red main's fix goes first (ci-throughput.md, section 6): an
        // eviction that is over ends before a new one is chosen, and the
        // lane an eviction frees goes to the fix in this tick's launch.
        if let Err(error) = self.end_evictions() {
            eprintln!("yardd: ending the evicted parks: {error}");
        }
        if let Err(error) = self.evict_for_fixes() {
            eprintln!("yardd: evicting for a red main's fix: {error}");
        }
        let launched = self.launch(&progress);
        progress.step("reading the free lanes");
        // After the launch: a lane a merge freed and this launch refilled
        // is full here, so it never starts the idle clock (t-1235).
        if let Err(error) = self.note_lanes(self.clock.now()) {
            eprintln!("yardd: reading the free lanes: {error}");
        }
        progress.step("reading the hosts' limits");
        self.read_guards();
        progress.step("watching for idle lanes");
        // Only after placement has tried to claim the free lanes.
        if let Err(error) = self.note_idle_tick(self.clock.now()) {
            eprintln!("yardd: idle claim-attempt reading: {error}");
        }
        if let Err(error) = self.watch_idle() {
            eprintln!("yardd: idle watch: {error}");
        }
        self.activate(&progress);
        progress.step("finishing the edits of posts");
        self.finish_edits();
        backup?;
        Ok(launched?)
    }
}

/// The restart suite's hold (t-934): when `YARD_TEST_HOLD_FIRST_TICK` names a
/// path, write it and wait here, before the first tick, until the suite
/// kills yardd, so a kill lands before the first tick by the suite's signal
/// and not by timing. Never set outside tests/restarts.rs.
fn hold_first_tick() {
    let Some(mark) = std::env::var_os("YARD_TEST_HOLD_FIRST_TICK") else {
        return;
    };
    let _ = std::fs::write(mark, "");
    loop {
        std::thread::sleep(Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests;

/// How [`Dispatcher::run`] waits out one step of a pause: on the wake
/// signal while none is raised, so a raise ends the step at once, and by
/// sleeping once one is (the floor's remainder).
fn wait_step(shared: &Shared) -> impl FnMut(Duration, bool) + '_ {
    move |step, early| match early {
        true => shared.wake.wait(step),
        false => std::thread::sleep(step),
    }
}
