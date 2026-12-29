use super::*;

/// A Verifier repeats a finding the fix changed, quoting a line the verified
/// commit no longer holds: that verify is unverified for the finding, the fix
/// is verified once more with a note in the brief, and the ticket does not
/// park `finding_stuck` (D-203-1).
#[test]
fn a_verify_that_repeats_a_finding_with_no_current_quote_does_not_park() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "The parser splits on every comma.".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    let open = |line: &str| JobOutput::Verify {
        quotes: vec![(
            FindingId(1),
            yard::ports::job_runner::Quote {
                file: "src/parse.rs".to_string(),
                line: line.to_string(),
                why: "split_test passes a single field".to_string(),
            },
        )],
        reading: None,
        open: vec![FindingId(1)],
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: Vec::new(),
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
        failed: Vec::new(),
    };
    // Round 1's verify quotes a line its commit holds; round 2's repeats a
    // line the fix replaced; the retry closes the finding.
    world.git.set_absent_lines(&["let fields = s.split(',');"]);
    world.jobs.script(
        JobKind::Verify,
        JobState::Succeeded,
        open("let fields = s.splitn(2, ',');"),
    );
    world.jobs.script(
        JobKind::Verify,
        JobState::Succeeded,
        open("  let fields = s.split(',');"),
    );
    let closed = JobOutput::Verify {
        quotes: Vec::new(),
        reading: None,
        open: Vec::new(),
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: Vec::new(),
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
        failed: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, closed);

    assert_eq!(drive(&world, ticket), Outcome::Done);
    assert!(!world.record(ticket).contains(&"parked".to_string()));
    let kinds = world.job_kinds();
    assert_eq!(kinds.iter().filter(|k| **k == JobKind::Fix).count(), 2);
    let verifies: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Verify)
        .collect();
    assert_eq!(verifies.len(), 3);
    assert!(!verifies[1].brief.contains("Kept open with no quote"));
    assert!(verifies[2].brief.contains("## Kept open with no quote"));
    assert!(verifies[2].brief.contains("## Fix report"));
    let unquoted: Vec<Vec<FindingId>> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter_map(|row| match Event::from_row(&row).unwrap() {
            Event::Verified { unquoted, .. } => Some(unquoted),
            _ => None,
        })
        .collect();
    assert_eq!(unquoted, [vec![], vec![FindingId(1)], vec![]]);
}

/// The fake job runner with something a test makes happen while a job runs:
/// `started` is called with the kind of each job just after it starts, and
/// `wait` before each wait. An error from either is the conductor dying there.
pub(super) struct Hooked<'a> {
    pub(super) inner: &'a FakeJobRunner,
    pub(super) started: &'a dyn Fn(JobKind) -> Result<(), PortError>,
    pub(super) wait: &'a dyn Fn() -> Result<(), PortError>,
}

impl JobRunner for Hooked<'_> {
    fn pick(&self, spec: &JobSpec) -> Option<yard::ports::job_runner::Pick> {
        self.inner.pick(spec)
    }

    fn check_command(&self) -> Option<Vec<String>> {
        self.inner.check_command()
    }

    fn reads_result(&self, kind: JobKind) -> bool {
        self.inner.reads_result(kind)
    }

    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        let handle = self.inner.start(key, spec)?;
        (self.started)(spec.kind)?;
        Ok(handle)
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.inner.find(key)
    }
    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.inner.stop(key)
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        (self.wait)()?;
        self.inner.wait(job)
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.inner.result(job)
    }
}

pub(super) fn died() -> PortError {
    PortError::Failed {
        port: "job_runner",
        message: "the conductor died here".to_string(),
    }
}

/// A pass by lane-a in which its `kind` job outlasts the lease and lane-b
/// takes the ticket before the job ends.
pub(super) fn outlasted(
    world: &World,
    ticket: TicketId,
    kind: JobKind,
) -> Result<Report, ConductorError> {
    let started = |started| {
        if started == kind {
            world.clock.advance(LEASE);
            world.store.claim(ticket, "lane-b", LEASE).unwrap();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    conductor.run(ticket)
}

pub(super) fn claim_lost(result: Result<Report, ConductorError>) -> bool {
    matches!(
        result,
        Err(ConductorError::Store(StoreError::ClaimLost { holder, .. })) if holder == "lane-a"
    )
}

pub(super) fn one_finding(world: &World) {
    let findings = vec![(
        "The widget drops its fourth item.".to_string(),
        Cause::Implementation,
    )];
    let review = JobOutput::Review {
        findings,
        blocks_main: Vec::new(),
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
}

#[test]
fn a_step_that_outlasts_its_lease_appends_nothing_once_another_lane_holds_the_ticket() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);

    assert!(claim_lost(outlasted(&world, ticket, JobKind::Build)));
    assert_eq!(world.record(ticket), ["claim.done", "questions.done"]);

    // The lane that holds the ticket now carries it to the end, and the
    // record shows one build: its own.
    assert_eq!(world.conductor("lane-b").run(ticket).unwrap(), done());
    let builds = world.record(ticket);
    let builds = builds.iter().filter(|name| *name == "build.done");
    assert_eq!(builds.count(), 1);
}

#[test]
fn a_review_whose_claim_is_lost_leaves_no_findings_behind() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    one_finding(&world);

    assert!(claim_lost(outlasted(&world, ticket, JobKind::Review)));

    // Neither half of the review was written: no finding the record cannot
    // see, and no `review.done`.
    assert_eq!(world.store.open_findings(ticket).unwrap(), Vec::new());
    assert_eq!(world.record(ticket).last().unwrap(), "wait_ci.done");
}

#[test]
fn a_verify_whose_claim_is_lost_closes_no_finding() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    one_finding(&world);
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));
    let caught_up = FakeCodeHost::snapshot(&sha("c2"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), caught_up).unwrap();

    assert!(claim_lost(outlasted(&world, ticket, JobKind::Verify)));
    assert_eq!(world.store.open_findings(ticket).unwrap().len(), 1);
    assert_eq!(world.record(ticket).last().unwrap(), "wait_ci.done");

    // The holder verifies for itself, and only then does the ticket merge.
    assert_eq!(world.conductor("lane-b").run(ticket).unwrap(), done());
    assert_eq!(world.store.open_findings(ticket).unwrap(), Vec::new());
    let record = world.record(ticket);
    assert_eq!(
        record[record.len() - 5..],
        [
            "verify.done",
            "merge.done",
            "after_merge.worktree_removed",
            "after_merge.branch_deleted",
            "after_merge.done"
        ]
    );
}

