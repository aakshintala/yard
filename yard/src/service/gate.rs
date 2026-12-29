//! The per-host build cap: builds and checks take a slot, and one that finds
//! every slot taken is queued: the pass ends as a wait and asks again on its
//! next pass. A slot is also held back by the repo's own ceiling on builds,
//! by the host's guards, and by the memory and disk a build needs
//! (`docs/design/repos.md`, section 5). The spend brake is checked here too, before each job starts,
//! and so is a stop of the ticket, under the fence the owner's Stop takes
//! ([`Starts`]).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::dispatcher::{Medians, brake, stopped};
use crate::gauges::{Gauges, Limit, START_SPACING};
use crate::ports::clock::{Clock, SystemClock};
use crate::ports::job_runner::{
    JobHandle, JobKind, JobResult, JobRunner, JobSpec, JobState, LaneToken, Pick, SessionStop,
};
use crate::ports::{HeldBy, PortError};
use crate::service::actor;
use crate::store::{Held, NOT_STARTED, Reason, Store, StoreError, Waiting};
use crate::types::TicketId;

/// The kinds that take a build slot: a check, which is a build (repos.md
/// section 3). A slot is a build, not a session: a build or fix job takes
/// one for each build it runs through `yard slot run`, not for its session,
/// and a diagnose, review or verify job takes none.
pub(crate) fn takes_a_slot(kind: JobKind) -> bool {
    matches!(kind, JobKind::Check)
}

/// The kinds that run a model session for a ticket, and so take a job slot
/// (worker.md section 6a). A check runs no model; a role's activation is
/// not a ticket's job and runs under its own limits, as do the helper jobs
/// it starts, which count against its role's day; the console's summary
/// is outside the cap too (D-340-1): the owner waits for it, it is short,
/// and its own daily cap bounds what it spends.
pub(crate) fn takes_a_job(kind: JobKind) -> bool {
    !matches!(kind, JobKind::Check | JobKind::Activation | JobKind::Helper)
}

