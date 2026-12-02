//! Where a ticket is, worked out from its event record and one read of its PR.
//! Pure: no clock, no store, no network.

use super::event::Event;
use super::rounds::Rounds;
use super::step::{ParkReason, ParkReport, Step, Wait};
use crate::ports::git::Worktree;
use crate::ports::github::{CheckState, PrRead, PrSnapshot, PrState};
use crate::store::TicketKind;
use crate::types::{CommitSha, FindingId, PrNumber};

/// What the event record says, folded into one value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    pub worktree: Option<Worktree>,
    /// Where the diagnosis report is.
    pub diagnosis: Option<String>,
    /// The newest commit on the branch: the build's, then each fix's.
    pub head: Option<CommitSha>,
    /// The commit the local check last passed on.
    pub checked: Option<CommitSha>,
    /// The commit last pushed.
    pub pushed: Option<CommitSha>,
    pub pr: Option<PrNumber>,
    /// The commit CI was last asked to rerun failed jobs on.
    pub rerun: Option<CommitSha>,
    /// The failed tests that rerun's first attempt named.
    pub rerun_tests: Vec<String>,
    /// The commit CI was last seen green on.
    pub ci_passed: Option<CommitSha>,
    pub reviewed: bool,
    pub open_findings: Vec<FindingId>,
    /// A fix was made since the findings were last judged.
    pub fix_unverified: bool,
    pub fixes: u32,
    pub acknowledged: bool,
    pub merged: bool,
    /// The merge commit, when the conductor merged.
    pub merge_commit: Option<CommitSha>,
    /// Why the ticket is to close with no merge, when someone asked.
    pub close_reason: Option<String>,
    pub noted: bool,
    pub issue_closed: bool,
    pub worktree_removed: bool,
    pub finished: bool,
}

impl Facts {
    pub fn fold(events: &[Event]) -> Facts {
        let mut facts = Facts::default();
        for event in events {
            match event {
                Event::Claimed { worktree, .. } => facts.worktree = Some(worktree.clone()),
                Event::Diagnosed { report, .. } => facts.diagnosis = Some(report.clone()),
                Event::Built { commit, .. } => facts.head = Some(commit.clone()),
                Event::Checked { commit, .. } => facts.checked = Some(commit.clone()),
                Event::Pushed { commit } => facts.pushed = Some(commit.clone()),
                Event::PrOpened { pr } => facts.pr = Some(*pr),
                Event::CiPassed { commit } => facts.ci_passed = Some(commit.clone()),
                Event::RerunRequested { commit, tests } => {
                    facts.rerun = Some(commit.clone());
                    facts.rerun_tests = tests.clone();
                }
                Event::Reviewed { findings, .. } => {
                    facts.reviewed = true;
                    facts.open_findings = findings.clone();
                }
                Event::Fixed { commit, .. } => {
                    facts.head = Some(commit.clone());
                    facts.fix_unverified = true;
                    facts.fixes += 1;
                }
                Event::Verified { open, .. } => {
                    facts.open_findings = open.clone();
                    facts.fix_unverified = false;
                }
                Event::Merged { commit, .. } => {
                    facts.merged = true;
                    facts.merge_commit = Some(commit.clone());
                }
                Event::CloseRequested { reason, .. } => {
                    facts.close_reason.get_or_insert_with(|| reason.clone());
                }
                Event::ResolutionNoted { .. } => facts.noted = true,
                Event::IssueClosed { .. } => facts.issue_closed = true,
                Event::WorktreeRemoved { .. } => facts.worktree_removed = true,
                Event::AfterMerge { .. } => facts.finished = true,
                Event::RoundsAcknowledged { .. } => facts.acknowledged = true,
                Event::FlakeSeen { .. }
                | Event::FlakeFiled { .. }
                | Event::HostFiled { .. }
                | Event::Parked(_)
                | Event::Other => {}
            }
        }
        facts
    }
}

