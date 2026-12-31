//! Every order of events up to a set length, then longer random ones, through
//! the real `position`, with safety rules checked at each state.
//!
//! [`moves`] is the table of what may come next from a position: what the
//! conductor appends for the step (`conductor/drive`), and what outside can do
//! (a PR read, a stop, a ruling). A new event goes in it, or in the list below
//! with why it is left out.
//!
//! Left out:
//! - `claim.done`: every order starts with it.
//! - `job.started`, `check.started`, `job.model_picked`, `job.ended`,
//!   `job.retried`, `finding.evidence`, `fix.evidence`, `pipeline.smell`,
//!   `flake.*`, `*.filed`, `host_check.*`, `check.compared`, `ci_failed.seen`,
//!   `ci_fix.sent`, `tier.raised`, `pr.ready*`, `close.saved*`,
//!   `after_merge.*` but `done`: notes about a job or a side task that no rule
//!   here turns on.
//! - `plan.done`, `plan_verify.done`, `command.*`, `ticket.placed`: nodes the
//!   default pipeline lacks, or a role's placement in one.
//! - `check.fixed`: a check-only fix needs a pipeline group.
//! - `check.file_size_only`, `check.ceilings_raised`, `check.main_red`,
//!   `check.merge_repair_granted`, `merge_check.failed`, `merge.overlap_*`,
//!   `migration.renumbered`, `second_review.carried`: need repo settings, a
//!   red main or another ticket, none of which the shapes here have.
//! - `push.rebuilt`, `head.adopted`, `worktree.rerooted`,
//!   `build.main_refreshed`: a rewritten remote, a role's adoption or a move
//!   of host, each with its own stories in this directory.
//! - `questions.answered`, `question.answered`, `diagnose.again`,
//!   `rounds.acknowledged`, `findings.cause_set`, `finding.deferred`,
//!   `capture.filed`, `ticket.split`, `ticket.whole`: a role's other ways out
//!   of a park; `unparked` and `findings.settled` stand for them.
//! - `ticket.reopened`, `issue.reopened`: they reopen a finished ticket, which
//!   is the one exception to rule 4.
//! - A PR read of another head that is not `Moved`: the port never gives one.
//!
//! Rule 5 covers only the limits `position` holds. A check's one repair and two
//! reruns of a lost check are the conductor's to stop (`drive/checks.rs`): the
//! table parks there to keep its orders possible, so no run here has the check
//! failing for ever. `tests/end_to_end/check_failures.rs` covers those parks.

use super::*;
use crate::ticket_state::position::facts::LOST_CHECKS;
use std::collections::{BTreeSet, HashSet, VecDeque};

/// Moves from `claim.done` that the breadth-first search goes to.
const DEPTH: usize = 7;
/// Random walks, one per seed, and the moves in each.
const WALKS: u64 = 200;
const WALK_MOVES: usize = 60;

struct Move {
    events: Vec<Event>,
    name: &'static str,
    /// The step did not get what it was run for.
    fails: bool,
}

fn step(name: &'static str, events: Vec<Event>) -> Move {
    Move {
        events,
        name,
        fails: false,
    }
}

fn failure(name: &'static str, events: Vec<Event>) -> Move {
    Move {
        events,
        name,
        fails: true,
    }
}

/// A commit no event in `events` made.
fn fresh(events: &[Event]) -> CommitSha {
    let made = events.iter().filter(|event| {
        matches!(
            event,
            Event::Built { .. }
                | Event::Fixed { .. }
                | Event::WorktreeMoved { .. }
                | Event::CheckRepaired { .. }
                | Event::MainMerged { .. }
                | Event::MainMergedBeforeRerun { .. }
                | Event::MergeRepaired { .. }
        )
    });
    sha(&format!("c{}", made.count() + 1))
}

