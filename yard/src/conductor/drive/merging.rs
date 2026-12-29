//! The merge lock, merges of main and the merge check.

use super::*;
use crate::ports::github::reader::reading;

impl Conductor<'_> {
    /// Take the repo's merge lock for this pass, or the wait on the ticket
    /// that holds it.
    pub(super) fn merge_lock<'a>(&'a self, ticket: &'a Ticket) -> Result<MergeLock<'a>, Halt> {
        let lease = self.settings().merge_lock_lease();
        let holder = &self.holder;
        if let Some(other) = self
            .store
            .take_merge_lock(&ticket.repo, ticket.id, holder, lease)?
        {
            return Err(merge_lock_wait(&ticket.repo, other, lease));
        }
        let keeper = self
            .store
            .keep_merge_lock(&ticket.repo, ticket.id, holder, lease);
        Ok(MergeLock {
            keep_to_lease: std::cell::Cell::new(false),
            store: self.store,
            repo: &ticket.repo,
            ticket: ticket.id,
            holder,
            lease,
            keeper,
        })
    }

    pub(super) fn held(&self, ticket: TicketId) -> Held<'_> {
        Held {
            ticket,
            holder: &self.holder,
            lease: self.settings().lease(),
        }
    }

    /// Append under the claim. When the claim is lost (a step outlasted its
    /// lease and another lane took the ticket) this fails with
    /// [`StoreError::ClaimLost`], nothing is appended and the pass ends.
    pub(super) fn append(&self, ticket: TicketId, event: &Event) -> Result<(), ConductorError> {
        let (name, payload) = event.to_record().map_err(StoreError::Json)?;
        self.store.append_held(self.held(ticket), &name, &payload)?;
        Ok(())
    }

    /// Append `event`, which makes `commit`, a merge of main, the head. When
    /// git's own merge of its parents conflicts or gives another tree,
    /// `merge.resolved` goes in with it, in one transaction, so the head is
    /// never recorded without the review its resolution needs.
    pub(super) fn append_merge(
        &self,
        ticket: TicketId,
        worktree: &Worktree,
        event: Event,
        commit: &CommitSha,
    ) -> Result<(), ConductorError> {
        let resolved = self.merge_resolved(worktree, commit)?;
        self.append_merge_resolved(ticket, event, resolved, Vec::new(), None)
    }

    /// Record `merged`, a merge of main this pass just made at the
    /// worktree's head, as `event` of the head from here on: `merged`, or
    /// `merged` amended with the branch's migrations renumbered after
    /// main's, each renumber recorded as `migration.renumbered` in the same
    /// transaction (t-542). Its `merge.resolved` is measured on `merged`:
    /// the renumber changes only versions, so the reviews it keeps or
    /// clears are the merge's.
    pub(super) fn append_new_merge(
        &self,
        ticket: TicketId,
        worktree: &Worktree,
        before: &CommitSha,
        merged: &CommitSha,
        event: impl FnOnce(CommitSha) -> Event,
    ) -> Result<CommitSha, ConductorError> {
        let (head, renumbered) = self.renumber(worktree, merged, merged)?;
        let resolved = self
            .merge_resolved(worktree, merged)?
            .map(|resolved| resolved_at(resolved, &head));
        // A relocation restores the branch or WIP ref, not the event log's
        // head. Save before recording the merge so a host/path change cannot
        // silently replace this head with the pre-merge pushed commit.
        if let Err(save) = self.git.save_wip(worktree) {
            // `--keep`: a stopped job's work may lie uncommitted on the merge.
            if let Err(reset) = self.git.reset_keep(worktree, before) {
                return Err(PortError::Failed {
                    port: "git",
                    message: format!("{save}; resetting the unsaved merge also failed: {reset}"),
                }
                .into());
            }
            return Err(save.into());
        }
        let event = event(head.clone());
        if let Event::WorkflowCheckCarried { .. } = &event {
            let mut extra = renumbered;
            if resolved.is_none() && extra.is_empty() {
                extra.push(event);
            }
            self.append_merge_resolved(
                ticket,
                Event::MainMerged {
                    commit: head.clone(),
                    carried: false,
                },
                resolved,
                extra,
                None,
            )?;
        } else {
            self.append_merge_resolved(ticket, event, resolved, renumbered, None)?;
        };
        Ok(head)
    }

    /// Renumber the branch's migrations after `merged`, a merge of main at
    /// or below the worktree's head `head`, when the repo names its
    /// `migrations`: the head from here on and a `migration.renumbered` per
    /// migration renamed. The merge is amended when it is the head; above
    /// the job's commits after it, the renumber is a commit of its own on
    /// top (t-802). With no renumber needed, or none that can be done
    /// mechanically, the head stays `head` and a clash fails the check as
    /// before.
    pub(super) fn renumber(
        &self,
        worktree: &Worktree,
        merged: &CommitSha,
        head: &CommitSha,
    ) -> Result<(CommitSha, Vec<Event>), ConductorError> {
        let Some(migrations) = &self.started().migrations() else {
            return Ok((head.clone(), Vec::new()));
        };
        let Some(done) = self.git.renumber_migrations(worktree, migrations, merged)? else {
            return Ok((head.clone(), Vec::new()));
        };
        let events = done
            .renumbers
            .into_iter()
            .map(|renumber| Event::MigrationRenumbered {
                commit: done.commit.clone(),
                from: renumber.from,
                to: renumber.to,
                files: renumber.files,
            })
            .collect();
        Ok((done.commit, events))
    }

    /// Whether the local check's pass on `onto` may stand for a clean merge
    /// of main onto it, so none runs on the merge: the repo's
    /// `ci_covers_check_on` names this host, `onto` is the pushed head and
    /// the one the check passed on, and no ruling owes a merge. Never after
    /// CI failed on it, unless `skip_check_after_ci_failed`.
    pub(super) fn ci_covers_merge(&self, facts: &Facts, onto: &CommitSha, ci_failed: bool) -> bool {
        let settings = self.settings();
        settings.ci_covers_check_on().contains(&self.host)
            && facts.pushed.as_ref() == Some(onto)
            && facts.checked.as_ref() == Some(onto)
            && !facts.merge_owed
            && (!ci_failed || settings.skip_check_after_ci_failed())
    }

    /// Merge main into the worktree before a check runs again: a clean
    /// merge is recorded as [`Event::MainMergedBeforeRerun`], and a conflict
    /// goes to the merge repair, the merge left in progress for its job, or
    /// waits at `step` for an overlapping ticket ahead. `failed` is what
    /// failed in CI on the head when CI's failure is the reason, recorded
    /// with the merge (t-1104); empty otherwise. `check_failed` is what
    /// failed in the local check on the head when that is the reason
    /// (t-1226), recorded with a clean merge; empty otherwise.
    /// `false` when the branch already holds main's head. The check runs on
    /// the merge: [`Conductor::merge_main_recording`] can carry it.
    pub(super) fn merge_main_before_rerun(
        &self,
        ticket: TicketId,
        step: Step,
        worktree: &Worktree,
        before: &CommitSha,
        failed: Vec<String>,
        check_failed: Vec<String>,
    ) -> Result<bool, Halt> {
        let failures = (failed, check_failed);
        self.merge_main_recording(ticket, step, worktree, before, failures, None, false)
    }

    /// As [`Conductor::merge_main_before_rerun`], with `failure` (the
    /// `check.failed` of the local check that made the merge needed)
    /// appended just before the merge's own event, only when a merge or a
    /// merge repair starts: a check exiting 1 always records its failure
    /// (t-1226), and a branch already up to date records nothing here.
    /// `carry`: a clean merge, renumbering nothing, keeps the check's pass
    /// ([`Conductor::ci_covers_merge`]).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn merge_main_recording(
        &self,
        ticket: TicketId,
        step: Step,
        worktree: &Worktree,
        before: &CommitSha,
        failures: (Vec<String>, Vec<String>),
        failure: Option<Event>,
        carry: bool,
    ) -> Result<bool, Halt> {
        let (failed, check_failed) = failures;
        self.settle_overlap(ticket)?;
        match self.git.merge_main(worktree)? {
            MergeMain::Merged(commit) => {
                if let Some(event) = &failure {
                    self.append(ticket, event)?;
                }
                self.append_new_merge(ticket, worktree, before, &commit, |head| {
                    Event::MainMergedBeforeRerun {
                        carried: carry && head == commit,
                        commit: head,
                        failed,
                        check_failed,
                    }
                })?;
                Ok(true)
            }
            MergeMain::Conflict { main, paths } => {
                if let Some(event) = &failure {
                    self.append(ticket, event)?;
                }
                self.start_merge_repair(
                    ticket,
                    step,
                    worktree,
                    main,
                    paths,
                    (failed, check_failed),
                )?;
                Ok(true)
            }
            MergeMain::UpToDate => Ok(false),
        }
    }

    /// Run the repo's `merge_check` on the pushed head merged with main as
    /// fetched now, before the merge call. `true` when it passed: the
    /// worktree is back at the pushed head and the merge goes on.
    ///
    /// A failure is a failed check on the merge with main (contracts.md):
    /// a merge it made is recorded as `wait_ci.merged_main_before_rerun`,
    /// then `merge_check.failed`, then `check.failed`, so the lane's last
    /// build or fix job is sent back with the command's output, once for
    /// this merge; with that repair spent, or no job's head, it parks
    /// `job_failed`. A merge that conflicts goes to the merge repair. `false`
    /// when an event was appended and the pass ends.
    ///
    /// While a merge sent at `pushed` is unresolved, no merge of main starts:
    /// unless `pushed` already holds `base`, main's head as read before this
    /// check, the head moves first (`move_head.rs`) and the check runs on the
    /// new one. A failure on `pushed` itself moves it too, before any repair.
    pub(super) fn merge_check(
        &self,
        ticket: &Ticket,
        run: RunId,
        facts: &Facts,
        pushed: &CommitSha,
        (command, base): (&str, Option<&CommitSha>),
        step: Step,
    ) -> Result<bool, Halt> {
        let worktree = need(&facts.worktree, "a worktree")?;
        // A merge of main a pass made for an earlier merge check and died
        // before dropping is dropped, unless its unread job still judges the
        // exact pushed head and current base. Any other commit is someone's,
        // which the reviews must see.
        let current = self.git.current_head(worktree)?;
        let resuming = if &current != pushed {
            let unfinished = self.store.unfinished_job(ticket.id, JobKind::Check)?;
            let parents = self.git.parents(worktree, &current)?;
            unfinished.is_some_and(|job| job.commit.as_ref() == Some(&current))
                && parents.first() == Some(pushed)
                && parents.get(1) == base
        } else {
            false
        };
        if &current != pushed {
            if !self.git.is_main_merge(worktree, &current, pushed)? {
                self.append(ticket.id, &Event::WorktreeMoved { commit: current })?;
                return Ok(false);
            }
            if !resuming {
                self.git.reset(worktree, pushed)?;
            }
        }
        // A quarantine entry the branch adds or changes names an open
        // ticket other than this one (t-1228), before any merge is made.
        self.quarantine_gate(ticket, worktree, pushed)?;
        self.settle_overlap(ticket.id)?;
        // An unresolved merge sent at `pushed` may still land: main is not
        // merged, and a head without main's moves first.
        let holds_base = match base {
            Some(base) if !facts.merges_sent.is_empty() => {
                self.git.is_ancestor(worktree, base, pushed)?
            }
            _ => false,
        };
        if !holds_base && self.move_head_first(ticket.id, facts, worktree, pushed)? {
            return Ok(false);
        }
        let fetched_base = base.cloned();
        let merged = if resuming {
            // Keep the exact commit the unread check judged, not a newly
            // timestamped merge of the same parents that would discard it.
            MergeMain::Merged(current)
        } else {
            match holds_base {
                true => MergeMain::UpToDate,
                false => self.git.merge_main(worktree)?,
            }
        };
        let (commit, base) = match merged {
            MergeMain::UpToDate => (pushed.clone(), None),
            MergeMain::Merged(commit) => {
                // A merge that renumbers the branch's migrations is a head GitHub's merge of the pushed one
                // would not give: it is recorded, and checked, pushed and
                // merged in its turn.
                let (head, renumbered) = self.renumber(worktree, &commit, &commit)?;
                if head != commit {
                    let resolved = self
                        .merge_resolved(worktree, &commit)?
                        .map(|resolved| resolved_at(resolved, &head));
                    let event = Event::MainMerged {
                        commit: head,
                        carried: false,
                    };
                    self.append_merge_resolved(ticket.id, event, resolved, renumbered, None)?;
                    return Ok(false);
                }
                let parents = self.git.parents(worktree, &commit)?;
                let base = parents.get(1).cloned().unwrap_or_else(|| commit.clone());
                (commit, Some(base))
            }
            MergeMain::Conflict { main, paths } => {
                self.start_merge_repair(
                    ticket.id,
                    step,
                    worktree,
                    main,
                    paths,
                    (Vec::new(), Vec::new()),
                )?;
                return Ok(false);
            }
        };
        // A merge with main whose tree passed the merge check on this host
        // before, as a retry after the base moved or the lock ran out, is
        // answered by its receipt (pipeline.md section 5) and not run again.
        // The script's result depends on the head and main it merged, not
        // on the tree alone (it runs clippy only when main is not in the
        // head, and passes a clippy failure main has too): a merge is keyed
        // by both parents as well.
        let merged_of = match &base {
            Some(main) => vec![format!("head {}", pushed.0), format!("main {}", main.0)],
            None => Vec::new(),
        };
        // Persist the input before the runner can leave an unread job. In
        // serial mode the assumed base is main, never another queued ticket.
        let main = base.as_ref().or(fetched_base.as_ref());
        let assumption = Event::MergeCheckAssumed {
            head: pushed.clone(),
            main: main.cloned(),
            assumed_tree: main.map(|main| self.git.tree(worktree, main)).transpose()?,
            commit: commit.clone(),
            tree: self.git.tree(worktree, &commit)?,
            predecessors: Vec::new(),
        };
        self.append(ticket.id, &assumption)?;
        let receipt = match self.git.changed(worktree)? {
            true => None,
            false => self.receipt_key(ticket, worktree, &commit, Some((command, &merged_of)))?,
        };
        let receipt = match (&assumption, receipt) {
            (
                Event::MergeCheckAssumed {
                    assumed_tree,
                    predecessors,
                    ..
                },
                Some(key),
            ) => Some(
                key.with_merge_assumption(assumed_tree.as_deref(), predecessors)
                    .map_err(StoreError::Json)?,
            ),
            (_, receipt) => receipt,
        };
        // A receipt can precede the transaction that commits the job's end.
        // Always collect an unfinished job instead of leaving it unread.
        if let Some(key) = &receipt
            && self
                .store
                .unfinished_job(ticket.id, JobKind::Check)?
                .is_none()
            && self.store.receipt(key, self.receipt_window())?.is_some()
        {
            if base.is_some() {
                self.git.reset(worktree, pushed)?;
            }
            return Ok(true);
        }
        let spec = JobSpec {
            edit: false,
            models: None,
            quota: Default::default(),
            not_harness: Vec::new(),
            head: None,
            token: None,
            ticket: ticket.id,
            ticket_kind: ticket.kind,
            kind: JobKind::Check,
            worktree: worktree.path.clone(),
            brief: String::new(),
            revision: ticket.revision,
            findings: Vec::new(),
            authors: Vec::new(),
            family_preference: None,
            builder: None,
            tier: self.tier(ticket.id, Step::Merge, JobKind::Check)?,
            repair: None,
            check_log: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            builds: None,
            slot: None,
            command: Some(crate::ports::job_runner::CheckCommand::new(command)),
            lane: Default::default(),
            token_limit: None,
            build_only: false,
            failed_first: Vec::new(),
            compare_base: false,
        };
        let (job, state, result, _) =
            self.run_job(Step::Merge, run, &spec, Some(&commit), false)?;
        if state != JobState::Failed {
            // A merge check that changed a file passed some other tree.
            if let Some(key) = receipt
                && !self.git.changed(worktree)?
            {
                self.store.write_receipt(&key, job)?;
            }
            // Passed: the merge is GitHub's to make, of the pushed head.
            if base.is_some() {
                self.git.reset(worktree, pushed)?;
            }
            return Ok(true);
        }
        let exit = match &result.output {
            JobOutput::Check { exit, .. } => exit.as_str(),
            _ => "",
        };
        if exit.trim() == "exit 75"
            && let Some(wait) = self.blocked_on_slots(Step::Merge, ticket.id, job, &result.log)?
        {
            if base.is_some() {
                self.git.reset(worktree, pushed)?;
            }
            return Err(wait);
        }
        let short = &commit.0[..commit.0.len().min(7)];
        if !matches!(
            CheckEnd::of(exit),
            CheckEnd::Passed | CheckEnd::Failed | CheckEnd::TimedOut
        ) {
            if base.is_some() {
                self.git.reset(worktree, pushed)?;
            }
            let exit = match exit {
                "" => "no exit recorded",
                exit => exit,
            };
            let refusal = super::checks::refusal_line(exit, &result.log)
                .map(|line| format!("\n{line}"))
                .unwrap_or_default();
            return Err(Halt::Park(ParkReport {
                step: Step::Merge,
                reason: ParkReason::JobFailed,
                seen: format!(
                    "the merge check on {short} did not run to a result: {exit}; no repair job started{refusal}"
                ),
                logs: vec![result.log],
            }));
        }
        // The failure is not recorded: the check runs again on the new head.
        if self.move_head_first(ticket.id, facts, worktree, pushed)? {
            return Ok(false);
        }
        let output = last_lines(&read_report(&result.log), MERGE_CHECK_LINES);
        let mut rows = Vec::new();
        if base.is_some() {
            rows.push(row(&Event::MainMergedBeforeRerun {
                carried: false,
                commit: commit.clone(),
                failed: Vec::new(),
                check_failed: Vec::new(),
            })?);
            if let Some(resolved) = self.merge_resolved(worktree, &commit)? {
                rows.push(row(&resolved)?);
            }
        }
        rows.push(row(&Event::MergeCheckFailed {
            commit: commit.clone(),
            base: base.clone(),
            output: output.clone(),
        })?);
        // A merge of main is the lane's last build or fix job's to answer
        // for, with one repair of its own; on the pushed head as it is, the
        // round's repair, when the head is a job's and that is not spent.
        let repairable = base.is_some() || (facts.head_job.is_some() && !facts.repaired);
        if repairable {
            // A check killed at its timeout keeps the tests still running.
            let (tests, running) = failure_of(&result.output);
            rows.push(row(&Event::CheckFailed {
                job,
                commit,
                tests,
                running,
                log: result.log,
                named: true,
            })?);
            self.store.append_held_all(self.held(ticket.id), &rows)?;
            return Ok(false);
        }
        self.store.append_held_all(self.held(ticket.id), &rows)?;
        Err(Halt::Park(ParkReport {
            step: Step::Merge,
            reason: ParkReason::JobFailed,
            seen: format!(
                "the merge check failed on {short}, with its one repair spent or no build or fix \
                 job's head to send back:\n{}",
                last_lines(&output, MERGE_CHECK_SEEN_LINES)
            ),
            logs: vec![result.log],
        }))
    }

    /// Record that merging `main` conflicted in `files`, with the ticket's
    /// newest job, so the repair adopts only a job started after it. A
    /// conflicted file the repo's `generated` matches is first resolved to
    /// main's copy, never merged as text: the repair regenerates it
    /// (repos.md section 2).
    ///
    /// An open ticket ahead that changes one of the other files holds the
    /// repair: the merge is dropped and the ticket waits at `step`
    /// (conductor-holes.md section 4, "Overlap waits for the ticket ahead").
    pub(super) fn start_merge_repair(
        &self,
        ticket: TicketId,
        step: Step,
        worktree: &Worktree,
        main: CommitSha,
        files: Vec<String>,
        failures: (Vec<String>, Vec<String>),
    ) -> Result<(), Halt> {
        let (failed, check_failed) = failures;
        self.overlap_gate(ticket, step, worktree, &files)?;
        // A head past the record is the work a stopped job left, which the
        // merge committed: the repair merges onto it, and reviews see it.
        let head = self.git.current_head(worktree)?;
        let recorded = Facts::fold(&self.events(ticket)?).head;
        if recorded.is_some_and(|recorded| recorded != head) {
            self.append(ticket, &Event::WorktreeMoved { commit: head })?;
        }
        let generated = self.generated_files(&files);
        let after_job = self.store.jobs(ticket)?.last().map(|job| job.id);
        // Recorded before the index changes: a pass that stops after this
        // row finds the generated paths and takes main's copy again
        // (`take_main` is idempotent while the merge is in progress).
        self.append(
            ticket,
            &Event::MergeRepairStarted {
                main,
                files,
                after_job,
                failed,
                check_failed,
            },
        )?;
        if !generated.is_empty() {
            self.git.take_main(worktree, &generated)?;
        }
        Ok(())
    }

    /// Paths to inspect for markers after a repair. A resumed merge records no
    /// paths so that its unsaved generated files are not replaced. Recreate
    /// its conflict list from the repair merge's parents only for judgment.
    pub(super) fn repair_marker_paths(
        &self,
        worktree: &Worktree,
        merge: &CommitSha,
        files: &[String],
    ) -> Result<Vec<String>, PortError> {
        if !files.is_empty() {
            return Ok(files.to_vec());
        }
        let parents = self.git.parents(worktree, merge)?;
        let [ours, theirs] = &parents[..] else {
            return Err(PortError::Failed {
                port: "git",
                message: format!("repair merge {merge} does not have two parents"),
            });
        };
        let paths = self.git.merge_tree(worktree, ours, theirs)?.conflicted;
        let generated = self.generated_files(&paths);
        Ok(paths
            .into_iter()
            .filter(|path| !generated.contains(path))
            .collect())
    }

    /// [`Conductor::append_merge`] with the `merge.resolved` already worked
    /// out by [`Conductor::merge_resolved`].
    pub(super) fn append_merge_resolved(
        &self,
        ticket: TicketId,
        event: Event,
        resolved: Option<Event>,
        renumbered: Vec<Event>,
        report: Option<NewPost>,
    ) -> Result<(), ConductorError> {
        let mut rows = vec![row(&event)?];
        if let Some(resolved) = resolved {
            rows.push(row(&resolved)?);
        }
        for renumber in &renumbered {
            rows.push(row(renumber)?);
        }
        match report {
            Some(post) => self
                .store
                .append_held_all_noticing(self.held(ticket), &rows, &post)?,
            None => self.store.append_held_all(self.held(ticket), &rows)?,
        }
        Ok(())
    }

    /// The `merge.resolved` of `commit`, a merge of main, with the measures
    /// of section 4 against the repo's limits; `None` for a merge git makes
    /// clean.
    pub(super) fn merge_resolved(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
    ) -> Result<Option<Event>, ConductorError> {
        self.merge_resolved_to(worktree, commit, commit, false)
    }

    /// [`Conductor::merge_resolved`] of `merge` with the job's commits after
    /// it up to `head` (t-802): their diff from the merge adds its lines to
    /// the counts, and the event names `head` with `merge` as its
    /// `merge_commit`. With `head` the merge itself, the same as
    /// `merge_resolved`. With `after_clean_repeat`, a conflict repair of a
    /// ticket whose latest reviews were a clean repeat, the repo's
    /// `merge_skip_repeat` may leave it to the `merge` review.
    pub(super) fn merge_resolved_to(
        &self,
        worktree: &Worktree,
        merge: &CommitSha,
        head: &CommitSha,
        after_clean_repeat: bool,
    ) -> Result<Option<Event>, ConductorError> {
        let resolution = self.git.resolution(worktree, merge)?;
        let follow_up = match head == merge {
            true => FollowUp::default(),
            false => self.git.follow_up(worktree, merge, head)?,
        };
        // A merge git makes clean has no resolution, but the job's commits
        // after it are still the job's text: measured and reviewed alone.
        let resolution = match resolution {
            Some(resolution) => resolution,
            None if follow_up.commits.is_empty() => return Ok(None),
            None => Resolution::default(),
        };
        let measured = measure(&resolution, &follow_up.files, &self.settings().merge());
        let (full, skipped) =
            measured.after_repeat(after_clean_repeat && self.settings().merge_skip_repeat());
        Ok(Some(Event::MergeResolved {
            commit: head.clone(),
            conflicted: resolution.conflicted,
            differs: resolution.differs,
            added: measured.added,
            dropped: measured.dropped,
            full,
            skipped,
            merge_commit: (head != merge).then(|| merge.clone()),
            follow_ups: follow_up.commits,
        }))
    }

    /// Read the PR once it is open and until the record shows it merged.
    ///
    /// A head the record never pushed is `Moved` when git says it is not in
    /// the history of the pushed commit. GitHub can lag on a push, so the
    /// head it shows may be an earlier pushed commit or the branch's base;
    /// both are ancestors and keep waiting.
    pub(super) fn read_pr(
        &self,
        ticket: &Ticket,
        facts: &Facts,
    ) -> Result<Option<PrRead>, PortError> {
        match (
            facts.pr,
            &facts.pushed,
            &facts.worktree,
            facts.merged || facts.finished || facts.close_reason.is_some(),
        ) {
            (Some(pr), Some(pushed), Some(_), false) => {
                let _reading = reading("conductor::read_pr");
                let mut read =
                    self.code_host
                        .for_ticket(ticket.id)
                        .read_pr(&ticket.repo, pr, pushed)?;
                // A conflicting PR gets no checks, so it waits on none.
                if let PrRead::Ready(snapshot) = &mut read
                    && snapshot.state == PrState::Open
                    && !snapshot.conflicting()
                {
                    if snapshot.checks.iter().any(|check| {
                        check.state == crate::ports::github::CheckState::Failed
                            && check.run.is_some()
                    }) {
                        let runs = self
                            .code_host
                            .for_ticket(ticket.id)
                            .commit_runs(&ticket.repo, &snapshot.head.0)?;
                        for check in &mut snapshot.checks {
                            if check.state == crate::ports::github::CheckState::Failed
                                && check.run.is_some_and(|attempt| {
                                    runs.iter().any(|run| {
                                        run.run == attempt
                                            && run.conclusion.as_deref() == Some("cancelled")
                                    })
                                })
                            {
                                check.state = crate::ports::github::CheckState::Pending;
                            }
                        }
                    }
                    let settings = self.settings();
                    snapshot.expect(
                        settings
                            .pull_requests()
                            .expected(&settings.required_checks(), snapshot.draft),
                    );
                }
                Ok(Some(read))
            }
            _ => Ok(None),
        }
    }

    /// Whether `read`, a `StaleHead` wait, needs the worktree to be judged:
    /// the head GitHub shows is one the record never pushed.
    pub(super) fn stale_needs_worktree(facts: &Facts, read: &PrRead) -> bool {
        // While the head moves, the empty commit is on the PR before it is in
        // the record: `move_head` judges the branch.
        !facts.head_moving
            && matches!(read, PrRead::Wait(PrWait::StaleHead { seen, .. }) if !facts.pushed_all.contains(seen))
    }

    /// A `StaleHead` wait whose head the record never pushed is `Moved` when
    /// git says it is not in the history of the pushed commit. That asks the
    /// recorded worktree, so the caller has located it first.
    pub(super) fn judge_stale(
        &self,
        facts: &Facts,
        worktree: &Worktree,
        read: PrRead,
    ) -> Result<PrRead, PortError> {
        let PrRead::Wait(PrWait::StaleHead { seen, pushed }) = &read else {
            return Ok(read);
        };
        if facts.pushed_all.contains(seen) || self.git.is_ancestor(worktree, seen, pushed)? {
            return Ok(read);
        }
        Ok(PrRead::Moved {
            seen: seen.clone(),
            pushed: pushed.clone(),
        })
    }
}
