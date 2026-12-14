//! The per-host build cap: builds and checks take a slot, and one that finds
//! every slot taken is queued: the pass ends as a wait and asks again on its
//! next pass. A slot is also held back by the repo's own ceiling on builds,
//! by the host's guards, and by the memory and disk a build needs
//! (`docs/design/repos.md`, section 5). The spend brake is checked here too, before each job starts,
//! and so is a stop of the ticket, under the fence the owner's Stop takes
//! ([`Starts`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::dispatcher::{Medians, brake, stopped};
use crate::gauges::{Gauges, Limit, START_SPACING};
use crate::ports::clock::{Clock, SystemClock};
use crate::ports::job_runner::{
    JobHandle, JobKind, JobResult, JobRunner, JobSpec, JobState, LaneToken, Pick,
};
use crate::ports::{HeldBy, PortError};
use crate::service::actor;
use crate::store::{Held, NOT_STARTED, Reason, Store, StoreError, Waiting};
use crate::types::TicketId;

/// The kinds that take a build slot: a check, which is a build (repos.md
/// section 3). A slot is a build, not a session: a build or fix job takes
/// one for each build it runs through `yard slot run`, not for its session,
/// and a diagnose, review or verify job takes none.
pub fn takes_a_slot(kind: JobKind) -> bool {
    matches!(kind, JobKind::Check)
}

/// The kinds that run a model session for a ticket, and so take a job slot
/// (worker.md section 6a). A check runs no model; a role's activation is
/// not a ticket's job and runs under its own limits, as do the helper jobs
/// it starts, which count against its role's day; the console's summary
/// is outside the cap too (D-340-1): the owner waits for it, it is short,
/// and its own daily cap bounds what it spends.
pub fn takes_a_job(kind: JobKind) -> bool {
    !matches!(
        kind,
        JobKind::Check | JobKind::Activation | JobKind::Helper | JobKind::Summarise
    )
}

/// Where `ticket` stands for a job slot and what it asks, given every open
/// ticket's effective priority. `None` when the ticket is not open, so it
/// is no longer waiting for anything.
pub fn job_ask_in(
    store: &Store,
    ticket: TicketId,
    effective: &BTreeMap<TicketId, crate::store::Effective>,
) -> Result<Option<(JobAsk, Rank)>, StoreError> {
    let Some(effective) = effective.get(&ticket).copied() else {
        return Ok(None);
    };
    let row = store.ticket(ticket)?;
    let unclaimed = !store.is_claimed(ticket)?;
    let claimed_at = store.claimed_at(ticket)?.filter(|_| !unclaimed);
    let rank = Rank {
        level: effective.level,
        not_fix: effective.fixes_main_at.is_none(),
        fixes_main_at: effective.fixes_main_at,
        urgent_at: effective.urgent_at,
        unclaimed,
        claimed_at,
        ticket,
    };
    let ask = JobAsk {
        ticket: Some(ticket),
        repo: row.repo,
        fix: effective.fixes_main_at.is_some(),
    };
    Ok(Some((ask, rank)))
}

/// What the model job of `ticket` asks of its host's job slots, as at its
/// start: whether it is a red main's fix included. Recovery reserves with
/// this, so a fix that ran over a role's cap before a restart still holds
/// its repo's exemption after it.
pub fn job_ask_of(store: &Store, ticket: TicketId) -> Result<JobAsk, StoreError> {
    let effective = store.effective_priorities()?;
    Ok(match job_ask_in(store, ticket, &effective)? {
        Some((ask, _)) => ask,
        None => JobAsk {
            ticket: Some(ticket),
            repo: store.ticket(ticket)?.repo,
            fix: false,
        },
    })
}

/// Where a waiting job stands for a free job slot (worker.md section 6a):
/// order.md section 3 as far as its second key (effective priority; among
/// urgent tickets a red main's fix first, then the time `urgent` was set),
/// then the earliest claim. The smaller goes first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Rank {
    pub level: crate::types::Priority,
    /// `false` for the fix of a red main, which goes first.
    pub not_fix: bool,
    pub fixes_main_at: Option<crate::types::Timestamp>,
    pub urgent_at: Option<crate::types::Timestamp>,
    /// The ticket holds no live claim yet (its pass is about to take one):
    /// it goes after every claimed ticket of its level, as the newest claim
    /// would.
    pub unclaimed: bool,
    pub claimed_at: Option<crate::types::Timestamp>,
    pub ticket: TicketId,
}

/// What a model job asks of its host's job slots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobAsk {
    pub ticket: Option<TicketId>,
    pub repo: String,
    /// The ticket is its repo's `fixes_main` and the main is red: one such
    /// job per repo may run over the cap a role set, under the host's
    /// ceiling.
    pub fix: bool,
}

impl Rank {
    /// The first key on which `self`, ranked ahead, goes before `behind`
    /// (`docs/design/worker.md`, section 6b).
    pub fn ahead_on(&self, behind: &Rank) -> &'static str {
        if self.level != behind.level {
            "priority"
        } else if (self.not_fix, self.fixes_main_at) != (behind.not_fix, behind.fixes_main_at) {
            "main_fix"
        } else if self.urgent_at != behind.urgent_at {
            "urgent_time"
        } else if (self.unclaimed, self.claimed_at) != (behind.unclaimed, behind.claimed_at) {
            "claimed_earlier"
        } else {
            "id"
        }
    }
}

/// A job slot was not free: the slots in use and the cap, and the ticket a
/// free slot is kept for, with the key it is ahead on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobsFull {
    pub in_use: usize,
    pub cap: Option<u32>,
    pub ahead: Option<(TicketId, &'static str)>,
}

/// What one build needs of its host before it starts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Need {
    /// The ticket it is for; `None` for a job reserved after a restart.
    pub ticket: Option<TicketId>,
    pub repo: String,
    /// The repo's most builds at once on this host; `None` for no ceiling.
    pub builds: Option<u32>,
    /// Available memory it needs, in MB: the repo's `build_mem_gb`.
    pub mem_mb: u64,
    /// Free space it needs on the lanes disk, in GB: the repo's
    /// `build_free_gb`.
    pub disk_gb: u64,
    /// For a `yard slot run`: the longest its guard lets the command run,
    /// and so the longest its hold can last without the guard freeing it.
    /// `None` for a check.
    pub hold_secs: Option<u64>,
    /// For a `yard slot run`: how long the hold waits for its guard to claim
    /// it before it is given back. `None` for a check.
    pub claim_within: Option<Duration>,
    /// The ticket is its repo's `fixes_main` and main is red: it takes the
    /// next free slot ahead of every build without the mark that waits on
    /// the host (order.md, Amendment 2026-12-12).
    pub fix: bool,
    /// A merge check (the repo's `merge_check`): it takes the next free slot
    /// ahead of every build and check waiting, since it is short and its
    /// result ends a ticket (worker.md section 6, DECISION-mergerecheck-1).
    pub first: bool,
}

impl Need {
    /// What a build of `repo` for `ticket` needs, from the repo's config.
    pub fn of(config: &crate::config::Config, repo: &str, ticket: TicketId) -> Need {
        let settings = config.repos.get(repo);
        Need {
            ticket: Some(ticket),
            repo: repo.to_string(),
            builds: settings.and_then(|repo| repo.builds),
            mem_mb: settings.map_or(0, |repo| repo.build_mem_gb.saturating_mul(1000)),
            disk_gb: settings.map_or(0, |repo| repo.build_free_gb),
            hold_secs: None,
            claim_within: None,
            fix: false,
            first: false,
        }
    }

    /// [`Need::of`], marked as a red main's fix when `ticket` is one now.
    pub fn of_ticket(
        config: &crate::config::Config,
        store: &Store,
        repo: &str,
        ticket: TicketId,
    ) -> Need {
        Need {
            fix: fixes_red_main(store, ticket),
            ..Need::of(config, repo, ticket)
        }
    }
}

/// Whether `ticket` carries the `fixes_main` mark while its repo's main is
/// red, as the job slots read it ([`job_ask_in`]). A failed read is no fix:
/// the build then waits in the plain order.
pub fn fixes_red_main(store: &Store, ticket: TicketId) -> bool {
    // The repo's own main must be red: the release-aware priority flag of
    // `effective_priorities` also holds on a green main with a held release.
    let Ok(ticket) = store.ticket(ticket) else {
        return false;
    };
    ticket.fixes_main
        && ticket.state == crate::store::TicketState::Open
        && store
            .red_mains()
            .is_ok_and(|red| red.contains(&ticket.repo))
}

/// How long a `yard slot run`'s hold may go on after its command's timeout
/// before a restart of yardd drops it as the guard's lost.
pub const HOLD_GRACE: Duration = Duration::from_secs(600);

/// How long a slot taken for `yard slot run` waits for its guard to claim
/// it, before it is given back: the caller died between the answer and the
/// guard's start.
pub const CLAIM_WITHIN: Duration = Duration::from_secs(60);

/// What a refused first claim says when the host is past its CPU ceiling:
/// the slot stays held, and the guard asks again.
pub const CPU_HELD: &str = "the host is past its CPU ceiling";

/// Where a host's slot holds are kept for a restart (repos.md section 3).
pub trait HoldLedger: Send + Sync {
    /// A slot is being taken: it is taken only if the hold is kept.
    fn kept(&self, hold: &crate::store::SlotHold) -> Result<(), String>;
    /// The guard of a slot, running as `pid`, claims it: it is claimed only
    /// if that is kept.
    fn claimed(&self, key: &str, pid: Option<u32>) -> Result<(), String>;
    /// A slot was freed.
    fn dropped(&self, key: &str);
    /// The holds kept for `host`, as last written; none when they cannot be
    /// read.
    fn holds(&self, _host: &str) -> Vec<crate::store::SlotHold> {
        Vec::new()
    }
    /// The build that took the slot under `key` waited `waited_ms` for it
    /// (repos.md section 6).
    fn waited(&self, _key: &str, _waited_ms: i64) {}
    /// The hold of `key` now ends at `until_ms`: its guard still runs.
    fn extended(&self, _key: &str, _until_ms: i64) {}
    /// Whether yardd runs `host`, so its processes can be asked after.
    fn runs_here(&self, _host: &str) -> bool {
        false
    }
}

/// How often a waiting build reads the kept holds for one past its end whose
/// guard is gone.
const ENDS_EVERY: Duration = Duration::from_secs(5);

/// Why a build may not start now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeldBack {
    /// Every slot of the host is taken.
    Full,
    /// The repo has its most builds on the host.
    RepoFull { repo: String, builds: u32 },
    /// The host is past a guard: a wait condition.
    Guard { limit: Limit, why: String },
    /// The host has not yet sent a first reading of its disks and memory.
    Unread,
    /// The repo's build cache is being cleared on the host.
    Clearing { repo: String },
    /// The hold could not be kept, so the slot is not given: a build whose
    /// hold a restart cannot find would share its directory with another.
    Unkept { why: String },
    /// Available memory, less what running builds were promised, is short
    /// of the build's need plus the floor.
    Memory { have_mb: u64, need_mb: u64 },
    /// Free space on the lanes disk, less what running builds were
    /// promised, is short of the build's need plus the disk's floor.
    Disk { have_gb: u64, need_gb: u64 },
    /// A red main's fix that fits the host waits for a slot, and takes it
    /// first (order.md, Amendment 2026-12-12).
    MainFix { ticket: Option<TicketId> },
    /// The host's CPU guard is set and a build started there less than
    /// [`START_SPACING`] ago: the next waits, so the reading it is admitted
    /// on holds the last start's load (repos.md, Amendment 2026-12-12).
    Spacing { left_secs: u64 },
}

impl HeldBack {
    /// The fixed word for what held the build, stored as a wait's cause:
    /// a change of figures alone keeps the word.
    pub fn cause(&self) -> &'static str {
        match self {
            HeldBack::Full => "full",
            HeldBack::RepoFull { .. } => "repo_full",
            HeldBack::Guard {
                limit: Limit::Disk, ..
            } => "guard_disk",
            HeldBack::Guard {
                limit: Limit::Memory,
                ..
            } => "guard_memory",
            HeldBack::Guard {
                limit: Limit::Cpu, ..
            } => "guard_cpu",
            HeldBack::Unread => "unread",
            HeldBack::Clearing { .. } => "clearing",
            HeldBack::Unkept { .. } => "unkept",
            HeldBack::Memory { .. } => "memory",
            HeldBack::Disk { .. } => "disk",
            HeldBack::MainFix { .. } => "main_fix",
            HeldBack::Spacing { .. } => "spacing",
        }
    }
}

impl std::fmt::Display for HeldBack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HeldBack::Full => write!(f, "all build slots are taken"),
            HeldBack::RepoFull { repo, builds } => {
                write!(f, "{repo} has its {builds} builds on this host")
            }
            HeldBack::Guard { limit, why } => {
                write!(f, "the host is past its {} floor: {why}", limit.name())
            }
            HeldBack::Unread => write!(f, "the host has sent no reading of its disks and memory"),
            HeldBack::Clearing { repo } => {
                write!(f, "{repo}'s build cache is being cleared on this host")
            }
            HeldBack::Unkept { why } => write!(f, "the slot's hold could not be kept: {why}"),
            HeldBack::MainFix {
                ticket: Some(ticket),
            } => {
                write!(
                    f,
                    "a free slot goes first to {ticket}, the fix for red main"
                )
            }
            HeldBack::MainFix { ticket: None } => {
                write!(f, "a free slot goes first to the fix for red main")
            }
            HeldBack::Memory { have_mb, need_mb } => write!(
                f,
                "{have_mb} MB of memory is free to promise, under the {need_mb} MB the build and the floor need"
            ),
            HeldBack::Disk { have_gb, need_gb } => write!(
                f,
                "{have_gb} GB of the lanes disk is free to promise, under the {need_gb} GB the build and the floor need"
            ),
            HeldBack::Spacing { left_secs } => write!(
                f,
                "a build started on this host less than {} seconds ago; the next may start in {left_secs} s",
                START_SPACING.as_secs()
            ),
        }
    }
}

/// The build slots of one host, shared by every pass `yardd` runs there.
pub struct BuildSlots {
    cap: AtomicU32,
    taken: Mutex<Taken>,
    changed: Condvar,
    /// The host's name and where its holds are kept, once set.
    ledger: std::sync::OnceLock<(String, Arc<dyn HoldLedger>)>,
}

/// How long a take's first wait is kept for its retry.
const WAIT_KEPT: Duration = Duration::from_secs(24 * 3600);

#[derive(Default)]
struct Taken {
    /// The keys of the builds holding a slot, each with what it was
    /// promised.
    keys: HashMap<String, Need>,
    /// The number of the slot each key in `keys` holds, from 1: the lowest
    /// no other key holds (repos.md section 3).
    numbers: HashMap<String, u32>,
    /// The slots taken for a `yard slot run` whose guard has not yet claimed
    /// them, each with when it is given back if none does. Kept with the hold
    /// (`claim_by_ms`), so a restart restores it with the same end.
    unclaimed: HashMap<String, Instant>,
    /// When the kept holds were last read for one past its end whose guard
    /// is gone ([`BuildSlots::reap_ended`]).
    ends_read: Option<Instant>,
    /// The repos whose build cache is being cleared, each with how many
    /// clears: no build of one takes a slot meanwhile.
    clearing: HashMap<String, usize>,
    /// The keys of the model jobs holding a job slot (worker.md section 6a).
    jobs: HashMap<String, JobAsk>,
    /// The job cap in effect; `None` is no cap.
    job_cap: Option<u32>,
    /// The host's own ceiling on jobs, which a red main's fix may run up
    /// to; `None` is none.
    job_ceiling: Option<u32>,
    /// The tickets that wait for a job slot: ones whose job asked and found
    /// none, from that pass until the ticket gets a slot or a pass ends
    /// without its asking again (it parked, was held, lost its lane or
    /// closed). No clock ends it: a `wait_secs` of 0 asks again at once. A
    /// free slot goes to the best of them that may take it, so it is kept for
    /// a waiter whose pass comes back after its wait. In memory only: after a
    /// restart it is empty and slots go in the order tickets ask (D-340-2).
    job_waiters: HashMap<TicketId, Waiter>,
    /// The jobs that took a job slot since the tick began, each with the rank
    /// it took it by: a job refused after a slot went to a ticket ranked
    /// above it is told which (worker.md section 6b), though no waiter is
    /// left to name. In memory only; [`BuildSlots::begin_tick`] clears it.
    granted: Vec<(String, Rank)>,
    /// The keys whose launch may have reached the worker though the call
    /// failed (its connection dropped under it). Each keeps its job slot
    /// until the host's next registration lists it or does not.
    ambiguous: BTreeSet<String>,
    handles: HashMap<JobHandle, String>,
    /// How many starts are waiting for a slot.
    queued: usize,
    /// The takes waiting for a slot that are a red main's fix, by key, each
    /// with its need: while one of them fits, no other take is given a slot.
    fixes: HashMap<String, Need>,
    /// Every take waiting for a slot, by key, with its need: read again
    /// when a slot is free, to see which are a red main's fix as of then.
    waiting: HashMap<String, Need>,
    /// When each key's take first began to wait for a slot, kept across the
    /// takes that ran out of their bound, until the key gets its slot: the
    /// wait recorded for a build is all of it (repos.md section 6). In memory
    /// only; one older than [`WAIT_KEPT`] is a key that never came back.
    wait_began: HashMap<String, Instant>,
    /// How many reads of who is a fix have begun, and the newest of them
    /// whose result was applied: a read that began before an applied one is
    /// stale and is dropped (t-686).
    reads_begun: u64,
    reads_applied: u64,
    /// How many of `queued` are merge checks ([`Need::first`]): a free slot
    /// is kept for each of them before any other build takes one.
    first_queued: usize,
    /// What the host last read of its disks and memory; `None` before its
    /// first reading, and then nothing is guarded.
    gauges: Option<Gauges>,
    /// Bytes cleared since `gauges` were read, short of the next whole GB
    /// [`BuildSlots::freed`] has not yet counted in them.
    freed_bytes: u64,
    /// A worker registered and has sent no reading since: nothing starts
    /// and no ticket is placed on the host until its first one arrives.
    unread: bool,
    /// The limits the host was found past while work waited on them, each
    /// with the tickets placed on the host it held. An entry, even an empty
    /// one, opens the limit's wait condition.
    guarded: BTreeMap<Limit, BTreeSet<TicketId>>,
    /// When the last build started here, in nanoseconds on `clock`'s
    /// monotonic time (before its zero for a start a restart remembers):
    /// on a host that reads its CPU pressure the next waits
    /// [`START_SPACING`] after it. A check starts as it takes its slot; a
    /// `yard slot run` when its guard claims the slot.
    last_start: Option<i128>,
    /// The clock the start spacing is read on; the system's when none is
    /// set. A test sets a fake one.
    clock: Option<Arc<dyn Clock>>,
}

/// A ticket waiting for a job slot.
struct Waiter {
    rank: Rank,
    ask: JobAsk,
    /// Its job was refused in the pass now running, or just ended. A pass
    /// that ends with this clear did not ask again, so the ticket waits no
    /// longer.
    asked: bool,
}

impl Taken {
    /// Now on the spacing clock's monotonic time.
    fn monotonic(&self) -> Duration {
        match &self.clock {
            Some(clock) => clock.monotonic(),
            None => SystemClock.monotonic(),
        }
    }

    /// How long until a build may start after the last, on a host that
    /// reads its CPU pressure; `None` when it may start now. A slot taken
    /// for a `yard slot run` whose guard has not claimed it is a start
    /// that has not happened yet: nothing starts beside it until it does,
    /// or it is given back.
    fn spacing_left(&self, gauges: &Gauges) -> Option<Duration> {
        if !gauges.spaces_starts() {
            return None;
        }
        if !self.unclaimed.is_empty() {
            return Some(START_SPACING);
        }
        let since = self.monotonic().as_nanos() as i128 - self.last_start?;
        let left = START_SPACING.as_nanos() as i128 - since;
        u64::try_from(left)
            .ok()
            .filter(|left| *left > 0)
            .map(Duration::from_nanos)
    }

    /// A build started now.
    fn started(&mut self) {
        self.last_start = Some(self.monotonic().as_nanos() as i128);
    }

    /// Give back every slot whose claim is overdue; the keys given back.
    fn reap(&mut self) -> Vec<String> {
        let now = Instant::now();
        let overdue: Vec<String> = self
            .unclaimed
            .iter()
            .filter(|(_, by)| **by <= now)
            .map(|(key, _)| key.clone())
            .collect();
        for key in &overdue {
            self.give_back(key);
        }
        overdue
    }

    /// Give back the slot `key` holds.
    fn give_back(&mut self, key: &str) {
        self.unclaimed.remove(key);
        self.keys.remove(key);
        self.numbers.remove(key);
        self.handles.retain(|_, held| held != key);
    }

    /// The lowest slot number, from 1, that no key holds.
    fn lowest_free(&self) -> u32 {
        (1..)
            .find(|number| !self.numbers.values().any(|held| held == number))
            .unwrap_or(1)
    }