/// The reads the port can give of the ticket's PR; none before it is opened.
fn reads(events: &[Event]) -> Vec<(&'static str, Option<PrRead>)> {
    let pushed = events.iter().rev().find_map(|event| match event {
        Event::Pushed { commit } => Some(commit.0.clone()),
        _ => None,
    });
    let opened = events.iter().any(|e| matches!(e, Event::PrOpened { .. }));
    let Some(head) = pushed.filter(|_| opened) else {
        return vec![("no PR", None)];
    };
    let green = pr_read(&head, PrState::Open, &[CheckState::Passed]);
    let changed = |change: fn(&mut PrSnapshot)| {
        let mut read = green.clone();
        if let PrRead::Ready(snapshot) = &mut read {
            change(snapshot);
        }
        Some(read)
    };
    vec![
        ("not read", None),
        ("green", Some(green.clone())),
        (
            "pending",
            Some(pr_read(&head, PrState::Open, &[CheckState::Pending])),
        ),
        (
            "failed",
            Some(pr_read(&head, PrState::Open, &[CheckState::Failed])),
        ),
        (
            "failed again",
            Some(pr_read_at(&head, PrState::Open, &[CheckState::Failed], 2)),
        ),
        (
            "conflicting",
            changed(|pr| pr.mergeable = Mergeable::Conflicting),
        ),
        ("behind", changed(|pr| pr.behind = true)),
        ("closed", changed(|pr| pr.state = PrState::Closed)),
        ("merged", changed(|pr| pr.state = PrState::Merged)),
        (
            "moved",
            Some(PrRead::Moved {
                seen: sha("other"),
                pushed: sha(&head),
            }),
        ),
        (
            "no checks, conflicting",
            Some(PrRead::Wait(PrWait::NoChecks {
                mergeable: Mergeable::Conflicting,
            })),
        ),
    ]
}

