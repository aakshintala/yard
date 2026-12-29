//! Flakes, receipts, the check command and how a check ended.

use super::*;
use crate::config::QUARANTINE_DIR;
use crate::ports::git::{DirFile, Worktree};
use crate::ports::job_runner::live::is_rerun_log;
use crate::store::Quarantine;

/// The directory and name of the quarantine list before it became a
/// directory.
const OLD_QUARANTINE_LIST: (&str, &str) = ("yard/scripts", "quarantine.txt");

/// The last refusal in a check's output, not necessarily its final line.
pub(super) fn refusal_line(exit: &str, log: &str) -> Option<String> {
    if exit.trim() != "exit 75" {
        return None;
    }
    read_report(log)
        .lines()
        .rfind(|line| line.starts_with("not started: ") || line.contains(": not started: "))
        .map(|line| line.chars().take(500).collect())
}

/// Add `result`'s flaky tests to its failed ones, for a repo whose `flake`
/// is `fail`. Not when its log is the rerun's, which says they passed: a
/// failed check names only tests its log says failed (t-1386).
pub(super) fn fail_flaky(result: &mut JobResult) {
    if is_rerun_log(&result.log) {
        return;
    }
    let JobOutput::Check { failed, flaky, .. } = &mut result.output else {
        return;
    };
    for test in flaky.iter() {
        if !failed.contains(test) {
            failed.push(test.clone());
        }
    }
}