#[test]
fn a_pass_that_dies_with_a_job_running_does_not_start_that_job_twice() {
    let dies_after_start = Hooked {
        inner: &FakeJobRunner::new(),
        started: &|_| Err(died()),
        wait: &|| Ok(()),
    };
    let dies_in_wait = Hooked {
        inner: &FakeJobRunner::new(),
        started: &|_| Ok(()),
        wait: &|| Err(died()),
    };
    for (jobs, handle) in [(dies_after_start, None), (dies_in_wait, Some("job-1"))] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        let jobs = Hooked {
            inner: &world.jobs,
            ..jobs
        };
        let conductor = Conductor {
            fresh: None,
            hosts: None,
            others: None,
            jobs: &jobs,
            ..world.conductor("lane-a")
        };
        assert!(matches!(
            conductor.run(ticket),
            Err(ConductorError::Port(_))
        ));

        // The job's row was written before the runner started it, with the
        // handle only when the pass lived long enough to record it.
        let left = world.store.jobs(ticket).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].handle.as_deref(), handle);
        assert_eq!(left[0].state, None);
        assert_eq!(
            world.jobs.find(&left[0].key).unwrap(),
            Some(JobHandle("job-1".to_string()))
        );

        // The next pass waits on that job (the question pass) instead of
        // starting another.
        assert_eq!(world.run(ticket), done());
        assert_eq!(
            world.job_kinds(),
            [
                JobKind::Questions,
                JobKind::Build,
                JobKind::Check,
                JobKind::Review,
                JobKind::Behaviour
            ]
        );
        let jobs = world.store.jobs(ticket).unwrap();
        assert_eq!(jobs.len(), 5);
        assert_eq!(jobs[0].handle.as_deref(), Some("job-1"));
        assert!(
            jobs.iter()
                .all(|job| job.state == Some(JobState::Succeeded))
        );
    }
}

#[test]
fn a_pass_that_dies_after_opening_the_pr_finds_that_pr_again() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);

    // An earlier pass opened the PR for the branch and died before it could
    // append `open_pr.done`.
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    let pr = world.code_host.open_pr(&open_pr(&worktree, "c1")).unwrap();

    assert_eq!(world.run(ticket), done());
    assert_eq!(world.code_host.opened().len(), 1);
    let events = world.store.events(ticket).unwrap();
    let opened = events.iter().find(|event| event.name == "open_pr.done");
    assert_eq!(
        opened.unwrap().payload,
        serde_json::json!({ "pr": pr, "node": "publish", "outcome": "done" })
    );

    // Once that PR is no longer open, the branch gets a new one.
    let again = world.code_host.open_pr(&open_pr(&worktree, "c1")).unwrap();
    assert_ne!(again, pr);
}

#[test]
fn a_pr_merged_or_closed_outside_is_seen_even_at_a_head_that_was_not_pushed() {
    for state in [PrState::Merged, PrState::Closed] {
        let world = World::publish_first();
        let ticket = world.ticket(TicketKind::Task, &[]);
        one_finding(&world);
        // The fix is pushed as c2 while GitHub still shows the PR at c1.
        assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));

        // Someone merges or closes the PR as it stands, at c1.
        let mut snapshot = FakeCodeHost::snapshot(&sha("c1"), CheckState::Passed);
        snapshot.state = state;
        snapshot.checks.clear();
        world.code_host.set_pr(PrNumber(1), snapshot).unwrap();

        match (state, world.run(ticket).outcome) {
            (PrState::Merged, Outcome::Done) => {
                assert_eq!(world.record(ticket).last().unwrap(), "after_merge.done");
            }
            (PrState::Closed, Outcome::Park(report)) => {
                assert_eq!(report.reason, ParkReason::PrClosed);
            }
            (_, outcome) => panic!("{state:?}: unexpected {outcome:?}"),
        }
    }
}

/// The fake GitHub with a rate limit a test turns on and off: on opening the
/// PR, or on reading it.
pub(super) struct Limited<'a> {
    pub(super) inner: &'a FakeCodeHost,
    pub(super) on_open: Cell<bool>,
    pub(super) on_read: Cell<bool>,
    /// Merges GitHub refuses with a 405 before it lets one through.
    pub(super) refusals: Cell<u32>,
    /// Reading the runs of the pending checks fails, as on a GitHub error.
    pub(super) runs_down: Cell<bool>,
    /// Called after each read of the PR: something that lands between the
    /// pass reading the record and placing the ticket.
    pub(super) after_read: &'a dyn Fn(),
    /// Called as the PR opens: something that lands after the caller built
    /// the request and before GitHub opens the PR.
    pub(super) before_open: &'a dyn Fn(),
    /// Called as the merge call starts: something that lands during it.
    pub(super) before_merge: &'a dyn Fn(),
}

const LIMIT_WAIT: Duration = Duration::from_secs(300);

fn limited(on: &Cell<bool>) -> Result<(), PortError> {
    match on.get() {
        true => Err(PortError::RateLimited {
            port: "github",
            wait: LIMIT_WAIT,
            message: "rate limited".to_string(),
            held_by: yard::ports::HeldBy::Port,
        }),
        false => Ok(()),
    }
}