/// What the conductor appends when it runs `step`.
fn step_moves(shape: Shape, events: &[Event], facts: &Facts, run: Step) -> Vec<Move> {
    let job = JobId(events.len() as i64);
    let new = fresh(events);
    let head = facts.head.clone();
    let pushed = facts.pushed.clone();
    let open = facts.open_findings.clone();
    let found = vec![FindingId(events.len() as i64)];
    match run {
        Step::Questions => vec![
            step("no questions", vec![asked(&[])]),
            step("questions", vec![asked(&["which?"])]),
        ],
        Step::Diagnose => {
            let diagnosed = |verdict| Event::Diagnosed {
                job,
                report: "logs/diagnose.log".to_string(),
                verdict,
                host_refused: None,
                node: None,
            };
            vec![
                step("cause found", vec![diagnosed(None)]),
                failure(
                    "no cause found",
                    vec![diagnosed(Some(Diagnosis::NotFound {
                        ruled_out: vec!["the cache".to_string()],
                    }))],
                ),
            ]
        }
        Step::Build => {
            let commit = new;
            let node = None;
            vec![step("built", vec![Event::Built { job, commit, node }])]
        }
        // A failed check is repaired within the check step.
        Step::Check => {
            let Some(commit) = head else {
                let commit = new;
                return vec![step("head read", vec![Event::WorktreeMoved { commit }])];
            };
            if facts.check_failed.is_some() {
                let repaired = Event::CheckRepaired {
                    job,
                    commit: new,
                    node: None,
                };
                let unchanged = Event::CheckUnchanged { job, commit };
                return vec![
                    failure("repaired", vec![repaired]),
                    failure("repair changed nothing", vec![unchanged]),
                ];
            }
            let passed = Event::Checked {
                job,
                commit: commit.clone(),
                receipt: None,
            };
            let failed = Event::CheckFailed {
                job,
                commit: commit.clone(),
                tests: vec!["a_test".to_string()],
                running: None,
                log: "logs/check.log".to_string(),
                named: true,
            };
            let lost = Event::CheckLost {
                job,
                commit: commit.clone(),
                token_lost: false,
            };
            // With main moved, a failed check merges it in before any repair
            // or park, unless it failed the same way on the merge it is on
            // (drive/checks.rs, `check_failed`).
            let repeated = matches!(&facts.check_merged_failure,
                Some((merge, before)) if *merge == commit && before.iter().any(|t| t == "a_test"));
            let mut merges = Vec::new();
            if !repeated {
                let merged = Event::MainMergedBeforeRerun {
                    commit: new.clone(),
                    failed: Vec::new(),
                    check_failed: vec!["a_test".to_string()],
                    carried: false,
                };
                let conflict = Event::MergeRepairStarted {
                    main: sha("main"),
                    files: vec!["a.rs".to_string()],
                    after_job: None,
                    failed: Vec::new(),
                    check_failed: vec!["a_test".to_string()],
                };
                merges = vec![
                    failure("check failed, main merged", vec![failed.clone(), merged]),
                    failure(
                        "check failed, main conflicts",
                        vec![failed.clone(), conflict],
                    ),
                ];
            }
            // Past its limits the conductor parks instead of appending a
            // failure to repair (drive/checks.rs, `check_failed`): a head
            // gets one repair, and a lost check runs again twice.
            let park = |reason| parked(Step::Check, reason);
            let ruled = facts.answering.is_some() || (facts.recheck && facts.head_job.is_some());
            let spent = facts.repair_unchanged.is_some()
                || (!ruled && (facts.rerun_unchanged || facts.repaired));
            let failed = if spent {
                vec![park(ParkReason::JobFailed)]
            } else if !ruled && facts.head_job.is_none() {
                vec![failed, park(ParkReason::JobFailed)]
            } else {
                vec![failed]
            };
            let mut lost = vec![lost];
            if facts.lost.iter().filter(|c| **c == commit).count() >= LOST_CHECKS {
                lost.push(park(ParkReason::Environment));
            }
            let mut moves = vec![
                step("check passed", vec![passed]),
                failure("check failed", failed),
                failure("check lost", lost),
            ];
            moves.extend(merges);
            moves
        }
        Step::Review => {
            let commit = head.expect("a review has a head");
            let due = shape.pipeline.review_due(shape, facts);
            let (kind, node) = match due.map(|node| (&node.kind, node.name.as_str())) {
                Some((&NodeType::Review(kind), name)) => (kind, name),
                _ if !facts.resolution.is_empty() => (ReviewKind::Merge, "code_review"),
                _ => (ReviewKind::Code, "second_review"),
            };
            let reviewed = |findings: Vec<FindingId>| Event::Reviewed {
                job,
                review: ReviewId(job.0),
                commit: commit.clone(),
                findings,
                kind,
                causes: Vec::new(),
                node: Some(node.to_string()),
            };
            vec![
                step("review approved", vec![reviewed(Vec::new())]),
                failure("review found", vec![reviewed(found)]),
            ]
        }
        Step::Fix => {
            let commit = head.expect("a fix has a head");
            let fixed = |commit: CommitSha, findings: Vec<FindingId>, node: &str| Event::Fixed {
                job,
                commit,
                round: facts.fixes + 1,
                report: None,
                findings,
                unclaimed: Vec::new(),
                evidence_notes: Vec::new(),
                claims: Vec::new(),
                node: Some(node.to_string()),
            };
            let due = shape.pipeline.job_due(shape, facts, Step::Fix);
            if due.is_some_and(|node| node.kind == NodeType::Job(Brief::FixCi)) {
                let pushed = pushed.expect("a CI fix has a pushed commit");
                let asked = |declined| Event::FlakeRerunAsked {
                    commit: pushed.clone(),
                    declined,
                    requested: Vec::new(),
                };
                // An owed rerun is only asked again, with no new job
                // (drive/fix_ci.rs, `flake_rerun` and `request_rerun`).
                if facts.flake_owed.as_ref() == Some(&pushed) {
                    let taken = vec![asked(false), rerun(&pushed.0, 0)];
                    let refused = vec![asked(true), parked(Step::Fix, ParkReason::CiFailed)];
                    return vec![
                        failure("flake rerun", taken),
                        failure("flake rerun declined", refused),
                    ];
                }
                let blocked = Event::FixCiBlocked {
                    job,
                    kind: "environment".to_string(),
                };
                let mut flake = vec![Event::FlakeSuspected {
                    job,
                    commit: pushed.clone(),
                    what: "a_test".to_string(),
                }];
                // A commit is rerun for a flake once: its failure stands.
                if facts.flake_rerun.as_ref() == Some(&pushed) {
                    flake.push(Event::CiFailed {
                        commit: pushed.clone(),
                        checks: vec!["check-0".to_string()],
                        rerun_failed: true,
                        new: Vec::new(),
                        jobs: Vec::new(),
                        build_failed: Vec::new(),
                        tests: Vec::new(),
                    });
                }
                let blocked = vec![blocked, parked(Step::Fix, ParkReason::Environment)];
                return vec![
                    step("CI fixed", vec![fixed(new, Vec::new(), "fix_ci")]),
                    failure("CI fix empty", vec![fixed(commit, Vec::new(), "fix_ci")]),
                    failure("CI fix blocked", blocked),
                    failure("flake suspected", flake),
                ];
            }
            vec![
                step("fixed", vec![fixed(new, open.clone(), "fix")]),
                failure("fix empty", vec![fixed(commit, open, "fix")]),
            ]
        }
        Step::Verify => {
            let commit = head.expect("a verify has a head");
            let verified = |open: Vec<FindingId>, surveyor, cause: Option<Cause>| Event::Verified {
                job,
                commit: commit.clone(),
                causes: open.iter().filter_map(|id| Some((*id, cause?))).collect(),
                open,
                surveyor,
                reading: None,
                unquoted: Vec::new(),
                failed: Vec::new(),
                refused: Vec::new(),
                unsent: Vec::new(),
                node: None,
                warning: None,
            };
            let mut moves = vec![step(
                "verify closed all",
                vec![verified(Vec::new(), Vec::new(), None)],
            )];
            if !open.is_empty() {
                let held = verified(open.clone(), open.clone(), None);
                let gap = verified(open.clone(), Vec::new(), Some(Cause::SpecGap));
                let host = verified(open.clone(), Vec::new(), Some(Cause::Environment));
                moves.extend([
                    failure("verify left open", vec![verified(open, Vec::new(), None)]),
                    failure("verify held for surveyor", vec![held]),
                    failure("verify found a spec gap", vec![gap]),
                    failure("verify blamed the host", vec![host]),
                ]);
            }
            moves
        }
        Step::Push => {
            let commit = head.expect("a push has a head");
            vec![step("pushed", vec![Event::Pushed { commit }])]
        }
        Step::OpenPr => {
            let opened = Event::PrOpened { pr: PrNumber(5) };
            vec![step("PR opened", vec![opened])]
        }
        Step::WaitCi => {
            let commit = pushed.expect("CI ran on a pushed commit");
            vec![step(
                "CI passed",
                vec![Event::CiPassed {
                    commit,
                    checks: Vec::new(),
                }],
            )]
        }
        Step::RerunCi => {
            let commit = pushed.expect("CI ran on a pushed commit");
            let failed = Event::CiFailed {
                commit: commit.clone(),
                checks: vec!["check-0".to_string()],
                rerun_failed: facts.rerun.as_ref() == Some(&commit),
                new: Vec::new(),
                jobs: Vec::new(),
                build_failed: Vec::new(),
                tests: Vec::new(),
            };
            let merged = Event::MainMergedBeforeRerun {
                commit: new,
                failed: Vec::new(),
                check_failed: Vec::new(),
                carried: false,
            };
            vec![
                failure("CI failed", vec![failed]),
                failure("CI rerun asked", vec![rerun(&commit.0, 0)]),
                // Main moved: not the step failing.
                step("main merged before rerun", vec![merged]),
            ]
        }
        // A clean merge or a repair is never counted against the ticket
        // (conductor-holes.md:69, :71), so neither is a failure.
        Step::MergeMain => {
            let main = sha("main");
            let files = vec!["a.rs".to_string()];
            if facts.merge_repair.is_some() {
                let repaired = Event::MergeRepaired {
                    job,
                    commit: new.clone(),
                    main,
                    files: files.clone(),
                };
                let resolved = |full| Event::MergeResolved {
                    commit: new.clone(),
                    conflicted: files.clone(),
                    differs: files.clone(),
                    added: 1,
                    dropped: 0,
                    full,
                    skipped: None,
                    merge_commit: None,
                    follow_ups: Vec::new(),
                };
                return vec![
                    step("repaired", vec![repaired.clone(), resolved(None)]),
                    step(
                        "repaired with new code",
                        vec![repaired, resolved(Some(Full::Added))],
                    ),
                ];
            }
            let started = Event::MergeRepairStarted {
                main,
                files,
                after_job: None,
                failed: Vec::new(),
                check_failed: Vec::new(),
            };
            vec![
                step(
                    "main merged",
                    vec![Event::MainMerged {
                        commit: new,
                        carried: false,
                    }],
                ),
                step("main conflicts", vec![started]),
            ]
        }
        Step::Merge => {
            let commit = pushed.expect("a merge has a pushed commit");
            let refusal = refused(&commit.0, facts.merge_refusals + 1);
            let merged = Event::Merged {
                pr: PrNumber(5),
                commit: sha("merge"),
            };
            let mut moves = vec![
                step("merged", vec![merged]),
                failure("merge refused", vec![refusal]),
            ];
            if facts.second_review.is_none() {
                moves.push(step(
                    "second review due",
                    vec![Event::SecondReviewDue {
                        head: commit,
                        paths: vec!["a.rs".to_string()],
                        check: Vec::new(),
                        role: "role".to_string(),
                    }],
                ));
            }
            moves
        }
        Step::AfterMerge => {
            let unblocked = Vec::new();
            vec![step("after merge", vec![Event::AfterMerge { unblocked }])]
        }
        other => panic!("the table has no events for {other:?}"),
    }
}