    /// Whether a job asking `ask` fits the job slots now, waiters aside:
    /// under the cap, or, for a red main's fix with no other of its repo
    /// holding a slot, under the host's ceiling.
    fn job_room(&self, ask: &JobAsk) -> bool {
        let used = self.jobs.len();
        if self.job_cap.is_none_or(|cap| used < cap as usize) {
            return true;
        }
        ask.fix
            && self
                .job_ceiling
                .is_none_or(|ceiling| used < ceiling as usize)
            && !self
                .jobs
                .values()
                .any(|held| held.fix && held.repo == ask.repo)
    }

    /// Why a build needing `need` may not start now, or `None` when it may.
    /// Read, tested and, by the caller, promised under one lock, so two
    /// builds cannot both pass on one reading.
    /// What holds a build asking `need` now: [`Taken::fits`], and for a
    /// build that is not a red main's fix, a waiting fix that would fit.
    fn held(&self, cap: u32, need: &Need) -> Option<HeldBack> {
        if let Some(why) = self.fits(cap, need) {
            return Some(why);
        }
        if need.fix {
            return None;
        }
        self.fixes
            .values()
            .find(|fix| self.fits(cap, fix).is_none())
            .map(|fix| HeldBack::MainFix { ticket: fix.ticket })
    }

    /// What holds a build asking `need` on the host alone, waiters aside.
    fn fits(&self, cap: u32, need: &Need) -> Option<HeldBack> {
        // A merge check's reserved slot is kept from every build but the
        // checks and a red main's fix, which goes ahead of them too.
        let kept = if need.first || need.fix {
            0
        } else {
            self.first_queued
        };
        if self.keys.len() + kept >= cap as usize {
            return Some(HeldBack::Full);
        }
        if self.clearing.contains_key(&need.repo) {
            return Some(HeldBack::Clearing {
                repo: need.repo.clone(),
            });
        }
        if let Some(builds) = need.builds {
            let running = self
                .keys
                .values()
                .filter(|held| held.repo == need.repo)
                .count();
            if running >= builds as usize {
                return Some(HeldBack::RepoFull {
                    repo: need.repo.clone(),
                    builds,
                });
            }
        }
        if self.unread {
            return Some(HeldBack::Unread);
        }
        let gauges = self.gauges.as_ref()?;
        for limit in Limit::ALL {
            if let Some(why) = gauges.passed(limit) {
                return Some(HeldBack::Guard { limit, why });
            }
        }
        if let Some(left) = self.spacing_left(gauges) {
            return Some(HeldBack::Spacing {
                left_secs: left.as_secs_f64().ceil() as u64,
            });
        }
        // debt: a running build's promise counts whole, as if it used none of
        // it yet, since yardd does not read a build's own memory. Upgrade when
        // S6 records each build's memory: subtract what it uses now.
        if need.mem_mb > 0
            && let Some(memory) = gauges.memory
        {
            let promised: u64 = self.keys.values().map(|held| held.mem_mb).sum();
            let have_mb = memory.avail_mb.saturating_sub(promised);
            let need_mb = need.mem_mb + gauges.floor_mb();
            if have_mb < need_mb {
                return Some(HeldBack::Memory { have_mb, need_mb });
            }
        }
        // debt: every build is promised its disk, since builds run in lane
        // worktrees, not slot directories. Upgrade with S3: promise it only to
        // a build whose slot directory is empty or was just removed.
        if need.disk_gb > 0
            && let Some(disk) = gauges.lanes_disk()
        {
            let promised: u64 = self.keys.values().map(|held| held.disk_gb).sum();
            let have_gb = disk.free_gb.saturating_sub(promised);
            let need_gb = need.disk_gb + disk.min_free_gb;
            if have_gb < need_gb {
                return Some(HeldBack::Disk { have_gb, need_gb });
            }
        }
        None
    }
}

impl BuildSlots {
    pub fn new(cap: u32) -> BuildSlots {
        BuildSlots {
            cap: AtomicU32::new(cap),
            taken: Mutex::new(Taken::default()),
            changed: Condvar::new(),
            ledger: std::sync::OnceLock::new(),
        }
    }

    /// Read the start spacing on `clock` from now on: a test's fake clock.
    pub fn set_clock(&self, clock: Arc<dyn Clock>) {
        self.lock().clock = Some(clock);
    }

    /// Keep this host's holds in `ledger`, so a restart finds them again.
    pub fn keep_in(&self, host: &str, ledger: Arc<dyn HoldLedger>) {
        let _ = self.ledger.set((host.to_string(), ledger));
    }

    fn keep(&self, key: &str, number: u32, need: &Need) -> Result<(), String> {
        if let Some((host, ledger)) = self.ledger.get() {
            let now = crate::ports::job_runner::remote::now_ms();
            let after = |span: Duration| now + i64::try_from(span.as_millis()).unwrap_or(i64::MAX);
            return ledger.kept(&crate::store::SlotHold {
                key: key.to_string(),
                host: host.clone(),
                ticket: need.ticket.map(|ticket| ticket.0),
                repo: need.repo.clone(),
                slot: number,
                builds: need.builds,
                mem_mb: need.mem_mb,
                disk_gb: need.disk_gb,
                until_ms: need
                    .hold_secs
                    .map(|secs| after(Duration::from_secs(secs) + HOLD_GRACE)),
                claim_by_ms: need.claim_within.map(after),
                guard_pid: None,
            });
        }
        Ok(())
    }

    /// The build under `key` waited `waited` for the slot it was given.
    fn waited(&self, key: &str, waited: Duration) {
        if let Some((_, ledger)) = self.ledger.get() {
            ledger.waited(key, i64::try_from(waited.as_millis()).unwrap_or(i64::MAX));
        }
    }

    fn forget(&self, key: &str) {
        if let Some((_, ledger)) = self.ledger.get() {
            ledger.dropped(key);
        }
    }

    /// Give back every claimed slot whose hold is past its end and whose
    /// guard and command's group are gone, as yardd's start does
    /// ([`super::reserve_unfinished`]): a guard killed outright never frees
    /// its slot. A hold whose guard still runs is extended. A hold on a host
    /// yardd does not run is left alone. Reads the kept
    /// holds at most every [`ENDS_EVERY`]; whether a slot was given back.
    fn reap_ended(&self, taken: &mut Taken) -> bool {
        let Some((host, ledger)) = self.ledger.get() else {
            return false;
        };
        if taken.ends_read.is_some_and(|at| at.elapsed() < ENDS_EVERY) {
            return false;
        }
        taken.ends_read = Some(Instant::now());
        let now_ms = crate::ports::job_runner::remote::now_ms();
        let here = ledger.runs_here(host);
        let mut gave = false;
        for hold in ledger.holds(host) {
            let ended = hold.until_ms.is_some_and(|until| until < now_ms);
            let claimed = hold.claim_by_ms.is_none() && !taken.unclaimed.contains_key(&hold.key);
            let run = hold.key.contains(super::slot::MARK);
            if !run || !ended || !claimed || !taken.keys.contains_key(&hold.key) {
                continue;
            }
            // A worker's guard and group cannot be asked after from here:
            // its hold is kept, as nothing says its command is gone.
            if !here {
                continue;
            }
            if super::slot::guard_alive(&hold) {
                let grace = i64::try_from(HOLD_GRACE.as_millis()).unwrap_or(i64::MAX);
                ledger.extended(&hold.key, now_ms.saturating_add(grace));
            } else {
                taken.give_back(&hold.key);
                ledger.dropped(&hold.key);
                gave = true;
            }
        }
        if gave {
            self.changed.notify_all();
        }
        gave
    }

    /// Change the cap. A job already running keeps its slot; when the cap
    /// rises, waiting jobs may start.
    pub fn set_cap(&self, cap: u32) {
        self.cap.store(cap, Ordering::Relaxed);
        self.changed.notify_all();
    }

    pub fn cap(&self) -> u32 {
        self.cap.load(Ordering::Relaxed)
    }

    /// How many slots are taken.
    pub fn in_use(&self) -> usize {
        self.lock().keys.len()
    }

    /// Set the job cap in effect and the host's ceiling on jobs (worker.md
    /// section 6a); `None` is none. A job already running keeps its slot.
    pub fn set_job_caps(&self, cap: Option<u32>, ceiling: Option<u32>) {
        let mut taken = self.lock();
        taken.job_cap = cap;
        taken.job_ceiling = ceiling;
    }

    /// How many job slots are taken.
    pub fn jobs_in_use(&self) -> usize {
        self.lock().jobs.len()
    }

    /// The tickets with a model job holding a job slot.
    pub fn job_tickets(&self) -> BTreeSet<TicketId> {
        self.lock()
            .jobs
            .values()
            .filter_map(|held| held.ticket)
            .collect()
    }

    /// The tickets waiting for a job slot: refused a slot and not yet served.
    pub fn job_waiting(&self) -> Vec<TicketId> {
        self.lock().job_waiters.keys().copied().collect()
    }

    /// A tick of the dispatcher begins: the slots given in the last no
    /// longer explain a refusal (worker.md section 6b).
    pub fn begin_tick(&self) {
        self.lock().granted.clear();
    }

    /// A pass over `ticket` ended. A ticket whose job was refused in that
    /// pass keeps its place for the retry; one whose pass ended without
    /// asking again (it parked, was held, lost its lane, closed, or went on
    /// to something that takes no job slot) does not wait any longer, so it
    /// never keeps a slot from a ticket that will ask.
    pub fn end_pass(&self, ticket: TicketId) {
        let mut taken = self.lock();
        match taken.job_waiters.get_mut(&ticket) {
            Some(waiter) if waiter.asked => waiter.asked = false,
            Some(_) => {
                taken.job_waiters.remove(&ticket);
            }
            None => {}
        }
    }

    /// `ticket`'s job asked again and is held up on something else (a build
    /// slot) before it can take a job slot: a waiting ticket keeps its place
    /// through that, as through a refusal.
    pub fn keep_job_waiter(&self, ticket: TicketId) {
        if let Some(waiter) = self.lock().job_waiters.get_mut(&ticket) {
            waiter.asked = true;
        }
    }

    /// `ticket` no longer waits for a job slot here: it is waiting for
    /// something else, or took one elsewhere.
    pub fn forget_job_waiter(&self, ticket: TicketId) {
        self.lock().job_waiters.remove(&ticket);
    }

    /// Take a job slot for `key` now, or fail at once: the pass ends as a
    /// wait and asks again on its next pass. A key that holds one keeps it.
    /// A slot that is free goes to the best-ranked waiter that may take it,
    /// so a job that finds a better one waiting fails and waits too. `now`
    /// gives each waiter's rank and ask as they stand now, or
    /// `None` for a ticket that no longer waits (parked, stopped, closed):
    /// that waiter is dropped, so a stale rank keeps no slot from a ticket
    /// that may take it.
    pub fn take_job(
        &self,
        key: &str,
        ask: &JobAsk,
        rank: Rank,
        now: &HashMap<TicketId, Option<(JobAsk, Rank)>>,
    ) -> Result<(), JobsFull> {
        let mut taken = self.lock();
        if taken.jobs.contains_key(key) {
            taken.job_waiters.remove(&rank.ticket);
            return Ok(());
        }
        taken
            .job_waiters
            .retain(|ticket, waiter| match now.get(ticket) {
                Some(None) => false,
                Some(Some((fresh_ask, fresh_rank))) => {
                    waiter.rank = *fresh_rank;
                    waiter.ask = fresh_ask.clone();
                    true
                }
                None => true,
            });
        let ahead = taken
            .job_waiters
            .iter()
            .filter(|(ticket, waiter)| {
                **ticket != rank.ticket && waiter.rank < rank && taken.job_room(&waiter.ask)
            })
            .map(|(_, waiter)| waiter.rank)
            .min()
            .filter(|_| taken.job_cap.is_some());
        let room = taken.job_room(ask);
        if room && ahead.is_none() {
            taken.job_waiters.remove(&rank.ticket);
            taken.jobs.insert(key.to_string(), ask.clone());
            taken.granted.push((key.to_string(), rank));
            return Ok(());
        }
        // The ticket the slot is kept for, or, when the cap is full, the
        // best ranked one above this that took a slot in this tick: it went
        // to a ticket ahead as it came free, though it is taken by now.
        let ahead = match (room, ahead) {
            (true, ahead) => ahead,
            (false, _) => taken
                .granted
                .iter()
                .filter(|(held, granted)| {
                    granted.ticket != rank.ticket
                        && *granted < rank
                        && taken.jobs.contains_key(held)
                })
                .map(|(_, granted)| *granted)
                .min(),
        };
        taken.job_waiters.insert(
            rank.ticket,
            Waiter {
                rank,
                ask: ask.clone(),
                asked: true,
            },
        );
        Err(JobsFull {
            in_use: taken.jobs.len(),
            cap: taken.job_cap,
            ahead: ahead.map(|first| (first.ticket, first.ahead_on(&rank))),
        })
    }

    /// Keep the job slot `key` holds though its launch failed with the
    /// worker's connection: the launch may have reached the worker, whose
    /// supervisor may run on. [`BuildSlots::reconcile_jobs`] frees it when
    /// the host registers again without the job.
    pub fn retain_job(&self, key: &str) {
        let mut taken = self.lock();
        if taken.jobs.contains_key(key) {
            taken.ambiguous.insert(key.to_string());
        }
    }

    /// A host registered, listing the jobs it has as `listed` (key, whether
    /// still pending). A launch kept by [`BuildSlots::retain_job`] that the
    /// host lists is a job: it keeps its slot, to end as any. One it does not
    /// list never started: its slot is freed.
    pub fn reconcile_jobs(&self, listed: &[(String, bool)]) {
        let mut taken = self.lock();
        let kept = std::mem::take(&mut taken.ambiguous);
        let mut freed = false;
        for key in kept {
            match listed.iter().find(|(listed, _)| *listed == key) {
                Some((_, pending)) => {
                    if !pending {
                        taken.handles.insert(JobHandle(key.clone()), key);
                    }
                }
                None => {
                    taken.handles.retain(|_, held| *held != key);
                    freed |= taken.jobs.remove(&key).is_some();
                }
            }
        }
        if freed {
            self.changed.notify_all();
        }
    }

    /// Hold a job slot for a model job an earlier run of the service started
    /// and the store shows unfinished or its worker reports running or
    /// pending, so a restart admits no job beside it over the cap. It frees
    /// as any other: when a wait sees the job end, or it is stopped.
    pub fn reserve_job(&self, key: &str, handle: Option<&JobHandle>, ask: JobAsk) {
        let mut taken = self.lock();
        taken.jobs.entry(key.to_string()).or_insert(ask);
        if let Some(handle) = handle {
            taken.handles.insert(handle.clone(), key.to_string());
        }
    }

    /// Take the host's latest reading of its disks and memory; builds
    /// waiting on memory or disk look again.
    pub fn set_gauges(&self, gauges: Option<Gauges>) {
        let mut taken = self.lock();
        if gauges.is_some() {
            taken.unread = false;
        }
        taken.gauges = gauges;
        taken.freed_bytes = 0;
        drop(taken);
        self.changed.notify_all();
    }

    /// Count `bytes` more free on the host's lanes disk, as after a clear,
    /// on top of the latest reading, which a heartbeat that arrives meanwhile
    /// has already replaced; the next reading supersedes it. Bytes short of a
    /// whole GB are kept for the next clear. Builds waiting on the disk look
    /// again.
    pub fn freed(&self, bytes: u64) {
        let mut taken = self.lock();
        taken.freed_bytes += bytes;
        let whole = taken.freed_bytes / 1_000_000_000;
        taken.freed_bytes %= 1_000_000_000;
        if let Some(gauges) = taken.gauges.as_mut() {
            gauges.freed_gb(whole);
        }
        drop(taken);
        self.changed.notify_all();
    }

    /// A worker registered: forget the last reading, and hold work off the
    /// host until its first one arrives (D-180-1).
    pub fn await_gauges(&self) {
        let mut taken = self.lock();
        taken.gauges = None;
        taken.freed_bytes = 0;
        taken.unread = true;
        drop(taken);
        self.changed.notify_all();
    }

    /// Whether the host's worker has sent no reading since it registered.
    pub fn unread(&self) -> bool {
        self.lock().unread
    }

    pub fn gauges(&self) -> Option<Gauges> {
        self.lock().gauges.clone()
    }

    /// Why the host is past `limit` by its latest reading, if it is.
    pub fn passed(&self, limit: Limit) -> Option<String> {
        self.lock()
            .gauges
            .as_ref()
            .and_then(|gauges| gauges.passed(limit))
    }

    /// The host's latest reading and the limits it is past by it, as
    /// `yard status` and the console's System show them.
    pub fn gauges_json(&self) -> serde_json::Value {
        let gauges = self.gauges();
        let past: Vec<&str> = Limit::ALL
            .into_iter()
            .filter(|limit| {
                gauges
                    .as_ref()
                    .is_some_and(|read| read.passed(*limit).is_some())
            })
            .map(Limit::name)
            .collect();
        serde_json::json!({ "gauges": gauges, "past": past })
    }

    /// The first limit the host is past, with why.
    pub fn past_a_limit(&self) -> Option<(Limit, String)> {
        let taken = self.lock();
        let gauges = taken.gauges.as_ref()?;
        Limit::ALL
            .into_iter()
            .find_map(|limit| gauges.passed(limit).map(|why| (limit, why)))
    }

    /// Note that work waited on `limit`: `ticket`, when it is placed on
    /// this host, is held by it.
    pub fn note_guarded(&self, limit: Limit, ticket: Option<TicketId>) {
        let mut taken = self.lock();
        let held = taken.guarded.entry(limit).or_default();
        held.extend(ticket);
    }

    /// The tickets held on `limit` since it was last cleared; `None` when
    /// no work has waited on it.
    pub fn guarded(&self, limit: Limit) -> Option<BTreeSet<TicketId>> {
        self.lock().guarded.get(&limit).cloned()
    }

    /// The limit cleared: forget what waited on it.
    pub fn clear_guarded(&self, limit: Limit) {
        self.lock().guarded.remove(&limit);
    }

    /// How many starts are waiting for a slot.
    pub fn queued(&self) -> usize {
        self.lock().queued
    }

    fn lock(&self) -> MutexGuard<'_, Taken> {
        self.taken.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// [`BuildSlots::reserve_with`] promising nothing.
    pub fn reserve(&self, key: &str, handle: Option<&JobHandle>) {
        self.reserve_with(key, handle, Need::default());
    }

    /// Hold a slot for a job an earlier run of the service started and the
    /// store shows unfinished, so a restart starts nothing beside it over
    /// the cap. The slot frees as any other: when a wait sees the job end,
    /// or it is stopped. A start under the same key uses this slot. The slot
    /// keeps what the build was promised, `need`: its repo's build ceiling,
    /// memory and disk.
    pub fn reserve_with(&self, key: &str, handle: Option<&JobHandle>, need: Need) {
        self.reserve_numbered(key, handle, need, None);
    }

    /// [`BuildSlots::reserve_with`] keeping the slot's number, `slot`, when
    /// the job's start recorded one (`check.started`), so no later build is
    /// given the checkout and directory it still uses.
    pub fn reserve_numbered(
        &self,
        key: &str,
        handle: Option<&JobHandle>,
        need: Need,
        slot: Option<u32>,
    ) {
        let mut taken = self.lock();
        if !taken.keys.contains_key(key) {
            let need_kept = need.clone();
            taken.keys.insert(key.to_string(), need);
            let number = match slot {
                Some(slot) if !taken.numbers.values().any(|held| *held == slot) => slot,
                _ => taken.lowest_free(),
            };
            taken.numbers.insert(key.to_string(), number);
            // A hold restored from the store is kept already; one of a job
            // found running is not, and a failed write is logged: the job
            // runs, and its slot is held in memory.
            if let Err(error) = self.keep(key, number, &need_kept) {
                eprintln!("yardd: keeping the slot hold {key}: {error}");
            }
        }
        if let Some(handle) = handle {
            taken.handles.insert(handle.clone(), key.to_string());
        }
    }

    /// Take a slot for `key`, promising it `need`, waiting at most `bound`
    /// for one it fits. The error says what held it when the bound ran out.
    /// A key that holds a slot keeps it. A wait on a guard is noted for the
    /// guard's wait condition.
    pub fn take(&self, key: &str, bound: Duration, need: &Need) -> Result<u32, HeldBack> {
        self.take_noting(key, bound, need, &|_| {})
    }

    /// [`BuildSlots::take`], calling `noted` with what holds the build each
    /// time its cause changes while it waits, outside the slots' lock.
    pub fn take_noting(
        &self,
        key: &str,
        bound: Duration,
        need: &Need,
        noted: &dyn Fn(&HeldBack),
    ) -> Result<u32, HeldBack> {
        self.take_unless(key, bound, need, noted, &mut || false)
    }