impl GitHub for Limited<'_> {
    fn commit_runs(
        &self,
        repo: &str,
        commit: &str,
    ) -> Result<Vec<yard::ports::github::CommitRun>, PortError> {
        self.inner.commit_runs(repo, commit)
    }

    fn ended_runs(
        &self,
        repo: &str,
        commit: &CommitSha,
        runs: &[yard::ports::github::RunAttempt],
    ) -> Result<Vec<yard::ports::github::RunAttempt>, PortError> {
        self.inner.ended_runs(repo, commit, runs)
    }
    fn pending_runs(&self, _repo: &str, _reference: &str) -> Result<Vec<Check>, PortError> {
        match self.runs_down.get() {
            true => Err(PortError::Failed {
                port: "github",
                message: "500 reading the runs".to_string(),
            }),
            false => Ok(Vec::new()),
        }
    }

    fn open_pr(&self, request: &OpenPr) -> Result<PrNumber, PortError> {
        limited(&self.on_open)?;
        (self.before_open)();
        self.inner.open_pr(request)
    }

    fn find_pr(
        &self,
        repo: &str,
        branch: &str,
        created_since: Option<Timestamp>,
    ) -> Result<Option<PrNumber>, PortError> {
        self.inner.find_pr(repo, branch, created_since)
    }

    fn fetch_pr(&self, repo: &str, pr: PrNumber) -> Result<PrSnapshot, PortError> {
        limited(&self.on_read)?;
        let snapshot = self.inner.fetch_pr(repo, pr)?;
        (self.after_read)();
        Ok(snapshot)
    }

    fn post_status(
        &self,
        repo: &str,
        commit: &CommitSha,
        status: ReviewStatus,
    ) -> Result<(), PortError> {
        self.inner.post_status(repo, commit, status)
    }

    fn set_pr_body(&self, repo: &str, pr: PrNumber, body: &str) -> Result<(), PortError> {
        self.inner.set_pr_body(repo, pr, body)
    }

    fn set_pr_title(&self, repo: &str, pr: PrNumber, title: &str) -> Result<(), PortError> {
        self.inner.set_pr_title(repo, pr, title)
    }

    fn mark_ready(&self, repo: &str, pr: PrNumber) -> Result<(), PortError> {
        self.inner.mark_ready(repo, pr)
    }

    fn merge(
        &self,
        repo: &str,
        pr: PrNumber,
        head: &CommitSha,
        squash: &Squash,
    ) -> Result<CommitSha, PortError> {
        (self.before_merge)();
        if self.refusals.get() > 0 {
            self.refusals.set(self.refusals.get() - 1);
            return Err(PortError::NotMergeable {
                port: "github",
                message: "Base branch was modified".to_string(),
            });
        }
        self.inner.merge(repo, pr, head, squash)
    }

    fn post_resolution(
        &self,
        repo: &str,
        issue: IssueNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        self.inner.post_resolution(repo, issue, marker, body)
    }

    fn close_issue(
        &self,
        repo: &str,
        issue: IssueNumber,
        how: IssueClose,
    ) -> Result<(), PortError> {
        self.inner.close_issue(repo, issue, how)
    }

    fn close_pr(
        &self,
        repo: &str,
        pr: PrNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        self.inner.close_pr(repo, pr, marker, body)
    }

    fn rerun_failed(&self, repo: &str, commit: &CommitSha) -> Result<Rerun, PortError> {
        self.inner.rerun_failed(repo, commit)
    }

    fn past_reruns(&self, repo: &str, commit: &CommitSha) -> Result<Reruns, PortError> {
        self.inner.past_reruns(repo, commit)
    }

    fn ended_failed_logs(
        &self,
        repo: &str,
        commit: &CommitSha,
    ) -> Result<Vec<yard::ports::github::FailedLog>, PortError> {
        self.inner.ended_failed_logs(repo, commit)
    }

    fn failed_logs(
        &self,
        repo: &str,
        commit: &CommitSha,
    ) -> Result<Vec<yard::ports::github::FailedLog>, PortError> {
        self.inner.failed_logs(repo, commit)
    }

    fn base_ci(&self, repo: &str) -> Result<BaseCi, PortError> {
        self.inner.base_ci(repo)
    }
}

/// #172: GitHub's 405 on a merge ends the pass as a wait at the merge step,
/// not an error `yardd` counts toward `pass_failed`; the next pass merges.
#[test]
fn a_refused_merge_ends_the_pass_as_a_wait_and_the_next_pass_merges() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let github = Limited {
        inner: &world.code_host,
        on_open: Cell::new(false),
        on_read: Cell::new(false),
        refusals: Cell::new(1),
        runs_down: Cell::new(false),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &|| {},
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        code_host: &github,
        ..world.conductor("lane-a")
    };

    let report = conductor.run(ticket).unwrap();

    let on = Wait::MergeRefused("Base branch was modified".to_string());
    assert_eq!(
        report.outcome,
        Outcome::Wait {
            step: Step::Merge,
            on
        }
    );
    assert_eq!(world.record(ticket).last().unwrap(), "merge.refused");
    assert_eq!(
        world.store.runs(ticket).unwrap()[0].outcome.as_deref(),
        Some("wait")
    );
    assert_eq!(conductor.run(ticket).unwrap(), done());
}

/// A pass whose GitHub call is rate limited ends as a wait at the step the
/// call blocked, appends nothing for it, and the next pass goes on.
#[test]
fn a_rate_limited_call_ends_the_pass_as_a_wait_and_the_next_pass_goes_on() {
    for (on_open, step, record) in [
        (true, Step::OpenPr, 5),
        // The PR opens; the read after it is limited.
        (false, Step::WaitCi, 6),
    ] {
        let world = World::publish_first();
        let ticket = world.ticket(TicketKind::Task, &[]);
        let github = Limited {
            inner: &world.code_host,
            on_open: Cell::new(on_open),
            on_read: Cell::new(!on_open),
            refusals: Cell::new(0),
            runs_down: Cell::new(false),
            after_read: &|| {},
            before_open: &|| {},
            before_merge: &|| {},
        };
        let conductor = Conductor {
            fresh: None,
            hosts: None,
            others: None,
            code_host: &github,
            ..world.conductor("lane-a")
        };

        let report = conductor.run(ticket).unwrap();

        let wait = Wait::RateLimited(LIMIT_WAIT);
        assert_eq!(report.outcome, Outcome::Wait { step, on: wait });
        assert_eq!(
            world.record(ticket).len(),
            record,
            "{:?}",
            world.record(ticket)
        );
        assert_eq!(
            world.store.runs(ticket).unwrap()[0].outcome.as_deref(),
            Some("wait")
        );

        github.on_open.set(false);
        github.on_read.set(false);
        assert_eq!(conductor.run(ticket).unwrap(), done());
    }
}