/// Whether the ticket is parked. The store holds that: until a role answers,
/// the conductor runs no step, whatever `position` derives.
fn held(events: &[Event]) -> bool {
    let last = events
        .iter()
        .rev()
        .find(|e| matches!(e, Event::Parked(_) | Event::Unparked { .. }));
    matches!(last, Some(Event::Parked(_)))
}

/// What may come next at `position`: the step's own events, a role's answer to
/// a park, and what can happen at any time.
fn moves(shape: Shape, events: &[Event], facts: &Facts, position: &Position) -> Vec<Move> {
    let mut moves = match position {
        _ if held(events) => {
            let open: Vec<i64> = facts.open_findings.iter().map(|id| id.0).collect();
            let mut moves = vec![
                step("unparked", vec![unparked(None)]),
                step("ruled", vec![ruled(&open)]),
            ];
            if !open.is_empty() {
                let settled = Event::FindingsSettled {
                    findings: facts.open_findings.clone(),
                    by: "surveyor".to_string(),
                    cause: Some(Cause::Disputed),
                    ruling: None,
                };
                moves.push(step("settled", vec![settled, unparked(None)]));
            }
            moves
        }
        Position::Run(run) => {
            let mut moves = step_moves(shape, events, facts, *run);
            // Any step's job can fail for good, which parks.
            moves.push(step(
                "job failed",
                vec![parked(*run, ParkReason::JobFailed)],
            ));
            moves
        }
        Position::Park(report) => vec![step("parked", vec![Event::Parked(report.clone())])],
        Position::Wait { .. } | Position::Finished => Vec::new(),
    };
    if let Some(due) = &facts.second_review
        && facts.second_review_runs()
    {
        let approved = Event::SecondReviewApproved {
            role: due.role.clone(),
            head: due.head.clone(),
        };
        moves.push(step("role approves", vec![approved]));
    }
    let stopped = Event::JobStopped {
        job: JobId(events.len() as i64),
        by: "surveyor".to_string(),
        why: None,
        head: None,
        uncommitted: Vec::new(),
    };
    let closed = Event::CloseRequested {
        reason: "not needed".to_string(),
        by: "surveyor".to_string(),
    };
    moves.push(step("stopped", vec![stopped]));
    moves.push(step("close asked", vec![closed]));
    if facts.head.is_some() {
        let commit = fresh(events);
        moves.push(step(
            "worktree moved",
            vec![Event::WorktreeMoved { commit }],
        ));
    }
    moves
}