    /// [`BuildSlots::take_noting`] that stops waiting, answering as held,
    /// once `gone` says nobody reads the answer. A slot taken in the same
    /// moment is the caller's to give back.
    pub fn take_unless(
        &self,
        key: &str,
        bound: Duration,
        need: &Need,
        noted: &dyn Fn(&HeldBack),
        gone: &mut dyn FnMut() -> bool,
    ) -> Result<u32, HeldBack> {
        self.take_refreshing(key, bound, need, noted, gone, &mut |asked| asked.fix)
    }

    /// [`BuildSlots::take_unless`], asking `fix_now` about once a second
    /// whether the ticket is still a red main's fix: a mark cleared, or main
    /// gone green, while the build waits sends it back to the plain order,
    /// and a mark set since takes it to the front (order.md, Amendment
    /// 2026-12-12). `fix_now` runs outside the slots' lock.
    pub fn take_refreshing(
        &self,
        key: &str,
        bound: Duration,
        need: &Need,
        noted: &dyn Fn(&HeldBack),
        gone: &mut dyn FnMut() -> bool,
        fix_now: &mut dyn FnMut(&Need) -> bool,
    ) -> Result<u32, HeldBack> {
        let deadline = Instant::now() + bound;
        let mut need = need.clone();
        let mut asked = Instant::now();
        let mut synced = false;
        let mut taken = self.lock();
        if let Some(number) = taken.numbers.get(key) {
            return Ok(*number);
        }
        taken.queued += 1;
        taken
            .wait_began
            .retain(|_, began| began.elapsed() < WAIT_KEPT);
        let began = *taken
            .wait_began
            .entry(key.to_string())
            .or_insert_with(Instant::now);
        taken.waiting.insert(key.to_string(), need.clone());
        if need.fix {
            taken.fixes.insert(key.to_string(), need.clone());
        }
        if need.first {
            taken.first_queued += 1;
        }
        self.changed.notify_all();
        let mut cause = None;
        let granted = loop {
            // Who is a fix is read again when a slot is free for this build
            // (and about once a second), not only as of when each began to
            // wait, so the order follows the state as the slot frees.
            let fits = taken.fits(self.cap(), &need).is_none();
            if asked.elapsed() >= Duration::from_secs(1) || (!synced && fits) {
                let others: Vec<(String, Need)> = taken
                    .waiting
                    .iter()
                    .map(|(other, waits)| (other.clone(), waits.clone()))
                    .collect();
                taken.reads_begun += 1;
                let read = taken.reads_begun;
                drop(taken);
                let mut now = Vec::new();
                for (other, waits) in others {
                    let fix = if other == key {
                        fix_now(&need)
                    } else {
                        fix_now(&waits)
                    };
                    now.push((other, fix));
                }
                taken = self.lock();
                asked = Instant::now();
                // A read begun while the slot was full is not the read at the
                // free, even if the slot freed while it was out (t-686).
                synced = fits;
                let mut changed = false;
                // A read that began before one already applied is stale.
                let stale = read < taken.reads_applied;
                taken.reads_applied = taken.reads_applied.max(read);
                for (other, fix) in now {
                    if stale {
                        break;
                    }
                    let Some(waits) = taken.waiting.get_mut(&other) else {
                        continue;
                    };
                    if other == key {
                        need.fix = fix;
                    }
                    if waits.fix == fix {
                        continue;
                    }
                    waits.fix = fix;
                    let waits = waits.clone();
                    if fix {
                        taken.fixes.insert(other, waits);
                    } else {
                        taken.fixes.remove(&other);
                    }
                    changed = true;
                }
                if changed {
                    self.changed.notify_all();
                }
                // The slot freed while that read was out: read again now.
                if !fits && taken.fits(self.cap(), &need).is_none() {
                    continue;
                }
            }
            for reaped in taken.reap() {
                self.forget(&reaped);
            }
            // Another build's read may have changed whether this one is a fix.
            if let Some(waits) = taken.waiting.get(key) {
                need.fix = waits.fix;
            }
            let why = match taken.held(self.cap(), &need) {
                Some(_) if self.reap_ended(&mut taken) => continue,
                Some(why) => why,
                None => {
                    // The slot is given only once its hold is kept, so a
                    // restart finds every slot in use.
                    let number = taken.lowest_free();
                    match self.keep(key, number, &need) {
                        Ok(()) => {
                            taken.wait_began.remove(key);
                            self.waited(key, began.elapsed());
                            break Ok(number);
                        }
                        Err(why) => HeldBack::Unkept { why },
                    }
                }
            };
            if let HeldBack::Guard { limit, .. } = &why {
                taken.guarded.entry(*limit).or_default().extend(need.ticket);
            }
            if cause != Some(why.cause()) {
                cause = Some(why.cause());
                drop(taken);
                noted(&why);
                taken = self.lock();
                continue;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || gone() {
                break Err(why);
            }
            // A wait wakes at least this often, to see a caller gone and a
            // claim overdue.
            synced = false;
            taken = self
                .changed
                .wait_timeout(taken, left.min(Duration::from_millis(250)))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        };
        taken.queued -= 1;
        taken.waiting.remove(key);
        taken.fixes.remove(key);
        if need.first {
            taken.first_queued -= 1;
        }
        if let Ok(number) = granted {
            if need.claim_within.is_none() {
                taken.started();
            }
            taken.keys.insert(key.to_string(), need.clone());
            taken.numbers.insert(key.to_string(), number);
            if let Some(within) = need.claim_within {
                taken
                    .unclaimed
                    .insert(key.to_string(), Instant::now() + within);
            }
        }
        self.changed.notify_all();
        granted
    }

    /// Give the slot `key` holds back unless its guard claims it within
    /// `within`: for a hold restored with the end it was kept with.
    pub fn lend(&self, key: &str, within: Duration) {
        self.lock()
            .unclaimed
            .insert(key.to_string(), Instant::now() + within);
    }

    /// The guard of the slot `key` holds it, running as `pid`: whether the
    /// slot is still the key's. False once it was given back; an error when
    /// the claim could not be kept, which leaves the slot unclaimed.
    pub fn claim(&self, key: &str, pid: Option<u32>) -> Result<bool, String> {
        let mut taken = self.lock();
        for reaped in taken.reap() {
            self.forget(&reaped);
        }
        if !taken.keys.contains_key(key) {
            return Ok(false);
        }
        // The first claim is the build's start: a host that went past its CPU
        // ceiling since the slot was granted starts nothing. The hold is kept
        // unclaimed, its deadline renewed, for the guard to ask again.
        if taken.unclaimed.contains_key(key)
            && let Some(why) = taken
                .gauges
                .as_ref()
                .and_then(|gauges| gauges.passed(Limit::Cpu))
        {
            // The start waits on the guard, as a build waiting for a slot
            // does: its ticket opens `host:<name>:cpu`, and the guard, which
            // goes on asking while the answer says so ([`CPU_HELD`]), claims
            // once the host is back within the ceiling.
            let ticket = taken.keys.get(key).and_then(|need| need.ticket);
            taken.guarded.entry(Limit::Cpu).or_default().extend(ticket);
            taken
                .unclaimed
                .insert(key.to_string(), Instant::now() + CLAIM_WITHIN);
            return Err(format!("{CPU_HELD}: {why}"));
        }
        // A claimed hold is written again when its guard names a new `pid`:
        // the command's group, once the command runs.
        if taken.unclaimed.contains_key(key) || pid.is_some() {
            if let Some((_, ledger)) = self.ledger.get() {
                ledger.claimed(key, pid)?;
            }
            // Each claim that is kept is the command's start (or, with the
            // group's pid, its running): the next build waits from the
            // latest, also for a hold a restart found already claimed.
            taken.unclaimed.remove(key);
            taken.started();
        }
        Ok(true)
    }

    /// A build started `ago` before now, as the store kept it across a
    /// restart: the next start waits out what remains of its 30 seconds.
    pub fn restore_start(&self, ago: Duration) {
        let mut taken = self.lock();
        let at = taken.monotonic().as_nanos() as i128 - ago.as_nanos() as i128;
        // A start the gate saw since is newer than the oldest build the store
        // still holds a slot for: a reconnect does not move the clock back.
        taken.last_start = Some(taken.last_start.map_or(at, |last| last.max(at)));
    }

    /// Whether the slot `key` holds waits for its guard to claim it.
    pub fn is_unclaimed(&self, key: &str) -> bool {
        self.lock().unclaimed.contains_key(key)
    }

    /// The number of the slot `key` holds, from 1; `None` when it holds
    /// none.
    pub fn number(&self, key: &str) -> Option<u32> {
        self.lock().numbers.get(key).copied()
    }

    /// Run `clear` while no build of `repo` holds a slot, keeping new takes
    /// of the repo out until it returns; `Err` with the count of the repo's
    /// builds when one does. The lock is not held while `clear` runs, which
    /// may wait on a worker whose replies the same lock's holders block.
    pub fn while_no_build_of<T>(&self, repo: &str, clear: impl FnOnce() -> T) -> Result<T, usize> {
        let mut taken = self.lock();
        for reaped in taken.reap() {
            self.forget(&reaped);
        }
        let builds = taken.keys.values().filter(|need| need.repo == repo).count();
        if builds > 0 {
            return Err(builds);
        }
        *taken.clearing.entry(repo.to_string()).or_default() += 1;
        drop(taken);
        let _clearing = Clearing { slots: self, repo };
        Ok(clear())
    }

    /// Each key holding a slot, with its number.
    pub fn numbers(&self) -> BTreeMap<u32, String> {
        let taken = self.lock();
        taken
            .numbers
            .iter()
            .map(|(key, number)| (*number, key.clone()))
            .collect()
    }

    /// Tie a handle to the key holding a slot, so a wait on it frees the
    /// slot. A key holding none is left as it is.
    fn bind(&self, key: &str, handle: &JobHandle) {
        let mut taken = self.lock();
        if taken.keys.contains_key(key) || taken.jobs.contains_key(key) {
            taken.ambiguous.remove(key);
            taken.handles.insert(handle.clone(), key.to_string());
        }
    }

    /// Stop the job under `key` and free its slot once the runner confirms
    /// the stop. A key holding no slot only stops.
    pub fn stop(&self, jobs: &dyn JobRunner, key: &str) -> Result<(), PortError> {
        jobs.stop(key)?;
        self.free_key(key);
        Ok(())
    }

    /// Free the build slot `key` holds and leave its job slot, for a start
    /// that failed after taking both: the job slot's own rule decides it.
    fn free_build(&self, key: &str) {
        let mut taken = self.lock();
        taken.numbers.remove(key);
        taken.unclaimed.remove(key);
        if taken.keys.remove(key).is_some() {
            self.forget(key);
            self.changed.notify_all();
        }
    }

    /// Free the build and job slots `key` holds, and any handle tied to it.
    pub fn free_key(&self, key: &str) {
        let mut taken = self.lock();
        taken.handles.retain(|_, held| held != key);
        taken.ambiguous.remove(key);
        let job = taken.jobs.remove(key).is_some();
        taken.numbers.remove(key);
        taken.unclaimed.remove(key);
        let build = taken.keys.remove(key).is_some();
        if build {
            self.forget(key);
        }
        if build || job {
            self.changed.notify_all();
        }
    }

    fn free_handle(&self, handle: &JobHandle) {
        let key = self.lock().handles.get(handle).cloned();
        if let Some(key) = key {
            self.free_key(&key);
        }
    }

    /// Block until `what` holds of the slots. For tests that need to know a
    /// start reached the queue.
    #[cfg(test)]
    fn until(&self, what: impl Fn(&Taken) -> bool) {
        let mut taken = self.lock();
        while !what(&taken) {
            taken = self
                .changed
                .wait(taken)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Block until `count` starts wait for a slot.
    #[cfg(test)]
    pub(crate) fn until_queued(&self, count: usize) {
        self.until(|taken| taken.queued == count);
    }
}

/// A repo's cache being cleared, released when dropped.
struct Clearing<'a> {
    slots: &'a BuildSlots,
    repo: &'a str,
}

impl Drop for Clearing<'_> {
    fn drop(&mut self) {
        let mut taken = self.slots.lock();
        if let Some(count) = taken.clearing.get_mut(self.repo) {
            *count -= 1;
            if *count == 0 {
                taken.clearing.remove(self.repo);
            }
        }
        self.slots.changed.notify_all();
    }
}

/// The fence between the starts of a ticket's jobs and the owner's Stop
/// (`docs/design/console-api.md`, stop-lane), one per ticket: a start holds
/// it shared from its read of the ticket's record until the runner's start
/// returns, and a Stop holds it alone across the transaction that parks the
/// ticket. So a start either reads the park and starts nothing, or its job
/// has started before the park commits, and the Stop's scan for the ticket's
/// jobs, which comes after the commit, finds and stops it.
#[derive(Default)]
pub struct Starts {
    tickets: Mutex<HashMap<TicketId, Fence>>,
    changed: Condvar,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
struct Fence {
    /// Starts between their read of the record and the runner's answer.
    starting: usize,
    /// A Stop holds the fence.
    stopping: bool,
    /// Stops waiting for those starts.
    waiting: usize,
}

/// A start's hold on its ticket's fence, released when dropped.
pub struct Starting<'a> {
    starts: &'a Starts,
    ticket: TicketId,
}

/// A Stop's hold on its ticket's fence, released when dropped.
pub struct Stopping<'a> {
    starts: &'a Starts,
    ticket: TicketId,
}

impl Starts {
    fn lock(&self) -> MutexGuard<'_, HashMap<TicketId, Fence>> {
        self.tickets.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(
        &self,
        tickets: MutexGuard<'a, HashMap<TicketId, Fence>>,
    ) -> MutexGuard<'a, HashMap<TicketId, Fence>> {
        self.changed
            .wait(tickets)
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Hold `ticket`'s fence for a start, once no Stop holds it.
    fn start(&self, ticket: TicketId) -> Starting<'_> {
        let mut tickets = self.lock();
        while tickets.get(&ticket).is_some_and(|fence| fence.stopping) {
            tickets = self.wait(tickets);
        }
        tickets.entry(ticket).or_default().starting += 1;
        Starting {
            starts: self,
            ticket,
        }
    }

    /// Hold `ticket`'s fence for a Stop, once no start of it is under way:
    /// one that read the record has had its job started.
    pub fn stop(&self, ticket: TicketId) -> Stopping<'_> {
        let mut tickets = self.lock();
        tickets.entry(ticket).or_default().waiting += 1;
        self.changed.notify_all();
        while tickets
            .get(&ticket)
            .is_some_and(|fence| fence.starting > 0 || fence.stopping)
        {
            tickets = self.wait(tickets);
        }
        let fence = tickets.entry(ticket).or_default();
        fence.waiting -= 1;
        fence.stopping = true;
        Stopping {
            starts: self,
            ticket,
        }
    }

    fn release(&self, ticket: TicketId, change: impl FnOnce(&mut Fence)) {
        let mut tickets = self.lock();
        if let Some(fence) = tickets.get_mut(&ticket) {
            change(fence);
            if *fence == Fence::default() {
                tickets.remove(&ticket);
            }
        }
        self.changed.notify_all();
    }

    /// Block until a Stop of `ticket` waits on a start of it, or `or` holds.
    /// `or` is read again on each [`Starts::wake`]. For tests that press Stop
    /// while a start is under way.
    #[cfg(test)]
    pub(crate) fn until_a_stop_waits(&self, ticket: TicketId, or: impl Fn() -> bool) {
        let mut tickets = self.lock();
        while !or() && tickets.get(&ticket).is_none_or(|fence| fence.waiting == 0) {
            tickets = self.wait(tickets);
        }
    }

    /// Whether a Stop holds `ticket`'s fence. For tests that look from inside
    /// the Stop's scan.
    #[cfg(test)]
    pub(crate) fn is_stopping(&self, ticket: TicketId) -> bool {
        self.lock().get(&ticket).is_some_and(|fence| fence.stopping)
    }

    /// Wake [`Starts::until_a_stop_waits`] to read its `or` again.
    #[cfg(test)]
    pub(crate) fn wake(&self) {
        let _tickets = self.lock();
        self.changed.notify_all();
    }
}

impl Drop for Starting<'_> {
    fn drop(&mut self) {
        self.starts
            .release(self.ticket, |fence| fence.starting -= 1);
    }
}

impl Drop for Stopping<'_> {
    fn drop(&mut self) {
        self.starts
            .release(self.ticket, |fence| fence.stopping = false);
    }
}

/// A job runner whose builds and checks never start over the cap, and that
/// starts no job for a ticket past the spend brake.
///
/// A slot is taken before the job starts and freed when a wait sees it end,
/// or when the runner confirms a stop. A start that finds every slot taken
/// waits at most `queue`, then fails with [`PortError::RateLimited`] for
/// `retry`: the conductor ends the pass as a wait and the next pass renews
/// the claim before it asks again. A start that got a slot checks the claim
/// once more before the job starts, since another holder may have taken the
/// ticket while it was queued.
///
/// Every start, of any kind, reads the ticket's record last, under its
/// ticket's fence in `starts`, and starts nothing when it shows a park or a
/// spend stop with no release after it ([`stopped`]).
pub struct Gated<'a> {
    pub jobs: &'a dyn JobRunner,
    pub slots: &'a BuildSlots,
    /// The review worker's slots, whose job cap a review, behaviour or
    /// verify job sent there counts under (worker.md section 6a); `None`
    /// where no review worker can be, and every job counts under `slots`.
    pub review_slots: Option<&'a BuildSlots>,
    pub starts: &'a Starts,
    /// Set `slots`' cap to the host's caps now, the ones `yard status`
    /// reads, before each slot is taken: a ceiling lowered, or a worker that
    /// connected, since the last tick or the pass's start holds at once.
    pub apply_caps: &'a dyn Fn() -> Result<(), StoreError>,
    /// Clear idle worktrees' build output on the host while its disk is
    /// under `clear_below_gb`, called before a build waits for its slot, so
    /// the disk guard decides on what the clears left (repos.md section 5).
    pub clear: &'a dyn Fn(),
    /// What a build of a ticket needs of the host: its repo's settings.
    pub need: &'a dyn Fn(TicketId) -> Need,
    pub store: &'a Store,
    /// The holder and lease the pass's conductor writes under.
    pub holder: &'a str,
    pub lease: Duration,
    pub queue: Duration,
    pub retry: Duration,
    /// `limits.spend_factor` as the pass began with it (D-265-1).
    pub spend_factor: u32,
}