/// What the conductor does next with a ticket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Position {
    /// Run this step now.
    Run(Step),
    /// At this step with nothing to do until something outside changes.
    Wait { step: Step, on: Wait },
    /// Stop the ticket and write this report.
    Park(ParkReport),
    /// Merged and closed: nothing is left.
    Finished,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Derived {
    pub position: Position,
    pub rounds: Rounds,
}

/// The current position of a ticket: its event record plus a read of its PR.
/// Pass `None` for `pr` while no PR is open.
pub fn position(kind: TicketKind, events: &[Event], pr: Option<&PrRead>) -> Derived {
    place(kind, &Facts::fold(events), pr)
}

/// [`position`] for a caller that already folded the record.
pub fn place(kind: TicketKind, facts: &Facts, pr: Option<&PrRead>) -> Derived {
    let mut rounds = Rounds::during(facts.fixes);
    let state = match pr {
        Some(PrRead::Ready(snapshot)) => Some(snapshot.state),
        _ => None,
    };
    let position = if facts.finished {
        Position::Finished
    } else if facts.merged || state == Some(PrState::Merged) || facts.close_reason.is_some() {
        Position::Run(Step::AfterMerge)
    } else {
        match next_step(kind, facts) {
            step if state == Some(PrState::Closed) => park(
                step,
                ParkReason::PrClosed,
                "the pull request was closed without merging".to_string(),
            ),
            Step::WaitCi => judge_ci(facts, pr),
            // Review may run on a read that says "wait" once CI passed on the
            // head. Merge may not: it acts on the PR, so it needs to see it.
            Step::Merge => match trusted(Step::Merge, pr) {
                Ok(_) => Position::Run(Step::Merge),
                Err(wait) => wait,
            },
            Step::Fix => {
                rounds = Rounds::starting(facts.fixes + 1, facts.acknowledged);
                if rounds.stop {
                    park(
                        Step::Fix,
                        ParkReason::RoundLimit,
                        format!(
                            "round {} would start with {} findings open and no role has acknowledged",
                            rounds.round,
                            facts.open_findings.len()
                        ),
                    )
                } else {
                    Position::Run(Step::Fix)
                }
            }
            step => Position::Run(step),
        }
    };
    Derived { position, rounds }
}

/// The first step the record does not show as done. Check, push and wait-CI
/// are keyed on the head commit, so each new commit goes through them again.
pub(super) fn next_step(kind: TicketKind, facts: &Facts) -> Step {
    if facts.worktree.is_none() {
        Step::Claim
    } else if facts.head.is_none() {
        if kind == TicketKind::Bug && facts.diagnosis.is_none() {
            Step::Diagnose
        } else {
            Step::Build
        }
    } else if facts.checked != facts.head {
        Step::Check
    } else if facts.pushed != facts.head {
        Step::Push
    } else if facts.pr.is_none() {
        Step::OpenPr
    } else if facts.ci_passed != facts.head {
        Step::WaitCi
    } else if !facts.reviewed {
        Step::Review
    } else if facts.open_findings.is_empty() {
        Step::Merge
    } else if facts.fix_unverified {
        Step::Verify
    } else {
        Step::Fix
    }
}

/// The PR as read, or the wait at `step` when the read is absent or says
/// "wait".
fn trusted(step: Step, pr: Option<&PrRead>) -> Result<&PrSnapshot, Position> {
    let on = match pr {
        Some(PrRead::Ready(snapshot)) => return Ok(snapshot),
        Some(PrRead::Wait(reason)) => Wait::Pr(reason.clone()),
        None => Wait::PrNotRead,
    };
    Err(Position::Wait { step, on })
}