/// What the record says of the head, read straight off the events, for rules
/// 2 and 3. It holds no step or order of steps.
#[derive(Default)]
struct Proof {
    head: Option<CommitSha>,
    pushed: Option<CommitSha>,
    checked: HashSet<CommitSha>,
    ci: HashSet<CommitSha>,
    code: bool,
    behaviour: bool,
    /// A fix after both reviews, not yet verified.
    unverified: bool,
    /// A repaired conflict, not yet reviewed.
    resolution: bool,
    open: BTreeSet<i64>,
}

impl Proof {
    fn of(events: &[Event]) -> Proof {
        let mut proof = Proof::default();
        for event in events {
            proof.read(event);
        }
        proof
    }

    fn read(&mut self, event: &Event) {
        match event {
            Event::Built { commit, .. } => {
                self.head = Some(commit.clone());
                (self.code, self.behaviour) = (false, false);
            }
            // A repair preserves readings and owes a verify of changed code.
            Event::CheckRepaired { commit, .. } => {
                if self.head.as_ref() != Some(commit) && (self.code || self.behaviour) {
                    self.unverified = true;
                }
                self.head = Some(commit.clone());
            }
            // A hand commit needs full reviews unless a pending verify covers it.
            Event::WorktreeMoved { commit } => {
                self.head = Some(commit.clone());
                if !self.unverified {
                    (self.code, self.behaviour) = (false, false);
                }
            }
            // Exception, a clean merge of main keeps its reviews
            // (conductor-holes.md:21).
            Event::MainMerged { commit, .. }
            | Event::MainMergedBeforeRerun { commit, .. }
            | Event::MergeRepaired { commit, .. } => self.head = Some(commit.clone()),
            // Exception, a resolution needs only its own review
            // (conductor-holes.md:73), unless it is new code (:74).
            Event::MergeResolved { full, .. } => match full {
                Some(_) => (self.code, self.behaviour) = (false, false),
                None => self.resolution = true,
            },
            // Exception, a fix of a head both reviews read needs a verify, not
            // the reviews again (contracts.md:83).
            Event::Fixed { commit, .. } => {
                if self.head.as_ref() != Some(commit) {
                    if self.code && self.behaviour {
                        self.unverified = true;
                    } else {
                        (self.code, self.behaviour) = (false, false);
                    }
                }
                self.head = Some(commit.clone());
            }
            Event::Reviewed { kind, findings, .. } => {
                match kind {
                    ReviewKind::Code => self.code = true,
                    ReviewKind::Behaviour => self.behaviour = true,
                    ReviewKind::Merge => self.resolution = false,
                    _ => {}
                }
                self.open.extend(findings.iter().map(|id| id.0));
            }
            Event::Verified { open, .. } => {
                self.unverified = false;
                self.open = open.iter().map(|id| id.0).collect();
            }
            // Exception, a role's settlement closes a finding
            // (review-rounds.md:123).
            Event::FindingsSettled { findings, .. } => {
                for id in findings {
                    self.open.remove(&id.0);
                }
            }
            Event::Checked { commit, .. } => {
                self.checked.insert(commit.clone());
            }
            Event::CheckFailed { commit, .. } => {
                self.checked.remove(commit);
            }
            Event::CiPassed { commit, .. } => {
                self.ci.insert(commit.clone());
            }
            Event::CiFailed { commit, .. } => {
                self.ci.remove(commit);
            }
            Event::Pushed { commit } => self.pushed = Some(commit.clone()),
            _ => {}
        }
    }

