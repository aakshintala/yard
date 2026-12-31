//! Reading main's CI for each repo and keeping its colour in the store.

use super::*;
use std::sync::mpsc::{self, Receiver, TryRecvError};

pub(super) struct ReadState {
    branch: String,
    last_start: Option<Duration>,
    reading: Option<crate::ports::github::MainReading>,
    pending: Option<Receiver<crate::ports::github::MainReading>>,
    first: bool,
}

impl Dispatcher {
    /// Wait for fake reads in tests that exercise the effects of an answer.
    #[cfg(test)]
    pub(super) fn finish_main_reads(&self) {
        let mut pending = false;
        for state in self.main_reads.borrow_mut().values_mut() {
            if state.pending.is_some() {
                state.first = true;
                pending = true;
            }
        }
        if pending {
            self.read_main();
        }
    }

    /// Keep a fake main read pending until its sender is dropped. This lets a
    /// test exercise the stale-answer path without depending on scheduling.
    #[cfg(test)]
    pub(super) fn force_pending_main_reads(
        &self,
    ) -> Vec<mpsc::Sender<crate::ports::github::MainReading>> {
        let mut senders = Vec::new();
        for state in self.main_reads.borrow_mut().values_mut() {
            let (send, recv) = mpsc::channel();
            state.pending = Some(recv);
            state.first = false;
            senders.push(send);
        }
        senders
    }

    #[cfg(test)]
    pub(super) fn force_first_main_reads(&self) {
        for state in self.main_reads.borrow_mut().values_mut() {
            state.last_start = None;
            state.pending = None;
            state.first = true;
        }
    }

    /// Wait for one fake read without applying it, so the next tick takes it.
    #[cfg(test)]
    pub(super) fn await_main_read(&self, repo: &str) {
        let mut states = self.main_reads.borrow_mut();
        let state = states.get_mut(repo).expect("configured repo");
        if let Some(pending) = state.pending.take() {
            let result = pending.recv();
            let (send, recv) = mpsc::channel();
            if let Ok(reading) = result {
                let _ = send.send(reading);
            }
            state.pending = Some(recv);
        }
    }

    #[cfg(test)]
    pub(super) fn finish_main_read(&self, repo: &str) {
        let pending = {
            let mut states = self.main_reads.borrow_mut();
            let state = states.get_mut(repo).expect("configured repo");
            if state.pending.is_some() {
                state.first = true;
                true
            } else {
                false
            }
        };
        if pending {
            self.read_main();
        }
    }