/// Where `ticket` stands for a job slot of `host` and what it asks, given
/// every open ticket's effective priority. `None` when the ticket is not
/// open, so it is no longer waiting for anything.
pub fn job_ask_in(
    store: &Store,
    ticket: TicketId,
    effective: &BTreeMap<TicketId, crate::store::Effective>,
    host: &str,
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
        unmarked: row.host_mark.as_deref() != Some(host),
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
pub(crate) fn job_ask_of(store: &Store, ticket: TicketId) -> Result<JobAsk, StoreError> {
    let effective = store.effective_priorities()?;
    // What it asks does not depend on the host; only its rank does.
    Ok(match job_ask_in(store, ticket, &effective, "")? {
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
/// then, on a host a ticket is marked for, that ticket before unmarked ones
/// (DECISION-1102-1), then the earliest claim. The smaller goes first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Rank {
    pub level: crate::types::Priority,
    /// `false` for the fix of a red main, which goes first.
    pub not_fix: bool,
    pub fixes_main_at: Option<crate::types::Timestamp>,
    pub urgent_at: Option<crate::types::Timestamp>,
    /// `false` for a ticket marked for the host whose slot it asks: it goes
    /// before unmarked tickets of its level, never above a higher level, a
    /// red main's fix or an earlier `urgent` (DECISION-1102-1).
    pub unmarked: bool,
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
    pub(crate) fn ahead_on(&self, behind: &Rank) -> &'static str {
        if self.level != behind.level {
            "priority"
        } else if (self.not_fix, self.fixes_main_at) != (behind.not_fix, behind.fixes_main_at) {
            "main_fix"
        } else if self.urgent_at != behind.urgent_at {
            "urgent_time"
        } else if self.unmarked != behind.unmarked {
            "marked"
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
    pub(crate) in_use: usize,
    pub(crate) cap: Option<u32>,
    pub(crate) ahead: Option<(TicketId, &'static str)>,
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
    /// Available memory a split check's `check_test` needs before it takes
    /// a test slot, in MB: the repo's `test_mem_gb`.
    pub test_mem_mb: u64,
    /// Free space it needs on the lanes disk, in GB: the repo's
    /// `test_free_gb`.
    pub test_disk_gb: u64,
    /// The ticket is marked for the host whose slot it asks (`host:<name>`):
    /// while it waits for a slot it fits, no unmarked build of its level or
    /// below takes one there (DECISION-1102-1, worker.md section 6).
    pub marked: bool,
    /// The ticket's effective priority as the build began to wait; `normal`
    /// for a build of no ticket.
    pub level: crate::types::Priority,
    /// How long after a check's wait ran out its pass asks again, in
    /// seconds: `[service] wait_secs`.
    pub retry_secs: u64,
    /// The waiting job takes a job slot of the pool these build slots count:
    /// while that has no room, no freed slot is held for it.
    pub takes_job: bool,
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
            test_mem_mb: settings.map_or(0, |repo| repo.test_mem_gb.saturating_mul(1000)),
            test_disk_gb: settings.map_or(0, |repo| repo.test_free_gb),
            marked: false,
            level: crate::types::Priority::Normal,
            retry_secs: config.service.wait_secs,
            takes_job: false,
        }
    }

    /// This need as it asks `host`'s slots: whether its ticket is marked for
    /// `host`, and its effective level. A failed read leaves it unmarked and
    /// `normal`, so the build waits in the plain order.
    pub(crate) fn on_host(mut self, store: &Store, host: &str) -> Need {
        if let Some(ticket) = self.ticket {
            self.marked = store
                .ticket(ticket)
                .is_ok_and(|row| row.host_mark.as_deref() == Some(host));
            if let Ok(effective) = store.effective_priority(ticket) {
                self.level = effective.level;
            }
        }
        self
    }

    /// [`Need::of`], marked as a red main's fix when `ticket` is one now.
    pub(crate) fn of_ticket(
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
pub(crate) fn fixes_red_main(store: &Store, ticket: TicketId) -> bool {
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

/// How long a `yard slot run`'s hold may go on after its command's timeout:
/// its deadline, past which it is freed whatever still runs (D-848-1).
pub(crate) const HOLD_GRACE: Duration = Duration::from_secs(600);

/// How long a slot taken for `yard slot run` waits for its guard to claim
/// it, before it is given back: the caller died between the answer and the
/// guard's start.
pub(crate) const CLAIM_WITHIN: Duration = Duration::from_secs(60);

/// What a refused first claim says when the host is past its CPU ceiling:
/// the slot stays held, and the guard asks again.
pub(crate) const CPU_HELD: &str = "the host is past its CPU ceiling";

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
    /// A number that changes each time `ticket` parks, is unparked, closes,
    /// reopens or moves to another host, which ends its place in the slot
    /// order. `None` when it cannot be read.
    fn stops(&self, _ticket: crate::types::TicketId) -> Option<i64> {
        None
    }
    /// A number that changes each time `ticket` leaves the merge step, which
    /// ends the place a merge or host check of it was served in. `None` when
    /// it cannot be read.
    fn left_merge(&self, _ticket: crate::types::TicketId) -> Option<i64> {
        None
    }
    /// Whether `hold`, a run's, is past its deadline at `now_ms`.
    fn passed(&self, hold: &crate::store::SlotHold, now_ms: i64) -> bool {
        hold.until_ms.is_some_and(|until| until < now_ms)
    }
    /// Whether anything of `hold`'s build runs on a host yardd runs: its
    /// guard, which frees the slot after it has copied the build back, or its
    /// command's group.
    fn runs(&self, hold: &crate::store::SlotHold) -> bool {
        crate::service::slot::guard_alive(hold)
    }
    /// `hold` passed its deadline and is freed, whatever still runs
    /// (D-848-1): where yardd runs the host, its command's group is killed
    /// and, if a process outlives that, its build directory set aside, and
    /// `slot.expired` is recorded; on a worker host the worker is asked to,
    /// from another thread, which then frees the slot itself. Whether the
    /// hold is freed now: a hold whose expiry could not be recorded is kept,
    /// and offered again at the next sweep.
    fn expired(&self, hold: &crate::store::SlotHold) -> bool {
        self.dropped(&hold.key);
        true
    }
    /// Whether yardd runs `host`, so its processes can be asked after.
    fn runs_here(&self, _host: &str) -> bool {
        false
    }
    /// A claimed hold on a worker host that has not ended: ask the worker,
    /// from another thread, which guards run now, and free `hold` if its guard
    /// is not among them (t-848). The question is sent after the claim, so a
    /// live guard is in the answer: no listing read before the claim can
    /// free it. Nothing happens when the worker is not connected; the next
    /// sweep asks again.
    fn check_on_worker(&self, _hold: &crate::store::SlotHold) {}
    /// Those of `keys` that name a job the store has as ended, less any whose
    /// ticket has a start or a stop under way (worker.md section 5). None when
    /// it cannot tell.
    fn ended(&self, _keys: &[String]) -> Vec<String> {
        Vec::new()
    }
}

/// How often the kept holds are read for one past its deadline or whose
/// command is gone.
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
    /// An urgent ticket's fitting build takes the next slot first.
    Urgent { ticket: Option<TicketId> },
    /// The free slot is kept for a build ahead of this one that the host
    /// fits: an equal one that has waited longer, or a check of a higher
    /// rank between two of its asks (worker.md section 6, Slot order).
    Queued { ticket: Option<TicketId> },
    /// A build of a ticket marked for this host, of this build's level or
    /// higher, waits for a slot it fits and takes it first (DECISION-1102-1).
    Marked { ticket: Option<TicketId> },
    /// The host's CPU guard is set and a build started there less than
    /// [`START_SPACING`] ago: the next waits, so the reading it is admitted
    /// on holds the last start's load (repos.md, Amendment 2026-12-12).
    Spacing { left_secs: u64 },
    /// yardd restarted and the host's worker has not registered since, so
    /// the holds kept from before the restart are not yet restored: a slot
    /// given now could be one a running build still holds (t-922).
    Restoring,
    /// Every test slot of the host is taken (ci-throughput.md section 5).
    TestsFull { cap: u32 },
    /// A guard holds a split check's tests from a free test slot: the host
    /// is unread, past its CPU ceiling, or short of the repo's
    /// `test_mem_gb` or `test_free_gb`.
    Test { why: Box<HeldBack> },
    /// `yard job stop` stopped the job that asked: it waits no longer and
    /// is never given a slot ([`BuildSlots::withdraw`]).
    Stopped,
}

impl HeldBack {
    /// The fixed word for what held the build, stored as a wait's cause:
    /// a change of figures alone keeps the word.
    pub(crate) fn cause(&self) -> &'static str {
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
            HeldBack::Urgent { .. } => "urgent",
            HeldBack::Marked { .. } => "marked",
            HeldBack::Queued { .. } => "queued",
            HeldBack::Spacing { .. } => "spacing",
            HeldBack::Restoring => "restoring",
            HeldBack::Stopped => "stopped",
            HeldBack::TestsFull { .. } => "test_full",
            HeldBack::Test { why } => match why.as_ref() {
                HeldBack::Unread => "test_unread",
                HeldBack::Guard { .. } => "test_guard_cpu",
                HeldBack::Memory { .. } => "test_memory",
                HeldBack::Disk { .. } => "test_disk",
                _ => "test_other",
            },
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
            HeldBack::Urgent {
                ticket: Some(ticket),
            } => write!(f, "a free slot goes first to {ticket}, an urgent ticket"),
            HeldBack::Urgent { ticket: None } => {
                write!(f, "a free slot goes first to an urgent ticket")
            }
            HeldBack::Queued {
                ticket: Some(ticket),
            } => write!(f, "a free slot goes first to {ticket}, ahead in the queue"),
            HeldBack::Queued { ticket: None } => {
                write!(f, "a free slot goes first to a build ahead in the queue")
            }
            HeldBack::Marked {
                ticket: Some(ticket),
            } => write!(
                f,
                "a free slot goes first to {ticket}, marked for this host"
            ),
            HeldBack::Marked { ticket: None } => {
                write!(f, "a free slot goes first to a ticket marked for this host")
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
            HeldBack::Restoring => write!(
                f,
                "yardd restarted and the host's worker has not registered since, so its running builds' slots are not yet restored"
            ),
            HeldBack::TestsFull { cap } => write!(f, "all {cap} test slots are taken"),
            HeldBack::Test { why } => write!(f, "for a test slot: {why}"),
            HeldBack::Stopped => write!(f, "the job was stopped"),
        }
    }
}

mod gated;
mod slots;
mod starts;

pub use gated::Gated;
pub use slots::BuildSlots;
pub use starts::{Starting, Starts, Stopping};

#[cfg(test)]
mod cpu_tests;

#[cfg(test)]
mod tests;