    /// Rules 2, 3 and 4 for `position` on the record and `pr`.
    fn broken(events: &[Event], pr: Option<&PrRead>, position: &Position) -> Option<&'static str> {
        let done = events.iter().any(|e| matches!(e, Event::AfterMerge { .. }));
        if done && *position != Position::Finished {
            return Some("rule 4: a finished ticket did not stay finished");
        }
        if *position != Position::Run(Step::Merge) {
            return None;
        }
        let proof = Proof::of(events);
        let head = proof.head.as_ref()?;
        let green = matches!(pr, Some(PrRead::Ready(read))
        if Some(&read.head) == proof.head.as_ref()
            && read.state == PrState::Open
            && read.checks.iter().all(|c| {
                !matches!(c.state, CheckState::Failed | CheckState::Pending)
            }));
        if proof.pushed.as_ref() != Some(head)
            || !proof.checked.contains(head)
            || !proof.ci.contains(head)
            || !green
        {
            return Some("rule 2: merge of a head not pushed, checked and green");
        }
        if !proof.open.is_empty() {
            return Some("rule 3: merge with a finding open");
        }
        if !proof.code || !proof.behaviour || proof.unverified || proof.resolution {
            return Some("rule 3: merge of a change no review or verify read");
        }
        None
    }
}

