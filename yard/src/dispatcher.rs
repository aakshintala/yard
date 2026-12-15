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

mod admits;
mod fit;
mod hosts;
mod launch;
mod main_fix;
mod main_read;
mod moves;
mod passes;
mod upkeep;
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
    Fit, JobCaps, apply_caps, apply_review_job_cap, caps, connected, in_flight, job_caps,
    mark_bars, only_marked, only_marked_hosts, pinned, place_ready, placement, running_jobs,
    serves,
};
use hosts::{PIPELINE, Tiers, pipeline_rank, repo_lanes, resume_harness_wait};
pub use main_fix::{Filed, GREEN_LOOKBACK, MainRun, read_main_run};
pub use passes::{Medians, brake, note_stop, park_here, park_stopped, pass};
pub(crate) use passes::{admitted_row, write_wait};
use passes::{cut_name, stands_down, stop_jobs, sweep_conflict};
#[cfg(test)]
use passes::{median, no_model_notice};

/// A day, in ms.
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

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

#[cfg(test)]
mod tests;
