//! Tracking a pass's conditions and parks, and saving a job's work.

use crate::ticket_state::step::ParkReportHints;

use super::*;

/// The wait of a ticket the open blockers `by` keep from starting a job.
pub(super) fn blockers_wait(by: &[TicketId]) -> Wait {
    let by: Vec<String> = by.iter().map(ToString::to_string).collect();
    Wait::Blockers(format!("waiting for {}", by.join(", ")))
}

impl Conductor<'_> {
    /// Keep the wait conditions a pass sees (`docs/design/parks.md`, section
    /// 1; D-148-1). A ticket whose GitHub calls wait on an outage holds
    /// `github` (switchyard's) and `github:<repo>` (the owner's), each
    /// alerted once it has been open `[waits] alert_after_minutes`. One that
    /// has waited on one head's checks for `[waits] ci_minutes` holds
    /// `ci:<repo>` (the repo role's), alerted when it opens; one with a
    /// required check queued on its head holds `ci-queued:<repo>` (the
    /// owner's) from the pass that first saw it queued, once it has been
    /// queued `ci_minutes`. A pass past a condition releases it; the last
    /// release closes it, with a note when it had alerted. A wait on what
    /// fails on a red main holds `main:<repo>`. A host that is down and a
    /// red main are read by the dispatcher, not here.
    pub(super) fn track_conditions(
        &self,
        ticket: &Ticket,
        outcome: &Outcome,
        read: Option<PrRead>,
    ) -> Result<(), ConductorError> {
        let repo = &ticket.repo;
        if self.settings().access_only() {
            return Ok(());
        }
        let outages = ["github".to_string(), format!("github:{repo}")];
        let (checks, queued) = (format!("ci:{repo}"), format!("ci-queued:{repo}"));
        let waits = self.settings().waits();
        let now = self.store.now();
        let minutes = |since: Timestamp| u64::try_from(now.0 - since.0).unwrap_or(0) / 60_000;
        // A head that waits on what fails on main holds `main:<repo>`, as a
        // held merge does; the dispatcher closes it when main is green.
        if let Outcome::Wait {
            on: Wait::MainRed(_),
            ..
        } = outcome
        {
            self.store
                .condition_hold(&format!("main:{repo}"), ticket.id)?;
        }
        self.track_quota(ticket.id, outcome)?;
        // A run cancelled for a red main's fix is asked for again once the
        // fix's jobs have started (ci-throughput.md, section 6).
        if let Err(error) = self.requeue_for_fix(ticket) {
            eprintln!("yardd: requeuing the runs of {}: {error}", ticket.id);
        }
        match outcome {
            Outcome::Wait {
                on: Wait::RateLimited(_),
                ..
            } => {
                for name in &outages {
                    self.store.condition_hold(name, ticket.id)?;
                    self.store
                        .condition_alert(name, waits.alert_after_minutes, None)?;
                }
            }
            // A pass that did not reach GitHub says nothing of an outage.
            Outcome::Wait {
                on:
                    Wait::HostDown(_)
                    | Wait::NoTools(_)
                    | Wait::BuildSlot(_)
                    | Wait::PassRunning
                    | Wait::Lane
                    | Wait::Moving
                    | Wait::Held(..),
                ..
            } => {}
            // A pass that waited on an outage and gets past it saw GitHub
            // answer: the outage is over for every ticket it held.
            _ => {
                for name in &outages {
                    self.store.condition_clear(name, ticket.id)?;
                }
            }
        }
        // A hold opened on an earlier head is not the new head's: the ticket's
        // record shows the push, so a pass that cannot read the PR (GitHub
        // still shows the old head) lets it go too.
        if let Some(seen) = self.queue_stretch_head(ticket.id)? {
            let pushed = self.recorded_facts(ticket.id)?.pushed;
            if pushed.is_none_or(|pushed| pushed.0 != seen) {
                self.store.condition_release(&queued, ticket.id)?;
            }
        }
        // A pass that could not read the checks does not show they cleared.
        if matches!(
            outcome,
            Outcome::Wait {
                on: Wait::RateLimited(_)
                    | Wait::HostDown(_)
                    | Wait::NoTools(_)
                    | Wait::BuildSlot(_)
                    | Wait::PassRunning
                    | Wait::Lane
                    | Wait::Moving
                    | Wait::PrNotRead
                    | Wait::Pr(_),
                ..
            }
        ) {
            return Ok(());
        }
        // A pass that goes on, or waits on anything but a merge held by the
        // release run, no longer waits on it (order.md, Amendment
        // 2026-12-09). The condition stays open while the run is red.
        if !matches!(
            outcome,
            Outcome::Wait {
                on: Wait::Held(_, crate::ports::HeldBy::ReleaseRed),
                ..
            }
        ) {
            self.store
                .condition_release(&crate::store::release_condition(repo), ticket.id)?;
        }
        // A pass that goes on, or waits on anything but main, no longer waits
        // on it. A held merge is a wait on a rate limit, which returned above.
        if !matches!(
            outcome,
            Outcome::Wait {
                on: Wait::MainRed(_) | Wait::Held(..),
                ..
            }
        ) {
            self.store
                .condition_release(&format!("main:{repo}"), ticket.id)?;
        }
        let on_checks = matches!(
            outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                on: Wait::ChecksPending | Wait::Rerun | Wait::FailedRunNotDone,
            }
        );
        // The checks still to finish on the head, from the pass's own read of
        // the PR; `None` when the read does not show them.
        let pending = match on_checks {
            true => pending_checks(read),
            false => Some((Vec::new(), false)),
        };
        let Some((pending, is_draft)) = pending else {
            return Ok(());
        };
        // What the watch holds a stall back on: a pass that waits on anything
        // else has seen the checks stop.
        self.store.see_checks(
            ticket.id,
            pending
                .iter()
                .any(|check| check.name != crate::conductor::verdict::CI_CONTEXT && !check.queued),
        )?;
        // `ci:<repo>`: the ticket's own clock on the head's checks, from the
        // step that began the wait, not from the push: a head that waited on
        // reviews is not late on its checks.
        let waiting =
            wait_since(&self.store.events_named(ticket.id, &QUEUE_CLOCK)?).filter(|_| on_checks);
        match waiting {
            Some(since) if minutes(since) >= u64::from(waits.ci_minutes) => {
                self.store.condition_hold(&checks, ticket.id)?;
                let alerted = self
                    .store
                    .open_conditions()?
                    .iter()
                    .any(|open| open.name == checks && open.alerted);
                // A failed read of the runs is tried again next pass: the
                // one alert is not posted without them.
                let runs = match alerted {
                    true => None,
                    false => match self.with_runs(ticket, pending.clone()) {
                        Ok(runs) => Some(runs),
                        Err(error) => {
                            eprintln!("yardd: reading the runs of {}: {error}", ticket.id);
                            None
                        }
                    },
                };
                if let Some(runs) = runs {
                    let runs: Vec<String> = runs.iter().map(Check::named).collect();
                    let detail = format!(
                        "{} has waited {} minutes on its head's checks; still to finish: {}.",
                        ticket.id,
                        minutes(since),
                        match runs.is_empty() {
                            true => "none listed".to_string(),
                            false => runs.join(", "),
                        }
                    );
                    self.store.condition_alert(&checks, 0, Some(&detail))?;
                }
            }
            _ => {
                self.store.condition_release(&checks, ticket.id)?;
            }
        }
        // The clock is the ticket's own, per head: it starts when a pass first
        // sees a required check queued on that head (`ci.queued_seen`). A check
        // that starts running ends the stretch (`ci.queued_gone`); a new head
        // has no sighting. The ticket holds `ci-queued:<repo>` only once its
        // own clock has run `ci_minutes`. A PR GitHub shows as a draft
        // counts its `draft_checks`.
        let settings = self.settings();
        let (pull_requests, required_checks) =
            (settings.pull_requests(), settings.required_checks());
        let required = pull_requests.expected(&required_checks, is_draft);
        let queued_now = matches!(
            outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                on: Wait::ChecksPending,
            }
        ) && pending
            .iter()
            .any(|check| check.queued && (required.is_empty() || required.contains(&check.name)));
        // A park or a close is the record's last word: nothing is written after
        // it, so a stretch it interrupts ends at the next wait.
        let since = self.queue_clock(
            ticket.id,
            queued_now,
            matches!(outcome, Outcome::Wait { .. }),
        )?;
        // A red main's fix that waits for runners may free them.
        if let Some(since) = since {
            let needed = pending
                .iter()
                .filter(|check| {
                    check.queued && (required.is_empty() || required.contains(&check.name))
                })
                .count();
            if let Err(error) = self.cancel_for_fix(ticket, since, needed) {
                eprintln!("yardd: cancelling runs for {}: {error}", ticket.id);
            }
        }
        match since {
            Some(since) if minutes(since) >= u64::from(waits.ci_minutes) => {
                self.store.condition_hold(&queued, ticket.id)?;
                let detail = format!(
                    "{} has waited {} minutes on CI for one head; a job is queued.",
                    ticket.id,
                    minutes(since)
                );
                self.store
                    .condition_alert_since(&queued, 0, Some(&detail), Some(since))?;
            }
            _ => {
                self.store.condition_release(&queued, ticket.id)?;
            }
        }
        Ok(())
    }

    /// Keep `quota:<step>` (`docs/design/models.md`, section 4): a pass that
    /// found no entry of a step's list may run on quota holds it, naming the
    /// providers out; a pass that ends any other way, past the point where
    /// it would have started a job, lets go of every `quota:` it held. The
    /// last to let go closes it, with the clearing note when it alerted.
    pub(super) fn track_quota(
        &self,
        ticket: TicketId,
        outcome: &Outcome,
    ) -> Result<(), ConductorError> {
        let waiting = match outcome {
            Outcome::Wait {
                on: Wait::Quota(kind, out),
                ..
            } => {
                let name = format!("quota:{kind}");
                // The condition names every holder's reasons, not the last
                // writer's: this pass's replace its own and no one else's.
                self.store
                    .quota_keep(&name, &[(ticket, out.clone())], |_| true)?;
                Some(name)
            }
            // A pass that never reached a job says nothing of quota.
            Outcome::Wait {
                on:
                    Wait::HostDown(_)
                    | Wait::BuildSlot(_)
                    | Wait::PassRunning
                    | Wait::Lane
                    | Wait::Moving
                    | Wait::Held(..)
                    | Wait::RateLimited(_),
                ..
            } => return Ok(()),
            _ => None,
        };
        for name in self.store.conditions_held(ticket)? {
            if name.starts_with("quota:") && Some(&name) != waiting.as_ref() {
                self.store.condition_release(&name, ticket)?;
            }
        }
        Ok(())
    }

    /// `pending`, each Actions check with its run and platform where the
    /// adapter can say; the names alone where it cannot. An error is the
    /// caller's: a read that failed says nothing of the runs.
    pub(super) fn with_runs(
        &self,
        ticket: &Ticket,
        mut pending: Vec<Check>,
    ) -> Result<Vec<Check>, ConductorError> {
        let Some(head) = self.recorded_facts(ticket.id)?.pushed else {
            return Ok(pending);
        };
        let known = self
            .code_host
            .for_ticket(ticket.id)
            .pending_runs(&ticket.repo, &head.0)?;
        for check in &mut pending {
            if let Some(known) = known.iter().find(|known| known.name == check.name) {
                check.run = known.run;
                check.platform.clone_from(&known.platform);
            }
        }
        Ok(pending)
    }

    /// The head of the ticket's open queue stretch: the head of its last
    /// `ci.queued_seen`, when no `ci.queued_gone` for that head followed it.
    pub(super) fn queue_stretch_head(
        &self,
        ticket: TicketId,
    ) -> Result<Option<String>, ConductorError> {
        Ok(self
            .store
            .newest_named(ticket, &[QUEUED_SEEN, QUEUED_GONE], i64::MAX)?
            .pop()
            .filter(|row| row.name == QUEUED_SEEN)
            .and_then(|row| row.payload["head"].as_str().map(str::to_string)))
    }

    /// When the pass first saw a required check queued on the ticket's pushed
    /// head, in the stretch it is queued now; `None` when it is not queued.
    /// The first sighting is recorded as `ci.queued_seen {head}`, once while
    /// the stretch lasts; a pass that finds the check no longer queued
    /// records `ci.queued_gone {head}`, so a rerun on the same head starts a
    /// new clock. A new head has no sighting, so it starts again too.
    pub(super) fn queue_clock(
        &self,
        ticket: TicketId,
        queued: bool,
        may_write: bool,
    ) -> Result<Option<Timestamp>, ConductorError> {
        let Some(head) = self.recorded_facts(ticket)?.pushed else {
            return Ok(None);
        };
        let rows = self.store.events_named(ticket, &QUEUE_CLOCK)?;
        let last = queue_sighting(&rows, &head.0).cloned();
        let payload = serde_json::json!({ "head": head.0 });
        Ok(match (queued, last) {
            (true, Some(seen)) => Some(seen.at),
            (true, None) => Some(self.store.append_event(ticket, QUEUED_SEEN, &payload)?.at),
            (false, Some(_)) => {
                if may_write {
                    self.store.append_event(ticket, QUEUED_GONE, &payload)?;
                }
                None
            }
            (false, None) => None,
        })
    }

    /// The `seen` of a `finding_stuck` park: each stuck finding's id and the
    /// first line of its stored text, so every pass writes the same `seen`.
    pub(super) fn stuck_seen(
        &self,
        ticket: &Ticket,
        facts: &Facts,
    ) -> Result<String, ConductorError> {
        let findings = self.store.findings_named(ticket.id, &facts.stuck())?;
        Ok(stuck_seen(self.shape(ticket), facts, |id| {
            findings
                .iter()
                .find(|finding| finding.id == id)
                .map(|finding| finding.body.lines().next().unwrap_or("").to_string())
        }))
    }

    /// The `seen` of a `spec_gap` park: the role asked, and each unanswered
    /// `spec_gap` finding's id and first stored line.
    pub(super) fn spec_gap_seen(
        &self,
        ticket: &Ticket,
        facts: &Facts,
    ) -> Result<String, ConductorError> {
        let role = self.store.park_taker("spec_gap", ticket.id)?;
        let findings = self.store.findings_named(ticket.id, &facts.spec_gaps())?;
        Ok(spec_gap_seen(facts, Some(&role), |id| {
            findings
                .iter()
                .find(|finding| finding.id == id)
                .map(|finding| finding.body.lines().next().unwrap_or("").to_string())
        }))
    }

    /// The `seen` of an `environment` park a verify's findings raise, and
    /// the verify's log: each finding's line, then what yard knows of the
    /// verify, as a blocked job's park gives it (parks.md, section 2), so
    /// the taker need not search the store for the machine or the log.
    pub(super) fn environment_seen(
        &self,
        ticket: &Ticket,
        facts: &Facts,
    ) -> Result<(String, Option<String>), ConductorError> {
        let role = self.store.park_taker("environment", ticket.id)?;
        let findings = self
            .store
            .findings_named(ticket.id, &facts.environment_findings())?;
        let mut seen = environment_seen(facts, Some(&role), |id| {
            findings
                .iter()
                .find(|finding| finding.id == id)
                .map(|finding| finding.body.lines().next().unwrap_or("").to_string())
        });
        let row = match facts.verify_job {
            Some(job) => self
                .store
                .jobs(ticket.id)?
                .into_iter()
                .find(|row| row.id == job),
            None => None,
        };
        let log = row.as_ref().and_then(|row| row.log.clone());
        let about = Evidence {
            host: &self.host,
            job: facts.verify_job,
            model: job_model(row.as_ref()),
            head: facts
                .head
                .as_ref()
                .map_or_else(|| "unknown".to_string(), |head| head.0.clone()),
        };
        let worktree = facts
            .worktree
            .as_ref()
            .map_or_else(|| "unknown".to_string(), |w| w.path.display().to_string());
        let reading = facts
            .verify_reading
            .as_deref()
            .unwrap_or("not read: the host that ran the verify gave none");
        seen.push_str(&format!(
            "\nthe verify job says the host or a tool failed, not the change\n{}\nhost reading: {reading}",
            about.lines(&worktree, log.as_deref().unwrap_or("not recorded"))
        ));
        Ok((seen, log))
    }

    /// Until activations exist (roles.md R5), a `spec_gap` park reaches the
    /// role asked to rule as an alert from `yardd`: the ticket and `seen`.
    pub(super) fn spec_gap_alert(
        &self,
        ticket: &Ticket,
        report: &ParkReport,
    ) -> Result<(), StoreError> {
        if report.reason != ParkReason::SpecGap {
            return Ok(());
        }
        let role = self.store.park_taker("spec_gap", ticket.id)?;
        let post = self.store.new_post(&NewPost {
            sender: "yardd".to_string(),
            addressee: Some(role),
            kind: PostKind::Alert,
            ticket: Some(ticket.id),
            reply_to: None,
            body: format!(
                "{} waits on your ruling before any fix: `yard unpark {} --ruling <text>` \
                 decides every gap below, and the fix goes on; no `yard settle` after it\n{}",
                ticket.id, ticket.id, report.seen
            ),
        })?;
        for finding in self.store.open_findings(ticket.id)? {
            if finding.cause == crate::store::Cause::SpecGap {
                self.store.alert_record(post.id, "finding", finding.id.0)?;
            }
        }
        Ok(())
    }

    /// Append the park. A `round_limit`, `surveyor`, `finding_stuck` or `spec_gap` park comes from the
    /// open findings, which a role settles without the claim: the record is
    /// read again inside the write transaction, and the park is written only
    /// when it is still what the record places. Returns whether it was
    /// written; when not, the caller places the ticket again. A `ci_failed`
    /// park sends the owner nothing: it goes to the role that takes it, and
    /// only that role may ask the owner to merge past the failing check
    /// (console-api.md, the cards table).
    pub(super) fn append_park(
        &self,
        ticket: &Ticket,
        report: &mut ParkReport,
        facts: &Facts,
        pr: Option<&PrRead>,
    ) -> Result<bool, ConductorError> {
        let (name, payload) = self.parked_row(report)?;
        // An `environment` park comes from the findings only when it is
        // not a blocked job's: a fix waits on no job while such a finding is
        // open, and a blocked verify parks at `verify`.
        // The round limit of yardd's own CI fix round is the rerun step's,
        // not the findings'.
        let from_findings = (matches!(
            report.reason,
            ParkReason::RoundLimit
                | ParkReason::Surveyor
                | ParkReason::FindingStuck
                | ParkReason::SpecGap
        ) && report.step != Step::RerunCi)
            || (report.reason == ParkReason::Environment
                && report.step == Step::Fix
                && !facts.environment_findings().is_empty());
        // A group's park names each member parked: one placed again, or a
        // finding settled, since the read makes it stale.
        let parks = group_parks(self.shape(ticket), facts);
        let of_group = one_park(&parks)
            .is_some_and(|park| (park.step, park.reason) == (report.step, report.reason));
        let mut written = true;
        let mut failure = None;
        self.store.append_held_if(self.held(ticket.id), || {
            if from_findings || of_group {
                let latest = match self.recorded_facts(ticket.id) {
                    Ok(latest) => latest,
                    Err(error) => {
                        failure = Some(error);
                        return Ok(None);
                    }
                };
                let placed = place(self.shape(ticket), &latest, pr).position;
                // A stuck park also names its findings: one settled since the
                // read makes the `seen` stale, so the pass places again.
                // So does a spec gap park.
                let still = matches!(
                    placed,
                    Position::Park(ref now) if now.reason == report.reason
                        && match report.reason {
                            _ if of_group => group_parks(self.shape(ticket), &latest) == parks,
                            ParkReason::FindingStuck => {
                                now.seen == stuck_seen(self.shape(ticket), facts, |_| None)
                            }
                            ParkReason::SpecGap => now.seen == spec_gap_seen(facts, None, |_| None),
                            ParkReason::Environment => {
                                now.seen == environment_seen(facts, None, |_| None)
                            }
                            _ => true,
                        }
                );
                if !still {
                    written = false;
                    return Ok(None);
                }
            }
            self.spec_gap_alert(ticket, report)?;
            Ok(Some((name, payload)))
        })?;
        failure.map_or(Ok(written), Err)
    }

    /// The `parked` row for `report`, after the repo's `environment_hints`
    /// that match its `seen` are added to it. Every park the conductor writes
    /// is built here, so every park reason gets the hints.
    pub(super) fn parked_row(
        &self,
        report: &mut ParkReport,
    ) -> Result<(String, serde_json::Value), StoreError> {
        *report = report
            .clone()
            .with_hints(&self.settings().environment_hints());
        row(&Event::Parked(report.clone()))
    }

    /// Park the ticket as `ci_missing` when no check started on `pushed` within
    /// the window, and return the park. The clock is read first; the record is
    /// read and the park written in one transaction under the claim, so an
    /// unpark either is in that read or lands after the park.
    /// `seen` starts with why no check exists, read from the workflows before
    /// the transaction, once the window has run out. A PR whose mergeable
    /// state GitHub has still not worked out says so at the end (D-596-1).
    /// Return a conflict separately so it can take the merge-of-main path.
    pub(super) fn park_ci_missing(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        step: Step,
        mergeable: Mergeable,
        located: &mut bool,
    ) -> Result<(Option<ParkReport>, bool), Halt> {
        let id = ticket.id;
        let Some(commit) = facts.pushed.as_ref() else {
            return Ok((None, false));
        };
        let now = self.store.now();
        let window = self.settings().ci_start();
        let ci_rows = || self.store.events_named(id, &CI_MISSING_ROWS);
        if ci_missing_report(&ci_rows()?, now, commit, window, step).is_none() {
            return Ok((None, false));
        }
        if mergeable == Mergeable::Unknown {
            self.needs_yardd(step, ticket)?;
            if self.relocate(located, step, ticket, facts)? {
                return Err(Halt::Superseded);
            }
            let worktree = facts
                .worktree
                .as_ref()
                .ok_or(ConductorError::Missing("a worktree"))?;
            if self.git.conflicts_with_main(worktree, commit)? {
                // An unpark while Git was reading main starts the window again.
                let expired =
                    ci_missing_report(&ci_rows()?, self.store.now(), commit, window, step)
                        .is_some();
                return Ok((None, expired));
            }
        }
        let repo = self.store.ticket(id)?.repo;
        let runs = self
            .code_host
            .for_ticket(id)
            .commit_runs(&repo, &commit.0)?;
        if runs.iter().any(|run| {
            matches!(
                run.status.as_str(),
                "pending" | "queued" | "waiting" | "requested"
            )
        }) {
            return Ok((None, false));
        }
        let workflows = match &facts.worktree {
            Some(worktree) => self.git.workflows(worktree).map_err(|e| e.to_string()),
            None => Err("the ticket has no worktree recorded".to_string()),
        };
        let changed = match &facts.worktree {
            Some(worktree) => self.git.changed_paths(worktree).map_err(|e| e.to_string()),
            None => Err("the ticket has no worktree recorded".to_string()),
        };
        let cause = ci_missing_cause(commit, workflows, changed);
        let mut parked = None;
        self.store.append_held_if(self.held(id), || {
            let Some(mut report) = ci_missing_report(&ci_rows()?, now, commit, window, step) else {
                return Ok(None);
            };
            report.seen = format!("{cause}; {}", report.seen);
            if mergeable == Mergeable::Unknown {
                report.seen = format!("{}; mergeable state: {}", report.seen, mergeable.word());
            }
            let (name, payload) = self.parked_row(&mut report)?;
            parked = Some(report);
            Ok(Some((name, payload)))
        })?;
        Ok((parked, false))
    }

    /// Renew this conductor's claim, or take the ticket when nobody holds it.
    /// Fails when another holder has a live claim. A ticket being closed on
    /// request is taken even while it has open blockers.
    /// The wait of a ticket an open blocker keeps from starting anything: it
    /// has no pushed head. `under_way` names the job this pass may still
    /// read: of one kind, or with `None` of any.
    pub(super) fn blocked_start(
        &self,
        ticket: TicketId,
        under_way: Option<JobKind>,
    ) -> Result<Option<Wait>, StoreError> {
        let by = self.store.open_blockers(ticket)?;
        if by.is_empty()
            || self.store.blocker_allows_pass(ticket)?
            || self.store.job_under_way(ticket, under_way)?
        {
            return Ok(None);
        }
        Ok(Some(blockers_wait(&by)))
    }

    pub(super) fn hold_claim(&self, ticket: TicketId, closing: bool) -> Result<(), StoreError> {
        let (holder, lease) = (&self.holder, self.settings().lease());
        let renewed = match closing {
            true => self.store.renew_claim(ticket, holder, lease)?,
            false => self.store.renew_claim_for_work(ticket, holder, lease)?,
        };
        if !renewed {
            match closing {
                true => self.store.claim_for_close(ticket, holder, lease)?,
                false => self.store.claim(ticket, holder, lease)?,
            };
        }
        Ok(())
    }

    /// Start `act` under the review gate (identities.md, the amendment of
    /// 2026-12-06): read the review trust counter again, and when it is not
    /// the one this pass read with its events, record
    /// [`crate::store::REVIEW_PASS_FENCED`] and give `None`, so the pass does
    /// neither the post nor the merge and ends. The gate is held until the
    /// returned guard drops, at the end of the act's call to GitHub.
    pub(super) fn gated<'g>(
        &self,
        gate: &'g ReviewGate,
        act: Act,
        ticket: TicketId,
        facts: &Facts,
    ) -> Result<Option<review_gate::Shared<'g>>, ConductorError> {
        gate.before_check(act);
        let held = gate.shared();
        let now = self.store.review_epoch()?;
        if now != facts.review_epoch {
            drop(held);
            self.record_fenced(act, ticket, facts, now)?;
            return Ok(None);
        }
        gate.after_check(act);
        Ok(Some(held))
    }

    /// Record that `act` was not done: the review trust counter is `now`, not
    /// the one this pass read with its events.
    pub(super) fn record_fenced(
        &self,
        act: Act,
        ticket: TicketId,
        facts: &Facts,
        now: i64,
    ) -> Result<(), StoreError> {
        let payload = json!({
            "ticket": ticket.to_string(),
            "about": act.word(),
            "read": facts.review_epoch,
            "now": now,
        });
        self.store
            .append_event(ticket, crate::store::REVIEW_PASS_FENCED, &payload)?;
        Ok(())
    }

    /// Record the review post about to go out on `head`. It asks for no
    /// claim: a pass that lost its own still ends at its merge lock or merge.
    /// The gate stops a `trust-on` of this process; the counter is read again
    /// in the transaction that writes the record, so one from anywhere else
    /// stops the post too. `false`, with the fence recorded, when it moved.
    pub(super) fn record_post(
        &self,
        ticket: &Ticket,
        head: &CommitSha,
        facts: &Facts,
    ) -> Result<bool, StoreError> {
        self.store.atomically(|| {
            let now = self.store.review_epoch()?;
            if now != facts.review_epoch {
                self.record_fenced(Act::Post, ticket.id, facts, now)?;
                return Ok(false);
            }
            self.store
                .record_review_post(ticket.id, &ticket.repo, head, facts.review_epoch)?;
            Ok(true)
        })
    }

    /// With review trust on, whether `head`'s newest `yard/review` was
    /// posted under a lower counter than this pass read, or has none recorded
    /// (`recorded`: it was posted by this pass, which records before it
    /// posts; or the record held the head before `trust-on` and shows a
    /// merge tried on it or no review of it since): then the reviews and verifies on it are asked for
    /// again ([`crate::store::REVIEW_ASKED_AGAIN`]), once per counter, and
    /// the head is not merged on that status. The record is read and the ask
    /// written in one transaction.
    pub(super) fn asked_again(
        &self,
        ticket: TicketId,
        head: &CommitSha,
        facts: &Facts,
        recorded: bool,
    ) -> Result<bool, ConductorError> {
        if facts.review_epoch == 0 {
            return Ok(false);
        }
        self.store.atomically(|| {
            let names = [crate::store::REVIEW_ASKED_AGAIN, "merge.refused"];
            let rows = self.store.events_named(ticket, &names)?;
            let already = rows.iter().any(|row| {
                row.name == crate::store::REVIEW_ASKED_AGAIN
                    && row.payload["commit"] == head.0
                    && row.payload["epoch"] == facts.review_epoch
            });
            if already {
                return Ok(false);
            }
            let stale = match self.store.review_post_epoch(ticket, head)? {
                Some(posted) => posted < facts.review_epoch,
                // No counter recorded: the status may be one posted before the
                // upgrade, which wrote none. A head the record held before
                // `trust-on` (an event on it, or a merge refused on it) may carry
                // such a status; a head first seen after it cannot.
                None => {
                    // `recorded`: the post was recorded before it went out, so
                    // none now means the record of its counter was lost.
                    recorded
                        || self.store.head_older_than_trust(ticket, head)?
                        || rows.iter().any(|row| {
                            matches!(
                                Event::from_row(row),
                                Ok(Event::MergeRefused { commit, .. }) if commit == *head
                            )
                        })
                }
            };
            if stale {
                let payload = json!({"commit": head.0, "epoch": facts.review_epoch});
                self.store
                    .append_event(ticket, crate::store::REVIEW_ASKED_AGAIN, &payload)?;
            }
            Ok(stale)
        })
    }

    /// The actor a `kind` job's record carries: the review worker's, for a
    /// job that was sent to it. A job that ran where it ran before trust,
    /// and so is not the review worker's, carries none and does not count.
    pub(super) fn recorded_by(
        &self,
        job: JobId,
        kind: JobKind,
    ) -> Result<Option<String>, StoreError> {
        match self.jobs.recorded_by(kind) {
            Some(by) if self.store.job_to_review_worker(job)? => Ok(Some(by)),
            _ => Ok(None),
        }
    }

    /// The ticket's record as the conductor reads it: with review trust on,
    /// without the review and verify records the review worker did not
    /// write, so the head they judged is reviewed again (identities.md
    /// ticket 6).
    /// The newest diagnosis's handoff, as the build reads it, when the
    /// diagnosis ended through `yard job end`.
    pub(super) fn diagnosis_report(&self, ticket: TicketId) -> Result<Option<String>, StoreError> {
        Ok(self
            .store
            .newest_done(ticket, "diagnose")?
            .map(|handoff| diagnosis_report(&handoff.form)))
    }

    /// A diagnose brief after a capture or a reopen: what the earlier
    /// diagnoses ruled out, and each capture ticket with its PR, whose
    /// output the job reads (`docs/design/move.md`, section 4a).
    pub(super) fn with_earlier(
        &self,
        brief: String,
        facts: &Facts,
    ) -> Result<String, ConductorError> {
        if facts.captures.is_empty() && !facts.reopened {
            return Ok(brief);
        }
        let mut section = String::from("\n\n## Earlier diagnoses\n\n");
        section.push_str(
            "Earlier diagnoses of this ticket found no cause. Do not check again what they \
             ruled out unless the new evidence points there.\n",
        );
        if facts.ruled_out.is_empty() {
            section.push_str("\nRuled out: nothing recorded.\n");
        } else {
            section.push_str("\nRuled out:\n");
            for cause in &facts.ruled_out {
                section.push_str(&format!("- {cause}\n"));
            }
        }
        if !facts.captures.is_empty() {
            section.push_str(
                "\nThese tickets added code to capture more evidence when the failure is \
                 next seen. Read what they capture, and read that output in the new sighting \
                 on the issue and in its CI logs:\n",
            );
            for capture in &facts.captures {
                let pr = self.recorded_facts(*capture)?.pr;
                let pr = pr.map_or_else(|| "no PR yet".to_string(), |pr| format!("PR #{pr}"));
                section.push_str(&format!("- {capture} ({pr})\n"));
            }
        }
        Ok(format!("{brief}{section}"))
    }

    /// The latest verify quote, with its verify job, for each of `open`
    /// that a verify of the ticket kept open with one (t-292).
    pub(super) fn verify_quotes(
        &self,
        ticket: TicketId,
        open: &[FindingId],
    ) -> Result<Vec<(FindingId, JobId, crate::ports::job_runner::Quote)>, ConductorError> {
        let mut quotes = Vec::new();
        for id in open {
            for (_, job) in self.store.verifies_keeping(ticket, *id)? {
                let form = self.store.handoff(job)?.map(|handoff| handoff.form);
                let quote = fix_quotes::latest_quotes(&[(job, vec![*id], form)], &[*id]);
                if !quote.is_empty() {
                    quotes.extend(quote);
                    break;
                }
            }
        }
        Ok(quotes)
    }

    /// Of `sent`, the findings an earlier fix was sent and a verify that ran
    /// after that fix left open, with or without a quote (t-1816). A finding a
    /// verify added is not one until a fix has been sent it.
    pub(super) fn survived_fix(
        &self,
        ticket: TicketId,
        sent: &[FindingId],
    ) -> Result<Vec<FindingId>, ConductorError> {
        let mut survived = Vec::new();
        for id in sent {
            // A fix before any verify that kept it is before the newest.
            if let Some((verify, _)) = self.store.verifies_keeping(ticket, *id)?.first()
                && self.store.fix_sent_before(ticket, *id, *verify)?
            {
                survived.push(*id);
            }
        }
        Ok(survived)
    }

    /// The jobs `yard job stop` stopped, with the stopper and reason for
    /// the park's explanation. Read the stop records once.
    #[inline(never)]
    pub(super) fn stopped_jobs(
        &self,
        ticket: TicketId,
    ) -> Result<Vec<(JobId, String)>, ConductorError> {
        Ok(self
            .events_named(ticket, &["job.stopped"])?
            .into_iter()
            .filter_map(|event| match event {
                Event::JobStopped { job, by, why, .. } => {
                    let explanation = match why.filter(|why| !why.is_empty()) {
                        Some(why) => format!("{by}: {why}"),
                        None => by,
                    };
                    Some((job, explanation))
                }
                _ => None,
            })
            .collect())
    }

    /// The facts [`Conductor::events`] fold to, from the ticket's kept state
    /// of the reviews that count. The history is read only where that state
    /// cannot answer: with an event that does not parse, for this pass's own
    /// error, or before a rebuild.
    pub(super) fn recorded_facts(&self, ticket: TicketId) -> Result<Facts, ConductorError> {
        Ok(self.recorded_state(ticket)?.facts)
    }

    /// The fold's state behind [`Conductor::recorded_facts`], for a reader
    /// that adds an event not yet written.
    pub(super) fn recorded_state(&self, ticket: TicketId) -> Result<EventState, ConductorError> {
        match self.store.counted_state(ticket) {
            Ok(state) => return Ok(state),
            Err(StoreError::BadEvent { .. } | StoreError::StateNotReady { .. }) => {}
            Err(error) => return Err(error.into()),
        }
        let mut state = EventState::default();
        for event in self.events(ticket)? {
            state.advance(&event);
        }
        Ok(state)
    }

    pub(super) fn events(&self, ticket: TicketId) -> Result<Vec<Event>, ConductorError> {
        self.counted(self.store.events(ticket)?)
    }

    /// Of [`Conductor::events`], those called one of `names`, read without the
    /// ticket's others. For what one kind of record says, never to fold: the
    /// ticket's progress is [`Conductor::recorded_facts`].
    pub(super) fn events_named(
        &self,
        ticket: TicketId,
        names: &[&str],
    ) -> Result<Vec<Event>, ConductorError> {
        // Whether a review counts also turns on a later ask for it again.
        let mut read = names.to_vec();
        if names
            .iter()
            .any(|name| crate::store::is_review_record(name))
        {
            read.push(crate::store::REVIEW_ASKED_AGAIN);
        }
        self.counted(self.store.events_named(ticket, &read)?)
    }

    /// The `rows` that count, each read strictly.
    pub(super) fn counted(&self, rows: Vec<EventRow>) -> Result<Vec<Event>, ConductorError> {
        let rows = self.store.counting(rows)?;
        let read = |row| {
            Event::from_row(&row).map_err(|source| ConductorError::BadEvent {
                seq: row.seq,
                name: row.name,
                source,
            })
        };
        let events = rows.into_iter().map(read).collect::<Result<Vec<_>, _>>()?;
        Ok(events)
    }

    /// Save the worktree to `refs/yard/wip/<branch>` after a job and record
    /// `wip.saved` or `wip.failed` (parks.md section 3). A failed save fails
    /// no job: only a lost claim ends the pass. The record goes in with the
    /// write that records the job's outcome and its end, in one transaction
    /// (contracts.md, Conductor rule 11): a pass that dies, or a write that
    /// fails, between the job's end and its outcome leaves the job
    /// unfinished for the next pass to adopt.
    pub(super) fn save_wip(&self, ticket: TicketId, job: JobId) -> Result<(), ConductorError> {
        let (name, payload) = self.wip_event(ticket, job)?;
        self.store.append_with_next_write(ticket, name, &payload);
        Ok(())
    }

    /// Record, for a job that ran outside the ticket's worktree (a host
    /// check's scratch checkout), that the ticket's saved work is as the
    /// last save left it: the job changed none of it and saved none, and a
    /// move of the ticket reads the newest save against the newest job
    /// (t-917). Nothing is written for a ticket with no save.
    pub(super) fn carry_wip(&self, ticket: TicketId, job: JobId) -> Result<(), ConductorError> {
        let last = self
            .store
            .newest_named(ticket, &[WIP_SAVED], i64::MAX)?
            .pop();
        if let Some(mut payload) = last.map(|event| event.payload) {
            payload["after_job"] = serde_json::json!(job.0);
            self.store
                .append_with_next_write(ticket, WIP_SAVED, &payload);
        }
        Ok(())
    }

    /// [`Conductor::save_wip`] for a pass that is ending in an error: the job
    /// stays unfinished, so the record is written at once and no job end goes
    /// with it.
    pub(super) fn save_wip_now(&self, ticket: TicketId, job: JobId) -> Result<(), ConductorError> {
        self.store.forget_job_end();
        let (name, payload) = self.wip_event(ticket, job)?;
        self.store.append_held(self.held(ticket), name, &payload)?;
        Ok(())
    }

    /// Commit what a job that succeeded left in its worktree. A commit that
    /// fails (a hook refuses it, the disk is full) still saves the dirty
    /// worktree, so the work is on another host's reach, and then fails the
    /// pass: the job stays unfinished and the next pass commits again.
    pub(super) fn commit_job_work(
        &self,
        ticket: TicketId,
        job: JobId,
        worktree: &Worktree,
        message: &str,
    ) -> Result<CommitSha, Halt> {
        // Under `merge` the branch's commits reach main's log, so a ticket
        // title saying "Fixes #12" must not close #12 there (descriptions.md
        // section 4a). A squash keeps every branch commit off main.
        let message = match self.started().merge_method() {
            crate::ports::github::MergeMethod::Merge => describe::unlink_closing(message),
            crate::ports::github::MergeMethod::Squash => message.to_string(),
        };
        match self.git.commit(worktree, &message) {
            Ok(commit) => Ok(commit),
            Err(error) => {
                self.save_wip_now(ticket, job)?;
                Err(error.into())
            }
        }
    }

    pub(super) fn wip_event(
        &self,
        ticket: TicketId,
        job: JobId,
    ) -> Result<(&'static str, serde_json::Value), ConductorError> {
        let Some(worktree) = self.recorded_facts(ticket)?.worktree else {
            let error = "the ticket has no worktree recorded";
            return Ok((
                WIP_FAILED,
                serde_json::json!({"error": error, "after_job": job.0}),
            ));
        };
        let error = match self.git.save_wip(&worktree) {
            Ok(commit) => {
                return Ok((
                    WIP_SAVED,
                    serde_json::json!({"commit": commit.0, "after_job": job.0}),
                ));
            }
            Err(error) => error.to_string(),
        };
        let mut failed = serde_json::json!({"error": error, "after_job": job.0});
        // The remote takes no workflow edit from a save: yardd's host keeps
        // it instead (parks.md section 3).
        if crate::conductor::refused_for_workflows(&error).is_some() {
            let repo = self.store.ticket(ticket)?.repo;
            match self.git.keep_refused_save(&repo, ticket, &worktree) {
                Ok(commit) => {
                    return Ok((
                        WIP_SAVED,
                        serde_json::json!({"commit": commit.0, "after_job": job.0, "kept": true}),
                    ));
                }
                Err(keep) => failed["kept_error"] = serde_json::json!(keep.to_string()),
            }
        }
        Ok((WIP_FAILED, failed))
    }
}

/// The checks on the head not yet finished, with whether GitHub shows the PR
/// as a draft; `None` when the read does not show them.
fn pending_checks(read: Option<PrRead>) -> Option<(Vec<Check>, bool)> {
    let Some(PrRead::Ready(snapshot)) = read else {
        return None;
    };
    let checks = snapshot.checks.into_iter();
    let pending = checks.filter(|check| check.state == CheckState::Pending);
    Some((pending.collect(), snapshot.draft))
}
