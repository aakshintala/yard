//! Running the step a position names.

use super::*;

impl Conductor<'_> {
    pub(super) fn step(
        &self,
        step: Step,
        ticket: &Ticket,
        run: RunId,
        facts: &Facts,
        pr: Option<&PrRead>,
    ) -> Result<(), Halt> {
        // An approved unpark records `push.done` itself, so the push step
        // that drops the kept head never runs: the next step drops it.
        if step != Step::Push
            && let (Some(pushed), Some(worktree)) = (&facts.pushed, &facts.worktree)
        {
            self.drop_parked(ticket, worktree, pushed)?;
        }
        // The families that wrote the change: a review or verify may not run
        // on one of them.
        let authors = self.store.author_families(ticket.id)?;
        // Each job reads the tier when it launches: a role may have changed it
        // since this pass started, and a step may launch more than one job.
        let at = StepRun {
            step,
            ticket,
            run,
            facts,
            pr,
            authors: &authors,
        };
        let job_on = |kind, worktree: &Worktree, brief, findings, on: Option<&CommitSha>| {
            self.step_job(at, kind, worktree, brief, findings, on)
        };
        let job = |kind, worktree: &Worktree, brief, findings| {
            job_on(kind, worktree, brief, findings, None)
        };
        // Only the jobs that write to the branch are told of the work on it:
        // build, diagnose and fix, the repairs of a failed check and of a
        // conflicting merge of main included, which run as a build or fix job.
        // They are also the jobs that run the tests, and are told main's
        // known failing tests (order.md section 4).
        let writes = match step {
            Step::Diagnose | Step::Build | Step::Fix => true,
            Step::Check => facts.check_failed.is_some(),
            Step::MergeMain => facts.merge_repair.is_some(),
            _ => false,
        };
        let existing = match writes {
            true => self.existing_work(ticket)?,
            false => None,
        };
        let mut brief = self.brief(ticket, existing.as_deref())?;
        if writes {
            brief.push_str(&known_failures_note(&self.known_failures(ticket)?));
        }
        // A placement at this job's node: the job answers its decision.
        let shape = self.shape(ticket);
        if let Some(decision) = shape.pipeline.placed_job_decision(shape, facts, step)
            && let Some(node) = &facts.placed
        {
            brief = answered_placement(self.store, ticket.id, node, decision, brief)?;
        }
        // A head that replaced the one a second-review alert was posted for
        // settles that alert at once, whatever step the ticket is on
        // (t-1158).
        if let Some(head) = &facts.head {
            self.store.resolve_second_reviews(
                ticket.id,
                Some(&head.0),
                &format!("A new head, {head}, replaced this one"),
            )?;
        }
        let event = match step {
            Step::Claim => {
                // The host goes in the record before anything touches its
                // disk, so a pass that dies here runs again on this host
                // and finds the worktree it made.
                let host = &self.host;
                let events = self.store.events(ticket.id)?;
                match placed(&events) {
                    Some(placed) if placed != host => {
                        return Err(Halt::Error(ConductorError::PlacedElsewhere {
                            ticket: ticket.id,
                            placed: placed.to_string(),
                            host: host.clone(),
                        }));
                    }
                    Some(_) => {}
                    None => {
                        let payload = serde_json::json!({ "host": host });
                        self.store
                            .append_held(self.held(ticket.id), PLACED, &payload)?;
                    }
                }
                let worktree = match &ticket.branch {
                    None => self.git.worktree(&ticket.repo, ticket.id)?,
                    Some(branch) => match self.git.worktree_on(&ticket.repo, ticket.id, branch)? {
                        Some(worktree) => worktree,
                        None => return Err(branch_missing(step, branch)),
                    },
                };
                if let MergeMain::Conflict { paths, .. } = self.git.merge_main(&worktree)? {
                    self.git.abort_merge(&worktree)?;
                    return Err(Halt::Park(ParkReport {
                        step,
                        reason: ParkReason::MergeConflict,
                        seen: format!("merging main conflicts in {}", paths.join(", ")),
                        logs: Vec::new(),
                    }));
                }
                Event::Claimed {
                    holder: self.holder.clone(),
                    worktree,
                }
            }
            Step::Questions => {
                let worktree = need(&facts.worktree, "a worktree")?;
                let (job, result) = job(JobKind::Questions, worktree, brief, Vec::new())?;
                let JobOutput::Questions {
                    questions,
                    description,
                    warning,
                    estimate,
                    split,
                } = result.output
                else {
                    return Err(unusable(step, JobKind::Questions, result));
                };
                let note = missing_parts_note(ticket, description, self.settings().title_max());
                let asked = Event::QuestionsAsked {
                    job,
                    questions,
                    description,
                    warning,
                    node: self.job_node(ticket, facts, step, Brief::Questions),
                };
                // A split files its slices and closes the ticket, all in
                // one write: the close request moves the position to the
                // close (pipeline.md, "Splitting a big ticket").
                if !split.is_empty() {
                    let rows = vec![asked.to_record().map_err(StoreError::Json)?];
                    self.store.file_split(
                        self.held(ticket.id),
                        &rows,
                        &split,
                        estimate.unwrap_or_default(),
                        |slices| {
                            let named: Vec<String> =
                                slices.iter().map(ToString::to_string).collect();
                            let close = Event::CloseRequested {
                                reason: format!("split into {}", named.join(", ")),
                                by: crate::store::YARDD.to_string(),
                            };
                            close.to_record().into_iter().collect()
                        },
                    )?;
                    return Ok(());
                }
                // Questions park the ticket. `questions.done` and the park go
                // in together, so an answer cannot land between them and be
                // parked over. A missing part of the body parks nothing: the
                // filer's note goes in with them.
                let mut events = self.events(ticket.id)?;
                events.push(asked.clone());
                let mut rows = vec![asked.to_record().map_err(StoreError::Json)?];
                let parked = match self.placed_park(ticket, &events) {
                    Some(mut report) => {
                        rows.push(self.parked_row(&mut report)?);
                        Some(report)
                    }
                    None => None,
                };
                self.store
                    .append_held_noting(self.held(ticket.id), &rows, note.as_deref())?;
                return match parked {
                    Some(report) => Err(Halt::Parked(report)),
                    None => Ok(()),
                };
            }
            Step::Diagnose => return self.diagnose_step(at, brief),
            Step::Plan => return self.plan_step(at, brief),
            Step::PlanVerify => return self.plan_verify_step(at, brief),
            Step::Build => return self.build_step(at, brief),
            Step::Check => return self.check_step(at, brief),
            Step::Command => return self.command(ticket, run, facts, brief),
            // The position parks at a `park` node before any pass runs it.
            Step::Park => {
                return Err(Halt::Error(ConductorError::Missing("a park node's reason")));
            }
            Step::Push => {
                let worktree = need(&facts.worktree, "a worktree")?;
                let head = need(&facts.head, "a commit")?;
                let read = self.git.workflow_files(worktree)?;
                let remote = read.remote.as_ref();
                if self.unrecorded_rebuild(
                    ticket.id,
                    worktree,
                    head,
                    facts.pushed.as_ref(),
                    remote,
                )? {
                    return Ok(());
                }
                if self.worktree_moved(ticket.id, worktree, head)? {
                    return Ok(());
                }
                // A branch whose diff against main is empty has nothing to
                // merge: another PR landed its change. CI would find no file
                // to test, and every run would fail the same way, so the
                // ticket closes before any push or CI wait (pipeline.md,
                // "Already on main"). Every head, a merge of main's too,
                // passes here before it is pushed.
                if self.close_if_on_main(ticket.id, worktree)? {
                    return Ok(());
                }
                // No lane or conductor token may push a workflow edit: the
                // push is held for a role with the `workflows` grant, and a
                // `permissions:` change asks the owner too.
                let edits = super::super::workflow_edits(&read.files);
                if !edits.paths.is_empty() {
                    let branch = pr_branch(ticket, worktree);
                    let question = self.store.hold_push(
                        self.held(ticket.id),
                        head,
                        &branch,
                        remote,
                        &edits,
                    )?;
                    return Err(self.park_held(
                        step,
                        ticket,
                        head,
                        &edits,
                        HeldFor::Edit(question),
                        &branch,
                    ));
                }
                // A first push of a branch behind main on a workflow it
                // never touched merges main first (`merge_behind`).
                if remote.is_none()
                    && !read.behind.is_empty()
                    && self.merge_behind(step, ticket, worktree, head, &read.behind)?
                {
                    return Ok(());
                }
                // An open PR's body is written again at every push: the
                // latest fix's blocks and the role decisions recorded since
                // it was last set. It is set before the push: a body that
                // fails to set then leaves nothing pushed, so the PR read
                // does not find a head the record lacks. Idempotent, so a
                // pass that dies before the event sets it again.
                // A remote head the head does not hold is rebuilt on by the
                // push only when it is this ticket's own last push, or merged
                // with the head when the two have the same first parent;
                // anyone else's parks (parks.md, "A rewritten pushed head").
                if let Some(remote) = remote
                    && facts.pushed.as_ref() != Some(remote)
                    && !self.git.is_ancestor(worktree, remote, head)?
                    && !self.siblings(worktree, remote, head)
                {
                    return Err(Halt::Park(ParkReport {
                        step,
                        reason: ParkReason::HeadMoved,
                        seen: format!(
                            "the remote branch is at {}, which this ticket did not push last \
                             and the head {} does not hold: someone pushed to the branch",
                            remote.0, head.0
                        ),
                        logs: Vec::new(),
                    }));
                }
                self.set_pr_body(ticket, facts)?;
                // The branch was on the remote when the worktree was made. The
                // push itself refuses to make it again if it was deleted since.
                let pushed = self.git.push(worktree, facts.pushed.as_ref());
                // A branch that put a workflow back to the base branch's
                // content passes the blob compare and may still be refused
                // for want of `workflows`: it parks all the same, with no
                // question, since the content is the base branch's.
                if let Err(PortError::Failed { message, .. }) = &pushed
                    && let Some(paths) = super::super::refused_for_workflows(message)
                {
                    return Err(self.hold_refused(step, ticket, worktree, head, &read, paths));
                }
                let commit = match (pushed, &ticket.branch) {
                    (Err(PortError::BranchMissing { .. }), Some(branch)) => {
                        return Err(branch_missing(step, branch));
                    }
                    (pushed, _) => pushed?,
                };
                // The push holds no workflow change, so none of
                // `permissions:`: a question a held push asked the owner is
                // closed as withdrawn (parks.md section 3b).
                self.store.withdraw_permissions(ticket.id)?;
                // A head that rewrote the pushed one went as a rebuilt commit
                // with its tree. It is recorded first, then the branch moves
                // to it: a stop between leaves a state the next pass finishes
                // (`unrecorded_rebuild`).
                if &commit != head
                    && let Some(remote) = remote
                {
                    let rebuilt = Event::PushRebuilt {
                        replaced: head.clone(),
                        remote: remote.clone(),
                        commit: commit.clone(),
                    };
                    self.append(ticket.id, &rebuilt)?;
                    self.git.move_branch(worktree, head, &commit)?;
                }
                // The branch is at the head a held push kept, if any.
                self.drop_parked(ticket, worktree, &commit)?;
                Event::Pushed { commit }
            }
            Step::OpenPr => {
                // A branch over twice `split_lines` parks `too_big` for the
                // repo's role, unless its taker ruled it whole at this park
                // (pipeline.md, "Splitting a big ticket").
                if let Some(park) = self.too_big(step, ticket, facts)? {
                    return Err(park);
                }
                let github = self.github.for_ticket(ticket.id);
                // The ticket as it is now: the pass's copy may be an edit
                // behind.
                let current = self.store.ticket(ticket.id)?;
                let pr = github.open_pr(&OpenPr {
                    repo: ticket.repo.clone(),
                    branch: pr_branch(ticket, need(&facts.worktree, "a worktree")?),
                    head: need(&facts.pushed, "a pushed commit")?.clone(),
                    title: self.pr_title(&current, step)?,
                    body: self.pr_body(&current, None)?,
                    draft: self.settings().pull_requests().draft,
                    labels: self.settings().pull_requests().labels.clone(),
                })?;
                // `open_pr` sets the body on a PR already open for the branch,
                // opened before `pr.opened` was recorded or by hand. A role
                // decision recorded while it ran is not in that body, so the
                // body is built again and set. Idempotent.
                // An edit made while it ran is in neither the title nor the
                // body.
                let edited = self.store.ticket(ticket.id)?;
                if edited.revision != current.revision {
                    github.set_pr_title(&ticket.repo, pr, &self.pr_title(&edited, step)?)?;
                }
                if self.has_role_decisions(ticket.id)? || edited.revision != current.revision {
                    let body = self.pr_body(ticket, None)?;
                    github.set_pr_body(&ticket.repo, pr, &body)?;
                }
                // Reviews before the first push had no PR for their notes.
                self.post_earlier_notes(ticket, pr)?;
                Event::PrOpened { pr }
            }
            // The position is "run wait-CI" only once the PR read shows every
            // check green on the pushed commit, so all that is left is to say so.
            Step::WaitCi => {
                // A merge of main that a pass made and died before recording
                // is not in the commit CI ran on: it is recorded first, and
                // the check, push and CI wait run on it.
                let worktree = need(&facts.worktree, "a worktree")?;
                if self.unrecorded_head(ticket.id, worktree, need(&facts.head, "a commit")?)? {
                    return Ok(());
                }
                let commit = need(&facts.pushed, "a pushed commit")?.clone();
                // A pass that died after GitHub accepted a rerun and before
                // `wait_ci.rerun` left green checks and no rerun in the
                // record. `GitHub::past_reruns` only reads: any run already past
                // its first attempt is the rerun of a pass that died, so it
                // is recorded now and the pass after it takes the
                // passed-on-rerun path. A failed run nobody reran is not one.
                if facts.rerun.as_ref() != Some(&commit) {
                    let github = self.github.for_ticket(ticket.id);
                    let Reruns { runs, tests } = github.past_reruns(&ticket.repo, &commit)?;
                    if !runs.is_empty() {
                        let event = Event::RerunRequested {
                            commit,
                            tests,
                            checks: Vec::new(),
                            runs,
                        };
                        self.append(ticket.id, &event)?;
                        return Ok(());
                    }
                }
                // The repo's `flake = fail`: CI green only after its rerun
                // is a failed CI, which parks as a failure after a rerun
                // does. Its tests are still sighted, once per commit.
                if facts.rerun.as_ref() == Some(&commit)
                    && self.settings().flake() == FlakePolicy::Fail
                {
                    return self.rerun_pass_parks(ticket, facts, commit);
                }
                if facts.rerun.as_ref() == Some(&commit) && !facts.rerun_tests.is_empty() {
                    let passed = Event::CiPassed {
                        commit: commit.clone(),
                    };
                    let tests = &facts.rerun_tests;
                    self.flakes_seen(ticket, &commit, tests, Seen::Ci, Some(passed))?;
                    return Ok(());
                }
                Event::CiPassed { commit }
            }
            // CI builds the merge with main. When main moved, a rerun cannot
            // help: merge main and let the check, push and CI wait run on the
            // merged head, with its own check repair. Only a branch that has
            // main's head already asks for a rerun.
            Step::RerunCi => return self.rerun_ci_step(at),
            // The check, push and CI wait then run on the new head as after
            // a fix; a clean merge of main asks for no new review or verify,
            // so a ticket at the merge step goes back to it. A conflict is
            // left in progress and sent to a fix job, every time. Neither is
            // counted: a failed repair parks, and `no_progress` and the
            // spend brake stop a loop.
            Step::MergeMain => return self.merge_main_step(at, brief),
            Step::Review => return self.review_step(at, brief),
            Step::Fix => return self.fix_step(at, brief),
            Step::Verify => return self.verify_step(at, brief),
            Step::Merge => {
                // A merge hold wins over every other rule at merge, the
                // `fixes_main` pass through a red main included (move.md,
                // section 3): the ticket keeps its place and waits.
                self.check_merge_hold(ticket.id)?;
                // A head that touches the second review's paths waits for
                // that review or the role's approval; its first sight is
                // recorded, and the walk then runs the review.
                if self.check_second_review(ticket.id, facts)? {
                    return Ok(());
                }
                // A host check the head's diff calls for has passed on its
                // host before the merge (repos.md section 2, t-917).
                self.host_checks(ticket, run, facts, Step::Merge)?;
                let pr = *need(&facts.pr, "a pull request")?;
                let head = need(&facts.pushed, "a pushed commit")?;
                let github = self.github.for_ticket(ticket.id);
                // A draft PR reaches merge once its last review round ends
                // with no open finding, its head green on `draft_checks`.
                // Yard marks it ready with its own credentials; the next pass
                // expects `required_checks`, so the merge waits on them
                // (move.md, "Draft pull requests").
                if self.settings().pull_requests().draft && !facts.marked_ready {
                    return self.mark_ready(ticket.id, &ticket.repo, pr, facts);
                }
                // One merge at a time per repo that sets `merge_check`: the
                // check and the merge call run under the repo's merge lock,
                // so no other yard merge lands between them (t-473). A
                // ticket that finds it held waits, and its next pass reads
                // main and checks again.
                let lock = match &self.settings().merge_check() {
                    Some(_) => Some(self.merge_lock(ticket)?),
                    None => None,
                };
                // The PR's title and body are written, and the commit read,
                // before the base is read for the check: the two writes can
                // wait on GitHub, and the base must not move after the read
                // that the check and the merge are guarded by. Read before
                // the merge record is begun, so a failed read leaves no
                // record open.
                let squash = self.squash(ticket, pr, facts, step)?;
                let mut checked_base = None;
                if let Some(command) = &self.settings().merge_check() {
                    // The merge call guards the PR head only, not the base the
                    // check read. The base is read before the check and again
                    // right before the merge call (below); a move in between
                    // is a wait, and the next pass checks the merge with the
                    // new base. The sliver after the second read is GitHub's.
                    let before = github.base_head(&ticket.repo)?;
                    if !self.merge_check(ticket, run, facts, head, command, step)? {
                        return Ok(());
                    }
                    checked_base = Some(before);
                }
                let gate = ReviewGate::of(self.store);
                {
                    let Some(_act) = self.gated(&gate, Act::Post, ticket.id, facts)? else {
                        return Err(Halt::Wait(Step::Merge, Wait::Fenced));
                    };
                    if self.asked_again(ticket.id, head, facts, false)? {
                        return Ok(());
                    }
                    self.store.record_review_post(
                        ticket.id,
                        &ticket.repo,
                        head,
                        facts.review_epoch,
                    )?;
                    github.post_status(&ticket.repo, head, ReviewStatus::Approved)?;
                }
                // A 405 clears on its own often enough (a check still due, main
                // merged at the same moment, a branch behind under a strict
                // ruleset) that it is a wait, not a pass error (#172).
                if let Some(before) = checked_base {
                    let after = github.base_head(&ticket.repo)?;
                    if before != after {
                        let message = "the base branch moved after the merge check; \
                                       the merge is checked again against it"
                            .to_string();
                        let event = Event::MergeRefused {
                            commit: head.clone(),
                            message: message.clone(),
                            count: facts.merge_refusals + 1,
                        };
                        self.append(ticket.id, &event)?;
                        return Err(Halt::Wait(Step::Merge, Wait::MergeRefused(message)));
                    }
                }
                let Some(_act) = self.gated(&gate, Act::Merge, ticket.id, facts)? else {
                    return Err(Halt::Wait(Step::Merge, Wait::Fenced));
                };
                // The status on the head must be the one posted under this
                // counter; one posted under a lower one, or with none recorded,
                // is not merged on.
                if self.asked_again(ticket.id, head, facts, true)? {
                    return Ok(());
                }
                // A lock whose lease ran out may be another's by now: this
                // pass does not merge, and takes its turn again.
                if let Some(lock) = &lock
                    && !lock.renew()?
                {
                    let lease = self.settings().merge_lock_lease();
                    // Nobody else took it: the wait names this ticket, and
                    // the next pass takes it again.
                    let holder = self.store.merge_lock_holder(&ticket.repo)?;
                    return Err(merge_lock_wait(
                        &ticket.repo,
                        holder.unwrap_or(ticket.id),
                        lease,
                    ));
                }
                // The merge check can run for minutes: a hold set while it
                // ran is read again here. The read and a record that the call
                // is under way are one transaction, and a hold set after it
                // is refused until the call ends (however long it takes), so
                // no hold that was set is passed by the merge.
                self.begin_merge(ticket, facts)?;
                // Stopping a host check may take time; a blocker added while
                // it stopped must be seen before sending the merge.
                self.check_merge_hold(ticket.id)?;
                // The keeper marks the lock lost when it cannot keep it, and
                // the call, which can sleep and retry, does not send then,
                // nor with no more than a request's timeout left on the lease:
                // the lock is dropped while it is still this ticket's, and
                // the pass takes its turn again (D-473-3).
                let merged = match &lock {
                    Some(lock) => {
                        github.merge_unless_lost(&ticket.repo, pr, head, &squash, &lock.watch())
                    }
                    None => github.merge(&ticket.repo, pr, head, &squash),
                };
                if let Err(error) = self.store.end_merge(ticket.id) {
                    // The record is cleared by the ticket's next claim.
                    eprintln!("yardd: ending {}'s merge record: {error}", ticket.id);
                }
                let commit = self.merge_result(ticket, pr, head, facts, lock.as_ref(), merged)?;
                // Recorded before the lock goes (t-565).
                self.append(ticket.id, &Event::Merged { pr, commit })?;
                drop(lock);
                return Ok(());
            }
            Step::AfterMerge => return self.after_merge(ticket, facts),
        };
        Ok(self.append(ticket.id, &event)?)
    }

    /// [`Self::close_if_on_main`] for a ticket whose `position` is a wait on
    /// CI, unless it was just moved to this host and its worktree is not yet
    /// made here. Its own frame, so the loop that calls it stays small.
    #[inline(never)]
    pub(super) fn closed_on_main_while_waiting(
        &self,
        ticket: TicketId,
        position: &Position,
        facts: &Facts,
    ) -> Result<bool, ConductorError> {
        let (
            Position::Wait {
                step: Step::WaitCi, ..
            },
            Some(worktree),
        ) = (position, &facts.worktree)
        else {
            return Ok(false);
        };
        // A ticket just moved here has its worktree made by the step first:
        // the recorded path is the old host's, and git refuses it (t-1192).
        if crate::dispatcher::unrooted_move(&self.store.events(ticket)?).is_some() {
            return Ok(false);
        }
        match self.close_if_on_main(ticket, worktree) {
            Ok(closed) => Ok(closed),
            Err(Halt::Error(error)) => Err(error),
            Err(_) => Ok(false),
        }
    }

    /// Request the ticket's close `already_on_main` when the branch's diff
    /// against main is empty, and say whether it did. Its own frame, so the
    /// close event is not on [`Self::step`]'s stack.
    #[inline(never)]
    pub(super) fn close_if_on_main(
        &self,
        ticket: TicketId,
        worktree: &Worktree,
    ) -> Result<bool, Halt> {
        let Some(on_main) = self.git.already_on_main(worktree)? else {
            return Ok(false);
        };
        let close = Event::CloseRequested {
            reason: already_on_main_reason(on_main.commit.as_ref()),
            by: crate::store::YARDD.to_string(),
        };
        self.append(ticket, &close)?;
        Ok(true)
    }

    /// The park `events` place the ticket at, if any. Its own frame, so the
    /// folded `Facts` is not on [`Self::step`]'s stack.
    #[inline(never)]
    fn placed_park(&self, ticket: &Ticket, events: &[Event]) -> Option<ParkReport> {
        match place(self.shape(ticket), &Facts::fold(events), None).position {
            Position::Park(report) => Some(report),
            _ => None,
        }
    }

    /// Launch a job of `kind` for [`Self::step`] and wait for it: each job
    /// reads the tier when it launches, since a role may have changed it
    /// since this pass started and a step may launch more than one job.
    /// The name of the `job` node of brief `brief` a result of `step`
    /// is of: the one the walk stops at, else the pipeline's first of that
    /// brief (a fix or a repair the merge guard or a failed check sent).
    pub(super) fn job_node(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        step: Step,
        brief: Brief,
    ) -> Option<String> {
        let shape = self.shape(ticket);
        let pipeline = shape.pipeline;
        pipeline
            .job_due(shape, facts, step)
            .filter(|node| node.kind == NodeType::Job(brief))
            .or_else(|| {
                pipeline
                    .nodes
                    .iter()
                    .find(|node| node.kind == NodeType::Job(brief))
            })
            .map(|node| node.name.clone())
    }

    pub(super) fn step_job(
        &self,
        at: StepRun<'_>,
        kind: JobKind,
        worktree: &Worktree,
        brief: String,
        findings: Vec<Finding>,
        on: Option<&CommitSha>,
    ) -> Result<(JobId, JobResult), Halt> {
        let spec = self.step_spec(at, kind, worktree, brief, findings)?;
        self.job(at.step, at.run, &spec, on)
    }

    /// The spec of the `kind` job [`Self::step_job`] runs.
    pub(super) fn step_spec(
        &self,
        at: StepRun<'_>,
        kind: JobKind,
        worktree: &Worktree,
        brief: String,
        findings: Vec<Finding>,
    ) -> Result<JobSpec, Halt> {
        let StepRun {
            step,
            ticket,
            facts,
            authors,
            ..
        } = at;
        Ok(JobSpec {
            edit: false,
            models: None,
            command: None,
            quota: Default::default(),
            not_harness: Vec::new(),
            head: None,
            builds: None,
            token: None,
            ticket: ticket.id,
            ticket_kind: ticket.kind,
            kind,
            worktree: worktree.path.clone(),
            brief,
            revision: ticket.revision,
            findings,
            authors: authors.to_vec(),
            builder: None,
            // A diagnosis a role ran again walks the `deep` list
            // (review-rounds.md, section 2b; D-155-1); one after a
            // capture or a reopen walks the ordinary one (move.md, 4a).
            tier: match (kind, facts.diagnose_deep) {
                (JobKind::Diagnose, true) => Tier::Deep,
                _ => self.tier(ticket.id, step)?,
            },
            repair: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            lane: Default::default(),
            token_limit: None,
            slot: None,
            build_only: false,
            failed_first: Vec::new(),
        })
    }

    /// The `too_big` park of a branch over twice `split_lines`, with its size
    /// and biggest paths; `None` when it is within that or ruled whole.
    fn too_big(&self, step: Step, ticket: &Ticket, facts: &Facts) -> Result<Option<Halt>, Halt> {
        if self.store.is_whole(ticket.id)? {
            return Ok(None);
        }
        let worktree = need(&facts.worktree, "a worktree")?;
        let size = crate::conductor::split::size(
            &self.git.branch_lines(worktree)?,
            &self.git.moved_lines(worktree)?,
            &self.settings().generated(),
        );
        let limit = self.settings().split_lines().saturating_mul(2);
        if size.lines <= limit {
            return Ok(None);
        }
        Ok(Some(Halt::Park(ParkReport {
            step,
            reason: ParkReason::TooBig,
            seen: format!(
                "the branch changes {} lines, over {limit} (twice split_lines), \
                 counting {} moved lines once\npaths: {}",
                size.lines,
                size.moved,
                size.named_paths(10)
            ),
            logs: Vec::new(),
        })))
    }

    /// A first push of a branch behind main on a workflow it never touched:
    /// GitHub refuses to create the branch without `workflows`, so main is
    /// merged first, and the next pass pushes the merge. A clean merge
    /// keeps the reviews (conductor-holes.md section 1); a conflict is
    /// dropped and parks as a held push, saying the branch does not edit
    /// `behind` (pipeline.md, "What stays the engine's", DECISION-t-1170-1).
    /// Whether the pass ends here; `false` when main is in the branch
    /// already, and the push goes on. Its own frame, so the merge is not on
    /// [`Self::step`]'s stack.
    #[inline(never)]
    fn merge_behind(
        &self,
        step: Step,
        ticket: &Ticket,
        worktree: &Worktree,
        head: &CommitSha,
        behind: &[String],
    ) -> Result<bool, Halt> {
        self.settle_overlap(ticket.id)?;
        match self.git.merge_main(worktree)? {
            MergeMain::Merged(commit) => {
                self.append_new_merge(ticket.id, worktree, head, &commit, |commit| {
                    Event::MainMerged { commit }
                })?;
                Ok(true)
            }
            MergeMain::Conflict { .. } => {
                self.git.abort_merge(worktree)?;
                let edits = super::super::WorkflowEdits {
                    paths: behind.to_vec(),
                    ..Default::default()
                };
                let branch = pr_branch(ticket, worktree);
                self.store
                    .hold_push(self.held(ticket.id), head, &branch, None, &edits)?;
                Err(self.park_held(step, ticket, head, &edits, HeldFor::Behind, &branch))
            }
            MergeMain::UpToDate => Ok(false),
        }
    }

    /// Hold a push GitHub refused for want of `workflows` on `paths`, and
    /// park it with no question. On a first push GitHub compares with
    /// main's tip, and the blob compare found no edit of the branch's own:
    /// the branch is behind main on the file, after a merge of main too,
    /// and the park says so (t-1170). Its own frame, so the held edits are
    /// not on [`Self::step`]'s stack.
    #[inline(never)]
    fn hold_refused(
        &self,
        step: Step,
        ticket: &Ticket,
        worktree: &Worktree,
        head: &CommitSha,
        read: &crate::ports::git::WorkflowFiles,
        paths: Vec<String>,
    ) -> Halt {
        let remote = read.remote.as_ref();
        let behind_now = !read.behind.is_empty();
        let edits = super::super::WorkflowEdits {
            paths,
            ..Default::default()
        };
        let branch = pr_branch(ticket, worktree);
        if let Err(error) =
            self.store
                .hold_push(self.held(ticket.id), head, &branch, remote, &edits)
        {
            return error.into();
        }
        // Behind only when the refusal follows the behind-main case: the
        // branch was read behind main on a workflow this pass, or its head
        // is the merge of main the push step made for it. A branch that
        // edited a workflow and put it back is refused for its history,
        // and parks as an ordinary refusal.
        let merged_for_behind = match self.store.events(ticket.id) {
            Ok(events) => events.iter().any(|row| {
                row.name == "wait_ci.merged_main"
                    && row.payload["commit"].as_str() == Some(head.0.as_str())
            }),
            Err(error) => return error.into(),
        };
        let held = if remote.is_none() && (behind_now || merged_for_behind) {
            HeldFor::Behind
        } else {
            HeldFor::Edit(None)
        };
        self.park_held(step, ticket, head, &edits, held, &branch)
    }

    /// The `workflow_edit` park of a held push, after keeping its `head` in
    /// yardd's own clone as the parked ref of `branch` (parks.md section 3b,
    /// D-816-1). A head the clone could not keep is recorded as
    /// `parked_save.failed` and the park stands; only the store failing
    /// halts the pass otherwise. Out of `step`, whose frame is at its limit.
    fn park_held(
        &self,
        step: Step,
        ticket: &Ticket,
        head: &CommitSha,
        edits: &super::super::WorkflowEdits,
        held: HeldFor,
        branch: &str,
    ) -> Halt {
        let (question, behind) = match held {
            HeldFor::Edit(question) => (question, false),
            HeldFor::Behind => (None, true),
        };
        let kept = match self.keep_head(ticket, head, branch) {
            Ok(kept) => kept,
            Err(halt) => return halt,
        };
        Halt::Park(workflow_edit(
            step, head, edits, question, branch, kept, behind,
        ))
    }

    /// Keep `head` in yardd's clone under the parked ref of `branch`: the
    /// clone's path, or the error that kept it out, recorded as
    /// `parked_save.failed` (the park stands either way). Only the store
    /// failing is a `Halt`.
    pub(super) fn keep_head(
        &self,
        ticket: &Ticket,
        head: &CommitSha,
        branch: &str,
    ) -> Result<Result<PathBuf, String>, Halt> {
        match self.git.save_parked(&ticket.repo, ticket.id, head, branch) {
            Ok(clone) => Ok(Ok(clone)),
            Err(error) => {
                let error = error.to_string();
                let payload =
                    serde_json::json!({ "commit": head.0, "branch": branch, "error": error });
                self.store.append_held(
                    self.held(ticket.id),
                    crate::store::PARKED_SAVE_FAILED,
                    &payload,
                )?;
                Ok(Err(error))
            }
        }
    }

    /// Drop the head a held push kept for the lane's branch once the branch
    /// is at `commit` (D-816-1).
    fn drop_parked(
        &self,
        ticket: &Ticket,
        lane: &Worktree,
        commit: &CommitSha,
    ) -> Result<(), Halt> {
        let branch = pr_branch(ticket, lane);
        Ok(self
            .git
            .delete_parked(&ticket.repo, &branch, Some(commit))?)
    }
}

