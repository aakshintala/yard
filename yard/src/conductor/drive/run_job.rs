//! Running one job, its retries and handoffs.

use super::conditions::blockers_wait;
use super::pr::BriefTexts;
use super::*;
use crate::ports::job_runner::Fill;

// A step may start jobs through several layers of helpers. Keep the position
// it was dispatched from scoped to this thread, including nested host checks.
thread_local! {
    static POSITION_PLACEMENTS: std::cell::Cell<Option<(TicketId, u32)>> = const { std::cell::Cell::new(None) };
}

pub(super) struct PositionGuard(Option<(TicketId, u32)>);

impl PositionGuard {
    pub(super) fn new(ticket: TicketId, placements: u32) -> Self {
        Self(POSITION_PLACEMENTS.with(|current| current.replace(Some((ticket, placements)))))
    }
}

impl Drop for PositionGuard {
    fn drop(&mut self) {
        POSITION_PLACEMENTS.with(|current| current.set(self.0));
    }
}

// A stale append can mean another uploader advanced by a different batch.
// Retry the new cursor, but stop if contention persists indefinitely.
fn finish_session_log(
    mut next: impl FnMut() -> Result<u64, StoreError>,
    mut fetch: impl FnMut(u64) -> Option<(Vec<serde_json::Value>, bool)>,
    mut append: impl FnMut(u64, &[serde_json::Value]) -> Result<u64, StoreError>,
    mut whole: impl FnMut() -> Result<bool, StoreError>,
    mut complete: impl FnMut() -> Result<(), StoreError>,
) -> Result<(), StoreError> {
    let mut collisions = 0;
    while !whole()? {
        let from = next()?;
        let Some((events, ended)) = fetch(from) else {
            break;
        };
        let expected = from + events.len() as u64;
        let stored = append(from, &events)?;
        if stored != expected {
            collisions += 1;
            if collisions >= 8 {
                break;
            }
            continue;
        }
        if ended {
            complete()?;
            break;
        }
        if events.is_empty() {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod session_upload_tests;

impl Conductor<'_> {
    /// Lays a save a reroot kept aside over the worktree of an author job.
    /// Apart from `run_job`, whose frame it would grow past the stack limit.
    #[inline(never)]
    fn restore_kept_save(&self, spec: &JobSpec) -> Result<(), ConductorError> {
        if author_node(spec).is_some()
            && let Some(worktree) = self.worktree_of(spec.ticket)?
        {
            self.git.restore_saved(&worktree)?;
        }
        Ok(())
    }

    /// The ticket's facts, boxed and folded apart from `run_job`, whose
    /// frame they would grow past the stack limit.
    #[inline(never)]
    pub(super) fn folded(&self, ticket: TicketId) -> Result<Box<Facts>, ConductorError> {
        Ok(Box::new(self.recorded_facts(ticket)?))
    }

    /// Which source a review may use for its ordered head: whether it was ever
    /// pushed, else whether the newest save is of it and kept on this host.
    #[inline(never)]
    fn review_head_sources(
        &self,
        ticket: TicketId,
        head: &CommitSha,
    ) -> Result<(bool, bool, Box<Facts>), ConductorError> {
        let facts = self.folded(ticket)?;
        let published = facts.pushed_all.contains(head);
        let kept = !published
            && self
                .store
                .newest_named(ticket, &[WIP_SAVED], i64::MAX)?
                .last()
                .is_some_and(|saved| {
                    saved.payload["kept"] == true
                        && saved.payload["commit"].as_str() == Some(head.0.as_str())
                });
        Ok((published, kept, facts))
    }

    /// Record the first build's baseline outside the large job runner frame.
    #[inline(never)]
    fn ensure_build_baseline(&self, step: Step, spec: &JobSpec) -> Result<(), Halt> {
        if step == Step::Build
            && spec.kind == JobKind::Build
            && build_baseline(self.store, spec.ticket)?.is_none()
            // A reattached build owns its existing baseline despite an edit.
            // An older unfinished job without one still needs a baseline.
            && (self.store.unfinished_job(spec.ticket, spec.kind)?.is_none()
                || build_job_baseline(self.store, spec.ticket)?.is_none())
        {
            let worktree = self.worktree_of(spec.ticket)?;
            let question_start = build_start_head(self.store, spec.ticket, "questions.start_head")?;
            let question_job = self
                .store
                .newest_named(spec.ticket, &["questions.done"], i64::MAX)?
                .last()
                .and_then(|row| row.payload["job"].as_i64());
            let saves = match question_job {
                Some(job) => {
                    self.store
                        .events_keyed(spec.ticket, &[WIP_SAVED], EventKey::AfterJob, job)?
                }
                None => Vec::new(),
            };
            let saved_work = question_start.as_ref().is_some_and(|head| {
                saves.iter().any(|row| {
                    row.payload["commit"]
                        .as_str()
                        .is_some_and(|saved| saved != head.0)
                })
            });
            let head = match (saved_work, question_start) {
                (true, Some(head)) => head,
                _ => self.git.current_head(need(&worktree, "a worktree")?)?,
            };
            self.append(
                spec.ticket,
                &Event::Other {
                    name: "build.baseline".to_string(),
                    payload: json!({"head": head}),
                },
            )?;
        }
        Ok(())
    }

    /// Keep the mutable job inputs off `run_job`'s stack.
    #[inline(never)]
    fn filled_job(
        &self,
        spec: &JobSpec,
        step: Step,
        run: RunId,
        node: Option<&str>,
    ) -> Result<Box<JobSpec>, Halt> {
        let mut filled = Box::new(spec.clone());
        self.fill_pick(&mut filled, step, run, node)?;
        Ok(filled)
    }

    /// Add the reading limits to the brief of the retry of a job whose
    /// context filled up.
    #[inline(never)]
    fn limit_reads(&self, filled: &mut JobSpec) -> Result<(), Halt> {
        if self.context_retry(filled.ticket, filled.kind)?.is_some() {
            filled.brief.push_str(READING_LIMITS);
        }
        Ok(())
    }

    /// A question pass on a runner whose jobs cannot run `yard job end` (a
    /// `--direct` run) has no way to give its questions: it reads as none,
    /// with a warning, so such a run can still build.
    #[inline(never)]
    fn read_no_questions(&self, kind: JobKind, state: JobState, result: &mut JobResult) {
        if kind == JobKind::Questions
            && !self.jobs.ends_through_tool(kind)
            && state == JobState::Succeeded
            && result.output == JobOutput::None
        {
            result.output = JobOutput::Questions {
                questions: Vec::new(),
                description: Description::Ok,
                warning: Some(
                    "this runner's jobs cannot run `yard job end`: no questions read".to_string(),
                ),
                estimate: None,
                split: Vec::new(),
            };
        }
    }

    /// The park of a job `yard job stop` stopped, its end set to land in the
    /// park's write.
    #[inline(never)]
    fn park_stopped(
        &self,
        step: Step,
        spec: &JobSpec,
        job: JobId,
        state: JobState,
        result: JobResult,
        by: &str,
    ) -> Result<Halt, Halt> {
        let went_on = reached_model(&result);
        let spent = (result.tokens, result.usage);
        self.store
            .end_job_with_next_write(spec.ticket, job, state, &result.log, spent);
        // A job stopped after a model turn ends the run of instant failures;
        // one stopped before it neither counts nor resets.
        if went_on {
            self.dispatch_went_on(spec, job, true)?;
        }
        Ok(Halt::Park(ParkReport {
            step,
            reason: ParkReason::Stopped,
            seen: format!("the {} job was stopped by {by}", spec.kind),
            logs: vec![result.log],
        }))
    }

    pub(super) fn run_job(
        &self,
        step: Step,
        run: RunId,
        spec: &JobSpec,
        on: Option<&CommitSha>,
        retry: bool,
    ) -> Result<(JobId, JobState, JobResult, bool), Halt> {
        match self.run_job_read(step, run, spec, on, retry, None, None)? {
            Some(ran) => Ok(ran),
            None => Err(Halt::Superseded),
        }
    }

    /// [`Self::run_job`] for a review whose order was built from a record
    /// holding `read` placements: `None`, with no job reserved, when the
    /// ticket has been placed since. The job of a group's `member` is not
    /// waited for here: the first call ends in [`Halt::Running`] once it runs,
    /// and the call made after it ended goes on from its end
    /// (`group_run.rs`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_job_read(
        &self,
        step: Step,
        run: RunId,
        spec: &JobSpec,
        on: Option<&CommitSha>,
        retry: bool,
        read: Option<u32>,
        member: Option<&Member>,
    ) -> Result<Option<(JobId, JobState, JobResult, bool)>, Halt> {
        if let Some((running, ended)) = member.and_then(Member::take_ended) {
            let state = match ended {
                Ok(state) => state,
                Err(error) => {
                    self.check_superseded(spec.ticket, running.job, &running.key, false)?;
                    return Err(self.wait_failed(step, spec, running.job, &running.key, error));
                }
            };
            return self.ended_job(step, &running, on, retry, state).map(Some);
        }
        let node = member.map(|member| member.node.as_str());
        let Some(running) = self.start_job(step, run, spec, on, read, node, None)? else {
            return Ok(None);
        };
        if let Some(member) = member {
            member.runs(running);
            return Err(Halt::Running);
        }
        let state = self.wait_for_job(step, &running, on)?;
        self.ended_job(step, &running, on, retry, state).map(Some)
    }

    /// Run a host check with its identity recorded before the runner starts it.
    pub(super) fn run_host_check_job(
        &self,
        step: Step,
        run: RunId,
        spec: &JobSpec,
        on: &CommitSha,
        identity: &str,
    ) -> Result<(JobId, JobState, JobResult, bool), Halt> {
        let running = self
            .start_job(step, run, spec, Some(on), None, None, Some(identity))?
            .ok_or(Halt::Superseded)?;
        let state = self.wait_for_job(step, &running, Some(on))?;
        self.ended_job(step, &running, Some(on), false, state)
    }

    /// Reserve and start `spec`'s job, or take up the one a dead pass left:
    /// the first half of [`Self::run_job_read`]. A job of `member`, a group's
    /// node, asks for a build slot without waiting for one, and two review
    /// nodes of one kind each have their own job.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn start_job(
        &self,
        step: Step,
        run: RunId,
        spec: &JobSpec,
        on: Option<&CommitSha>,
        read: Option<u32>,
        member: Option<&str>,
        host_check: Option<&str>,
    ) -> Result<Option<Box<Running>>, Halt> {
        let now = member.is_some() || (step == Step::Merge && spec.kind == JobKind::Check);
        if let Some(others) = self.others
            && others.yields(spec.ticket)?
        {
            return Err(Halt::Wait(step, Wait::Moving));
        }
        let turn = self.continue_slot_wait(step, spec, now)?;
        let kind = spec.kind;
        let node = member.filter(|_| matches!(kind, JobKind::Review | JobKind::Behaviour));
        // A job whose result this runner cannot give is not started: the
        // ticket stays at this step for `yardd` (D-474-1).
        if !self.jobs.reads_result(kind) {
            Err(ConductorError::NeedsYardd {
                ticket: spec.ticket,
                step,
            })?;
        }
        // Saved work a reroot kept aside is laid over the worktree now, at a
        // job's start, and never before a step of yardd's (parks.md section
        // 3, t-747).
        self.restore_kept_save(spec)?;
        let mut filled = self.filled_job(spec, step, run, node)?;
        // The head the job judges: a review runner fetches it by itself.
        filled.head = on.cloned();
        // A `command` node runs in the lane's worktree, the tree whose
        // change the conductor reads: with no head, the runner does not
        // move it to a build slot's checkout.
        if spec.command.is_some() {
            filled.head = None;
        }
        // The ticket's facts, folded once for this start.
        let mut facts = None;
        if is_reviewer(kind)
            && let Some(head) = &filled.head
        {
            let (published, kept, read) = self.review_head_sources(spec.ticket, head)?;
            (filled.lane.head_published, filled.lane.head_kept) = (published, kept);
            facts = Some(read);
        }
        // The turn after one that recorded no result: a job told what the
        // first left uncommitted and the way to end. On a `continue` node the
        // retry resumes the lane's session when it can and the note goes with
        // what is new (pick.rs).
        let unfinished_before = self.node_retried_for(spec, NO_RESULT, None, node)?
            || self.node_retried_for(spec, CUT, None, node)?;
        if is_reviewer(kind) && self.ends_through_tool(spec) && unfinished_before {
            filled.brief.push_str(
                "\n\n## The last turn recorded no result\n\nThe last job sent this review \
                 ended its turn without `yard job end`. Do the review, and end with `yard job \
                 end approved` or `yard job end findings` and its form.\n",
            );
        } else if author_node(spec).is_some() && unfinished_before {
            let worktree = self.worktree_of(spec.ticket)?;
            let left = worktree.and_then(|worktree| self.git.uncommitted(&worktree).ok());
            let left = match left {
                Some(left) if left.is_empty() => "Nothing.".to_string(),
                Some(left) => format!("```\n{left}\n```"),
                None => "Run `git status` and `git diff HEAD` to see it.".to_string(),
            };
            // A runner whose jobs do not end through the tool is told no
            // way to end: it ends as it always does.
            // A turn that ends while its tests still run in the background
            // records nothing: the retry is told to wait for them (sy#2471).
            let (why, ending) = match self.ends_through_tool(spec) {
                true => ("ended its turn without `yard job end`", NO_RESULT_ENDING),
                false => ("did not finish: it was cut short", ""),
            };
            filled.brief.push_str(&format!(
                "\n\n## The last turn recorded no result\n\nThe last job on this ticket \
                 {why}. What it left uncommitted:\n\n{left}\n\nCarry on from there{ending}.\n"
            ));
        }
        self.limit_reads(&mut filled)?;
        let kept_note = self.slot_kept_note(spec, turn)?;
        if let Some(note) = &kept_note {
            filled.brief.push_str(note);
        }
        let spec = filled.as_ref();
        let (job, handle) = loop {
            let (job, left_behind) = loop {
                // A discarded unstarted job can expose a new ticket revision.
                // Check again before every reservation, not only the first.
                self.ensure_build_baseline(step, spec)?;
                // A blocker added since the pass began: a job under way is
                // read, and no other starts, a retry included.
                let blockable = step != Step::AfterMerge;
                let held = self.held(spec.ticket);
                // Asked again here, with no note made until the job is
                // reserved: one made since the ask above would be missed.
                let reserved = {
                    let _noting = self.others.and_then(|others| others.hold_notes());
                    if let Some(others) = self.others
                        && others.yields(spec.ticket)?
                    {
                        return Err(Halt::Wait(step, Wait::Moving));
                    }
                    match read {
                        Some(read) => self
                            .store
                            .reserve_review_job(held, run, kind, node, read, blockable),
                        None => {
                            let placements = POSITION_PLACEMENTS.with(|current| {
                                current
                                    .get()
                                    .filter(|(ticket, _)| *ticket == spec.ticket)
                                    .map(|(_, count)| count)
                            });
                            self.store
                                .reserve_job_at(held, run, kind, blockable, placements)
                        }
                    }
                };
                let reserved = match reserved {
                    Err(StoreError::Blocked { by, .. }) => {
                        return Err(Halt::Wait(step, blockers_wait(&by)));
                    }
                    reserved => reserved?,
                };
                let Some((job, left_behind)) = reserved else {
                    return Ok(None);
                };
                if left_behind && self.superseded(spec.ticket, job.id)? {
                    self.jobs.stop(&job.key)?;
                    self.discard_superseded(spec.ticket, job.id, &job.key)?;
                    continue;
                }
                // A job left behind from before trust ran where a lane could
                // shape its result, which would not count: it is stopped where
                // it runs and another is sent to the review worker.
                if left_behind
                    && self.jobs.recorded_by(kind).is_some()
                    && !self.store.job_to_review_worker(job.id)?
                {
                    self.jobs.stop(&job.key)?;
                    let log =
                        "discarded: it started before review trust, so its result would not count";
                    self.finish_stopped(job.id, &job.key, log)?;
                    continue;
                }
                match on {
                    Some(commit) if left_behind && job.commit.as_ref() != Some(commit) => {
                        self.jobs.stop(&job.key)?;
                        let started = job.commit.as_ref().map_or("an unrecorded commit", |c| &c.0);
                        let log = format!("discarded: started on {started}, not {commit}");
                        self.finish_stopped(job.id, &job.key, &log)?;
                    }
                    Some(commit) if !left_behind => {
                        self.store.set_job_commit(job.id, commit)?;
                        break (job, left_behind);
                    }
                    _ => break (job, left_behind),
                }
            };
            if let Some(identity) = host_check {
                self.store.set_job_producer(job.id, identity)?;
            }
            // The host the job runs on: a host check keeps its lane's run,
            // and a close stops the job where it runs (t-1221).
            self.store.set_job_host(job.id, &self.host)?;
            // A check or merge repair runs as a build or fix job: its node
            // tells `yard job end` which form it ends with. A job node that
            // names a form: a shipped form's node, or a `[forms.<name>]`,
            // which `yard job end` checks against. The check repair's is
            // its own node's, found by brief: it runs inside the check step.
            if let Some(author) = author_node(spec) {
                use crate::conductor::pipeline::{Brief, NodeType};
                let ticket = self.store.ticket(spec.ticket)?;
                let facts = match &mut facts {
                    Some(facts) => facts,
                    None => facts.insert(self.folded(spec.ticket)?),
                };
                // A build's result is of the node it was sent for, which a
                // restart on a changed config must still read back.
                if author == "build"
                    && let Some(node) = self.job_node(&ticket, facts, step, Brief::Build)
                {
                    self.store.set_job_producer(job.id, &node)?;
                }
                let shape = self.shape(&ticket);
                let named = match author {
                    "merge" => None,
                    "repair" => shape
                        .pipeline
                        .nodes
                        .iter()
                        .find(|node| node.kind == NodeType::Job(Brief::Repair))
                        .and_then(|node| node.form.clone()),
                    _ => shape
                        .pipeline
                        .job_due(shape, facts, step)
                        .and_then(|node| node.form.clone()),
                };
                match named {
                    Some(form) if self.started().pipelines().loaded.forms.contains_key(&form) => {
                        let node = format!("{}{form}", crate::store::CONFIGURED_FORM);
                        self.store.set_job_node(job.id, &node)?;
                    }
                    Some(form) if crate::store::form(&form).is_some() => {
                        self.store.set_job_node(job.id, &form)?;
                    }
                    _ if matches!(author, "repair" | "merge") => {
                        self.store.set_job_node(job.id, author)?;
                    }
                    _ => {}
                }
            }
            if let Some(handle) = job.handle.clone() {
                // A pass that died after the handle was recorded and before
                // the tools were: its job still runs with some.
                let handle = JobHandle(handle);
                self.record_tools(job.id, &handle)?;
                break (job, handle);
            }
            let started = match left_behind {
                true => self.jobs.find(&job.key)?,
                false => None,
            };
            let handle = match started {
                Some(handle) => handle,
                None => {
                    self.record_start_state(step, spec, job.id)?;
                    let Some(started) = self.pick(step, &job, spec)? else {
                        // Its inputs, written before the pass died, hold
                        // an older brief than the one the start would
                        // record, or an entry the marks bar: no supervisor
                        // ever took them, so the
                        // job is stopped and another is started in its
                        // place.
                        self.jobs.stop(&job.key)?;
                        let log = "discarded: its inputs were written for another revision of the ticket, \
                             or for an entry its not-harness marks or a dispatch stop pass over";
                        self.finish_stopped(job.id, &job.key, log)?;
                        continue;
                    };
                    let started = self.with_skills(step, &job, started, node, facts.as_deref())?;
                    // The runner marks a job it sends to the review worker, as
                    // the launch goes out, and clears it if none does.
                    let (handle, fresh) = self.start_or_park_stopped(step, &started, &job, now)?;
                    // The notes the brief carries are read once the job is
                    // launched on it; a lane's resume carries them in what
                    // is new. Another resume carries only its short ask, so
                    // they stay waiting and are sent to the session.
                    let given = match (fresh, &started.lane.news) {
                        (true, _) => Some(&started.brief),
                        (false, news) => news.as_ref(),
                    };
                    if let Some(given) = given
                        && crate::store::author_side(started.kind)
                    {
                        self.store
                            .brief_lane_notes(started.ticket, &job.key, given)?;
                    }
                    // A check names the build slot it holds (repos.md
                    // section 3), so a restart keeps it on that slot.
                    if let Some(slot) = self.jobs.slot(&job.key) {
                        let (name, payload) = Event::CheckStarted { job: job.id, slot }
                            .to_row()
                            .map_err(StoreError::Json)?;
                        self.store
                            .append_held(self.held(spec.ticket), &name, &payload)?;
                    }
                    // The rule the check started under judges its failure.
                    if step == Step::Check
                        && spec.kind == JobKind::Check
                        && self.settings().fix_before_full_check()
                    {
                        let (name, payload) = Event::CheckDirect { job: job.id }
                            .to_row()
                            .map_err(StoreError::Json)?;
                        self.store
                            .append_held(self.held(spec.ticket), &name, &payload)?;
                    }
                    handle
                }
            };
            self.store.set_job_handle(job.id, &handle.0)?;
            self.record_tools(job.id, &handle)?;
            break (job, handle);
        };
        // A job runs, started now or found running after a restart: the
        // ticket waits on nothing (worker.md section 6b).
        if let Err(error) = self.store.wait_end(spec.ticket) {
            eprintln!("yardd: ending {}'s wait: {error}", spec.ticket);
        }
        self.end_slot_wait(spec.ticket, turn)?;
        Ok(Some(Box::new(Running {
            key: job.key,
            job: job.id,
            handle,
            spec: filled,
        })))
    }

    /// Stop `running`, whose host or ticket a rule now bars from the work.
    pub(super) fn refused_job(
        &self,
        running: &Running,
        on: Option<&CommitSha>,
        reason: &str,
    ) -> Result<(), ConductorError> {
        self.stop_running(running, on, &format!("stopped: {reason}"))
    }

    /// Stop `running` and end it with `log`.
    pub(super) fn stop_running(
        &self,
        running: &Running,
        on: Option<&CommitSha>,
        log: &str,
    ) -> Result<(), ConductorError> {
        self.jobs.stop(&running.key)?;
        if leaves_no_work(running.spec.kind) {
            self.reset_strays(running.spec.ticket, running.job, on)?;
        }
        Ok(self.finish_stopped(running.job, &running.key, log)?)
    }

    /// Wait for `running` to end, renewing the claim.
    #[inline(never)]
    fn wait_for_job(
        &self,
        step: Step,
        running: &Running,
        on: Option<&CommitSha>,
    ) -> Result<JobState, Halt> {
        let Running {
            key,
            job,
            handle,
            spec,
        } = running;
        // Wait in slices of half the lease, renewing the claim between them.
        // The merge lock is kept by its own keeper, not renewed here.
        loop {
            let (holder, lease) = (&self.holder, self.settings().lease());
            let waited = match self.jobs.wait_for(handle, lease / 2) {
                Ok(waited) => waited,
                // The host registered again without the job and yardd ended
                // it as lost: the host's doing, not the ticket's, so no
                // failure counts and the next pass starts a new job
                // (D-857-1).
                Err(error) => {
                    self.check_superseded(spec.ticket, *job, key, false)?;
                    return Err(self.wait_failed(step, spec, *job, key, error));
                }
            };
            match waited {
                Some(state) => return Ok(state),
                // The host marks are read at every renewal, so a mark set,
                // changed or cleared while the job runs ends the pass at the
                // next one (identities.md section 3). A close job renews as
                // `hold_claim` does, past them.
                None if match step == Step::AfterMerge {
                    true => self.store.renew_claim(spec.ticket, holder, lease)?,
                    false => match self.store.renew_claim_for_work(spec.ticket, holder, lease) {
                        Ok(renewed) => renewed,
                        // The rule now bars this work on this host: the
                        // job stops with the pass, and is not left running
                        // for a later pass to adopt.
                        Err(StoreError::Refused { ticket, reason }) => {
                            self.refused_job(running, on, &reason)?;
                            return Err(StoreError::Refused { ticket, reason }.into());
                        }
                        Err(other) => return Err(other.into()),
                    },
                } => {}
                None => Err(StoreError::ClaimLost {
                    ticket: spec.ticket,
                    holder: holder.clone(),
                })?,
            }
        }
    }

    /// What `running`, which ended in `state`, led to: the second half of
    /// [`Self::run_job_read`].
    fn ended_job(
        &self,
        step: Step,
        running: &Running,
        on: Option<&CommitSha>,
        retry: bool,
        state: JobState,
    ) -> Result<(JobId, JobState, JobResult, bool), Halt> {
        let Running {
            key,
            job,
            handle,
            spec,
        } = running;
        let (job, spec) = (*job, spec.as_ref());
        let kind = spec.kind;
        // Before the result is read: the stop that ended it may have left none.
        self.check_superseded(spec.ticket, job, key, true)?;
        let result =
            (self.jobs.result(handle)).map_err(|e| self.lost_or(step, spec, job, key, e))?;
        // An author's job that recorded its result with `yard job end` ends
        // by that result: nothing is read from its text.
        let (state, mut result, handoff_park) =
            *self.by_handoff_boxed(step, spec, job, state, result)?;
        self.read_no_questions(kind, state, &mut result);
        // An author's job whose turn the harness ended well, with no result
        // recorded through the tool, whatever its text says: it did not
        // finish. A final `STATUS: DONE` does not make it done: such a job
        // is given no status instruction, and its harness reads no line, so
        // a clean end with no form is `no_result` (D-642-1).
        let no_result = self.ends_through_tool(spec)
            && state == JobState::Succeeded
            && handoff_park.is_none()
            && self.store.handoff(job)?.is_none();
        let mut denied_ending = false;
        if self.ends_through_tool(spec)
            && handoff_park.is_none()
            && self.store.handoff(job)?.is_none()
            && let JobOutput::DeniedEnding {
                command, reason, ..
            } = &result.output
        {
            denied_ending = true;
            result.output = JobOutput::Blocked(Blocked {
                kind: BlockedKind::Denied,
                text: "the harness reviewer refused the job's ending command".into(),
                command: Some(command.clone()),
                cwd: None,
                refused: Some(reason.clone()),
                reading: None,
            });
        }
        let state = match no_result {
            true => JobState::Failed,
            false => state,
        };
        // A model job cut short, its process or host gone with no end
        // recorded (a restart, a kill, a lost worker), that recorded no
        // result either. A check, a timeout or a harness that failed is no
        // cut: each keeps its own rule.
        let cut = result.cut
            && kind != JobKind::Check
            && state == JobState::Failed
            && handoff_park.is_none()
            && self.store.handoff(job)?.is_none();
        // A job whose supervisor died with no `exit` written, so its runner
        // recorded it `lost`, is lost as a job whose dir or `exit` is missing
        // is, a check as much as a model job: it counts toward no failure
        // limit and the step runs again with a new job (D-883-1).
        let unfinished = state == JobState::Failed && handoff_park.is_none();
        self.lost_if_recorded(step, spec, job, handle, unfinished, &result)?;
        // A job `yard job stop` stopped parks, with no retry or check repair,
        // also when it ended well before the stop reached it.
        self.jobs.await_stop(spec.ticket);
        let stopped = self.stopped_job(spec.ticket, job)?;
        // A build or fix that succeeded is saved once the conductor has
        // committed what it left, so the saved head is the one `build.done`
        // or `fix.done` records. A job that did not succeed, or was stopped
        // or blocked, never reaches that commit: its dirty files are saved
        // now. A review or verify saves nothing: what it left is discarded
        // and named (pipeline.md, D-640-1).
        let commits_after = state == JobState::Succeeded
            && stopped.is_none()
            && handoff_park.is_none()
            && !matches!(result.output, JobOutput::Blocked(_))
            && spec.conflict.is_none()
            && matches!(kind, JobKind::Build | JobKind::Fix);
        // A host check runs in a scratch checkout, not the ticket's
        // worktree: saving the ticket's own would replace its saved work
        // with whatever the host holds (t-917).
        let own_tree = self
            .worktree_of(spec.ticket)?
            .is_none_or(|own| own.path == spec.worktree);
        if leaves_no_work(kind) {
            self.reset_strays(spec.ticket, job, on)?;
        } else if !own_tree || self.others_review(spec.ticket, job)? {
            // What a review running beside this job left in the worktree is
            // not this job's to save.
            self.carry_wip(spec.ticket, job)?;
        } else if !commits_after {
            self.save_wip(spec.ticket, job)?;
        }
        if let Some(by) = stopped {
            return Err(self.park_stopped(step, spec, job, state, result, &by)?);
        }
        // A job that recorded a result went past a model turn: the run of
        // instant failures ends, however it ended.
        if handoff_park.is_some() || matches!(result.output, JobOutput::Blocked(_)) {
            self.dispatch_went_on(spec, job, true)?;
        }
        if let Some(report) = handoff_park {
            self.park_by_handoff(step, spec, job, state, &result, report, retry)?;
            return Ok((job, JobState::Failed, result, true));
        }
        // A job that says the host, a tool or a guard stopped it parks for
        // switchyard: no retry, no fix round and no check.
        if matches!(result.output, JobOutput::Blocked(_)) {
            return Err(self.park_blocked(step, spec, job, state, result, denied_ending)?);
        }
        // A job that failed before any model turn counts toward a dispatch
        // stop of its step where it ran; one cut before a turn leaves the count,
        // any other end resets it.
        match self.instant_error(state, no_result, &result) {
            Some(error) => {
                if let Counted::Stopped(halt) =
                    self.dispatch_failed(step, spec, job, true, &error)?
                {
                    // Ended here, in its own write: a halt discards what a
                    // pass buffers, and the job must not be taken up again.
                    self.store.finish_job_using(
                        job,
                        state,
                        &result.log,
                        result.tokens,
                        &result.usage,
                    )?;
                    return Err(halt);
                }
            }
            // Cut before any model turn: neither a success nor a different
            // error, so the run of failures stands.
            None if result.cut && !reached_model(&result) => {}
            None => self.dispatch_went_on(spec, job, true)?,
        }
        let mut retried = match retry {
            true => self.retried(spec, job, state, &result, no_result, cut)?,
            false => None,
        };
        // A job that lost Fiber's hub is retried only once the hub answers,
        // and the session it left behind is stopped first. A hub that stays
        // down parks the ticket with no `job.retried`, so the retry is not
        // spent.
        if let Some(Event::JobRetried {
            rule,
            may_still_run,
            ..
        }) = &mut retried
            && rule == NO_VERDICT
            && lost_hub::lost_hub(&result)
        {
            if !self.wait_for_hub(step, spec, job, handle, key)? {
                return Err(self.park_hub_down(step, spec, job, state, result));
            }
            *may_still_run = self.stop_lost_session(spec, handle, &mut result)?;
        }
        let ended = (state, result.log.as_str(), result.tokens, &result.usage);
        match &retried {
            Some(event) => {
                let (name, payload) = event.to_row().map_err(StoreError::Json)?;
                // The session is given up first, so the retry starts a new
                // one from the handoffs; a pass that dies after this finds
                // the job unfinished and decides again.
                if spec.kind != JobKind::Verify
                    && matches!(event, Event::JobRetried { rule, .. } if rule == SESSION_REFUSED)
                {
                    self.store.lane_session_refused(spec.ticket)?;
                }
                let held = self.held(spec.ticket);
                self.store
                    .finish_job_held(held, job, ended, (&name, &payload))?;
            }
            None => {
                let (state, log, tokens, usage) = ended;
                self.store.end_job_with_next_write(
                    spec.ticket,
                    job,
                    state,
                    log,
                    (tokens, usage.clone()),
                );
            }
        }
        Ok((job, state, result, retried.is_some()))
    }

    /// What the retries before this job give it, when it is one: the job
    /// the pass started last of `kind` that ended with a `job.retried` has a
    /// retry in this job, and so has the one before it, while each did. The
    /// entries of those retried under rule `quota` are `tried`, which no
    /// retry of the chain takes again (`docs/design/models.md`, section 3), so
    /// the retries end after the list's length. The entry of the last, when
    /// its rule is any other, is `same`: that retry starts on it again. A job
    /// that ended with no retry breaks the chain, so the next one of the pass
    /// starts over, and the next pass begins with none. Read from the
    /// record, so a pass that died and came back keeps it.
    /// A job that says the host, a tool or a guard stopped it: its end, and
    /// the park for switchyard. Apart from `run_job` so that frame stays
    /// under the stack lint.
    #[inline(never)]
    fn park_blocked(
        &self,
        step: Step,
        spec: &JobSpec,
        job: JobId,
        state: JobState,
        result: JobResult,
        denied_ending: bool,
    ) -> Result<Halt, Halt> {
        let kind = spec.kind;
        let JobOutput::Blocked(blocked) = &result.output else {
            unreachable!("park_blocked is called for a blocked job");
        };
        // Its reason is the kind its text gave, when no form said one
        // (`docs/design/pipeline.md`, "Why a job failed").
        let said = match blocked.kind {
            BlockedKind::Environment => "environment",
            BlockedKind::Denied => "denied",
        };
        let mut usage = result.usage;
        usage.failure = Some(format!("blocked: {said}"));
        let spent = (result.tokens, usage);
        self.store
            .end_job_with_next_write(spec.ticket, job, state, &result.log, spent);
        if blocked.kind == BlockedKind::Environment
            && let Some(wait) = self.blocked_on_slots(step, spec.ticket, job, &result.log)?
        {
            return Ok(wait);
        }
        let reason = match blocked.kind {
            BlockedKind::Environment => ParkReason::Environment,
            BlockedKind::Denied => ParkReason::Denied,
        };
        // What yard recorded of the job, for the taker to find it by.
        let row = self
            .store
            .jobs(spec.ticket)?
            .into_iter()
            .find(|row| row.id == job);
        let model = job_model(row.as_ref());
        let head = self
            .worktree_of(spec.ticket)?
            .and_then(|worktree| self.git.current_head(&worktree).ok())
            .map_or_else(|| "unknown".to_string(), |head| head.0);
        let about = Evidence {
            host: &self.host,
            job: Some(job),
            model,
            head,
        };
        let mut seen = blocked_seen(&about, kind, spec, blocked, &result.log);
        if blocked.kind == BlockedKind::Denied && denied_ending {
            // The ending's body is deliberately omitted from the park; its
            // first line alone cannot authorize a retry of the full call.
            let command = blocked.command.as_deref().unwrap_or("not given");
            seen = crate::store::denied_seen(
                command,
                Some("the ending command was abbreviated"),
                false,
                &seen,
            );
        } else if blocked.kind == BlockedKind::Denied {
            let found = match row.as_ref() {
                Some(row) => {
                    // The worker's regular log upload can lag behind the job's
                    // result. Read the ended log before relying on its evidence.
                    finish_session_log(
                        || self.store.log_next(&row.key),
                        |next| {
                            self.jobs
                                .ended_session_events(&row.key, next)
                                .ok()
                                .flatten()
                        },
                        |next, events| self.store.log_append(&row.key, next, events),
                        || self.store.session_log_whole(&row.key),
                        || self.store.complete_session_log(&row.key),
                    )?;
                    self.store
                        .refused_call(&row.key, blocked.command.as_deref())?
                }
                None => Err("the job was not recorded".to_string()),
            };
            let (command, unverified, home) = match found {
                Ok(call) => {
                    // Do not show a second, potentially abridged command as
                    // though it were another authoritative park field.
                    let mut reported = blocked.clone();
                    reported.command = None;
                    seen = blocked_seen(&about, kind, spec, &reported, &result.log);
                    (call.command, call.unverified, call.home)
                }
                Err(why) => (
                    blocked
                        .command
                        .clone()
                        .unwrap_or_else(|| "not given".into()),
                    Some(why),
                    false,
                ),
            };
            seen = crate::store::denied_seen(&command, unverified.as_deref(), home, &seen);
        }
        Ok(Halt::Park(ParkReport {
            step,
            reason,
            seen,
            logs: vec![result.log],
        }))
    }

    pub(super) fn retry_chain(
        &self,
        ticket: TicketId,
        run: RunId,
        kind: JobKind,
        node: Option<&str>,
    ) -> Result<(std::collections::BTreeSet<String>, Option<String>), Halt> {
        let retried: std::collections::BTreeMap<JobId, String> = self
            .events_named(ticket, &["job.retried"])?
            .into_iter()
            .filter_map(|event| match event {
                Event::JobRetried { job, rule, .. } => Some((job, rule)),
                _ => None,
            })
            .collect();
        Ok(retry_chain_of(
            self.jobs_of_node(ticket, node)?,
            &retried,
            run,
            kind,
        ))
    }

    /// The `quota_key` of the list entry job `row` ran on: the entry of the
    /// list its pick walked (the one its pipeline node's `models` names, else
    /// its kind's) at its tier, with its model and `provider`.
    pub(super) fn entry_quota_key(
        &self,
        spec: &JobSpec,
        row: &crate::store::Job,
        provider: &str,
    ) -> Option<String> {
        let model = row.model.as_deref()?;
        self.started()
            .models()
            .of(spec.models.unwrap_or(row.kind))?
            .get(row.tier?)
            .iter()
            .find(|entry| entry.recorded() == model && entry.provider() == provider)?
            .quota_key
            .clone()
    }

    /// Whether the failed `job` hit its provider's limit: its output matches
    /// a configured pattern or the observed Cursor out-of-usage message. When it did, the
    /// provider is marked `depleted` until the reset the message gives, or
    /// `[quota] backoff_minutes` from now when it gives none or one already
    /// past (`docs/design/models.md`, section 2). A job that ran on no
    /// model hit no limit.
    pub(super) fn hit_limit(
        &self,
        spec: &JobSpec,
        job: JobId,
        result: &JobResult,
    ) -> Result<bool, Halt> {
        let row = self.store.jobs(spec.ticket)?;
        let Some(row) = row.into_iter().find(|row| row.id == job) else {
            return Ok(false);
        };
        let Some(provider) = row.provider.clone() else {
            return Ok(false);
        };
        let quota = &self.settings().quota();
        // The job's text, and the harness's own error output: a builtin
        // harness writes its limit message to the second alone. A file never
        // written is no output; one that cannot be read is an error, not a
        // job that hit no limit.
        let mut reset = None;
        let mut cursor_limit = false;
        for path in std::iter::once(&result.log).chain(&result.errors) {
            let bytes = match std::fs::read(path) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(source) => {
                    let path = path.clone();
                    return Err(ConductorError::JobOutput { path, source }.into());
                }
            };
            let output = String::from_utf8_lossy(&bytes);
            reset = quota.limit(&provider, &output);
            if reset.is_some() {
                break;
            }
            cursor_limit |= output.contains("Increase limits for faster responses: You're out of usage. Switch to Auto, or increase your limit to continue.");
        }
        let Some(reset) = reset.or(cursor_limit.then_some(None)) else {
            return Ok(false);
        };
        let now = self.store.now();
        let backoff = Duration::from_secs(u64::from(quota.backoff_minutes) * 60);
        // A message that gives no reset takes the feed's, for the entry's
        // own limit when it names one (models.md section 2).
        let feed = || -> Result<Option<Timestamp>, Halt> {
            let quota_key = self.entry_quota_key(spec, &row, &provider);
            Ok(self
                .store
                .feed_reset(&provider, quota_key.as_deref(), quota)?)
        };
        let until = match reset.map(Timestamp) {
            Some(reset) if reset > now => reset,
            _ => feed()?.unwrap_or_else(|| now.plus(backoff)),
        };
        self.store.quota_depleted(&provider, until)?;
        Ok(true)
    }

    /// Whether `job` ended with a question: it parked for an answer and did
    /// no work to adopt, whatever state the runner read. An answer runs the
    /// node again, so recovery never takes such a job as the node's result.
    pub(super) fn asked_question(&self, job: JobId) -> bool {
        matches!(self.store.handoff(job), Ok(Some(handoff)) if handoff.outcome == "question")
    }

    /// [`Self::by_handoff`], boxed to keep its tuple out of the frame of
    /// `run_job_read`, which is at the stack limit.
    pub(super) fn by_handoff_boxed(
        &self,
        step: Step,
        spec: &JobSpec,
        job: JobId,
        state: JobState,
        result: JobResult,
    ) -> Result<Box<(JobState, JobResult, Option<ParkReport>)>, Halt> {
        self.by_handoff(step, spec, job, state, result)
            .map(Box::new)
    }

    /// How an author's job ends by the result it recorded with `yard job
    /// end` (`docs/design/pipeline.md`, sections 2 and 3). `done`
    /// succeeds, whatever the runner read, so a job killed after it
    /// recorded `done` (idle watchdog, timeout) is not a failure; a
    /// diagnosis or a question pass gets its output from the form.
    /// `question` parks with reason `question` for the role its kind
    /// names. `blocked` raises today's parks: `environment` and `denied`
    /// are a blocked job, `main_red` is a check repair's red main, `flake`
    /// is a fix's suspected flake (a `fix_ci` job reruns CI on it; any
    /// other fix parks as a failed job), and any other parks as a failed
    /// job. A job with no recorded result ends as
    /// the runner read it.
    fn by_handoff(
        &self,
        step: Step,
        spec: &JobSpec,
        job: JobId,
        state: JobState,
        mut result: JobResult,
    ) -> Result<(JobState, JobResult, Option<ParkReport>), Halt> {
        // The lane session's last turn and transcript size, for the
        // session-age rule; here rather than in `run_job`, whose frame is at
        // the stack limit.
        self.lane_turn_ended(spec, job, &result)?;
        let kind = spec.kind;
        // A review's or a verify's findings are in its form, never in its
        // text: a form the job sent is its output (`docs/design/pipeline.md`,
        // section 2). The reading the host that ran a verify took is kept.
        if is_reviewer(kind) {
            // A job that lost the hub left a session that may still give a
            // verdict. None is taken from here on, on the record before the
            // handoff is read, so a pass that takes the job up after a
            // restart reads what this one does (parks.md, section 1).
            if state == JobState::Failed && lost_hub::lost_hub(&result) {
                self.store.close_verdict(job)?;
            }
            let Some(handoff) = self.store.handoff(job)? else {
                return Ok((state, result, None));
            };
            let reading = match &result.output {
                JobOutput::Reading { reading } => Some(reading.clone()),
                JobOutput::DeniedEnding { reading, .. } => reading.clone(),
                _ => None,
            };
            // What the job was started with: a pass that takes it up after a
            // settle builds a spec without the settled ones.
            let sent = match self.store.job_sent(job)? {
                Some(sent) => sent,
                None => spec.findings.iter().map(|finding| finding.id).collect(),
            };
            let output = match kind {
                JobKind::Verify => reviewer_forms::verify_verdict(&handoff.form, &sent),
                _ => reviewer_forms::review_output(&handoff.form),
            };
            // The form decides, as an author's `done` does: a reviewer killed
            // after recording it, while it wrote its closing text, ended its
            // work, so the runner's failed state gives way to it.
            let state = if output.is_ok() {
                JobState::Succeeded
            } else {
                state
            };
            result.output = match output {
                Ok(JobOutput::Verify {
                    open,
                    new,
                    blocks_main,
                    surveyor,
                    preexisting,
                    causes,
                    elsewhere,
                    quotes,
                    titles,
                    failed,
                    ..
                }) => JobOutput::Verify {
                    reading: reading.filter(|_| !open.is_empty()),
                    open,
                    new,
                    blocks_main,
                    surveyor,
                    preexisting,
                    causes,
                    elsewhere,
                    quotes,
                    titles,
                    failed,
                },
                Ok(output) => output,
                // Checked when the job ended, against the same findings.
                Err(_) => JobOutput::None,
            };
            return Ok((state, result, None));
        }
        if author_node(spec).is_none() {
            return Ok((state, result, None));
        }
        let Some(handoff) = self.store.handoff(job)? else {
            return Ok((state, result, None));
        };
        let park = |reason, seen: String, result: JobResult| {
            let report = ParkReport {
                step,
                reason,
                seen,
                logs: vec![result.log.clone()],
            };
            Ok((state, result, Some(report)))
        };
        match handoff.outcome.as_str() {
            // The handoff decides: a job that recorded `done` and was then
            // killed, by the idle watchdog or at its timeout, while it wrote
            // its closing text, ended its work. The kill ended the process,
            // not the job, so the runner's failed state and whatever it read
            // from the cut-off text give way to the handoff.
            "done" => {
                match kind {
                    JobKind::Diagnose => match diagnosis_of(&handoff.form) {
                        Some(verdict) => result.output = JobOutput::Diagnosis(verdict),
                        None => result.output = JobOutput::None,
                    },
                    JobKind::Questions => {
                        result.output = JobOutput::Questions {
                            questions: strings(&handoff.form["questions"]),
                            description: Description::parse(handoff.text("description"))
                                .unwrap_or_default(),
                            warning: None,
                            estimate: handoff.form["estimate"]
                                .as_u64()
                                .and_then(|n| u32::try_from(n).ok()),
                            split: serde_json::from_value(handoff.form["split"].clone())
                                .unwrap_or_default(),
                        }
                    }
                    JobKind::Plan => {
                        result.output = JobOutput::Plan {
                            plan: handoff.text("plan").trim().to_string(),
                        }
                    }
                    JobKind::PlanVerify => {
                        result.output = JobOutput::PlanVerify {
                            findings: Vec::new(),
                        }
                    }
                    _ => result.output = JobOutput::None,
                }
                Ok((JobState::Succeeded, result, None))
            }
            // A plan verify's findings send the plan back: the job did its
            // work, as a review that ends `findings` did.
            "findings" if kind == JobKind::PlanVerify => {
                result.output = JobOutput::PlanVerify {
                    findings: strings(&handoff.form["findings"]),
                };
                Ok((JobState::Succeeded, result, None))
            }
            "question" => {
                let seen = format!(
                    "the {kind} job asks ({}): {} It checked: {}",
                    handoff.text("kind"),
                    handoff.text("question"),
                    handoff.text("checked"),
                );
                park(ParkReason::Question, seen, result)
            }
            "blocked" => {
                let blocked = &handoff.form["blocked"];
                let field = |name: &str| blocked[name].as_str().map(str::to_string);
                let details = field("details").unwrap_or_default();
                let blocked_kind = field("kind").unwrap_or_default();
                let as_blocked = |kind| {
                    JobOutput::Blocked(Blocked {
                        kind,
                        text: details.clone(),
                        command: field("command"),
                        cwd: field("cwd"),
                        refused: field("refused"),
                        reading: None,
                    })
                };
                result.output = match blocked_kind.as_str() {
                    "environment" => as_blocked(BlockedKind::Environment),
                    "denied" => as_blocked(BlockedKind::Denied),
                    "main_red" if spec.repair.is_some() => JobOutput::MainRed {
                        what: details.clone(),
                    },
                    "flake" if kind == JobKind::Fix => JobOutput::Flake {
                        what: details.clone(),
                    },
                    _ => {
                        let seen =
                            format!("the {kind} job ended blocked ({blocked_kind}): {details}");
                        return park(ParkReason::JobFailed, seen, result);
                    }
                };
                Ok((JobState::Failed, result, None))
            }
            _ => Ok((state, result, None)),
        }
    }

    /// The `job.retried` event for a job that ended in `state` with `result`:
    /// `None` unless it failed without reaching a model, or ended its turn
    /// with no result recorded (`no_result`), or was cut
    /// short with no end recorded (`cut`), or is a reviewer or verify job
    /// whose turn the harness ended failed with no verdict, or that lost
    /// Fiber's hub (`no_verdict`), and its kind has had no retry under that rule on this head. Each rule
    /// counts its own retry, but `no_result`, `cut` and `no_verdict` share
    /// one: any of them spends it. A code-writing job whose context filled up
    /// is retried once under `context_full`, and that retry gets no other.
    pub(super) fn retried(
        &self,
        spec: &JobSpec,
        job: JobId,
        state: JobState,
        result: &JobResult,
        no_result: bool,
        cut: bool,
    ) -> Result<Option<Event>, Halt> {
        if state != JobState::Failed {
            return Ok(None);
        }
        let facts = self.recorded_facts(spec.ticket)?;
        // The limit is marked whether or not the job is retried.
        let limited = self.hit_limit(spec, job, result)?;
        let limits_retry = self.context_retry(spec.ticket, spec.kind)?.is_some();
        if limited && !limits_retry {
            return Ok(Some(Event::JobRetried {
                job,
                kind: spec.kind,
                rule: QUOTA.to_string(),
                commit: facts.head,
                may_still_run: None,
                model: None,
                text: None,
                next: None,
            }));
        }
        let rule = match (no_result, cut) {
            // Named before the rules below: its retry differs from theirs.
            _ if context_filled(spec.kind, result) => CONTEXT_FULL,
            // A build whose turn ended well with no result recorded gets one
            // more turn (`docs/design/pipeline.md`). A harness failure or a
            // timeout is no ended turn: it follows the rules below.
            (true, _) => NO_RESULT,
            // A job cut short gets one more turn with the same input
            // (`docs/design/parks.md`, section 1).
            (false, true) => CUT,
            (false, false) => {
                let text = std::fs::read_to_string(&result.log).unwrap_or_default();
                // Claude prints its refusal to resume on stderr, with an
                // empty final text: the harness's error output counts too.
                // Read lossily, as `hit_limit` does: a stray invalid byte
                // beside the refusal must not hide it.
                let errors = result
                    .errors
                    .as_ref()
                    .and_then(|path| std::fs::read(path).ok())
                    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                    .unwrap_or_default();
                let refused = session_refused(&text) || session_refused(&errors);
                if refused && self.resumed_lane_job(spec.ticket, job)? {
                    SESSION_REFUSED
                } else {
                    match never_reached_model(state, &text) {
                        Some(rule) => rule,
                        // A reviewer or verify job whose turn the harness
                        // ended failed with no verdict gets one more turn on
                        // the same commit (`docs/design/parks.md`, section 1).
                        // One that lost the hub says so in its error output,
                        // with its text empty.
                        None if is_reviewer(spec.kind)
                            && matches!(result.output, JobOutput::None)
                            && (ended_without_verdict(&text) || lost_hub::lost_hub(result))
                            && self.store.handoff(job)?.is_none() =>
                        {
                            NO_VERDICT
                        }
                        None => return Ok(None),
                    }
                }
            }
        };
        let kind = spec.kind;
        let spent_by = |r: &str| r == rule || (unfinished(rule) && unfinished(r));
        // `context_full` is counted per step since the last unpark, not per
        // commit.
        let spent = limits_retry
            || rule != CONTEXT_FULL
                && facts
                    .retried
                    .iter()
                    .any(|(k, c, r)| *k == kind && *c == facts.head && spent_by(r));
        if spent {
            // The retry is spent, but the session is still dead: give it up
            // so the next author job starts new and does not resume it again.
            if rule == SESSION_REFUSED && spec.kind != JobKind::Verify {
                self.store.lane_session_refused(spec.ticket)?;
            }
            return Ok(None);
        }
        Ok(Some(Event::JobRetried {
            job,
            kind,
            rule: rule.to_string(),
            commit: facts.head,
            may_still_run: None,
            model: None,
            text: None,
            next: None,
        }))
    }

    /// Whether `job` ran in the lane's session resumed: its pick recorded
    /// `session` `resumed`.
    pub(super) fn resumed_lane_job(&self, ticket: TicketId, job: JobId) -> Result<bool, Halt> {
        Ok(matches!(
            self.model_picked(ticket, job)?,
            Some(Event::JobModelPicked { session: Some(session), .. }) if session == "resumed"
        ))
    }

    /// The latest `job.model_picked` of `job`.
    pub(super) fn model_picked(
        &self,
        ticket: TicketId,
        job: JobId,
    ) -> Result<Option<Event>, ConductorError> {
        let picked = self.store.newest_keyed(
            ticket,
            &["job.model_picked"],
            EventKey::Job,
            job.0,
            i64::MAX,
        )?;
        Ok(self.counted(picked.into_iter().collect())?.pop())
    }

    /// What a failed wait on, or read of, the job under `key` halts with.
    /// A job its runner no longer finds, its dir or `exit` file gone with no
    /// supervisor running it, is lost: it ends so in the store, counts toward
    /// no failure limit, and the pass ends uncounted, so the next one starts
    /// the step again with a new job (D-883-1, as D-857-1 for a host's
    /// reboot). While the runner finds it, or cannot say, the error stands.
    fn lost_or(&self, step: Step, spec: &JobSpec, job: JobId, key: &str, error: PortError) -> Halt {
        if matches!(
            error,
            PortError::HostDown { .. } | PortError::RateLimited { .. }
        ) {
            return error.into();
        }
        // Only a read that found its job dir or `exit` file missing says the
        // job is gone; any other failure keeps its own error.
        let text = error.to_string().to_lowercase();
        let missing = text.contains("no such file or directory") || text.contains("no job under");
        if !missing || !matches!(self.jobs.find(key), Ok(None)) {
            return error.into();
        }
        eprintln!("yardd: {key}: {error}");
        self.end_lost(step, spec, job, key, None, &Usage::default())
    }

    /// What a failed wait on `job` halts with: a wait for a host that
    /// registered again without the job (D-857-1), else [`Self::lost_or`].
    #[inline(never)]
    pub(super) fn wait_failed(
        &self,
        step: Step,
        spec: &JobSpec,
        job: JobId,
        key: &str,
        error: PortError,
    ) -> Halt {
        let rows = match self.store.jobs(spec.ticket) {
            Ok(rows) => rows,
            Err(error) => return error.into(),
        };
        let lost = rows
            .iter()
            .any(|row| row.id == job && row.log.as_deref() == Some(crate::store::LOST_ON_REGISTER));
        match lost {
            true => Halt::Wait(step, Wait::HostDown(self.host.clone())),
            false => self.lost_or(step, spec, job, key, error),
        }
    }

    /// Ends the pass for a job its runner recorded `lost` (its supervisor
    /// died with no `exit`), when it recorded no result either.
    #[inline(never)]
    fn lost_if_recorded(
        &self,
        step: Step,
        spec: &JobSpec,
        job: JobId,
        handle: &JobHandle,
        unfinished: bool,
        result: &JobResult,
    ) -> Result<(), Halt> {
        if !unfinished || !self.jobs.recorded_lost(handle) || self.store.handoff(job)?.is_some() {
            return Ok(());
        }
        Err(self.end_lost(step, spec, job, &handle.0, result.tokens, &result.usage))
    }

    /// End `job` as lost: no failure counts, what it left in the lane is
    /// saved as for any job that did not succeed, the job is stopped to free
    /// its slot, and the pass ends so the next starts a new job.
    #[inline(never)]
    fn end_lost(
        &self,
        step: Step,
        spec: &JobSpec,
        job: JobId,
        key: &str,
        tokens: Option<u64>,
        usage: &Usage,
    ) -> Halt {
        let log = crate::store::LOST_UNREAD;
        if !leaves_no_work(spec.kind)
            && let Err(saved) = self.save_wip_now(spec.ticket, job)
        {
            eprintln!("yardd: saving what lost job {key} left: {saved}");
        }
        if let Err(ended) = self
            .store
            .finish_job_using(job, JobState::Failed, log, tokens, usage)
        {
            return ended.into();
        }
        let on_machine = crate::service::check_machines::key_of(key).is_some();
        match on_machine {
            true => eprintln!("yardd: {key}: no pass; its check runs again on this host"),
            false => eprintln!("yardd: {key}: {log}"),
        }
        // Stopping it frees the job slot it held and what is left of its
        // checkout; a stop that fails leaves the slot to the host's next
        // registration.
        if let Err(stop) = self.jobs.stop(key) {
            eprintln!("yardd: stopping lost job {key}: {stop}");
        }
        if on_machine {
            // The host is up: the check goes back to its queue at once.
            let held = crate::values::port::HeldBy::BuildSlot {
                cause: "full",
                detail: "a check machine gave no pass, so the check runs on its host".into(),
            };
            return Halt::Wait(step, Wait::Held(Duration::from_secs(1), held));
        }
        Halt::Wait(step, Wait::HostDown(self.host.clone()))
    }

    /// [`Self::start_or_resume`], parking when `yard job stop` stopped the job
    /// while it waited. Its own frame: `run_job`'s is at the stack lint's limit.
    #[inline(never)]
    fn start_or_park_stopped(
        &self,
        step: Step,
        spec: &JobSpec,
        job: &Job,
        now: bool,
    ) -> Result<(JobHandle, bool), Halt> {
        match self.start_or_resume(step, spec, job, now) {
            Ok(started) => Ok(started),
            Err(halt) => {
                self.check_superseded(spec.ticket, job.id, &job.key, false)?;
                Err(self.stopped_unstarted(step, spec, job)?.unwrap_or(halt))
            }
        }
    }

    /// Whether a placement ended the check `job` (`check.superseded`).
    fn superseded(&self, ticket: TicketId, job: JobId) -> Result<bool, StoreError> {
        Ok(self.store.superseded_checks(ticket)?.contains(&job))
    }

    /// End a superseded check the placement's command did not end.
    fn discard_superseded(
        &self,
        ticket: TicketId,
        job: JobId,
        key: &str,
    ) -> Result<(), StoreError> {
        let unfinished = self.store.unfinished_jobs(ticket)?;
        if unfinished.iter().any(|row| row.id == job) {
            self.finish_stopped(job, key, "discarded: the ticket was placed elsewhere")?;
        }
        Ok(())
    }

    /// Halt [`Halt::Superseded`] when a placement ended the check `job`:
    /// nothing of its end is read. Unless it is known to have `ended`, it is
    /// stopped first; one that will not stop stays unfinished, keeping its
    /// slot. Its own frame, for the caller's stack.
    #[inline(never)]
    fn check_superseded(
        &self,
        ticket: TicketId,
        job: JobId,
        key: &str,
        ended: bool,
    ) -> Result<(), Halt> {
        if !self.superseded(ticket, job)? {
            return Ok(());
        }
        match ended {
            true => self.discard_superseded(ticket, job, key)?,
            false => match self.jobs.stop(key) {
                Ok(()) => self.discard_superseded(ticket, job, key)?,
                Err(error) => eprintln!("yardd: stopping {ticket}'s check {key}: {error}"),
            },
        }
        if let Err(error) = self.store.wait_end(ticket) {
            eprintln!("yardd: ending {ticket}'s wait: {error}");
        }
        Err(Halt::Superseded)
    }

    /// The park of a `job` whose start failed because `yard job stop` stopped
    /// it while it waited, ending it if the stop did not; `None` when nothing
    /// stopped it.
    fn stopped_unstarted(
        &self,
        step: Step,
        spec: &JobSpec,
        job: &Job,
    ) -> Result<Option<Halt>, Halt> {
        self.jobs.await_stop(spec.ticket);
        let Some(by) = self.stopped_job(spec.ticket, job.id)? else {
            return Ok(None);
        };
        let log = format!("stopped by {by} before it started");
        let unfinished = self.store.jobs(spec.ticket)?;
        if unfinished
            .iter()
            .any(|row| row.id == job.id && row.state.is_none())
        {
            self.finish_stopped(job.id, &job.key, &log)?;
        }
        if let Err(error) = self.store.wait_end(spec.ticket) {
            eprintln!("yardd: ending {}'s wait: {error}", spec.ticket);
        }
        Ok(Some(Halt::Park(ParkReport {
            step,
            reason: ParkReason::Stopped,
            seen: format!("the {} job was stopped by {by}", spec.kind),
            logs: vec![log],
        })))
    }

    /// Record that `job`, whose job `key` was just stopped, failed with `log`,
    /// with the tokens and cost its runner kept: a stopped job still ran its
    /// turns, and its row names its runner.
    pub(super) fn finish_stopped(
        &self,
        job: JobId,
        key: &str,
        log: &str,
    ) -> Result<(), StoreError> {
        let kept = match self.jobs.find(key) {
            Ok(Some(handle)) => self.jobs.result(&handle).ok(),
            _ => None,
        };
        let (tokens, usage) = kept.map_or((None, Usage::default()), |r| (r.tokens, r.usage));
        self.store
            .finish_job_using(job, JobState::Failed, log, tokens, &usage)
    }

    /// Start `job`, or resume the lane's session for an author's job of a
    /// `continue` node. The gate mints each start's lane token once the
    /// start is let through, so a start it queues or refuses leaves no token
    /// behind.
    pub(super) fn start_or_resume(
        &self,
        step: Step,
        spec: &JobSpec,
        job: &Job,
        now: bool,
    ) -> Result<(JobHandle, bool), Halt> {
        // An author's job of a `continue` node resumes the lane's session
        // when its pick said it can, and starts a new one in its place when
        // the harness refuses: the brief already carries the handoffs. A
        // verify that resumes its reviewer starts fresh in the same case,
        // and records nothing of the lane's session.
        let lane = spec.kind != JobKind::Verify;
        let mut retry_spec = None;
        if spec.kind == JobKind::Verify {
            let sent: Vec<FindingId> = spec.findings.iter().map(|finding| finding.id).collect();
            self.store.set_job_sent(job.id, &sent)?;
            let original = self.store.job_sent(job.id)?.unwrap_or_default();
            if original != sent {
                // A failed start may or may not have left an order on disk.
                // In either case the retry must use the first input list.
                let facts = self.folded(spec.ticket)?;
                let findings = claimed(self.store.findings(spec.ticket)?, &facts);
                let mut retry = spec.clone();
                retry.findings = original
                    .iter()
                    .filter_map(|id| {
                        spec.findings
                            .iter()
                            .find(|finding| finding.id == *id)
                            .or_else(|| findings.iter().find(|finding| finding.id == *id))
                            .cloned()
                    })
                    .collect();
                if retry.findings.len() != original.len() {
                    return Err(ConductorError::Missing("a finding sent to the verify").into());
                }
                if sent.is_empty() && !original.is_empty() {
                    retry.brief.push_str(
                        "\n\n## Retried verify inputs\n\nThe earlier start was sent the \
                         findings listed in this order. Ignore any section above saying no \
                         finding was sent; answer these findings by their IDs.",
                    );
                }
                retry_spec = Some(retry);
            }
        }
        let spec = retry_spec.as_ref().unwrap_or(spec);
        let texts = std::cell::OnceCell::new();
        if let Some(from) = &spec.lane.resume {
            match self.start_reading_brief(&texts, |fill| {
                self.jobs
                    .resume_filled(&job.key, &JobHandle(from.clone()), spec, fill)
            })? {
                Ok(handle) => {
                    if lane {
                        self.lane_prompted(spec, &job.key, &handle, false)?;
                    }
                    return Ok((handle, false));
                }
                Err(error) if tools_lost(&error) => return Err(tools_halt(step, error)),
                Err(PortError::Failed { message, .. }) => {
                    eprintln!(
                        "yardd: {}: the lane's session {from} cannot be resumed, a new one \
                         starts: {message}",
                        spec.ticket
                    );
                }
                Err(PortError::NotImplemented { .. }) => {}
                Err(error) => return Err(error.into()),
            }
            let spec = &JobSpec {
                lane: LaneJob {
                    resume: None,
                    news: None,
                    ..spec.lane.clone()
                },
                ..spec.clone()
            };
            let handle = self.start_fresh(step, spec, job, now, &texts)?;
            let why = if self.last_retried_for(spec, CUT, Some(job.id))? {
                "cut"
            } else {
                "refused"
            };
            self.lane_restarted(spec.ticket, job.id, lane, why)?;
            if lane {
                self.lane_prompted(spec, &job.key, &handle, true)?;
            }
            return Ok((handle, true));
        }
        let handle = self.start_fresh(step, spec, job, now, &texts)?;
        // The first job of a lane's session, or one that replaces it.
        if spec.lane.restore.is_some() && !spec.lane.fresh {
            self.lane_prompted(spec, &job.key, &handle, true)?;
        }
        Ok((handle, true))
    }

    /// Run `start`, a start or a resume, with the fill of the brief's slots.
    /// A read that failed reaches the caller as its own error, not as the
    /// start's.
    fn start_reading_brief(
        &self,
        texts: &std::cell::OnceCell<BriefTexts>,
        start: impl FnOnce(&Fill) -> Result<JobHandle, PortError>,
    ) -> Result<Result<JobHandle, PortError>, ConductorError> {
        let failed = std::cell::RefCell::new(None);
        let started = start(&|spec: &mut JobSpec| {
            self.fill_brief(spec, texts).map_err(|error| {
                let message = error.to_string();
                *failed.borrow_mut() = Some(error);
                PortError::Failed {
                    port: "yardd",
                    message,
                }
            })
        });
        match failed.into_inner() {
            Some(error) => Err(error),
            None => Ok(started),
        }
    }

    /// Start `job` fresh. A start whose version is gone for good fails the
    /// job the same way: `job_failed`, naming it, never an anonymous
    /// `pass_failed`. The runner refusing it, or its harness not starting, is
    /// an instant failure, which counts toward a dispatch stop; a refusal of
    /// yardd's own (the gate) is no failure of the step.
    pub(super) fn start_fresh(
        &self,
        step: Step,
        spec: &JobSpec,
        job: &Job,
        now: bool,
        texts: &std::cell::OnceCell<BriefTexts>,
    ) -> Result<JobHandle, Halt> {
        let bound = now.then_some(Duration::ZERO);
        let started = self.start_reading_brief(texts, |fill| {
            self.jobs.start_filled(&job.key, spec, bound, fill)
        })?;
        match started {
            Err(error) if tools_lost(&error) => Err(tools_halt(step, error)),
            Err(PortError::Failed { port, message }) if port != "yardd" => {
                // The job stays reserved and the next pass takes it up again:
                // the store counts it once, however often it is refused.
                if let Counted::Stopped(halt) =
                    self.dispatch_failed(step, spec, job.id, false, &message)?
                {
                    // The job that made the stop is ended, so it is not
                    // taken up again after a resume.
                    self.store.finish_job_using(
                        job.id,
                        JobState::Failed,
                        &message,
                        None,
                        &Usage {
                            failure: Some("not started".to_string()),
                            ..Usage::default()
                        },
                    )?;
                    return Err(halt);
                }
                Err(PortError::Failed { port, message }.into())
            }
            started => Ok(started?),
        }
    }

    /// The ticket's jobs, without those another `node` produced.
    fn jobs_of_node(
        &self,
        ticket: TicketId,
        node: Option<&str>,
    ) -> Result<Vec<crate::store::Job>, Halt> {
        let mut jobs = Vec::new();
        for job in self.store.jobs(ticket)? {
            let other = match node {
                Some(node) => self
                    .store
                    .job_producer(job.id)?
                    .is_some_and(|producer| producer != node),
                None => false,
            };
            if !other {
                jobs.push(job);
            }
        }
        Ok(jobs)
    }

    /// Whether the newest job of `spec`'s kind ended with a `job.retried`
    /// under `rule`; with `before`, the newest one older than that job, so a
    /// job already reserved for the retry is not the one asked about, and
    /// only jobs of the review node that job is for.
    pub(super) fn last_retried_for(
        &self,
        spec: &JobSpec,
        rule: &str,
        before: Option<JobId>,
    ) -> Result<bool, Halt> {
        let node = match before {
            Some(job) if is_reviewer(spec.kind) => self.store.job_producer(job)?,
            _ => None,
        };
        self.node_retried_for(spec, rule, before, node.as_deref())
    }

    fn node_retried_for(
        &self,
        spec: &JobSpec,
        rule: &str,
        before: Option<JobId>,
        node: Option<&str>,
    ) -> Result<bool, Halt> {
        let last = self
            .jobs_of_node(spec.ticket, node)?
            .into_iter()
            .rev()
            .find(|job| job.kind == spec.kind && before.is_none_or(|before| job.id < before));
        let Some(last) = last else {
            return Ok(false);
        };
        let retried =
            self.store
                .events_keyed(spec.ticket, &["job.retried"], EventKey::Job, last.id.0)?;
        Ok(self
            .counted(retried)?
            .iter()
            .any(|event| matches!(event, Event::JobRetried { rule: r, .. } if r == rule)))
    }
}