fn story(events: &[Event]) -> String {
    let lines = events.iter().enumerate().map(|(index, event)| {
        let shown = event
            .to_row()
            .map(|(name, payload)| format!("{name} {payload}"))
            .unwrap_or_else(|_| format!("{event:?}"));
        format!("\n{:3}. {shown}", index + 1)
    });
    lines.collect()
}

/// Rule 1: `position` does not panic.
fn decide(shape: Shape, events: &[Event], pr: Option<&PrRead>, from: &str) -> Position {
    let decided = std::panic::catch_unwind(|| position(shape, events, pr).position);
    decided.unwrap_or_else(|_| panic!("rule 1: position panicked ({from}):{}", story(events)))
}

/// Checks rules 1 to 4 on every read of `events`, and returns what may come
/// next under any of them, each move once.
fn visit(shape: Shape, events: &[Event], from: &str) -> Vec<Move> {
    let facts = Facts::fold(events);
    let mut next: Vec<Move> = Vec::new();
    for (read, pr) in reads(events) {
        let at = decide(shape, events, pr.as_ref(), from);
        if let Some(rule) = Proof::broken(events, pr.as_ref(), &at) {
            panic!("{rule} ({from}, PR read: {read}):{}", story(events));
        }
        for found in moves(shape, events, &facts, &at) {
            if !next.iter().any(|known| known.events == found.events) {
                next.push(found);
            }
        }
    }
    next
}

/// The steps that keep failing in one run of [`ends`].
const FAILING: [&[Step]; 6] = [
    &[Step::Review],
    &[Step::Review, Step::Verify],
    &[Step::Review, Step::Fix],
    &[Step::RerunCi, Step::Fix],
    &[Step::Merge],
    &[
        Step::Diagnose,
        Step::Review,
        Step::Fix,
        Step::Verify,
        Step::RerunCi,
        Step::Merge,
    ],
];

/// Rule 5: from `start`, with no role stepping in, the steps of `bad` failing
/// the same way every time and the rest succeeding reach a park or a wait.
fn ends(shape: Shape, start: &[Event], bad: &[Step], way: usize) {
    let mut events = start.to_vec();
    for _ in 0..80 {
        if held(&events) {
            return;
        }
        let red = bad.contains(&Step::RerunCi);
        let reran = events
            .iter()
            .any(|e| matches!(e, Event::RerunRequested { .. }));
        let wanted = match (red, reran) {
            (false, _) => "green",
            (true, false) => "failed",
            (true, true) => "failed again",
        };
        let pr = reads(&events)
            .into_iter()
            .find(|(read, _)| *read == wanted)
            .and_then(|(_, pr)| pr);
        let at = decide(shape, &events, pr.as_ref(), "rule 5");
        let Position::Run(run) = at else {
            return;
        };
        // Merging main is never counted (conductor-holes.md:69, :71).
        if matches!(run, Step::MergeMain | Step::AfterMerge) {
            return;
        }
        let facts = Facts::fold(&events);
        let mut found = step_moves(shape, &events, &facts, run);
        if bad.contains(&run) && found.iter().any(|m| m.fails) {
            found.retain(|m| m.fails);
        } else {
            found.truncate(1);
        }
        let next = found.swap_remove(way % found.len());
        events.extend(next.events);
    }
    panic!(
        "rule 5: {bad:?} failing, way {way}, never parked:{}",
        story(&events)
    );
}

