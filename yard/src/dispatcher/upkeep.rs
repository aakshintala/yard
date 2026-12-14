//! Chores the tick does besides launching: triage, activations, summaries,
//! session logs, deleting old spans and saves, and syncing issues.

use super::*;

impl Dispatcher {
    /// Ask `[console] triage` about the bugs the conductor filed that have
    /// no milestone after a day (`docs/design/order.md`, O8; D-531-1).
    pub(super) fn ask_triage(&self) {
        if let Err(error) = self.store.ask_triage(self.config.triage()) {
            eprintln!("yardd: asking triage about bugs with no milestone: {error}");
        }
    }

    /// End and start activations (`docs/design/roles.md`, section 3) on
    /// `[service] host`'s job runner, while that host is connected.
    pub(super) fn activate(&self) {
        let host = &self.config.service.host;
        if self.config.activating_roles().is_empty() || !connected(&self.config, &self.shared, host)
        {
            return;
        }
        let result = self
            .lanes
            .activation_jobs()
            .map_err(|error| error.to_string())
            .and_then(|jobs| {
                crate::activations::tick(&self.store, &self.config, &*jobs)
                    .map_err(|error| error.to_string())
            });
        if let Err(error) = result {
            eprintln!("yardd: activations: {error}");
        }
    }

    /// Start, stop and end the console's summary jobs (`docs/design/
    /// console-api.md`, Summarise) on `[service] host`'s job runner, while
    /// that host is connected and a job is queued or running.
    pub(super) fn summarise(&self) {
        let host = &self.config.service.host;
        match self.store.live_summary_jobs() {
            Ok(live) if live.is_empty() => return,
            Ok(_) => {}
            Err(error) => {
                eprintln!("yardd: summaries: {error}");
                return;
            }
        }
        if !connected(&self.config, &self.shared, host) {
            let now = self.clock.now().0;
            crate::summaries::host_down(&self.store, &self.config, &self.shared, now);
            return;
        }
        let result = self
            .lanes
            .activation_jobs()
            .map_err(|error| error.to_string())
            .and_then(|jobs| {
                crate::summaries::tick(&self.store, &self.config, &*jobs)
                    .map_err(|error| error.to_string())
            });
        if let Err(error) = result {
            eprintln!("yardd: summaries: {error}");
        }
    }

    /// The session log (`docs/design/harness.md`, section 3) of the jobs
    /// this host ran itself: the new events of each, as a worker sends a
    /// lane host's. Then the events past `[session_log] keep_days` go.
    pub(super) fn keep_session_log(&self) {
        let state = &self.config.jobs.state;
        if let Ok(dirs) = std::fs::read_dir(state) {
            for dir in dirs.flatten() {
                let key = dir.file_name().to_string_lossy().into_owned();
                if let Err(error) = self.read_local_log(&key, &dir.path()) {
                    eprintln!("yardd: storing the session log of {key}: {error}");
                }
            }
        }
        if let Err(error) = self
            .store
            .prune_session_log(self.config.session_log.keep_days)
        {
            eprintln!("yardd: deleting old session log events: {error}");
        }
    }

    /// Store the events of the job in `dir` past those stored, unless its
    /// run has ended and so is whole.
    fn read_local_log(&self, key: &str, dir: &std::path::Path) -> Result<(), String> {
        let path = dir.join(crate::ports::job_runner::builtin::EVENTS);
        if !path.is_file() || crate::worker::key_kind(key).is_none() {
            return Ok(());
        }
        let run = self.store.session_run(key).map_err(|e| e.to_string())?;
        if run.as_ref().is_some_and(|run| run.ended_at.is_some()) {
            return Ok(());
        }
        let mut next = self.store.log_next(key).map_err(|e| e.to_string())?;
        loop {
            let (lines, eof) =
                crate::ports::job_runner::builtin::read_events(dir, next, crate::worker::LOG_BATCH)
                    .map_err(|e| e.to_string())?;
            if lines.is_empty() {
                return Ok(());
            }
            next = self
                .store
                .log_append(key, next, &lines)
                .map_err(|e| e.to_string())?;
            if eof {
                return Ok(());
            }
        }
    }

    /// Once a day, delete the closed rows of `condition_spans`,
    /// `ticket_waits` and `ticket_blocks` older than `[store] wait_days` and
    /// move each report's cut forward (D-158-1, worker.md section 6b, parks.md
    /// section 5a).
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
            .and_then(|_| self.store.prune_blocks(before));
        match pruned {
            Ok(_) => self.last_span_delete = Some(since),
            Err(error) => eprintln!("yardd: deleting old wait spans: {error}"),
        }
    }

    /// Delete the refs closes saved unmerged work to, 30 days after each
    /// close, and record each deletion. One that fails is tried next tick.
    pub(super) fn delete_old_saves(&self, now: Timestamp) {
        let before = Timestamp(now.0.saturating_sub(SAVED_WORK_KEPT.as_millis() as i64));
        let tickets = match self.store.closed_saves_before(before) {
            Ok(tickets) => tickets,
            Err(error) => {
                eprintln!("yardd: reading saved work to delete: {error}");
                return;
            }
        };
        for ticket in tickets {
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
            }
        }
    }

    /// Sync each repo's issues and tickets, polling the issues every
    /// `[github] issue_poll_secs` (`docs/design/move.md`, section 5). A
    /// poll that fails is tried again when the next one is due. While
    /// launching is paused nothing is polled, so no ticket is made from an
    /// issue before the switch's import maps it (INSTALL.md, "The switch");
    /// the first poll after a resume reads what changed since the last.
    pub(super) fn sync_issues(&mut self) {
        let every = Duration::from_secs(self.config.github.issue_poll_secs);
        let now = self.clock.monotonic();
        let paused = self.shared.lock().paused;
        for repo in self.config.repos.keys() {
            let poll = !paused
                && self
                    .last_poll
                    .get(repo)
                    .is_none_or(|last| now >= *last + every);
            if poll {
                self.last_poll.insert(repo.clone(), now);
            }
            if let Err(error) = self.lanes.sync_issues(repo, poll) {
                eprintln!("yardd: syncing the issues of {repo}: {error}");
            }
        }
    }
}
