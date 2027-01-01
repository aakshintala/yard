//! Why a ticket waited (`docs/design/worker.md`, section 6b): each refusal
//! of admission or placement, and each wait a pass ends in, names the one
//! limit that held the ticket. Every match here is exhaustive, so a refusal
//! added later gets its reason before it builds.

use std::fmt;
use std::time::Duration;

use crate::conductor::Wait;
use crate::gauges::Limit;
use crate::ports::HeldBy;
use crate::ports::github::PrWait;
use crate::ports::job_runner::JobKind;
use crate::store::{Reason, Waiting};
use crate::types::{Priority, TicketId, Timestamp};

/// Why admission refuses a pass over a ticket. Its text is the one `yard
/// run` and the logs print.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    Paused,
    /// Launching is paused for this repo alone (`yard pause --repo`).
    RepoPaused(String),
    /// The deploy of this name is not confirmed (`docs/design/worker.md`,
    /// section 9a).
    Deploying(String),
    PassRunning(TicketId),
    JobNotStopped(TicketId),
    /// Placed on a host that left `[hosts]`.
    NotInHosts {
        id: TicketId,
        host: String,
    },
    Unregistered(String),
    Disconnected(String),
    PlacedElsewhere {
        id: TicketId,
        pinned: String,
        asked: String,
    },
    HostNotInHosts(String),
    NotListed {
        host: String,
        repo: String,
    },
    /// A host mark bars the host: the mark's own text.
    Marked {
        host: String,
        bar: String,
    },
    Stopped {
        id: TicketId,
        by: String,
    },
    /// Marked `run`: roles work it by hand. The bar's own text.
    RunMarked(String),
    Held(TicketId),
    Blocked {
        id: TicketId,
        by: Vec<TicketId>,
    },
    /// An urgent ticket's build slot could go to it over the lane cap, but
    /// its job has no job slot.
    JobCap {
        host: String,
    },
    LaneCap {
        host: String,
        lanes: u32,
    },
    /// The host's free lanes are held for other repos with a ticket
    /// waiting (repos.md section 5, "Lanes held for a repo"): `held` of its
    /// `lanes`.
    Reserved {
        host: String,
        lanes: u32,
        held: u32,
    },
    RepoLanes {
        host: String,
        repo: String,
        most: u32,
    },
    /// The repo's open ticket pull requests are at its lane count, so no
    /// unstarted ticket of it starts (order.md section 3).
    OpenPrs {
        repo: String,
        open: usize,
        limit: u32,
    },
    /// Work in progress is at `started_limit`, or its free places are owed to
    /// other repos' minimums (order.md section 3).
    StartedLimit {
        count: usize,
        limit: u32,
        owed: usize,
    },
    Unread(String),
    Guard {
        host: String,
        limit: Limit,
        why: String,
    },
    Sweep {
        host: String,
        repo: String,
    },
    Spend {
        id: TicketId,
        host: String,
    },
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::Paused => write!(f, "launching is paused: yard resume lets passes start"),
            Refusal::RepoPaused(repo) => write!(
                f,
                "launching is paused for {repo}: yard resume --repo {repo} lets passes start"
            ),
            Refusal::Deploying(deploy) => {
                write!(f, "{deploy} is not finished: no pass starts until it is")
            }
            Refusal::PassRunning(id) => write!(f, "a pass over {id} is running"),
            Refusal::JobNotStopped(id) => write!(f, "a job of {id} has not stopped yet"),
            Refusal::NotInHosts { id, host } => f.write_str(&super::not_in_hosts(*id, host)),
            Refusal::Unregistered(host) => write!(
                f,
                "the worker for {host} has not registered since yardd started",
                host = crate::config::shown_host(host)
            ),
            Refusal::Disconnected(host) => write!(
                f,
                "the worker for {host} is not connected",
                host = crate::config::shown_host(host)
            ),
            Refusal::PlacedElsewhere { id, pinned, asked } => {
                write!(f, "{id} is placed on {pinned}, not {asked}")
            }
            Refusal::HostNotInHosts(host) => write!(
                f,
                "host {host} is not in [hosts]",
                host = crate::config::shown_host(host)
            ),
            Refusal::NotListed { host, repo } => write!(
                f,
                "{host} does not list {repo}",
                host = crate::config::shown_host(host)
            ),
            Refusal::Marked { bar, .. } => f.write_str(bar),
            Refusal::Stopped { id, by } => {
                write!(f, "{id} is stopped by {by}: yard unpark it first")
            }
            Refusal::RunMarked(bar) => f.write_str(bar),
            Refusal::Held(id) => write!(f, "{id} is held: yard ticket hold {id} --clear lifts it"),
            Refusal::Blocked { id, by } => {
                let by: Vec<String> = by.iter().map(ToString::to_string).collect();
                write!(
                    f,
                    "{id} is blocked by {}: it runs once they close",
                    by.join(", ")
                )
            }
            Refusal::JobCap { host } => write!(
                f,
                "the job cap on {host} is full",
                host = crate::config::shown_host(host)
            ),
            Refusal::LaneCap { host, lanes } => write!(
                f,
                "all {lanes} lanes on {host} are taken",
                host = crate::config::shown_host(host)
            ),
            Refusal::Reserved { host, lanes, held } => write!(
                f,
                "the free lanes on {host} are held for other repos' waiting tickets: \
                 {held} of its {lanes} lanes are held",
                host = crate::config::shown_host(host)
            ),
            Refusal::RepoLanes { host, repo, most } => {
                write!(
                    f,
                    "{repo} has its {most} lanes on {host}",
                    host = crate::config::shown_host(host)
                )
            }
            Refusal::OpenPrs { repo, open, limit } => {
                write!(f, "open ticket PRs of {repo}: {open} of {limit}")
            }
            Refusal::StartedLimit { count, limit, owed } => {
                write!(f, "work in progress: {count} of {limit}")?;
                match owed {
                    0 => Ok(()),
                    owed => write!(f, ", {owed} held for other repos' ready tickets"),
                }
            }
            Refusal::Unread(host) => {
                write!(f, "{host} has sent no reading of its disks and memory yet")
            }
            Refusal::Guard { host, limit, why } => {
                write!(
                    f,
                    "{host} is past its {} floor: {why}",
                    limit.name(),
                    host = crate::config::shown_host(host)
                )
            }
            Refusal::Sweep { repo, .. } => write!(f, "a sweep keeps {repo} to itself"),
            Refusal::Spend { id, .. } => write!(f, "the spend brake stopped {id}"),
        }
    }
}