impl Gated<'_> {
    /// Stop the ticket at a job boundary when the spend brake says so. The
    /// job the conductor recorded under `key` is ended as not started, so
    /// no unfinished job is left behind the stop.
    fn brake(&self, key: &str, spec: &JobSpec) -> Result<(), PortError> {
        match brake(
            self.store,
            spec.ticket,
            &mut Medians::new(),
            self.spend_factor,
        ) {
            Ok(false) => Ok(()),
            Ok(true) => {
                let message = format!(
                    "the spend brake stopped {} before its {} job; yard unpark lets it run",
                    spec.ticket, spec.kind
                );
                let held = Held {
                    ticket: spec.ticket,
                    holder: self.holder,
                    lease: self.lease,
                };
                self.store
                    .end_unstarted_job(held, key, &format!("{NOT_STARTED}{message}"))
                    .map_err(|error| failed(format!("ending the stopped job: {error}")))?;
                Err(failed(message))
            }
            Err(error) => Err(failed(format!("the spend brake: {error}"))),
        }
    }

    /// Fail unless the holder still has a live claim on the ticket.
    fn still_held(&self, ticket: TicketId) -> Result<(), PortError> {
        match self.store.holds_claim(ticket, self.holder) {
            Ok(true) => self.not_stopped(ticket),
            Ok(false) => Err(self.lost(ticket)),
            Err(error) => Err(failed(format!("reading the claim: {error}"))),
        }
    }

    /// Fail as a lost claim when the ticket's record shows a park or a spend
    /// stop with no release after it, as the owner's Stop leaves it: the pass
    /// finds the ticket stopped, with no park of its own and no error count.
    /// A ticket marked `run` starts no job either (parks.md, "Tickets no
    /// lane works").
    fn not_stopped(&self, ticket: TicketId) -> Result<(), PortError> {
        match self.store.ticket(ticket) {
            Ok(row) if row.run_mark => return Err(self.lost(ticket)),
            Ok(_) => {}
            Err(error) => return Err(failed(format!("reading the ticket: {error}"))),
        }
        match self.store.events(ticket) {
            Ok(events) if stopped(&events).is_none() => Ok(()),
            Ok(_) => Err(self.lost(ticket)),
            Err(error) => Err(failed(format!("reading the record: {error}"))),
        }
    }

    /// A new lane token for the job `key` of `ticket`, stored under the
    /// holder's live claim on it and naming the job. The store keeps only its
    /// hash; the job gets the token.
    ///
    /// A review, behaviour review or verify job gets a reviewer job's token
    /// instead (`docs/design/pipeline.md`, section 2): good for `yard job
    /// end` on that job and nothing else.
    fn lane_token(
        &self,
        ticket: TicketId,
        key: &str,
        kind: JobKind,
    ) -> Result<LaneToken, PortError> {
        let reviewer = matches!(kind, JobKind::Review | JobKind::Behaviour | JobKind::Verify);
        let token_kind = match reviewer {
            true => actor::Kind::Reviewer,
            false => actor::Kind::Lane,
        };
        let token = actor::generate(token_kind)
            .map_err(|_| failed("no random bytes for a lane token".to_string()))?;
        let hash = actor::hash(&token);
        let issued = match reviewer {
            true => self
                .store
                .issue_reviewer_token(ticket, self.holder, &hash, key),
            false => self.store.issue_job_token(ticket, self.holder, &hash, key),
        };
        match issued {
            Ok(_) => Ok(LaneToken(token)),
            Err(StoreError::ClaimLost { .. }) => Err(self.lost(ticket)),
            Err(error) => Err(failed(format!("minting a lane token: {error}"))),
        }
    }

    /// Whether a `kind` job goes to the review worker, as the router reads
    /// review trust now. The launch carries this answer to the router, which
    /// reads trust once and refuses the launch when it reads another
    /// ([`crate::ports::job_runner::remote::REROUTED`]): the slot taken here
    /// is the one of the host the job runs on, or the job does not start.
    fn to_review(&self, kind: JobKind) -> bool {
        self.review_slots.is_some()
            && crate::ports::job_runner::remote::reviews(kind)
            && self.store.review_trusted().unwrap_or(true)
    }

    /// The slots whose job cap a job counts under, by where it goes.
    fn pool(&self, review: bool) -> &BuildSlots {
        match self.review_slots {
            Some(review_slots) if review => review_slots,
            _ => self.slots,
        }
    }

    /// Where `spec`'s ticket stands for a job slot, and what it asks.
    fn job_ask(&self, spec: &JobSpec) -> Result<(JobAsk, Rank), PortError> {
        let reading = |error: StoreError| failed(format!("reading the ticket's rank: {error}"));
        let effective = self.store.effective_priorities().map_err(reading)?;
        if let Some(found) = job_ask_in(self.store, spec.ticket, &effective).map_err(reading)? {
            return Ok(found);
        }
        // A ticket that is not open: its own level, no mark.
        let ticket = self.store.ticket(spec.ticket).map_err(reading)?;
        let rank = Rank {
            level: ticket.priority,
            not_fix: true,
            fixes_main_at: None,
            urgent_at: None,
            unclaimed: false,
            claimed_at: self.store.claimed_at(spec.ticket).map_err(reading)?,
            ticket: spec.ticket,
        };
        let ask = JobAsk {
            ticket: Some(spec.ticket),
            repo: ticket.repo,
            fix: false,
        };
        Ok((ask, rank))
    }

    /// Where each ticket waiting in `slots` for a job slot stands now, so a
    /// waiter whose ticket was parked, stopped, held, closed or lost its lane
    /// (D-340-2), or whose rank changed, does not keep a free slot from one
    /// that may take it. It is read here, not left to the ticket's next pass:
    /// a held ticket gets none.
    fn waiters_now(
        &self,
        slots: &BuildSlots,
        own: TicketId,
    ) -> Result<HashMap<TicketId, Option<(JobAsk, Rank)>>, PortError> {
        let reading = |error: StoreError| failed(format!("reading a waiting ticket: {error}"));
        let waiting = slots.job_waiting();
        let mut now = HashMap::new();
        if waiting.iter().all(|ticket| *ticket == own) {
            return Ok(now);
        }
        let effective = self.store.effective_priorities().map_err(reading)?;
        for ticket in waiting.into_iter().filter(|ticket| *ticket != own) {
            // A waiter was refused inside its pass, which held its claim: one
            // with no live claim lost its lane, and one that was stopped, held
            // or closed will not ask again.
            let live = stopped(&self.store.events(ticket).map_err(reading)?).is_none()
                && self.store.is_claimed(ticket).map_err(reading)?
                && !self.store.is_held(ticket).map_err(reading)?;
            let found = match live {
                true => job_ask_in(self.store, ticket, &effective).map_err(reading)?,
                false => None,
            };
            now.insert(ticket, found);
        }
        Ok(now)
    }

    fn lost(&self, ticket: TicketId) -> PortError {
        PortError::ClaimLost {
            port: "yardd",
            message: StoreError::ClaimLost {
                ticket,
                holder: self.holder.to_string(),
            }
            .to_string(),
        }
    }
}

fn failed(message: String) -> PortError {
    PortError::Failed {
        port: "yardd",
        message,
    }
}

impl JobRunner for Gated<'_> {
    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        self.jobs.pick(spec)
    }

    fn check_command(&self) -> Option<Vec<String>> {
        self.jobs.check_command()
    }

    fn slot(&self, key: &str) -> Option<u32> {
        self.slots.number(key)
    }

    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        self.launch(key, spec, |spec, route| {
            self.jobs.start_routed(key, spec, route)
        })
    }

    fn ends_through_tool(&self, kind: JobKind) -> bool {
        self.jobs.ends_through_tool(kind)
    }

    fn reads_result(&self, kind: JobKind) -> bool {
        self.jobs.reads_result(kind)
    }

    fn can_resume(&self, job: &JobHandle) -> bool {
        self.jobs.can_resume(job)
    }

    fn same_harness(&self, job: &JobHandle, model: &str) -> bool {
        self.jobs.same_harness(job, model)
    }

    fn tools(&self, job: &JobHandle) -> Option<crate::worker::protocol::JobTools> {
        self.jobs.tools(job)
    }

    fn recorded_by(&self, kind: JobKind) -> Option<String> {
        self.jobs.recorded_by(kind)
    }

    /// Gated as a start is: a resume runs a model too.
    fn resume(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        self.launch(key, spec, |spec, route| {
            self.jobs.resume_routed(key, from, spec, prompt, route)
        })
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        let found = self.jobs.find(key)?;
        if let Some(handle) = &found {
            self.slots.bind(key, handle);
            if let Some(review) = self.review_slots {
                review.bind(key, handle);
            }
        }
        Ok(found)
    }

    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.slots.stop(self.jobs, key)?;
        if let Some(review) = self.review_slots {
            review.free_key(key);
        }
        Ok(())
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        let state = self.jobs.wait(job)?;
        self.free_handle(job);
        Ok(state)
    }

    fn wait_for(&self, job: &JobHandle, timeout: Duration) -> Result<Option<JobState>, PortError> {
        let state = self.jobs.wait_for(job, timeout)?;
        if state.is_some() {
            self.free_handle(job);
        }
        Ok(state)
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.jobs.result(job)
    }
}

impl Gated<'_> {
    /// Free the slots the job `job` held, on the host and on the review
    /// worker.
    fn free_handle(&self, job: &JobHandle) {
        self.slots.free_handle(job);
        if let Some(review) = self.review_slots {
            review.free_handle(job);
        }
    }

    /// Run `go`, which starts the job `spec` under `key`, past the brake and,
    /// for a model job, a job slot (worker.md section 6a), and for a kind
    /// that takes one, a build slot, then past the ticket's record. A job
    /// slot is never waited for: a job that finds none free fails at once
    /// with [`PortError::RateLimited`] for `retry`, and the pass ends as a
    /// wait, keeping its lane.
    ///
    /// The record is read under the ticket's fence, held until `go` returns,
    /// and the owner's Stop parks the ticket under the same fence, alone
    /// (`service/console/actions.rs`). So one of two orders holds. The read
    /// comes after the park commits: it sees the stop and nothing starts.
    /// Or the read comes before: the job has started before the park
    /// commits, its row was reserved before that under the claim, and the
    /// Stop's scan, which runs after the commit, finds the row and stops the
    /// job by key. No job starts on a ticket once Stop has parked it, and
    /// none started before is missed by its scan.
    fn launch(
        &self,
        key: &str,
        spec: &JobSpec,
        go: impl FnOnce(&JobSpec, Option<bool>) -> Result<JobHandle, PortError>,
    ) -> Result<JobHandle, PortError> {
        self.brake(key, spec)?;
        let slot = takes_a_slot(spec.kind);
        let job = takes_a_job(spec.kind);
        if slot || job {
            (self.apply_caps)()
                .map_err(|error| failed(format!("reading the build cap: {error}")))?;
        }
        // A build slot is waited for first and the job slot taken after it,
        // so a job queued for a build slot holds no job slot while it waits
        // and is not counted as running.
        let held = |held: HeldBack| {
            let held_by = HeldBy::BuildSlot {
                cause: held.cause(),
                detail: held.to_string(),
            };
            let message = match held {
                HeldBack::Full => format!(
                    "queued: all {} build slots are taken, so the {} job waits",
                    self.slots.cap(),
                    spec.kind
                ),
                held => format!("queued: {held}, so the {} job waits", spec.kind),
            };
            PortError::RateLimited {
                port: "yardd",
                wait: self.retry,
                message,
                held_by,
            }
        };
        // A launch that takes no job slot is not asking for one: the ticket
        // stops holding a free job slot from a ticket ranked below it. One
        // that waits for a build slot first is still waiting for a job slot
        // and keeps its place until it gets one or stops waiting (D-340-2).
        if !job {
            self.forget_job_waiter(spec.ticket);
        }
        // While it waits for a build slot the ticket's wait row names what
        // holds it, a new row each time the cause changes (worker.md 6b).
        let waited = std::cell::Cell::new(false);
        let noted = |why: &HeldBack| {
            waited.set(true);
            self.note_build_wait(spec.ticket, why);
        };
        let mut number = None;
        if slot {
            (self.clear)();
            // The merge step's check goes ahead of builds waiting.
            let need = Need {
                first: spec.command.is_some(),
                ..(self.need)(spec.ticket)
            };
            let fix_now = &mut |asked: &Need| asked.ticket.is_some_and(|t| (self.need)(t).fix);
            match self
                .slots
                .take_refreshing(key, self.queue, &need, &noted, &mut || false, fix_now)
            {
                Ok(taken) => number = Some(taken),
                Err(why) => {
                    if job {
                        self.slots.keep_job_waiter(spec.ticket);
                    }
                    return Err(held(why));
                }
            }
        }
        // The slot is the ticket's: what follows is not the build slot's
        // wait, whatever the launch takes.
        if waited.get()
            && let Err(error) = self.store.wait_end(spec.ticket)
        {
            eprintln!("yardd: ending {}'s wait: {error}", spec.ticket);
        }
        let review = job && self.to_review(spec.kind);
        // The route the slot is counted on, which the router must read too.
        let route = (job
            && self.review_slots.is_some()
            && crate::ports::job_runner::remote::reviews(spec.kind))
        .then_some(review);
        let job_slots = self.pool(review);
        if job {
            let taken = self.job_ask(spec).and_then(|(ask, rank)| {
                let now = self.waiters_now(job_slots, spec.ticket)?;
                Ok(job_slots.take_job(key, &ask, rank, &now))
            });
            match taken {
                Ok(Ok(())) => {
                    if self.review_slots.is_some() {
                        self.pool(!review).forget_job_waiter(spec.ticket);
                    }
                }
                Ok(Err(full)) => {
                    if slot {
                        self.slots.free_build(key);
                    }
                    let placed = self
                        .store
                        .is_claimed(spec.ticket)
                        .map_err(|error| failed(format!("reading the claim: {error}")))?;
                    let message = match full.cap {
                        Some(cap) => format!(
                            "queued: {} of {cap} job slots are taken or kept for a ticket ahead, so the {} job waits",
                            full.in_use, spec.kind
                        ),
                        None => format!(
                            "queued: a job slot is kept for a ticket ahead, so the {} job waits",
                            spec.kind
                        ),
                    };
                    return Err(PortError::RateLimited {
                        port: "yardd",
                        wait: self.retry,
                        message,
                        held_by: HeldBy::JobCap {
                            ahead: full.ahead,
                            placed,
                            // The pool that refused: the review worker's
                            // when the job goes there, else the ticket's.
                            host: match review {
                                true => crate::store::REVIEW_WORKER.to_string(),
                                false => self.host().to_string(),
                            },
                        },
                    });
                }
                Err(error) => {
                    if slot {
                        self.slots.free_build(key);
                    }
                    return Err(error);
                }
            }
        }
        let started = {
            let _fence = self.starts.start(spec.ticket);
            // A slot may have been waited on: the claim may have gone since.
            let ready = match slot {
                true => self.still_held(spec.ticket),
                false => self.not_stopped(spec.ticket),
            };
            ready.and_then(|()| {
                // Minted only now, past the brake, the slot and the fence: a
                // start refused or queued above leaves no token or audit row.
                let token = self.lane_token(spec.ticket, key, spec.kind)?;
                go(
                    &JobSpec {
                        token: Some(token),
                        slot: number,
                        // The cap `apply_caps` set above, as placement reads
                        // it: a check divides its host's cores by it.
                        builds: slot.then(|| self.slots.cap()),
                        ..spec.clone()
                    },
                    route,
                )
            })
        };
        match started {
            Ok(handle) => {
                self.slots.bind(key, &handle);
                job_slots.bind(key, &handle);
                // A job runs: the ticket waits on nothing.
                if let Err(error) = self.store.wait_end(spec.ticket) {
                    eprintln!("yardd: ending {}'s wait: {error}", spec.ticket);
                }
                Ok(handle)
            }
            Err(error) => {
                if slot {
                    self.slots.free_build(key);
                }
                if job {
                    match error {
                        // The launch may have reached the worker before its
                        // connection dropped: the job may run on. Its slot
                        // is kept until the host registers again.
                        PortError::HostDown { .. } => job_slots.retain_job(key),
                        _ => job_slots.free_key(key),
                    }
                }
                Err(match error {
                    // Review trust changed between the gate and the router:
                    // nothing started, and the next pass counts the job on
                    // the host it goes to.
                    PortError::RateLimited {
                        port,
                        message,
                        held_by,
                        ..
                    } if message == crate::ports::job_runner::remote::REROUTED => {
                        PortError::RateLimited {
                            port,
                            wait: self.retry,
                            message,
                            held_by,
                        }
                    }
                    error => error,
                })
            }
        }
    }

    /// The host the pass runs on, named by its holder.
    fn host(&self) -> &str {
        self.holder.strip_prefix("run@").unwrap_or(self.holder)
    }

    /// Record that `ticket`'s job waits for a build slot, held by `why`, on
    /// the pass's host. A failed write is logged: it never holds the job.
    fn note_build_wait(&self, ticket: TicketId, why: &HeldBack) {
        let waiting = Waiting::new(Reason::BuildSlot)
            .on(self.host())
            .cause(why.cause())
            .detail(why.to_string())
            .holding(true);
        if let Err(error) = crate::dispatcher::write_wait(self.store, ticket, Some(&waiting)) {
            eprintln!("yardd: recording {ticket}'s wait for a build slot: {error}");
        }
    }

    /// The ticket no longer waits for a job slot, on either host.
    fn forget_job_waiter(&self, ticket: TicketId) {
        self.slots.forget_job_waiter(ticket);
        if let Some(review) = self.review_slots {
            review.forget_job_waiter(ticket);
        }
    }
}

