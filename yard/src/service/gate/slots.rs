//! The build slots of one host and the queue of builds waiting on them.

use super::*;

/// The build slots of one host, shared by every pass `yardd` runs there.
pub struct BuildSlots {
    cap: AtomicU32,
    taken: Mutex<Taken>,
    changed: Condvar,
    /// The host's name and where its holds are kept, once set.
    ledger: std::sync::OnceLock<(String, Arc<dyn HoldLedger>)>,
    host: std::sync::OnceLock<String>,
    wake: std::sync::OnceLock<Arc<crate::dispatcher::Wake>>,
    #[cfg(test)]
    hold_lines: Mutex<Vec<String>>,
}

/// A waiting build's host mark and effective level as read again, or `None`
/// to keep what was seen.
pub(crate) type Mark = Option<(bool, crate::types::Priority)>;

mod holds;
mod kept;
use holds::{Decision, Hold, Rule};
mod order;
mod test_slots;

#[derive(Default)]
pub(super) struct Taken {
    /// The keys of the builds holding a slot, each with what it was
    /// promised.
    pub(super) keys: HashMap<String, Need>,
    /// The number of the slot each key in `keys` holds, from 1: the lowest
    /// no other key holds (repos.md section 3).
    numbers: HashMap<String, u32>,
    /// The slots taken for a `yard slot run` whose guard has not yet claimed
    /// them, each with when it is given back if none does. Kept with the hold
    /// (`claim_by_ms`), so a restart restores it with the same end.
    unclaimed: HashMap<String, Instant>,
    /// When the kept holds were last read for one past its deadline or whose
    /// command is gone ([`BuildSlots::reap_ended`]).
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
    pub(super) queued: usize,
    /// The takes waiting for a slot that are a red main's fix, by key, each
    /// with its need: while one of them fits, no other take is given a slot.
    pub(super) fixes: HashMap<String, Need>,
    /// Every take waiting for a slot, by key, with its need: read again
    /// when a slot is free, to see which are a red main's fix as of then.
    pub(super) waiting: HashMap<String, Need>,
    /// Disk-held builds, retained briefly after a timed-out ask for its retry.
    disk_waiting: HashMap<String, (Need, Option<Duration>)>,
    /// Waits restored from an open condition until their next pass completes.
    restored_disk: HashMap<TicketId, Need>,
    /// Each take's place in the order (`slots/order.rs`), kept across the
    /// takes that ran out of their bound, until the key gets its slot: the
    /// wait recorded for a build is all of it (repos.md section 6). In memory
    /// only.
    places: HashMap<String, order::Place>,
    /// Each waiting ticket's place in the order, kept across its jobs and
    /// checks. In memory only.
    tickets: HashMap<TicketId, order::TicketPlace>,
    /// The slot kept for a waiting ticket whose job starts, and the waiting
    /// tickets that asked for one (`slots/kept.rs`). In memory only.
    kept: Option<kept::Kept>,
    seekers: HashMap<TicketId, kept::Seeker>,
    woken: HashMap<TicketId, holds::Woken>,
    slot_wake: Option<Arc<crate::dispatcher::Wake>>,
    hold_logs: HashMap<(TicketId, Rule), holds::LoggedHold>,
    /// The keys `yard job stop` took out of the queue: none waits or is given
    /// a slot again. A key names one job, so none is used twice. In memory
    /// only; after a restart the gate reads the stop from the record.
    withdrawn: HashSet<String>,
    /// How many takes have arrived, to number each new place.
    arrivals: u64,
    /// How many reads of who is a fix have begun, and the newest of them
    /// whose result was applied: a read that began before an applied one is
    /// stale and is dropped (t-686).
    pub(super) reads_begun: u64,
    pub(super) reads_applied: u64,
    /// Start of the last host-wide refresh. A deadline, not an owned lease:
    /// another waiter can refresh even if the previous reader never returns.
    refresh_started: Option<Instant>,
    /// What the host last read of its disks and memory; `None` before its
    /// first reading, and then nothing is guarded.
    gauges: Option<Gauges>,
    /// Bytes cleared since `gauges` were read, short of the next whole GB
    /// [`BuildSlots::freed`] has not yet counted in them.
    freed_bytes: u64,
    /// A worker registered and has sent no reading since: nothing starts
    /// and no ticket is placed on the host until its first one arrives.
    unread: bool,
    /// yardd restarted and the host's worker has not registered since, so
    /// the holds kept from before the restart are not yet restored: no build
    /// or test is given a slot until they are, since the slots look free
    /// while running builds still hold them (t-922, t-1230). The restore
    /// itself reserves them without this test.
    restoring: bool,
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
    /// A shorter [`START_SPACING`], for the restart suite ([`test_spacing`]).
    spacing: Option<Duration>,
    /// The clock the start spacing is read on; the system's when none is
    /// set. A test sets a fake one.
    clock: Option<Arc<dyn Clock>>,
    /// How often a waiting build asks again who is a red main's fix;
    /// [`REFRESH_EVERY`] when none is set. A test sets a shorter one.
    refresh_every: Option<Duration>,
    /// The host's test slots (`slots/test_slots.rs`).
    tests: test_slots::TestPool,
    /// The build slot each ticket's last build took, which its next prefers
    /// (ci-throughput.md section 5). In memory only.
    last_slot: HashMap<TicketId, u32>,
}