impl Refusal {
    /// The limit the ticket waits on; `None` when it waits on none: it is
    /// stopped, held or blocked, and has no row.
    pub(crate) fn reason(&self) -> Option<Reason> {
        match self {
            Refusal::Paused | Refusal::RepoPaused(_) | Refusal::Deploying(_) => {
                Some(Reason::Paused)
            }
            Refusal::PassRunning(_) | Refusal::JobNotStopped(_) => Some(Reason::Pass),
            Refusal::NotInHosts { .. }
            | Refusal::Unregistered(_)
            | Refusal::Disconnected(_)
            | Refusal::PlacedElsewhere { .. }
            | Refusal::HostNotInHosts(_)
            | Refusal::NotListed { .. }
            | Refusal::Marked { .. }
            | Refusal::Unread(_) => Some(Reason::Host),
            Refusal::Stopped { .. }
            | Refusal::RunMarked(_)
            | Refusal::Held(_)
            | Refusal::Blocked { .. } => None,
            Refusal::JobCap { .. } => Some(Reason::JobCap),
            Refusal::LaneCap { .. } | Refusal::Reserved { .. } => Some(Reason::LaneCap),
            Refusal::RepoLanes { .. } => Some(Reason::RepoLanes),
            Refusal::OpenPrs { .. } => Some(Reason::OpenPrs),
            Refusal::StartedLimit { .. } => Some(Reason::StartedLimit),
            Refusal::Guard { limit, .. } => Some(limit_reason(*limit)),
            Refusal::Sweep { .. } => Some(Reason::Sweep),
            Refusal::Spend { .. } => Some(Reason::Spend),
        }
    }