/// #172: after a 405, a read that says the branch is behind main merges main.
/// When the read is stale and main is in the branch already, the pass tries
/// the merge again instead of parking with `merge_conflict`; and a behind
/// merge is bounded by the refusals, not the two-merge conflict cap.
#[test]
fn a_behind_read_after_a_refusal_neither_parks_on_a_stale_read_nor_on_the_conflict_cap() {
    for capped in [false, true] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        let github = Limited {
            inner: &world.code_host,
            on_open: Cell::new(false),
            on_read: Cell::new(false),
            refusals: Cell::new(1),
            runs_down: Cell::new(false),
            after_read: &|| {},
            before_open: &|| {},
            before_merge: &|| {},
        };
        let conductor = Conductor {
            fresh: None,
            hosts: None,
            others: None,
            code_host: &github,
            ..world.conductor("lane-a")
        };
        let first = conductor.run(ticket).unwrap().outcome;
        assert!(
            matches!(
                first,
                Outcome::Wait {
                    step: Step::Merge,
                    ..
                }
            ),
            "{first:?}"
        );
        let mut read = world.code_host.fetch_pr(REPO, PrNumber(1)).unwrap();
        read.behind = true;
        let head = read.head.clone();
        world.code_host.set_pr(PrNumber(1), read).unwrap();

        if capped {
            // Two merges of main on the head: the conflict cap is spent.
            for _ in 0..2 {
                let commit = head.clone();
                world.append(
                    ticket,
                    &Event::MainMerged {
                        commit,
                        carried: false,
                    },
                );
            }
            world.git.set_merge_main(MergeMain::Merged(sha("m1")));
            let report = conductor.run(ticket).unwrap();
            assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
            let merges = world.record(ticket);
            let merges = merges.iter().filter(|n| *n == "wait_ci.merged_main");
            assert_eq!(merges.count(), 3);
        } else {
            world.git.set_merge_main(MergeMain::UpToDate);
            assert_eq!(conductor.run(ticket).unwrap(), done());
        }
    }
}

/// #171: a behind read after a refusal judges the checks before it merges
/// main: a failed check is rerun, never merged over when main is in already.
#[test]
fn a_behind_read_after_a_refusal_with_a_failed_check_reruns_and_does_not_merge() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let github = Limited {
        inner: &world.code_host,
        on_open: Cell::new(false),
        on_read: Cell::new(false),
        refusals: Cell::new(1),
        runs_down: Cell::new(false),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &|| {},
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        code_host: &github,
        ..world.conductor("lane-a")
    };
    conductor.run(ticket).unwrap();
    let mut read = world.code_host.fetch_pr(REPO, PrNumber(1)).unwrap();
    read.behind = true;
    read.checks[0].state = CheckState::Failed;
    let head = read.head.clone();
    world.code_host.set_pr(PrNumber(1), read).unwrap();
    world.git.set_merge_main(MergeMain::UpToDate);

    let report = conductor.run(ticket).unwrap();
    assert_ne!(report, done());
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));
    assert_eq!(world.code_host.reruns(), [head]);
}

pub(super) const ISSUE: IssueNumber = IssueNumber(9);

impl World {
    /// A task with GitHub issue #9; `internal` keeps it unpublished.
    pub(super) fn published(&self, internal: bool) -> TicketId {
        let new = NewTicket {
            github_issue: Some(ISSUE),
            repo: REPO.to_string(),
            title: "Add the widget".to_string(),
            body: "It should hold three items.".to_string(),
            kind: TicketKind::Task,
            internal,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        };
        self.store.new_ticket(&new).unwrap().id
    }

    pub(super) fn append(&self, ticket: TicketId, event: &Event) {
        let (name, payload) = event.to_row().unwrap();
        self.store.append_event(ticket, &name, &payload).unwrap();
    }

    pub(super) fn worktree(&self, ticket: TicketId) -> Worktree {
        self.git.worktree(REPO, ticket).unwrap()
    }
}

/// The after-merge part of a record, in order.
pub(super) fn after_merge(world: &World, ticket: TicketId) -> Vec<String> {
    let record = world.record(ticket);
    let from = record.iter().position(|name| name == "merge.done");
    record[from.map_or(0, |at| at + 1)..].to_vec()
}

pub(super) const ALL_SUB_STEPS: [&str; 5] = [
    "after_merge.noted",
    "after_merge.issue_closed",
    "after_merge.worktree_removed",
    "after_merge.branch_deleted",
    "after_merge.done",
];

#[test]
fn a_merged_ticket_gets_one_note_without_its_decisions_its_issue_closed_and_its_worktree_removed() {
    use yard::store::DecisionKind::{Owner, Team};

    let world = World::new();
    let ticket = world.published(false);
    let decide = |kind, text, doc, by| {
        world
            .store
            .record_decision(ticket, kind, text, doc, None, by)
            .unwrap()
    };
    decide(
        Owner,
        "Abandoned extensions get a notice that fades after 10 s",
        Some("docs/tui.md"),
        None,
    );
    // Not ratified, so not acted on and not published.
    decide(Team, "Use a modal instead.", None, None);
    decide(Team, "Keep one note per ticket.", None, Some("flywheel"));

    assert_eq!(world.run(ticket), done());

    assert_eq!(after_merge(&world, ticket), ALL_SUB_STEPS);
    // The decisions stay in yard: the issue is public (descriptions.md,
    // amendment 2).
    let note = "<!-- yard:resolution t-1 -->\n\nResolved by #1, merged as merge-c1.";
    assert_eq!(world.code_host.comments(), [(ISSUE, note.to_string())]);
    assert_eq!(
        world.code_host.closed_issues(),
        [(ISSUE, IssueClose::Completed)]
    );
    assert_eq!(world.git.removed(), [world.worktree(ticket)]);

    // A finished ticket publishes nothing again.
    assert_eq!(world.run(ticket), done());
    assert_eq!(world.code_host.comments().len(), 1);
}

