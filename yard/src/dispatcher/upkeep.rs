//! Chores the tick does besides launching: triage, grouping CI failures,
//! activations, session logs, deleting old spans and saves, and
//! syncing issues.

use super::*;
use crate::types::CommitSha;

/// How long past the job timeout an edit job's finish may hold its claim
/// before another takes it up: the gate has the job timeout, the push and
/// removal this.
const EDIT_FINISH_MARGIN_MS: i64 = 10 * 60_000;

impl Dispatcher {
    /// Forget current automation state, retaining tickets and their work.
    pub(super) fn clear_access_only(&mut self) -> Result<(), StoreError> {
        let repos: BTreeSet<_> = self
            .config
            .repos
            .iter()
            .filter(|(_, settings)| settings.access_only)
            .map(|(repo, _)| repo.clone())
            .collect();
        let tickets: BTreeSet<_> = self
            .store
            .open_tickets()?
            .into_iter()
            .filter(|ticket| repos.contains(&ticket.repo))
            .map(|ticket| ticket.id)
            .collect();
        for open in self.store.open_conditions()? {
            let names_repo = repos.iter().any(|repo| {
                open.name.split_once(':').is_some_and(|(_, tail)| {
                    tail == repo
                        || tail
                            .strip_prefix(repo.as_str())
                            .is_some_and(|rest| rest.starts_with(':'))
                })
            });
            let names_ticket = tickets.iter().any(|ticket| {
                open.name
                    .split_once(':')
                    .is_some_and(|(_, tail)| tail == ticket.to_string())
            });
            if names_repo || names_ticket {
                self.store.condition_close(&open.name)?;
            } else {
                for ticket in open
                    .tickets
                    .iter()
                    .filter(|ticket| tickets.contains(ticket))
                {
                    self.store.condition_release(&open.name, *ticket)?;
                }
            }
        }
        for repo in &repos {
            self.store.end_repo_alerts(repo, "repo is access_only")?;
            self.store.set_main_failed(repo, None)?;
            self.store.close_red_main(repo, 0)?;
            self.last_poll.remove(repo);
            self.hand_reads.remove(repo);
            self.quarantine_reads.remove(repo);
        }
        self.releases.last.retain(|repo, _| !repos.contains(repo));
        self.releases
            .jobs
            .retain(|(repo, _, _), _| !repos.contains(repo));
        let mut state = self.shared.lock();
        state.red.retain(|repo| !repos.contains(repo));
        state.held.retain(|repo, _| !repos.contains(repo));
        state.release.retain(|repo, _| !repos.contains(repo));
        Ok(())
    }

    /// Ask each bug's repo triage role (`Config::repo_triage`, D-741-1,
    /// D-1064-1)
    /// about the bugs the conductor filed that have no milestone after a day
    /// (`docs/design/order.md`, O8; D-531-1).
    pub(super) fn ask_triage(&self) {
        if let Err(error) = self.store.ask_triage() {
            eprintln!("yardd: asking triage about bugs with no milestone: {error}");
        }
    }

    /// Alert each repo's role once per window about a test failing on two
    /// or more of its tickets (`docs/design/pipeline.md`, "One failure on
    /// many tickets").
    pub(super) fn group_failures(&self) {
        for (name, repo) in &self.config.repos {
            if repo.access_only {
                continue;
            }
            let window = i64::try_from(repo.failure_group_hours)
                .unwrap_or(i64::MAX / 3_600_000)
                .saturating_mul(3_600_000);
            // An answer git cannot give leaves the older failure uncounted.
            let holds = |fix: &CommitSha, head: &CommitSha| {
                self.lanes
                    .head_holds(name, fix, head)
                    .unwrap_or_else(|error| {
                        eprintln!("yardd: asking whether {head} of {name} holds {fix}: {error}");
                        false
                    })
            };
            if let Err(error) = self.store.group_failures_with(name, window, &holds) {
                eprintln!("yardd: grouping {name}'s CI failures: {error}");
            }
        }
    }