    /// Mark each repo whose main is red, and record each change between red
    /// and green in the store. A repo whose CI is pending or cannot be read
    /// keeps what it had.
    pub(super) fn read_main(&self) {
        let mut states = self.main_reads.borrow_mut();
        states.retain(|repo, _| {
            self.config
                .repos
                .get(repo)
                .is_some_and(|settings| !settings.access_only)
        });
        // Start every due read before waiting for any first read.
        for (repo, settings) in &self.config.repos {
            if settings.access_only {
                let mut shared = self.shared.lock();
                shared.red.remove(repo);
                shared.held.remove(repo);
                drop(shared);
                if let Err(error) = self.store.condition_close(&format!("main:{repo}")) {
                    eprintln!("yardd: closing main condition of {repo}: {error}");
                }
                continue;
            }
            let state = states.entry(repo.clone()).or_insert_with(|| ReadState {
                branch: settings.base_branch.clone(),
                last_start: None,
                reading: None,
                pending: None,
                first: true,
            });
            if state.branch != settings.base_branch {
                state.branch = settings.base_branch.clone();
                state.last_start = None;
                state.pending = None;
                state.reading = None;
                // The repo has already had its startup barrier.
                state.first = false;
            }
            let now = self.clock.monotonic();
            if state.pending.is_none()
                && state
                    .last_start
                    .is_none_or(|last| now >= last + Duration::from_secs(60))
            {
                state.last_start = Some(now);
                let lanes = self.lanes.clone();
                let work = self.shared.work.clone();
                let name = repo.clone();
                let (send, recv) = mpsc::channel();
                match std::thread::Builder::new()
                    .name("main-ci".into())
                    .spawn(move || {
                        let _cpu = work.cpu_span("main CI read");
                        let _ = send.send(lanes.main_reading(&name));
                    }) {
                    Ok(_) => state.pending = Some(recv),
                    Err(error) => {
                        eprintln!("yardd: starting main read of {repo}: {error}");
                        state.first = false;
                    }
                }
            }
        }
        for (repo, state) in states.iter_mut() {
            let mut fresh = false;
            if let Some(pending) = &state.pending {
                let result = if state.first {
                    pending.recv().map_err(|_| TryRecvError::Disconnected)
                } else {
                    pending.try_recv()
                };
                match result {
                    Ok(reading) => {
                        state.reading = Some(reading);
                        state.pending = None;
                        state.first = false;
                        fresh = true;
                    }
                    Err(TryRecvError::Disconnected) => {
                        eprintln!("yardd: main read of {repo} ended without an answer");
                        state.pending = None;
                        state.first = false;
                    }
                    Err(TryRecvError::Empty) => {}
                }
            }
            let Some(reading) = state.reading.clone() else {
                continue;
            };
            self.alert_finished_main(repo, &reading.finished);
            let ci = reading.ci.clone();
            if fresh && ci.is_ok() {
                self.main_answered(repo);
            }
            let finished = matches!(ci, Ok(BaseCi::Red));
            let red = match ci {
                Ok(BaseCi::Red) => match self.counted_red(repo, false, &reading.failed) {
                    Some(red) => red,
                    None => continue,
                },
                Ok(BaseCi::Green) => false,
                // A check still running is not red (#164), but one that has
                // failed already is read: a counted failure makes main red.
                // With no failed check read, main keeps what it had.
                Ok(BaseCi::Pending) => match self.counted_red(repo, true, &reading.failed) {
                    Some(red) => red,
                    None => continue,
                },
                Err(error) => {
                    eprintln!("yardd: reading main of {repo}: {error}");
                    continue;
                }
            };
            let held = match red {
                true => {
                    self.shared.lock().red.insert(repo.clone());
                    0
                }
                false => {
                    // Held merges and heads that waited on what fails on
                    // main both hold `main:<repo>`, closed below.
                    let waiting = match self.store.open_conditions() {
                        Ok(open) => open
                            .iter()
                            .find(|open| open.name == format!("main:{repo}"))
                            .map_or(0, |open| open.tickets.len()),
                        Err(error) => {
                            eprintln!("yardd: reading the main:{repo} condition: {error}");
                            0
                        }
                    };
                    let mut state = self.shared.lock();
                    state.red.remove(repo);
                    waiting.max(state.held.get(repo).map_or(0, |held| held.len()))
                }
            };
            if let Err(error) = self.store.record_main(repo, red) {
                eprintln!("yardd: recording main of {repo}: {error}");
            }
            if let Err(error) = self.keep_main(repo, red, &reading.failed) {
                eprintln!("yardd: the main:{repo} condition: {error}");
            }
            // A finished push run that leaves main red files its fix
            // (pipeline.md section 5, "A red main files its fix").
            if red
                && finished
                && fresh
                && let Err(error) = self.file_main_fix(repo, &reading)
            {
                eprintln!("yardd: filing the fix of main of {repo}: {error}");
            }
            // Each read of a green main closes an open red-main thread for
            // it: the turn to green, and at startup one left open. The
            // count of held merges is forgotten only once the thread is
            // closed, so a failed close is retried with it.
            if !red {
                match self.store.close_red_main(repo, held) {
                    Ok(_) => {
                        self.shared.lock().held.remove(repo);
                    }
                    Err(error) => {
                        eprintln!("yardd: closing the red-main thread of {repo}: {error}");
                    }
                }
            }
        }
    }