    /// The host in question, when one is.
    pub(crate) fn host(&self) -> Option<&str> {
        match self {
            Refusal::Paused
            | Refusal::RepoPaused(_)
            | Refusal::Deploying(_)
            | Refusal::PassRunning(_)
            | Refusal::JobNotStopped(_)
            | Refusal::Stopped { .. }
            | Refusal::RunMarked(_)
            | Refusal::Held(_)
            | Refusal::Blocked { .. }
            | Refusal::OpenPrs { .. }
            | Refusal::StartedLimit { .. } => None,
            Refusal::NotInHosts { host, .. }
            | Refusal::Unregistered(host)
            | Refusal::Disconnected(host)
            | Refusal::HostNotInHosts(host)
            | Refusal::NotListed { host, .. }
            | Refusal::Marked { host, .. }
            | Refusal::JobCap { host }
            | Refusal::LaneCap { host, .. }
            | Refusal::Reserved { host, .. }
            | Refusal::RepoLanes { host, .. }
            | Refusal::Unread(host)
            | Refusal::Guard { host, .. }
            | Refusal::Sweep { host, .. }
            | Refusal::Spend { host, .. } => Some(host),
            Refusal::PlacedElsewhere { pinned, .. } => Some(pinned),
        }
    }
}

/// Why a host mark keeps a ticket off its marked host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeldFor {
    NotInHosts,
    Down,
    NotListed(String),
    /// The mark's own text.
    Bar(String),
    NoLane,
}

/// Why placement finds no host for a ready ticket. Its text is the one
/// `yard status` prints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unplaced {
    Guard {
        host: String,
        limit: Limit,
        why: String,
    },
    HeldFor {
        marked: String,
        why: HeldFor,
    },
    OnlyMarked {
        repo: String,
    },
    Unread(String),
    OwnWork {
        hosts: Vec<String>,
    },
    NoHost {
        repo: String,
    },
    /// The repo's `host_for_label` sends the ticket only to a host of `kind`
    /// (worker.md section 6), and no connected one serves the repo.
    KindWait {
        kind: crate::config::HostKind,
        label: String,
        repo: String,
    },
    /// `host_for_label` names two host kinds for the ticket: it holds until
    /// a role fixes it.
    KindHeld {
        kinds: Vec<crate::config::HostKind>,
    },
    /// Every host that would take the ticket can run no entry of some step
    /// of it (models.md M6): each host with the first step it cannot run.
    NoFit {
        hosts: Vec<(String, JobKind)>,
    },
    /// Every host that would take the ticket and fits it otherwise has a
    /// dispatch stop that keeps every entry of a step out (models.md,
    /// amendment 2026-12-11): each such host with that step.
    Stopped {
        hosts: Vec<(String, JobKind)>,
    },
    /// Whether the host can run every step of the ticket could not be read
    /// (the job runner failed), so the host is not offered the ticket.
    FitUnread(String),
    /// The rented host that would take it has too little money left this
    /// month, or no price yard may pay: `cause` says which.
    HostSpend {
        host: String,
        cause: &'static str,
    },
}