impl Conductor<'_> {
    /// A diagnose brief's list of the hosts the ticket may be marked for,
    /// which its `reproduce.host` names (review-rounds.md, section 2c).
    pub(super) fn with_hosts(&self, brief: String) -> String {
        let facts = self.host_facts();
        let hosts: Vec<String> = facts
            .marks
            .iter()
            .filter(|(_, refused)| refused.is_none())
            .map(|(host, _)| match facts.kinds.get(host).copied().flatten() {
                Some(kind) => format!("{host} ({kind})"),
                None => format!("{host} (OS not known)"),
            })
            .collect();
        let list = if hosts.is_empty() {
            "No host can take this ticket: leave `reproduce.host` out.".to_string()
        } else {
            format!(
                "These hosts can take this ticket: {}. Name one in `reproduce.host` only when \
                 you know it runs where the bug shows.",
                hosts.join(", ")
            )
        };
        format!("{brief}\n\n## Hosts\n\n{list}\n")
    }

    /// A diagnosis that found the bug only on `host`'s platform: the
    /// ticket is marked `host:<host>` as `yard ticket mark` marks it, and
    /// moved there when it is placed on another, with the diagnosis in the
    /// same transaction. Its local check there is the proof. A refused
    /// mark, or a hand mark naming another host, goes into the diagnosis
    /// instead, and the ticket parks `no_ci_job` at `diagnose`
    /// (review-rounds.md, section 2c).
    pub(super) fn mark_diagnosed(
        &self,
        ticket: &Ticket,
        host: &str,
        diagnosed: impl Fn(Option<String>) -> Event,
    ) -> Result<(), Halt> {
        let names = format!("the diagnosis names host {host}");
        self.mark_placed(ticket, host, &names, |refusal| Some(diagnosed(refusal)))
            .map(drop)
    }

    /// [`Self::mark_diagnosed`]'s mark and move, for any `event` that is
    /// written with it: `names` opens a refusal's text, and an `event` that
    /// is `None` on a refusal writes nothing, the refusal returned for the
    /// caller to park on (a host check's failure, t-917).
    pub(super) fn mark_placed(
        &self,
        ticket: &Ticket,
        host: &str,
        names: &str,
        diagnosed: impl Fn(Option<String>) -> Option<Event>,
    ) -> Result<Option<String>, Halt> {
        let refused = |why: String| {
            Some(format!(
                "{names}, and {} was not marked for it: {why}",
                ticket.id
            ))
        };
        // A hand mark is read under the claim, in the transaction that
        // writes the diagnosis, so a role's mark cannot land between the
        // read and the write.
        let refusal = match self.host_facts().marks.get(host) {
            None => refused(format!("host {host} is not in yardd's [hosts]")),
            Some(Some(why)) => refused(why.clone()),
            Some(None) => None,
        };
        if refusal.is_some() {
            if let Some(event) = diagnosed(refusal.clone()) {
                self.append(ticket.id, &event)?;
            }
            return Ok(refusal);
        }
        let Some(event) = diagnosed(None) else {
            return Ok(None);
        };
        let record = event.to_record().map_err(StoreError::Json)?;
        let from = std::cell::RefCell::new(None::<String>);
        // One transaction under the claim: the diagnosis, then the mark or
        // the move, which releases the claim.
        let marked = self.store.append_held_if_then(
            self.held(ticket.id),
            |events| {
                *from.borrow_mut() = placed(events).map(str::to_string);
                Ok(Some(record))
            },
            |_| {
                // A different host's hand mark is kept, and the ticket
                // parks (D-823-1).
                let marked = self.store.ticket(ticket.id)?.host_mark;
                if let Some(other) = marked.as_deref().filter(|other| *other != host) {
                    return Err(StoreError::Refused {
                        ticket: ticket.id,
                        reason: format!(
                            "a role marked it host:{other}, and a diagnosis does not replace \
                             a hand mark"
                        ),
                    });
                }
                // The diagnose job ends with this write: a move refuses
                // while it runs.
                self.store.write_job_end_now(ticket.id)?;
                let from = from.borrow();
                match from.as_deref().filter(|from| *from != host) {
                    Some(from) => {
                        let mover = |from_branch| {
                            self.store.move_placement(
                                ticket.id,
                                from,
                                host,
                                crate::store::YARDD,
                                from_branch,
                            )
                        };
                        // A refusal is a save that failed or is stale: the
                        // move would give unsaved work up, so the ticket
                        // parks with the reason instead.
                        mover(false).map(drop)
                    }
                    None if marked.is_none() => self
                        .store
                        .set_host_mark(ticket.id, Some(host), crate::store::YARDD)
                        .map(drop),
                    None => Ok(()),
                }
            },
        );
        let from = from.into_inner();
        match marked {
            Err(StoreError::Refused { reason, .. }) => {
                let refusal = refused(reason);
                if let Some(event) = diagnosed(refusal.clone()) {
                    self.append(ticket.id, &event)?;
                }
                Ok(refusal)
            }
            Err(error) => Err(Halt::Error(error.into())),
            Ok(()) if from.as_deref().is_none_or(|from| from == host) => Ok(None),
            Ok(()) => Err(Halt::Wait(Step::Build, Wait::Marked(host.to_string()))),
        }
    }
}

/// What a held push parks for: the branch's own workflow edit, with the
/// question its `permissions:` change asked the owner, or a first push
/// GitHub refuses on a workflow only main changed (t-1170).
enum HeldFor {
    Edit(Option<i64>),
    Behind,
}
