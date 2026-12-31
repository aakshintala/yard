//! The pull request: readiness, second review, briefs, body and the worktree's place.

use super::*;
use crate::ports::github::reader::reading;

/// Where [`Conductor::fill_brief`] puts main's known failing tests and the
/// work on the ticket's branch into the brief of a job that writes to it,
/// and, for a check repair, that main is red.
pub(super) const KNOWN_FAILURES_SLOT: &str = "\u{1}known failures\u{1}";
pub(super) const EXISTING_WORK_SLOT: &str = "\u{1}existing work\u{1}";
pub(super) const MAIN_RED_SLOT: &str = "\u{1}main red\u{1}";

/// The texts of one job's brief that GitHub is asked for.
pub(super) struct BriefTexts {
    existing: String,
    known: String,
    red: String,
}

impl BriefTexts {
    /// `text` with each slot replaced by its text.
    fn fill(&self, text: &str) -> String {
        text.replace(EXISTING_WORK_SLOT, &self.existing)
            .replace(KNOWN_FAILURES_SLOT, &self.known)
            .replace(MAIN_RED_SLOT, &self.red)
    }
}

impl Conductor<'_> {
    /// Whether the code `text` cites is on main as it says: every file it
    /// cites is at `origin/<main>` as it is now, and the code it quotes is in
    /// one of them; its line numbers are not read here. A text that cites
    /// no file cannot be shown to hold: it does not.
    pub(super) fn holds_on_main(
        &self,
        worktree: &Worktree,
        text: &str,
    ) -> Result<bool, ConductorError> {
        let (paths, cited) = citation(text);
        if paths.is_empty() {
            return Ok(false);
        }
        for path in &paths {
            if !self.git.main_holds(worktree, path, &[])? {
                return Ok(false);
            }
        }
        let quotes = code_of(&cited);
        if quotes.is_empty() {
            return Ok(true);
        }
        for path in &paths {
            if self.git.main_holds(worktree, path, &quotes)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether `text` cites code the branch at `commit` added: it names a
    /// file, and that file is not at the merge-base, a line it cites is one
    /// the branch added or changed, or no cited file at the merge-base holds
    /// the code it quotes (t-1024). Such a finding was introduced here, so it
    /// is never pre-existing. A text that cites no file cannot be checked:
    /// it is not shown to be the branch's.
    pub(super) fn branch_added(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
        text: &str,
    ) -> Result<bool, ConductorError> {
        let (paths, cited) = citation(text);
        // Every `<path>:<line>` the text cites is checked, not only the
        // first: a later one may be the branch's.
        let mut sites: Vec<(String, u32, u32)> = text
            .split_whitespace()
            .filter_map(|word| {
                let word = word
                    .trim_matches(|c: char| "`'\"()[]{},;".contains(c))
                    .trim_end_matches(['.', ':']);
                cited_lines(word)
            })
            .collect();
        if let Some(first) = cited_lines(text.trim().trim_start_matches('`')) {
            sites.push(first);
        }
        for (path, from, to) in &sites {
            // A range wider than this cannot be shown to be old.
            if to - from >= CITED_LINES_MAX {
                return Ok(true);
            }
            let lines: Vec<u32> = (*from..=*to).collect();
            if !self.git.base_holds(worktree, commit, path, &lines, &[])? {
                return Ok(true);
            }
        }
        for path in &paths {
            if !self.git.base_holds(worktree, commit, path, &[], &[])? {
                return Ok(true);
            }
        }
        let quotes = code_of(&cited);
        if paths.is_empty() || quotes.is_empty() {
            return Ok(false);
        }
        for path in &paths {
            if self.git.base_holds(worktree, commit, path, &[], &quotes)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Mark the draft PR `pr` ready and record it. An error that may clear
    /// (a 5xx, a timeout, a rate limit) is recorded and waited out once, as
    /// any GitHub call's is; a refusal, or a second such error, parks
    /// `ready_failed` with GitHub's status and message (D-631-1).
    pub(super) fn mark_ready(
        &self,
        ticket: TicketId,
        repo: &str,
        pr: PrNumber,
        facts: &Facts,
    ) -> Result<(), Halt> {
        let _reading = reading("conductor::mark_ready");
        let error = match self.code_host.for_ticket(ticket).mark_ready(repo, pr) {
            Ok(()) => {
                self.append(ticket, &Event::PrMarkedReady { pr })?;
                return Ok(());
            }
            Err(error) => error,
        };
        if matches!(error, PortError::RateLimited { .. }) && !facts.ready_retried {
            let message = error.to_string();
            self.append(ticket, &Event::PrReadyRetry { pr, message })?;
            return Err(error.into());
        }
        // A lost claim is no answer from GitHub: the pass stops.
        if matches!(error, PortError::ClaimLost { .. }) {
            return Err(error.into());
        }
        Err(Halt::Park(ParkReport {
            step: Step::Merge,
            reason: ParkReason::ReadyFailed,
            seen: format!("yard could not mark PR #{pr} ready: {error}"),
            logs: Vec::new(),
        }))
    }

    /// A wait at merge if the ticket carries a merge hold.
    pub(super) fn check_merge_hold(&self, ticket: TicketId) -> Result<(), Halt> {
        let blockers = self.store.open_blockers(ticket)?;
        if !blockers.is_empty() {
            return Err(Halt::Wait(
                Step::Merge,
                Wait::Blockers(format!(
                    "waiting for {}",
                    blockers
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
            ));
        }
        match self.store.merge_hold(ticket)? {
            Some(hold) => Err(Halt::Wait(Step::Merge, merge_held(&hold))),
            None => Ok(()),
        }
    }

    /// The merge's second review rule (move.md, "A second review for named
    /// paths"). A pushed head whose diff touches the repo's `second_review`
    /// paths merges once its second review ended with no
    /// open finding, or `role` approved it; one whose diff changes what a
    /// required check does merges only on `role`'s approval. The first
    /// sight of what a head touches is recorded as `second_review.due`, with
    /// one alert per head posted to `role` to wake it (t-1158), and `true`
    /// says so: the walk runs again and finds the review due. An approval,
    /// a carried one or a standing review resolves that alert.
    pub(super) fn check_second_review(
        &self,
        ticket: TicketId,
        facts: &Facts,
    ) -> Result<bool, Halt> {
        let Some(gate) = self.settings().second_review() else {
            return Ok(false);
        };
        let worktree = need(&facts.worktree, "a worktree")?;
        let head = need(&facts.pushed, "a pushed commit")?;
        let changed = self.git.changed_paths(worktree)?;
        let paths = crate::config::paths_under(&gate.paths, &changed);
        let check = crate::config::paths_under(&gate.check_paths, &changed);
        if paths.is_empty() && check.is_empty() {
            // A head that needs no approval settles the alerts of the
            // heads it replaced (t-1158).
            self.store.resolve_second_reviews(
                ticket,
                None,
                &format!("{head} needs no second review"),
            )?;
            return Ok(false);
        }
        let counts = |role: &String| *role == gate.role || role == crate::store::ADMIN;
        if facts
            .approvals
            .iter()
            .any(|(role, approved)| counts(role) && approved == head)
        {
            self.store
                .resolve_second_reviews(ticket, None, &format!("{head} is approved"))?;
            return Ok(false);
        }
        // An approval of an earlier head carries to this one when only
        // merges of main came after it and the PR's diff is unchanged
        // (DECISION-1062-1). The newest approval is tried first.
        for (role, approved) in facts.approvals.iter().rev() {
            if counts(role) && self.approval_carries(worktree, approved, head)? {
                let event = Event::SecondReviewCarried {
                    role: role.clone(),
                    from: approved.clone(),
                    to: head.clone(),
                };
                self.append(ticket, &event)?;
                self.store.resolve_second_reviews(
                    ticket,
                    None,
                    &format!("The approval of {approved} carries to {head}"),
                )?;
                return Ok(false);
            }
        }
        let due = crate::conductor::position::SecondReviewDue {
            head: head.clone(),
            paths,
            check,
            role: gate.role.clone(),
        };
        // Posted on every pass that finds the review due: the key stops a
        // second post for the head, and a due recorded before the alert
        // existed still wakes the role (t-1158). Written before the event
        // so a pass that fails between them posts on the next.
        let title = self.store.ticket(ticket)?.title;
        self.store
            .second_review_alert(&crate::store::second_review::SecondReviewAsk {
                ticket,
                title: &title,
                pr: facts.pr,
                head: &due.head.0,
                paths: &due.paths,
                check: &due.check,
                role: &due.role,
            })?;
        if facts.second_review.as_ref() != Some(&due) {
            self.append(
                ticket,
                &Event::SecondReviewDue {
                    head: due.head,
                    paths: due.paths,
                    check: due.check,
                    role: due.role,
                },
            )?;
            return Ok(true);
        }
        let approve = format!("{}'s approval of {head} (`yard approve`)", gate.role);
        if !due.check.is_empty() {
            return Err(Halt::Wait(
                Step::Merge,
                Wait::SecondReview(format!(
                    "{approve}: the diff changes what a required check does: {}",
                    due.check.join(", ")
                )),
            ));
        }
        // One a role placed the ticket at since is not read: it runs again.
        if self
            .shape(&self.store.ticket(ticket)?)
            .pipeline
            .has_read(SECOND_REVIEW, facts)
        {
            // A fix after the second review's findings may have run on the
            // reviewer's own family: the review then no longer stands, unless
            // family is only a preference (`prefer_different`).
            let events = self.events(ticket)?;
            let reviewer = events.iter().rev().find_map(|event| match event {
                Event::Reviewed {
                    job, node, kind, ..
                } if node
                    .as_deref()
                    .unwrap_or(crate::conductor::event::default_review_node(*kind))
                    == SECOND_REVIEW =>
                {
                    Some(*job)
                }
                _ => None,
            });
            let family = match reviewer {
                Some(job) => self
                    .store
                    .jobs(ticket)?
                    .into_iter()
                    .find(|j| j.id == job)
                    .and_then(|j| j.family),
                None => None,
            };
            if let Some(family) = family
                && self.settings().models().review_family == crate::config::ReviewFamily::Different
                && self.store.author_families(ticket)?.contains(&family)
            {
                return Err(Halt::Wait(
                    Step::Merge,
                    Wait::SecondReview(format!(
                        "{approve}: the second review ran on {family}, which also wrote a fix \
                         of this ticket"
                    )),
                ));
            }
            self.store.resolve_second_reviews(
                ticket,
                None,
                &format!("The second review of {head} stands"),
            )?;
            return Ok(false);
        }
        Err(Halt::Wait(
            Step::Merge,
            Wait::SecondReview(format!(
                "a second review or {approve}: the diff touches {}",
                due.paths.join(", ")
            )),
        ))
    }

    /// Whether an approval of `approved` carries to `head` (DECISION-1062-1):
    /// every commit after `approved` up to `head`, first parent, is a merge
    /// of main onto the one before it, and the diff of `head` against where
    /// it left main is byte-identical to that of `approved`. The diff check
    /// also catches an edit slipped into a merge's conflict resolution. A
    /// commit the worktree cannot read carries nothing: the merge waits for
    /// a new approval, as before.
    fn approval_carries(
        &self,
        worktree: &Worktree,
        approved: &CommitSha,
        head: &CommitSha,
    ) -> Result<bool, Halt> {
        match self.carries(worktree, approved, head) {
            Ok(carries) => Ok(carries),
            Err(PortError::Failed { .. }) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    fn carries(
        &self,
        worktree: &Worktree,
        approved: &CommitSha,
        head: &CommitSha,
    ) -> Result<bool, PortError> {
        if approved == head {
            return Ok(false);
        }
        let after = self.git.follow_up(worktree, approved, head)?.commits;
        if after.last() != Some(head) {
            return Ok(false);
        }
        let mut onto = approved;
        for commit in &after {
            if !self.git.is_main_merge(worktree, commit, onto)? {
                return Ok(false);
            }
            onto = commit;
        }
        let diff = |commit: &CommitSha| -> Result<Option<String>, PortError> {
            match self.git.merge_base(worktree, commit)? {
                Some(base) => Ok(Some(self.git.follow_up(worktree, &base, commit)?.diff)),
                None => Ok(None),
            }
        };
        match (diff(approved)?, diff(head)?) {
            (Some(before), Some(now)) => Ok(before == now),
            _ => Ok(false),
        }
    }

    /// The effective review tier of a job the step launches. The first time the
    /// branch's diff touches a deep path, the conductor records a raise to deep,
    /// which holds for the rest of the ticket. Other steps launch no job and
    /// read the tier as it stands.
    ///
    /// Reads the record and the set tier afresh on every call, so a raise or a
    /// role's change made during this pass is seen by the next job.
    pub(super) fn tier(&self, ticket: TicketId, step: Step, kind: JobKind) -> Result<Tier, Halt> {
        let mut facts = self.recorded_facts(ticket)?;
        let set = self.store.ticket(ticket)?.tier;
        let launches = matches!(
            step,
            Step::Questions
                | Step::Diagnose
                | Step::Build
                | Step::Check
                | Step::Review
                | Step::Fix
                | Step::Verify
                | Step::Plan
                | Step::PlanVerify
        );
        if let (Some(worktree), true, None) = (&facts.worktree, launches, facts.raised) {
            let paths = self.git.changed_paths(worktree)?;
            if touches_deep(&self.settings().deep_paths(), &paths) {
                let to = Tier::Deep;
                self.append(ticket, &Event::TierRaised { to, paths })?;
                facts.raised = Some(to);
            }
        }
        Ok(facts.job_tier(set, kind))
    }

    /// What every model job is started with: the ticket, its split parent's
    /// current body and rulings, then its own settled decisions and amendments.
    pub(super) fn brief(
        &self,
        ticket: &Ticket,
        existing: Option<&str>,
    ) -> Result<String, StoreError> {
        let mut brief = ticket_text(&ticket.title, &ticket.body);
        for row in self
            .store
            .events_named(ticket.id, &[crate::store::TICKET_SPLIT])?
        {
            let Some(parent) = row.payload["parent"]
                .as_str()
                .and_then(|id| id.parse::<TicketId>().ok())
                .filter(|parent| *parent != ticket.id)
            else {
                continue;
            };
            let parent = self.store.ticket(parent)?;
            brief.push_str(&format!(
                "\n\n## Parent ticket {}\n\n{}\n\n### Parent decisions ({})\n\n{}",
                parent.id,
                ticket_text(&parent.title, &parent.body),
                parent.id,
                amendments(self.store, parent.id)?,
            ));
            break;
        }
        if let Some(existing) = existing {
            brief.push_str(&format!("\n\n{existing}"));
        }
        brief.push_str("\n\n## Amendments\n\n");
        brief.push_str(&amendments(self.store, ticket.id)?);
        brief.push_str("\n## Messages from yard\n\n");
        brief.push_str(crate::sends::HOW_IT_ARRIVES);
        brief.push('\n');
        // A job whose start is recorded but whose process never ran (the
        // conductor died between) is started again with this brief.
        let handed: Vec<i64> = self
            .store
            .jobs(ticket.id)?
            .iter()
            .filter(|job| job.handle.is_some())
            .map(|job| job.id.0)
            .collect();
        if let Some(found) = crate::store::pending_override(&self.store.events(ticket.id)?, &handed)
        {
            brief.push_str(&override_section(found));
        }
        Ok(brief)
    }

    /// Put into `spec`'s brief, and into what a resume of it is sent, the
    /// texts its slots stand for. They are read here, for a job that is
    /// starting, and kept in `texts` for a second start of the same job.
    pub(super) fn fill_brief(
        &self,
        spec: &mut JobSpec,
        texts: &std::cell::OnceCell<BriefTexts>,
    ) -> Result<(), ConductorError> {
        let slots = [EXISTING_WORK_SLOT, KNOWN_FAILURES_SLOT, MAIN_RED_SLOT];
        if !slots.iter().any(|slot| spec.brief.contains(slot)) {
            return Ok(());
        }
        let texts = match texts.get() {
            Some(texts) => texts,
            None => {
                let ticket = self.store.ticket(spec.ticket)?;
                let existing = match spec.brief.contains(EXISTING_WORK_SLOT) {
                    true => self.existing_work(&ticket)?.unwrap_or_default(),
                    false => String::new(),
                };
                let known = match spec.brief.contains(KNOWN_FAILURES_SLOT) {
                    true => known_failures_note(&self.known_failures(&ticket)?),
                    false => String::new(),
                };
                let red = match spec.brief.contains(MAIN_RED_SLOT) {
                    true => self.local_main_read(&ticket)?.0,
                    false => None,
                };
                let red = red.map_or_else(String::new, |red| main_red_note(&ticket.repo, &red));
                texts.get_or_init(|| BriefTexts {
                    existing,
                    known,
                    red,
                })
            }
        };
        if !texts.red.is_empty() {
            self.told_main_red
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        spec.brief = texts.fill(&spec.brief);
        spec.lane.news = spec.lane.news.as_deref().map(|news| texts.fill(news));
        Ok(())
    }

    /// Main's known failing tests (order.md section 4, DECISION-trial-1),
    /// read for each job that starts, each by exact name once with the ticket
    /// that owns it: first each test an open host ticket of the repo names
    /// (the check's base run filed it, `host.filed`), with that ticket;
    /// then, while main is red, each test main's head's failed CI logs name,
    /// read with the repo's `failed_test_pattern`, with the ticket marked
    /// `fixes_main` (`None`: no fix ticket yet). Empty with neither: a test
    /// whose host ticket closed, or that main's CI no longer fails, is not
    /// listed.
    pub(super) fn known_failures(
        &self,
        ticket: &Ticket,
    ) -> Result<Vec<(String, Option<TicketId>)>, ConductorError> {
        let mut known: Vec<(String, Option<TicketId>)> = self
            .store
            .open_host_failures(&ticket.repo)?
            .into_iter()
            .map(|(test, host)| (test, Some(host)))
            .collect();
        let fix = self.store.red_main_fix(&ticket.repo)?;
        let mut add = |test: String| {
            if !known.iter().any(|(listed, _)| *listed == test) {
                known.push((test, fix));
            }
        };
        if let Some(failures) = self.finished_failures(ticket)? {
            failures
                .into_iter()
                .flat_map(|failure| failure.tests)
                .for_each(&mut add);
        } else if let Some(commit) = self.red_main(ticket)?.and_then(|red| red.commit) {
            let pattern = self
                .settings()
                .failed_test_pattern()
                .as_ref()
                .and_then(|patterns| patterns.compile().ok());
            let github = self.code_host.for_ticket(ticket.id);
            for FailedLog { log, .. } in github.ended_failed_logs(&ticket.repo, &commit)? {
                crate::ports::github::log_failed_tests(pattern.as_ref(), &log)
                    .into_iter()
                    .for_each(&mut add);
            }
        }
        Ok(known)
    }

    /// For a ticket whose work exists on its `branch`, the paragraph that
    /// says so (move.md section 4). The PR is read live; with no open PR the
    /// paragraph names none.
    pub(super) fn existing_work(&self, ticket: &Ticket) -> Result<Option<String>, ConductorError> {
        let Some(branch) = &ticket.branch else {
            return Ok(None);
        };
        let github = self.code_host.for_ticket(ticket.id);
        // This lookup is for the ticket's own moved branch, which may have
        // existed before the ticket was filed; it must not use the lane-branch
        // creation-time cutoff used by close.rs.
        let _reading = reading("conductor::existing_work");
        let open = match github.find_pr(&ticket.repo, branch, None)? {
            Some(pr) if github.fetch_pr(&ticket.repo, pr)?.state == PrState::Open => Some(pr),
            _ => None,
        };
        let pr = open
            .map(|pr| format!(" (PR #{})", pr.0))
            .unwrap_or_default();
        let text = self
            .settings()
            .briefs()
            .fill(EXISTING_WORK_BRIEF, &[("pr", &pr)])
            .map_err(|message| PortError::Failed {
                port: "briefs",
                message,
            })?;
        Ok(Some(text.trim_end().to_string()))
    }

    /// The PR body (descriptions.md, section 4): the link line, the
    /// ticket's problem and outcome, the latest `CHANGED:` and `CHECK:`
    /// blocks a build or fix job gave, the ticket's Done when, its role and
    /// owner decisions, each with its id and who made it, each finding's
    /// latest evidence from a fix job, then `note`.
    pub(super) fn pr_body(
        &self,
        ticket: &Ticket,
        repairs: Option<&str>,
        open: Option<PrNumber>,
    ) -> Result<(String, PrWritten), ConductorError> {
        self.with_pr_parts(ticket, repairs, open, |_, parts, written| {
            let body = describe::render(&self.started().pr_template(), parts);
            (body, written)
        })
    }

    /// Write `pr`'s body, keeping the sections edited on it, and record
    /// what the handoff gave for them.
    pub(super) fn write_pr_body(
        &self,
        ticket: &Ticket,
        pr: PrNumber,
        repairs: Option<&str>,
    ) -> Result<(), ConductorError> {
        let (body, written) = self.pr_body(ticket, repairs, Some(pr))?;
        self.code_host
            .for_ticket(ticket.id)
            .set_pr_body(&ticket.repo, pr, &body)?;
        self.store.set_pr_written(ticket.id, &written)?;
        Ok(())
    }

    /// The squash commit's title, `<PR title> (#N)`, and message, from the
    /// parts the PR is written from now (descriptions.md, section 4a): a
    /// branch commit's message never reaches main's log. The PR's title and
    /// body are written from the same parts first, so the commit is what the
    /// PR shows, whatever the ticket's title or issue was when the PR opened.
    pub(super) fn squash(
        &self,
        ticket: &Ticket,
        pr: PrNumber,
        facts: &Facts,
        step: Step,
    ) -> Result<Squash, Halt> {
        let repairs = (!facts.repairs.is_empty()).then(|| merge_note(&facts.repairs));
        let (current, body, message, written) = self.with_pr_parts(
            ticket,
            repairs.as_deref(),
            Some(pr),
            |ticket, parts, written| {
                (
                    ticket.clone(),
                    describe::render(&self.started().pr_template(), parts),
                    describe::squash_message(&self.started().pr_template(), parts),
                    written,
                )
            },
        )?;
        let title = self.pr_title(&current, step)?;
        // The repo's `commit_message` is the whole subject; unset, it is
        // `<PR title> (#N)` (repos.md section 2, D-655-1).
        let subject = match &self.started().subjects().commit_message {
            Some(template) => self.subject(&current, template, "commit_message", step)?,
            None => format!("{title} (#{pr})"),
        };
        let github = self.code_host.for_ticket(ticket.id);
        github.set_pr_title(&ticket.repo, pr, &title)?;
        github.set_pr_body(&ticket.repo, pr, &body)?;
        self.store.set_pr_written(ticket.id, &written)?;
        Ok(Squash {
            title: describe::unlink_closing(&subject).to_string(),
            message,
            method: self.started().merge_method(),
        })
    }

    /// The PR's title: the repo's `pr_title` filled for `ticket`.
    pub(super) fn pr_title(&self, ticket: &Ticket, step: Step) -> Result<String, Halt> {
        self.subject(
            ticket,
            &self.started().subjects().pr_title,
            "pr_title",
            step,
        )
    }

    /// `template`, the repo's `key`, filled for `ticket` as one line cut at
    /// `title_max`. One that names `{issue}` on a ticket with no linked
    /// issue parks `no_issue` at `step`, naming the ticket and the key.
    fn subject(
        &self,
        ticket: &Ticket,
        template: &crate::subjects::Subject,
        key: &str,
        step: Step,
    ) -> Result<String, Halt> {
        let max = self.started().title_max();
        template
            .render(ticket.id, &ticket.title, ticket.github_issue, max)
            .map_err(|crate::subjects::NoIssue| {
                Halt::Park(ParkReport {
                    step,
                    reason: ParkReason::NoIssue,
                    seen: format!(
                        "{} has no linked issue, and the repo's `{key}` uses {{issue}}: \
                         give the ticket an issue, or change `{key}`",
                        ticket.id
                    ),
                    logs: Vec::new(),
                })
            })
    }

    /// `make` given the ticket as stored now, the parts of its PR body and
    /// what the handoff gives for the sections a person may edit. A section
    /// of the `open` PR stands while the handoff's text for it is the one
    /// last written.
    pub(super) fn with_pr_parts<T>(
        &self,
        ticket: &Ticket,
        repairs: Option<&str>,
        open: Option<PrNumber>,
        make: impl FnOnce(&Ticket, &describe::Parts<'_>, PrWritten) -> T,
    ) -> Result<T, ConductorError> {
        // The ticket read at the pass's start may be an edit behind.
        let ticket = &self.store.ticket(ticket.id)?;
        // The newest author handoff's four fields. A ticket whose jobs
        // ended before handoffs has none, and its description none of them.
        let newest = self.store.newest_author_handoff(ticket.id)?;
        // A handoff of a configured form gives the PR only the fields that
        // form marks for `pr`.
        let for_pr = newest
            .as_ref()
            .and_then(|handoff| self.store.configured_fields(handoff, "pr"));
        let lines = |field: &str| {
            if for_pr
                .as_ref()
                .is_some_and(|fields| !fields.iter().any(|name| name == field))
            {
                return None;
            }
            let text: &str = newest.as_ref().map_or("", |handoff| handoff.text(field));
            block_lines(text)
        };
        let weakened = lines("weakened")
            .filter(|lines| !(lines.len() == 1 && lines[0].trim().eq_ignore_ascii_case("none")));
        let (changed, check) = (lines("changed"), lines("check"));
        // The newest author's reason takes precedence; a build's reason
        // otherwise stands after a fix replaces the rest of its handoff.
        let why_of = |line: &str| crate::store::why_no_test(line).map(str::to_string);
        let left_out = lines("left_out")
            .map(|lines| {
                lines
                    .into_iter()
                    .filter(|line| why_of(line).is_none())
                    .collect::<Vec<_>>()
            })
            .filter(|lines| !lines.is_empty());
        let why_no_test = lines("left_out")
            .and_then(|lines| lines.iter().find_map(|line| why_of(line)))
            .or(self
                .store
                .newest_build_handoff(ticket.id)?
                .filter(|build| {
                    self.store
                        .configured_fields(build, "pr")
                        .is_none_or(|fields| fields.iter().any(|name| name == "left_out"))
                })
                .and_then(|build| build.text("left_out").lines().find_map(why_of)));
        let decisions = self.store.decisions(ticket.id)?;
        let decisions = decisions
            .iter()
            .filter(|decision| pr_lists(decision))
            .map(|decision| {
                let by = match decision.kind {
                    DecisionKind::Owner => OWNER,
                    _ => decision.decided_by.as_deref().unwrap_or("a role"),
                };
                format!("- {} ({by}): {}", decision.name(), decision.text)
            })
            .collect();
        // A capture ticket's PR names its parent's issue and closes nothing:
        // the parent waits on the next sighting (move.md, section 4a).
        let link = match ticket.github_issue.filter(|_| !ticket.internal) {
            Some(issue) => Some(format!("Closes #{issue}")),
            None => match self.store.capture_parent(ticket.id)? {
                Some(parent) => self
                    .store
                    .ticket(parent)?
                    .github_issue
                    .map(|issue| format!("Refs #{issue}")),
                None => None,
            },
        };
        let Facts {
            evidence,
            free_evidence,
            verdict,
            ..
        } = self.recorded_facts(ticket.id)?;
        let unreproduced = match &verdict {
            Some(Diagnosis::Unreproduced { file, line, .. }) => Some(unreproduced_claim(
                file,
                *line,
                self.store.newest_build_handoff(ticket.id)?.as_ref(),
            )),
            _ => None,
        };
        let forgiven = self.forgiven_note(ticket.id)?;
        let written = PrWritten {
            changed: describe::block(&changed),
            check: describe::block(&check),
        };
        let (mut changed_edit, mut check_edit) = (None, None);
        // A PR that cannot be read is written as if nobody had edited it.
        if let Some(pr) = open
            && let Ok(Some(body)) = self
                .code_host
                .for_ticket(ticket.id)
                .pr_body(&ticket.repo, pr)
        {
            let template = self.started().pr_template();
            let last = self.store.pr_written(ticket.id)?;
            // A PR written before yardd kept what it wrote: a section that
            // is no handoff's was edited.
            let earlier = match last {
                Some(_) => Vec::new(),
                None => self.store.author_handoffs(ticket.id)?,
            };
            let kept = |name: &str, new: &str, last: Option<&String>| {
                let section = template.handoff_in(&body, name)?;
                let stands = match last {
                    Some(last) => new == last,
                    None => !earlier.iter().any(|handoff| {
                        let block = describe::block(&block_lines(handoff.text(name)));
                        !block.is_empty() && section == describe::unlink_closing(&block).trim_end()
                    }),
                };
                stands.then_some(section)
            };
            changed_edit = kept(
                "changed",
                &written.changed,
                last.as_ref().map(|l| &l.changed),
            );
            check_edit = kept("check", &written.check, last.as_ref().map(|l| &l.check));
        }
        Ok(make(
            ticket,
            &describe::Parts {
                link,
                ticket_body: &ticket.body,
                changed,
                check,
                changed_edit,
                check_edit,
                left_out,
                weakened,
                why_no_test,
                unreproduced,
                decisions,
                evidence,
                free_evidence,
                repairs,
                forgiven: forgiven.as_deref(),
                note: None,
            },
            written,
        ))
    }

    /// Write an open PR's body again, with the repaired merges of main
    /// when there are any. Nothing when no PR is open.
    pub(super) fn set_pr_body(&self, ticket: &Ticket, facts: &Facts) -> Result<(), ConductorError> {
        let Some(pr) = facts.pr else {
            return Ok(());
        };
        let repairs = (!facts.repairs.is_empty()).then(|| merge_note(&facts.repairs));
        self.write_pr_body(ticket, pr, repairs.as_deref())
    }

    /// Whether the ticket has a role or owner decision, which its PR body
    /// lists.
    pub(super) fn has_role_decisions(&self, ticket: TicketId) -> Result<bool, StoreError> {
        let decisions = self.store.decisions(ticket)?;
        Ok(decisions.iter().any(pr_lists))
    }

    /// Whether the worktree's head is a commit other than `head`, the one
    /// the record gives. When it is, append `worktree.moved` with it: the
    /// record takes it as the head, not yet checked.
    pub(super) fn worktree_moved(
        &self,
        ticket: TicketId,
        worktree: &Worktree,
        head: &CommitSha,
    ) -> Result<bool, ConductorError> {
        let commit = self.git.current_head(worktree)?;
        if &commit == head {
            return Ok(false);
        }
        self.append(ticket, &Event::WorktreeMoved { commit })?;
        Ok(true)
    }

    /// Whether `remote` and `head` have the same first parent: `head`
    /// amends `remote`, and the push sends a merge of the two (parks.md, "A
    /// rewritten pushed head", D-894-1). A commit this clone does not hold
    /// is no sibling.
    pub(super) fn siblings(
        &self,
        worktree: &Worktree,
        remote: &CommitSha,
        head: &CommitSha,
    ) -> bool {
        let first = |commit| {
            self.git
                .parents(worktree, commit)
                .ok()
                .and_then(|parents| parents.first().cloned())
        };
        matches!((first(remote), first(head)), (Some(a), Some(b)) if a == b)
    }

    /// Whether a push that rebuilt `head` on `pushed`, the ticket's last
    /// push, stopped before it was recorded or before the branch moved. The
    /// push goes first, then `push.rebuilt`, then the branch moves, so a stop
    /// leaves one of three states, and each is finished here without a
    /// `worktree.moved`, which would clear the check and the reviews of a
    /// tree that did not change (parks.md, "A rewritten pushed head"):
    /// - the push landed and nothing was recorded: the remote head is a
    ///   commit on `pushed` with the tree of `head`. It is recorded and the
    ///   branch moved to it;
    /// - the worktree's head is already such a commit: it is recorded;
    /// - `push.rebuilt` is recorded and the branch is still at the commit it
    ///   replaced, with the tree of `head`: the branch moves to `head`.
    pub(super) fn unrecorded_rebuild(
        &self,
        ticket: TicketId,
        worktree: &Worktree,
        head: &CommitSha,
        pushed: Option<&CommitSha>,
        remote: Option<&CommitSha>,
    ) -> Result<bool, ConductorError> {
        let current = self.git.current_head(worktree)?;
        // `commit` rebuilt `replaced`: its tree, and either the last push as
        // its only parent, or a merge of a sibling of `replaced` (whoever
        // pushed it) and `replaced`. A commit this clone does not hold is
        // nobody's rebuild of ours.
        let rebuilds = |commit: &CommitSha, replaced: &CommitSha| -> bool {
            let Some(parents) = self.git.parents(worktree, commit).ok() else {
                return false;
            };
            let shape = match parents.as_slice() {
                [only] => pushed == Some(only),
                [tip, second] => second == replaced && self.siblings(worktree, tip, replaced),
                _ => false,
            };
            shape
                && matches!(
                    (self.git.tree(worktree, commit), self.git.tree(worktree, replaced)),
                    (Ok(a), Ok(b)) if a == b
                )
        };
        if &current != head && rebuilds(head, &current) {
            self.git.move_branch(worktree, &current, head)?;
            return Ok(true);
        }
        let commit = match remote {
            _ if &current != head => current.clone(),
            Some(remote) if Some(remote) != pushed && remote != head => remote.clone(),
            _ => return Ok(false),
        };
        // The commit a rebuild replaced: the head, or for a recorded one the
        // head the record still names.
        if !rebuilds(&commit, head) {
            return Ok(false);
        }
        let parents = self.git.parents(worktree, &commit)?;
        let Some(tip) = parents.first() else {
            return Ok(false);
        };
        let rebuilt = Event::PushRebuilt {
            replaced: head.clone(),
            remote: tip.clone(),
            commit: commit.clone(),
        };
        self.append(ticket, &rebuilt)?;
        if commit != current {
            self.git.move_branch(worktree, &current, &commit)?;
        }
        Ok(true)
    }

    /// [`Git::locate`] for the ticket: from its saved work unless its newest
    /// move gave work up ([`crate::dispatcher::saved_given_up`]).
    ///
    /// After a move, before the new host has made its worktree: one this
    /// host holds from an earlier stay is removed first, so it is not taken
    /// for the ticket's current one. A move with `--from-branch` that named a
    /// start of its own (`after_job` in `placement.moved`) starts there, and
    /// the host's local branch is reset to it: the commits it holds are the
    /// work given up (D-396-1). A ticket that moved with `saved: "none"`
    /// has no work to restore, and when nothing is pushed either it gets a
    /// fresh worktree from the branch's initial base, not a park.
    pub(super) fn locate(
        &self,
        ticket: &Ticket,
        recorded: &Worktree,
    ) -> Result<Located, ConductorError> {
        let names = ["placement.moved", "worktree.rerooted", WIP_SAVED];
        let events = self.store.newest_named(ticket.id, &names, i64::MAX)?;
        let moved = crate::dispatcher::unrooted_move(&events);
        if moved.is_some() {
            self.git.remove_worktree(&ticket.repo, ticket.id)?;
        }
        let gave_up = moved.filter(|event| event.payload["after_job"].is_i64());
        let start = match gave_up.map(|event| event.payload["saved"].as_str()) {
            Some(Some("none")) => Start::Base,
            Some(Some(commit)) if commit != "branch" => Start::Commit(CommitSha(commit.into())),
            _ if crate::dispatcher::saved_given_up(&events) => Start::Branch,
            _ => kept_save(&events).map_or(Start::Wip, Start::Kept),
        };
        let branch = ticket.branch.as_deref();
        let located = self
            .git
            .locate(&ticket.repo, ticket.id, recorded, branch, &start)?;
        let nothing_saved = moved.is_some_and(|event| event.payload["saved"] == "none");
        if located == Located::Missing && nothing_saved && ticket.branch.is_none() {
            // Never from the wip ref: a save that failed or went unrecorded
            // may have moved it, and that work was given up.
            self.takes_lane_back()?;
            let worktree = self.git.fresh_worktree(&ticket.repo, ticket.id)?;
            let commit = self.git.current_head(&worktree)?;
            return Ok(Located::Rerooted { worktree, commit });
        }
        Ok(located)
    }

    /// Once a pass, before the first step that uses the worktree: when the
    /// recorded one is not on its host under the roots, as after the ticket
    /// moved hosts or the roots changed, the runner makes one from the
    /// ticket's pushed branch or saved head and this appends
    /// `worktree.rerooted`, and `worktree.moved` when its head is not the
    /// recorded one. Whether it moved: the pass folds the record again. With
    /// nothing pushed to start from, the ticket parks `job_failed`.
    pub(super) fn relocate(
        &self,
        located: &mut bool,
        step: Step,
        ticket: &Ticket,
        facts: &Facts,
    ) -> Result<bool, Halt> {
        let Some(recorded) = &facts.worktree else {
            return Ok(false);
        };
        if *located || facts.worktree_removed || matches!(step, Step::Claim | Step::AfterMerge) {
            return Ok(false);
        }
        match self.locate(ticket, recorded)? {
            Located::Here => {
                *located = true;
                Ok(false)
            }
            Located::Rerooted { worktree, commit } => {
                self.record_reroot(ticket.id, facts, recorded, worktree, commit)?;
                *located = true;
                Ok(true)
            }
            Located::Missing => Err(Halt::Park(ParkReport {
                step,
                reason: ParkReason::JobFailed,
                seen: format!(
                    "no worktree at {} and no pushed branch",
                    recorded.path.display()
                ),
                logs: Vec::new(),
            })),
        }
    }

    /// Record that `recorded` was made again as `worktree`, at `commit`.
    fn record_reroot(
        &self,
        ticket: TicketId,
        facts: &Facts,
        recorded: &Worktree,
        worktree: Worktree,
        commit: CommitSha,
    ) -> Result<(), ConductorError> {
        let mut events = vec![Event::WorktreeRerooted {
            from: recorded.path.clone(),
            worktree,
            commit: commit.clone(),
        }];
        if facts.head.as_ref().is_some_and(|head| *head != commit) {
            events.push(Event::WorktreeMoved { commit });
        }
        // One transaction: a pass cut between the two would find the
        // new worktree located and never record its head.
        let rows = events.iter().map(row).collect::<Result<Vec<_>, _>>()?;
        self.store.append_held_all(self.held(ticket), &rows)?;
        Ok(())
    }

    /// The first step after an unpark: whether the worktree, clean, is at a
    /// head other than the one the record gives, as a role that committed a
    /// repair there leaves it. When it is, that head is recorded before any
    /// step judges the old one (a CI failure on it included): a merge of main
    /// onto the recorded head as `wait_ci.merged_main`, which keeps the
    /// reviews (with `merge.resolved` when git's own merge does not give its
    /// tree), and any other commit as `worktree.moved`, which both reviews
    /// read again. A dirty worktree is
    /// left to the step, which parks as before. A worktree this read made
    /// again while a merge repair is pending is recorded here: made at the
    /// recorded path, the step would find it in place and not know that the
    /// merge is gone from it.
    pub(super) fn unparked_head(
        &self,
        ticket: &Ticket,
        facts: &Facts,
    ) -> Result<bool, ConductorError> {
        let (true, false, Some(worktree), Some(recorded)) = (
            facts.unparked,
            facts.worktree_removed,
            &facts.worktree,
            &facts.head,
        ) else {
            return Ok(false);
        };
        // A ticket just moved here has its worktree made by the step.
        if crate::dispatcher::unrooted_move(&self.store.placement_moves(ticket.id)?).is_some() {
            return Ok(false);
        }
        // A worktree not where the record has it is re-rooted by the step.
        match self.locate(ticket, worktree)? {
            Located::Here => {}
            Located::Rerooted {
                worktree: made,
                commit,
            } if facts.merge_repair.is_some() => {
                self.record_reroot(ticket.id, facts, worktree, made, commit)?;
                return Ok(true);
            }
            Located::Rerooted { .. } | Located::Missing => return Ok(false),
        }
        if self.recover_placed_merge(ticket.id, facts, worktree, recorded)? {
            return Ok(true);
        }
        let ticket = ticket.id;
        let commit = self.git.current_head(worktree)?;
        if &commit == recorded || self.git.changed(worktree)? {
            return Ok(false);
        }
        match self.git.is_main_merge(worktree, &commit, recorded)? {
            true => {
                let event = Event::MainMerged {
                    commit: commit.clone(),
                    carried: false,
                };
                self.append_merge(ticket, worktree, event, &commit)?;
            }
            false => self.append(ticket, &Event::WorktreeMoved { commit })?,
        }
        Ok(true)
    }

    /// Whether the worktree's head is a commit other than `head`, the one the
    /// record gives, made while CI was failing or waiting, or before the
    /// local check. A merge of main
    /// onto `head` is the merge a pass made and died before recording: it is
    /// recorded as
    /// [`Event::MainMergedBeforeRerun`]. Any other commit, a merge of another
    /// branch included, is someone's by hand: `worktree.moved`, checked with
    /// no repair.
    pub(super) fn unrecorded_head(
        &self,
        ticket: TicketId,
        worktree: &Worktree,
        head: &CommitSha,
    ) -> Result<bool, ConductorError> {
        let commit = self.git.current_head(worktree)?;
        if &commit == head {
            return Ok(false);
        }
        match self.git.is_main_merge(worktree, &commit, head)? {
            true => {
                let event = Event::MainMergedBeforeRerun {
                    commit: commit.clone(),
                    failed: Vec::new(),
                    check_failed: Vec::new(),
                    carried: false,
                };
                self.append_merge(ticket, worktree, event, &commit)?;
            }
            false => self.append(ticket, &Event::WorktreeMoved { commit })?,
        }
        Ok(true)
    }
}

/// What the PR says of a bug whose cause was found by reading the code alone
/// (descriptions.md, section 4): `build` is the newest build's handoff,
/// which names the test that failed before the fix.
fn unreproduced_claim(file: &str, line: u64, build: Option<&crate::store::Handoff>) -> String {
    let field = |name| {
        build
            .map(|build| build.text(name).trim())
            .unwrap_or_default()
    };
    let test = match (field("failing_test"), field("failure_line")) {
        ("", _) | (_, "") => "No build named a test that failed before the fix.".to_string(),
        (test, line) => {
            format!("This test failed before the fix: {test}\n\nIt failed with: {line}")
        }
    };
    format!(
        "This bug was never reproduced. The cause was found by reading `{file}:{line}`.\n\n{test}"
    )
}

/// The newest save, when the remote refused it and yardd's host keeps it.
fn kept_save(events: &[EventRow]) -> Option<CommitSha> {
    let saved = events.iter().rev().find(|event| event.name == WIP_SAVED)?;
    let commit = saved.payload["commit"].as_str()?;
    (saved.payload["kept"] == true).then(|| CommitSha(commit.into()))
}

/// A handoff field's lines that say something.
fn block_lines(text: &str) -> Option<Vec<String>> {
    let lines: Vec<String> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(str::to_string)
        .collect();
    (!lines.is_empty()).then_some(lines)
}