    /// End and start activations (`docs/design/roles.md`, section 3) on
    /// yardd's local owner-side runner, regardless of lane worker connectivity.
    /// With no role that activates, still record the ends of the jobs the
    /// chief or an `owner` token ran, and of kept helpers (harness.md, section 1; t-1211).
    pub(super) fn activate(&mut self, progress: &TickRunning<'_>) {
        // Slot worktrees belong to their build hosts, independently of the
        // service host's connection or the current activation configuration.
        let remove = |host: &str, repo: &str, ticket| {
            self.lanes
                .remove_scratch_checkout(host, repo, ticket)
                .map_err(|error| error.to_string())
        };
        progress.step("sweeping slot helpers");
        for failure in crate::activations::sweep_slot_helpers(&self.store, &remove) {
            eprintln!("yardd: activations: {failure}");
        }
        progress.step("rechecking the alerts");
        if let Err(error) = self.recheck_watch() {
            eprintln!("yardd: rechecking alerts: {error}");
            return;
        }
        progress.step("starting role activations");
        let activating = !self.config.activating_roles().is_empty();
        let callers = || {
            self.store
                .running_caller_helpers()
                .is_ok_and(|running| !running.is_empty())
        };
        if !(activating || callers()) {
            return;
        }
        // A reload may have moved a role since this tick took its config: the
        // jobs would go to one account and their tokens to another.
        let Some(_accounts) = self.shared.admit_accounts(&self.config, &self.live) else {
            self.shared.wake.raise();
            return;
        };
        let result = self
            .lanes
            .activation_jobs()
            .map_err(|error| error.to_string())
            .and_then(|jobs| match activating {
                true => crate::activations::tick_on(&self.store, &self.config, &*jobs, &|host| {
                    (
                        super::hosts::role_host_now(&self.store, &self.config, &self.shared, host),
                        super::kinds::host_kind(&self.config, &self.shared, host),
                    )
                })
                .map(drop)
                .map_err(|error| error.to_string()),
                false => crate::activations::poll_caller_helpers(&self.store, &*jobs),
            });
        if let Err(error) = result {
            eprintln!("yardd: activations: {error}");
        }
    }

    /// Finish each edit job that ended (harness.md, Edit mode; t-1211): its
    /// gate, the push of `job/<id>` and the worktree's removal, each on its
    /// own thread, since a gate may build for as long as a job may run. A
    /// claim this run of yardd did not make, or older than the job timeout
    /// and a margin, is taken again: the thread that held it is gone.
    pub(super) fn finish_edits(&self) {
        let now = self.clock.now().0;
        let margin = i64::try_from(self.config.job_timeout().as_millis())
            .unwrap_or(i64::MAX / 2)
            .saturating_add(EDIT_FINISH_MARGIN_MS);
        let stale_before = self.started_at.max(now.saturating_sub(margin));
        let claimed = match self.store.claim_ended_edits(stale_before) {
            Ok(claimed) => claimed,
            Err(error) => {
                eprintln!("yardd: claiming the edit jobs that ended: {error}");
                return;
            }
        };
        // A result recorded whose worktree was not removed: a restart came
        // between the two, or the removal failed.
        match self.store.claim_unremoved_edits(stale_before) {
            Ok(left) => {
                for (id, edit) in left {
                    match self.lanes.edit_git(&edit.repo) {
                        Ok(git) => {
                            crate::activations::remove_edit_worktree(&self.store, &*git, id, &edit)
                        }
                        Err(error) => {
                            eprintln!("yardd: removing edit job {}'s worktree: {error}", id.0)
                        }
                    }
                }
            }
            Err(error) => eprintln!("yardd: claiming edit worktrees to remove: {error}"),
        }
        for (id, edit) in claimed {
            let config = self.config.clone();
            let lanes = self.lanes.clone();
            let clock = self.clock.clone();
            let work = self.shared.work.clone();
            let spawned = std::thread::Builder::new()
                .name(format!("edit-job-{}", id.0))
                .spawn(move || {
                    let _cpu = work.cpu_span("edit job finish");
                    let finished = Store::open(&config.database, clock)
                        .map_err(|error| error.to_string())
                        .and_then(|store| {
                            let git = lanes
                                .edit_git(&edit.repo)
                                .map_err(|error| error.to_string())?;
                            crate::activations::finish_edit(&store, &config, &*git, id, &edit)
                        });
                    if let Err(error) = finished {
                        eprintln!("yardd: finishing edit job {}: {error}", id.0);
                    }
                });
            if let Err(error) = spawned {
                eprintln!("yardd: finishing edit job {}: {error}", id.0);
            }
        }
    }

