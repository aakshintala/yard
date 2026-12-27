//! Running the members of a `group` node side by side (pipeline.md section
//! 1, "Groups"): starting each as soon as its slot is free, waiting on all of
//! them, and what one member's end, park, wait or stop does to the others.
//!
//! One thread does it all. A member's step is called once to start its job,
//! which ends in [`Halt::Running`], and once more when that job has ended,
//! on the record as it stood at the start.

use std::cell::{Cell, RefCell};
use std::time::Instant;

use super::*;
use crate::ports::job_runner::JobHandle;

/// A job that runs: what the wait for it and its end need.
pub(super) struct Running {
    pub key: String,
    pub job: JobId,
    pub handle: JobHandle,
    pub spec: Box<JobSpec>,
}

/// How long one look at the running members lasts, all of them together.
const LOOK: Duration = Duration::from_secs(1);
/// The least time between two looks, for a runner that answers at once.
const REST: Duration = Duration::from_millis(20);
/// The least and the most time before a member that waits is tried again.
const AGAIN: (Duration, Duration) = (Duration::from_secs(5), Duration::from_secs(60));

/// One member of a group while the pass runs it.
pub(super) struct Member {
    pub(super) node: String,
    /// What its review reads; `None` for a check.
    pub(super) review: Option<ReviewKind>,
    step: Step,
    /// The kind of job it runs.
    kind: JobKind,
    /// A review that has read the change, run for a merge's resolution.
    reread: bool,
    /// The record as it stood when the member started.
    facts: Box<Facts>,
    running: RefCell<Option<Box<Running>>>,
    ended: RefCell<Option<Result<JobState, PortError>>>,
    /// The receipt key a check started under.
    pub(super) receipt: RefCell<Option<crate::store::ReceiptKey>>,
    /// When it is tried again after a wait.
    again: Cell<Option<Instant>>,
}

impl Member {
    fn new(step: Step, node: &Node, facts: &Facts) -> Member {
        let review = match node.kind {
            NodeType::Review(kind) => Some(kind),
            _ => None,
        };
        let read = facts.reviewed_nodes.contains(&node.name);
        let kind = match (step, review) {
            (Step::Check, _) => JobKind::Check,
            (Step::Verify, _) => JobKind::Verify,
            // A node that read the change runs for a merge's resolution, and
            // one review of any node reads that.
            (_, Some(ReviewKind::Behaviour)) if !read => JobKind::Behaviour,
            _ => JobKind::Review,
        };
        Member {
            node: node.name.clone(),
            review,
            step,
            kind,
            reread: step == Step::Review && read,
            facts: Box::new(facts.clone()),
            running: RefCell::default(),
            ended: RefCell::default(),
            receipt: RefCell::default(),
            again: Cell::default(),
        }
    }

    /// Whether its job was started, so the call goes on from that job's end.
    pub(super) fn has_job(&self) -> bool {
        self.running.borrow().is_some()
    }

    /// Its job runs.
    pub(super) fn runs(&self, running: Box<Running>) {
        *self.running.borrow_mut() = Some(running);
    }

    /// Its job and how it ended, once.
    pub(super) fn take_ended(&self) -> Option<(Box<Running>, Result<JobState, PortError>)> {
        let ended = self.ended.borrow_mut().take()?;
        Some((self.running.borrow_mut().take()?, ended))
    }

    /// Whether the two are one job: a check is one run whatever node asks,
    /// one verify judges every open finding, and one review reads a merge's
    /// resolution.
    fn same_job(&self, other: &Member) -> bool {
        (self.kind == other.kind && matches!(self.kind, JobKind::Check | JobKind::Verify))
            || (self.reread && other.reread)
    }

    /// Whether it reads the change for the first time, which reads a merge's
    /// resolution too.
    fn reads_first(&self) -> bool {
        self.step == Step::Review && !self.reread
    }
}

/// The members of a group a pass still has to do with.
#[derive(Default)]
struct Group {
    /// Not started, or halted on a wait, in `members` order.
    waiting: Vec<Member>,
    running: Vec<Member>,
    /// The last wait a member halted on.
    wait: Option<Halt>,
    /// What ends the pass once the running members have ended.
    fatal: Option<Halt>,
}