    /// Whether main of `repo`, which GitHub reads as red, is red by the
    /// checks that count (`docs/design/repos.md`, section 4): a failed check
    /// among `main_checks`, or `required_checks` when that is empty. With
    /// both empty every check counts. `None` when the failed checks cannot
    /// be read: main keeps what it had. Outside failures are alerted by the
    /// separate finished-run read.
    ///
    /// With `pending`, GitHub reads main as still running checks: a repo
    /// that names none keeps what it had, as before, and one that does reads
    /// the checks that have failed. With none failed `None` keeps what main had.
    fn counted_red(
        &self,
        repo: &str,
        pending: bool,
        failed: &Result<Vec<crate::ports::github::Check>, crate::ports::PortError>,
    ) -> Option<bool> {
        let Some(settings) = self.config.repos.get(repo) else {
            return (!pending).then_some(true);
        };
        let required = settings.all_required_checks();
        let named = main_counted(&settings.main_checks, &required);
        if named.is_empty() {
            return (!pending).then_some(true);
        }
        let failed = match failed {
            Ok(failed) => failed,
            Err(error) => {
                eprintln!("yardd: reading main's failed checks of {repo}: {error}");
                return None;
            }
        };
        // An adapter that lists no failed check cannot say which failed: the
        // red read stands.
        if failed.is_empty() {
            return (!pending).then_some(true);
        }
        Some(failed.iter().any(|check| named.contains(&check.name)))
    }

    /// Outside failures are read from the latest finished run, not from
    /// the head whose checks decide main's colour.
    fn alert_finished_main(
        &self,
        repo: &str,
        runs: &Result<Vec<crate::ports::github::FinishedMainRun>, crate::ports::PortError>,
    ) {
        let Some(settings) = self.config.repos.get(repo) else {
            return;
        };
        let required = settings.all_required_checks();
        let named = main_counted(&settings.main_checks, &required);
        if named.is_empty() {
            return;
        }
        let runs = match runs {
            Ok(runs) => runs,
            Err(error) => {
                eprintln!("yardd: reading finished main run of {repo}: {error}");
                return;
            }
        };
        let day = self.store.today().date();
        for run in runs {
            for check in run
                .failed
                .iter()
                .filter(|check| !named.contains(&check.name))
            {
                // The news first (console-api.md, "First line"); the first line
                // up to the comma is the key that sends it once a day.
                // The names are cut so the first line stays within 140 bytes; the
                // body holds them whole.
                let key = format!(
                    "The check `{}` failed on main of {} on {day}",
                    cut_name(&check.name, 30),
                    cut_name(repo, 25)
                );
                let body = format!(
                    "{key}, but it does not make main red\n\nThe check `{}` failed on main of \
                 {repo} at commit {}. {}: {}. It is not in the repo's main_checks, so merges are not \
                 held for it.",
                    check.name,
                    run.commit.0,
                    if run.run.is_some() {
                        "The run"
                    } else {
                        "The check"
                    },
                    check.named()
                );
                for role in self.store.outside_main_roles(repo).names() {
                    if let Err(error) = self.store.alert_once(role, None, &key, &body) {
                        eprintln!("yardd: alerting {key}: {error}");
                    }
                }
            }
        }
    }