/// The restart suite's spacing (t-1530): `YARD_TEST_START_SPACING_MS`, so
/// its real yardd does not wait out [`START_SPACING`] in real time. Debug
/// builds only.
fn test_spacing() -> Option<Duration> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let ms = std::env::var_os("YARD_TEST_START_SPACING_MS")?;
    Some(Duration::from_millis(ms.to_str()?.parse().ok()?))
}

/// How often a waiting build asks again who is a red main's fix, when no
/// slot has freed for it.
pub(crate) const REFRESH_EVERY: Duration = Duration::from_secs(1);

/// The clock counts from the process's start, and a ticket moved here may
/// have waited since before it: this much room holds that wait's start, so
/// the order compares it like any other.
const CLOCK_ROOM: Duration = Duration::from_secs(100 * 365 * 24 * 3600);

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
    /// Whether actual free space, independent of slot and promise holds,
    /// is below this repo's floor.
    fn disk_shortage(&self, need: &Need) -> bool {
        self.gauges
            .as_ref()
            .and_then(Gauges::lanes_disk)
            .is_some_and(|disk| {
                need.disk_gb > 0 && disk.free_gb < need.disk_gb.saturating_add(disk.min_free_gb)
            })
    }

    /// Forget disk waits which expired or whose actual shortage ended.
    fn prune_disk_waits(&mut self) {
        let now = self.monotonic();
        let disk = self.gauges.as_ref().and_then(Gauges::lanes_disk);
        self.disk_waiting.retain(|_, (need, until)| {
            until.is_none_or(|until| now < until)
                && disk.is_none_or(|disk| {
                    need.disk_gb > 0 && disk.free_gb < need.disk_gb.saturating_add(disk.min_free_gb)
                })
        });
        self.restored_disk.retain(|_, need| {
            disk.is_none_or(|disk| {
                need.disk_gb > 0 && disk.free_gb < need.disk_gb.saturating_add(disk.min_free_gb)
            })
        });
    }

    /// Now on the spacing clock's monotonic time, [`CLOCK_ROOM`] past its
    /// zero.
    fn monotonic(&self) -> Duration {
        CLOCK_ROOM
            + match &self.clock {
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
        let spacing = self.spacing.unwrap_or(START_SPACING);
        if !self.unclaimed.is_empty() {
            return Some(spacing);
        }
        let since = self.monotonic().as_nanos() as i128 - self.last_start?;
        let left = spacing.as_nanos() as i128 - since;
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
    fn reap(&mut self) -> Vec<(String, u32)> {
        let now = Instant::now();
        let overdue: Vec<(String, u32)> = self
            .unclaimed
            .iter()
            .filter(|(_, by)| **by <= now)
            .filter_map(|(key, _)| self.numbers.get(key).map(|number| (key.clone(), *number)))
            .collect();
        for (key, _) in &overdue {
            self.give_back(key);
        }
        overdue
    }

    /// Give back the slot `key` holds.
    fn give_back(&mut self, key: &str) {
        let now = self.monotonic();
        self.ended(key, now);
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
    /// holding a slot, under the host's ceiling. A cap of 0 is a drain: it
    /// starts nothing, a red main's fix included (P-9481).
    fn job_room(&self, ask: &JobAsk) -> bool {
        let used = self.jobs.len();
        if self.job_cap.is_none_or(|cap| used < cap as usize) {
            return true;
        }
        ask.fix
            && self.job_cap != Some(0)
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
    /// build that is not a red main's fix, a waiting fix that would fit;
    /// then, for an unmarked build, a waiting marked one that would fit.
    fn held(&self, cap: u32, need: &Need) -> Option<HeldBack> {
        if let Some(why) = self.fits(cap, need) {
            return Some(why);
        }
        if need.fix {
            return None;
        }
        if let Some(fix) = self
            .fixes
            .values()
            .find(|fix| self.fits(cap, fix).is_none())
        {
            return Some(HeldBack::MainFix { ticket: fix.ticket });
        }
        if need.level != crate::types::Priority::Urgent
            && let Some(urgent) = self
                .waiting
                .values()
                .filter(|waits| waits.level == crate::types::Priority::Urgent)
                .find(|waits| self.fits(cap, waits).is_none())
        {
            return Some(HeldBack::Urgent {
                ticket: urgent.ticket,
            });
        }
        // A waiting build marked for this host goes before unmarked ones of
        // its level or below, a host check included; an urgent build is not
        // held by it (DECISION-1102-1).
        if need.marked || need.level == crate::types::Priority::Urgent {
            return None;
        }
        self.waiting
            .values()
            .filter(|waits| waits.marked && waits.level <= need.level)
            .find(|waits| self.fits(cap, waits).is_none())
            .map(|waits| HeldBack::Marked {
                ticket: waits.ticket,
            })
    }

    /// What holds a build asking `need` on the host alone, waiters aside.
    fn fits(&self, cap: u32, need: &Need) -> Option<HeldBack> {
        self.fits_beside(cap, need, &[])
    }

    /// [`Taken::fits`] as if the builds in `beside` held slots too.
    fn fits_beside(&self, cap: u32, need: &Need, beside: &[&Need]) -> Option<HeldBack> {
        // A slot kept for another ticket is as taken as a held one.
        let promised = self.kept_from(need);
        let running = || {
            let kept = promised.map(|(_, kept)| kept);
            self.keys.values().chain(beside.iter().copied()).chain(kept)
        };
        // A merge check's reserved slot is kept from every build but the
        // checks and a red main's fix, which goes ahead of them too.
        let kept = if need.first || need.fix || need.level == crate::types::Priority::Urgent {
            0
        } else {
            // Only checks that could actually take a slot reserve one. Check
            // their own needs, not the later build's, without reserving for
            // other checks recursively (a check itself has `first`).
            let mut checks: Vec<_> = self
                .waiting
                .iter()
                .filter(|(_, waits)| {
                    waits.first
                        && waits.level != crate::types::Priority::Urgent
                        && (!need.marked || waits.marked)
                })
                .collect();
            checks.sort_by_key(|(key, _)| self.turn(key));
            let mut reserved = Vec::new();
            for (_, check) in checks {
                if self.fits_beside(cap, check, &reserved).is_none() {
                    reserved.push(check);
                }
            }
            reserved.len()
        };
        if self.restoring {
            return Some(HeldBack::Restoring);
        }
        let used = self.keys.len() + beside.len() + kept;
        if used >= cap as usize {
            return Some(HeldBack::Full);
        }
        if let Some((ticket, _)) = promised
            && used + 1 >= cap as usize
        {
            return Some(HeldBack::Queued {
                ticket: Some(ticket),
            });
        }
        if self.clearing.contains_key(&need.repo) {
            return Some(HeldBack::Clearing {
                repo: need.repo.clone(),
            });
        }
        if let Some(builds) = need.builds {
            let of_repo = running().filter(|held| held.repo == need.repo).count();
            if of_repo >= builds as usize {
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
            let promised: u64 =
                running().map(|held| held.mem_mb).sum::<u64>() + self.tests.promised().0;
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
            let promised: u64 =
                running().map(|held| held.disk_gb).sum::<u64>() + self.tests.promised().1;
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
            taken: Mutex::new(Taken {
                spacing: test_spacing(),
                ..Taken::default()
            }),
            changed: Condvar::new(),
            ledger: std::sync::OnceLock::new(),
            host: std::sync::OnceLock::new(),
            wake: std::sync::OnceLock::new(),
            #[cfg(test)]
            hold_lines: Mutex::new(Vec::new()),
        }
    }

    /// Name the host for lifecycle logging, even without a ledger.
    pub(crate) fn set_host(&self, host: &str) {
        let _ = self.host.set(host.to_string());
    }

    fn log(&self, action: &str, key: &str, number: u32, reason: Option<&str>) {
        if let Some(host) = self.host.get() {
            match reason {
                Some(reason) => eprintln!(
                    "yardd: build slot {action} key={key} host={host} slot={number} reason={reason}"
                ),
                None => eprintln!("yardd: build slot {action} key={key} host={host} slot={number}"),
            }
        }
    }

    /// Read the start spacing on `clock` from now on: a test's fake clock.
    #[cfg(test)]
    pub(crate) fn set_clock(&self, clock: Arc<dyn Clock>) {
        self.lock().clock = Some(clock);
    }

    /// Ask who is a red main's fix every `every` while a build waits: a
    /// test's shorter [`REFRESH_EVERY`].
    #[cfg(test)]
    pub(crate) fn set_refresh(&self, every: Duration) {
        self.lock().refresh_every = Some(every);
    }

    /// Keep this host's holds in `ledger`, so a restart finds them again.
    pub(crate) fn keep_in(&self, host: &str, ledger: Arc<dyn HoldLedger>) {
        self.set_host(host);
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
                started_ms: None,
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

    /// Read the kept holds of `yard slot run`s and free each claimed one whose
    /// command is over (repos.md, The command), at most every [`ENDS_EVERY`]:
    /// the dispatcher's tick calls it, and so does a take that finds no slot.
    pub(crate) fn sweep_holds(&self) {
        let mut taken = self.lock();
        self.reap_ended(&mut taken);
    }

    /// [`BuildSlots::sweep_holds`] without waiting out [`ENDS_EVERY`].
    #[cfg(test)]
    pub(crate) fn sweep_holds_now(&self) {
        let mut taken = self.lock();
        taken.ends_read = None;
        self.reap_ended(&mut taken);
    }

    /// Give back every claimed slot whose hold is past its deadline, whatever
    /// still runs (D-848-1, [`HoldLedger::expired`]), and, on a host yardd
    /// runs, every one whose guard and command's group are gone, as yardd's
    /// start does ([`super::reserve_unfinished`]): a guard killed outright
    /// never frees its slot. A worker host's live holds are judged by its
    /// guard listings ([`crate::service::dead_holds`]) and, each sweep, by the
    /// guards it names now ([`HoldLedger::check_on_worker`]). A slot of any
    /// kind held for a job the store has as ended goes too
    /// ([`BuildSlots::reap_ended_jobs`]). Reads the kept holds at most every
    /// [`ENDS_EVERY`]; whether a slot was given back.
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
        let holds = ledger.holds(host);
        let mut gave = self.reap_ended_jobs(taken, ledger.as_ref(), &holds);
        for hold in holds {
            let ended = ledger.passed(&hold, now_ms);
            let claimed = hold.claim_by_ms.is_none() && !taken.unclaimed.contains_key(&hold.key);
            let run = hold.key.contains(crate::service::slot::MARK);
            if !run || !claimed || !taken.keys.contains_key(&hold.key) {
                continue;
            }
            if ended {
                if !ledger.expired(&hold) {
                    continue;
                }
            } else if here && hold.guard_pid.is_some() && !ledger.runs(&hold) {
                ledger.dropped(&hold.key);
            } else {
                if !here && hold.guard_pid.is_some() {
                    ledger.check_on_worker(&hold);
                }
                continue;
            }
            let reason = if ended {
                "past deadline"
            } else {
                "command gone"
            };
            if let Some(number) = taken.numbers.get(&hold.key) {
                self.log("free", &hold.key, *number, Some(reason));
            }
            taken.give_back(&hold.key);
            gave = true;
        }
        if gave {
            self.changed.notify_all();
        }
        gave
    }

    /// Give back every build, test and job slot held for a job the store has
    /// as ended, and drop its hold from `holds`, the host's kept ones: the net
    /// under the paths that end a job (t-1969). A `yard slot run`'s hold is
    /// left to its own end. Whether a slot was given back.
    fn reap_ended_jobs(
        &self,
        taken: &mut Taken,
        ledger: &dyn HoldLedger,
        holds: &[crate::store::SlotHold],
    ) -> bool {
        let keys: BTreeSet<String> = taken
            .keys
            .keys()
            .chain(taken.jobs.keys())
            .chain(taken.tests.keys())
            .chain(holds.iter().map(|hold| &hold.key))
            .filter(|key| !key.contains(crate::service::slot::MARK))
            .cloned()
            .collect();
        if keys.is_empty() {
            return false;
        }
        let mut gave = false;
        for key in ledger.ended(&Vec::from_iter(keys)) {
            let kept = holds.iter().any(|hold| hold.key == key);
            if kept && !taken.keys.contains_key(&key) {
                ledger.dropped(&key);
            }
            gave |= self.give_back_all(taken, &key, "job ended");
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

    /// Whether the job cap in effect is 0: a drain, which starts nothing
    /// (P-9481).
    pub(crate) fn job_cap_is_zero(&self) -> bool {
        self.lock().job_cap == Some(0)
    }

    /// How many job slots are taken.
    pub fn jobs_in_use(&self) -> usize {
        self.lock().jobs.len()
    }

    /// Whether `key` holds a job slot or a build slot. A job takes its slot
    /// before its runner is asked to start it, and one still queued holds
    /// none.
    pub(crate) fn holds(&self, key: &str) -> bool {
        let taken = self.lock();
        taken.jobs.contains_key(key) || taken.keys.contains_key(key)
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
    pub(crate) fn job_waiting(&self) -> Vec<TicketId> {
        self.lock().job_waiters.keys().copied().collect()
    }

    /// A tick of the dispatcher begins: the slots given in the last no
    /// longer explain a refusal (worker.md section 6b).
    pub(crate) fn begin_tick(&self) {
        self.lock().granted.clear();
    }

    /// A pass over `ticket` ended. A ticket whose job was refused in that
    /// pass keeps its place for the retry; one whose pass ended without
    /// asking again (it parked, was held, lost its lane, closed, or went on
    /// to something that takes no job slot) does not wait any longer, so it
    /// never keeps a slot from a ticket that will ask. A build slot kept for
    /// the ticket is let go.
    pub(crate) fn end_pass(&self, ticket: TicketId) {
        let mut taken = self.lock();
        if taken.end_seek(ticket) {
            self.changed.notify_all();
        }
        self.end_holds(&mut taken);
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
    pub(crate) fn keep_job_waiter(&self, ticket: TicketId) {
        if let Some(waiter) = self.lock().job_waiters.get_mut(&ticket) {
            waiter.asked = true;
        }
    }

    /// `ticket` no longer waits for a job slot here: it is waiting for
    /// something else, or took one elsewhere.
    pub(crate) fn forget_job_waiter(&self, ticket: TicketId) {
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
    pub(crate) fn retain_job(&self, key: &str) {
        let mut taken = self.lock();
        if taken.jobs.contains_key(key) {
            taken.ambiguous.insert(key.to_string());
        }
    }

    /// A host registered, listing the jobs it has as `listed` (key, whether
    /// still pending). A launch kept by [`BuildSlots::retain_job`] that the
    /// host lists is a job: it keeps its slot, to end as any. One it does not
    /// list never started: its slot is freed.
    pub(crate) fn reconcile_jobs(&self, listed: &[(String, bool)]) {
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
        taken.prune_disk_waits();
        taken.freed_bytes = 0;
        drop(taken);
        self.changed.notify_all();
    }

    /// Count `bytes` more free on the host's lanes disk, as after a clear,
    /// on top of the latest reading, which a heartbeat that arrives meanwhile
    /// has already replaced; the next reading supersedes it. Bytes short of a
    /// whole GB are kept for the next clear. Builds waiting on the disk look
    /// again.
    pub(crate) fn freed(&self, bytes: u64) {
        let mut taken = self.lock();
        taken.freed_bytes += bytes;
        let whole = taken.freed_bytes / 1_000_000_000;
        taken.freed_bytes %= 1_000_000_000;
        if let Some(gauges) = taken.gauges.as_mut() {
            gauges.freed_gb(whole);
        }
        taken.prune_disk_waits();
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

    /// Hold every take on the host while its holds kept from before a
    /// restart are not restored (`true`), or let them go once they are
    /// (`false`); waiting takes look again.
    pub(crate) fn set_restoring(&self, restoring: bool) {
        self.lock().restoring = restoring;
        self.changed.notify_all();
    }

    /// Whether the host's worker has sent no reading since it registered.
    pub(crate) fn unread(&self) -> bool {
        self.lock().unread
    }

    pub(crate) fn gauges(&self) -> Option<Gauges> {
        self.lock().gauges.clone()
    }

    /// Why the host is past `limit` by its latest reading, if it is.
    pub(crate) fn passed(&self, limit: Limit) -> Option<String> {
        self.lock()
            .gauges
            .as_ref()
            .and_then(|gauges| gauges.passed(limit))
    }

    /// The host's latest reading and the limits it is past by it, as
    /// `yard status` and the console's System show them.
    pub(crate) fn gauges_json(&self) -> serde_json::Value {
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
    pub(crate) fn past_a_limit(&self) -> Option<(Limit, String)> {
        let taken = self.lock();
        let gauges = taken.gauges.as_ref()?;
        Limit::ALL
            .into_iter()
            .find_map(|limit| gauges.passed(limit).map(|why| (limit, why)))
    }

    /// Note that work waited on `limit`: `ticket`, when it is placed on
    /// this host, is held by it.
    pub(crate) fn note_guarded(&self, limit: Limit, ticket: Option<TicketId>) {
        let mut taken = self.lock();
        let held = taken.guarded.entry(limit).or_default();
        held.extend(ticket);
    }

    /// The tickets held on `limit` since it was last cleared; `None` when
    /// no work has waited on it.
    pub(crate) fn guarded(&self, limit: Limit) -> Option<BTreeSet<TicketId>> {
        self.lock().guarded.get(&limit).cloned()
    }

    /// The limit cleared: forget what waited on it.
    pub(crate) fn clear_guarded(&self, limit: Limit) {
        self.lock().guarded.remove(&limit);
    }

    /// Restore a previously held ticket until its next pass establishes its wait.
    pub(crate) fn restore_disk_wait(&self, need: Need) {
        if let Some(ticket) = need.ticket {
            self.lock().restored_disk.insert(ticket, need);
        }
    }

    /// The next pass has established whether this ticket still waits.
    pub(crate) fn clear_restored_disk_wait(&self, ticket: TicketId) {
        self.lock().restored_disk.remove(&ticket);
    }

    /// Build waits caused by actual free space, including a bounded retry gap.
    /// Promises are not subtracted; this is not a host-wide guard.
    pub fn disk_shortages(&self) -> Vec<(Option<TicketId>, String, u64, u64)> {
        let mut taken = self.lock();
        taken.prune_disk_waits();
        let Some(disk) = taken.gauges.as_ref().and_then(Gauges::lanes_disk) else {
            return Vec::new();
        };
        let mut shortages: Vec<_> = taken
            .disk_waiting
            .values()
            .map(|(need, _)| need)
            .chain(
                taken
                    .restored_disk
                    .values()
                    .filter(|need| taken.disk_shortage(need)),
            )
            .map(|need| {
                (
                    need.ticket,
                    need.repo.clone(),
                    disk.free_gb,
                    need.disk_gb.saturating_add(disk.min_free_gb),
                )
            })
            .collect();
        shortages.sort();
        shortages
    }

    /// How many starts are waiting for a slot.
    pub fn queued(&self) -> usize {
        self.lock().queued
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, Taken> {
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
    pub(crate) fn reserve_with(&self, key: &str, handle: Option<&JobHandle>, need: Need) {
        self.reserve_numbered(key, handle, need, None);
    }

    /// [`BuildSlots::reserve_with`] keeping the slot's number, `slot`, when
    /// the job's start recorded one (`check.started`), so no later build is
    /// given the checkout and directory it still uses.
    pub(crate) fn reserve_numbered(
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
    pub(crate) fn take_noting(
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
    pub(crate) fn take_unless(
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
    /// ([`REFRESH_EVERY`]) whether the ticket is still a red main's fix: a mark cleared, or main
    /// gone green, while the build waits sends it back to the plain order,
    /// and a mark set since takes it to the front (order.md, Amendment
    /// 2026-12-12). `fix_now` runs outside the slots' lock.
    pub(crate) fn take_refreshing(
        &self,
        key: &str,
        bound: Duration,
        need: &Need,
        noted: &dyn Fn(&HeldBack),
        gone: &mut dyn FnMut() -> bool,
        fix_now: &mut dyn FnMut(&Need) -> bool,
    ) -> Result<u32, HeldBack> {
        self.take_refreshing_marked(key, bound, need, noted, gone, fix_now, &mut |_| None)
    }

    /// [`BuildSlots::take_refreshing`], and `marks` reads again, with the
    /// fix status, whether each waiting build's ticket is marked for this
    /// host and its effective level (`None` keeps what was seen), so a mark
    /// or a priority changed while the slot is full orders the next
    /// admission (DECISION-1102-1).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn take_refreshing_marked(
        &self,
        key: &str,
        bound: Duration,
        need: &Need,
        noted: &dyn Fn(&HeldBack),
        gone: &mut dyn FnMut() -> bool,
        fix_now: &mut dyn FnMut(&Need) -> bool,
        marks: &mut dyn FnMut(&Need) -> Mark,
    ) -> Result<u32, HeldBack> {
        let deadline = Instant::now() + bound;
        let mut need = need.clone();
        let mut synced = false;
        // An ask's first look reads even when held: one with no time to
        // wait has no other.
        let mut arriving = true;
        // Read before the slots' lock is taken.
        let stops = match (&self.ledger.get(), need.ticket) {
            (Some((_, ledger)), Some(ticket)) => ledger.stops(ticket),
            _ => None,
        };
        let left_merge = match (&self.ledger.get(), need.ticket) {
            (Some((_, ledger)), Some(ticket)) if need.first => ledger.left_merge(ticket),
            _ => None,
        };
        let mut taken = self.lock();
        if taken.withdrawn.contains(key) {
            return Err(HeldBack::Stopped);
        }
        if let Some(number) = taken.numbers.get(key).copied() {
            // A run asking again never heard of its grant: its time to claim
            // the slot starts over.
            if let (Some(until), Some(within)) = (taken.unclaimed.get_mut(key), need.claim_within) {
                *until = Instant::now() + within;
            }
            return Ok(number);
        }
        taken.queued += 1;
        taken.refresh_started.get_or_insert_with(Instant::now);
        let now = taken.monotonic();
        taken.arrive(key, &need, stops, left_merge, now);
        taken.waiting.insert(key.to_string(), need.clone());
        if need.fix {
            taken.fixes.insert(key.to_string(), need.clone());
        }
        self.changed.notify_all();
        let mut cause = None;
        let mut timed_out = false;
        let granted = loop {
            // Who is a fix is read again before this build is given a slot
            // (when it begins to ask, and about once a second), not only as
            // of when each began to wait, so the order follows the state as
            // the slot frees. A later wake that leaves it held reads nothing
            // more: the read is of the store for every waiter, and waiters
            // wake often (t-2988).
            let fits = taken.fits(self.cap(), &need).is_none();
            let every = taken.refresh_every.unwrap_or(REFRESH_EVERY);
            let refresh_due = taken
                .refresh_started
                .is_none_or(|started| started.elapsed() >= every);
            let wanted = !synced
                && fits
                && (std::mem::take(&mut arriving) || {
                    let waits = taken.waiting.get(key).unwrap_or(&need);
                    let now = taken.monotonic();
                    taken.held_in_turn(self.cap(), key, waits, now).is_none()
                });
            if refresh_due || wanted {
                taken.refresh_started = Some(Instant::now());
                let others: Vec<(String, Need)> = taken
                    .waiting
                    .iter()
                    // An absent check's rank follows the state too (t-1509).
                    .chain(taken.absent(taken.monotonic()))
                    .map(|(other, waits)| (other.clone(), waits.clone()))
                    .collect();
                taken.reads_begun += 1;
                let read = taken.reads_begun;
                drop(taken);
                let mut now: Vec<(String, bool, Mark)> = Vec::new();
                for (other, waits) in others {
                    let fix = if other == key {
                        fix_now(&need)
                    } else {
                        fix_now(&waits)
                    };
                    let mark = match other == key {
                        true => marks(&need),
                        false => marks(&waits),
                    };
                    now.push((other, fix, mark));
                }
                taken = self.lock();
                // A read begun while the slot was full is not the read at the
                // free, even if the slot freed while it was out (t-686).
                synced = fits;
                let mut changed = false;
                // A read that began before one already applied is stale.
                let stale = read < taken.reads_applied;
                taken.reads_applied = taken.reads_applied.max(read);
                for (other, fix, mark) in now {
                    if stale {
                        break;
                    }
                    let Some(waits) = taken.waiting.get_mut(&other) else {
                        changed |= taken.refresh_absent(&other, fix, mark);
                        continue;
                    };
                    if other == key {
                        need.fix = fix;
                    }
                    let mut moved = false;
                    if let Some((marked, level)) = mark {
                        if (waits.marked, waits.level) != (marked, level) {
                            waits.marked = marked;
                            waits.level = level;
                            moved = true;
                        }
                        if other == key {
                            need.marked = marked;
                            need.level = level;
                        }
                    }
                    if waits.fix == fix {
                        changed |= moved;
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
            for (reaped, number) in taken.reap() {
                self.log("free", &reaped, number, Some("claim overdue"));
                self.forget(&reaped);
            }
            // Another build's read may have changed whether this one is a fix,
            // marked for this host, or at what level.
            if let Some(waits) = taken.waiting.get(key) {
                need.fix = waits.fix;
                need.marked = waits.marked;
                need.level = waits.level;
            }
            // Stopped while it waited: it leaves the queue with no slot.
            if taken.withdrawn.contains(key) {
                break Err(HeldBack::Stopped);
            }
            let now = taken.monotonic();
            self.end_holds(&mut taken);
            let why = match taken.held_in_turn(self.cap(), key, &need, now) {
                Some(_) if self.reap_ended(&mut taken) => continue,
                Some(decision) => {
                    let wanted = self.observe_holds(&mut taken, &decision.holds);
                    let recheck = decision.holds.iter().any(|hold| {
                        hold.rule != Rule::KeptJob && !taken.protects(Some(hold.ticket), now)
                    });
                    if !wanted.is_empty() {
                        drop(taken);
                        self.wake_tickets(wanted);
                        taken = self.lock();
                    }
                    if recheck {
                        continue;
                    }
                    decision.why
                }
                // Freed just above, by a claim overdue: read first.
                None if !synced => continue,
                None => {
                    // The slot is given only once its hold is kept, so a
                    // restart finds every slot in use.
                    let number = taken.preferred_free(&need);
                    match self.keep(key, number, &need) {
                        Ok(()) => {
                            let began = taken.turn(key).unwrap_or(now);
                            taken.served(key, need.first, now);
                            self.waited(key, now.saturating_sub(began));
                            break Ok(number);
                        }
                        Err(why) => HeldBack::Unkept { why },
                    }
                }
            };
            if taken.disk_shortage(&need) {
                taken
                    .disk_waiting
                    .insert(key.to_string(), (need.clone(), None));
            } else {
                taken.disk_waiting.remove(key);
            }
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
            if left.is_zero() {
                timed_out = true;
                break Err(why);
            }
            if gone() {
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
        if taken.queued == 0 {
            taken.refresh_started = None;
        }
        taken.waiting.remove(key);
        if timed_out && taken.disk_shortage(&need) {
            let grace = Duration::from_secs(need.retry_secs.max(30)) + order::AWAY_PAST;
            let until = taken.monotonic().saturating_add(grace);
            taken
                .disk_waiting
                .insert(key.to_string(), (need.clone(), Some(until)));
        } else {
            taken.disk_waiting.remove(key);
        }
        taken.fixes.remove(key);
        if granted.is_err() {
            let now = taken.monotonic();
            taken.unserved(key, &need, now);
        }
        if let Ok(number) = granted {
            if need.claim_within.is_none() {
                taken.started();
            }
            taken.keys.insert(key.to_string(), need.clone());
            taken.numbers.insert(key.to_string(), number);
            if need.fix || need.first || need.level == crate::types::Priority::Urgent {
                taken.displace_kept(self.cap());
            }
            self.log("grant", key, number, None);
            if let Some(ticket) = need.ticket {
                taken.last_slot.insert(ticket, number);
            }
            if let Some(within) = need.claim_within {
                taken
                    .unclaimed
                    .insert(key.to_string(), Instant::now() + within);
            }
        }
        self.end_holds(&mut taken);
        self.changed.notify_all();
        granted
    }

    /// Give the slot `key` holds back unless its guard claims it within
    /// `within`: for a hold restored with the end it was kept with.
    pub(crate) fn lend(&self, key: &str, within: Duration) {
        self.lock()
            .unclaimed
            .insert(key.to_string(), Instant::now() + within);
    }

    /// The guard of the slot `key` holds it, running as `pid`: whether the
    /// slot is still the key's. False once it was given back; an error when
    /// the claim could not be kept, which leaves the slot unclaimed.
    pub(crate) fn claim(&self, key: &str, pid: Option<u32>) -> Result<bool, String> {
        let mut taken = self.lock();
        for (reaped, number) in taken.reap() {
            self.log("free", &reaped, number, Some("claim overdue"));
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
            let first = taken.unclaimed.remove(key).is_some();
            // Only that first claim ends places: naming the pid later must
            // not end one the ticket began since.
            if first {
                if let Some(number) = taken.numbers.get(key) {
                    self.log("claim", key, *number, None);
                }
                taken.claimed(key);
                self.end_holds(&mut taken);
                self.changed.notify_all();
            }
            taken.started();
        }
        Ok(true)
    }

    /// A build started `ago` before now, as the store kept it across a
    /// restart: the next start waits out what remains of its 30 seconds.
    pub(crate) fn restore_start(&self, ago: Duration) {
        let mut taken = self.lock();
        let at = taken.monotonic().as_nanos() as i128 - ago.as_nanos() as i128;
        // A start the gate saw since is newer than the oldest build the store
        // still holds a slot for: a reconnect does not move the clock back.
        taken.last_start = Some(taken.last_start.map_or(at, |last| last.max(at)));
    }

    /// Whether the slot `key` holds waits for its guard to claim it.
    #[cfg(test)]
    pub(crate) fn is_unclaimed(&self, key: &str) -> bool {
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
    pub(crate) fn while_no_build_of<T>(
        &self,
        repo: &str,
        clear: impl FnOnce() -> T,
    ) -> Result<T, usize> {
        let mut taken = self.lock();
        for (reaped, number) in taken.reap() {
            self.log("free", &reaped, number, Some("claim overdue"));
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
    pub(super) fn bind(&self, key: &str, handle: &JobHandle) {
        let mut taken = self.lock();
        let holds = taken.keys.contains_key(key) || taken.jobs.contains_key(key);
        if holds || taken.keeps_for_job(key) {
            taken.ambiguous.remove(key);
            taken.handles.insert(handle.clone(), key.to_string());
        }
    }

    /// Stop the job under `key` and free its slot once the runner confirms
    /// the stop. A key holding no slot only stops.
    pub(crate) fn stop(&self, jobs: &dyn JobRunner, key: &str) -> Result<(), PortError> {
        jobs.stop(key)?;
        self.free_key_reason(key, "stop");
        Ok(())
    }

    /// Free the build slot `key` holds and leave its job slot, for a start
    /// that failed after taking both: the job slot's own rule decides it.
    /// Whether `key` holds a build slot.
    pub(in crate::service) fn holds_build(&self, key: &str) -> bool {
        self.lock().keys.contains_key(key)
    }

    /// Free the build slot of the check under `key` once `jobs` has seen it
    /// end, with no pass waiting on it: its result stays unread, for the
    /// ticket's next pass. The wait is the runner's own, so a failed check's
    /// rerun and base run come first, under the same slot.
    pub(in crate::service) fn free_ended_check(
        &self,
        jobs: &dyn JobRunner,
        key: &str,
        handle: &JobHandle,
    ) -> Result<(), PortError> {
        let Some(state) = jobs.wait_for(handle, Duration::ZERO)? else {
            return Ok(());
        };
        // One that lost its lane token has not ended: a pass gives it a new
        // one and it goes on, in this slot.
        if state == JobState::Failed && jobs.needs_token(handle) {
            return Ok(());
        }
        self.free_build(key);
        // A split check whose build passed still has its tests to start.
        if !(state == JobState::Succeeded && jobs.awaits_test(handle)) {
            self.end_split(handle);
        }
        Ok(())
    }

    pub(super) fn free_build(&self, key: &str) {
        let mut taken = self.lock();
        if let Some(number) = taken.numbers.remove(key) {
            self.log("free", key, number, Some("job ended"));
        }
        taken.unclaimed.remove(key);
        if taken.keys.remove(key).is_some() {
            self.forget(key);
            self.changed.notify_all();
        }
    }

    /// Free the build and job slots `key` holds, and any handle tied to it.
    pub fn free_key(&self, key: &str) {
        self.free_key_reason(key, "job ended");
    }

    /// Free a hold with the reason that triggered the transition.
    pub(crate) fn free_key_reason(&self, key: &str, reason: &str) {
        if self.give_back_key(&mut self.lock(), key, reason) {
            self.changed.notify_all();
        }
    }

    /// Give back a disconnected caller's grant only while it is still
    /// unclaimed. A retry may already have claimed the same key.
    pub fn free_unclaimed(&self, key: &str) -> bool {
        let mut taken = self.lock();
        if !taken.unclaimed.contains_key(key) {
            return false;
        }
        if self.give_back_key(&mut taken, key, "caller gone") {
            self.changed.notify_all();
        }
        true
    }

    /// Free every slot `key` holds, its test slot too: its job has ended.
    pub(crate) fn free_ended(&self, key: &str) {
        if self.give_back_all(&mut self.lock(), key, "job ended") {
            self.changed.notify_all();
        }
    }

    /// Give back the build, job and test slots `key` holds; whether it held
    /// any.
    fn give_back_all(&self, taken: &mut Taken, key: &str, reason: &str) -> bool {
        let test = taken.tests.free(key);
        self.give_back_key(taken, key, reason) || test
    }

    /// Give back the build and job slots `key` holds; whether it held
    /// either, or one was kept for its job.
    fn give_back_key(&self, taken: &mut Taken, key: &str, reason: &str) -> bool {
        taken.handles.retain(|_, held| held != key);
        taken.disk_waiting.remove(key);
        taken.ambiguous.remove(key);
        let now = taken.monotonic();
        taken.ended(key, now);
        let job = taken.jobs.remove(key).is_some();
        if let Some(number) = taken.numbers.remove(key) {
            self.log("free", key, number, Some(reason));
        }
        taken.unclaimed.remove(key);
        let build = taken.keys.remove(key).is_some();
        if build {
            self.forget(key);
        }
        let kept = taken.unkeep_job(key);
        self.end_holds(taken);
        build || job || kept
    }

    pub(super) fn free_handle(&self, handle: &JobHandle) {
        let key = self.lock().handles.get(handle).cloned();
        if let Some(key) = key {
            self.free_key(&key);
        }
    }

    /// Block until `what` holds of the slots. For tests that need to know a
    /// start reached the queue.
    #[cfg(test)]
    #[track_caller]
    pub(super) fn until(&self, what: impl Fn(&Taken) -> bool) {
        self.until_within(Duration::from_secs(60), what);
    }

    #[cfg(test)]
    #[track_caller]
    fn until_within(&self, bound: Duration, what: impl Fn(&Taken) -> bool) {
        let deadline = Instant::now() + bound;
        let mut taken = self.lock();
        while !what(&taken) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(
                !left.is_zero(),
                "timed out waiting for gate condition after {bound:?}"
            );
            taken = self
                .changed
                .wait_timeout(taken, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Block until `count` starts wait for a slot.
    #[cfg(test)]
    #[track_caller]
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

#[cfg(test)]
mod wait_tests {
    use super::*;

    #[test]
    fn an_unmet_gate_condition_panics_at_its_caller() {
        let panic = std::panic::catch_unwind(|| {
            let slots = BuildSlots::new(1);
            slots.until_within(Duration::from_millis(10), |_| false);
        })
        .expect_err("an unmet condition must time out");
        let message = panic.downcast_ref::<String>().unwrap();
        assert!(message.contains("timed out waiting for gate condition"));
    }
}