impl Conductor<'_> {
    /// A local check qualifies only when every failure is attributed to a
    /// matching test output and main's newest decided head does not fail it.
    pub(super) fn local_fix_first(&self, ticket: &Ticket, output: &JobOutput, log: &str) -> bool {
        let Some(pattern) = self
            .settings()
            .local_fix_first_pattern()
            .and_then(|p| p.compile_for("local_fix_first_pattern").ok())
        else {
            return false;
        };
        if !check_repeat::local_fix_first(output, log, &pattern) {
            return false;
        }
        let JobOutput::Check { failed, .. } = output else {
            return false;
        };
        self.local_tests_clear_on_main(ticket, failed)
    }

    /// Tests whose merged fix is not in this head's history.
    pub(super) fn lacks_fix(
        &self,
        ticket: &Ticket,
        commit: &CommitSha,
        tests: &[String],
    ) -> Result<Vec<String>, ConductorError> {
        let Some(worktree) = self.worktree_of(ticket.id)? else {
            return Ok(Vec::new());
        };
        let mut lacks = Vec::new();
        for name in tests {
            let test = crate::conductor::test_identity(name);
            if let Some((_, fix)) = self.store.merged_fix(&ticket.repo, test)?
                && !self.git.is_ancestor(&worktree, &fix, commit)?
                && !lacks.iter().any(|name| name == test)
            {
                lacks.push(test.to_string());
            }
        }
        Ok(lacks)
    }
    /// CI failed on the pushed head for good and the ticket parks
    /// `ci_failed`: when a local check passed that head, and a failed test
    /// has no flake record, the pass looked like a stale cache (repos.md
    /// section 6, `cache_suspect`; D-728-1). The store records it once per
    /// commit, against the host whose check passed it.
    pub(super) fn note_cache_suspect(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        pr: Option<&PrRead>,
    ) -> Result<(), ConductorError> {
        let Some(commit) = &facts.pushed else {
            return Ok(());
        };
        // A ticket marked `host:<name>` (by hand, or by the `mac_checks`
        // rule once built) fails on a platform difference, not a cache.
        if ticket.host_mark.is_some() {
            return Ok(());
        }
        // A failure on a macOS runner is a platform difference, not a cache
        // (D-728-1): only the checks that ran elsewhere are read.
        let failed: Vec<&Check> = match pr {
            Some(PrRead::Ready(snapshot)) => snapshot
                .checks
                .iter()
                .filter(|check| check.state == CheckState::Failed)
                .filter(|check| {
                    !check
                        .platform
                        .as_deref()
                        .is_some_and(|platform| platform.to_ascii_lowercase().contains("macos"))
                })
                .collect(),
            _ => Vec::new(),
        };
        if failed.is_empty() {
            return Ok(());
        }
        let pattern = self
            .settings()
            .failed_test_pattern()
            .as_ref()
            .and_then(|patterns| patterns.compile().ok());
        let github = self.code_host.for_ticket(ticket.id);
        let mut tests = Vec::new();
        // A measure never holds a park: logs that cannot be read name no test.
        for FailedLog { job, log, .. } in github
            .ended_failed_logs(&ticket.repo, commit)
            .unwrap_or_default()
        {
            if failed.iter().any(|check| check.name == job) {
                tests.extend(crate::ports::github::log_failed_tests(
                    pattern.as_ref(),
                    &log,
                ));
            }
        }
        self.store
            .note_ci_failed(ticket.id, &commit.0, &tests, &self.host)?;
        Ok(())
    }

    /// `tests` failed on `commit` and passed when rerun, in CI or in the
    /// local check (`seen`). Record each one's sighting, file a flake ticket
    /// for each one seen before, open again one closed quiet (neither when
    /// the repo sets `file_flake_tickets = false`; a test main quarantines is
    /// still noted on its listed ticket), and append
    /// `then`: one transaction, so a pass that dies writes none of it and
    /// the next pass counts no sighting twice. The earlier sightings are read
    /// in that transaction too, so of two tickets' first sightings the later
    /// one files.
    pub(super) fn flakes_seen(
        &self,
        ticket: &Ticket,
        commit: &CommitSha,
        tests: &[String],
        seen: Seen,
        then_event: Option<Event>,
    ) -> Result<(), ConductorError> {
        let (host, source, place, job) = match seen {
            Seen::Ci => ("ci".to_string(), "ci", "in CI", None),
            Seen::Local(job) => (self.host.clone(), "local", "in the local check", Some(job)),
        };
        // A gate's failure and a cancelled run's are no flake of CI's.
        let tests = match seen {
            Seen::Ci => self.sightable(ticket, commit, tests)?,
            Seen::Local(_) => tests.to_vec(),
        };
        let tests = tests.as_slice();
        let mut file = Vec::new();
        let mut then = Vec::new();
        for test in tests {
            let body = format!(
                "`{test}` failed {place} on {commit} for {} and passed when rerun. \
                 It had done the same before, so it is flaky.",
                ticket.id
            );
            file.push((
                test.clone(),
                filed(ticket, format!("{FLAKY_TITLE}{test}"), body),
            ));
            then.push(row(&Event::FlakeSeen {
                test: test.clone(),
                commit: commit.clone(),
                host: host.clone(),
                source: source.to_string(),
                job,
            })?);
        }
        if let Some(event) = then_event {
            then.push(row(&event)?);
        }
        let quarantined = if file.is_empty() {
            Vec::new()
        } else {
            self.quarantined(ticket.id, commit)?
        };
        let held = self.held(ticket.id);
        let lacks = self.lacks_fix(ticket, commit, tests)?;
        self.store.file_seen_with_lacks(
            held,
            "flake.seen",
            "flake.filed",
            &file,
            Quarantine {
                listed: &quarantined,
                filing: self.settings().file_flake_tickets(),
            },
            &then,
            commit,
            &lacks,
        )?;
        Ok(())
    }

    /// Of `names` that failed in CI on `commit`, those that may sight,
    /// file or reopen a flake: not a job of the repo's `gate_jobs`, and not
    /// a name that only gates and cancelled runs failed.
    pub(super) fn sightable(
        &self,
        ticket: &Ticket,
        commit: &CommitSha,
        names: &[String],
    ) -> Result<Vec<String>, ConductorError> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let gates = self.settings().gate_jobs();
        // A gate by name: `job:<gate>`, or a verdict's `<gate>: <test>`.
        let gate = |name: &str| {
            gates.iter().any(|gate| {
                name.strip_prefix("job:") == Some(gate)
                    || name
                        .strip_prefix(gate.as_str())
                        .is_some_and(|rest| rest.starts_with(": "))
            })
        };
        let jobs = self
            .code_host
            .for_ticket(ticket.id)
            .job_failures(&ticket.repo, commit)?;
        Ok(names
            .iter()
            .filter(|name| {
                let identity = crate::conductor::test_identity(name);
                let failed_in = jobs.iter().filter(|job| {
                    name.strip_prefix("job:") == Some(job.job.as_str())
                        || job
                            .names
                            .iter()
                            .any(|n| crate::conductor::test_identity(n) == identity)
                });
                let mut excluded = failed_in
                    .map(|job| job.cancelled || gates.contains(&job.job))
                    .peekable();
                let found = excluded.peek().is_some();
                let only_excluded = found && excluded.all(|yes| yes);
                // If a cancelled job's log is now unavailable, it may have
                // named this test when the rerun was recorded. Without a
                // positive non-cancelled match we cannot make a sighting.
                let uncertain_cancelled = !found
                    && jobs.iter().any(|job| {
                        job.cancelled && job.names.iter().any(|n| n == &format!("job:{}", job.job))
                    });
                let only_cancelled =
                    !found && !jobs.is_empty() && jobs.iter().all(|job| job.cancelled);
                !gate(name) && !only_excluded && !uncertain_cancelled && !only_cancelled
            })
            .cloned()
            .collect())
    }

    /// Whether every failure on `commit` was a cancelled run's.
    pub(super) fn only_cancelled(
        &self,
        ticket: &Ticket,
        commit: &CommitSha,
    ) -> Result<bool, ConductorError> {
        let jobs = self
            .code_host
            .for_ticket(ticket.id)
            .job_failures(&ticket.repo, commit)?;
        Ok(!jobs.is_empty() && jobs.iter().all(|job| job.cancelled))
    }

    /// Each test main's quarantine names, with its ticket, as main holds it
    /// now: a branch cut before an entry landed still runs the test, and its
    /// flake is main's listed ticket's, not a new one (t-978). Main's
    /// directory first, then main's old file `quarantine.txt` (a main that has
    /// not moved to the directory yet). When main cannot be read or lists
    /// nothing, the branch's own at `commit`, directory then old file
    /// (D-978-3); when none can, or the ticket has no worktree, none.
    fn quarantined(
        &self,
        ticket: TicketId,
        commit: &CommitSha,
    ) -> Result<Vec<(String, TicketId)>, ConductorError> {
        let Some(worktree) = self.worktree_of(ticket)? else {
            return Ok(Vec::new());
        };
        let main = self
            .git
            .main_dir(&worktree, QUARANTINE_DIR)
            .unwrap_or_default();
        if !main.is_empty() {
            return Ok(quarantine_entries(&main));
        }
        let (dir, _) = OLD_QUARANTINE_LIST;
        let main_old = self.git.main_dir(&worktree, dir).unwrap_or_default();
        let old = old_list_in(&main_old);
        if !old.is_empty() {
            return Ok(old);
        }
        let own = self
            .git
            .dir_at(&worktree, commit, QUARANTINE_DIR)
            .unwrap_or_default();
        if !own.is_empty() {
            return Ok(quarantine_entries(&own));
        }
        let own_old = self.git.dir_at(&worktree, commit, dir).unwrap_or_default();
        Ok(old_list_in(&own_old))
    }

    /// What the repair brief says of each failed test with an open flake
    /// ticket: the ticket and how often the test was seen flaky. It failed
    /// its rerun too, so it is this change's to fix all the same.
    /// With the repo's `flake = fail`, it may have passed its rerun: the
    /// repo counts that as a failure all the same.
    pub(super) fn known_flakes_note(&self, tests: &[String]) -> Result<String, ConductorError> {
        let mut note = String::new();
        let why = match self.settings().flake() {
            FlakePolicy::PassOnRerun => "It failed its rerun on this head too",
            FlakePolicy::Fail => "This repo counts a pass on rerun as a failure",
        };
        for test in tests {
            if let Some(open) = self.store.open_flake_ticket(test)? {
                let seen = self.store.flake_sightings(test)?;
                note.push_str(&format!(
                    "\n`{test}` has an open flake ticket, {open}, seen flaky {seen} times. \
                     {why}, so treat the failure as real.\n"
                ));
            }
        }
        Ok(note)
    }

    /// A check whose first run failed and whose rerun passed, as the repo's
    /// `flake = fail` counts it: failed, naming as failed the tests that
    /// passed only on the rerun. It goes on as a failed check whose rerun
    /// failed too would, in [`Self::check_ended`], which records the
    /// sightings once and promotes the flaky tests (repos.md section 2).
    pub(super) fn rerun_pass_failed(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        job: JobId,
        commit: CommitSha,
        result: JobResult,
    ) -> Result<(), Halt> {
        self.check_ended(ticket, facts, job, commit, result)
    }

    /// The rerun's original failures that are absent from the latest verdict
    /// for this head. Log names can be bare while verdict names are full.
    pub(super) fn rerun_passed_tests(
        &self,
        ticket: &Ticket,
        commit: &CommitSha,
        tests: &[String],
    ) -> Result<Vec<String>, ConductorError> {
        let verdict = if self.settings().ci_verdict().is_some() {
            self.last_verdict(ticket.id, commit)?
        } else {
            None
        };
        let build_failed: Vec<String> = if verdict.is_some() {
            self.store
                .events(ticket.id)?
                .iter()
                .filter(|event| event.name == crate::store::VERDICT_POSTED)
                .filter_map(|event| {
                    serde_json::from_value::<super::ci_verdict::Posted>(event.payload.clone()).ok()
                })
                .filter(|posted| posted.head == commit.0)
                .flat_map(|posted| {
                    posted
                        .failures
                        .build_failed
                        .into_iter()
                        .map(|test| test.test)
                })
                .collect()
        } else {
            Vec::new()
        };
        Ok(tests
            .iter()
            .filter(|test| {
                let name = crate::conductor::test_identity(test);
                !build_failed.iter().any(|failed| failed == name)
                    && !verdict.as_ref().is_some_and(|verdict| {
                        verdict
                            .failures
                            .tests
                            .iter()
                            .any(|failed| failed.test == name)
                            || verdict
                                .forgiven
                                .iter()
                                .any(|failed| crate::conductor::test_identity(failed) == name)
                    })
            })
            .cloned()
            .collect())
    }

    /// CI went green on `commit` only after its rerun, and the repo's `flake
    /// = fail` counts that as a failure: the rerun's tests not yet sighted
    /// on `commit` are recorded, and the ticket parks `ci_failed` as one
    /// whose checks failed after a rerun does.
    pub(super) fn rerun_pass_parks(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        commit: CommitSha,
        passed_tests: &[String],
    ) -> Result<(), Halt> {
        let recorded = self.events(ticket.id)?;
        let tests: Vec<String> = passed_tests
            .iter()
            .filter(|test| {
                !recorded.iter().any(|event| {
                    matches!(event, Event::FlakeSeen { test: seen, commit: on, source, .. }
                        if seen == *test && *on == commit && source == "ci")
                })
            })
            .cloned()
            .collect();
        if !tests.is_empty() {
            self.flakes_seen(ticket, &commit, &tests, Seen::Ci, None)?;
        }
        let short = &commit.0[..commit.0.len().min(7)];
        let named = match passed_tests.is_empty() {
            true => String::new(),
            false => format!(" (failed first: {})", passed_tests.join(", ")),
        };
        Err(Halt::Park(ParkReport {
            step: next_step(self.shape(ticket), facts),
            reason: ParkReason::CiFailed,
            seen: format!(
                "CI failed on {short} and passed only on its rerun{named}; this repo's \
                 `flake = \"fail\"` counts a pass on rerun as a failure"
            ),
            logs: Vec::new(),
        }))
    }

    /// The flakes a local check's rerun showed: the tests that failed the
    /// first run and passed the rerun, or, when a check whose failed tests
    /// were not read passed its whole rerun, the check itself as
    /// `check:<repo>`. Empty when the first run did not fail.
    pub(super) fn local_flakes(
        ticket: &Ticket,
        state: JobState,
        result: &JobResult,
    ) -> Vec<String> {
        let JobOutput::Check { exit, flaky, .. } = &result.output else {
            return Vec::new();
        };
        if CheckEnd::of(exit) != CheckEnd::Failed {
            return Vec::new();
        }
        match (state, flaky.is_empty()) {
            (_, false) => flaky.clone(),
            (JobState::Succeeded, true) => vec![format!("check:{}", ticket.repo)],
            _ => Vec::new(),
        }
    }

    /// What a receipt for the check of `commit` on this host is keyed by:
    /// `None` when receipts are off for the repo or the runner cannot say
    /// what its check runs. The check's key holds where `commit` left main
    /// (its merge base), which its tests are chosen against. With
    /// `merge_check`, the receipt of the repo's
    /// merge check in place of its check: that command under the same
    /// `check_env`, marked so it never answers the check itself, and the
    /// commits the merge was made of (`merged_of`), which its result depends
    /// on as well as the tree.
    pub(super) fn receipt_key(
        &self,
        ticket: &Ticket,
        worktree: &Worktree,
        commit: &CommitSha,
        merge_check: Option<(&str, &[String])>,
    ) -> Result<Option<ReceiptKey>, ConductorError> {
        self.receipt_key_of(ticket, worktree, commit, None, merge_check)
    }

    /// [`Conductor::receipt_key`] for a `command` node's `run` in place of
    /// the check's command line, with the check's environment.
    pub(super) fn receipt_key_of(
        &self,
        ticket: &Ticket,
        worktree: &Worktree,
        commit: &CommitSha,
        run: Option<&str>,
        merge_check: Option<(&str, &[String])>,
    ) -> Result<Option<ReceiptKey>, ConductorError> {
        let command = match self.settings().receipt_days() {
            0 => None,
            _ => self.jobs.check_command(),
        };
        let Some(mut command) = command else {
            return Ok(None);
        };
        if let (Some(run), Some(line)) = (run, command.first_mut()) {
            *line = run.to_string();
        }
        // A receipt a check made under `pass_on_rerun` may stand on a pass on
        // rerun, which `flake = fail` counts as a failure: the policies keep
        // receipts apart.
        if self.settings().flake() == FlakePolicy::Fail {
            command.push("flake=fail".to_string());
        }
        // The check's tests are chosen from its diff against the base
        // (`docs/design/ci-throughput.md`, section 4), so a pass answers only
        // the same head on the same base (the head's commit, not only its tree). A `command` node's run and the
        // merge check choose nothing from a diff.
        if run.is_none() && merge_check.is_none() {
            let base = self.git.merge_base(worktree, commit)?;
            command.push(format!(
                "base={}",
                base.map(|base| base.0).unwrap_or_default()
            ));
            // The head itself, not only its tree: a check or a build script
            // may read the commit (`build.rs` stamps HEAD).
            command.push(format!("head={}", commit.0));
        }
        if let Some((merge_check, merged_of)) = merge_check
            && let Some(first) = command.first_mut()
        {
            *first = merge_check.to_string();
            command.insert(0, "merge_check".to_string());
            command.extend(merged_of.iter().cloned());
        }
        Ok(Some(ReceiptKey {
            repo: ticket.repo.clone(),
            tree: self.git.tree(worktree, commit)?,
            command_hash: command_hash(&command),
            // debt: no host reports a tools version yet (worker.md section
            // 9, W8). Every receipt holds the empty one until a worker does;
            // record the version here when it is reported.
            tools: String::new(),
            host: self.host.clone(),
        }))
    }

    /// A `command` node's run on the head (`docs/design/pipeline.md`,
    /// section 1): as the check, through the build slot with the check's
    /// environment, its own timeout if it sets one. A run that exits other
    /// than 0, or changes or adds a file, is `command.failed`, naming the
    /// files, and the node's `fail` edge sends the head's job back to repair
    /// it, as a failed check does. With `receipt = true` a pass leaves a
    /// receipt and a receipt answers a run on the same tree; without it,
    /// every new head runs the command again.
    pub(super) fn command(
        &self,
        ticket: &Ticket,
        run: RunId,
        facts: &Facts,
        brief: String,
    ) -> Result<(), Halt> {
        let worktree = need(&facts.worktree, "a worktree")?;
        let commit = need(&facts.head, "a commit")?.clone();
        let shape = self.shape(ticket);
        let node = shape
            .pipeline
            .command_due(shape, facts)
            .ok_or(Halt::Error(ConductorError::Missing("a command node")))?;
        let command = node
            .command
            .clone()
            .ok_or(Halt::Error(ConductorError::Missing("a command node's run")))?;
        if self.unrecorded_head(ticket.id, worktree, &commit)? {
            return Ok(());
        }
        // A run a dead pass left is reattached to and receipts nothing, as
        // a check's; so is one on a worktree with uncommitted changes.
        let receipt = match (
            command.receipt,
            self.store.unfinished_job(ticket.id, JobKind::Check)?,
        ) {
            (true, None) => {
                self.receipt_key_of(ticket, worktree, &commit, Some(&command.run), None)?
            }
            _ => None,
        };
        let receipt = match receipt {
            Some(_) if self.git.changed(worktree)? => None,
            receipt => receipt,
        };
        if let Some(key) = &receipt
            && let Some(job) = self.store.receipt(key, self.receipt_window())?
        {
            let event = Event::CommandPassed {
                job,
                commit,
                node: node.name.clone(),
                receipt: Some(job),
            };
            return Ok(self.append(ticket.id, &event)?);
        }
        let before = self.uncommitted(ticket)?;
        // The tree's content, not only its dirty paths: a file already dirty
        // that the command rewrites is a change too.
        let before_diff = self.git.worktree_diff(worktree)?;
        let spec = JobSpec {
            edit: false,
            models: None,
            lane: Default::default(),
            slot: None,
            command: Some(crate::ports::job_runner::CheckCommand {
                run: command.run.clone(),
                timeout: command.timeout_secs.map(Duration::from_secs),
            }),
            quota: Default::default(),
            not_harness: Vec::new(),
            head: None,
            builds: None,
            token: None,
            ticket: ticket.id,
            ticket_kind: ticket.kind,
            kind: JobKind::Check,
            worktree: worktree.path.clone(),
            brief,
            revision: ticket.revision,
            findings: Vec::new(),
            authors: Vec::new(),
            family_preference: None,
            builder: None,
            tier: self.tier(ticket.id, Step::Command, JobKind::Check)?,
            repair: None,
            check_log: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            token_limit: None,
            build_only: false,
            failed_first: Vec::new(),
            compare_base: false,
        };
        let (job, state, result, _) =
            self.run_job(Step::Command, run, &spec, Some(&commit), false)?;
        if self.worktree_moved(ticket.id, worktree, &commit)? {
            return Ok(());
        }
        // What it changed or added: the paths uncommitted now that were not
        // before it ran. A command must leave the worktree as it found it.
        let files: Vec<String> = match self.git.changed(worktree)? {
            false => Vec::new(),
            true => {
                let after = self.uncommitted(ticket)?;
                let mut new: Vec<String> = after
                    .into_iter()
                    .filter(|path| !before.contains(path))
                    .collect();
                if new.is_empty() && before.is_empty() {
                    new.push("(the worktree)".to_string());
                }
                new
            }
        };
        let mut files = files;
        if files.is_empty() {
            let after_diff = self.git.worktree_diff(worktree)?;
            if after_diff != before_diff {
                // The files whose part of the diff is not what it was; a
                // diff that does not split by file is named as a whole.
                files = diff_files_changed(&before_diff, &after_diff);
                if files.is_empty() {
                    files.push("(the worktree)".to_string());
                }
            }
        }
        let node = node.name.clone();
        let exit = match &result.output {
            JobOutput::Check { exit, .. } => exit.clone(),
            _ => String::new(),
        };
        let end = CheckEnd::of(&exit);
        if state == JobState::Failed
            && exit.trim() == "exit 75"
            && let Some(wait) = self.blocked_on_slots(Step::Command, ticket.id, job, &result.log)?
        {
            return Err(wait);
        }
        if state != JobState::Failed && files.is_empty() {
            let event = Event::CommandPassed {
                job,
                commit,
                node,
                receipt: None,
            };
            self.append(ticket.id, &event)?;
            if let Some(key) = receipt {
                self.store.write_receipt(&key, job)?;
            }
            return Ok(());
        }
        let short = commit.0[..commit.0.len().min(7)].to_string();
        if state == JobState::Failed
            && let Some(line) = refusal_line(&exit, &result.log)
        {
            self.append(
                ticket.id,
                &Event::CheckLost {
                    job,
                    commit,
                    token_lost: false,
                },
            )?;
            return Err(Halt::Park(ParkReport {
                step: Step::Command,
                reason: ParkReason::Environment,
                seen: format!("the command node {node} on {short} was refused: {line}"),
                logs: vec![result.log],
            }));
        }
        let seen = match end {
            _ if state != JobState::Failed => None,
            CheckEnd::Passed | CheckEnd::Failed | CheckEnd::TimedOut => None,
            CheckEnd::Lost if facts.lost.iter().filter(|c| **c == commit).count() < LOST_CHECKS => {
                return Ok(self.append(
                    ticket.id,
                    &Event::CheckLost {
                        job,
                        commit,
                        token_lost: false,
                    },
                )?);
            }
            CheckEnd::Lost => {
                let event = Event::CheckLost {
                    job,
                    commit: commit.clone(),
                    token_lost: false,
                };
                self.append(ticket.id, &event)?;
                return Err(Halt::Park(ParkReport {
                    step: Step::Command,
                    reason: ParkReason::Environment,
                    seen: format!(
                        "the command node {node} on {short} was lost {} times in a row, the                          last as `{exit}`: the host stopped it, or its wait for a build slot                          ran out (exit 75); no repair job started",
                        LOST_CHECKS + 1
                    ),
                    logs: vec![result.log],
                }));
            }
            CheckEnd::NotRun(exit) => Some(format!(
                "the command node {node} on {short} did not run to a result: {exit}"
            )),
        };
        // The head's job repairs it once, as a failed check; a head no job
        // made, or one whose repair is spent, parks.
        let seen = seen.or_else(|| {
            match (
                facts.head_job,
                facts.repaired || facts.repair_unchanged.is_some(),
            ) {
                (None, _) => Some(format!(
                    "the command node {node} failed on {short}, a head no build or fix job made: \
                 there is no job to send back to repair it"
                )),
                (Some(kind), true) => Some(format!(
                    "the command node {node} failed on {short} after the {kind} job's repair"
                )),
                (Some(_), false) => None,
            }
        });
        if let Some(seen) = seen {
            let seen = match files.is_empty() {
                true => seen,
                false => format!("{seen}; it changed {}", files.join(", ")),
            };
            return Err(Halt::Park(ParkReport {
                step: Step::Command,
                reason: ParkReason::JobFailed,
                seen,
                logs: vec![result.log],
            }));
        }
        let event = Event::CommandFailed {
            job,
            commit,
            node,
            files,
            log: result.log,
        };
        Ok(self.append(ticket.id, &event)?)
    }

    /// The paths uncommitted in the ticket's worktree.
    pub(super) fn uncommitted(&self, ticket: &Ticket) -> Result<Vec<String>, ConductorError> {
        Ok(self
            .git
            .state(&ticket.repo, ticket.id)?
            .map(|state| state.uncommitted)
            .unwrap_or_default())
    }

    /// How old a receipt may be and still answer a check.
    pub(super) fn receipt_window(&self) -> Duration {
        Duration::from_secs(u64::from(self.settings().receipt_days()) * 24 * 60 * 60)
    }

    /// The local check on `commit` ended with no pass. Only a check whose
    /// command ran and failed goes on to [`Conductor::check_failed`]. A lost
    /// check (exit 75 without matching slot evidence, a signal, no exit) is recorded as `check.lost` and
    /// runs again with no repair, up to [`LOST_CHECKS`] times on the head;
    /// the next loss parks `environment`, as the host is at fault. A check
    /// killed at `check_timeout_secs` is a failed check and goes on as one
    /// (contracts.md). A check that never ran parks at once: no model can
    /// repair it, nor a failure whose exit is unknown.
    pub(super) fn check_ended(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        job: JobId,
        commit: CommitSha,
        mut result: JobResult,
    ) -> Result<(), Halt> {
        let exit = match &result.output {
            JobOutput::Check { exit, .. } => exit.clone(),
            _ => String::new(),
        };
        if exit.trim() == "exit 75"
            && let Some(wait) = self.blocked_on_slots(Step::Check, ticket.id, job, &result.log)?
        {
            return Err(wait);
        }
        if let Some(line) = refusal_line(&exit, &result.log) {
            let short = &commit.0[..commit.0.len().min(7)];
            self.append(
                ticket.id,
                &Event::CheckLost {
                    job,
                    commit: commit.clone(),
                    token_lost: false,
                },
            )?;
            return Err(Halt::Park(ParkReport {
                step: Step::Check,
                reason: ParkReason::Environment,
                seen: format!("the local check on {short} was refused: {line}"),
                logs: vec![result.log],
            }));
        }
        // The tests that passed their rerun are flaky, whatever the ones
        // that failed again lead to. A pass that died after recording them
        // reads the same result again: a sighting this check job already
        // has on the record is not counted twice, though the same test on
        // the same head seen by another check job's rerun is a sighting of
        // its own.
        let flakes = Self::local_flakes(ticket, JobState::Failed, &result);
        let recorded = self.events(ticket.id)?;
        let flakes: Vec<String> = flakes
            .into_iter()
            .filter(|test| {
                !recorded.iter().any(|event| {
                    matches!(event, Event::FlakeSeen { test: seen, job: by, .. }
                        if seen == test && *by == Some(job))
                })
            })
            .collect();
        if !flakes.is_empty() {
            self.flakes_seen(ticket, &commit, &flakes, Seen::Local(job), None)?;
        }
        // The repo's `flake = fail`: a test that passed its rerun is a failed
        // test beside those that failed it too, whether or not another test
        // failed its rerun.
        if self.settings().flake() == FlakePolicy::Fail {
            fail_flaky(&mut result);
        }
        let short = &commit.0[..commit.0.len().min(7)];
        // The check ran with a lane token its runner lost in yard's own
        // restart, so it had no base run: it runs again once as a new job
        // with a fresh token, and a second loss parks (D-497-1).
        if matches!(
            &result.output,
            JobOutput::Check {
                token_lost: true,
                ..
            }
        ) {
            if !facts.token_lost.contains(&commit) {
                let event = Event::CheckLost {
                    job,
                    commit,
                    token_lost: true,
                };
                return Ok(self.append(ticket.id, &event)?);
            }
            return Err(Halt::Park(ParkReport {
                step: Step::Check,
                reason: ParkReason::JobFailed,
                seen: format!(
                    "the local check on {short} failed, and lost its lane token in a restart of \
                     yard twice in a row, so no base run could check its failed tests"
                ),
                logs: vec![result.log],
            }));
        }
        let mut reason = ParkReason::JobFailed;
        let seen = match CheckEnd::of(&exit) {
            CheckEnd::Passed | CheckEnd::Failed | CheckEnd::TimedOut => {
                return self.check_failed(ticket, facts, job, commit, result);
            }
            CheckEnd::Lost if facts.lost.iter().filter(|c| **c == commit).count() < LOST_CHECKS => {
                let event = Event::CheckLost {
                    job,
                    commit,
                    token_lost: false,
                };
                return Ok(self.append(ticket.id, &event)?);
            }
            CheckEnd::Lost => {
                // Every lost check is on the record, the one that parks too.
                let event = Event::CheckLost {
                    job,
                    commit: commit.clone(),
                    token_lost: false,
                };
                self.append(ticket.id, &event)?;
                reason = ParkReason::Environment;
                format!(
                    "the local check on {short} was lost {} times in a row, the last as \
                     `{exit}`: the host stopped it, or its wait for a build slot ran out \
                     (exit 75); no repair job started",
                    LOST_CHECKS + 1
                )
            }
            CheckEnd::NotRun(exit) if exit.is_empty() => {
                format!("the local check on {short} failed with no exit recorded")
            }
            CheckEnd::NotRun(exit) => {
                format!("the local check on {short} did not run to a result: {exit}")
            }
        };
        Err(Halt::Park(ParkReport {
            step: Step::Check,
            reason,
            seen,
            logs: vec![result.log],
        }))
    }

    /// The local check on `commit` failed. A branch that lacks main's head
    /// is stale: main is merged in and the check runs again before any
    /// repair or base verdict (D-241-1), unless the failure is a format or
    /// lint failure, or repeats one that failed on the head the merge of
    /// main `commit` is was made onto (t-1226): no merge fixes those. When the lane can repair
    /// it (a failed test the base does not share, or no test named), the head
    /// was made by a build or fix job, and that round has not used its
    /// repair, record `check.failed`: the next position sends the job back.
    /// Otherwise as [`Conductor::host_failure`]. A group's check is
    /// recorded and left to the group's end ([`super::group_check`]).
    pub(super) fn check_failed(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        job: JobId,
        commit: CommitSha,
        result: JobResult,
    ) -> Result<(), Halt> {
        let worktree = need(&facts.worktree, "a worktree")?;
        // A format or lint failure, or one that failed again on the merge of
        // main made for it, is the change's own: no merge of main fixes it,
        // so it goes on to the repair with none (t-1226).
        let log = read_report(&result.log);
        let failures = check_repeat::check_failures(&result.output, &log);
        let branch_text = check_repeat::no_merge_fixes(&failures);
        let local_fix_first = self.local_fix_first(ticket, &result.output, &log);
        // A check started under `fix_before_full_check` whose failure is the
        // branch's goes to the fix with main merged in and no full check
        // first, whether or not a merge could mend it.
        // `facts` predate a job this pass started, so its mark is read again.
        // A group judges its own in `group_check_failed`.
        let direct = !self.shape(ticket).pipeline.groups_check()
            && !mains_failure(ticket, &result.output, branch_text)
            && (facts.check_direct == Some(job)
                || self.folded(ticket.id)?.check_direct == Some(job));
        if direct {
            self.append(ticket.id, &Event::CheckToFix { job })?;
        }
        let no_merge = (!direct && (local_fix_first || branch_text))
            || !check_repeat::repeated(facts, &commit, &failures).is_empty()
            || check_repeat::unnamed_too_often(facts, &failures);
        let named = check_repeat::is_named(&failures);
        let recorded = {
            let (tests, running) = failure_of(&result.output);
            Event::CheckFailed {
                job,
                commit: commit.clone(),
                tests,
                running,
                log: result.log.clone(),
                named,
            }
        };
        if self.shape(ticket).pipeline.groups_check() {
            return self.group_check_failed(ticket, facts, recorded, failures, result);
        }
        if !no_merge
            && self.merge_main_recording(
                ticket.id,
                Step::Check,
                worktree,
                &commit,
                (Vec::new(), failures),
                Some(recorded.clone()),
                false,
            )?
        {
            return Ok(());
        }
        if local_fix_first
            && facts.head_job.is_none()
            && facts.main_merged_head.as_ref() == Some(&commit)
        {
            let grant = Event::CheckMergeRepairGranted { commit };
            self.store
                .append_held_all(self.held(ticket.id), &[row(&grant)?, row(&recorded)?])?;
            return Ok(());
        }
        // A merge of main (clean or repaired) that fails the check sends the
        // lane's last build or fix back once, whatever the failed tests do on the
        // base: the merge's own grant (D-241-1). With that spent it is the
        // repair failing: no second repair and no host ticket. Not for a scan
        // main fails too, unless the ticket is to fix main (t-1531).
        let mains_scan =
            check_repeat::main_fails_the_scan(&result.output) && !ticket.fixes_main && !branch_text;
        if facts.merge_grant && facts.head_job.is_some() && !facts.repaired && !mains_scan {
            let (tests, running) = failure_of(&result.output);
            let log = result.log;
            let event = Event::CheckFailed {
                job,
                commit,
                tests,
                running,
                log,
                named,
            };
            return Ok(self.append(ticket.id, &event)?);
        }
        // The check run again after a repair that changed nothing parks
        // when it fails: the repair said there was nothing to change, so
        // there is no second repair, and no host ticket. The park names the
        // failure the repair was sent, so a ruling can start the repair.
        if let Some(kind) = facts.repair_unchanged {
            return Err(Halt::Park(self.unchanged_park(facts, kind, result)));
        }
        // A check a ruling asked for (`answering`) is the one failure that
        // goes to the repair, on a repaired merge or a rerun too (D-239-2).
        // So is one `yard unpark --recheck` asked for on a head a build or
        // fix made: the host, not the change, failed the check before it.
        let ruled = facts.answering.is_some() || (facts.recheck && facts.head_job.is_some());
        if let Some(repair) = facts.repaired_merge.as_ref().filter(|_| !ruled) {
            return Err(Halt::Park(ParkReport {
                step: Step::Check,
                reason: ParkReason::MergeConflict,
                seen: format!(
                    "merging main {} conflicts in {}, and {REPAIRED_MERGE_FAILED}",
                    repair.main,
                    repair.files.join(", ")
                ),
                logs: vec![result.log],
            }));
        }
        // The rerun after an unpark of a repair that changed nothing parks
        // when it fails: no second repair, and no host ticket. The park
        // names the failure it reran, so a ruling can start the repair.
        if facts.rerun_unchanged && !ruled {
            let earlier = facts
                .rerun_failure
                .iter()
                .map(|failure| failure.log.clone());
            return Err(Halt::Park(ParkReport {
                step: Step::Check,
                reason: ParkReason::JobFailed,
                seen: self.check_failed_seen(&result.output, true),
                logs: std::iter::once(result.log).chain(earlier).collect(),
            }));
        }
        // The suspects are the failed tests and, for a check killed at its
        // timeout, the ones still running then. One the base does not fail
        // (or no test named) is the lane's to repair; a base run killed at
        // its own timeout is main hanging, whatever it names.
        let tests = match &result.output {
            JobOutput::Check {
                failed_on_base,
                base_timed_out,
                ..
            } => {
                let suspects = suspects(&result.output);
                let main_hangs = *base_timed_out;
                let ours = branch_text
                    || suspects.is_empty()
                    || suspects.iter().any(|test| !failed_on_base.contains(test));
                // A `--recheck` run that fails goes to the repair, whatever
                // the base says.
                let rechecked = facts.recheck && facts.head_job.is_some();
                let fixes_main_scan =
                    ticket.fixes_main && check_repeat::main_fails_the_scan(&result.output);
                ((ours && !main_hangs) || rechecked || (fixes_main_scan && !main_hangs))
                    .then(|| failure_of(&result.output))
            }
            _ => None,
        };
        // Every failed test fails on the base too, and a check of main's
        // `main_checks` is red (`local_main_read` says by which run): the failure is main's. No fix round or park: the ticket waits for
        // main, then merges it in and the check runs again (order.md,
        // section 4). The ticket marked to fix main is not held by its red.
        if tests.is_none()
            && !ticket.fixes_main
            && !suspects(&result.output).is_empty()
            && let Some(red) = self
                .local_main_read(ticket)?
                .0
                .filter(|red| !red.failed.is_empty())
        {
            let tests = suspects(&result.output);
            let event = self.check_main_red(ticket, job, commit, red.what(), tests)?;
            return Ok(self.append(ticket.id, &event)?);
        }
        match tests {
            Some((tests, running)) if ruled || (facts.head_job.is_some() && !facts.repaired) => {
                let log = result.log;
                let event = Event::CheckFailed {
                    job,
                    commit,
                    tests,
                    running,
                    log,
                    named,
                };
                Ok(self.append(ticket.id, &event)?)
            }
            // A head no build or fix made (a merge of main, at the CI wait
            // too) has no job to send back unasked: the failure is recorded,
            // so a ruling on the park starts a fix job carrying it, and the
            // ticket parks (t-711).
            Some((tests, running)) if facts.head_job.is_none() && !facts.repaired => {
                let seen = self.check_failed_seen(&result.output, false);
                let log = result.log;
                let event = Event::CheckFailed {
                    job,
                    commit,
                    tests,
                    running,
                    log: log.clone(),
                    named,
                };
                self.append(ticket.id, &event)?;
                Err(Halt::Park(ParkReport {
                    step: Step::Check,
                    reason: ParkReason::JobFailed,
                    seen,
                    logs: vec![log],
                }))
            }
            Some(_) if branch_text && facts.repaired => Err(Halt::Park(ParkReport {
                step: Step::Check,
                reason: ParkReason::JobFailed,
                seen: self.check_failed_seen(&result.output, true),
                logs: vec![result.log],
            })),
            _ => self.host_failure(ticket, job, commit, result, facts.repaired),
        }
    }

    /// The park of a check that failed again after the `kind` job it was
    /// sent to changed nothing.
    pub(super) fn unchanged_park(
        &self,
        facts: &Facts,
        kind: JobKind,
        result: JobResult,
    ) -> ParkReport {
        let timed_out_again = matches!(&result.output,
            JobOutput::Check { exit, .. } if CheckEnd::of(exit) == CheckEnd::TimedOut);
        let earlier = facts
            .rerun_failure
            .iter()
            .map(|failure| failure.log.clone());
        ParkReport {
            step: Step::Check,
            reason: ParkReason::JobFailed,
            seen: match timed_out_again {
                true => format!(
                    "the {kind} job sent back to repair the failed local check changed \
                     nothing, and {}",
                    self.check_failed_seen(&result.output, true)
                ),
                false => format!(
                    "the {kind} job sent back to repair the failed local check changed \
                     nothing, and the check run again failed"
                ),
            },
            logs: std::iter::once(result.log).chain(earlier).collect(),
        }
    }
}