impl fmt::Display for Unplaced {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unplaced::Guard { host, limit, why } => {
                write!(
                    f,
                    "{host} is past its {} floor: {why}",
                    limit.name(),
                    host = crate::config::shown_host(host)
                )
            }
            Unplaced::HeldFor { marked, why } => {
                write!(f, "held for host {marked}: ")?;
                match why {
                    HeldFor::NotInHosts => write!(f, "it is not in [hosts]"),
                    HeldFor::Down => write!(f, "down"),
                    HeldFor::NotListed(repo) => write!(f, "it does not list {repo}"),
                    HeldFor::Bar(bar) => f.write_str(bar),
                    HeldFor::NoLane => write!(f, "no lane"),
                }
            }
            Unplaced::OnlyMarked { repo } => write!(
                f,
                "every connected host that lists {repo} takes only tickets marked for it"
            ),
            Unplaced::Unread(host) => {
                write!(f, "{host} has sent no reading of its disks and memory yet")
            }
            Unplaced::OwnWork { hosts } => write!(
                f,
                "ordinary work waits: {} has host-specific work of equal or higher priority",
                hosts.join(", ")
            ),
            Unplaced::NoHost { repo } => write!(f, "no connected host lists {repo}"),
            Unplaced::KindWait { kind, label, repo } => write!(
                f,
                "waits for a lane on a {kind} host ({label}): no connected {kind} host lists {repo}"
            ),
            Unplaced::KindHeld { kinds } => f.write_str(&super::kinds::held_line(kinds)),
            Unplaced::NoFit { hosts } => {
                let hosts: Vec<String> = hosts
                    .iter()
                    .map(|(host, step)| format!("{host} ({step})"))
                    .collect();
                write!(
                    f,
                    "no host can run an entry of every step of its pipeline: {}",
                    hosts.join(", ")
                )
            }
            Unplaced::Stopped { hosts } => {
                let hosts: Vec<String> = hosts
                    .iter()
                    .map(|(host, step)| format!("{host} ({step})"))
                    .collect();
                write!(
                    f,
                    "dispatch of a step is stopped on every host that would take it: {}; \
                     `yard host resume` ends a stop",
                    hosts.join(", ")
                )
            }
            Unplaced::FitUnread(host) => write!(
                f,
                "whether {host} can run an entry of every step of its pipeline could not be read"
            ),
            Unplaced::HostSpend { host, cause } => f.write_str(&no_money(host, cause)),
        }
    }
}

impl Unplaced {
    /// The limit the ticket waits on.
    pub(crate) fn reason(&self) -> Reason {
        match self {
            Unplaced::Guard { limit, .. } => limit_reason(*limit),
            Unplaced::HeldFor { why, .. } => match why {
                HeldFor::NoLane => Reason::LaneCap,
                HeldFor::NotInHosts | HeldFor::Down | HeldFor::NotListed(_) | HeldFor::Bar(_) => {
                    Reason::Host
                }
            },
            Unplaced::OnlyMarked { .. }
            | Unplaced::OwnWork { .. }
            | Unplaced::Unread(_)
            | Unplaced::NoHost { .. }
            | Unplaced::KindWait { .. }
            | Unplaced::KindHeld { .. }
            | Unplaced::NoFit { .. }
            | Unplaced::FitUnread(_) => Reason::Host,
            Unplaced::Stopped { .. } => Reason::DispatchStopped,
            Unplaced::HostSpend { .. } => Reason::HostSpend,
        }
    }

    /// The host in question, when one is.
    pub(crate) fn host(&self) -> Option<&str> {
        match self {
            Unplaced::Guard { host, .. } | Unplaced::Unread(host) | Unplaced::FitUnread(host) => {
                Some(host)
            }
            Unplaced::HeldFor { marked, .. } => Some(marked),
            Unplaced::HostSpend { host, .. } => Some(host),
            Unplaced::OnlyMarked { .. }
            | Unplaced::OwnWork { .. }
            | Unplaced::NoHost { .. }
            | Unplaced::KindWait { .. }
            | Unplaced::KindHeld { .. }
            | Unplaced::NoFit { .. }
            | Unplaced::Stopped { .. } => None,
        }
    }

    /// The row for a ticket placement found no host for.
    pub(crate) fn waiting(&self, placed: bool) -> Waiting {
        let mut waiting = Waiting::new(self.reason()).detail(self.to_string());
        if let Some(host) = self.host() {
            waiting = waiting.on(host);
        }
        match self {
            Unplaced::HostSpend { cause, .. } => waiting.cause(*cause),
            _ if self.reason() == Reason::LaneCap => waiting.cause(placed_word(placed)),
            _ => waiting,
        }
    }
}