    /// Keep `main:<repo>` (`docs/design/parks.md`, section 1). It opens when
    /// a pass waits on the red main: a held merge (`HoldMerges`), or a head
    /// that waits on what fails on main (`main_red`), each holding it for
    /// its ticket. This closes it
    /// when main is green. While main is red it keeps main's failed checks,
    /// read once when main turns red and on every tick while the condition
    /// is open: the condition's alert names them, and so does a brief when
    /// no condition is open. A failed read keeps what was last read, and the
    /// alert waits for a read ([`Store::condition_alert`]).
    fn keep_main(
        &self,
        repo: &str,
        red: bool,
        failed: &Result<Vec<crate::ports::github::Check>, crate::ports::PortError>,
    ) -> Result<(), StoreError> {
        let name = format!("main:{repo}");
        if !red {
            self.store.set_main_failed(repo, None)?;
            self.store.condition_close(&name)?;
            return Ok(());
        }
        let open = self.is_open(&name)?;
        let known = self.store.main_failed(repo)?;
        if known.is_none() || open {
            match failed.clone() {
                Ok(mut failed) => {
                    // Only the checks that make main red.
                    if let Some(settings) = self.config.repos.get(repo) {
                        let required = settings.all_required_checks();
                        let named = main_counted(&settings.main_checks, &required);
                        if !named.is_empty() {
                            failed.retain(|check| named.contains(&check.name));
                        }
                    }
                    let detail = match failed.is_empty() {
                        true => "No failed check is listed.".to_string(),
                        false => format!(
                            "Failed: {}.",
                            failed
                                .iter()
                                .map(crate::ports::github::Check::named)
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                    };
                    self.store.set_main_failed(repo, Some(&detail))?;
                    if open {
                        self.store.condition_detail(&name, Some(&detail))?;
                    }
                    return Ok(());
                }
                Err(error) => {
                    eprintln!("yardd: reading main's failed checks of {repo}: {error}");
                }
            }
        }
        // The condition may have opened since the last read.
        if open && let Some(known) = known {
            self.store.condition_detail(&name, Some(&known))?;
        }
        Ok(())
    }

    /// A read of main answered, so GitHub answers for `repo`: `github` and
    /// `github:<repo>` that no ticket holds, as a failed read leaves them,
    /// close for a repo whose workflow runs are not read (no `release_hold`,
    /// no `alert_workflows`), as that read keeps them otherwise (t-904). One a
    /// ticket holds is that ticket's, closed by its pass or the sweep.
    fn main_answered(&self, repo: &str) {
        // A repo whose runs are read has that read keep both, and its
        // failure holds them open; `github` also stays while any repo's run
        // read may hold it.
        let reads_release = |repo: &str| {
            self.config
                .repos
                .get(repo)
                .is_some_and(|settings| settings.reads_runs())
        };
        if reads_release(repo) {
            return;
        }
        let mut names = vec![format!("github:{repo}")];
        if !self.config.repos.keys().any(|of| reads_release(of)) {
            names.push("github".to_string());
        }
        let held = match self.store.open_conditions() {
            Ok(open) => open,
            Err(error) => {
                eprintln!("yardd: reading the github conditions: {error}");
                return;
            }
        };
        for open in held.iter().filter(|open| names.contains(&open.name)) {
            if open.tickets.is_empty()
                && let Err(error) = self.store.condition_close(&open.name)
            {
                eprintln!("yardd: the {} condition: {error}", open.name);
            }
        }
    }

    /// A ticket that is closed or stopped waits on nothing, and the one
    /// marked as main's fix is not held by its red (unless an earlier-marked
    /// fix still holds its merge, which is a wait on main), nor one that admission
    /// now refuses for another reason (an open blocker, a manual hold; a
    /// requested close runs past both), nor one no longer marked for the
    /// host of a `host:<name>:harness` wait: release each such holder of
    /// every open condition, so a stop or a close by hand, which no pass follows,
    /// still lets a condition close (parks.md section 1: the last waiter to
    /// go closes it).
    pub(super) fn release_idle_holders(&self) -> Result<(), StoreError> {
        let closing = self.store.close_requested()?;
        for open in self.store.open_conditions()? {
            for id in open.tickets {
                let ticket = self.store.ticket(id)?;
                // A red release run holds as a red main does (order.md,
                // Amendment 2026-12-09).
                let main = open.name.starts_with("main:") || open.name.starts_with("release:");
                // A harness wait is the marked host's: a ticket no longer
                // marked for it waits on it no more (D-164-1).
                let unmarked = crate::store::harness_host(&open.name)
                    .is_some_and(|host| ticket.host_mark.as_deref() != Some(host));
                // A GitHub outage is held by a ticket whose wait is on
                // GitHub: one whose pass ended another way holds it no more
                // (t-904).
                let github_over = (open.name == "github" || open.name.starts_with("github:"))
                    && self
                        .store
                        .open_wait(id)?
                        .is_none_or(|wait| wait.reason != "github");
                let idle = ticket.state == TicketState::Closed
                    || github_over
                    || unmarked
                    || stopped(&self.store.lane_records(id)?).is_some()
                    || (main && ticket.fixes_main && !self.store.marked_earlier(&ticket)?)
                    || (main
                        && !closing.contains(&id)
                        && (self.store.is_held(id)?
                            || (!self.store.open_blockers(id)?.is_empty()
                                && !self.store.blocker_allows_pass(id)?)));
                if idle {
                    // A ticket let go of a harness wait needs a lane again,
                    // as one whose gap ended does (`end_harness_waits`).
                    if unmarked && ticket.state != TicketState::Closed {
                        resume_harness_wait(&self.store, &self.shared, &open.name, id)?;
                    } else {
                        self.store.condition_release(&open.name, id)?;
                    }
                }
            }
        }
        Ok(())
    }
}
