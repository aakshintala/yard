//! Picking a job's model and lane, and the job's brief and docs.

use super::*;
use crate::StoreConfig;
use crate::session_age::{LastTurn, NextTurn, Verdict};

/// Whether the job of `spec`, picked on `family`, reads what that family
/// wrote and ran on it by preference only: what `job.model_picked` records as
/// `author_family`.
fn reviews_on_author(spec: &JobSpec, family: &str) -> bool {
    let reviews = matches!(
        spec.kind,
        JobKind::Review | JobKind::Behaviour | JobKind::Verify | JobKind::PlanVerify
    );
    reviews && spec.family_preference.is_some() && spec.authors.iter().any(|a| a == family)
}

impl Conductor<'_> {
    /// [`Conductor::job`] without the park: how the job ended, for a step that
    /// reads a failed job's output.
    ///
    /// `on` is the commit a check is for. It is recorded with the job before
    /// the job starts, and a check left behind on another commit is not
    /// adopted: it checked that commit, not this one, so it is stopped, ended
    /// as discarded, and a fresh check starts.
    ///
    /// A job that `job.stopped` names parks at `step` with `stopped`,
    /// however it ended and whatever `retry` says.
    ///
    /// With `retry`, a failed job that never reached a model, of a kind not
    /// yet retried on this head, ends in the same transaction that appends
    /// `job.retried`, and the last field is `true`: the caller starts it once
    /// more. A pass that dies before that transaction leaves the job
    /// unfinished, and the next pass waits on it and decides again.
    ///
    /// Any other job ends with the step's next write under the claim: its
    /// done event, review, verify or park (see
    /// [`Store::end_job_with_next_write`]). A pass that dies first leaves it
    /// unfinished, and the next pass adopts it by key instead of starting
    /// another.
    /// Pick the entry `job` starts on, record it on the job's row and as
    /// `job.model_picked`, the job's start; a job that picks no model records
    /// `job.started`. With no entry the rules allow, the job ends as not
    /// started and the pass waits at `step`. Returns the spec to start: when
    /// the ticket was edited since `spec`'s brief was built, the brief begins
    /// with the new text. The revision is read in the transaction that appends
    /// the start, so an edit lands wholly before the brief or wholly after the
    /// start. A job whose start is already recorded on this revision and
    /// model, one a full job cap held unstarted, appends no second start.
    /// Returns `None`, with nothing appended, when the job's inputs
    /// were written for another revision by a pass that died before the
    /// supervisor took them, for an entry the ticket's `not-harness:`
    /// marks pass over now, or when those marks changed since the pick: the
    /// caller discards the job and reserves another.
    pub(super) fn pick(
        &self,
        step: Step,
        job: &crate::store::Job,
        spec: &JobSpec,
    ) -> Result<Option<Box<JobSpec>>, Halt> {
        // The ticket's `not-harness:` marks as they stand now (move.md
        // section 9): every job kind, reviews and verifies included.
        let ticket = self.store.ticket(spec.ticket)?;
        // An author's job of a `continue` node runs in the lane's session,
        // whose model its pick prefers (`docs/design/pipeline.md`, section
        // 4).
        let node = lane_node(self.shape(&ticket).pipeline, spec);
        let session = match node {
            Some(node) if node.session.unwrap_or(Session::Continue) == Session::Continue => {
                self.store.lane_session(spec.ticket)?
            }
            _ => None,
        };
        // The dispatch stops of this step where the job runs, read at each
        // pick: a stop another lane recorded since the last one bars its
        // entry now.
        let (host, step_node) = (self.exec_host(spec.kind, None)?, self.stop_node(spec)?);
        // The job a build that gave up moved to takes the list's next entry
        // in a new session.
        let moved = self.follows_gave_up(spec, job.id)?;
        let spec = &JobSpec {
            not_harness: ticket.not_harness.clone(),
            lane: LaneJob {
                session_model: session
                    .as_ref()
                    .filter(|session| session.job.is_some() && !moved)
                    .and_then(|session| session.model.clone()),
                ..spec.lane.clone()
            },
            quota: QuotaView {
                stopped: self.store.dispatch_stopped(&host, &step_node)?,
                ..spec.quota.clone()
            },
            ..spec.clone()
        };
        let picked = self.jobs.pick(spec);
        self.track_harness(&ticket)?;
        // Every entry of the list the ticket's marks pass over now, past the
        // one chosen too: the entry an earlier pass left a job's inputs
        // written for may sit after the one this pick takes.
        let mut barred: Vec<String> = Vec::new();
        let model = match picked {
            Some(crate::ports::job_runner::Pick {
                chosen: None,
                skipped,
                harness_gap,
                ..
            }) => {
                let why = no_entry(spec.kind, spec.tier, &skipped);
                let log = format!("{}{why}", crate::store::NOT_STARTED);
                self.store
                    .end_unstarted_job(self.held(spec.ticket), &job.key, &log)?;
                // Every entry passed over for a harness the host refuses or
                // the ticket's marks: time does not cure that, so the ticket
                // parks and its lane frees (`docs/design/models.md`, M6).
                if harness_gap {
                    let host = self.holder.strip_prefix("run@");
                    let host = host.unwrap_or(&self.holder);
                    return Err(Halt::Park(ParkReport {
                        step,
                        reason: ParkReason::HostFit,
                        seen: format!(
                            "host {host} can run no entry of the step: {why}",
                            host = crate::config::shown_host(host)
                        ),
                        logs: Vec::new(),
                    }));
                }
                // An entry quota keeps out, or a review's family rule does,
                // makes it a wait on quota (`docs/design/models.md`, section
                // 4): a review with no family left waits as one with no
                // provider left, and its alert names the families.
                let reviews = matches!(
                    spec.kind,
                    JobKind::Review | JobKind::Behaviour | JobKind::Verify | JobKind::PlanVerify
                );
                let mut out: Vec<String> = Vec::new();
                for (_, why) in &skipped {
                    let family = reviews
                        && spec.authors.iter().any(|family| {
                            *why == crate::ports::job_runner::live::family_why(family)
                        });
                    if (family || spec.quota.gives(why)) && !out.contains(why) {
                        out.push(why.clone());
                    }
                }
                // An entry a dispatch stop on this host keeps out makes it a
                // wait on the stop: it holds no lane, and a resume ends it
                // (`docs/design/models.md`, amendment 2026-12-11).
                let stopped: Vec<String> = skipped
                    .iter()
                    .filter(|(_, why)| spec.quota.stops(why))
                    .map(|(_, why)| why.clone())
                    .collect();
                let wait = match (stopped.is_empty(), out.is_empty()) {
                    (false, _) => Wait::DispatchStopped(spec.kind, stopped),
                    (true, true) => {
                        Wait::NoModel(pin_gone_why(&spec.quota, skipped.is_empty(), why))
                    }
                    (true, false) => Wait::Quota(spec.kind, pinned_why(&spec.quota, out)),
                };
                return Err(Halt::Wait(step, wait));
            }
            Some(crate::ports::job_runner::Pick {
                chosen: Some(model),
                skipped,
                list,
                marked,
                paces,
                ..
            }) => {
                self.store.set_job_model(job.id, &model, spec.tier)?;
                barred = marked;
                Some((model, skipped, list, paces))
            }
            None => None,
        };
        let cut_retry = self.last_retried_for(spec, CUT, Some(job.id))?;
        let model_name = model.as_ref().map(|(model, ..)| model.model.as_str());
        // A fix's verify may resume the reviewer whose findings it judges
        // (`docs/design/pipeline.md`, section 4, "Reviewers").
        let plan = match spec.kind {
            JobKind::Verify => {
                let pipeline = self.shape(&ticket).pipeline;
                self.verify_plan(spec, job.id, pipeline, model_name)?
            }
            _ => self.lane_plan(spec, node, session.as_ref(), model_name, cut_retry),
        };
        // The retry of a job whose context filled up starts a new session;
        // a `fresh` node's is its own, as each of its jobs' is.
        let plan = match (self.context_retry(spec.ticket, spec.kind)?, plan) {
            (Some(_), LanePlan::Fresh(_)) => LanePlan::Fresh(Some("context")),
            (Some(_), _) => LanePlan::New(Some("context")),
            (None, plan) => plan,
        };
        let plan = match plan {
            LanePlan::Fresh(why) => LanePlan::Fresh(why),
            // A context retry stays one: its brief and compaction restore
            // carry the reading limits.
            _ if moved && plan.why() != Some("context") => LanePlan::New(Some("gave_up")),
            plan => plan,
        };
        // A job that an earlier pass started on an entry in `barred`, and
        // left with its inputs written, is discarded as it is for another
        // revision, since the supervisor would take those inputs as they are.
        let unfinished_brief = self.unfinished_brief(step, spec, job.id)?;
        let plan = match (&unfinished_brief, plan) {
            (Some(_), LanePlan::Fresh(_)) => LanePlan::Fresh(Some("unfinished")),
            (Some(_), _) => LanePlan::New(Some("unfinished")),
            (None, plan) => plan,
        };
        let started =
            self.store
                .append_held_at_start(self.held(spec.ticket), job.id, |ticket, rows| {
                    let mut started = self.rebrief(spec, ticket)?;
                    // The marks are read again here, in the transaction: a mark
                    // set since the pick above leaves the job unstarted, and the
                    // next pick reads it.
                    // A dispatch stop recorded since the pick bars its entry too.
                    let stopped = match &model {
                        Some((model, ..)) => self
                            .store
                            .dispatch_stop(&host, &step_node, &model.model)?
                            .is_some(),
                        None => false,
                    };
                    if started_at(rows, job.id).is_some_and(|had| had != started.revision)
                        || ticket.not_harness != spec.not_harness
                        || picked_model(rows, job.id).is_some_and(|was| barred.contains(&was))
                        || stopped
                    {
                        return Ok((None, None));
                    }
                    self.mark_briefed(job, &mut started)?;
                    if let Some(node) = node {
                        self.lane_brief(&plan, node, session.as_ref(), ticket, &mut started)?;
                    }
                    if let Some(section) = &unfinished_brief {
                        started.brief.push_str(section);
                        if let Some(news) = &mut started.lane.news {
                            news.push_str(section);
                        }
                    }
                    // A verify that resumes its reviewer is sent the fix in place
                    // of the ticket; it holds no lane session.
                    if let (JobKind::Verify, LanePlan::Resume(from)) = (spec.kind, &plan) {
                        started.lane.news = Some(verify_resume::verify_news(&started.brief));
                        started.lane.resume = Some(from.clone());
                    }
                    // A job an earlier pass recorded the start of, on this
                    // revision and this model, and that a host's job cap held
                    // unstarted since, records no second start: the event is the
                    // job's start, once (t-899).
                    let picked = model.as_ref().map(|(model, ..)| model.model.clone());
                    if started_at(rows, job.id) == Some(started.revision)
                        && picked_model(rows, job.id) == picked
                    {
                        return Ok((Some(started), None));
                    }
                    let event = match model {
                        Some((model, skipped, list, paces)) => Event::JobModelPicked {
                            chosen_by: chosen_by(&spec.quota, &model.model),
                            // Set only where the family is a preference
                            // (`family_preference`), and only reviews carry one.
                            author_family: reviews_on_author(spec, &model.family),
                            job: job.id,
                            model: model.model,
                            provider: model.provider,
                            skipped: skipped
                                .into_iter()
                                .map(|(model, why)| Skipped { model, why })
                                .collect(),
                            revision: Some(started.revision),
                            list: list
                                .into_iter()
                                .map(|(model, provider)| Listed { model, provider })
                                .collect(),
                            paces: paces
                                .into_iter()
                                .map(|(model, pace_pct)| Paced { model, pace_pct })
                                .collect(),
                            session: Some(plan.name().to_string()),
                            why: plan.why().map(str::to_string),
                        },
                        None => Event::JobStarted {
                            job: job.id,
                            revision: started.revision,
                        },
                    };
                    let row = event.to_row().map_err(StoreError::Json)?;
                    Ok((Some(started), Some(row)))
                })?;
        // Boxed to keep `run_job`'s frame under the stack lint.
        Ok(started.map(Box::new))
    }

    /// Which session `spec`'s job runs in, its model `model`: a fresh one
    /// for a review, a verify or a `fresh` node; for a `continue` node the
    /// lane's `session` resumed, or a new one, and why, when it cannot be:
    /// another model, another host or worktree path (a harness finds a
    /// session by the directory it ran in), a session the runner cannot
    /// resume (its file is gone; why `cut` for the retry of a cut job), or a
    /// `yard session reset`.
    pub(super) fn lane_plan(
        &self,
        spec: &JobSpec,
        node: Option<&Node>,
        session: Option<&LaneSession>,
        model: Option<&str>,
        cut_retry: bool,
    ) -> LanePlan {
        if node.is_none_or(|node| node.session == Some(Session::Fresh)) {
            return LanePlan::Fresh(None);
        }
        let Some(session) = session else {
            return LanePlan::New(None);
        };
        let Some(from) = &session.job else {
            // A session given up because the harness refused it after the
            // job started has no job and no reset.
            return LanePlan::New(Some(match session.reset_at {
                Some(_) => "reset",
                None => "refused",
            }));
        };
        // The session-age rule (`crate::session_age`): another model or
        // harness starts fresh; past the harness's cache TTL, a transcript
        // over the limit starts fresh with a handoff.
        let verdict = self.session_age(session, model);
        if let Verdict::Fresh(_) = verdict {
            return LanePlan::New(verdict.why());
        }
        if session.host.as_deref() != Some(self.host.as_str()) {
            return LanePlan::New(Some("host"));
        }
        if session.worktree.as_deref() != Some(&*spec.worktree.to_string_lossy()) {
            return LanePlan::New(Some("worktree"));
        }
        let from_job = JobHandle(from.clone());
        if model.is_some_and(|model| !self.jobs.same_harness(&from_job, model)) {
            return LanePlan::New(Some("harness"));
        }
        // The retry of a cut job resumes the session as any author job does
        // when the harness can; a cut that left no session to resume starts
        // new, why `cut` (t-1085).
        if !self.jobs.can_resume(&from_job) {
            return LanePlan::New(Some(if cut_retry { "cut" } else { "refused" }));
        }
        if verdict == Verdict::Handoff {
            return LanePlan::New(Some("size"));
        }
        LanePlan::Resume(from.clone())
    }

    /// What the session-age rule says of resuming the lane's `session` on
    /// `model`: the harnesses are those the config names as serving each
    /// model, the TTL the next one's and the limit `[jobs]
    /// resume_max_tokens`.
    fn session_age(&self, session: &LaneSession, model: Option<&str>) -> Verdict {
        let (at, size) = (session.last_ended_at, session.transcript);
        self.turn_age(session.model.as_deref(), at, size, model)
    }

    /// What the session-age rule says of resuming, on `model`, a session
    /// whose last turn ran on `last` and ended `at` with transcript `size`.
    pub(super) fn turn_age(
        &self,
        last: Option<&str>,
        at: Option<Timestamp>,
        size: Option<crate::session_age::TranscriptSize>,
        model: Option<&str>,
    ) -> Verdict {
        let config = self.settings().config();
        let serving = |model: Option<&str>| model.and_then(|model| config.harness_for(model));
        let next = serving(model);
        let ttl = next.map_or(
            Duration::from_secs(harness::Driver::default_cache_ttl_secs("")),
            |(name, harness)| harness.cache_ttl(name),
        );
        // Lane sessions have always compared the underlying model, not its effort.
        let model_id = crate::ports::job_runner::live::model_id;
        crate::session_age::decide(
            &LastTurn {
                model: last.map(model_id),
                harness: serving(last).map(|(name, _)| name),
                at,
                size,
                lifetime: None,
            },
            &NextTurn {
                model: model.map(model_id),
                harness: next.map(|(name, _)| name),
                now: self.store.now(),
                ttl,
                max_tokens: config.jobs.resume_max_tokens,
            },
        )
    }

    /// Fill what an author's job of `node` carries for the lane's session
    /// by `plan`: the brief put back after a compaction and the window it
    /// compacts at; for a new session after an earlier one, the newest
    /// handoff of each earlier author node in its brief; for a resume, the
    /// job it continues and what is new since `session`'s last prompt. A
    /// `fresh` node's job carries none of it, but for the retry of a job
    /// whose context filled up: what is put back after a compaction.
    pub(super) fn lane_brief(
        &self,
        plan: &LanePlan,
        node: &Node,
        session: Option<&LaneSession>,
        ticket: &Ticket,
        started: &mut JobSpec,
    ) -> Result<(), StoreError> {
        let context = plan.why() == Some("context");
        let fresh = matches!(plan, LanePlan::Fresh(_));
        if fresh && !context {
            return Ok(());
        }
        let mut restore = restore_brief(self.store, ticket)?;
        // A compaction keeps the limits.
        if context {
            restore.push_str(READING_LIMITS);
        }
        started.lane.restore = Some(restore);
        started.lane.fresh = fresh;
        if fresh {
            return Ok(());
        }
        started.lane.compact_window_tokens = Some(node.compact_window_tokens);
        // A new session is sent what the earlier ones handed off; so is a
        // resume, in case the harness refuses it and the job starts new.
        let handoffs = self.store.newest_session_handoffs(ticket.id)?;
        let why = match plan {
            LanePlan::New(Some(why)) => why_said(why),
            LanePlan::New(None) => "none was kept for them",
            _ => why_said("refused"),
        };
        let earlier = crate::store::earlier_handoffs_section(&handoffs, why);
        if !earlier.is_empty() {
            started.brief = format!("{}\n\n{earlier}", started.brief.trim_end());
        }
        // A session the session-age rule starts fresh for its size: the
        // earlier jobs' handoffs above are their own final text, whole; the
        // PR's unsettled findings go with them.
        if *plan == LanePlan::New(Some("size")) {
            let findings: Vec<(i64, String)> = self
                .store
                .open_findings(ticket.id)?
                .into_iter()
                .map(|finding| (finding.id.0, finding.body))
                .collect();
            // The session's own final text, whole: its newest job's text.
            let last = session
                .and_then(|session| session.job.as_ref())
                .and_then(|handle| {
                    let job = self
                        .store
                        .jobs(ticket.id)
                        .ok()?
                        .into_iter()
                        .find(|job| job.handle.as_ref() == Some(handle))?;
                    let text = std::fs::read_to_string(job.log.as_deref()?).ok()?;
                    Some((job.key, text))
                });
            let handoff = crate::session_age::handoff(
                last.as_ref()
                    .map(|(key, text)| (key.as_str(), text.as_str())),
                &findings,
            );
            if !handoff.is_empty() {
                started.brief = format!("{}\n\n{handoff}", started.brief.trim_end());
            }
        }
        if let (LanePlan::Resume(from), Some(session)) = (plan, session) {
            let full = started.brief.clone();
            let full = match full.find("\n\n## Earlier work on this ticket\n") {
                Some(at) => &full[..at],
                None => &full,
            };
            started.lane.news = Some(lane_news(self.store, ticket, full, session)?);
            started.lane.resume = Some(from.clone());
        }
        Ok(())
    }

    /// The pick of `job` said it resumes the lane's session and the runner
    /// refused at once, so a new one started: record the pick again as that,
    /// `session` `new` and why `why` (`refused`, or `cut` for the retry of a
    /// cut job), so the record names the session the job ran in; for a
    /// verify that was to resume its reviewer, not `lane`, `fresh`. The
    /// latest `job.model_picked` of a job is the one read.
    pub(super) fn lane_restarted(
        &self,
        ticket: TicketId,
        job: JobId,
        lane: bool,
        why: &str,
    ) -> Result<(), Halt> {
        let picked = self
            .events_named(ticket, &["job.model_picked"])?
            .into_iter()
            .rev()
            .find_map(|event| match event {
                Event::JobModelPicked { job: id, .. } if id == job => Some(event),
                _ => None,
            });
        if let Some(Event::JobModelPicked {
            job,
            model,
            provider,
            skipped,
            revision,
            list,
            paces,
            chosen_by,
            author_family,
            ..
        }) = picked
        {
            self.append(
                ticket,
                &Event::JobModelPicked {
                    job,
                    model,
                    provider,
                    skipped,
                    revision,
                    list,
                    paces,
                    chosen_by,
                    author_family,
                    session: Some(if lane { "new" } else { "fresh" }.to_string()),
                    why: Some(why.to_string()),
                },
            )?;
        }
        Ok(())
    }

    /// Record that `spec`'s job, `handle`, was given a prompt in the lane's
    /// session: a new one when `new`.
    pub(super) fn lane_prompted(
        &self,
        spec: &JobSpec,
        key: &str,
        handle: &JobHandle,
        new: bool,
    ) -> Result<(), Halt> {
        let worktree = spec.worktree.to_string_lossy();
        let model = self
            .store
            .jobs(spec.ticket)?
            .into_iter()
            .find(|job| job.key == key)
            .and_then(|job| job.model);
        let place = crate::store::LanePlace {
            model: model.as_deref(),
            host: &self.host,
            worktree: &worktree,
        };
        self.store
            .lane_session_prompted(spec.ticket, &handle.0, &place, spec.revision, new)?;
        Ok(())
    }

    /// Record that the turn of `job`, a job given a prompt in `spec`'s
    /// lane session, ended: its time and the session's transcript size, what
    /// the session-age rule reads at the next pick. A job that is not the
    /// session's newest records nothing.
    pub(super) fn lane_turn_ended(
        &self,
        spec: &JobSpec,
        job: JobId,
        result: &crate::ports::job_runner::JobResult,
    ) -> Result<(), StoreError> {
        let Some(session) = self.store.lane_session(spec.ticket)? else {
            return Ok(());
        };
        let handle = self.store.job_placed(job)?.and_then(|(job, ..)| job.handle);
        if session.job.is_none() || session.job != handle {
            return Ok(());
        }
        let run = crate::session_age::TranscriptSize::of_run(
            result.usage.last_context,
            crate::session_age::transcript_bytes(&result.log),
        );
        // A new session's row was cleared when it was prompted, so its own
        // run's size is all there is.
        self.store
            .session_turn_ended(session.id, self.store.now(), run, true)
    }

    /// In the transaction that starts `job`: record from when a decision
    /// that comes into force is sent to it running (`docs/design/harness.md`
    /// section 2), and put the notes to the lane no job has read under
    /// `## Notes` at the head of an author-side job's brief, once. A decision
    /// whose Amendments line its brief lacks came into force after the brief
    /// was built, and is sent with those after it.
    pub(super) fn mark_briefed(
        &self,
        job: &crate::store::Job,
        started: &mut JobSpec,
    ) -> Result<(), StoreError> {
        if !crate::store::takes_decisions(started.kind) {
            return Ok(());
        }
        let now = self.store.now();
        let briefed = amendment_items(self.store, started.ticket)?
            .iter()
            .filter(|item| !started.brief.contains(&item.line))
            .map(|item| item.in_force_at)
            .min()
            .map_or(now, |at| at.min(now));
        self.store.set_job_briefed(job.id, briefed)?;
        if crate::store::author_side(started.kind) {
            let notes = self.store.lane_notes_waiting(started.ticket)?;
            if !notes.is_empty() {
                started.brief = format!("{}{}", notes_section(&notes), started.brief);
            }
        }
        Ok(())
    }

    /// Let go of any `host:<name>:harness` wait `ticket` holds (D-164-1).
    /// A pick that finds no entry its host can run now parks the ticket
    /// (`docs/design/models.md`, M6) instead of waiting, so no pass holds
    /// one; a wait opened before that rule ends with the ticket's next pass.
    pub(super) fn track_harness(&self, ticket: &Ticket) -> Result<(), StoreError> {
        for held in self.store.conditions_held(ticket.id)? {
            if crate::store::harness_host(&held).is_some() {
                self.store.condition_release(&held, ticket.id)?;
            }
        }
        Ok(())
    }

    /// The `{{docs}}` section of a `kind` job on `ticket`: the files the
    /// repo's `docs` config names it (move.md section 9), less those not at
    /// the base head, which are logged, then the `rule`. Empty when the
    /// config names nothing.
    pub(super) fn docs(&self, ticket: TicketId, kind: JobKind) -> Result<String, Halt> {
        let docs = &self.settings().docs();
        // The questions job checks its estimate against this repo's limit,
        // which it cannot read from the repo.
        let limit = match kind == JobKind::Questions {
            true => {
                let generated = self.settings().generated();
                let mut text = format!(
                    "\nThis repo's `split_lines` is {}.\n",
                    self.store.split_lines(&self.store.ticket(ticket)?.repo)?
                );
                if !generated.is_empty() {
                    text.push_str("Its generated paths, which the size does not count:\n");
                    for entry in &generated {
                        text.push_str(&format!("- `{}`\n", entry.paths.as_str()));
                    }
                }
                text
            }
            false => String::new(),
        };
        let Some(worktree) = self.recorded_facts(ticket)?.worktree else {
            return Ok(limit.trim_start().to_string());
        };
        let changed = match Docs::reads_diff(kind) && !docs.by_path.is_empty() {
            true => self.git.changed_paths(&worktree)?,
            false => Vec::new(),
        };
        let labels = self.store.ticket(ticket)?.labels;
        let named = docs.named(kind, &labels, &changed);
        let found = self.git.on_main(&worktree, &named)?;
        for missing in named.iter().filter(|file| !found.contains(file)) {
            eprintln!("yardd: {ticket}: the doc {missing} is not at the base head; left out");
        }
        let mut section = String::new();
        if !found.is_empty() {
            section.push_str("## Repo docs\n\nRead these files of the repo before you start:\n\n");
            for file in &found {
                section.push_str(&format!("- `{file}`\n"));
            }
        }
        if let Some(rule) = &docs.rule {
            section.push_str(&format!("\n{rule}\n"));
        }
        section.push_str(&limit);
        Ok(section.trim_start().to_string())
    }

    /// `spec` with its brief built from `ticket`'s text, when `ticket` is at
    /// a later revision than the one the brief began with: what the brief
    /// added after the ticket's text (amendments, a diagnosis, a CI failure)
    /// is kept.
    pub(super) fn rebrief(&self, spec: &JobSpec, ticket: &Ticket) -> Result<JobSpec, StoreError> {
        let mut started = spec.clone();
        if ticket.revision == spec.revision {
            return Ok(started);
        }
        let old = self
            .store
            .ticket_text_at(ticket.id, spec.revision)?
            .map(|(title, body)| ticket_text(&title, &body));
        let rest = old
            .as_deref()
            .and_then(|old| spec.brief.strip_prefix(old))
            .ok_or_else(|| StoreError::Refused {
                ticket: ticket.id,
                reason: format!(
                    "the {} job's brief does not begin with the text of revision {}",
                    spec.kind, spec.revision
                ),
            })?;
        started.brief = format!("{}{rest}", ticket_text(&ticket.title, &ticket.body));
        started.revision = ticket.revision;
        Ok(started)
    }

    /// The author's claims a review or verify of `ticket` is sent: the
    /// newest author handoff's four fields, and a bug's diagnosis
    /// (`docs/design/pipeline.md`, section 3).
    pub(super) fn author_claims(&self, ticket: &Ticket) -> Result<String, StoreError> {
        let author = self.store.newest_author_handoff(ticket.id)?;
        let diagnosis = match ticket.kind {
            TicketKind::Bug => self.store.newest_handoff_of(ticket.id, "diagnose")?,
            _ => None,
        };
        Ok(crate::store::reviewer_claims(
            author.as_ref(),
            diagnosis.as_ref(),
            &|handoff| self.store.configured_reviewer_fields(handoff),
        ))
    }

    /// Record the tools version `job` runs with, unless it is recorded or
    /// the job is unpinned. A job found again after `yardd` stopped between
    /// its start and this record has its version read from its host.
    pub(super) fn record_tools(&self, job: JobId, handle: &JobHandle) -> Result<(), StoreError> {
        if self.store.job_tools(job)?.is_some() {
            return Ok(());
        }
        if let Some(tools) = self.jobs.tools(handle) {
            self.store
                .set_job_tools(job, &tools.version, &tools.unpinned)?;
        }
        Ok(())
    }

    /// Whether `spec`'s job ends through `yard job end`: an author's job
    /// (build, fix, diagnose, questions, and the check and merge repairs
    /// that run as a build or fix), or a review or verify, on a runner whose
    /// jobs can run the tool.
    pub(super) fn ends_through_tool(&self, spec: &JobSpec) -> bool {
        ends_by_form(spec.kind) && self.jobs.ends_through_tool(spec.kind)
    }

    /// Stop before `step` when it starts a job whose result this runner
    /// cannot give: nothing is started or recorded, so `yardd` goes on from
    /// this step (D-474-1). Asked before any side effect of the step.
    pub(super) fn needs_yardd(&self, step: Step, ticket: &Ticket) -> Result<(), ConductorError> {
        let kind = match step {
            Step::Diagnose => JobKind::Diagnose,
            Step::Review => JobKind::Review,
            Step::Verify => JobKind::Verify,
            Step::Plan => JobKind::Plan,
            Step::PlanVerify => JobKind::PlanVerify,
            _ => return Ok(()),
        };
        match self.jobs.reads_result(kind) {
            true => Ok(()),
            false => Err(ConductorError::NeedsYardd {
                ticket: ticket.id,
                step,
            }),
        }
    }

    /// The step whose model list the job's node names with `models`.
    pub(super) fn node_models(&self, spec: &JobSpec, step: Step) -> Result<Option<JobKind>, Halt> {
        let Some(author) = author_node(spec) else {
            return Ok(None);
        };
        let ticket = self.store.ticket(spec.ticket)?;
        let facts = self.recorded_facts(spec.ticket)?;
        Ok(model_pin::node_list(
            self.shape(&ticket),
            &facts,
            author,
            step,
        ))
    }

    /// The ticket's worktree as its record gives it. Kept out of line: the
    /// fold's frame would otherwise swell `run_job`'s.
    #[inline(never)]
    pub(super) fn worktree_of(&self, ticket: TicketId) -> Result<Option<Worktree>, ConductorError> {
        Ok(self.recorded_facts(ticket)?.worktree)
    }
}
