//! Retries for a build that quits with no edit and a build or fix that saves
//! unfinished work: snapshots, retry limits, and later park reports.
//! Edit it for changes to these moves (`docs/design/models.md`, section 3).

use super::*;

/// The `job.retried` rule of the move. It is counted apart from the other
/// rules, and happens once per ticket: a build step is the only one it has.
pub(super) const GAVE_UP: &str = "gave_up";

/// The starting worktree of a build or fix, `{job, head, clean, step, tree}`.
/// The job's last record holds.
pub(super) const START_STATE: &str = "build.start_state";

/// The move a ticket's record holds.
struct Moved {
    job: JobId,
    model: String,
    text: String,
}

/// Whether `spec` is a build step's own build: no fix and no repair.
fn builds(step: Step, spec: &JobSpec) -> bool {
    step == Step::Build
        && spec.kind == JobKind::Build
        && spec.repair.is_none()
        && spec.conflict.is_none()
}

impl Conductor<'_> {
    /// Record the worktree as `job`, about to start, finds it. A worktree
    /// that cannot be read is recorded as not clean, so the job parks if it
    /// quits.
    #[inline(never)]
    pub(super) fn record_start_state(
        &self,
        step: Step,
        spec: &JobSpec,
        job: JobId,
    ) -> Result<(), Halt> {
        if !matches!(spec.kind, JobKind::Build | JobKind::Fix) {
            return Ok(());
        }
        // A restarted pass must retain the snapshot from before the job ran.
        if self.start_state(spec.ticket, job)?.is_some() {
            return Ok(());
        }
        let repo = self.store.ticket(spec.ticket)?.repo;
        let state = self.git.state(&repo, spec.ticket).ok().flatten();
        let clean = state.as_ref().is_some_and(|s| s.uncommitted.is_empty());
        // Include any deferred save that is not visible in the worktree. A
        // head-only snapshot would mistake that inherited work for this job's.
        let snapshot = match self.worktree_of(spec.ticket)? {
            Some(worktree)
                if state.is_some()
                    && worktree.path == spec.worktree
                    && !self.others_review(spec.ticket, job)? =>
            {
                self.git.wip_tree(&worktree).ok()
            }
            _ => None,
        };
        let payload = json!({"job": job, "head": state.map(|s| s.head), "clean": clean,
                             "step": step.to_string(), "tree": snapshot});
        self.append(
            spec.ticket,
            &Event::Other {
                name: START_STATE.to_string(),
                payload,
            },
        )?;
        Ok(())
    }

    /// The last [`START_STATE`] record of `job`.
    fn start_state(&self, ticket: TicketId, job: JobId) -> Result<Option<serde_json::Value>, Halt> {
        Ok(self
            .store
            .events_named(ticket, &[START_STATE])?
            .into_iter()
            .rev()
            .find(|row| row.payload["job"] == json!(job))
            .map(|row| row.payload))
    }

    fn moved(&self, ticket: TicketId) -> Result<Option<Moved>, Halt> {
        Ok(self
            .events_named(ticket, &["job.retried"])?
            .into_iter()
            .find_map(|event| match event {
                Event::JobRetried {
                    job,
                    rule,
                    model: Some(model),
                    text,
                    ..
                } if rule == GAVE_UP => Some(Moved {
                    job,
                    model,
                    text: text.unwrap_or_default(),
                }),
                _ => None,
            }))
    }

    /// The entry a `spec` build pick skips: the one whose job gave up.
    #[inline(never)]
    pub(super) fn gave_up_entry(&self, step: Step, spec: &JobSpec) -> Result<Option<String>, Halt> {
        if !builds(step, spec) {
            return Ok(None);
        }
        Ok(self.moved(spec.ticket)?.map(|moved| moved.model))
    }

    /// Whether `job` is the one the move started: the last job before it that
    /// picked a model is the one that gave up. It starts a new session.
    #[inline(never)]
    pub(super) fn follows_gave_up(&self, spec: &JobSpec, job: JobId) -> Result<bool, Halt> {
        if spec.kind != JobKind::Build {
            return Ok(false);
        }
        let Some(moved) = self.moved(spec.ticket)? else {
            return Ok(false);
        };
        let before = self
            .store
            .jobs(spec.ticket)?
            .into_iter()
            .rev()
            .find(|row| row.kind == spec.kind && row.id < job && row.model.is_some());
        Ok(before.is_some_and(|row| row.id == moved.job))
    }

    /// End `job`, which its handoff parks with `report`. `Ok` says it was a
    /// build that gave up with nothing changed: it has ended as failed, and
    /// the move to the next model is recorded in place of the park.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn park_by_handoff(
        &self,
        step: Step,
        spec: &JobSpec,
        job: JobId,
        state: JobState,
        result: &JobResult,
        mut report: ParkReport,
        retry: bool,
    ) -> Result<(), Halt> {
        let unfinished = if retry {
            self.unfinished_move(step, spec, job)?
        } else {
            None
        };
        let event = if unfinished.is_some() {
            unfinished
        } else if retry {
            self.gave_up_move(step, spec, job)?
        } else {
            None
        };
        if let Some(event) = event {
            let resume_step =
                matches!(&event, Event::JobRetried { rule, .. } if rule == "unfinished");
            let (name, payload) = event.to_row().map_err(StoreError::Json)?;
            let ended = (
                JobState::Failed,
                result.log.as_str(),
                result.tokens,
                &result.usage,
            );
            let held = self.held(spec.ticket);
            self.store
                .finish_job_held(held, job, ended, (&name, &payload))?;
            // Re-enter the conductor so the spend brake, holds and pauses
            // are checked again before a new job is reserved.
            return if resume_step {
                Err(Halt::Superseded)
            } else {
                Ok(())
            };
        }
        if report.reason == ParkReason::JobFailed {
            self.name_gave_up(step, spec, job, &mut report.seen)?;
            self.name_unfinished(step, spec, &mut report.seen)?;
        }
        let spent = (result.tokens, result.usage.clone());
        self.store
            .end_job_with_next_write(spec.ticket, job, state, &result.log, spent);
        Err(Halt::Park(report))
    }

    /// The unfinished continuations of this step since a role restarted it.
    fn unfinished_reports(
        &self,
        ticket: TicketId,
        step: Step,
    ) -> Result<Vec<(JobId, String)>, Halt> {
        let names = [UNPARKED, "ticket.placed", "job.retried", START_STATE];
        let rows = self.store.events_named(ticket, &names)?;
        let since = rows
            .iter()
            .rposition(|row| row.name == UNPARKED || row.name == "ticket.placed")
            .map_or(0, |at| at + 1);
        let mut reports = Vec::new();
        for row in &rows[since..] {
            if row.name != "job.retried" || row.payload["rule"] != "unfinished" {
                continue;
            }
            let Some(id) = row.payload["job"].as_i64() else {
                continue;
            };
            let job = JobId(id);
            let start = rows
                .iter()
                .rev()
                .find(|start| start.name == START_STATE && start.payload["job"] == json!(job));
            if start.is_some_and(|start| start.payload["step"] == step.to_string()) {
                reports.push((
                    job,
                    row.payload["text"].as_str().unwrap_or_default().to_string(),
                ));
            }
        }
        Ok(reports)
    }

    /// Retry only work that was both changed during this job and saved.
    fn unfinished_move(
        &self,
        step: Step,
        spec: &JobSpec,
        job: JobId,
    ) -> Result<Option<Event>, Halt> {
        if !matches!(spec.kind, JobKind::Build | JobKind::Fix) {
            return Ok(None);
        }
        let Some(handoff) = self.store.handoff(job)? else {
            return Ok(None);
        };
        if handoff.outcome != "blocked" || handoff.form["blocked"]["kind"] != "unfinished" {
            return Ok(None);
        }
        if self.unfinished_reports(spec.ticket, step)?.len() >= 2 {
            return Ok(None);
        }
        let Some(start) = self.start_state(spec.ticket, job)? else {
            return Ok(None);
        };
        let old_tree = start["tree"].as_str();
        let Some(old_head) = start["head"].as_str() else {
            return Ok(None);
        };
        let Some(saved) = self.store.held_event(spec.ticket, WIP_SAVED) else {
            return Ok(None);
        };
        if saved["after_job"].as_i64() != Some(job.0) {
            return Ok(None);
        }
        let Some(commit) = saved["commit"].as_str() else {
            return Ok(None);
        };
        if self.others_review(spec.ticket, job)? {
            return Ok(None);
        }
        let Some(worktree) = self.worktree_of(spec.ticket)? else {
            return Ok(None);
        };
        if worktree.path != spec.worktree {
            return Ok(None);
        }
        let repo = self.store.ticket(spec.ticket)?.repo;
        let Some(end) = self.git.state(&repo, spec.ticket).ok().flatten() else {
            return Ok(None);
        };
        if end.head.0 == old_head {
            let Some(old_tree) = old_tree else {
                return Ok(None);
            };
            let Ok(tree) = self.git.tree(&worktree, &CommitSha(commit.to_string())) else {
                return Ok(None);
            };
            if tree == old_tree {
                return Ok(None);
            }
        }
        let model = self
            .store
            .jobs(spec.ticket)?
            .into_iter()
            .find(|row| row.id == job)
            .and_then(|row| row.model);
        Ok(Some(Event::JobRetried {
            job,
            kind: spec.kind,
            rule: "unfinished".to_string(),
            commit: self.recorded_facts(spec.ticket)?.head,
            may_still_run: None,
            model,
            text: handoff.form["blocked"]["details"]
                .as_str()
                .map(str::to_string),
            next: None,
        }))
    }

    pub(super) fn unfinished_brief(
        &self,
        step: Step,
        spec: &JobSpec,
        job: JobId,
    ) -> Result<Option<String>, Halt> {
        let Some((_, text)) = self.unfinished_pending(spec.ticket, step, spec.kind, Some(job))?
        else {
            return Ok(None);
        };
        Ok(Some(format!(
            "\n\n## Continue unfinished work\n\nThe previous job saved its work and said:\n\n{text}\n\nContinue from the saved branch."
        )))
    }

    /// Whether the latest unfinished job is still being continued, including
    /// intervening attempts that themselves were retried before finishing.
    pub(super) fn unfinished_pending(
        &self,
        ticket: TicketId,
        step: Step,
        kind: JobKind,
        before: Option<JobId>,
    ) -> Result<Option<(JobId, String)>, Halt> {
        let Some((previous, text)) = self.unfinished_reports(ticket, step)?.pop() else {
            return Ok(None);
        };
        let retried: std::collections::BTreeSet<_> = self
            .store
            .events_named(ticket, &["job.retried"])?
            .into_iter()
            .filter_map(|row| row.payload["job"].as_i64().map(JobId))
            .collect();
        let jobs = self.store.jobs(ticket)?;
        if !jobs
            .iter()
            .any(|row| row.id == previous && row.kind == kind)
        {
            return Ok(None);
        }
        let pending = jobs
            .iter()
            .filter(|row| {
                row.kind == kind
                    && row.id > previous
                    && before.is_none_or(|id| row.id < id)
                    && row.handle.is_some()
            })
            .all(|row| retried.contains(&row.id));
        Ok(pending.then_some((previous, text)))
    }

    fn name_unfinished(&self, step: Step, spec: &JobSpec, seen: &mut String) -> Result<(), Halt> {
        for (job, text) in self.unfinished_reports(spec.ticket, step)? {
            seen.push_str(&format!("\nJob {job} continued with work left: {text}"));
        }
        Ok(())
    }

    /// Add to a park of the build `job` what the job that gave up before it
    /// said, so it names both.
    fn name_gave_up(
        &self,
        step: Step,
        spec: &JobSpec,
        job: JobId,
        seen: &mut String,
    ) -> Result<(), Halt> {
        if !builds(step, spec) {
            return Ok(());
        }
        let Some(first) = self.moved(spec.ticket)? else {
            return Ok(());
        };
        let row = self.store.jobs(spec.ticket)?;
        let model = job_model(row.iter().find(|row| row.id == job));
        seen.push_str(&format!(
            "\nThis was job {job} on {model}. Job {} on {} gave up first with nothing changed, \
             so the build moved on: {}",
            first.job, first.model, first.text
        ));
        Ok(())
    }

    /// The `job.retried` that moves the build on from `job`: `None` unless it
    /// ended `blocked` of kind `other`, left the worktree as it found it, no
    /// role pinned a model, the ticket has had no move, and the step's list
    /// holds another entry that may run here now or once quota allows.
    fn gave_up_move(&self, step: Step, spec: &JobSpec, job: JobId) -> Result<Option<Event>, Halt> {
        if !builds(step, spec) || spec.quota.pin.is_some() || self.moved(spec.ticket)?.is_some() {
            return Ok(None);
        }
        let Some(handoff) = self.store.handoff(job)? else {
            return Ok(None);
        };
        let blocked = &handoff.form["blocked"];
        if handoff.outcome != "blocked" || blocked["kind"].as_str() != Some("other") {
            return Ok(None);
        }
        if !self.left_unchanged(spec, job)? {
            return Ok(None);
        }
        let rows = self.store.jobs(spec.ticket)?;
        let Some(model) = rows
            .into_iter()
            .find(|row| row.id == job)
            .and_then(|row| row.model)
        else {
            return Ok(None);
        };
        let Some(next) = self.next_entry(spec, &model)? else {
            return Ok(None);
        };
        let facts = self.recorded_facts(spec.ticket)?;
        Ok(Some(Event::JobRetried {
            job,
            kind: spec.kind,
            rule: GAVE_UP.to_string(),
            commit: facts.head,
            may_still_run: None,
            model: Some(model),
            text: Some(blocked["details"].as_str().unwrap_or_default().to_string()),
            next,
        }))
    }

    /// Whether the worktree was clean when `job` started, is clean now and is
    /// at the same head. No record, or a worktree that cannot be read, is no.
    fn left_unchanged(&self, spec: &JobSpec, job: JobId) -> Result<bool, Halt> {
        let Some(start) = self.start_state(spec.ticket, job)? else {
            return Ok(false);
        };
        let repo = self.store.ticket(spec.ticket)?.repo;
        let Some(end) = self.git.state(&repo, spec.ticket).ok().flatten() else {
            return Ok(false);
        };
        Ok(start["clean"] == json!(true)
            && end.uncommitted.is_empty()
            && start["head"] == json!(end.head))
    }

    /// The pick of the list without the entry `quit`: `None` when no other
    /// entry can run here. `Some(None)` when others can only later, for quota
    /// or a dispatch stop, and the ticket is to wait for them.
    fn next_entry(&self, spec: &JobSpec, quit: &str) -> Result<Option<Option<String>>, Halt> {
        let ticket = self.store.ticket(spec.ticket)?;
        let (host, node) = (self.exec_host(spec.kind, None)?, self.stop_node(spec)?);
        let mut probe = Box::new(spec.clone());
        probe.not_harness = ticket.not_harness;
        probe.lane.session_model = None;
        // Readings may have changed while the job ran: the next pick reads
        // them again, and this one must name the same entry.
        probe.quota = QuotaView {
            tried: spec.quota.tried.clone(),
            ..self.store.quota_view(&self.started().quota())?
        };
        probe.quota.gave_up = Some(quit.to_string());
        probe.quota.stopped = self.store.dispatch_stopped(&host, &node)?;
        let Some(pick) = self.jobs.pick(&probe) else {
            return Ok(None);
        };
        if let Some(chosen) = pick.chosen {
            return Ok(Some(Some(chosen.model)));
        }
        let later = pick.skipped.iter().any(|(entry, why)| {
            entry != quit && (probe.quota.gives(why) || probe.quota.stops(why))
        });
        Ok(later.then_some(None))
    }
}