    /// The session log (`docs/design/harness.md`, section 3) of the jobs
    /// this host ran itself: the new events of each, as a worker sends a
    /// lane host's. Then the events past `[session_log] keep_days` go.
    /// A job directory of a closed ticket, merged or not, goes once its
    /// job has ended and its log is stored whole (D21): one not yet whole
    /// stays for a later tick, and a parked ticket is open, so its
    /// directories stay.
    pub(super) fn keep_session_log(&self) {
        let state = &self.config.jobs.state;
        let mut closed = HashMap::new();
        if let Ok(dirs) = std::fs::read_dir(state) {
            for dir in dirs.flatten() {
                let key = dir.file_name().to_string_lossy().into_owned();
                let path = dir.path();
                if path.join("runner").is_file() {
                    // The role's home is accessible only through its runner.
                    continue;
                }
                let known_whole = self.whole_local_logs.borrow().contains(&path);
                let whole = if known_whole {
                    true
                } else {
                    match self.read_local_log(&key, &path) {
                        Ok(whole) => whole,
                        Err(error) => {
                            eprintln!("yardd: storing the session log of {key}: {error}");
                            continue;
                        }
                    }
                };
                if whole && !known_whole {
                    if let Err(error) = self.store.complete_session_log(&key) {
                        eprintln!("yardd: recording the whole session log of {key}: {error}");
                        continue;
                    }
                    self.whole_local_logs.borrow_mut().insert(path.clone());
                }
                let mut ticket_closed = || {
                    crate::worker::key_ticket(&key).is_some_and(|ticket| {
                        *closed
                            .entry(ticket.to_string())
                            .or_insert_with(|| self.ticket_closed(&key))
                    })
                };
                if whole && ticket_closed() && !path.join("outputs").exists() {
                    match std::fs::remove_dir_all(&path) {
                        Ok(()) => {
                            self.whole_local_logs.borrow_mut().remove(&path);
                        }
                        Err(error) => eprintln!("yardd: removing the job directory {key}: {error}"),
                    }
                }
                if whole {
                    self.log_read.borrow_mut().remove(&key);
                }
            }
        }
        // Evaluate missing logs only after local jobs have their completion receipts.
        self.keep_role_logs();
        let now = self.clock.monotonic();
        if self
            .last_session_prune
            .get()
            .is_none_or(|last| now >= last + Duration::from_secs(86_400))
        {
            match self
                .store
                .prune_session_log(self.config.session_log.keep_days)
            {
                Ok(_) => self.last_session_prune.set(Some(now)),
                Err(error) => eprintln!("yardd: deleting old session log events: {error}"),
            }
        }
    }

    /// Whether `key` names a job of a closed ticket.
    fn ticket_closed(&self, key: &str) -> bool {
        crate::worker::key_ticket(key)
            .and_then(|ticket| ticket.strip_prefix("t-")?.parse().ok())
            .and_then(|id| self.store.ticket(TicketId(id)).ok())
            .is_some_and(|ticket| ticket.state == crate::store::TicketState::Closed)
    }