/// What holds a ticket off a rented `host` for `cause`, [`LIMIT`] or
/// [`PRICE`].
pub(super) fn no_money(host: &str, cause: &str) -> String {
    let host = crate::config::shown_host(host);
    match cause {
        PRICE => format!("{host}: its service states no price within the yes given for it"),
        _ => format!("{host}: its monthly limit leaves no money for the ticket"),
    }
}

fn limit_reason(limit: Limit) -> Reason {
    match limit {
        Limit::Disk => Reason::Disk,
        Limit::Memory => Reason::Memory,
        Limit::Cpu => Reason::Cpu,
    }
}

/// The cause word of a `lane_cap` or `job_cap` row.
pub(crate) fn placed_word(placed: bool) -> &'static str {
    match placed {
        true => "placed",
        false => "unplaced",
    }
}

/// Where a ticket that needs a lane stands for one (worker.md section 6a):
/// the order is `(not_fix, fixes_main_at, tier, !lead, milestone, level,
/// unplaced, resumed, at)`, where a red main's fix goes before every other
/// ticket, urgent ones included (DECISION-t-863-1), `tier` puts `urgent`
/// first, `lead` puts a
/// started or resumed `normal` ticket before the milestone, and `milestone`
/// counts for the tickets that are neither `urgent` nor leading (order.md
/// section 3);
/// `urgent_at`, `milestone` and `id` are the parts of `at`, the ready
/// list's order, that name why one went first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LaneKey {
    pub(crate) level: Option<Priority>,
    pub(crate) not_fix: bool,
    pub(crate) fixes_main_at: Option<Timestamp>,
    /// A `normal` ticket that is started (its build has finished) or placed
    /// and not parked: it goes before the milestone (order.md, Amendment
    /// 2026-12-10 (2), and worker.md section 6a).
    pub(crate) lead: bool,
    pub(crate) unplaced: bool,
    pub(crate) resumed: Option<Timestamp>,
    pub(crate) at: usize,
    pub(crate) urgent_at: Option<Timestamp>,
    pub(crate) milestone: usize,
    /// The ticket carries a host mark (`host:<name>`): it can run on that
    /// host alone, so it goes before the unmarked tickets of its level
    /// directly ahead of it ([`LaneKey::promote_marked`], DECISION-1102-1).
    pub(crate) marked: bool,
    pub(crate) id: TicketId,
    /// An active build-slot wait of at least two hours, if any.
    pub(crate) slot_wait_age: Option<Duration>,
}

type LaneOrder = (
    bool,
    Option<Timestamp>,
    u8,
    bool,
    usize,
    Option<Priority>,
    bool,
    Option<Timestamp>,
    usize,
);

impl LaneKey {
    /// 0 for no level, 1 for `urgent`, 2 for the rest.
    fn tier(&self) -> u8 {
        match self.level {
            None => 0,
            Some(Priority::Urgent) => 1,
            Some(_) => 2,
        }
    }

    /// The milestone rank when it orders this ticket: an `urgent` ticket
    /// goes by the time `urgent` was set, and a leading one by its place
    /// in the ready list, whatever its milestone.
    fn ranked(&self) -> usize {
        if self.tier() == 2 && !self.lead {
            self.milestone
        } else {
            0
        }
    }

    pub(crate) fn order(&self) -> LaneOrder {
        (
            self.not_fix,
            self.fixes_main_at,
            self.tier(),
            !self.lead,
            self.ranked(),
            self.level,
            self.unplaced,
            self.resumed,
            self.at,
        )
    }

    /// Whether a repo's lane share may move this ticket among its own: not a
    /// red main's fix, not `urgent`, not leading as started, and marked for no
    /// host (order.md section 3).
    pub(crate) fn share_may_move(&self) -> bool {
        self.not_fix && self.tier() == 2 && !self.lead && !self.marked
    }