#[test]
fn a_ticket_closed_without_a_pr_gets_the_note_and_its_worktree_is_removed() {
    let world = World::new();
    let ticket = world.published(false);
    // A lane got as far as its worktree, then the ticket was abandoned.
    world.append(
        ticket,
        &Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
    );
    world.append(
        ticket,
        &Event::CloseRequested {
            reason: "duplicate of t-4.".to_string(),
            by: "surveyor".to_string(),
        },
    );

    assert_eq!(world.run(ticket), done());

    assert!(world.jobs.started().is_empty());
    assert!(world.code_host.opened().is_empty());
    let note = "<!-- yard:resolution t-1 -->\n\nClosed without a merge.";
    assert_eq!(world.code_host.comments(), [(ISSUE, note.to_string())]);
    assert_eq!(
        world.code_host.closed_issues(),
        [(ISSUE, IssueClose::NotPlanned)]
    );
    assert_eq!(world.git.removed(), [world.worktree(ticket)]);
    // The worktree is saved to its ref before anything is removed.
    assert_eq!(after_merge(&world, ticket)[2], "close.saved");
    assert_eq!(after_merge(&world, ticket)[3..], ALL_SUB_STEPS);
    assert_eq!(
        world.git.closed(ticket),
        Some(CommitSha("saved-t-1".to_string()))
    );
    assert_eq!(
        world.store.ticket(ticket).unwrap().state,
        TicketState::Closed
    );
}

#[test]
fn a_ticket_closed_with_no_worktree_in_the_record_still_has_any_worktree_removed() {
    // The claim step made the worktree and the pass died before `claim.done`:
    // the record names nothing, but the worktree is there.
    let world = World::new();
    let ticket = world.published(false);
    world.append(
        ticket,
        &Event::CloseRequested {
            reason: "won't do".to_string(),
            by: "surveyor".to_string(),
        },
    );
    assert_eq!(world.run(ticket), done());
    assert_eq!(world.code_host.comments().len(), 1);
    assert_eq!(world.git.removed(), [world.worktree(ticket)]);
    assert_eq!(after_merge(&world, ticket)[1..], ALL_SUB_STEPS);
}

#[test]
fn a_ticket_abandoned_after_a_claim_conflict_has_its_worktree_removed() {
    let world = World::new();
    let ticket = world.published(false);
    world.git.set_merge_main(MergeMain::Conflict {
        main: sha("main1"),
        paths: vec!["src/lib.rs".to_string()],
    });
    let parked = world.run(ticket);
    assert!(matches!(parked.outcome, Outcome::Park(_)), "{parked:?}");
    assert!(!world.record(ticket).contains(&"claim.done".to_string()));

    world.append(
        ticket,
        &Event::CloseRequested {
            reason: "duplicate of t-4.".to_string(),
            by: "surveyor".to_string(),
        },
    );
    assert_eq!(world.run(ticket), done());

    assert_eq!(world.git.removed(), [world.worktree(ticket)]);
    assert_eq!(
        world.store.ticket(ticket).unwrap().state,
        TicketState::Closed
    );
}

#[test]
fn a_ticket_asked_to_close_is_closed_while_its_blockers_are_open() {
    let world = World::new();
    let blocker = world.published(false);
    let blocked = world.ticket(TicketKind::Task, &[blocker]);
    world.append(
        blocked,
        &Event::CloseRequested {
            reason: "duplicate of t-4.".to_string(),
            by: "surveyor".to_string(),
        },
    );

    assert_eq!(world.run(blocked), done());

    assert!(world.jobs.started().is_empty());
    assert_eq!(
        after_merge(&world, blocked)[1..],
        [
            "after_merge.worktree_removed",
            "after_merge.branch_deleted",
            "after_merge.done"
        ]
    );
    assert_eq!(
        world.store.ticket(blocked).unwrap().state,
        TicketState::Closed
    );
    assert_eq!(
        world.store.ticket(blocker).unwrap().state,
        TicketState::Open
    );
    // Still one holder: another lane cannot take the ticket mid-close.
    assert!(
        world
            .store
            .claim_for_close(blocked, "lane-b", LEASE)
            .is_err()
    );
}

/// A ticket whose lane pushed and opened PR #1, asked to close with `reason`.
pub(super) fn asked_to_close_with_an_open_pr(world: &World, reason: &str) -> TicketId {
    asked_to_close(world, reason, true)
}

/// As [`asked_to_close_with_an_open_pr`]; with `recorded` false the PR opened
/// but its `PrOpened` event was lost, as after a crash between the two.
fn asked_to_close(world: &World, reason: &str, recorded: bool) -> TicketId {
    let ticket = world.published(false);
    world.append(
        ticket,
        &Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
    );
    world.append(ticket, &Event::Pushed { commit: sha("c1") });
    let pr = world
        .code_host
        .open_pr(&open_pr(&world.worktree(ticket), "c1"))
        .unwrap();
    if recorded {
        world.append(ticket, &Event::PrOpened { pr });
    }
    world.append(
        ticket,
        &Event::CloseRequested {
            reason: reason.to_string(),
            by: "surveyor".to_string(),
        },
    );
    ticket
}

/// A close request whose PR the record has no number for: the PR is found by
/// its branch, closed, and its branch deleted.
#[test]
fn a_close_request_finds_a_pr_whose_opening_the_record_lost_and_closes_it() {
    let world = World::new();
    let ticket = asked_to_close(&world, "won't do.", false);
    world
        .code_host
        .set_pr_created(PrNumber(1), Timestamp(1_000));

    assert_eq!(world.run(ticket), done());

    let body = "<!-- yard:pr-closed t-1 -->\n\nClosed without a merge.";
    assert_eq!(
        world.code_host.pr_comments(),
        [(PrNumber(1), body.to_string())]
    );
    assert_eq!(
        world.code_host.fetch_pr(REPO, PrNumber(1)).unwrap().state,
        PrState::Closed
    );
    assert!(
        world
            .record(ticket)
            .contains(&"after_merge.pr_closed".to_string())
    );
    assert_eq!(world.git.deleted_branches(), ["yard/t-1"]);
    assert_eq!(
        world.code_host.closed_issues(),
        [(ISSUE, IssueClose::NotPlanned)]
    );
}