#[cfg(test)]
mod cpu_tests;

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

    use super::*;
    use crate::ports::job_runner::{JobModel, JobOutput};
    use crate::store::testing::{store, ticket};
    use crate::types::Tier;

    /// Long enough that a queued start in a test waits for the test to free
    /// a slot, not for the bound.
    const FOREVER: Duration = Duration::from_secs(600);

    const HOLDER: &str = "run@h";
    const LEASE: Duration = Duration::from_secs(3600);

    /// Jobs that run until a test ends them, counting how many run at once.
    #[derive(Default)]
    struct Held {
        running: AtomicUsize,
        most: AtomicUsize,
        ended: Mutex<HashSet<String>>,
        changed: Condvar,
        stop_fails: AtomicBool,
        /// Every start fails as the worker's connection dropping under it.
        down: AtomicBool,
        heads: Mutex<Vec<Option<crate::types::CommitSha>>>,
        /// The slot each start was given, by key.
        slots: Mutex<Vec<(String, Option<u32>)>>,
        builds: Mutex<Vec<Option<u32>>>,
    }

    impl Held {
        fn end(&self, key: &str) {
            self.ended.lock().unwrap().insert(key.to_string());
            self.changed.notify_all();
        }

        /// Block until `count` jobs run.
        fn until_running(&self, count: usize) {
            let mut ended = self.ended.lock().unwrap();
            while self.running.load(Ordering::SeqCst) != count {
                ended = self.changed.wait(ended).unwrap();
            }
        }
    }

    impl JobRunner for Held {
        fn pick(&self, spec: &JobSpec) -> Option<Pick> {
            let model = format!("example/{}", spec.kind);
            let family = "example".to_string();
            let provider = format!("model:{model}");
            let chosen = Some(JobModel {
                model,
                family,
                provider,
            });
            Some(Pick {
                chosen,
                skipped: Vec::new(),
                list: Vec::new(),
                marked: Vec::new(),
                harness_gap: false,
            })
        }
        fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
            if self.down.load(Ordering::SeqCst) {
                return Err(PortError::HostDown {
                    host: "lane-host".to_string(),
                });
            }
            let _ended = self.ended.lock().unwrap();
            self.heads.lock().unwrap().push(spec.head.clone());
            self.slots
                .lock()
                .unwrap()
                .push((key.to_string(), spec.slot));
            self.builds.lock().unwrap().push(spec.builds);
            let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
            self.most.fetch_max(now, Ordering::SeqCst);
            self.changed.notify_all();
            Ok(JobHandle(key.to_string()))
        }
        fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
            Ok(Some(JobHandle(key.to_string())))
        }
        fn stop(&self, key: &str) -> Result<(), PortError> {
            if self.stop_fails.load(Ordering::SeqCst) {
                return Err(PortError::Failed {
                    port: "job_runner",
                    message: format!("job {key} still runs"),
                });
            }
            self.end(key);
            Ok(())
        }
        fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
            let mut ended = self.ended.lock().unwrap();
            while !ended.contains(&job.0) {
                ended = self.changed.wait(ended).unwrap();
            }
            self.running.fetch_sub(1, Ordering::SeqCst);
            self.changed.notify_all();
            Ok(JobState::Succeeded)
        }
        fn result(&self, _: &JobHandle) -> Result<JobResult, PortError> {
            Ok(JobResult {
                log: String::new(),
                tokens: None,
                usage: Default::default(),
                output: JobOutput::None,
                errors: None,
                cut: false,
            })
        }
    }

    fn spec(kind: JobKind) -> JobSpec {
        JobSpec {
            models: None,
            command: None,
            quota: Default::default(),
            not_harness: Vec::new(),
            head: None,
            builds: None,
            token: None,
            ticket: crate::types::TicketId(1),
            ticket_kind: crate::store::TicketKind::Task,
            kind,
            worktree: PathBuf::from("w"),
            brief: String::new(),
            revision: 1,
            findings: Vec::new(),
            authors: Vec::new(),
            builder: None,
            tier: Tier::Normal,
            repair: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            lane: Default::default(),
            token_limit: None,
            slot: None,
        }
    }

    /// Run `body` with a gate over `jobs` and `slots`, on a store of its
    /// own holding ticket 1, claimed by the gate's holder.
    fn gated<T>(jobs: &Held, slots: &BuildSlots, queue: Duration, body: impl Fn(&Gated) -> T) -> T {
        let (store, _) = store();
        let id = ticket(&store, "t", &[]).id;
        store.claim(id, HOLDER, LEASE).unwrap();
        body(&gate(jobs, slots, &store, queue))
    }

    fn gate<'a>(
        jobs: &'a Held,
        slots: &'a BuildSlots,
        store: &'a Store,
        queue: Duration,
    ) -> Gated<'a> {
        // No test here stops a ticket, so its starts never wait on the fence.
        static STARTS: std::sync::LazyLock<Starts> = std::sync::LazyLock::new(Starts::default);
        Gated {
            jobs,
            slots,
            review_slots: None,
            starts: &STARTS,
            apply_caps: &|| Ok(()),
            clear: &|| {},
            need: &|_| Need::default(),
            store,
            holder: HOLDER,
            lease: LEASE,
            queue,
            retry: Duration::from_secs(60),
            spend_factor: crate::config::Limits::DEFAULT.spend_factor,
        }
    }

    /// Start a job of `kind` under `key` on its own thread and wait for it.
    fn run(
        jobs: &Arc<Held>,
        slots: &Arc<BuildSlots>,
        key: &'static str,
        kind: JobKind,
    ) -> std::thread::JoinHandle<()> {
        let (jobs, slots) = (jobs.clone(), slots.clone());
        std::thread::spawn(move || {
            gated(&jobs, &slots, FOREVER, |gate| {
                let handle = gate.start(key, &spec(kind)).unwrap();
                gate.wait(&handle).unwrap();
            })
        })
    }

    #[test]
    fn a_build_over_the_cap_waits_for_a_slot_and_a_review_does_not() {
        let jobs = Arc::new(Held::default());
        let slots = Arc::new(BuildSlots::new(1));

        let first = run(&jobs, &slots, "b1", JobKind::Check);
        jobs.until_running(1);
        let second = run(&jobs, &slots, "c2", JobKind::Check);
        let review = run(&jobs, &slots, "r3", JobKind::Review);
        // The check reached the queue; the review started beside the build.
        slots.until(|taken| taken.queued == 1);
        jobs.until_running(2);
        assert_eq!(slots.in_use(), 1);
        assert_eq!(slots.queued(), 1);

        jobs.end("b1");
        first.join().unwrap();
        slots.until(|taken| taken.queued == 0 && taken.keys.contains_key("c2"));
        jobs.end("r3");
        jobs.end("c2");
        second.join().unwrap();
        review.join().unwrap();
        assert_eq!(slots.in_use(), 0);
        assert_eq!(jobs.most.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn raising_the_cap_starts_a_waiting_build_and_stop_frees_a_slot() {
        let jobs = Arc::new(Held::default());
        let slots = Arc::new(BuildSlots::new(0));
        let waiting = {
            let (jobs, slots) = (jobs.clone(), slots.clone());
            std::thread::spawn(move || {
                gated(&jobs, &slots, FOREVER, |gate| {
                    gate.start("b1", &spec(JobKind::Check)).unwrap();
                    gate.stop("b1").unwrap();
                })
            })
        };
        slots.until(|taken| taken.queued == 1);
        assert_eq!(jobs.running.load(Ordering::SeqCst), 0);
        slots.set_cap(1);
        waiting.join().unwrap();
        assert_eq!(slots.in_use(), 0);
    }

    #[test]
    fn a_review_launched_through_the_gate_keeps_the_head_it_names() {
        let jobs = Held::default();
        let slots = BuildSlots::new(1);
        gated(&jobs, &slots, FOREVER, |gate| {
            let head = crate::types::CommitSha("abc123".to_string());
            let review = JobSpec {
                models: None,
                head: Some(head.clone()),
                ..spec(JobKind::Review)
            };
            gate.start("r1", &review).unwrap();
            assert_eq!(*jobs.heads.lock().unwrap(), [Some(head)]);
        });
    }

    /// The gate gives the slot numbers; which checkout a number runs in is the
    /// live runner's, tested in `two_checks_at_once_run_in_their_slots_own_checkouts`.
    #[test]
    fn two_checks_at_once_get_different_slots_and_a_later_one_reuses_a_freed_one() {
        let jobs = Held::default();
        let slots = BuildSlots::new(2);
        gated(&jobs, &slots, FOREVER, |gate| {
            gate.start("c1", &spec(JobKind::Check)).unwrap();
            gate.start("c2", &spec(JobKind::Check)).unwrap();
            // A build job takes no build slot, and is given none.
            gate.start("b3", &spec(JobKind::Build)).unwrap();
            assert_eq!((gate.slot("c1"), gate.slot("c2")), (Some(1), Some(2)));
            gate.stop("c1").unwrap();
            gate.start("c4", &spec(JobKind::Check)).unwrap();
            assert_eq!(gate.slot("c4"), Some(1));
            let given = jobs.slots.lock().unwrap().clone();
            assert_eq!(
                given,
                [
                    ("c1".to_string(), Some(1)),
                    ("c2".to_string(), Some(2)),
                    ("b3".to_string(), None),
                    ("c4".to_string(), Some(1)),
                ]
            );
        });
    }

    #[test]
    fn a_checks_slot_number_is_kept_when_it_takes_the_slot_and_dropped_when_it_frees() {
        #[derive(Default)]
        struct Rows(Mutex<Vec<(String, u32)>>);
        impl HoldLedger for Rows {
            fn kept(&self, hold: &crate::store::SlotHold) -> Result<(), String> {
                self.0.lock().unwrap().push((hold.key.clone(), hold.slot));
                Ok(())
            }
            fn claimed(&self, _: &str, _: Option<u32>) -> Result<(), String> {
                Ok(())
            }
            fn dropped(&self, key: &str) {
                self.0.lock().unwrap().retain(|(held, _)| held != key);
            }
        }
        let rows = Arc::new(Rows::default());
        let jobs = Held::default();
        let slots = BuildSlots::new(2);
        slots.keep_in("lane-host", rows.clone());
        gated(&jobs, &slots, FOREVER, |gate| {
            gate.start("c1", &spec(JobKind::Check)).unwrap();
            gate.start("c2", &spec(JobKind::Check)).unwrap();
            gate.start("b3", &spec(JobKind::Build)).unwrap();
            let kept = rows.0.lock().unwrap().clone();
            assert_eq!(kept, [("c1".to_string(), 1), ("c2".to_string(), 2)]);
            gate.stop("c1").unwrap();
            assert_eq!(*rows.0.lock().unwrap(), [("c2".to_string(), 2)]);
        });
    }

    /// A check that waits through takes that run out of their bound, and
    /// gets its slot on a later one, has waited from its first, not from the
    /// last (repos.md section 6).
    #[test]
    fn a_wait_recorded_for_a_check_is_all_of_it_across_takes_that_ran_out() {
        #[derive(Default)]
        struct Waits(Mutex<Vec<(String, i64)>>);
        impl HoldLedger for Waits {
            fn kept(&self, _: &crate::store::SlotHold) -> Result<(), String> {
                Ok(())
            }
            fn claimed(&self, _: &str, _: Option<u32>) -> Result<(), String> {
                Ok(())
            }
            fn dropped(&self, _: &str) {}
            fn waited(&self, key: &str, waited_ms: i64) {
                self.0.lock().unwrap().push((key.to_string(), waited_ms));
            }
        }
        let waits = Arc::new(Waits::default());
        let slots = BuildSlots::new(1);
        slots.keep_in("lane-host", waits.clone());
        assert_eq!(slots.take("b1", Duration::ZERO, &need("r", 0, 0)), Ok(1));
        let bound = Duration::from_millis(150);
        // Two takes run out of their bound: the check is held back twice.
        for _ in 0..2 {
            assert_eq!(
                slots.take("c2", bound, &need("r", 0, 0)),
                Err(HeldBack::Full)
            );
        }
        slots.free_key("b1");
        assert_eq!(slots.take("c2", bound, &need("r", 0, 0)), Ok(1));
        let waited = waits.0.lock().unwrap().clone();
        assert_eq!(waited.len(), 2, "{waited:?}");
        assert_eq!(waited[0].0, "b1");
        // Each failed take waited its whole bound before it gave up, so the
        // wait is at least both, though the take that won took no time.
        assert!(waited[1].1 >= 300, "{waited:?}");
    }

    #[test]
    fn a_failed_stop_keeps_the_slot() {
        let jobs = Held::default();
        let slots = BuildSlots::new(1);
        gated(&jobs, &slots, FOREVER, |gate| {
            gate.start("b1", &spec(JobKind::Check)).unwrap();
            jobs.stop_fails.store(true, Ordering::SeqCst);
            assert!(gate.stop("b1").is_err());
            assert_eq!(slots.in_use(), 1);
            jobs.stop_fails.store(false, Ordering::SeqCst);
            gate.stop("b1").unwrap();
            assert_eq!(slots.in_use(), 0);
        });
    }

    #[test]
    fn a_start_with_every_slot_taken_is_queued_and_starts_nothing() {
        let jobs = Held::default();
        let slots = BuildSlots::new(1);
        gated(&jobs, &slots, Duration::from_millis(1), |gate| {
            gate.start("b1", &spec(JobKind::Check)).unwrap();
            let queued = gate.start("c2", &spec(JobKind::Check)).unwrap_err();
            assert!(
                matches!(&queued, PortError::RateLimited { wait, .. } if wait.as_secs() == 60),
                "{queued}"
            );
            assert_eq!(jobs.running.load(Ordering::SeqCst), 1);
            assert_eq!((slots.in_use(), slots.queued()), (1, 0));
            // Only the job that started has a lane token: the queued start,
            // asked again each pass, mints none.
            for _ in 0..3 {
                gate.start("c2", &spec(JobKind::Check)).unwrap_err();
            }
            let tokens = gate.store.live_tokens().unwrap();
            assert_eq!(tokens.len(), 1);
            // The token names the job it was minted for, so `yard job end`
            // takes that job's key from it and no other.
            assert_eq!(tokens[0].scope, serde_json::json!({"job": "b1"}));
        });
    }

    #[test]
    fn a_reserved_slot_holds_the_cap_until_its_job_is_seen_to_end() {
        let jobs = Held::default();
        let slots = BuildSlots::new(1);
        // One with a handle, as yardd finds it after a restart.
        slots.reserve("b0", Some(&JobHandle("b0".to_string())));
        gated(&jobs, &slots, Duration::from_millis(1), |gate| {
            assert!(gate.start("c1", &spec(JobKind::Check)).is_err());
            jobs.end("b0");
            jobs.running.fetch_add(1, Ordering::SeqCst);
            gate.wait(&JobHandle("b0".to_string())).unwrap();
            assert_eq!(slots.in_use(), 0);
            gate.start("c1", &spec(JobKind::Check)).unwrap();
        });

        // One with no handle: a start under its key uses the slot, and a
        // find binds the handle so the wait frees it.
        let slots = BuildSlots::new(1);
        slots.reserve("b0", None);
        gated(&jobs, &slots, Duration::from_millis(1), |gate| {
            let found = gate.find("b0").unwrap().unwrap();
            gate.wait(&found).unwrap();
            assert_eq!(slots.in_use(), 0);
            slots.reserve("b5", None);
            gate.start("b5", &spec(JobKind::Build)).unwrap();
            assert_eq!(slots.in_use(), 1);
        });
    }

    #[test]
    fn a_start_whose_claim_was_taken_while_it_queued_starts_nothing() {
        let dir = crate::testing::temp_path("gate-claim");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("yard.db");
        let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(
            crate::types::Timestamp(1_000),
        ));
        let store = Store::open(&path, clock.clone()).unwrap();
        let id = ticket(&store, "t", &[]).id;
        store.claim(id, HOLDER, LEASE).unwrap();

        let jobs = Arc::new(Held::default());
        let slots = Arc::new(BuildSlots::new(1));
        slots.reserve("b0", None);
        let queued = {
            let (jobs, slots, path) = (jobs.clone(), slots.clone(), path.clone());
            std::thread::spawn(move || {
                let store = Store::open(&path, clock).unwrap();
                let gate = gate(&jobs, &slots, &store, FOREVER);
                gate.start("c1", &spec(JobKind::Check)).unwrap_err()
            })
        };
        slots.until(|taken| taken.queued == 1);
        store.release_claim(id, HOLDER).unwrap();
        store.claim(id, "other", LEASE).unwrap();
        slots.free_key("b0");

        let lost = queued.join().unwrap();
        assert!(matches!(lost, PortError::ClaimLost { .. }), "{lost:?}");
        assert!(
            lost.to_string().contains("no longer holds the claim"),
            "{lost}"
        );
        assert_eq!(jobs.running.load(Ordering::SeqCst), 0);
        assert_eq!(slots.in_use(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_start_queued_when_the_owner_stops_the_ticket_starts_nothing() {
        let dir = crate::testing::temp_path("gate-stop");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("yard.db");
        let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(
            crate::types::Timestamp(1_000),
        ));
        let store = Store::open(&path, clock.clone()).unwrap();
        let id = ticket(&store, "t", &[]).id;
        store.claim(id, HOLDER, LEASE).unwrap();

        let jobs = Arc::new(Held::default());
        let slots = Arc::new(BuildSlots::new(1));
        slots.reserve("b0", None);
        let queued = {
            let (jobs, slots, path) = (jobs.clone(), slots.clone(), path.clone());
            std::thread::spawn(move || {
                let store = Store::open(&path, clock).unwrap();
                let gate = gate(&jobs, &slots, &store, FOREVER);
                gate.start("c1", &spec(JobKind::Check)).unwrap_err()
            })
        };
        slots.until(|taken| taken.queued == 1);
        // The console parks it `stopped` while the start waits on a slot; the
        // claim is still the holder's.
        store
            .append_event(
                id,
                "parked",
                &serde_json::json!({"reason": "stopped", "step": "build", "seen": "", "logs": []}),
            )
            .unwrap();
        slots.free_key("b0");

        let lost = queued.join().unwrap();
        assert!(matches!(lost, PortError::ClaimLost { .. }), "{lost:?}");
        assert_eq!(jobs.running.load(Ordering::SeqCst), 0);
        assert_eq!(slots.in_use(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// parks.md, "Tickets no lane works": once a ticket is marked `run`, the
    /// gate starts no job of it, of any kind, though the pass began before
    /// the mark.
    #[test]
    fn a_ticket_marked_run_starts_no_job_of_any_kind() {
        let jobs = Held::default();
        let slots = BuildSlots::new(4);
        let (store, _) = store();
        let id = ticket(&store, "t", &[]).id;
        store.set_run_mark(id, false, "surveyor").unwrap();
        // The pass's claim is live: only the mark can stop each start. (A
        // close claim is the one the mark leaves alone.)
        store.claim_for_close(id, HOLDER, LEASE).unwrap();
        assert!(store.holds_claim(id, HOLDER).unwrap());
        let gate = gate(&jobs, &slots, &store, FOREVER);
        for kind in [
            JobKind::Diagnose,
            JobKind::Questions,
            JobKind::Build,
            JobKind::Check,
            JobKind::Review,
            JobKind::Behaviour,
            JobKind::Fix,
            JobKind::Verify,
        ] {
            let lost = gate.start("k", &spec(kind)).unwrap_err();
            assert!(
                matches!(lost, PortError::ClaimLost { .. }),
                "{kind}: {lost:?}"
            );
        }
        assert_eq!(jobs.running.load(Ordering::SeqCst), 0);
        assert_eq!(slots.in_use(), 0);
    }

    /// The gate passes the runner's model through, so a job started behind
    /// it still records the model and family it runs on.
    #[test]
    fn the_gate_reports_the_runner_s_model() {
        let jobs = Held::default();
        let slots = BuildSlots::new(1);
        let model = gated(&jobs, &slots, Duration::ZERO, |gate| {
            gate.pick(&spec(JobKind::Fix))
        });
        assert_eq!(model.unwrap().chosen.unwrap().model, "example/fix");
    }

    /// A host of 30 GB whose floor is 3 GB, with `avail_mb` available and
    /// `free_gb` free on its lanes disk, whose floor is 20 GB.
    fn reading(avail_mb: u64, free_gb: u64) -> Gauges {
        Gauges {
            disks: vec![crate::gauges::DiskGauge {
                path: "/w".to_string(),
                free_gb,
                min_free_gb: 20,
                lanes: true,
                unreadable: false,
            }],
            memory: Some(crate::gauges::Memory {
                total_mb: 30_000,
                avail_mb,
            }),
            mem_pressure: None,
            min_avail_mem_pct: 10,
            max_mem_pressure: None,
            ..Default::default()
        }
    }

    fn need(repo: &str, mem_mb: u64, disk_gb: u64) -> Need {
        Need {
            ticket: Some(TicketId(1)),
            repo: repo.to_string(),
            builds: None,
            mem_mb,
            disk_gb,
            hold_secs: None,
            claim_within: None,
            fix: false,
            first: false,
        }
    }

    /// A clear of a repo's cache may wait on a worker whose reader needs the
    /// slots' lock to deliver the reply: the lock is free while it runs, and
    /// no build of the repo takes a slot meanwhile.
    #[test]
    fn a_cache_clear_holds_no_lock_and_keeps_builds_of_its_repo_out() {
        let slots = BuildSlots::new(3);
        let cleared = slots.while_no_build_of("a/b", || {
            // A heartbeat's reading, as the worker's reader sets it.
            slots.set_gauges(None);
            assert!(matches!(
                slots.take("same", Duration::ZERO, &need("a/b", 0, 0)),
                Err(HeldBack::Clearing { .. })
            ));
            slots.take("other", Duration::ZERO, &need("c/d", 0, 0))
        });
        assert_eq!(cleared, Ok(Ok(1)));
        assert_eq!(
            slots.take("same", Duration::ZERO, &need("a/b", 0, 0)),
            Ok(2)
        );
        // A build of the repo holding a slot refuses the clear.
        assert_eq!(slots.while_no_build_of("a/b", || ()), Err(1));
    }

    /// A slot is given only once its hold is stored: a failed write leaves
    /// the slot free and the build waiting.
    #[test]
    fn a_slot_is_not_given_while_its_hold_cannot_be_kept() {
        struct Refusing(std::sync::atomic::AtomicBool);
        impl HoldLedger for Refusing {
            fn kept(&self, _: &crate::store::SlotHold) -> Result<(), String> {
                match self.0.load(Ordering::SeqCst) {
                    true => Err("database or disk is full".to_string()),
                    false => Ok(()),
                }
            }
            fn claimed(&self, _: &str, _: Option<u32>) -> Result<(), String> {
                Ok(())
            }
            fn dropped(&self, _: &str) {}
        }
        let ledger = Arc::new(Refusing(std::sync::atomic::AtomicBool::new(true)));
        let slots = BuildSlots::new(2);
        slots.keep_in("host", ledger.clone());
        let held = slots
            .take("b", Duration::ZERO, &need("a/b", 0, 0))
            .unwrap_err();
        assert!(matches!(held, HeldBack::Unkept { .. }), "{held:?}");
        assert_eq!((slots.in_use(), slots.number("b")), (0, None));
        ledger.0.store(false, Ordering::SeqCst);
        assert_eq!(slots.take("b", Duration::ZERO, &need("a/b", 0, 0)), Ok(1));
    }

    #[test]
    fn a_build_needing_more_memory_than_is_available_waits_and_starts_when_it_is() {
        let slots = Arc::new(BuildSlots::new(2));
        // 8 GB plus the 3 GB floor is 11 GB; 6 GB is available.
        slots.set_gauges(Some(reading(6_000, 100)));
        let waiting = {
            let slots = slots.clone();
            std::thread::spawn(move || slots.take("b1", FOREVER, &need("big", 8_000, 0)))
        };
        slots.until_queued(1);
        assert_eq!(slots.in_use(), 0);
        slots.set_gauges(Some(reading(12_000, 100)));
        assert_eq!(waiting.join().unwrap(), Ok(1));
        assert_eq!(slots.in_use(), 1);
    }

    #[test]
    fn two_builds_admitted_at_once_against_memory_for_one_start_one_and_hold_the_other() {
        let slots = Arc::new(BuildSlots::new(2));
        slots.set_gauges(Some(reading(12_000, 100)));
        let together = Arc::new(std::sync::Barrier::new(2));
        let takes: Vec<_> = ["b1", "b2"]
            .into_iter()
            .map(|key| {
                let (slots, together) = (slots.clone(), together.clone());
                std::thread::spawn(move || {
                    together.wait();
                    slots.take(key, Duration::from_millis(200), &need("big", 8_000, 0))
                })
            })
            .collect();
        let results: Vec<_> = takes.into_iter().map(|take| take.join().unwrap()).collect();
        assert_eq!(
            results.iter().filter(|result| result.is_ok()).count(),
            1,
            "{results:?}"
        );
        assert!(
            results
                .iter()
                .any(|result| matches!(result, Err(HeldBack::Memory { .. }))),
            "{results:?}"
        );
        assert_eq!(slots.in_use(), 1);
        // The promise is dropped when the build ends: the other fits then.
        let started = ["b1", "b2"]
            .into_iter()
            .zip(&results)
            .find(|(_, result)| result.is_ok())
            .unwrap()
            .0;
        let freed = slots.number(started);
        slots.free_key(started);
        // The freed slot's number goes to the next build.
        assert_eq!(
            slots
                .take("b3", Duration::ZERO, &need("big", 8_000, 0))
                .ok(),
            freed
        );
    }

    #[test]
    fn a_build_waits_for_its_disk_need_over_the_lanes_disk_floor() {
        let slots = BuildSlots::new(2);
        // 57 GB plus the 20 GB floor is 77 GB; 100 GB is free, for one.
        slots.set_gauges(Some(reading(20_000, 100)));
        assert_eq!(slots.take("b1", Duration::ZERO, &need("big", 0, 57)), Ok(1));
        assert!(matches!(
            slots.take("b2", Duration::ZERO, &need("big", 0, 57)),
            Err(HeldBack::Disk {
                have_gb: 43,
                need_gb: 77
            })
        ));
        // A build that needs no disk is held by nothing but the slots.
        assert_eq!(
            slots.take("b3", Duration::ZERO, &need("small", 0, 0)),
            Ok(2)
        );
    }

    #[test]
    fn a_merge_check_takes_the_next_free_slot_ahead_of_a_build_waiting_first() {
        let slots = Arc::new(BuildSlots::new(1));
        assert_eq!(slots.take("b1", Duration::ZERO, &need("r", 0, 0)), Ok(1));
        let build = {
            let slots = slots.clone();
            std::thread::spawn(move || slots.take("b2", FOREVER, &need("r", 0, 0)))
        };
        slots.until(|taken| taken.queued == 1);
        let merge = {
            let slots = slots.clone();
            let check = Need {
                first: true,
                ..need("r", 0, 0)
            };
            std::thread::spawn(move || slots.take("m1", FOREVER, &check))
        };
        slots.until(|taken| taken.queued == 2);

        slots.free_key("b1");
        assert_eq!(merge.join().unwrap(), Ok(1));
        assert_eq!(slots.queued(), 1, "the build still waits");
        slots.free_key("m1");
        assert_eq!(build.join().unwrap(), Ok(1));
    }

    /// order.md, Amendment 2026-12-12: a red main's fix goes ahead of a merge
    /// check too; the check's reserved slot is not kept from it.
    #[test]
    fn a_red_mains_fix_takes_the_next_free_slot_ahead_of_a_merge_check() {
        let slots = Arc::new(BuildSlots::new(1));
        assert_eq!(slots.take("b1", Duration::ZERO, &need("r", 0, 0)), Ok(1));
        let merge = {
            let slots = slots.clone();
            let check = Need {
                first: true,
                ..need("r", 0, 0)
            };
            std::thread::spawn(move || slots.take("m1", FOREVER, &check))
        };
        slots.until(|taken| taken.queued == 1);
        let fix = {
            let slots = slots.clone();
            let fix = Need {
                fix: true,
                ..need("r", 0, 0)
            };
            std::thread::spawn(move || slots.take("f1", FOREVER, &fix))
        };
        slots.until(|taken| taken.queued == 2);

        slots.free_key("b1");
        assert_eq!(fix.join().unwrap(), Ok(1));
        assert_eq!(slots.queued(), 1, "the merge check still waits");
        slots.free_key("f1");
        assert_eq!(merge.join().unwrap(), Ok(1));
    }

    /// A build is a red main's fix as of when a slot frees, not as of when
    /// it began to wait: a mark cleared, or main gone green, puts it back
    /// behind a fix, and a mark set since takes it ahead of a plain build.
    #[test]
    fn a_waiting_build_is_a_fix_as_of_when_the_slot_frees() {
        // (marked when it began to wait, marked later, the one that wins)
        for (was, now, winner) in [(true, false, "other"), (false, true, "waiter")] {
            let slots = Arc::new(BuildSlots::new(1));
            assert_eq!(slots.take("b1", Duration::ZERO, &need("r", 0, 0)), Ok(1));
            let marked = Arc::new(AtomicBool::new(was));
            let waiter = {
                let (slots, marked) = (slots.clone(), marked.clone());
                std::thread::spawn(move || {
                    let first = Need {
                        fix: was,
                        ticket: Some(TicketId(1)),
                        ..need("r", 0, 0)
                    };
                    slots.take_refreshing(
                        "waiter",
                        FOREVER,
                        &first,
                        &|_| {},
                        &mut || false,
                        &mut |asked| {
                            asked.ticket != Some(TicketId(1)) && was
                                || asked.ticket == Some(TicketId(1))
                                    && marked.load(Ordering::SeqCst)
                        },
                    )
                })
            };
            slots.until(|taken| taken.queued == 1);
            // The other is a fix throughout when the waiter's mark clears,
            // and a plain build when the waiter's mark is set.
            let other = {
                let slots = slots.clone();
                let marked = marked.clone();
                let second = Need {
                    fix: was,
                    ticket: Some(TicketId(2)),
                    ..need("r", 0, 0)
                };
                std::thread::spawn(move || {
                    slots.take_refreshing(
                        "other",
                        FOREVER,
                        &second,
                        &|_| {},
                        &mut || false,
                        &mut |asked| {
                            asked.ticket != Some(TicketId(1)) && was
                                || asked.ticket == Some(TicketId(1))
                                    && marked.load(Ordering::SeqCst)
                        },
                    )
                })
            };
            slots.until(|taken| taken.queued == 2);
            // The slot frees at once after the mark changes: nothing waits
            // for a once-a-second refresh in between.
            marked.store(now, Ordering::SeqCst);
            slots.free_key("b1");
            slots.until(|taken| taken.keys.len() == 1);
            let held = slots.lock().keys.keys().next().cloned().unwrap();
            assert_eq!(held, winner, "marked {was} then {now}");
            slots.free_key(&held);
            waiter.join().unwrap().unwrap();
            other.join().unwrap().unwrap();
        }
    }

    /// t-686: a refresh that read the mark while the slot was full and applies
    /// it after the slot freed must not stand in for the read at the free.
    #[test]
    fn a_stale_refresh_does_not_hand_the_freed_slot_to_the_wrong_waiter() {
        let slots = Arc::new(BuildSlots::new(1));
        assert_eq!(slots.take("b1", Duration::ZERO, &need("r", 0, 0)), Ok(1));
        let marked = Arc::new(AtomicBool::new(false));
        let other_in = Arc::new(AtomicBool::new(false));
        let other_go = Arc::new(AtomicBool::new(false));
        let other_calls = Arc::new(AtomicUsize::new(0));
        let waiter_go = Arc::new(AtomicBool::new(false));
        let waiter = {
            let (slots, marked, waiter_go) = (slots.clone(), marked.clone(), waiter_go.clone());
            std::thread::spawn(move || {
                let first = Need {
                    ticket: Some(TicketId(1)),
                    ..need("r", 0, 0)
                };
                slots.take_refreshing(
                    "waiter",
                    FOREVER,
                    &first,
                    &|_| {},
                    &mut || false,
                    &mut |asked| {
                        let now =
                            asked.ticket == Some(TicketId(1)) && marked.load(Ordering::SeqCst);
                        // Once marked, the waiter's refresh waits for the other's.
                        while now && !waiter_go.load(Ordering::SeqCst) {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        now
                    },
                )
            })
        };
        slots.until(|taken| taken.queued == 1);
        let other = {
            let (slots, marked) = (slots.clone(), marked.clone());
            let (other_in, other_go) = (other_in.clone(), other_go.clone());
            let calls = other_calls.clone();
            std::thread::spawn(move || {
                let second = Need {
                    ticket: Some(TicketId(2)),
                    ..need("r", 0, 0)
                };
                // The first refresh with the slot full (after a second) reads
                // the mark unset, then is slow to apply what it read.
                let stale = AtomicBool::new(false);
                slots.take_refreshing(
                    "other",
                    FOREVER,
                    &second,
                    &|_| {},
                    &mut || false,
                    &mut |asked| {
                        let call = calls.fetch_add(1, Ordering::SeqCst);
                        if call < 2 {
                            if call == 0 {
                                stale.store(marked.load(Ordering::SeqCst), Ordering::SeqCst);
                            }
                            other_in.store(true, Ordering::SeqCst);
                            while !other_go.load(Ordering::SeqCst) {
                                std::thread::sleep(Duration::from_millis(5));
                            }
                            return asked.ticket == Some(TicketId(1))
                                && stale.load(Ordering::SeqCst);
                        }
                        asked.ticket == Some(TicketId(1)) && marked.load(Ordering::SeqCst)
                    },
                )
            })
        };
        slots.until(|taken| taken.queued == 2);
        let began = Instant::now();
        while !other_in.load(Ordering::SeqCst) {
            assert!(began.elapsed() < Duration::from_secs(20), "no refresh");
            std::thread::sleep(Duration::from_millis(5));
        }
        // Now the mark is set and the slot frees, while that read is out.
        marked.store(true, Ordering::SeqCst);
        slots.free_key("b1");
        other_go.store(true, Ordering::SeqCst);
        // The marked waiter waits until the other has read again after the
        // free (its third read); no clock decides it. Without the re-read
        // the other claims the slot, so stop waiting once it holds one.
        let began = Instant::now();
        while other_calls.load(Ordering::SeqCst) < 3 && slots.lock().keys.is_empty() {
            assert!(began.elapsed() < Duration::from_secs(20), "no re-read");
            std::thread::sleep(Duration::from_millis(5));
        }
        waiter_go.store(true, Ordering::SeqCst);
        slots.until(|taken| taken.keys.len() == 1);
        let held = slots.lock().keys.keys().next().cloned().unwrap();
        assert_eq!(held, "waiter", "marked false then true");
        slots.free_key(&held);
        waiter.join().unwrap().unwrap();
        other.join().unwrap().unwrap();
    }

    /// t-686: a read that began first but applies after a newer read has been
    /// applied is dropped: it must not overwrite the newer mark.
    #[test]
    fn an_older_read_applied_after_a_newer_one_is_dropped() {
        let slots = Arc::new(BuildSlots::new(1));
        assert_eq!(slots.take("b1", Duration::ZERO, &need("r", 0, 0)), Ok(1));
        let in_read = Arc::new(AtomicBool::new(false));
        let go = Arc::new(AtomicBool::new(false));
        // The newest read begun by the time the older read is out: a read
        // applied after it began after the older read (t-721).
        let begun = Arc::new(AtomicU64::new(0));
        // Set by the older waiter's next read, which starts only after its
        // slow read has applied or been dropped; it then waits for `check`.
        let next_read = Arc::new(AtomicBool::new(false));
        let check = Arc::new(AtomicBool::new(false));
        // Set once a newer read has applied: from then the newer waiter's own
        // reads wait for `check`, so only the guard can keep its mark set.
        let freeze = Arc::new(AtomicBool::new(false));
        // Set when the newer waiter's read is held by `freeze`: every read it
        // began earlier has then applied, so none can repair the mark later.
        let held_back = Arc::new(AtomicBool::new(false));
        let older = {
            let (slots, in_read) = (slots.clone(), in_read.clone());
            let (go, begun) = (go.clone(), begun.clone());
            let (next_read, check) = (next_read.clone(), check.clone());
            std::thread::spawn(move || {
                let first = Need {
                    ticket: Some(TicketId(2)),
                    ..need("r", 0, 0)
                };
                let inner = slots.clone();
                slots.take_refreshing(
                    "older",
                    FOREVER,
                    &first,
                    &|_| {},
                    &mut || false,
                    &mut |asked| {
                        let newer = asked.ticket == Some(TicketId(1));
                        if newer && !in_read.load(Ordering::SeqCst) {
                            // Its first read of the newer waiter reads the
                            // mark unset and returns it late.
                            begun.store(inner.lock().reads_begun, Ordering::SeqCst);
                            in_read.store(true, Ordering::SeqCst);
                            while !go.load(Ordering::SeqCst) {
                                std::thread::sleep(Duration::from_millis(5));
                            }
                            return false;
                        }
                        // Every later read sees the mark, as the newer does.
                        if newer
                            && go.load(Ordering::SeqCst)
                            && !next_read.swap(true, Ordering::SeqCst)
                        {
                            while !check.load(Ordering::SeqCst) {
                                std::thread::sleep(Duration::from_millis(5));
                            }
                        }
                        newer
                    },
                )
            })
        };
        slots.until(|taken| taken.queued == 1);
        let newer = {
            let (slots, freeze, check) = (slots.clone(), freeze.clone(), check.clone());
            let held_back = held_back.clone();
            std::thread::spawn(move || {
                let second = Need {
                    ticket: Some(TicketId(1)),
                    ..need("r", 0, 0)
                };
                slots.take_refreshing(
                    "newer",
                    FOREVER,
                    &second,
                    &|_| {},
                    &mut || false,
                    &mut |asked| {
                        while freeze.load(Ordering::SeqCst) && !check.load(Ordering::SeqCst) {
                            held_back.store(true, Ordering::SeqCst);
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        asked.ticket == Some(TicketId(1))
                    },
                )
            })
        };
        let began = Instant::now();
        while !in_read.load(Ordering::SeqCst) {
            assert!(began.elapsed() < Duration::from_secs(20), "no read");
            std::thread::sleep(Duration::from_millis(5));
        }
        // The newer waiter's read that began after the older one applies.
        let after = begun.load(Ordering::SeqCst);
        let began = Instant::now();
        while slots.lock().reads_applied <= after {
            assert!(began.elapsed() < Duration::from_secs(20), "no newer read");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(slots.lock().waiting.get("newer").is_some_and(|w| w.fix));
        freeze.store(true, Ordering::SeqCst);
        let began = Instant::now();
        while !held_back.load(Ordering::SeqCst) {
            assert!(began.elapsed() < Duration::from_secs(20), "no held read");
            std::thread::sleep(Duration::from_millis(5));
        }
        go.store(true, Ordering::SeqCst);
        // The older read's next read begins only after the slow read applied
        // (or was dropped); the newer mark must stand at that point.
        let began = Instant::now();
        while !next_read.load(Ordering::SeqCst) {
            assert!(began.elapsed() < Duration::from_secs(20), "no next read");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            slots.lock().waiting.get("newer").is_some_and(|w| w.fix),
            "an older read overwrote the newer mark"
        );
        check.store(true, Ordering::SeqCst);
        slots.free_key("b1");
        slots.until(|taken| taken.keys.len() == 1);
        let held = slots.lock().keys.keys().next().cloned().unwrap();
        assert_eq!(held, "newer");
        slots.free_key(&held);
        newer.join().unwrap().unwrap();
        older.join().unwrap().unwrap();
    }

    #[test]
    fn a_repo_at_its_build_ceiling_leaves_a_slot_for_another_repo() {
        let slots = BuildSlots::new(2);
        let large = Need {
            builds: Some(1),
            ..need("large", 0, 0)
        };
        assert_eq!(slots.take("l1", Duration::ZERO, &large), Ok(1));
        assert!(matches!(
            slots.take("l2", Duration::ZERO, &large),
            Err(HeldBack::RepoFull { builds: 1, .. })
        ));
        assert_eq!(
            slots.take("s1", Duration::ZERO, &need("small", 0, 0)),
            Ok(2)
        );
    }

    /// The clear runs before a check waits for its slot, and the disk guard
    /// then decides on the reading it left; a review takes no slot and clears
    /// nothing.
    #[test]
    fn a_check_clears_idle_worktrees_before_it_waits_on_the_disk() {
        let jobs = Held::default();
        let slots = BuildSlots::new(2);
        slots.set_gauges(Some(reading(20_000, 10)));
        let (store, _) = store();
        let id = ticket(&store, "t", &[]).id;
        store.claim(id, HOLDER, LEASE).unwrap();
        let calls = std::cell::Cell::new(0);
        let clear = || {
            calls.set(calls.get() + 1);
            slots.freed(15_000_000_000);
        };
        let gate = Gated {
            clear: &clear,
            need: &|_| need("small", 0, 0),
            ..gate(&jobs, &slots, &store, Duration::ZERO)
        };
        gate.start("r1", &spec(JobKind::Review)).unwrap();
        assert_eq!(calls.get(), 0);
        gate.start("c1", &spec(JobKind::Check)).unwrap();
        assert_eq!(calls.get(), 1);
    }

    /// Bytes freed are added to the reading in force, so a newer heartbeat is
    /// not written over, and parts of a GB are kept until they make one.
    #[test]
    fn freed_bytes_add_to_the_latest_reading_and_keep_their_fractions() {
        let slots = BuildSlots::new(1);
        slots.set_gauges(Some(reading(20_000, 15)));
        slots.set_gauges(Some(reading(20_000, 5)));
        slots.freed(600_000_000);
        assert_eq!(slots.gauges().unwrap().disks[0].free_gb, 5);
        slots.freed(600_000_000);
        assert_eq!(slots.gauges().unwrap().disks[0].free_gb, 6);
        slots.set_gauges(Some(reading(20_000, 9)));
        slots.freed(400_000_000);
        assert_eq!(slots.gauges().unwrap().disks[0].free_gb, 9);
    }

    /// A worker that registered and has sent no reading yet: no build
    /// starts, whatever it needs, until the first reading arrives.
    #[test]
    fn a_host_with_no_reading_since_its_worker_registered_starts_no_build() {
        let slots = Arc::new(BuildSlots::new(2));
        slots.set_gauges(Some(reading(1_000, 5)));
        slots.await_gauges();
        assert!(slots.unread());
        assert_eq!(
            slots.take("b1", Duration::ZERO, &need("small", 0, 0)),
            Err(HeldBack::Unread)
        );
        let waiting = {
            let slots = slots.clone();
            std::thread::spawn(move || slots.take("b2", FOREVER, &need("small", 0, 0)))
        };
        slots.until_queued(1);
        slots.set_gauges(Some(reading(20_000, 100)));
        assert_eq!(waiting.join().unwrap(), Ok(1));
        assert!(!slots.unread());
    }

    /// A build found again after a restart keeps its repo and its promises:
    /// the repo's ceiling and the host's memory count it.
    #[test]
    fn a_reserved_build_keeps_its_repo_ceiling_and_memory_promise() {
        let slots = BuildSlots::new(2);
        slots.set_gauges(Some(reading(12_000, 100)));
        let large = Need {
            builds: Some(1),
            ..need("large", 8_000, 0)
        };
        slots.reserve_with("l1", None, large.clone());
        assert!(matches!(
            slots.take("l2", Duration::ZERO, &large),
            Err(HeldBack::RepoFull { builds: 1, .. })
        ));
        // 12 GB, less the 8 GB promised, is under 2 GB and the 3 GB floor.
        assert!(matches!(
            slots.take("s1", Duration::ZERO, &need("small", 2_000, 0)),
            Err(HeldBack::Memory { .. })
        ));
        slots.free_key("l1");
        assert_eq!(
            slots.take("s1", Duration::ZERO, &need("small", 2_000, 0)),
            Ok(1)
        );
    }

    #[test]
    fn a_host_past_a_guard_starts_no_build_and_notes_the_ticket() {
        let slots = BuildSlots::new(2);
        slots.set_gauges(Some(reading(20_000, 10)));
        assert!(matches!(
            slots.take("b1", Duration::ZERO, &need("small", 0, 0)),
            Err(HeldBack::Guard {
                limit: Limit::Disk,
                ..
            })
        ));
        assert_eq!(
            slots.guarded(Limit::Disk),
            Some(BTreeSet::from([TicketId(1)]))
        );
        assert_eq!(slots.guarded(Limit::Memory), None);
        slots.set_gauges(Some(reading(20_000, 30)));
        assert_eq!(
            slots.take("b1", Duration::ZERO, &need("small", 0, 0)),
            Ok(1)
        );
    }

    /// A store holding `count` tickets, each claimed by the gate's holder a
    /// minute after the one before, so the first has the earliest claim.
    fn claimed(count: usize) -> (Store, Vec<TicketId>) {
        let (store, clock) = store();
        let ids = (0..count)
            .map(|n| {
                clock.advance(Duration::from_secs(60));
                let id = ticket(&store, &format!("t{n}"), &[]).id;
                store.claim(id, HOLDER, LEASE).unwrap();
                id
            })
            .collect();
        (store, ids)
    }

    fn model_job(ticket: TicketId) -> JobSpec {
        JobSpec {
            models: None,
            ticket,
            ..spec(JobKind::Build)
        }
    }

    /// Start `ticket`'s build under the key `b<ticket>`: `true` if it got a
    /// job slot, `false` if it was held for one.
    fn try_job(gate: &Gated, ticket: TicketId) -> bool {
        match gate.start(&format!("b{}", ticket.0), &model_job(ticket)) {
            Ok(_) => true,
            Err(PortError::RateLimited { port, .. }) => {
                assert_eq!(port, "yardd");
                false
            }
            Err(error) => panic!("{error:?}"),
        }
    }

    fn other_job() -> JobAsk {
        JobAsk {
            ticket: None,
            repo: "example/other".to_string(),
            fix: false,
        }
    }

    #[test]
    fn a_model_job_over_the_job_cap_is_held_and_a_check_takes_no_job_slot() {
        let jobs = Held::default();
        let slots = BuildSlots::new(9);
        slots.set_job_caps(Some(1), Some(1));
        let (store, ids) = claimed(1);
        let gate = gate(&jobs, &slots, &store, FOREVER);

        assert!(try_job(&gate, ids[0]));
        assert_eq!(slots.jobs_in_use(), 1);
        // A second model job is held at once, not queued: the pass ends as a
        // wait on yardd and nothing starts.
        let review = JobSpec {
            models: None,
            ticket: ids[0],
            ..spec(JobKind::Review)
        };
        match gate.start("r1", &review) {
            Err(PortError::RateLimited { port, message, .. }) => {
                assert_eq!(port, "yardd");
                assert!(message.contains("1 of 1 job slots"), "{message}");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(jobs.running.load(Ordering::SeqCst), 1);
        // A check takes a build slot and no job slot; the model job took
        // no build slot.
        let check = JobSpec {
            models: None,
            ticket: ids[0],
            ..spec(JobKind::Check)
        };
        gate.start("c1", &check).unwrap();
        assert_eq!(slots.in_use(), 1);
        assert_eq!(slots.jobs_in_use(), 1);
        // The job's end frees its job slot.
        jobs.end("b1");
        gate.wait(&JobHandle("b1".to_string())).unwrap();
        assert_eq!(slots.jobs_in_use(), 0);
        assert!(try_job(&gate, ids[0]));
    }

    #[test]
    fn a_free_job_slot_goes_by_effective_priority_then_the_earlier_claim() {
        let jobs = Held::default();
        let slots = BuildSlots::new(9);
        slots.set_job_caps(Some(1), Some(1));
        let (store, ids) = claimed(3);
        let [first, second, urgent] = [ids[0], ids[1], ids[2]];
        // Claimed last, but urgent.
        store
            .set_priority(
                urgent,
                crate::types::Priority::Urgent,
                "surveyor",
                Some("a user is down"),
            )
            .unwrap();
        let gate = gate(&jobs, &slots, &store, FOREVER);
        slots.reserve_job("x", None, other_job());
        for ticket in [second, first, urgent] {
            assert!(!try_job(&gate, ticket));
        }

        slots.free_key("x");
        assert!(
            !try_job(&gate, first),
            "the slot is kept for the urgent one"
        );
        assert!(!try_job(&gate, second));
        assert!(try_job(&gate, urgent));

        slots.free_key(&format!("b{}", urgent.0));
        assert!(
            !try_job(&gate, second),
            "the slot is kept for the earlier claim"
        );
        assert!(try_job(&gate, first));
    }

    #[test]
    fn a_red_mains_fix_may_run_over_the_role_cap_one_per_repo_under_the_ceiling() {
        let jobs = Held::default();
        let slots = BuildSlots::new(9);
        slots.set_job_caps(Some(1), Some(2));
        let (store, ids) = claimed(4);
        let [running, urgent, fix, second_fix] = [ids[0], ids[1], ids[2], ids[3]];
        store
            .set_priority(
                urgent,
                crate::types::Priority::Urgent,
                "surveyor",
                Some("a user is down"),
            )
            .unwrap();
        for id in [fix, second_fix] {
            store
                .set_fixes_main(id, true, "surveyor", Some("main is red"))
                .unwrap();
        }
        store.record_main("example/widgets", true).unwrap();
        let gate = gate(&jobs, &slots, &store, FOREVER);

        assert!(try_job(&gate, running));
        assert!(!try_job(&gate, urgent));
        assert!(try_job(&gate, fix), "the fix runs over the role's cap");
        assert_eq!(slots.jobs_in_use(), 2);
        assert!(!try_job(&gate, second_fix), "one fix per repo");
    }

    #[test]
    fn a_held_release_on_a_green_main_gives_no_fix_first_claim_on_slots() {
        let (store, ids) = claimed(1);
        let fix = ids[0];
        store
            .set_fixes_main(fix, true, "surveyor", Some("main is red"))
            .unwrap();
        let repo = store.ticket(fix).unwrap().repo;
        store
            .condition_open(&crate::store::release_condition(&repo), None)
            .unwrap();
        assert!(
            !fixes_red_main(&store, fix),
            "a release is held, main is green"
        );
        store.record_main(&repo, true).unwrap();
        assert!(fixes_red_main(&store, fix));
    }

    #[test]
    fn at_the_ceiling_a_red_mains_fix_takes_the_next_slot_ahead_of_an_older_urgent_ticket() {
        let jobs = Held::default();
        let slots = BuildSlots::new(9);
        slots.set_job_caps(Some(1), Some(1));
        let (store, ids) = claimed(2);
        let [urgent, fix] = [ids[0], ids[1]];
        store
            .set_priority(
                urgent,
                crate::types::Priority::Urgent,
                "surveyor",
                Some("a user is down"),
            )
            .unwrap();
        store
            .set_fixes_main(fix, true, "surveyor", Some("main is red"))
            .unwrap();
        store.record_main("example/widgets", true).unwrap();
        let gate = gate(&jobs, &slots, &store, FOREVER);
        slots.reserve_job("x", None, other_job());
        assert!(!try_job(&gate, urgent));
        assert!(!try_job(&gate, fix), "the ceiling holds a fix too");

        slots.free_key("x");
        assert!(!try_job(&gate, urgent));
        assert!(try_job(&gate, fix));
    }

    #[test]
    fn with_main_green_the_fixes_main_mark_changes_nothing() {
        let jobs = Held::default();
        let slots = BuildSlots::new(9);
        slots.set_job_caps(Some(1), Some(2));
        let (store, ids) = claimed(3);
        let [running, urgent, fix] = [ids[0], ids[1], ids[2]];
        store
            .set_priority(
                urgent,
                crate::types::Priority::Urgent,
                "surveyor",
                Some("a user is down"),
            )
            .unwrap();
        store
            .set_fixes_main(fix, true, "surveyor", Some("main is red"))
            .unwrap();
        store.record_main("example/widgets", false).unwrap();
        let gate = gate(&jobs, &slots, &store, FOREVER);

        assert!(try_job(&gate, running));
        assert!(!try_job(&gate, fix), "no run over the cap");
        assert!(!try_job(&gate, urgent));
        slots.free_key(&format!("b{}", running.0));
        assert!(!try_job(&gate, fix), "the urgent ticket goes first");
        assert!(try_job(&gate, urgent));
    }

    #[test]
    fn a_reserved_job_holds_the_job_cap_until_its_job_ends_or_is_stopped() {
        let jobs = Held::default();
        let slots = BuildSlots::new(9);
        slots.set_job_caps(Some(1), Some(1));
        let (store, ids) = claimed(1);
        let gate = gate(&jobs, &slots, &store, FOREVER);
        // A pending job found at restart, with no handle yet.
        slots.reserve_job("p0", None, other_job());
        assert!(!try_job(&gate, ids[0]));
        gate.stop("p0").unwrap();
        assert_eq!(slots.jobs_in_use(), 0);
        assert!(try_job(&gate, ids[0]));
    }

    #[test]
    fn a_roles_activation_starts_with_the_job_cap_full_and_takes_no_slot() {
        let jobs = Held::default();
        let slots = BuildSlots::new(1);
        slots.set_job_caps(Some(1), Some(1));
        slots.reserve_job("x", None, other_job());
        let (store, ids) = claimed(1);
        let gate = gate(&jobs, &slots, &store, FOREVER);
        let activation = JobSpec {
            models: None,
            ticket: ids[0],
            ..spec(JobKind::Activation)
        };
        gate.start("a1", &activation).unwrap();
        assert_eq!(jobs.running.load(Ordering::SeqCst), 1);
        assert_eq!(slots.jobs_in_use(), 1);
        assert_eq!(slots.in_use(), 0);
    }

    /// D-340-1: the console's summary is outside the job cap, as a role's
    /// activation is. It starts with the cap full and takes no slot of any
    /// kind, and the ticket jobs' count does not move.
    #[test]
    fn a_summarise_job_starts_with_the_job_cap_full_and_takes_no_slot() {
        let jobs = Held::default();
        let slots = BuildSlots::new(1);
        slots.set_job_caps(Some(1), Some(1));
        slots.reserve_job("x", None, other_job());
        let (store, ids) = claimed(1);
        let gate = gate(&jobs, &slots, &store, FOREVER);
        let summary = JobSpec {
            models: None,
            ticket: ids[0],
            ..spec(JobKind::Summarise)
        };
        gate.start("s1", &summary).unwrap();
        assert_eq!(jobs.running.load(Ordering::SeqCst), 1);
        assert_eq!(slots.jobs_in_use(), 1, "the one held by x, unchanged");
        assert_eq!(slots.in_use(), 0);
        // And it is not held behind a ticket's job that waits for the slot.
        assert!(!try_job(&gate, ids[0]));
        gate.start("s2", &summary).unwrap();
        assert_eq!(jobs.running.load(Ordering::SeqCst), 2);
        assert_eq!(slots.jobs_in_use(), 1);
    }

    /// A launch whose call failed with the connection may have reached the
    /// worker. It keeps its job slot until the host registers again: listed,
    /// it is a job and keeps the slot; not listed, it never started and the
    /// slot is freed.
    #[test]
    fn a_launch_lost_with_the_connection_keeps_its_job_slot_until_the_host_registers() {
        let jobs = Held::default();
        let slots = BuildSlots::new(9);
        slots.set_job_caps(Some(1), Some(1));
        let (store, ids) = claimed(2);
        let gate = gate(&jobs, &slots, &store, FOREVER);
        jobs.down.store(true, Ordering::SeqCst);
        let key = format!("b{}", ids[0].0);
        match gate.start(&key, &model_job(ids[0])) {
            Err(PortError::HostDown { .. }) => {}
            other => panic!("{other:?}"),
        }
        assert_eq!(slots.jobs_in_use(), 1, "kept: the job may run on");
        jobs.down.store(false, Ordering::SeqCst);
        assert!(!try_job(&gate, ids[1]), "nothing starts beside it");

        // The host registers again and lists no such job.
        slots.reconcile_jobs(&[]);
        assert_eq!(slots.jobs_in_use(), 0);
        assert!(try_job(&gate, ids[1]));

        // Another launch lost; this time the host lists the job.
        slots.free_key(&format!("b{}", ids[1].0));
        jobs.down.store(true, Ordering::SeqCst);
        assert!(gate.start(&key, &model_job(ids[0])).is_err());
        assert_eq!(slots.jobs_in_use(), 1);
        slots.reconcile_jobs(&[(key.clone(), false)]);
        assert_eq!(slots.jobs_in_use(), 1, "a listed job keeps its slot");
        // Once reconciled it is an ordinary job: its end frees the slot.
        slots.free_handle(&JobHandle(key));
        assert_eq!(slots.jobs_in_use(), 0);
    }

    /// A slot is a build, not a session (D-178-2): a build job starts
    /// while every build slot is held, and takes none.
    #[test]
    fn a_build_job_starts_while_every_build_slot_is_held() {
        let jobs = Held::default();
        let slots = BuildSlots::new(1);
        slots.set_job_caps(Some(1), Some(1));
        slots.reserve("held-build", None);
        let (store, ids) = claimed(1);
        let gate = gate(&jobs, &slots, &store, Duration::ZERO);
        assert!(try_job(&gate, ids[0]));
        assert_eq!((slots.in_use(), slots.jobs_in_use()), (1, 1));
        assert_eq!(gate.slot(&format!("b{}", ids[0].0)), None);
    }

    /// A waiter whose priority changed is ranked as it stands now.
    #[test]
    fn a_waiter_ranked_by_a_priority_it_no_longer_has_is_ranked_afresh() {
        let jobs = Held::default();
        let slots = BuildSlots::new(9);
        slots.set_job_caps(Some(1), Some(1));
        let (store, ids) = claimed(2);
        let [first, second] = [ids[0], ids[1]];
        store
            .set_priority(
                first,
                crate::types::Priority::Urgent,
                "surveyor",
                Some("a user is down"),
            )
            .unwrap();
        let gate = gate(&jobs, &slots, &store, FOREVER);
        slots.reserve_job("x", None, other_job());
        assert!(!try_job(&gate, first));
        assert!(!try_job(&gate, second));
        slots.free_key("x");
        // The first ticket is lowered: the second, normal, now ranks ahead.
        store
            .set_priority(first, crate::types::Priority::Low, "surveyor", None)
            .unwrap();
        assert!(try_job(&gate, second));
    }

    /// The gate's brake uses the factor the pass began with: a ticket at 2.5
    /// times the median starts under the default 8 and is stopped under 2,
    /// with the 2 in `spend.stopped`.
    #[test]
    fn the_gate_brakes_by_the_spend_factor_it_was_given() {
        use crate::ports::job_runner::JobState;
        use crate::ports::job_runner::Usage;
        let jobs = Held::default();
        let slots = BuildSlots::new(9);
        let (store, ids) = claimed(5);
        let spend = |id: TicketId, cost: f64| {
            let run = store.start_run(id, "lane-host").unwrap();
            let job = store.new_job(run, id, JobKind::Build).unwrap();
            let model = crate::ports::job_runner::JobModel::of("example/large", "example");
            store
                .set_job_model(job.id, &model, crate::types::Tier::Normal)
                .unwrap();
            store.set_job_handle(job.id, "job").unwrap();
            let usage = Usage {
                cost_usd: Some(cost),
                cost_estimated: Some(false),
                ..Usage::default()
            };
            store
                .finish_job_using(job.id, JobState::Succeeded, "log", Some(100), &usage)
                .unwrap();
            store.end_run(run, "done").unwrap();
        };
        for merged in &ids[..3] {
            spend(*merged, 1.0);
            let merge = serde_json::json!({"pr": 1, "commit": "m"});
            store.append_event(*merged, "merge.done", &merge).unwrap();
            store.close_ticket(*merged).unwrap();
        }
        let costly = ids[3];
        spend(costly, 2.5);
        let default = gate(&jobs, &slots, &store, FOREVER);
        assert!(try_job(&default, costly), "8 times $1 lets $2.5 start");

        let tight = Gated {
            spend_factor: 2,
            ..gate(&jobs, &slots, &store, FOREVER)
        };
        let error = tight
            .start("again", &model_job(costly))
            .expect_err("2 times $1 stops $2.5");
        assert!(format!("{error:?}").contains("spend brake"), "{error:?}");
        let events = store.events(costly).unwrap();
        let stop = events.iter().rev().find(|e| e.name == "spend.stopped");
        assert_eq!(stop.map(|e| e.payload["factor"].clone()), Some(2.into()));
    }

    /// With `wait_secs = 0` a refused job asks again at once; its place does
    /// not end by a clock (D-340-2). The slot frees, the normal ticket asks
    /// first and is refused, and the urgent one gets it.
    #[test]
    fn a_refused_waiter_keeps_its_place_with_a_zero_retry() {
        let jobs = Held::default();
        let slots = BuildSlots::new(9);
        slots.set_job_caps(Some(1), Some(1));
        let (store, ids) = claimed(2);
        let [normal, urgent] = [ids[0], ids[1]];
        store
            .set_priority(
                urgent,
                crate::types::Priority::Urgent,
                "surveyor",
                Some("a user is down"),
            )
            .unwrap();
        let gate = Gated {
            spend_factor: crate::config::Limits::DEFAULT.spend_factor,
            retry: Duration::ZERO,
            ..gate(&jobs, &slots, &store, FOREVER)
        };
        slots.reserve_job("x", None, other_job());
        assert!(!try_job(&gate, normal));
        assert!(!try_job(&gate, urgent));
        // Each pass ended with its job refused: both keep their places.
        slots.end_pass(normal);
        slots.end_pass(urgent);
        assert_eq!(slots.job_waiting().len(), 2);
        slots.free_key("x");
        assert!(!try_job(&gate, normal), "kept for the urgent ticket");
        assert!(try_job(&gate, urgent));
    }

    /// A pass that ends without asking again (the ticket parked, was held,
    /// lost its lane or closed) ends the ticket's wait, so it never keeps a
    /// slot from a ticket that will ask.
    #[test]
    fn a_waiter_whose_pass_ended_without_asking_again_keeps_no_slot() {
        let jobs = Held::default();
        let slots = BuildSlots::new(9);
        slots.set_job_caps(Some(1), Some(1));
        let (store, ids) = claimed(2);
        let [first, second] = [ids[0], ids[1]];
        let gate = gate(&jobs, &slots, &store, FOREVER);
        slots.reserve_job("x", None, other_job());
        assert!(!try_job(&gate, first));
        assert!(!try_job(&gate, second));
        slots.end_pass(first);
        slots.end_pass(second);
        slots.free_key("x");
        assert_eq!(slots.job_waiting().len(), 2);
        // The first ticket's next pass parks without asking.
        slots.end_pass(first);
        assert_eq!(slots.job_waiting(), vec![second]);
        assert!(try_job(&gate, second));
    }

    /// `yardd` keeps the waiting set in memory: after a restart it is empty
    /// and the first ticket to ask gets the free slot, though a ticket ranked
    /// above it has not yet asked (D-340-2).
    #[test]
    fn after_a_restart_the_first_to_ask_gets_the_free_slot() {
        let jobs = Held::default();
        let (store, ids) = claimed(2);
        let [older, urgent] = [ids[0], ids[1]];
        store
            .set_priority(
                urgent,
                crate::types::Priority::Urgent,
                "surveyor",
                Some("a user is down"),
            )
            .unwrap();
        let slots = BuildSlots::new(9);
        slots.set_job_caps(Some(1), Some(1));
        let gate = gate(&jobs, &slots, &store, FOREVER);
        assert!(slots.job_waiting().is_empty());
        assert!(try_job(&gate, older), "the first to ask takes the slot");
        assert!(!try_job(&gate, urgent));
    }

    /// A check starts with the host's build cap in effect, which its runner
    /// divides the cores by (repos.md section 5).
    #[test]
    fn a_check_starts_with_the_build_cap_in_effect() {
        let jobs = Held::default();
        let slots = BuildSlots::new(5);
        let (store, ids) = claimed(1);
        let gate = gate(&jobs, &slots, &store, Duration::ZERO);
        let check = JobSpec {
            models: None,
            ticket: ids[0],
            ..spec(JobKind::Check)
        };
        gate.start("c1", &check).unwrap();
        assert_eq!(*jobs.builds.lock().unwrap(), [Some(5)]);
    }

    /// A check takes no job slot, so its ticket is not waiting for one.
    #[test]
    fn a_check_keeps_no_job_slot_from_a_lower_ticket() {
        let jobs = Held::default();
        let slots = BuildSlots::new(9);
        slots.set_job_caps(Some(1), Some(1));
        let (store, ids) = claimed(2);
        let [first, second] = [ids[0], ids[1]];
        let gate = gate(&jobs, &slots, &store, Duration::ZERO);
        slots.reserve_job("x", None, other_job());
        assert!(!try_job(&gate, first));
        slots.free_key("x");
        let check = JobSpec {
            models: None,
            ticket: first,
            ..spec(JobKind::Check)
        };
        gate.start("c1", &check).unwrap();
        assert!(slots.job_waiting().is_empty());
        let review = JobSpec {
            models: None,
            ticket: second,
            ..spec(JobKind::Review)
        };
        gate.start("r2", &review).unwrap();
    }

    /// A waiter whose ticket was stopped does not keep a free slot from a
    /// ticket that may take it, for the interval it would otherwise stay.
    #[test]
    fn a_waiter_whose_ticket_was_stopped_keeps_no_slot() {
        let jobs = Held::default();
        let slots = BuildSlots::new(9);
        slots.set_job_caps(Some(1), Some(1));
        let (store, ids) = claimed(2);
        let [first, second] = [ids[0], ids[1]];
        let gate = gate(&jobs, &slots, &store, FOREVER);
        slots.reserve_job("x", None, other_job());
        assert!(!try_job(&gate, first));
        assert!(!try_job(&gate, second));
        slots.free_key("x");
        assert!(!try_job(&gate, second), "kept for the earlier claim");
        // The owner stops the first ticket: its rank no longer counts.
        store
            .append_event(
                first,
                "parked",
                &serde_json::json!({"reason": "stopped", "step": "build", "seen": "", "logs": []}),
            )
            .unwrap();
        assert!(try_job(&gate, second));
    }

    /// A waiter that lost its claim, or was held, will not ask for a slot
    /// until its lane is taken anew: an urgent one does not keep a free slot
    /// from a ticket that will (D-340-2).
    #[test]
    fn a_waiter_that_lost_its_lane_or_was_held_keeps_no_slot() {
        for held in [false, true] {
            let jobs = Held::default();
            let slots = BuildSlots::new(9);
            slots.set_job_caps(Some(1), Some(1));
            let (store, ids) = claimed(2);
            let [urgent, normal] = [ids[0], ids[1]];
            store
                .set_priority(
                    urgent,
                    crate::types::Priority::Urgent,
                    "surveyor",
                    Some("a user is down"),
                )
                .unwrap();
            let gate = gate(&jobs, &slots, &store, FOREVER);
            slots.reserve_job("x", None, other_job());
            assert!(!try_job(&gate, urgent));
            assert!(!try_job(&gate, normal));
            slots.end_pass(urgent);
            slots.end_pass(normal);
            slots.free_key("x");
            assert!(!try_job(&gate, normal), "kept for the urgent ticket");
            slots.end_pass(normal);

            // The urgent ticket's claim lapses, and it may then be held.
            store.release_claim(urgent, HOLDER).unwrap();
            if held {
                store.hold(urgent, &crate::store::Hold::Sighting).unwrap();
            }
            assert!(try_job(&gate, normal), "held = {held}");
        }
    }

    /// Routes a job as the review router does: review trust is read as the
    /// launch is made, and the launch is refused when it differs from the
    /// route the gate counted the job on. A trust-on may come first.
    struct Routing<'a> {
        held: &'a Held,
        store: &'a Store,
        /// Turn trust on as the launch is made, as a `trust-on` between the
        /// gate's read and the router's.
        flips: AtomicBool,
    }

    impl JobRunner for Routing<'_> {
        fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
            self.held.start(key, spec)
        }
        fn start_routed(
            &self,
            key: &str,
            spec: &JobSpec,
            expect: Option<bool>,
        ) -> Result<JobHandle, PortError> {
            if self.flips.swap(false, Ordering::SeqCst) {
                self.store.trust_reviews("admin").unwrap();
            }
            let review = self.store.review_trusted().unwrap();
            if expect.is_some_and(|expected| expected != review) {
                return Err(PortError::RateLimited {
                    port: "yardd",
                    wait: Duration::ZERO,
                    message: crate::ports::job_runner::remote::REROUTED.to_string(),
                    held_by: HeldBy::Port,
                });
            }
            self.start(key, spec)
        }
        fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
            self.held.find(key)
        }
        fn stop(&self, key: &str) -> Result<(), PortError> {
            self.held.stop(key)
        }
        fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
            self.held.wait(job)
        }
        fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
            self.held.result(job)
        }
    }

    /// The gate counts a review's slot on the host the router sends it to,
    /// or the job does not start. When trust turns on between the gate's
    /// read and the router's, the lane host's slot is freed and nothing
    /// runs on the review worker over its cap; the next try counts the job
    /// on the review worker and holds to its cap.
    #[test]
    fn a_review_whose_route_changed_after_the_gate_starts_nothing_and_counts_on_the_next_try() {
        let jobs = Held::default();
        let slots = BuildSlots::new(9);
        let review = BuildSlots::new(0);
        slots.set_job_caps(Some(1), Some(1));
        // The review worker's job cap is full.
        review.set_job_caps(Some(0), Some(0));
        let (store, ids) = claimed(1);
        let ticket = ids[0];
        let routing = Routing {
            held: &jobs,
            store: &store,
            flips: AtomicBool::new(true),
        };
        let gated = Gated {
            jobs: &routing,
            review_slots: Some(&review),
            ..gate(&jobs, &slots, &store, FOREVER)
        };
        let run = store.start_run(ticket, "lane-host").unwrap();
        let job = store.new_job(run, ticket, JobKind::Review).unwrap();
        let spec = JobSpec {
            models: None,
            ticket,
            ..spec(JobKind::Review)
        };
        // Trust read off at the gate, on at the router: refused, and the
        // lane host's slot is not held.
        match gated.start(&job.key, &spec) {
            Err(PortError::RateLimited { message, wait, .. }) => {
                assert_eq!(message, crate::ports::job_runner::remote::REROUTED);
                assert_eq!(wait, Duration::from_secs(60));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(jobs.running.load(Ordering::SeqCst), 0);
        assert_eq!(slots.jobs_in_use(), 0);
        assert_eq!(review.jobs_in_use(), 0);
        // Trust is on at the gate now: the review worker's full cap holds
        // the job, and nothing starts there.
        // The pool that refused is the review worker's, and the wait names it.
        match gated.start(&job.key, &spec) {
            Err(PortError::RateLimited {
                held_by: HeldBy::JobCap { host, .. },
                ..
            }) => assert_eq!(host, crate::store::REVIEW_WORKER),
            other => panic!("{other:?}"),
        }
        assert_eq!(jobs.running.load(Ordering::SeqCst), 0);
        // With room, it is counted on the review worker alone.
        review.set_job_caps(Some(1), Some(1));
        gated.start(&job.key, &spec).unwrap();
        assert_eq!(review.jobs_in_use(), 1);
        assert_eq!(slots.jobs_in_use(), 0);
    }

    /// What held `ticket`'s build when its start was refused.
    fn held_by(gate: &Gated, key: &str, kind: JobKind, ticket: TicketId) -> HeldBy {
        match gate.start(
            key,
            &JobSpec {
                models: None,
                ticket,
                ..spec(kind)
            },
        ) {
            Err(PortError::RateLimited { held_by, .. }) => held_by,
            other => panic!("{other:?}"),
        }
    }

    /// worker.md 6b: each hold of a build is one cause word, a wait row's
    /// `cause`. The match names every variant, so a new one needs its word.
    #[test]
    fn every_hold_of_a_build_names_its_cause() {
        let word = |held: &HeldBack| match held {
            HeldBack::Full
            | HeldBack::RepoFull { .. }
            | HeldBack::Guard { .. }
            | HeldBack::Unread
            | HeldBack::Clearing { .. }
            | HeldBack::Unkept { .. }
            | HeldBack::Memory { .. }
            | HeldBack::Disk { .. }
            | HeldBack::Spacing { .. }
            | HeldBack::MainFix { .. } => held.cause(),
        };
        let held =
            |slots: &BuildSlots, need: &Need| slots.take("b", Duration::ZERO, need).unwrap_err();
        let mut words = Vec::new();

        let slots = BuildSlots::new(1);
        slots.reserve("x", None);
        words.push(word(&held(&slots, &need("small", 0, 0))));
        let slots = BuildSlots::new(2);
        let one = Need {
            builds: Some(1),
            ..need("large", 0, 0)
        };
        slots.reserve_with("l1", None, one.clone());
        words.push(word(&held(&slots, &one)));
        let slots = BuildSlots::new(2);
        slots.set_gauges(Some(reading(20_000, 100)));
        slots.await_gauges();
        words.push(word(&held(&slots, &need("small", 0, 0))));
        for (mem, disk, need) in [
            (20_000, 10, need("small", 0, 0)),
            (2_000, 100, need("small", 0, 0)),
            (6_000, 100, need("big", 8_000, 0)),
            (20_000, 50, need("big", 0, 57)),
        ] {
            let slots = BuildSlots::new(2);
            slots.set_gauges(Some(reading(mem, disk)));
            words.push(word(&held(&slots, &need)));
        }
        assert_eq!(
            words,
            [
                "full",
                "repo_full",
                "unread",
                "guard_disk",
                "guard_memory",
                "memory",
                "disk"
            ]
        );
    }

    /// A build that waits is noted again when what holds it changes (the
    /// guard from disk to memory, then the memory a build needs), and not
    /// when only the figures change.
    #[test]
    fn a_waiting_build_is_noted_on_each_new_cause_and_not_on_new_figures() {
        let slots = Arc::new(BuildSlots::new(2));
        slots.set_gauges(Some(reading(20_000, 10)));
        let (tell, told) = std::sync::mpsc::channel();
        let waiting = {
            let slots = slots.clone();
            std::thread::spawn(move || {
                let noted = |why: &HeldBack| tell.send(why.cause()).unwrap();
                slots.take_noting("b", FOREVER, &need("big", 8_000, 0), &noted)
            })
        };
        assert_eq!(told.recv().unwrap(), "guard_disk");
        slots.set_gauges(Some(reading(2_000, 100)));
        assert_eq!(told.recv().unwrap(), "guard_memory");
        slots.set_gauges(Some(reading(6_000, 100)));
        assert_eq!(told.recv().unwrap(), "memory");
        slots.set_gauges(Some(reading(7_000, 100)));
        slots.set_gauges(Some(reading(20_000, 100)));
        assert_eq!(waiting.join().unwrap(), Ok(1));
        assert_eq!(told.try_iter().collect::<Vec<_>>(), Vec::<&str>::new());
    }

    /// order.md, Amendment 2026-12-12: a red main's fix takes the next free
    /// slot ahead of a build without the mark that waited longer; the other
    /// waits as `main_fix` and takes the slot after it. A fix the host does
    /// not fit holds nobody back.
    #[test]
    fn a_red_mains_fix_takes_the_next_free_slot_first() {
        let slots = Arc::new(BuildSlots::new(1));
        slots.reserve("x", None);
        let (tell, told) = std::sync::mpsc::channel();
        let plain = {
            let (slots, tell) = (slots.clone(), tell.clone());
            std::thread::spawn(move || {
                let noted = |why: &HeldBack| tell.send(("plain", why.cause())).unwrap();
                let got = slots.take_noting("plain", FOREVER, &need("small", 0, 0), &noted);
                tell.send(("plain", "took")).unwrap();
                got
            })
        };
        assert_eq!(told.recv().unwrap(), ("plain", "full"));
        let fix = Need {
            fix: true,
            ticket: Some(TicketId(2)),
            ..need("small", 0, 0)
        };
        let fixing = {
            let (slots, tell) = (slots.clone(), tell.clone());
            std::thread::spawn(move || {
                let noted = |why: &HeldBack| tell.send(("fix", why.cause())).unwrap();
                let got = slots.take_noting("fix", FOREVER, &fix, &noted);
                tell.send(("fix", "took")).unwrap();
                got
            })
        };
        assert_eq!(told.recv().unwrap(), ("fix", "full"));
        slots.free_key("x");
        let mut seen = Vec::new();
        while seen.last() != Some(&("fix", "took")) {
            seen.push(told.recv().unwrap());
        }
        assert!(!seen.contains(&("plain", "took")), "{seen:?}");
        assert_eq!(fixing.join().unwrap(), Ok(1));
        slots.free_key("fix");
        assert_eq!(plain.join().unwrap(), Ok(1));

        // A fix held by its repo's ceiling does not hold back another repo.
        let slots = BuildSlots::new(2);
        let ceiling = Need {
            builds: Some(1),
            fix: true,
            ..need("large", 0, 0)
        };
        slots.reserve_with("l1", None, ceiling.clone());
        let waiting = Arc::new(slots);
        let fixing = {
            let slots = waiting.clone();
            std::thread::spawn(move || slots.take("fix", Duration::from_millis(300), &ceiling))
        };
        waiting.until(|taken| taken.fixes.contains_key("fix"));
        assert_eq!(
            waiting.take("small", Duration::ZERO, &need("small", 0, 0)),
            Ok(2)
        );
        assert!(fixing.join().unwrap().is_err());
    }

    /// A check held for a build slot waits as `build_slot` on the pass's
    /// host, holding a lane, with the cause; a new cause splits the row, and
    /// the job's start ends it. Build and fix jobs take no build slot.
    #[test]
    fn a_job_held_for_a_build_slot_waits_as_build_slot_with_its_cause() {
        let kind = JobKind::Check;
        let jobs = Held::default();
        let slots = BuildSlots::new(1);
        let (store, clock) = store();
        store.start_yardd_run().unwrap();
        store.yardd_ticked().unwrap();
        let id = ticket(&store, "t", &[]).id;
        store.claim(id, HOLDER, LEASE).unwrap();
        let gate = gate(&jobs, &slots, &store, Duration::ZERO);

        slots.reserve("x", None);
        assert!(matches!(
            held_by(&gate, "k", kind, id),
            HeldBy::BuildSlot { cause: "full", .. }
        ));
        let open = store.open_wait(id).unwrap().unwrap();
        assert_eq!(open.reason, "build_slot", "{kind}");
        assert_eq!(open.cause.as_deref(), Some("full"));
        assert_eq!(open.host.as_deref(), Some("h"));
        assert!(open.holds_lane);

        clock.advance(Duration::from_secs(60));
        slots.free_key("x");
        slots.set_gauges(Some(reading(20_000, 10)));
        assert!(matches!(
            held_by(&gate, "k", kind, id),
            HeldBy::BuildSlot {
                cause: "guard_disk",
                ..
            }
        ));
        let rows = store.wait_rows(id).unwrap();
        let causes: Vec<_> = rows.iter().map(|row| row.cause.as_deref()).collect();
        assert_eq!(causes, [Some("full"), Some("guard_disk")], "{kind}");

        slots.set_gauges(Some(reading(20_000, 100)));
        gate.start(
            "k",
            &JobSpec {
                models: None,
                ticket: id,
                ..spec(kind)
            },
        )
        .unwrap();
        assert_eq!(store.open_wait(id).unwrap(), None, "{kind}");
    }

    /// worker.md 6b: a job slot kept for a ticket ahead names it and the
    /// first key it is ahead on; a full cap names none. The slot goes by
    /// claim, not by placement: here the order of the two differs.
    #[test]
    fn a_job_slot_kept_for_a_ticket_ahead_names_it_and_the_key() {
        let jobs = Held::default();
        let slots = BuildSlots::new(9);
        slots.set_job_caps(Some(1), Some(1));
        let (store, ids) = claimed(3);
        let [first, second, urgent] = [ids[0], ids[1], ids[2]];
        // Placed in the other order to their claims.
        for id in [urgent, second, first] {
            store
                .append_event(
                    id,
                    crate::dispatcher::PLACED,
                    &serde_json::json!({ "host": "h" }),
                )
                .unwrap();
        }
        store
            .set_priority(
                urgent,
                crate::types::Priority::Urgent,
                "surveyor",
                Some("a user is down"),
            )
            .unwrap();
        let gate = gate(&jobs, &slots, &store, FOREVER);
        slots.reserve_job("x", None, other_job());
        let full = HeldBy::JobCap {
            ahead: None,
            placed: true,
            host: "h".to_string(),
        };
        for ticket in [second, first, urgent] {
            assert_eq!(
                held_by(&gate, &format!("b{}", ticket.0), JobKind::Build, ticket),
                full
            );
        }

        slots.free_key("x");
        assert_eq!(
            held_by(&gate, &format!("b{}", first.0), JobKind::Build, first),
            HeldBy::JobCap {
                ahead: Some((urgent, "priority")),
                placed: true,
                host: "h".to_string(),
            }
        );
        assert!(try_job(&gate, urgent));
        slots.free_key(&format!("b{}", urgent.0));
        assert_eq!(
            held_by(&gate, &format!("b{}", second.0), JobKind::Build, second),
            HeldBy::JobCap {
                ahead: Some((first, "claimed_earlier")),
                placed: true,
                host: "h".to_string(),
            }
        );
    }

    /// The keys a job rank is ahead on, first difference first.
    #[test]
    fn a_job_rank_is_ahead_on_its_first_difference() {
        let base = Rank {
            level: crate::types::Priority::Normal,
            not_fix: true,
            fixes_main_at: None,
            urgent_at: None,
            unclaimed: false,
            claimed_at: Some(crate::types::Timestamp(1)),
            ticket: TicketId(1),
        };
        let behind = Rank {
            ticket: TicketId(2),
            ..base
        };
        let cases = [
            (
                Rank {
                    level: crate::types::Priority::Urgent,
                    claimed_at: Some(crate::types::Timestamp(9)),
                    ..base
                },
                "priority",
            ),
            (
                Rank {
                    not_fix: false,
                    fixes_main_at: Some(crate::types::Timestamp(1)),
                    ..base
                },
                "main_fix",
            ),
            (
                Rank {
                    urgent_at: Some(crate::types::Timestamp(1)),
                    ..base
                },
                "urgent_time",
            ),
            (
                Rank {
                    claimed_at: Some(crate::types::Timestamp(0)),
                    ..base
                },
                "claimed_earlier",
            ),
            (base, "id"),
        ];
        for (ahead, key) in cases {
            assert_eq!(ahead.ahead_on(&behind), key);
        }
    }
    /// worker.md 6b: a slot free in this tick that went to a ticket ahead
    /// explains the refusal of the one that asked after it, though no slot is
    /// free by then. A ticket ranked above the one that took it is not
    /// explained so, and a new tick forgets the grant.
    #[test]
    fn a_slot_taken_in_this_tick_by_a_ticket_ahead_names_it_to_the_one_refused_after() {
        let jobs = Held::default();
        let slots = BuildSlots::new(9);
        slots.set_job_caps(Some(1), Some(1));
        let (store, ids) = claimed(2);
        let [first, urgent] = [ids[0], ids[1]];
        store
            .set_priority(
                urgent,
                crate::types::Priority::Urgent,
                "surveyor",
                Some("a user is down"),
            )
            .unwrap();
        let gate = gate(&jobs, &slots, &store, FOREVER);
        let full = |ahead| HeldBy::JobCap {
            ahead,
            placed: true,
            host: "h".to_string(),
        };
        let key = |ticket: TicketId| format!("b{}", ticket.0);

        // The ticket behind asks first and takes the free slot: the one
        // ahead of it is refused, and no ticket it was outranked by took it.
        assert!(try_job(&gate, first));
        assert_eq!(
            held_by(&gate, &key(urgent), JobKind::Build, urgent),
            full(None)
        );
        // A new tick: the slot comes free, the one ahead takes it, and the
        // other, asking after it, finds the slot gone to a ticket ahead.
        slots.begin_tick();
        slots.free_key(&key(first));
        assert!(try_job(&gate, urgent));
        assert_eq!(
            held_by(&gate, &key(first), JobKind::Build, first),
            full(Some((urgent, "priority")))
        );
        // The next tick the slot was full for all of it.
        slots.begin_tick();
        assert_eq!(
            held_by(&gate, &key(first), JobKind::Build, first),
            full(None)
        );
    }

    /// A job that wraps the one started under a gate, noting what the
    /// ticket's open wait row is as the launch is made.
    struct Peek<'a> {
        held: &'a Held,
        store: &'a Store,
        seen: Mutex<Vec<Option<crate::store::OpenWait>>>,
    }

    impl JobRunner for Peek<'_> {
        fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
            let open = self.store.open_wait(spec.ticket).unwrap();
            self.seen.lock().unwrap().push(open);
            self.held.start(key, spec)
        }
        fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
            self.held.find(key)
        }
        fn stop(&self, key: &str) -> Result<(), PortError> {
            self.held.stop(key)
        }
        fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
            self.held.wait(job)
        }
        fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
            self.held.result(job)
        }
    }

    /// A job that wraps the one started under a gate, noting the `models`
    /// override of each spec it is handed.
    struct SeesModels<'a> {
        held: &'a Held,
        seen: Mutex<Vec<Option<JobKind>>>,
    }

    impl JobRunner for SeesModels<'_> {
        fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
            self.seen.lock().unwrap().push(spec.models);
            self.held.start(key, spec)
        }
        fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
            self.held.find(key)
        }
        fn stop(&self, key: &str) -> Result<(), PortError> {
            self.held.stop(key)
        }
        fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
            self.held.wait(job)
        }
        fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
            self.held.result(job)
        }
    }

    /// A node's `models` override reaches the runner through the gate, so
    /// the job walks the configured list and not its kind's.
    #[test]
    fn the_gate_forwards_a_node_s_models_override_to_the_runner() {
        let held = Held::default();
        let slots = Arc::new(BuildSlots::new(1));
        let (store, _) = store();
        let id = ticket(&store, "t", &[]).id;
        store.claim(id, HOLDER, LEASE).unwrap();
        let peek = SeesModels {
            held: &held,
            seen: Mutex::new(Vec::new()),
        };
        let gated = Gated {
            jobs: &peek,
            ..gate(&held, &slots, &store, FOREVER)
        };
        gated
            .start(
                "k",
                &JobSpec {
                    models: Some(JobKind::Diagnose),
                    ticket: id,
                    ..spec(JobKind::Build)
                },
            )
            .unwrap();
        assert_eq!(
            peek.seen.lock().unwrap().as_slice(),
            [Some(JobKind::Diagnose)]
        );
    }

    /// worker.md 6b: the build slot's row ends when the slot is taken, not
    /// when the launch that follows returns.
    #[test]
    fn the_build_slot_row_ends_when_the_slot_is_taken_not_when_the_launch_returns() {
        let held = Held::default();
        let slots = Arc::new(BuildSlots::new(1));
        slots.reserve("x", None);
        let (store, _) = store();
        store.start_yardd_run().unwrap();
        store.yardd_ticked().unwrap();
        let id = ticket(&store, "t", &[]).id;
        store.claim(id, HOLDER, LEASE).unwrap();
        let peek = Peek {
            held: &held,
            store: &store,
            seen: Mutex::new(Vec::new()),
        };
        let gated = Gated {
            jobs: &peek,
            ..gate(&held, &slots, &store, FOREVER)
        };
        let freer = {
            let slots = slots.clone();
            std::thread::spawn(move || {
                // The start is queued for the slot, so its wait is noted.
                slots.until_queued(1);
                slots.free_key("x");
            })
        };
        gated
            .start(
                "k",
                &JobSpec {
                    models: None,
                    ticket: id,
                    ..spec(JobKind::Check)
                },
            )
            .unwrap();
        freer.join().unwrap();
        let rows = store.wait_rows(id).unwrap();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].reason, "build_slot");
        assert_eq!(
            peek.seen.lock().unwrap().as_slice(),
            [None],
            "the row was over before the launch"
        );
    }

    /// worker.md 6b: a build slot's wait that is noted after its ticket was
    /// blocked, held or parked opens no row; one noted for a ticket that may
    /// wait does.
    #[test]
    fn a_build_slot_wait_noted_for_a_ticket_that_stopped_waiting_opens_no_row() {
        let held = Held::default();
        let slots = Arc::new(BuildSlots::new(1));
        let (store, _) = store();
        store.start_yardd_run().unwrap();
        store.yardd_ticked().unwrap();
        let gated = gate(&held, &slots, &store, FOREVER);
        let blocked = ticket(&store, "blocked", &[]).id;
        let blocker = ticket(&store, "blocker", &[]).id;
        store.block(blocked, blocker).unwrap();
        let held_up = ticket(&store, "held", &[]).id;
        store.hold(held_up, &crate::store::Hold::Sighting).unwrap();
        let parked = ticket(&store, "parked", &[]).id;
        store
            .append_event(
                parked,
                "parked",
                &serde_json::json!({"reason": "nothing_built", "step": "build"}),
            )
            .unwrap();
        let waiting = ticket(&store, "waiting", &[]).id;

        for id in [blocked, held_up, parked, waiting] {
            gated.note_build_wait(id, &HeldBack::Full);
        }
        for id in [blocked, held_up, parked] {
            assert_eq!(store.wait_rows(id).unwrap(), [], "{id}");
        }
        assert_eq!(store.wait_rows(waiting).unwrap().len(), 1);
    }
}