    /// Whether a marked ticket keyed `self` may go before `ahead`, an
    /// unmarked ticket of its level, neither a red main's fix nor `urgent`.
    fn passes(&self, ahead: &LaneKey) -> bool {
        self.marked
            && !ahead.marked
            && self.not_fix
            && ahead.not_fix
            && self.tier() == 2
            && ahead.tier() == 2
            && self.level == ahead.level
    }

    /// Move each marked ticket in `keyed`, sorted by [`LaneKey::order`],
    /// before the earliest unmarked ticket of its level ahead of it, whatever
    /// tickets of other levels or marked for other hosts lie between; a red
    /// main's fix and an `urgent` ticket stay where they are (DECISION-1102-1).
    /// A marked ticket runs on its host alone, so going first there takes a
    /// lane from no other host.
    pub(crate) fn promote_marked<T>(keyed: &mut Vec<(LaneKey, T)>) {
        for at in 0..keyed.len() {
            let key = keyed[at].0;
            if !key.marked {
                continue;
            }
            if let Some(to) = keyed[..at].iter().position(|(ahead, _)| key.passes(ahead)) {
                let entry = keyed.remove(at);
                keyed.insert(to, entry);
            }
        }
    }

    /// The first key on which `self`, given a lane first, went before
    /// `behind`.
    pub(crate) fn ahead_on(&self, behind: &LaneKey) -> &'static str {
        if self.passes(behind) && self.order() > behind.order() {
            "marked"
        } else if (self.not_fix, self.fixes_main_at) != (behind.not_fix, behind.fixes_main_at) {
            "main_fix"
        } else if self.tier() != behind.tier() {
            "priority"
        } else if self.lead != behind.lead {
            match self.resumed.is_some() {
                true => "placed",
                false => "started",
            }
        } else if self.ranked() != behind.ranked() {
            "milestone"
        } else if self.level != behind.level {
            "priority"
        } else if self.unplaced != behind.unplaced {
            "placed"
        } else if self.resumed != behind.resumed {
            "waited_longer"
        } else if self.urgent_at != behind.urgent_at {
            "urgent_time"
        } else if self.tier() == 2 && self.milestone != behind.milestone {
            "milestone"
        } else {
            "id"
        }
    }
}

/// The cause of a merge wait on an overlapping ticket ahead
/// (conductor-holes.md section 4): it gives its lane up.
pub(crate) const OVERLAP: &str = "overlap";

/// The cause of a merge wait on a merge hold (move.md section 3).
pub(super) const MERGE_HOLD: &str = "merge_hold";

/// The cause of a merge wait that gave its lane up and whose hold or overlap
/// has since ended: the ticket waits for a lane (worker.md section 6a).
pub(super) const HOLD_OVER: &str = "hold_over";

/// The cause of a merge held while the repo's release run is red.
pub(super) const RELEASE_RED: &str = "release_red";

/// The cause of a merge whose check on another host has not run.
pub(super) const HOST_CHECK: &str = "host_check";

/// The cause of a wait on a rented machine that sleeps or starts.
pub(super) const STARTING: &str = "starting";
/// Up on another build than yardd's, which its update helper changes.
pub(super) const UPDATING: &str = "updating";

/// The cause of a wait on a rented machine whose money for the month is used
/// up, or too little for the ticket.
pub(crate) const LIMIT: &str = "limit";

/// The cause of a wait on a rented machine whose service states no price, or
/// one above the person's yes.
pub(crate) const PRICE: &str = "price";

pub(super) use crate::values::admission::{off_lane_at_merge, on_checks};