/// xorshift64.
struct Random(u64);

impl Random {
    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % bound as u64) as usize
    }
}

#[test]
fn every_order_of_events_keeps_the_safety_rules() {
    // The kept state takes each walk as the full fold does.
    for events in orders() {
        let mut whole = EventState::default();
        let mut kept = kept_memory::Beside::new();
        for event in &events {
            whole.advance(event);
            kept.step(event, &whole, true);
        }
    }
}

#[path = "../../../../values/src/values/position/kept/memory.rs"]
mod kept_memory;

/// Checks every order, and gives the random walks.
fn orders() -> Vec<Vec<Event>> {
    let mut walked = Vec::new();
    let shapes: [(&str, Shape); 2] = [
        ("task", TicketKind::Task.into()),
        ("bug", TicketKind::Bug.into()),
    ];
    let started = std::time::Instant::now();
    // Walks that got as far as a merge, so rules 2 and 3 are not idle.
    let mut merged = 0;
    for (kind, shape) in shapes {
        // Breadth first, so the first failure found is a shortest one.
        let mut seen = HashSet::new();
        let mut queue = VecDeque::from([(vec![claimed()], 0)]);
        while let Some((events, depth)) = queue.pop_front() {
            let next = visit(shape, &events, kind);
            for bad in FAILING {
                for way in 0..4 {
                    // From every state costs too much; a shallow start still
                    // runs the whole loop.
                    if depth <= 4 {
                        ends(shape, &events, bad, way);
                    }
                }
            }
            if depth == DEPTH {
                continue;
            }
            for found in next {
                let mut longer = events.clone();
                longer.extend(found.events);
                if seen.insert(format!("{} {:?}", held(&longer), Facts::fold(&longer))) {
                    queue.push_back((longer, depth + 1));
                }
            }
        }
        println!(
            "{kind}: {} states to {DEPTH} moves, at {:?}",
            seen.len(),
            started.elapsed()
        );
    }
    for seed in 1..=WALKS {
        let (kind, shape) = shapes[seed as usize % 2];
        let from = format!("{kind}, seed {seed}");
        let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut events = vec![claimed()];
        for _ in 0..WALK_MOVES {
            let mut next = visit(shape, &events, &from);
            // Mostly a move of the step's that succeeds, so a walk gets past
            // the early steps, and seldom a close, which ends it.
            if random.below(8) != 0 {
                next.retain(|m| m.name != "close asked");
            }
            if random.below(4) != 0 && !held(&events) {
                let read = reads(&events);
                let pr = read.iter().find(|(name, _)| *name == "green");
                let pr = pr.and_then(|(_, pr)| pr.clone());
                if let Position::Run(run) = decide(shape, &events, pr.as_ref(), &from) {
                    let facts = Facts::fold(&events);
                    let mut good = step_moves(shape, &events, &facts, run);
                    good.retain(|m| !m.fails);
                    // An owed flake rerun has no move that succeeds.
                    if !good.is_empty() {
                        next = good;
                    }
                }
            }
            let found = next.swap_remove(random.below(next.len()));
            events.extend(found.events);
        }
        visit(shape, &events, &from);
        merged += u64::from(events.iter().any(|e| matches!(e, Event::Merged { .. })));
        walked.push(events);
    }
    println!(
        "{merged} of {WALKS} walks merged, in {:?} in all",
        started.elapsed()
    );
    assert!(merged > 0, "no walk reached a merge");
    walked
}