impl Conductor<'_> {
    /// Run `step`: with the other members of its group when it is one of
    /// several that are due, or when what another left may join its park.
    pub(super) fn step_or_group(
        &self,
        step: Step,
        ticket: &Ticket,
        run: RunId,
        facts: &Facts,
        pr: Option<&PrRead>,
    ) -> Result<(), Halt> {
        let shape = self.shape(ticket);
        let due = shape.pipeline.group_due(shape, facts);
        let waits = shape.pipeline.group_waits(shape, facts);
        let beside = due.len() > 1 || !facts.open_findings.is_empty() || waits.len() > due.len();
        // The walk stops at the first member not done, parked or not: its step
        // stands for the group, and only the members due run.
        let grouped = waits.first().is_some_and(|(first, _)| *first == step);
        if facts.head.is_none() || !beside || due.is_empty() || !grouped {
            return self.step(step, ticket, run, facts, pr);
        }
        // Nor does any member start while one of them could add to a branch
        // whose merge may still land.
        if let Some((adds, _)) = due.iter().find(|(due, _)| move_head::due(*due, facts)) {
            return self.move_head(*adds, ticket, facts);
        }
        for (step, _) in &due {
            self.needs_yardd(*step, ticket)?;
        }
        let members = due
            .into_iter()
            .map(|(step, node)| Member::new(step, node, facts))
            .collect();
        self.run_group(ticket, run, facts, pr, members)
    }

    /// Run `members` side by side until each has ended, parked or can only
    /// wait. `Ok` sends the ticket back to its record.
    #[inline(never)]
    fn run_group(
        &self,
        ticket: &Ticket,
        run: RunId,
        facts: &Facts,
        pr: Option<&PrRead>,
        members: Vec<Member>,
    ) -> Result<(), Halt> {
        // What the check does to the branch before it runs is done before
        // any member reads it, and not under a job a dead pass left.
        if members.iter().any(|member| member.step == Step::Check)
            && self.store.unfinished_jobs(ticket.id)?.is_empty()
        {
            let worktree = need(&facts.worktree, "a worktree")?;
            let head = need(&facts.head, "a commit")?;
            if self.unrecorded_head(ticket.id, worktree, head)?
                || self.commit_placed_author_work(ticket.id, facts, worktree)?
            {
                return Ok(());
            }
        }
        let mut group = Group {
            waiting: members,
            ..Group::default()
        };
        let mut renewed = Instant::now();
        loop {
            let moved = self.start_members(ticket, run, facts, pr, &mut group)?;
            if group.running.is_empty() {
                if let Some(fatal) = group.fatal {
                    return Err(fatal);
                }
                if group.waiting.is_empty() {
                    return Ok(());
                }
                if moved {
                    continue;
                }
                return Err(group
                    .wait
                    .unwrap_or(Halt::Error(ConductorError::Missing("a member to run"))));
            }
            self.watch_members(ticket, run, pr, &mut group)?;
            self.renew_group(ticket, facts, &group, &mut renewed)?;
        }
    }

    /// Try each member that waits and may start now. Whether any of them
    /// started or needs no job any more.
    #[inline(never)]
    fn start_members(
        &self,
        ticket: &Ticket,
        run: RunId,
        first: &Facts,
        pr: Option<&PrRead>,
        group: &mut Group,
    ) -> Result<bool, Halt> {
        let idle = group.running.is_empty();
        let now = Instant::now();
        let ready = |member: &Member| idle || member.again.get().is_none_or(|again| again <= now);
        let mut moved = false;
        let mut at = 0;
        while at < group.waiting.len() {
            if group.fatal.is_some() {
                group.waiting.clear();
                break;
            }
            let member = &group.waiting[at];
            // A red main is waited for, or main merged, once the others have
            // ended (D-1736-1).
            let last = member.step == Step::Check
                && first.check_failed.is_none()
                && first.check_main_red.is_some()
                && first.check_main_red == first.head;
            let held = (group.waiting[..at].iter().chain(&group.running))
                .any(|other| member.same_job(other))
                || (member.reread
                    && (group.waiting.iter().chain(&group.running)).any(Member::reads_first))
                || (last && group.waiting.len() + group.running.len() > 1);
            if held || !ready(member) {
                at += 1;
                continue;
            }
            let mut member = group.waiting.remove(at);
            if !member.has_job() {
                let facts = Facts::fold(&self.events(ticket.id)?);
                let shape = self.shape(ticket);
                let due = shape.pipeline.group_due(shape, &facts);
                let due = due.into_iter().find(|(_, node)| node.name == member.node);
                // Its work is done, or the ticket is to be placed again.
                let Some((step, node)) = due.filter(|_| {
                    facts.head == first.head
                        && facts.stop_pending.is_none()
                        && facts.close_reason.is_none()
                        && !facts.finished
                }) else {
                    moved = true;
                    continue;
                };
                member = Member::new(step, node, &facts);
            }
            let waiting = group.waiting.len();
            self.call_member(ticket, run, pr, member, at, group)?;
            match group.waiting.len() > waiting {
                true => at += 1,
                false => moved = true,
            }
        }
        Ok(moved)
    }

    /// Look at each running member once, and go on with those that ended.
    #[inline(never)]
    fn watch_members(
        &self,
        ticket: &Ticket,
        run: RunId,
        pr: Option<&PrRead>,
        group: &mut Group,
    ) -> Result<(), Halt> {
        let began = Instant::now();
        let look = LOOK.min(self.settings().lease() / 4) / group.running.len().max(1) as u32;
        let mut ended = false;
        let mut at = 0;
        while at < group.running.len() {
            let member = &group.running[at];
            let state = match &*member.running.borrow() {
                Some(running) => self.jobs.wait_for(&running.handle, look).transpose(),
                None => Some(Err(PortError::Failed {
                    port: "jobs",
                    message: "a member's job is gone".to_string(),
                })),
            };
            let Some(state) = state else {
                at += 1;
                continue;
            };
            ended = true;
            *member.ended.borrow_mut() = Some(state);
            let member = group.running.remove(at);
            let end = group.waiting.len();
            let running = group.running.len();
            self.call_member(ticket, run, pr, member, end, group)?;
            // Its retry runs, last of them: this look has seen the others
            // that follow only once it comes to them.
            if group.running.len() > running
                && let Some(retry) = group.running.pop()
            {
                group.running.insert(at, retry);
                at += 1;
            }
        }
        if !ended && let Some(rest) = REST.checked_sub(began.elapsed()) {
            std::thread::sleep(rest);
        }
        Ok(())
    }

    /// Call `member`'s step and file what it came to in `group`; one that
    /// waits goes back to `at` among those waiting. An error is one that
    /// leaves nothing to wait for.
    #[inline(never)]
    fn call_member(
        &self,
        ticket: &Ticket,
        run: RunId,
        pr: Option<&PrRead>,
        member: Member,
        at: usize,
        group: &mut Group,
    ) -> Result<(), Halt> {
        // The end of a job whose member halted on a wait was not written: the
        // job stays unfinished, and the member's next call takes it up.
        self.store.forget_job_end();
        let facts = &member.facts;
        let halt = match self.step_as(member.step, ticket, run, facts, pr, Some(&member)) {
            Ok(()) => return Ok(()),
            Err(halt) => halt,
        };
        let wait = match &halt {
            // The check's commit is to be replaced: nothing of it is read, and
            // the record says what runs next.
            Halt::Superseded => return Ok(()),
            Halt::Running => {
                group.running.push(member);
                return Ok(());
            }
            Halt::Park(report) if report.reason == ParkReason::Stopped => {
                for other in &group.running {
                    if let Some(running) = &*other.running.borrow() {
                        let log = "stopped: another job of the ticket was stopped";
                        self.stop_running(running, facts.head.as_ref(), log)?;
                    }
                }
                return Err(halt);
            }
            Halt::Park(report) => {
                let head = need(&facts.head, "a commit")?.clone();
                let event = Event::MemberParked {
                    member: member.node.clone(),
                    head,
                    park: report.clone(),
                };
                self.append(ticket.id, &event)?;
                return Ok(());
            }
            Halt::Wait(_, Wait::RateLimited(wait) | Wait::Held(wait, _)) => *wait,
            Halt::Error(ConductorError::Port(PortError::RateLimited { wait, .. })) => *wait,
            Halt::Wait(..)
            | Halt::Error(ConductorError::Port(
                PortError::HostDown { .. } | PortError::NoTools { .. },
            )) => AGAIN.0,
            Halt::Error(ConductorError::Store(StoreError::ClaimLost { .. })) => return Err(halt),
            Halt::Parked(_) | Halt::Error(_) => {
                group.fatal.get_or_insert(halt);
                return Ok(());
            }
        };
        let again = Instant::now() + wait.clamp(AGAIN.0, AGAIN.1);
        member.again.set(Some(again));
        group.wait = Some(halt);
        group.waiting.insert(at, member);
        Ok(())
    }

    /// Renew the claim once half its lease has gone by, as the wait for one
    /// job does (`wait_for_job`).
    #[inline(never)]
    fn renew_group(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        group: &Group,
        renewed: &mut Instant,
    ) -> Result<(), Halt> {
        let lease = self.settings().lease();
        if renewed.elapsed() < lease / 4 {
            return Ok(());
        }
        match self
            .store
            .renew_claim_for_work(ticket.id, &self.holder, lease)
        {
            Ok(true) => *renewed = Instant::now(),
            Ok(false) => Err(StoreError::ClaimLost {
                ticket: ticket.id,
                holder: self.holder.clone(),
            })?,
            Err(StoreError::Refused { ticket, reason }) => {
                for member in &group.running {
                    if let Some(running) = &*member.running.borrow() {
                        self.refused_job(running, facts.head.as_ref(), &reason)?;
                    }
                }
                return Err(StoreError::Refused { ticket, reason }.into());
            }
            Err(other) => return Err(other.into()),
        }
        Ok(())
    }

    /// The `seen` of a group's park from its findings' text in the store, and
    /// the logs it adds; the bare form of the others stands.
    pub(super) fn group_park(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        mut parks: Vec<GroupPark>,
    ) -> Result<ParkReport, ConductorError> {
        for GroupPark {
            park,
            from_findings,
            ..
        } in &mut parks
        {
            if !*from_findings {
                continue;
            }
            match park.reason {
                ParkReason::SpecGap => park.seen = self.spec_gap_seen(ticket, facts)?,
                ParkReason::FindingStuck => park.seen = self.stuck_seen(ticket, facts)?,
                _ => {
                    let (seen, log) = self.environment_seen(ticket, facts)?;
                    park.seen = seen;
                    park.logs.extend(log);
                }
            }
        }
        one_park(&parks).ok_or(ConductorError::Missing("a parked member"))
    }
}