/// A merge that lands between the read of the PR and its close wins: the
/// ticket is merged, not closed without a merge.
#[test]
fn a_merge_that_wins_the_race_with_a_close_request_makes_the_ticket_merged() {
    let world = World::new();
    let ticket = asked_to_close_with_an_open_pr(&world, "duplicate of t-4.");
    world.code_host.merge_during_next_close();

    assert_eq!(world.run(ticket), done());

    assert!(
        !world
            .record(ticket)
            .contains(&"after_merge.pr_closed".to_string())
    );
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
    let note = "<!-- yard:resolution t-1 -->\n\nResolved by #1, merged as merge-c1.";
    assert_eq!(world.code_host.comments(), [(ISSUE, note.to_string())]);
    assert_eq!(
        world.code_host.closed_issues(),
        [(ISSUE, IssueClose::Completed)]
    );
    assert_eq!(world.git.deleted_branches(), ["yard/t-1"]);
}

/// Console posts, settled decisions and a close reason, for a ticket closed
/// with its PR merged or not: none of them reaches the issue or the PR
/// (descriptions.md, amendment 2).
fn decided_and_asked_to_close(world: &World) -> TicketId {
    use yard::store::DecisionKind::{Owner, Role};
    use yard::store::{NewPost, OwnerSaid, PostKind};
    let ticket = asked_to_close_with_an_open_pr(world, "duplicate of t-4.");
    let tick = || world.clock.advance(std::time::Duration::from_millis(5));
    world
        .store
        .record_owner_said(&OwnerSaid {
            ticket: Some(ticket),
            topic: None,
            text: "Drop it",
            recorded_by: "surveyor",
            said_at: world.store.now(),
        })
        .unwrap();
    tick();
    let decide = |kind, text, by| {
        world
            .store
            .record_decision(ticket, kind, text, Some("docs/tui.md"), None, by)
            .unwrap();
    };
    decide(Owner, "Keep the gear", None);
    decide(Role, "Split the widget", Some("flywheel"));
    tick();
    let body = r#"{"topic": "t", "keep_list": false, "title": "Refuse?", "context": [], "options": [{"key": "A", "label": "Refuse", "recommended": true, "for": [], "against": []}], "recommendation": "A."}"#;
    let question = world
        .store
        .new_post(&NewPost {
            sender: "surveyor".into(),
            addressee: Some("owner".into()),
            kind: PostKind::Question,
            ticket: Some(ticket),
            reply_to: None,
            body: body.into(),
        })
        .unwrap();
    tick();
    world
        .store
        .new_post(&NewPost {
            sender: "owner".into(),
            addressee: None,
            kind: PostKind::Answer,
            ticket: None,
            reply_to: Some(question.id),
            body: "A. Reject it".into(),
        })
        .unwrap();
    ticket
}

#[test]
fn a_ticket_closed_without_a_merge_posts_no_decision_post_or_reason_to_github() {
    let world = World::new();
    let ticket = decided_and_asked_to_close(&world);

    assert_eq!(world.run(ticket), done());

    let note = "<!-- yard:resolution t-1 -->\n\nClosed without a merge.";
    assert_eq!(world.code_host.comments(), [(ISSUE, note.to_string())]);
    let body = "<!-- yard:pr-closed t-1 -->\n\nClosed without a merge.";
    assert_eq!(
        world.code_host.pr_comments(),
        [(PrNumber(1), body.to_string())]
    );
}

#[test]
fn a_ticket_closed_as_its_pr_merges_posts_no_decision_post_or_reason_to_github() {
    let world = World::new();
    let ticket = decided_and_asked_to_close(&world);
    world.code_host.merge_during_next_close();

    assert_eq!(world.run(ticket), done());

    let notes = world.code_host.comments();
    assert_eq!(notes.len(), 1);
    let note = &notes[0].1;
    assert!(
        note.starts_with("<!-- yard:resolution t-1 -->\n\nResolved by #1"),
        "{note}"
    );
    assert_eq!(note.lines().count(), 3, "{note}");
    let posted = notes
        .into_iter()
        .map(|(_, text)| text)
        .chain(
            world
                .code_host
                .pr_comments()
                .into_iter()
                .map(|(_, text)| text),
        )
        .collect::<Vec<_>>();
    for text in &posted {
        for said in [
            "Drop it",
            "Keep the gear",
            "Split the widget",
            "Reject it",
            "duplicate",
            "D-1-",
            "docs/tui.md",
        ] {
            assert!(!text.contains(said), "{said} in {text}");
        }
    }
}