/// The old-form list (`quarantine.txt`, a line a test and its ticket) among
/// the files of `yard/scripts`; none when the file is not there.
fn old_list_in(files: &[DirFile]) -> Vec<(String, TicketId)> {
    let (_, name) = OLD_QUARANTINE_LIST;
    let text = files.iter().find(|(file, _)| file == name);
    text.map(|(_, text)| old_quarantine_lines(text))
        .unwrap_or_default()
}

/// The `(test, ticket)` of each entry file of the quarantine directory: the
/// file's name is the test and its first line the ticket. `README` and an
/// entry whose first line is no ticket id are skipped.
pub(super) fn quarantine_entries(entries: &[DirFile]) -> Vec<(String, TicketId)> {
    entries
        .iter()
        .filter(|(name, _)| name != "README")
        .filter_map(|(name, text)| {
            let ticket = text.lines().next()?.trim().parse().ok()?;
            Some((name.clone(), ticket))
        })
        .collect()
}

/// The `(test, ticket)` of each line of the old quarantine file: blank lines,
/// `#` comments and a line with no ticket id after its test are skipped.
fn old_quarantine_lines(text: &str) -> Vec<(String, TicketId)> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let test = words.next()?;
            let ticket = words.next()?.parse().ok()?;
            Some((test.to_string(), ticket))
        })
        .collect()
}

/// Whether a failed check is main's to mend and not the fix's: the base hangs,
/// or fails everything that did.
pub(super) fn mains_failure(ticket: &Ticket, output: &JobOutput, branch_text: bool) -> bool {
    let JobOutput::Check {
        failed_on_base,
        base_timed_out,
        ..
    } = output
    else {
        return false;
    };
    let suspects = suspects(output);
    !ticket.fixes_main
        && (*base_timed_out
            || (!branch_text
                && !suspects.is_empty()
                && suspects.iter().all(|test| failed_on_base.contains(test))))
}