/// Green: record it. Failed: rerun the failed jobs once per pushed commit,
/// and park when they fail again. Otherwise wait.
fn judge_ci(facts: &Facts, pr: Option<&PrRead>) -> Position {
    let wait = |on| Position::Wait {
        step: Step::WaitCi,
        on,
    };
    let checks = match trusted(Step::WaitCi, pr) {
        Ok(snapshot) => &snapshot.checks,
        Err(wait) => return wait,
    };
    let named = |state| -> Vec<&str> {
        let in_state = checks.iter().filter(|check| check.state == state);
        in_state.map(|check| check.name.as_str()).collect()
    };
    let failed = named(CheckState::Failed);
    if !failed.is_empty() && facts.rerun.is_some() && facts.rerun == facts.pushed {
        park(
            Step::WaitCi,
            ParkReason::CiFailed,
            format!("failed checks after a rerun: {}", failed.join(", ")),
        )
    } else if !failed.is_empty() {
        Position::Run(Step::RerunCi)
    } else if !named(CheckState::Pending).is_empty() {
        wait(Wait::ChecksPending)
    } else {
        Position::Run(Step::WaitCi)
    }
}

fn park(step: Step, reason: ParkReason, seen: String) -> Position {
    Position::Park(ParkReport {
        step,
        reason,
        seen,
        logs: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::ports::github::{Check, PrWait};
    use crate::types::{JobId, ReviewId, TicketId};

    fn sha(text: &str) -> CommitSha {
        CommitSha(text.to_string())
    }

    fn claimed() -> Event {
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: Worktree {
                path: PathBuf::from("worktrees/t-1"),
                branch: "yard/t-1".to_string(),
            },
        }
    }

    /// Check, push and green CI for `commit`.
    fn shipped(commit: &str) -> Vec<Event> {
        vec![
            Event::Checked {
                job: JobId(2),
                commit: sha(commit),
            },
            Event::Pushed {
                commit: sha(commit),
            },
            Event::CiPassed {
                commit: sha(commit),
            },
        ]
    }

    fn reviewed(findings: &[i64]) -> Event {
        Event::Reviewed {
            job: JobId(3),
            review: ReviewId(1),
            commit: sha("c1"),
            findings: findings.iter().copied().map(FindingId).collect(),
        }
    }

    /// A record up to a first review that left `findings` open.
    fn up_to_review(findings: &[i64]) -> Vec<Event> {
        let mut events = vec![
            claimed(),
            Event::Built {
                job: JobId(1),
                commit: sha("c1"),
            },
            Event::PrOpened { pr: PrNumber(5) },
        ];
        events.extend(shipped("c1"));
        events.push(reviewed(findings));
        events
    }

    /// One whole round that leaves finding 1 open: fix, check, push, CI, verify.
    fn round(number: u32) -> Vec<Event> {
        let commit = format!("f{number}");
        let mut events = vec![Event::Fixed {
            job: JobId(4),
            commit: sha(&commit),
            round: number,
        }];
        events.extend(shipped(&commit));
        events.push(Event::Verified {
            job: JobId(5),
            commit: sha(&commit),
            open: vec![FindingId(1)],
        });
        events
    }

    fn pr_read(head: &str, state: PrState, checks: &[CheckState]) -> PrRead {
        let checks = checks.iter().enumerate().map(|(index, state)| Check {
            name: format!("check-{index}"),
            state: *state,
        });
        PrRead::Ready(PrSnapshot {
            head: sha(head),
            state,
            checks: checks.collect(),
        })
    }

    fn at(events: &[Event], pr: Option<&PrRead>) -> Position {
        position(TicketKind::Task, events, pr).position
    }

    #[test]
    fn the_common_path_advances_one_step_per_event() {
        let green = pr_read("c1", PrState::Open, &[CheckState::Passed]);
        let path = [
            (claimed(), Step::Build),
            (
                Event::Built {
                    job: JobId(1),
                    commit: sha("c1"),
                },
                Step::Check,
            ),
            (
                Event::Checked {
                    job: JobId(2),
                    commit: sha("c1"),
                },
                Step::Push,
            ),
            (Event::Pushed { commit: sha("c1") }, Step::OpenPr),
            (Event::PrOpened { pr: PrNumber(5) }, Step::WaitCi),
            (Event::CiPassed { commit: sha("c1") }, Step::Review),
            (reviewed(&[]), Step::Merge),
            (
                Event::Merged {
                    pr: PrNumber(5),
                    commit: sha("m1"),
                },
                Step::AfterMerge,
            ),
        ];

        let mut events = Vec::new();
        assert_eq!(at(&events, None), Position::Run(Step::Claim));
        for (event, next) in path {
            events.push(event);
            let pr = events.contains(&Event::PrOpened { pr: PrNumber(5) });
            assert_eq!(at(&events, pr.then_some(&green)), Position::Run(next));
        }
        events.push(Event::AfterMerge {
            unblocked: vec![TicketId(2)],
        });
        assert_eq!(at(&events, None), Position::Finished);
    }

    #[test]
    fn a_bug_is_diagnosed_before_it_is_built() {
        let mut events = vec![claimed()];
        let bug = |events: &[Event]| position(TicketKind::Bug, events, None).position;
        assert_eq!(bug(&events), Position::Run(Step::Diagnose));
        events.push(Event::Diagnosed {
            job: JobId(1),
            report: "logs/job-1.log".to_string(),
        });
        assert_eq!(bug(&events), Position::Run(Step::Build));
    }

    #[test]
    fn a_finding_is_fixed_shipped_again_and_verified_before_merge() {
        let mut events = up_to_review(&[1]);
        assert_eq!(at(&events, None), Position::Run(Step::Fix));

        events.push(Event::Fixed {
            job: JobId(4),
            commit: sha("c2"),
            round: 1,
        });
        assert_eq!(at(&events, None), Position::Run(Step::Check));
        events.extend(shipped("c2"));
        assert_eq!(at(&events, None), Position::Run(Step::Verify));

        events.push(Event::Verified {
            job: JobId(5),
            commit: sha("c2"),
            open: Vec::new(),
        });
        let green = pr_read("c2", PrState::Open, &[CheckState::Passed]);
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
    }

    #[test]
    fn merge_waits_on_a_pr_read_that_is_absent_or_says_wait() {
        let events = up_to_review(&[]);
        let stale = PrWait::StaleHead {
            seen: sha("c0"),
            pushed: sha("c1"),
        };
        let cases = [
            (None, Wait::PrNotRead),
            (Some(PrRead::Wait(stale.clone())), Wait::Pr(stale)),
            (
                Some(PrRead::Wait(PrWait::NoChecks)),
                Wait::Pr(PrWait::NoChecks),
            ),
        ];
        for (pr, on) in cases {
            let step = Step::Merge;
            assert_eq!(at(&events, pr.as_ref()), Position::Wait { step, on });
        }

        // The same reads do not hold a review back once CI passed on the head.
        let mut events = events;
        events.pop();
        assert_eq!(at(&events, None), Position::Run(Step::Review));
    }

    #[test]
    fn a_verify_that_leaves_a_finding_open_starts_another_round() {
        let mut events = up_to_review(&[1]);
        events.extend(round(1));
        let derived = position(TicketKind::Task, &events, None);
        assert_eq!(derived.position, Position::Run(Step::Fix));
        assert_eq!(derived.rounds, Rounds::starting(2, false));
    }

    #[test]
    fn rounds_alert_from_4_and_stop_at_6_unless_acknowledged() {
        let mut events = up_to_review(&[1]);
        let mut seen = Vec::new();
        for number in 1..=6 {
            let derived = position(TicketKind::Task, &events, None);
            assert_eq!(derived.rounds.round, number);
            let runs = derived.position == Position::Run(Step::Fix);
            seen.push((derived.rounds.alert, runs));
            events.extend(round(number));
        }
        assert_eq!(
            seen,
            [
                (false, true),
                (false, true),
                (false, true),
                (true, true),
                (true, true),
                (true, false)
            ]
        );

        let mut events = up_to_review(&[1]);
        (1..=5).for_each(|number| events.extend(round(number)));
        match at(&events, None) {
            Position::Park(report) => {
                assert_eq!(report.step, Step::Fix);
                assert_eq!(report.reason, ParkReason::RoundLimit);
            }
            other => panic!("expected a park, got {other:?}"),
        }

        events.push(Event::RoundsAcknowledged {
            by: "flywheel".to_string(),
        });
        let derived = position(TicketKind::Task, &events, None);
        assert_eq!(derived.position, Position::Run(Step::Fix));
        assert_eq!(derived.rounds, Rounds::starting(6, true));
        assert!(derived.rounds.alert);
    }

    #[test]
    fn mid_round_there_is_no_alert() {
        let mut events = up_to_review(&[1]);
        (1..=4).for_each(|number| events.extend(round(number)));
        events.push(Event::Fixed {
            job: JobId(4),
            commit: sha("f5"),
            round: 5,
        });
        let derived = position(TicketKind::Task, &events, None);
        assert_eq!(derived.position, Position::Run(Step::Check));
        assert_eq!(derived.rounds, Rounds::during(5));
    }

    fn waiting_for_ci() -> Vec<Event> {
        let mut events = up_to_review(&[]);
        events.truncate(5);
        events
    }

    #[test]
    fn ci_waits_on_an_untrusted_read_or_a_pending_check() {
        let events = waiting_for_ci();
        let stale = PrWait::StaleHead {
            seen: sha("c0"),
            pushed: sha("c1"),
        };
        let pending = [CheckState::Passed, CheckState::Pending];
        let cases = [
            (None, Wait::PrNotRead),
            (Some(PrRead::Wait(stale.clone())), Wait::Pr(stale)),
            (
                Some(PrRead::Wait(PrWait::NoChecks)),
                Wait::Pr(PrWait::NoChecks),
            ),
            (
                Some(pr_read("c1", PrState::Open, &pending)),
                Wait::ChecksPending,
            ),
        ];
        for (pr, on) in cases {
            let step = Step::WaitCi;
            assert_eq!(at(&events, pr.as_ref()), Position::Wait { step, on });
        }
    }

    #[test]
    fn a_failed_check_is_rerun_once_then_parks_and_names_the_check() {
        let mut events = waiting_for_ci();
        let checks = [CheckState::Passed, CheckState::Failed, CheckState::Pending];
        let pr = pr_read("c1", PrState::Open, &checks);
        assert_eq!(at(&events, Some(&pr)), Position::Run(Step::RerunCi));

        // A rerun on an earlier commit does not count for this one.
        let rerun = |commit: &str| Event::RerunRequested {
            commit: sha(commit),
            tests: Vec::new(),
        };
        events.insert(1, rerun("c0"));
        assert_eq!(at(&events, Some(&pr)), Position::Run(Step::RerunCi));
        events.push(rerun("c1"));
        assert_eq!(
            at(&events, Some(&pr)),
            Position::Park(ParkReport {
                step: Step::WaitCi,
                reason: ParkReason::CiFailed,
                seen: "failed checks after a rerun: check-1".to_string(),
                logs: Vec::new(),
            })
        );
    }

    #[test]
    fn a_pr_merged_or_closed_outside_the_conductor_is_seen_on_the_pr() {
        let events = up_to_review(&[1]);
        let merged = pr_read("c1", PrState::Merged, &[CheckState::Passed]);
        assert_eq!(at(&events, Some(&merged)), Position::Run(Step::AfterMerge));

        let closed = pr_read("c1", PrState::Closed, &[CheckState::Passed]);
        match at(&events, Some(&closed)) {
            Position::Park(report) => {
                assert_eq!(report.step, Step::Fix);
                assert_eq!(report.reason, ParkReason::PrClosed);
            }
            other => panic!("expected a park, got {other:?}"),
        }
    }

    #[test]
    fn park_records_and_unknown_events_do_not_move_the_position() {
        let mut events = waiting_for_ci();
        let before = Facts::fold(&events);
        events.push(Event::Parked(ParkReport {
            step: Step::WaitCi,
            reason: ParkReason::CiFailed,
            seen: "failed checks: ci".to_string(),
            logs: Vec::new(),
        }));
        events.push(Event::Other);
        assert_eq!(Facts::fold(&events), before);
    }
}