/// Identities ticket 17: a close of an unmerged ticket stops its job and
/// saves its worktree first. A save that fails removes nothing: the ticket
/// stays open and parks `job_failed` for the closer; an unpark ends the
/// request, and a later close tries the save again.
#[test]
fn a_close_whose_save_fails_parks_for_the_closer_and_an_unpark_ends_the_request() {
    let world = World::new();
    let ticket = world.published(false);
    let worktree = world.worktree(ticket);
    world.append(
        ticket,
        &Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: worktree.clone(),
        },
    );
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let job = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    world.git.set_uncommitted(&["src/new.rs"]);
    world.append(
        ticket,
        &Event::CloseRequested {
            reason: "split into t-4.".to_string(),
            by: "coordinator".to_string(),
        },
    );
    world.git.fail_next_save();

    let report = world.run(ticket);

    assert!(matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    let events = world.store.events(ticket).unwrap();
    let last = events.last().unwrap();
    assert_eq!(last.name, "parked");
    assert_eq!(last.payload["reason"], "job_failed");
    assert_eq!(last.payload["for"], "coordinator");
    let seen = last.payload["seen"].as_str().unwrap();
    assert!(seen.contains("refs/yard/closed/t-1"), "{seen}");
    assert!(seen.contains("refused by the fake remote"), "{seen}");
    // The job is stopped, with what the worktree held and why.
    assert!(world.store.unfinished_jobs(ticket).unwrap().is_empty());
    let stopped = events
        .iter()
        .find(|event| event.name == "job.stopped")
        .unwrap();
    assert_eq!(stopped.payload["job"], job.id.0);
    assert_eq!(stopped.payload["by"], "coordinator");
    assert_eq!(stopped.payload["why"], "ticket closed");
    assert_eq!(
        stopped.payload["uncommitted"],
        serde_json::json!(["src/new.rs"])
    );
    // Nothing is removed or closed: the worktree, the branch and the issue.
    assert!(world.git.removed().is_empty());
    assert!(world.git.deleted_branches().is_empty());
    assert!(world.git.has_worktree(ticket));
    assert!(world.code_host.closed_issues().is_empty());
    assert_ne!(
        world.store.ticket(ticket).unwrap().state,
        TicketState::Closed
    );
    // A parked close is not relaunched as a close request.
    assert!(world.store.close_requested().unwrap().is_empty());

    // An unpark ends the close request: nothing is closed or removed, and a
    // later, separate close asks anew and saves.
    world.append(
        ticket,
        &Event::Unparked {
            by: "flywheel".to_string(),
            ruling: None,
            findings: Vec::new(),
            not_a_gap: false,
            causes: Default::default(),
            ci_job: None,
            waive_proof: false,
            recheck: false,
            why: None,
            pushed: None,
        },
    );
    assert!(world.store.close_requested().unwrap().is_empty());
    world.append(
        ticket,
        &Event::CloseRequested {
            reason: "split into t-4.".to_string(),
            by: "coordinator".to_string(),
        },
    );
    assert_eq!(world.store.close_requested().unwrap(), [ticket]);
    assert_eq!(world.run(ticket), done());

    assert_eq!(
        world.git.closed(ticket),
        Some(CommitSha("saved-t-1".to_string()))
    );
    assert_eq!(world.git.removed(), [worktree]);
    assert_eq!(
        world.store.ticket(ticket).unwrap().state,
        TicketState::Closed
    );
}

/// After a close's failed save parks and is unparked, the close is over: the
/// ticket's own steps run again (the stopped job's step included) and the
/// worktree is not removed or saved by a close nobody asked for again.
#[test]
fn an_unpark_after_a_close_whose_save_failed_runs_the_ticket_not_the_close() {
    let world = World::new();
    let ticket = world.published(false);
    let worktree = world.worktree(ticket);
    world.append(
        ticket,
        &Event::Claimed {
            holder: "lane-a".to_string(),
            worktree,
        },
    );
    let run = world.store.start_run(ticket, "test-host").unwrap();
    world.store.new_job(run, ticket, JobKind::Build).unwrap();
    world.append(
        ticket,
        &Event::CloseRequested {
            reason: "split into t-4.".to_string(),
            by: "coordinator".to_string(),
        },
    );
    world.git.fail_next_save();
    assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));
    world.append(
        ticket,
        &Event::Unparked {
            by: "flywheel".to_string(),
            ruling: None,
            findings: Vec::new(),
            not_a_gap: false,
            causes: Default::default(),
            ci_job: None,
            waive_proof: false,
            recheck: false,
            why: None,
            pushed: None,
        },
    );

    world.run(ticket);

    let record = world.record(ticket);
    assert!(record.contains(&"build.done".to_string()), "{record:?}");
    assert_eq!(world.git.save_attempts(), 1, "{record:?}");
    assert!(world.git.closed(ticket).is_none());
    // The ticket then merged by its own path, not as a close.
    assert!(record.contains(&"merge.done".to_string()), "{record:?}");
}

/// A failed save for a yardd-requested close needs a role that can act, not
/// a park addressed to yardd itself. The work stays until a later close.
#[test]
fn a_failed_yardd_close_save_parks_for_the_repos_role() {
    let world = World::new();
    let ticket = world.published(false);
    let worktree = world.worktree(ticket);
    world.append(
        ticket,
        &Event::Claimed {
            holder: "lane-a".into(),
            worktree,
        },
    );
    world.append(
        ticket,
        &Event::CloseRequested {
            reason: "split into t-4".into(),
            by: "yardd".into(),
        },
    );
    world.git.fail_next_save();

    assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));
    let events = world.store.events(ticket).unwrap();
    let park = events.iter().find(|event| event.name == "parked").unwrap();
    assert_eq!(park.payload["reason"], "job_failed");
    assert_eq!(park.payload["for"], "switchyard");
    assert!(world.git.has_worktree(ticket));
    assert_ne!(
        world.store.ticket(ticket).unwrap().state,
        TicketState::Closed
    );
}

/// A `close.saved` from an earlier try does not stand for the worktree as it
/// is now: a retry before the worktree is removed saves it again, so what was
/// changed after the first save is in the ref.
#[test]
fn a_retried_close_saves_the_worktree_again_before_removing_it() {
    let world = World::new();
    let ticket = asked_to_close_with_an_open_pr(&world, "split into t-4.");
    // An earlier try saved, then died before it removed anything.
    world.append(
        ticket,
        &Event::CloseSaved {
            reference: "refs/yard/closed/t-1".to_string(),
            commit: sha("old"),
        },
    );

    assert_eq!(world.run(ticket), done());

    assert_eq!(world.git.save_attempts(), 1);
    assert_eq!(
        world.git.closed(ticket),
        Some(CommitSha("saved-t-1".to_string()))
    );
    let saved = world
        .record(ticket)
        .into_iter()
        .filter(|name| name == "close.saved")
        .count();
    assert_eq!(saved, 2);
}

/// A stale merged PR on a reused lane branch must not make a new ticket merged.
#[test]
fn close_ignores_a_merged_pr_from_before_the_ticket() {
    let world = World::new();
    let old_lane = world.worktree(TicketId(1));
    let pr = world.code_host.open_pr(&open_pr(&old_lane, "old")).unwrap();
    world.code_host.set_pr_created(pr, Timestamp(0));
    world
        .code_host
        .set_pr(
            pr,
            PrSnapshot {
                state: PrState::Merged,
                merge_commit: Some(sha("old-merge")),
                ..FakeCodeHost::snapshot(&sha("old"), CheckState::Passed)
            },
        )
        .unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.append(
        ticket,
        &Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: old_lane,
        },
    );
    world.append(
        ticket,
        &Event::CloseRequested {
            reason: "no longer needed".to_string(),
            by: "coordinator".to_string(),
        },
    );

    assert_eq!(world.run(ticket), done());
    let record = world.record(ticket);
    assert!(!record.contains(&"merge.done".to_string()), "{record:?}");
    assert!(record.contains(&"close.saved".to_string()), "{record:?}");
}