/// The row a pass that ended in `wait` opens: `queued` when a required
/// check of the pass's head and step was seen queued, `host` the host it
/// ran on.
pub(crate) fn wait_waiting(wait: &Wait, queued: bool, host: Option<&str>) -> Waiting {
    let on = |waiting: Waiting| match host {
        Some(host) => waiting.on(host),
        None => waiting,
    };
    match wait {
        // Checks not reported yet are waited for as pending ones are.
        Wait::Pr(PrWait::NoChecks { .. }) => Waiting::new(Reason::Ci),
        Wait::Pr(_) | Wait::PrNotRead | Wait::RateLimited(_) | Wait::StaleConflict => {
            Waiting::new(Reason::Github)
        }
        Wait::MergeRefused(why) => Waiting::new(Reason::Merge).detail(why.clone()),
        Wait::MergeHeld(why) => Waiting::new(Reason::Merge)
            .cause(MERGE_HOLD)
            .detail(why.clone()),
        Wait::SecondReview(why) => Waiting::new(Reason::Merge)
            .cause("second_review")
            .detail(why.clone()),
        Wait::HostCheck {
            check,
            host,
            detail,
        } => Waiting::new(Reason::Merge)
            .on(host.clone())
            .cause(HOST_CHECK)
            .detail(format!("{check}: {detail}")),
        Wait::Blockers(why) => Waiting::new(Reason::Merge)
            .cause("blocker")
            .detail(why.clone()),
        Wait::Overlap(why) => Waiting::new(Reason::Merge)
            .cause(OVERLAP)
            .detail(why.clone()),
        Wait::ChecksPending if queued => Waiting::new(Reason::CiQueued),
        Wait::ChecksPending | Wait::Rerun | Wait::FailedRunNotDone | Wait::CiHistoryRead => {
            Waiting::new(Reason::Ci)
        }
        Wait::Held(_, held_by) => match held_by {
            HeldBy::Port => on(Waiting::new(Reason::OwnLimit)),
            HeldBy::BuildSlot { cause, detail } => on(Waiting::new(Reason::BuildSlot)
                .cause(*cause)
                .detail(detail.clone())),
            HeldBy::MainRed => Waiting::new(Reason::MainRed),
            HeldBy::MergeLock { repo, holder } => Waiting::new(Reason::MergeLock)
                .cause(holder.to_string())
                .detail(repo.clone()),
            HeldBy::Paused => Waiting::new(Reason::Paused),
            HeldBy::RepoPaused(repo) => Waiting::new(Reason::Paused).detail(repo.clone()),
            HeldBy::ReleaseRed => Waiting::new(Reason::Merge).cause(RELEASE_RED),
            HeldBy::JobCap {
                ahead: Some((ticket, key)),
                host,
                ..
            } => Waiting::new(Reason::Outranked)
                .on(host)
                .cause(format!("{ticket} {key}")),
            HeldBy::JobCap {
                ahead: None,
                placed,
                host,
            } => Waiting::new(Reason::JobCap)
                .on(host)
                .cause(placed_word(*placed)),
        },
        Wait::HostDown(down) | Wait::Marked(down) => Waiting::new(Reason::Host).on(down.clone()),
        Wait::BuildSlot(host) => Waiting::new(Reason::BuildSlot)
            .on(host.clone())
            .cause("full"),
        Wait::NoTools(on_host) => Waiting::new(Reason::NoTools).on(on_host.clone()),
        // `record_wait` writes no row for it.
        Wait::Moving => Waiting::new(Reason::Backoff),
        Wait::Lane => Waiting::new(Reason::Merge).cause(HOLD_OVER).holding(false),
        Wait::PassRunning | Wait::Fenced => Waiting::new(Reason::Pass),
        Wait::NoModel(why) => Waiting::new(Reason::NoModel).detail(why.clone()),
        Wait::Quota(kind, out) => Waiting::new(Reason::NoModel)
            .cause(kind.to_string())
            .detail(out.join("; ")),
        Wait::DispatchStopped(kind, whys) => on(Waiting::new(Reason::DispatchStopped)
            .cause(kind.to_string())
            .detail(whys.join("; "))),
        Wait::MainRed(checks) => Waiting::new(Reason::MainRed).detail(checks.clone()),
    }
}

#[cfg(test)]
mod tests;