    /// Store the events of the job in `dir` past those stored, unless its
    /// run has ended and so is whole. Returns whether the log is whole: the
    /// job has ended and no event of it is left unstored.
    fn read_local_log(&self, key: &str, dir: &std::path::Path) -> Result<bool, String> {
        let ended = dir.join("exit").is_file();
        let path = dir.join(crate::ports::job_runner::builtin::EVENTS);
        if !path.is_file() || crate::worker::key_kind(key).is_none() {
            // No log to store; a job that wrote none is whole once it ended.
            return Ok(ended && !path.is_file());
        }
        let run = self.store.session_run(key).map_err(|e| e.to_string())?;
        if run.as_ref().is_some_and(|run| run.ended_at.is_some()) {
            return Ok(ended);
        }
        let mut next = self.store.log_next(key).map_err(|e| e.to_string())?;
        // Where line `next` starts, when an earlier pass read up to it: the
        // lines stored already are then not read again.
        let length = std::fs::metadata(&path).map_err(|e| e.to_string())?.len();
        let (mut at, mut skip) = match self.log_read.borrow().get(key) {
            Some(&(line, at)) if line == next && at <= length => (at, 0),
            _ => (0, next),
        };
        loop {
            let (lines, eof, end) = crate::ports::job_runner::builtin::read_events_at(
                dir,
                at,
                skip,
                crate::worker::LOG_BATCH,
            )
            .map_err(|e| e.to_string())?;
            if lines.is_empty() {
                return Ok(ended);
            }
            let expected = next + lines.len() as u64;
            next = self
                .store
                .log_append(key, next, &lines)
                .map_err(|e| e.to_string())?;
            if next != expected {
                // Another writer stored lines meanwhile: the next pass finds
                // its place by line.
                return Ok(false);
            }
            (at, skip) = (end, 0);
            self.log_read
                .borrow_mut()
                .insert(key.to_string(), (next, at));
            if eof {
                return Ok(ended);
            }
        }
    }

    /// At startup and daily, remove outputs of jobs past the configured age.
    pub(super) fn delete_old_outputs(&mut self, now: Timestamp) {
        let day = Duration::from_secs(86_400);
        let since = self.clock.monotonic();
        if self
            .last_output_delete
            .is_some_and(|last| since < last + day)
        {
            return;
        }
        let keep_ms = self.config.jobs.output_keep_days.saturating_mul(86_400_000);
        let before = Timestamp(
            now.0
                .saturating_sub(i64::try_from(keep_ms).unwrap_or(i64::MAX)),
        );
        let keys = match self.store.jobs_ended_before(before) {
            Ok(keys) => keys,
            Err(error) => {
                eprintln!("yardd: listing old job outputs: {error}");
                return;
            }
        };
        let mut failed = false;
        for key in keys {
            if !crate::ports::job_runner::live::outputs::safe_output_name(&key) {
                continue;
            }
            let job_dir = self.config.jobs.state.join(&key);
            let local_manifest = job_dir.join(crate::ports::job_runner::live::outputs::MANIFEST);
            let has_local_outputs = std::fs::symlink_metadata(&local_manifest).is_ok();
            let mut local_remove_failed = false;
            for name in [
                "outputs",
                "out",
                crate::ports::job_runner::live::outputs::MANIFEST,
            ] {
                if name != "outputs"
                    && (!has_local_outputs || (name != "out" && local_remove_failed))
                {
                    continue;
                }
                let path = job_dir.join(name);
                let result = if name == crate::ports::job_runner::live::outputs::MANIFEST {
                    std::fs::remove_file(path)
                } else {
                    std::fs::remove_dir_all(path)
                };
                if let Err(error) = result
                    && error.kind() != std::io::ErrorKind::NotFound
                {
                    eprintln!("yardd: removing outputs of {key}: {error}");
                    if name == "out" {
                        local_remove_failed = true;
                    }
                    failed = true;
                }
            }
        }
        if !failed {
            self.last_output_delete = Some(since);
        }
    }

    /// Once a day, delete the closed rows of `condition_spans`,
    /// `ticket_waits` and `ticket_blocks` older than `[store] wait_days` and
    /// move each report's cut forward (D-158-1, worker.md section 6b, parks.md
    /// section 5a), and the rows of `github_calls` older than
    /// `[store] github_call_days` (D21).
    pub(super) fn delete_old_spans(&mut self, now: Timestamp) {
        let day = Duration::from_secs(24 * 60 * 60);
        let since = self.clock.monotonic();
        if self.last_span_delete.is_some_and(|last| since < last + day) {
            return;
        }
        let kept = day * self.config.store.wait_days;
        let before = Timestamp(now.0.saturating_sub(kept.as_millis() as i64));
        let pruned = self
            .store
            .prune_condition_spans(before)
            .and_then(|_| self.store.prune_waits(before))
            .and_then(|_| self.store.prune_blocks(before))
            .and_then(|_| {
                let kept = day * self.config.store.github_call_days;
                let before = Timestamp(now.0.saturating_sub(kept.as_millis() as i64));
                self.store.prune_github_calls(before)
            });
        match pruned {
            Ok(_) => self.last_span_delete = Some(since),
            Err(error) => eprintln!("yardd: deleting old wait spans: {error}"),
        }
    }