/// A moved ticket still finds and closes its own older branch PR.
#[test]
fn close_finds_an_older_pr_on_a_moved_tickets_own_branch() {
    let world = World::new();
    let branch = "imported/widget";
    let mut request = open_pr(&world.worktree(TicketId(1)), "old");
    request.branch = branch.to_string();
    let pr = world.code_host.open_pr(&request).unwrap();
    world.code_host.set_pr_created(pr, Timestamp(0));
    let ticket = world.moved(Moved {
        branch: Some(branch.to_string()),
        ..Moved::default()
    });
    world.append(
        ticket,
        &Event::CloseRequested {
            reason: "no longer needed".to_string(),
            by: "coordinator".to_string(),
        },
    );

    assert_eq!(world.run(ticket), done());
    assert_eq!(
        world.code_host.fetch_pr(REPO, pr).unwrap().state,
        PrState::Closed
    );
    assert!(
        world
            .record(ticket)
            .contains(&"after_merge.pr_closed".to_string())
    );
}

/// A PR merged outside yardd has its work on main: the close saves nothing,
/// and a save that would fail does not park the ticket.
#[test]
fn a_close_of_a_pr_merged_by_hand_saves_nothing_and_does_not_park_on_a_failed_save() {
    let world = World::new();
    let ticket = asked_to_close_with_an_open_pr(&world, "duplicate of t-4.");
    let merged = PrSnapshot {
        state: PrState::Merged,
        ..FakeCodeHost::snapshot(&sha("c1"), CheckState::Passed)
    };
    world.code_host.set_pr(PrNumber(1), merged).unwrap();
    world.git.fail_next_save();

    assert_eq!(world.run(ticket), done());

    assert_eq!(world.git.save_attempts(), 0);
    assert_eq!(world.git.closed(ticket), None);
    assert_eq!(
        world.store.ticket(ticket).unwrap().state,
        TicketState::Closed
    );
}

/// A close's own stop is recorded before the job is stopped, once: a pass
/// that died between the stop and the record would leave a finished job and
/// nothing to record from, and a retry does not record it twice.
#[test]
fn a_closes_stop_of_a_job_is_recorded_once_with_the_job_still_unfinished() {
    let world = World::new();
    let ticket = world.published(false);
    let worktree = world.worktree(ticket);
    world.append(
        ticket,
        &Event::Claimed {
            holder: "lane-a".to_string(),
            worktree,
        },
    );
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let job = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    world.append(
        ticket,
        &Event::CloseRequested {
            reason: "split into t-4.".to_string(),
            by: "coordinator".to_string(),
        },
    );
    world.jobs.fail_next_stop();

    // The stop of the job fails: the record of it is already there, and the
    // job is still unfinished for the retry.
    assert!(world.conductor("lane-a").run(ticket).is_err());
    assert_eq!(world.store.unfinished_jobs(ticket).unwrap().len(), 1);
    let stopped = |world: &World| {
        world
            .store
            .events(ticket)
            .unwrap()
            .into_iter()
            .filter(|event| event.name == "job.stopped")
            .count()
    };
    assert_eq!(stopped(&world), 1);

    assert_eq!(world.run(ticket), done());
    assert!(world.store.unfinished_jobs(ticket).unwrap().is_empty());
    assert_eq!(stopped(&world), 1);
    let _ = job;
}

#[test]
fn a_close_request_closes_the_open_pr_without_its_reason_then_deletes_the_branch() {
    let world = World::new();
    let ticket = asked_to_close_with_an_open_pr(&world, "won't do.");

    assert_eq!(world.run(ticket), done());

    let body = "<!-- yard:pr-closed t-1 -->\n\nClosed without a merge.";
    assert_eq!(
        world.code_host.pr_comments(),
        [(PrNumber(1), body.to_string())]
    );
    let pr = world.code_host.fetch_pr(REPO, PrNumber(1)).unwrap();
    assert_eq!(pr.state, PrState::Closed);
    assert_eq!(world.git.deleted_branches(), ["yard/t-1"]);
    let mut want = vec!["close.saved", "after_merge.pr_closed"];
    want.extend(ALL_SUB_STEPS);
    // After claim, push, the PR and the close request.
    assert_eq!(after_merge(&world, ticket)[4..], want);
    assert_eq!(
        world.code_host.closed_issues(),
        [(ISSUE, IssueClose::NotPlanned)]
    );
    assert_eq!(
        world.store.ticket(ticket).unwrap().state,
        TicketState::Closed
    );

    // Finished: nothing is closed, commented or deleted again.
    assert_eq!(world.run(ticket), done());
    assert_eq!(world.code_host.pr_comments().len(), 1);
    assert_eq!(world.git.deleted_branches(), ["yard/t-1"]);
}

#[test]
fn a_pr_already_closed_without_a_merge_gets_no_comment_and_its_branch_is_deleted() {
    let world = World::new();
    let ticket = asked_to_close_with_an_open_pr(&world, "split.");
    let closed = PrSnapshot {
        state: PrState::Closed,
        ..FakeCodeHost::snapshot(&sha("c1"), CheckState::Passed)
    };
    world.code_host.set_pr(PrNumber(1), closed).unwrap();

    assert_eq!(world.run(ticket), done());

    assert!(world.code_host.pr_comments().is_empty());
    assert!(
        world
            .record(ticket)
            .contains(&"after_merge.pr_closed".to_string())
    );
    assert_eq!(world.git.deleted_branches(), ["yard/t-1"]);
    assert_eq!(
        world.code_host.closed_issues(),
        [(ISSUE, IssueClose::NotPlanned)]
    );
}