    /// Delete saved refs after 30 days, retrying failures. A reopened ticket
    /// closed without another completion event may wait until the next start.
    pub(super) fn delete_old_saves(&mut self, now: Timestamp) {
        let before = Timestamp(now.0.saturating_sub(SAVED_WORK_KEPT.as_millis() as i64));
        let read = || -> Result<BTreeSet<TicketId>, StoreError> {
            let mut tickets: BTreeSet<_> = match self.saves_before {
                Some(after) => self.store.closed_saves_between(after, before)?,
                None => self.store.closed_saves_before(before)?,
            }
            .into_iter()
            .collect();
            for &id in &self.saves_failed {
                if self.store.closed_save_due(id, before)? {
                    tickets.insert(id);
                }
            }
            Ok(tickets)
        };
        let tickets = match read() {
            Ok(tickets) => tickets,
            Err(error) => {
                eprintln!("yardd: reading saved work to delete: {error}");
                return;
            }
        };
        self.saves_before = Some(before);
        self.saves_failed.clear();
        for ticket in tickets {
            if self
                .store
                .ticket(ticket)
                .ok()
                .and_then(|ticket| self.config.repos.get(&ticket.repo))
                .is_some_and(|repo| repo.access_only)
            {
                self.saves_failed.insert(ticket);
                continue;
            }
            let deleted = self
                .lanes
                .delete_closed(ticket)
                .map_err(|e| e.to_string())
                .and_then(|()| {
                    let event = Event::CloseSavedDeleted {
                        reference: crate::ports::git::closed_ref(ticket),
                    };
                    let (name, payload) = event.to_row().map_err(|e| e.to_string())?;
                    self.store
                        .append_event(ticket, &name, &payload)
                        .map(|_| ())
                        .map_err(|e| e.to_string())
                });
            if let Err(error) = deleted {
                eprintln!("yardd: deleting {ticket}'s saved work: {error}");
                self.saves_failed.insert(ticket);
            }
        }
    }

    /// Sync each repo's issues and tickets, polling the issues every
    /// `[github] issue_poll_secs` (`docs/design/move.md`, section 5). A
    /// poll that fails is tried again when the next one is due. While
    /// launching is paused, globally or for the repo, nothing is polled there, so no ticket is made from an
    /// issue before the switch's import maps it (INSTALL.md, "The switch");
    /// the first poll after a resume reads what changed since the last. A poll
    /// running when the pause is set stops at its next issue, and an import
    /// waits for it to have stopped ([`Shared::polling`]).
    ///
    /// Each repo's sync runs on a thread of its own, one at a time, so a
    /// long one holds no launch; a repo still syncing is left to it.
    pub(super) fn sync_issues(&mut self) {
        self.syncs.retain(|_, sync| !sync.is_finished());
        // No `[github]`, so no repo to read either.
        let Some(github) = &self.config.github else {
            return;
        };
        let every = Duration::from_secs(github.issue_poll_secs);
        let now = self.clock.monotonic();
        // A repo paused on its own is not polled either; others are
        // (settings.md, "A pause for one repo").
        for (repo, settings) in &self.config.repos {
            if settings.access_only {
                continue;
            }
            if self.syncs.contains_key(repo) {
                continue;
            }
            let paused = self.shared.lock().launch_paused(repo);
            let poll = !paused
                && self
                    .last_poll
                    .get(repo)
                    .is_none_or(|last| now >= *last + every);
            if poll {
                self.last_poll.insert(repo.clone(), now);
            }
            let (lanes, shared, name) = (self.lanes.clone(), self.shared.clone(), repo.clone());
            let sync = crate::service::named_thread("issue-sync", move || {
                let _cpu = shared.work.cpu_span("issue sync");
                if let Err(error) = lanes.sync_issues(&name, poll, &shared) {
                    eprintln!("yardd: syncing the issues of {name}: {error}");
                }
            });
            self.syncs.insert(repo.clone(), sync);
        }
    }
}
